//! # KiraX OS 内核入口
//!
//! 引导流程（boot/start.S → 本文件）：
//! 1. `kernel_main`：主核入口（0 号核）
//! 2. `kernel_secondary_main`：从核入口（1..3 号核）
//! 3. 完成 Phase 1（UART）→ Phase 2（内存/MMU/中断/调度/系统调用）初始化
//! 4. 运行板载自检（selftest），输出到串口
//!
//! 本内核零第三方依赖，全部自研。

#![no_std]

extern crate alloc;

// 注意：串口驱动必须最先声明（klog! 宏是文本序解析的，后面的模块才能用）
#[cfg(not(target_arch = "aarch64"))]
pub mod uart;
/// PL011 主串口（统一镜像：Pi3 32 位 / AArch64 均使用，Pi2 运行时切 mini UART）
pub mod board;
pub mod pl011;
/// SoC 运行时识别（统一镜像：一份内核自动适配 Pi2 / Pi3）
pub mod soc;
/// 控制台适配层：运行时按 SoC 选择串口驱动
pub mod console;
pub mod sync;
pub mod memory;
#[cfg(not(target_arch = "aarch64"))]
pub mod mmu;
#[cfg(not(target_arch = "aarch64"))]
pub mod timer;
#[cfg(not(target_arch = "aarch64"))]
pub mod irq;

/// virt 平台：ARM GICv2 中断控制器
#[cfg(feature = "board_virt")]
pub mod gic;

/// virt 平台：ARM generic timer
#[cfg(feature = "board_virt")]
pub mod gtimer;
#[cfg(feature = "board_virt")]
pub mod vinput;
#[cfg(not(target_arch = "aarch64"))]
pub mod exception;
#[cfg(not(target_arch = "aarch64"))]
pub mod scheduler;
#[cfg(not(target_arch = "aarch64"))]
pub mod syscall;
#[cfg(not(target_arch = "aarch64"))]
pub mod mailbox;
#[cfg(not(target_arch = "aarch64"))]
pub mod font;
#[cfg(not(target_arch = "aarch64"))]
pub mod framebuffer;
#[cfg(feature = "board_virt")]
pub mod ramfb;
#[cfg(feature = "board_virt")]
pub mod font8x16;
#[cfg(not(target_arch = "aarch64"))]
pub mod graphics;
#[cfg(not(target_arch = "aarch64"))]
pub mod window;
#[cfg(not(target_arch = "aarch64"))]
pub mod desktop;
#[cfg(not(target_arch = "aarch64"))]
pub mod sd;
/// virt 平台：virtio-mmio 块设备
#[cfg(all(not(target_arch = "aarch64"), feature = "board_virt"))]
pub mod kfs;
pub mod virtio_blk;
#[cfg(not(target_arch = "aarch64"))]
pub mod usb;
#[cfg(not(target_arch = "aarch64"))]
pub mod kir;
pub mod selftest;

/// AArch64 启动代码（EL2→EL1、VMSAv8-64 页表），由 rustc/LLVM 汇编。
#[cfg(target_arch = "aarch64")]
mod start64;

use core::fmt::Write;

/// 版本与横幅
pub const OS_NAME: &str = "KiraX OS";
pub const OS_VERSION: &str = "2.0.0";
#[cfg(not(target_arch = "aarch64"))]
pub const ARCH: &str = "ARMv7-A (AArch32)";
#[cfg(target_arch = "aarch64")]
pub const ARCH: &str = "ARMv8-A (AArch64)";

/// SoC 名：启动时按 CPU 型号运行时识别（统一镜像自动适配 Pi2 / Pi3）。
/// AArch64 仅存在于 Pi3，直接返回 64 位横幅。
pub fn soc_name() -> &'static str {
    #[cfg(target_arch = "aarch64")]
    {
        "BCM2837 (Raspberry Pi 3 Model B, AArch64 mode)"
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        if soc::is_pi3() {
            "BCM2837 (Raspberry Pi 3 Model B, AArch32 mode)"
        } else {
            "BCM2709/BCM2836 (Raspberry Pi 2 Model B)"
        }
    }
}
pub const BUILD_TAG: &str = env!("CARGO_PKG_VERSION");

extern "C" {
    static __stack_top_core0: u8;
    static __irq_stack_top: u8;
    fn __set_irq_stack(top: u32);
    fn __get_irq_stack() -> u32;
}

