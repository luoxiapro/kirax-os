//! 异常分发（异常向量表在 boot/start.S，汇编入口保存现场后调用本模块）。
//!
//! 现场布局（与 start.S 的 EXC_ENTRY 宏严格对应）：
//! ```text
//! ctx + 0   .. +48    r0..r12（13 × u32）
//! ctx + 52           lr_exc（返回地址，已按异常类型修正）
//! ctx + 56           spsr_exc（被中断上下文的 CPSR）
//! ```

use crate::scheduler;
use crate::klog;
use crate::syscall;

// ---------------------------------------------------------------------------
// 故障现场应急输出
//
// 关键约束：**不得使用 core::fmt**。故障可能就发生在 fmt 内部，走 fmt 会二次
// 故障、嵌套压栈，最后静默重启，现场全丢。这里直接用 PL011 裸驱动实例
// （不取 Console 的 SpinLock，避免故障发生时锁被自己持有而死锁）。
// ---------------------------------------------------------------------------

/// 强制重置 PL011 到可发送状态。
///
/// 故障可能发生在 console.init() 中途（CR 已被写 0、尚未恢复使能），
/// 此时 TX FIFO 永远不排空，任何输出都会被静默丢弃。所以应急输出前
/// 无条件重配一遍串口，不依赖之前的状态。
fn uart_force_init() {
    let base = crate::board::current::PL011_BASE as *mut u32;
    let hz = crate::board::current::PL011_CLOCK_HZ;
    const BAUD: u32 = 115_200;
    unsafe {
        let cr = base.add(0x30 / 4);
        let icr = base.add(0x44 / 4);
        let ibrd = base.add(0x24 / 4);
        let fbrd = base.add(0x28 / 4);
        let lcrh = base.add(0x2C / 4);
        let imsc = base.add(0x38 / 4);

        core::ptr::write_volatile(cr, 0);
        core::ptr::write_volatile(icr, 0x7FF);
        // 先关 FEN 再开，强制复位收发 FIFO。
        // 只写 CR=0 不会清 TX FIFO，TXFF 会一直保持 1，导致 putc 的
        // "等 TXFF 清零" 永远等不到，故障信息反而打不出来。
        core::ptr::write_volatile(lcrh, 0x60);
        core::ptr::write_volatile(lcrh, 0x70);
        let div = hz / (16 * BAUD);
        let rem = hz % (16 * BAUD);
        core::ptr::write_volatile(ibrd, div);
        core::ptr::write_volatile(fbrd, ((rem * 64) + (16 * BAUD) / 2) / (16 * BAUD));
        core::ptr::write_volatile(lcrh, 0x70);
        core::ptr::write_volatile(imsc, 0);
        core::ptr::write_volatile(cr, 0x301);
    }
}

/// 应急 panic 报告：完全绕开 Console 锁与 core::fmt。
///
/// panic 很可能发生在持有 Console 锁的代码里（例如格式化数字时），
/// panic 处理器若再去 lock() 就会自锁，现象是"静默死机、看不到任何信息"。
pub fn panic_report(file: &str, line: u32, col: u32) -> ! {
    uart_force_init();
    eputs("\n[KERNEL PANIC] at ");
    eputs(file);
    eputs(":");
    ehex(line as u32);
    eputs(":");
    ehex(col);
    eputs("\n[KiraXOS] system halted\n");
    loop {
        unsafe { core::arch::asm!("wfe") };
    }
}

/// 应急输出一个字节串（绕过 Console 锁与 core::fmt）
fn eputs(s: &str) {
    let u = crate::pl011::Pl011::new();
    u.puts(s);
}

/// 应急输出十六进制（固定 8 位）
fn ehex(v: u32) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut buf = [0u8; 10];
    buf[0] = b'0';
    buf[1] = b'x';
    let mut i = 0;
    while i < 8 {
        let shift = (7 - i) * 4;
        buf[2 + i] = HEX[((v >> shift) & 0xF) as usize];
        i += 1;
    }
    let u = crate::pl011::Pl011::new();
    for &b in buf.iter() {
        u.putc(b);
    }
}

/// 读 CP15 故障状态寄存器
fn read_dfsr() -> u32 {
    let v: u32;
    unsafe { core::arch::asm!("mrc p15, 0, {0}, c5, c0, 0", out(reg) v) };
    v
}
fn read_ifsr() -> u32 {
    let v: u32;
    unsafe { core::arch::asm!("mrc p15, 0, {0}, c5, c0, 1", out(reg) v) };
    v
}
fn read_far() -> u32 {
    let v: u32;
    unsafe { core::arch::asm!("mrc p15, 0, {0}, c6, c0, 0", out(reg) v) };
    v
}
fn read_sp() -> u32 {
    let v: u32;
    unsafe { core::arch::asm!("mov {0}, sp", out(reg) v) };
    v
}

