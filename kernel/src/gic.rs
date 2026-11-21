//! GICv2 通用中断控制器 —— QEMU `virt` 平台。
//!
//! 树莓派用 BCM legacy + ARM-local 两级控制器；virt 用 ARM 标准 GICv2，
//! 由分发器（Distributor）与 CPU 接口（CPU Interface）两部分组成：
//!
//! - **Distributor**（`board::virt::GIC_DIST_BASE`，0x08001000）
//!   全局中断使能、优先级、目标 CPU、触发方式。SPI（32..）与 PPI（16..31）
//!   都在这里配置。
//! - **CPU Interface**（`board::virt::GIC_CPU_BASE`，0x08001000 + 0x1000）
//!   中断应答（IAR 读取中断号）与结束（EOIR）、优先级屏蔽、CPU 使能。
//!
//! 中断号约定（GIC 标准）：
//! - 0..15   SGI（软件中断，核间）
//! - 16..31  PPI（私有外设中断，每核独立；generic timer 在 30）
//! - 32..    SPI（共享外设中断）
//!
//! 本模块只负责控制器本身；中断号到处理函数的分发表在 `irq`。

use crate::board::current as b;

// ---- Distributor 寄存器组相对偏移 ----
const GICD_CTLR: usize = 0x000;
const GICD_ISENABLER: usize = 0x100;
const GICD_ICENABLER: usize = 0x180;
const GICD_IPRIORITYR: usize = 0x400;
const GICD_ITARGETSR: usize = 0x800;
const GICD_ICFGR: usize = 0xC00;

// ---- CPU Interface 寄存器组相对偏移 ----
const GICC_CTLR: usize = 0x000;
const GICC_PMR: usize = 0x004;
const GICC_IAR: usize = 0x00C;
const GICC_EOIR: usize = 0x010;

/// IAR 中「无中断待处理」的哨兵值（GIC 规范：1023 及以上的 ID 表示伪中断）。
const SPURIOUS_ID: u32 = 1023;

#[inline]
fn dist_reg(off: usize) -> *mut u32 {
    (b::GIC_DIST_BASE + off) as *mut u32
}

#[inline]
fn cpu_reg(off: usize) -> *mut u32 {
    (b::GIC_CPU_BASE + off) as *mut u32
}

#[inline]
unsafe fn read(reg: *mut u32) -> u32 {
    core::ptr::read_volatile(reg)
}

#[inline]
unsafe fn write(reg: *mut u32, v: u32) {
    core::ptr::write_volatile(reg, v);
}

/// 初始化 GICv2 并打开 CPU 接口。
///
/// 步骤（ARM GIC 架构手册的标准上电序列）：
/// 1. 关分发器与 CPU 接口，处于已知关闭状态
/// 2. 全部中断设为最低优先级（0xA0）并路由到 CPU0
/// 3. 打开 CPU 接口：优先级屏蔽阈值拉到最低（0xFF 全放行）、CPU 使能
/// 4. 打开分发器
pub fn init() {
    unsafe {
        // 1. 先关
        write(dist_reg(GICD_CTLR), 0);
        write(cpu_reg(GICC_CTLR), 0);

        // 2. 优先级与目标核（按 4 字节一组，覆盖到 ID 0..287 足够 virt 使用）
        for i in 0..64usize {
            write(dist_reg(GICD_IPRIORITYR + i * 4), 0xA0A0_A0A0);
            write(dist_reg(GICD_ITARGETSR + i * 4), 0x0101_0101);
        }

        // 3. CPU 接口：全放行 + 使能
        write(cpu_reg(GICC_PMR), 0xFF);
        write(cpu_reg(GICC_CTLR), 1);

        // 4. 打开分发器
        write(dist_reg(GICD_CTLR), 1);
    }
    crate::klog!("[gic] GICv2 distributor @{:#x} + cpu interface @{:#x}",
        b::GIC_DIST_BASE, b::GIC_CPU_BASE);
}

/// 使能单个中断（写 ISENABLER 对应位；对 PPI/SPI 通用）。
pub fn enable(irq: u32) {
    let idx = (irq / 32) as usize;
    let bit = 1u32 << (irq % 32);
    unsafe { write(dist_reg(GICD_ISENABLER + idx * 4), bit) };
}

/// 关闭单个中断。
pub fn disable(irq: u32) {
    let idx = (irq / 32) as usize;
    let bit = 1u32 << (irq % 32);
    unsafe { write(dist_reg(GICD_ICENABLER + idx * 4), bit) };
}

/// 配置上升沿触发（ICFGR 每个中断占 2 位，1=边沿，0=电平）。
pub fn set_edge_triggered(irq: u32) {
    let idx = (irq / 16) as usize;
    let shift = (irq % 16) * 2;
    unsafe {
        let reg = dist_reg(GICD_ICFGR + 4 + idx * 4);
        let v = read(reg);
        write(reg, v | (1 << shift));
    }
}

/// 应答：读 IAR 取中断号。返回 `None` 表示无中断（伪中断）。
pub fn ack() -> Option<u32> {
    let id = unsafe { read(cpu_reg(GICC_IAR)) };
    if id >= SPURIOUS_ID {
        None
    } else {
        Some(id)
    }
}

/// 结束：写 EOIR 通知控制器处理完成。
pub fn eoi(irq: u32) {
    unsafe { write(cpu_reg(GICC_EOIR), irq) };
}