/// 为 IRQ / ABT / UND / FIQ 四个异常模式分别建立 banked SP。
///
/// 每个模式在自己的栈区里占 1KB，从 core0 的 SVC 栈顶部向下切分。
fn init_exception_stacks(svc_top: u32) {
    // CPSR 模式位
    const M_SVC: u32 = 0x13;
    // IRQ 用链接脚本里独立划出的 16KB 栈（__irq_stack_top），
    // 其余异常模式仍从 core0 的 SVC 栈顶部向下切 1KB。
    let irq_top = unsafe { &__irq_stack_top as *const u8 as u32 };
    const MODES: [(u32, u32); 3] = [
        (0x17, 0x1000), // ABT
        (0x1B, 0x2000), // UND
        (0x11, 0x3000), // FIQ
    ];
    unsafe {
        core::arch::asm!(
            "msr cpsr_c, {m}",
            "mov sp, {t}",
            "msr cpsr_c, {s}",
            m = in(reg) 0x12u32,
            t = in(reg) irq_top,
            s = in(reg) M_SVC,
            options(nostack, nomem)
        );
    }
    let mut i = 0usize;
    while i < MODES.len() {
        let (mode, off) = MODES[i];
        let sp = svc_top - off;
        unsafe {
            core::arch::asm!(
                "msr cpsr_c, {m}",
                "mov sp, {t}",
                "msr cpsr_c, {s}",
                m = in(reg) mode,
                t = in(reg) sp,
                s = in(reg) M_SVC,
                options(nostack, nomem)
            );
        }
        i += 1;
    }
}