/// 打印故障现场并停机（绝不返回，绝不走 fmt）
fn fault_halt(tag: &str, ctx: &SavedRegs) -> ! {
    uart_force_init();
    eputs("\n!!! FAULT: ");
    eputs(tag);
    eputs(" !!!\n");
    eputs("  pc   = ");
    ehex(ctx.pc());
    eputs("\n  sp   = ");
    ehex(read_sp());
    eputs("\n  cpsr = ");
    ehex(ctx.spsr_exc);
    eputs("\n  far  = ");
    ehex(read_far());
    eputs("\n  dfsr = ");
    ehex(read_dfsr());
    eputs("\n  ifsr = ");
    ehex(read_ifsr());
    eputs("\n  r0..r3 = ");
    ehex(ctx.r0);
    eputs(" ");
    ehex(ctx.r1);
    eputs(" ");
    ehex(ctx.r2);
    eputs(" ");
    ehex(ctx.r3);
    eputs("\n  lr_exc = ");
    ehex(ctx.lr_exc);
    eputs("\n!!! halted !!!\n");
    loop {
        unsafe { core::arch::asm!("wfe") };
    }
}

/// 异常类型编号（与 start.S 的 .equ 一致）
pub const EXC_UNDEF: u32 = 0;
pub const EXC_SVC: u32 = 1;
pub const EXC_PREFETCH: u32 = 2;
pub const EXC_DATA: u32 = 3;
pub const EXC_IRQ: u32 = 4;
pub const EXC_FIQ: u32 = 5;

/// 保存的寄存器现场
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct SavedRegs {
    pub r0: u32,
    pub r1: u32,
    pub r2: u32,
    pub r3: u32,
    pub r4: u32,
    pub r5: u32,
    pub r6: u32,
    pub r7: u32,
    pub r8: u32,
    pub r9: u32,
    pub r10: u32,
    pub r11: u32,
    pub r12: u32,
    pub lr_exc: u32,
    pub spsr_exc: u32,
}

impl SavedRegs {
    /// 是否来自用户态（CPSR 模式位 == 0x10 User）
    pub fn from_user(&self) -> bool {
        self.spsr_exc & 0x1F == 0x10
    }
    /// 返回地址
    pub fn pc(&self) -> u32 {
        self.lr_exc
    }
    /// 设置返回值（系统调用结果写 r0）
    pub fn set_ret(&mut self, v: u32) {
        self.r0 = v;
    }
}

/// 异常分发（汇编调用，返回可能被调度器替换的现场指针）
///
/// # Safety
/// - `ctx` 必须指向当前 SVC 栈上由 EXC_ENTRY 保存的现场块
#[no_mangle]
pub extern "C" fn exception_dispatch(kind: u32, ctx: *mut SavedRegs) -> *mut SavedRegs {
    let ctx_ref = unsafe { &mut *ctx };
    match kind {
        EXC_SVC => {
            // 系统调用：r7 = 编号，r0-r5 = 参数
            syscall::handle(ctx_ref);
            ctx
        }
        EXC_IRQ => {
            // 临时探针：打印前 10 次中断的被中断现场
            {
                use core::sync::atomic::{AtomicU32, Ordering};
                static N: AtomicU32 = AtomicU32::new(0);
                let n = N.fetch_add(1, Ordering::Relaxed);
                if n < 10 {
                    klog!(
                        "[irq#{}] pc={:#010x} lr={:#010x} spsr={:#010x}",
                        n,
                        ctx_ref.lr_exc,
                        ctx_ref.r12,
                        ctx_ref.spsr_exc
                    );
                }
            }
            crate::irq::handle_current_irq();
            ctx
        }
        EXC_UNDEF => {
            if ctx_ref.from_user() {
                klog!("[exc] 用户进程未定义指令 @ pc={:#010x}，终止", ctx_ref.pc());
                scheduler::kill_current();
                ctx
            } else {
                fault_halt("undefined instruction (kernel)", ctx_ref)
            }
        }
        EXC_PREFETCH | EXC_DATA => {
            if ctx_ref.from_user() {
                klog!("[exc] 用户进程内存访问故障 @ {:#010x} pc={:#010x}，终止", read_far(), ctx_ref.pc());
                scheduler::kill_current();
                ctx
            } else if kind == EXC_DATA {
                fault_halt("data abort (kernel)", ctx_ref)
            } else {
                fault_halt("prefetch abort (kernel)", ctx_ref)
            }
        }
        EXC_FIQ => fault_halt("fiq", ctx_ref),
        _ => fault_halt("unknown exception", ctx_ref),
    }
}
