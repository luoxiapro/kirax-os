//! ARM generic timer 物理定时器（CNTP）—— QEMU `virt` 平台。
//!
//! 树莓派用的是 BCM2835 的 1 MHz 系统定时器（外设寄存器 + GPU 中断）；
//! virt 没有这个外设，改用 ARM 架构自带的 generic timer，由 CP15 系统
//! 寄存器访问，不依赖任何板级外设：
//!
//! | 寄存器 | CP15 编码 | 说明 |
//! |---|---|---|
//! | CNTFRQ | cr14,c0,0 | 计数器频率（Hz） |
//! | CNTPCT | cr14（64 位） | 物理计数器当前值 |
//! | CNTP_TVAL | cr14,c2,0 | 到下次中断的倒计时（tick 数） |
//! | CNTP_CTL | cr14,c2,1 | bit0 ENABLE / bit1 IMASK / bit2 ISTATUS |
//! | CNTP_CVAL | cr14（64 位写） | 绝对比较值 |
//!
//! 中断：物理定时器在 GIC 中固定为 **PPI 30**（见 `gic`）。

use crate::gic;
use crate::klog;
use crate::sync::SpinLock;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// 物理定时器在 GIC 中的 PPI 中断号
pub const TIMER_IRQ: u32 = 30;

/// 节拍间隔：10ms（与 raspi 实现保持一致，调度器按 100Hz 计时）
pub const TICK_INTERVAL_US: u64 = 10_000;

static TICKS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static FREQ: AtomicU64 = AtomicU64::new(0);
static ENABLED: AtomicBool = AtomicBool::new(false);

/// 读 CNTFRQ（计数器频率，Hz）
#[inline]
fn read_freq() -> u64 {
    let v: u32;
    unsafe {
        core::arch::asm!("mrc p15, 0, {0}, c14, c0, 0", out(reg) v, options(nomem, nostack));
    }
    v as u64
}

/// 读 CNTPCT（64 位物理计数器）
#[inline]
fn read_count() -> u64 {
    let lo: u32;
    let hi: u32;
    unsafe {
        core::arch::asm!(
            "mrrc p15, 0, {0}, {1}, c14",
            out(reg) lo, out(reg) hi, options(nomem, nostack)
        );
    }
    ((hi as u64) << 32) | lo as u64
}

/// 写 CNTP_TVAL（相对倒计时）
#[inline]
fn write_tval(v: u32) {
    unsafe {
        core::arch::asm!("mcr p15, 0, {0}, c14, c2, 0", in(reg) v, options(nomem, nostack));
    }
}

/// 写 CNTP_CTL
#[inline]
fn write_ctl(v: u32) {
    unsafe {
        core::arch::asm!("mcr p15, 0, {0}, c14, c2, 1", in(reg) v, options(nomem, nostack));
    }
}

/// 读 CNTP_CTL
#[inline]
fn read_ctl() -> u32 {
    let v: u32;
    unsafe {
        core::arch::asm!("mrc p15, 0, {0}, c14, c2, 1", out(reg) v, options(nomem, nostack));
    }
    v
}

/// 初始化：注册 GIC 中断 + 启动周期比较
/// 每个 tick 的计数器步进（在 init 里算好，中断里不再做 64 位除法）
static STEP: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

pub fn init() {
    let freq = read_freq();
    FREQ.store(freq, Ordering::Release);

    crate::irq::register_handler(TIMER_IRQ, irq_handler);
    klog!("[timer] p1 handler registered");

    // 一次 tick 对应的计数器步进 = freq / 100
    let step = (freq / 100) as u32;
    STEP.store(step, Ordering::Release);
    unsafe {
        write_ctl(0); // 先关，清 ISTATUS
        write_tval(step);
        write_ctl(1); // ENABLE=1, IMASK=0（中断放行）
    }
    klog!("[timer] p2 ctl on, freq = {}", freq);

    gic::enable(TIMER_IRQ);
    klog!("[timer] p3 ppi enabled");
    ENABLED.store(true, Ordering::Release);
    klog!("[timer] generic timer ready, tick 10ms");
}

/// 读单调微秒时间
pub fn time_us() -> u64 {
    let freq = FREQ.load(Ordering::Acquire);
    if freq == 0 {
        // init 前调用（例如早期 klog 计时），退回直接读频率
        let f = read_freq();
        if f == 0 {
            return 0;
        }
        return read_count().saturating_mul(1_000_000) / f;
    }
    read_count().saturating_mul(1_000_000) / freq
}

/// tick 计数
pub fn ticks() -> u64 {
    TICKS.load(Ordering::Acquire)
}

/// 忙等微秒
pub fn delay_us(us: u64) {
    let start = time_us();
    while time_us().wrapping_sub(start) < us {
        core::hint::spin_loop();
    }
}

/// 定时器中断处理（IRQ 上下文）
fn irq_handler() {
    TICKS.fetch_add(1, Ordering::AcqRel);

    // 清 ISTATUS：写 CNTP_CTL 的 ENABLE 位即可清除触发状态，再装下一轮
    // 步进量在 init 时算好，中断里只读，避免走 64 位除法
    let step = STEP.load(Ordering::Acquire);
    unsafe {
        write_ctl(0);
        write_tval(step);
        write_ctl(1);
    }

    // virt 上调度器未初始化，先不调用（待接多任务时再按板子分叉）
    // crate::scheduler::on_tick();
}