/// 主核入口（由 start.S 跳转）
#[no_mangle]
pub extern "C" fn kernel_main() -> ! {
    // ---- Phase 0：异常一律在 ARM 状态进入 ----
    // 向量表由 boot/start.S 以 ARM 指令汇编，而内核主体是 Thumb 代码。
    // 若不清 SCTLR.TE，异常会在 Thumb 状态下进入向量表，把 ARM 编码的
    // `b handler` 当成 Thumb 指令解码，随即再次异常，形成"向量表自锁"，
    // 表现为静默重启 / 死机且没有任何故障输出。
    unsafe {
        let mut sctlr: u32;
        core::arch::asm!("mrc p15, 0, {}, c1, c0, 0", out(reg) sctlr);
        // SCTLR.TE：0 = 异常在 ARM 状态进入，1 = 在 Thumb 状态进入。
        // 向量表是 ARM 编码，必须保证 TE=0，否则向量被按 Thumb 解码，
        // 立刻二次异常并自锁（这正是"静默重启"的直接原因）。
        if sctlr & (1 << 30) != 0 {
            sctlr &= !(1 << 30);
            core::arch::asm!("mcr p15, 0, {}, c1, c0, 0", "dsb", "isb", in(reg) sctlr);
        }
    }
    // 探针：读回 SCTLR，确认 TE 生效（纯 putc 打十六进制，不经格式化器）
    {
        let mut v: u32;
        unsafe { core::arch::asm!("mrc p15, 0, {}, c1, c0, 0", "dsb", "isb", out(reg) v) };
        let mut c = console::CONSOLE.lock();
        c.puts("[p0] SCTLR=");
        let mut sh = 28i32;
        while sh >= 0 {
            let d = ((v >> (sh as u32)) & 0xF) as u8;
            c.putc(if d < 10 { b'0' + d } else { b'a' + d - 10 });
            sh -= 4;
        }
        c.puts("\n");
        drop(c);
    }
    // ---- Phase 0：为异常模式建立 banked SP ----
    // ARM 异常入口用 srsdb 把现场保存到"当前模式"的 SP。IRQ/ABT/UND/FIQ
    // 的 banked SP 默认是 0，一旦发生异常就会写到 0xFFFFFFFx 造成二次故障，
    // 表现为"启动后静默重启、任何故障信息都看不到"。
    {
        let top = unsafe { &__stack_top_core0 as *const u8 as u32 };
        init_exception_stacks(top);
    }
    // ---- Phase 1：点亮串口（console 按 SoC 运行时选择驱动） ----
    let mut console = console::CONSOLE.lock();
    console.init();
    // 早期启动一律走裸 puts（不经过格式化器），保证定位输出绝对可靠
    console.puts("\n====");
    console.puts(" KiraX OS boot ====\n");
    console.puts("[mark] phase1 console ready\n");
    drop(console);
    // 探针 0：先确认串口能否连续输出 40 行（纯比较，无除法）
    {
        let mut c = console::CONSOLE.lock();
        let mut i = 0u32;
        while i < 40 {
            c.puts("[L]\n");
            i += 1;
        }
        c.puts("[x0] 40 lines done\n");
        drop(c);
    }
    // 探针 1：再确认 u64 除法路径（自带格式化器的数字输出依赖它）
    {
        let vbar: u32;
        unsafe { core::arch::asm!("mrc p15, 0, {}, c12, c0, 0", out(reg) vbar) };
        let mut c = console::CONSOLE.lock();
        c.puts("[x1] VBAR=");
        // 先验证 putc 直出（不经任何格式化）
        c.putc(b'1');
        c.putc(b'2');
        c.putc(b'3');
        c.putc(b'4');
        c.puts("<putc ok>\n");
        c.puts("[x1a] decimal 7 = ");
        console::put_dec(&c, 7);
        c.puts("<put_dec ok>\n");
        c.puts("[x1b] hex vbar = ");
        console::put_u64(&c, vbar as u64, 16, false, true, false, 0);
        c.puts("<put_u64 ok>\n");
        c.puts("[x2] put_u64 survived\n");
        drop(c);
    }
    klog!(" KiraX OS v{} ({})", OS_VERSION, BUILD_TAG);
    klog!(" {} | {}", ARCH, soc_name());
    #[cfg(not(target_arch = "aarch64"))]
    {
        let mut c = console::CONSOLE.lock();
        if soc::use_pl011() {
            c.puts("[mark] core0 up, PL011 UART0 115200 ready\n");
        } else {
            c.puts("[mark] core0 up, mini UART 115200 ready\n");
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        let mut c = console::CONSOLE.lock();
        c.puts("[mark] core0 up, PL011 UART0 115200 ready (AArch64)\n");
    }

    // ---- Phase 2：内存管理（伙伴分配器 + 全局分配器） ----
    memory::init();
    klog!("[boot] buddy allocator initialized");
    klog!("[boot] 可用堆: {} MB", memory::heap_size() / (1024 * 1024));

    // ---- Phase 2：MMU 与页表 ----
    // virt：恒等映射下不需要 MMU（RAM/外设地址本身就是平坦的），
    // 且 virt 的段表配置在 QEMU 32 位 A15 上会引起连环中止，暂不启用。
    #[cfg(all(not(target_arch = "aarch64"), not(feature = "board_virt")))]
    mmu::init();
    #[cfg(all(not(target_arch = "aarch64"), not(feature = "board_virt")))]
    klog!("[boot] MMU enabled (1:1 映射, 短描述符)");
    #[cfg(feature = "board_virt")]
    klog!("[boot] MMU skipped on virt (flat 1:1 memory, MMU off)");
    #[cfg(target_arch = "aarch64")]
    klog!("[boot] MMU enabled by start64 (VMSAv8-64, 1GB block)");

    // ---- Phase 2：中断控制器与系统定时器 ----
    // raspi：BCM2836 双控制器 + BCM2835 系统定时器
    #[cfg(all(not(target_arch = "aarch64"), not(feature = "board_virt")))]
    irq::init();
    #[cfg(all(not(target_arch = "aarch64"), not(feature = "board_virt")))]
    timer::init();
    #[cfg(all(not(target_arch = "aarch64"), not(feature = "board_virt")))]
    klog!("[boot] interrupt controller + system timer ready");

    // virt：GICv2 + ARM generic timer（PPI 30），并打开 CPU 中断
    #[cfg(all(not(target_arch = "aarch64"), feature = "board_virt"))]
    {
        irq::init();
        // 注意：timer::init() 之后第一个 tick 会走进异常返回路径，
        // 该路径目前仍有缺陷（见 exception/start.S）。出图阶段先不武装
        // 定时器，避免绘制被打断；中断闭环修好后在这里恢复调用。
        // timer::init();
        // unsafe { core::arch::asm!("cpsie i", options(nomem, nostack)) };
        klog!("[boot] GICv2 ready; timer armed later (irq return path pending)");
    }


    // ---- 板载自检 ----
    selftest::run_all();

    // ---- 从核启动（spin 表，raspi 专属；virt GIC/PSCI 适配前跳过） ----
    #[cfg(all(not(target_arch = "aarch64"), not(feature = "board_virt")))]
    scheduler::smp::wake_secondaries();
    #[cfg(all(not(target_arch = "aarch64"), not(feature = "board_virt")))]
    klog!("[boot] secondary cores released");

    // ---- 图形桌面（Glass）：framebuffer 初始化 + 合成器 + 任务栏 + 通知 ----
    // virt：framebuffer 走 raspi mailbox，未适配；直接进 headless 空闲循环。
    #[cfg(all(not(target_arch = "aarch64"), not(feature = "board_virt")))]
    {
        if framebuffer::init(framebuffer::DEFAULT_W, framebuffer::DEFAULT_H).is_ok() {
            klog!("[desktop] Glass desktop starting");
            let mut desktop = desktop::Desktop::new();
            desktop.notify("KiraX OS", "Glass desktop v2.0.0");
            desktop.run(); // 主核进入桌面合成循环（不返回）
        } else {
            klog!("[desktop] framebuffer init failed, fallback to headless");
            scheduler::start_scheduler();
        }
    }
    #[cfg(all(not(target_arch = "aarch64"), feature = "board_virt"))]
    {
        // virtio-mmio 块设备（QEMU -device virtio-blk-device）
        // 暂缓 virtio 探测：virt 上无设备时读 MMIO 窗口会外部中止
        // （far 落在 0x0802_xxxx 段外），先把主引导跑到空闲循环，
        // 下一轮按实际 -device 数量重做探测范围。
        // ---- 磁盘：virtio-blk 队列 + KiraFS 挂载 ----
        match virtio_blk::init() {
            Ok(()) => klog!("[virt] virtio-blk queue ready"),
            Err(e) => klog!("[virt] virtio-blk unavailable: {}", e),
        }
        match kfs::mount() {
            Ok(n) => {
                klog!("[kfs] mounted from fw_cfg image, {} files", n);
                for i in 0..n {
                    if let Some(e) = kfs::entry(i) {
                        klog!("[kfs]   {} {} bytes @sector {}", e.name_str(), e.size, e.lba);
                    }
                }
            }
            Err(e) => klog!("[kfs] mount failed: {}", e),
        }

        // ---- ramfb 帧缓冲：让 QEMU 窗口真的出现画面 ----
        match ramfb::init() {
            Ok(()) => {
                klog!(
                    "[fb] ramfb {}x{} XRGB8888 @0x{:x}",
                    ramfb::FB_W,
                    ramfb::FB_H,
                    ramfb::FB_ADDR
                );
                ramfb::paint_desktop();
                klog!("[fb] desktop sample painted, screen should be visible now");

                let n = vinput::init();
                klog!("[input] virtio input devices online: {}", n);
                ramfb::cursor_redraw();
            }
            Err(e) => klog!("[fb] ramfb init failed: {}", e),
        }

        // 桌面画完再武装定时器：中断要等画面落地之后才进来，
        // 这样复现中断问题时画面仍然是完整的。
        #[cfg(feature = "board_virt")]
        {
            // 定时器仍未收口：实测第 6 次 IRQ 未进入桩（第 5 次后跳 0x10d8 数据中止），
            // 已排除栈重叠、锁重入、调度器 on_tick 三项，剩余嫌疑在桩的返回路径与 GIC EOI。
            // 定时器 IRQ 仍在收口：中断能进入、帧已正确，但处理完返回后主线程停滞。
            // 在此之前不武装，改用 CNTPCT 直接读计数器驱动心跳，保证可演示。
            unsafe {
                let want = (&__irq_stack_top as *const u8) as u32;
                __set_irq_stack(want);
                let got = __get_irq_stack();
                klog!("[virt] irq stack = {:#x} want {:#x}", got, want);
            }
            crate::gtimer::init();
            unsafe { core::arch::asm!("cpsie i", options(nomem, nostack)); }
            klog!("[virt] timer armed");
        }

        klog!("[virt] alive probe: 500ms cadence via CNTPCT, no irq dependency");
        let mut next_us = 500_000u64;
        let mut last_secs = 0u64;
        loop {
            let us = timer::time_us();

            // 输入每轮都轮询，否则鼠标会被 500ms 心跳节流成慢动作
            let keys = vinput::poll();
            if keys > 0 {
                let lk = vinput::LAST_KEY.load(core::sync::atomic::Ordering::Relaxed);
                klog!("[input] key code={} value={}", lk >> 16, lk & 0xFFFF);
            }

            if us >= next_us {
                next_us = us + 500_000;
                {
                    let ticks = timer::ticks();
                    klog!("[virt] alive {} us ticks {} stage {:#x}", us, ticks, crate::irq::stage());
                    // 只有整秒变化才重画时钟，减少无谓的整块重绘
                    let secs = ticks / 100;
                    if secs != last_secs {
                        last_secs = secs;
                        ramfb::refresh_clock_and_window(secs, ticks);
                    }
                }
            }
            core::hint::spin_loop();
        }
    }
    #[cfg(target_arch = "aarch64")]
    loop {
        unsafe { core::arch::asm!("wfe") };
    }
}

/// 从核入口（由 start.S 的 secondary_entry 跳转，参数为核号）
#[cfg(not(target_arch = "aarch64"))]
#[no_mangle]
pub extern "C" fn kernel_secondary_main(core_id: u32) -> ! {
    klog!("[boot] core{} up", core_id);
    // 从核进入各自的空闲循环（后续调度器接管）
    scheduler::secondary_idle(core_id);
}

/// 内核 panic 处理器：串口打印后挂死
///
/// 不经过 core::fmt（`{}` + PanicInfo 的 Display 实现正是静默自锁的来源），
/// 只输出 panic 位置文件/行号与原始消息指针是否可见，保证一定能看到。
#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    match info.location() {
        Some(loc) => crate::exception::panic_report(loc.file(), loc.line(), loc.column()),
        None => crate::exception::panic_report("unknown", 0, 0),
    }
}
