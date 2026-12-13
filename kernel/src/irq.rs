//! 中断控制器适配层。
//!
//! - **raspi**（默认）：BCM2836 双控制器（legacy BCM2835 + ARM-local）
//! - **virt**（`--features board_virt`）：ARM 标准 GICv2（见 `gic`）
//!
//! 上层（timer / 驱动 / 调度器）只使用本模块的 `register_handler`、
//! `enable_gpu_irq`、`handle_current_irq` 等接口，不感知具体控制器。

/// 中断处理函数类型
pub type IrqHandler = fn();

#[cfg(feature = "board_virt")]
mod virt_backend {
    use super::IrqHandler;
    use crate::klog;
    use crate::sync::SpinLock;

    /// 处理表（virt 用 GIC 中断号，覆盖 0..63 足够 PPI + 常用 SPI）
    #[no_mangle]
    pub static STAGE: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

    static HANDLERS: SpinLock<[Option<IrqHandler>; 64]> = SpinLock::new([None; 64]);

    pub fn init() {
        crate::gic::init();
        klog!("[irq] GICv2 back-end ready");
    }

    pub fn register_handler(irq: u32, handler: IrqHandler) {
        let mut h = HANDLERS.lock();
        if (irq as usize) < h.len() {
            h[irq as usize] = Some(handler);
        }
    }

    pub fn enable_gpu_irq(irq: u32) {
        crate::gic::enable(irq);
    }

    pub fn disable_gpu_irq(irq: u32) {
        crate::gic::disable(irq);
    }

    /// 无锁裸串口打点：不经过 klog、不抢任何锁，中断里也能安全输出
    #[inline]
    fn raw_putc(c: u8) {
        unsafe {
            let dr = 0x0900_0000 as *mut u32;
            let fr = 0x0900_0018 as *mut u32;
            let mut n = 0u32;
            while (core::ptr::read_volatile(fr) & (1 << 5)) != 0 && n < 200_000 {
                n += 1;
            }
            core::ptr::write_volatile(dr, c as u32);
        }
    }

    pub fn raw_tag(tag: u8, v: u32) {
        raw_putc(tag);
        raw_putc(b'=');
        for i in (0..8).rev() {
            let d = ((v >> (i * 4)) & 0xF) as u8;
            raw_putc(if d < 10 { b'0' + d } else { b'a' + d - 10 });
        }
        raw_putc(b' ');
    }

    pub fn handle_current_irq() {
        use core::sync::atomic::Ordering::Relaxed;
        // 一次 IRQ 可能排队多个源：循环应答直到 IAR 返回伪中断（1023）
        loop {
            let id = match crate::gic::ack() {
                Some(v) => v,
                None => break, // 伪中断，本次 IRQ 处理完
            };
            STAGE.store(0x100 | id, Relaxed);
            {
                let handlers = HANDLERS.lock();
                let h = handlers[id as usize];
                drop(handlers);
                match h {
                    Some(f) => f(),
                    None => {}
                }
            }
            crate::gic::eoi(id);
            STAGE.store(0x300 | id, Relaxed);
        }
    }
}

#[cfg(not(feature = "board_virt"))]
mod raspi_backend {
    //! BCM2836 双控制器实现（树莓派 2/3）。
    //!
    //! 1. **legacy（BCM2835 中断控制器）**，基址 0x3F00_B200：
    //!    管理所有 GPU/外设中断（定时器、USB、SD、GPIO 等），分 3 组 pending 寄存器。
    //! 2. **ARM-local（BCM2836 新增）**，基址 0x4000_0000：
    //!    管理 4 核本地中断（本地定时器、邮筒、全局/通用定时器），
    //!    以及 GPU 中断到具体核的路由。
    //!
    //! 中断流向：外设 → legacy → GPU Interrupt Routing → ARM-local → CPU IRQ 线。

    use super::IrqHandler;
    use crate::klog;
    use crate::sync::SpinLock;

    /// legacy 中断控制器寄存器
    const LEGACY_BASE: usize = 0x3F00_B200;
    #[allow(dead_code)]
    const IRQ_BASIC_PENDING: *mut u32 = (LEGACY_BASE + 0x200) as *mut u32;
    const IRQ_PENDING_1: *mut u32 = (LEGACY_BASE + 0x204) as *mut u32;
    const IRQ_PENDING_2: *mut u32 = (LEGACY_BASE + 0x208) as *mut u32;
    const IRQ_ENABLE_1: *mut u32 = (LEGACY_BASE + 0x210) as *mut u32;
    const IRQ_ENABLE_2: *mut u32 = (LEGACY_BASE + 0x214) as *mut u32;
    const IRQ_ENABLE_BASIC: *mut u32 = (LEGACY_BASE + 0x218) as *mut u32;
    const IRQ_DISABLE_1: *mut u32 = (LEGACY_BASE + 0x21C) as *mut u32;
    const IRQ_DISABLE_2: *mut u32 = (LEGACY_BASE + 0x220) as *mut u32;

    /// ARM-local 寄存器
    const LOCAL_BASE: usize = 0x4000_0000;
    /// 核 0 中断源（读：哪类中断到达本核）
    const CORE0_IRQ_SOURCE: *mut u32 = (LOCAL_BASE + 0x20) as *mut u32;
    /// GPU 中断路由（每 2 位一组，选择接收核）
    const GPU_INTERRUPT_ROUTING: *mut u32 = (LOCAL_BASE + 0x08) as *mut u32;

    /// 处理表（GPU IRQ 0..63）
    static HANDLERS: SpinLock<[Option<IrqHandler>; 64]> = SpinLock::new([None; 64]);

    /// 初始化：清中断、路由 GPU 中断到核 0
    pub fn init() {
        unsafe {
            // 关闭全部 legacy 中断（安全起点）
            core::ptr::write_volatile(IRQ_DISABLE_1, 0xFFFF_FFFF);
            core::ptr::write_volatile(IRQ_DISABLE_2, 0xFFFF_FFFF);
            core::ptr::write_volatile(IRQ_ENABLE_BASIC, 0);

            // GPU 中断全部路由到核 0
            core::ptr::write_volatile(GPU_INTERRUPT_ROUTING, 0);
        }
    }

    /// 注册 GPU 中断处理函数
    pub fn register_handler(irq: u32, handler: IrqHandler) {
        let mut h = HANDLERS.lock();
        if (irq as usize) < h.len() {
            h[irq as usize] = Some(handler);
        }
    }

    /// 使能某个 GPU 中断
    pub fn enable_gpu_irq(irq: u32) {
        unsafe {
            match irq {
                0..=31 => core::ptr::write_volatile(IRQ_ENABLE_1, 1 << irq),
                32..=63 => core::ptr::write_volatile(IRQ_ENABLE_2, 1 << (irq - 32)),
                _ => {}
            }
        }
    }

    /// 关闭某个 GPU 中断
    pub fn disable_gpu_irq(irq: u32) {
        unsafe {
            match irq {
                0..=31 => core::ptr::write_volatile(IRQ_DISABLE_1, 1 << irq),
                32..=63 => core::ptr::write_volatile(IRQ_DISABLE_2, 1 << (irq - 32)),
                _ => {}
            }
        }
    }

    /// 当前核 IRQ 处理入口（由异常分发调用）
    pub fn handle_current_irq() {
        unsafe {
            // 1. 读 ARM-local 核中断源
            let src = core::ptr::read_volatile(CORE0_IRQ_SOURCE);

            // 2. GPU 中断位：legacy pending1/pending2 精确定位
            if src & 0xFF != 0 {
                let p1 = core::ptr::read_volatile(IRQ_PENDING_1);
                let p2 = core::ptr::read_volatile(IRQ_PENDING_2);
                for bit in 0..32u32 {
                    if p1 & (1 << bit) != 0 {
                        dispatch_gpu(bit);
                    }
                }
                for bit in 0..32u32 {
                    if p2 & (1 << bit) != 0 {
                        dispatch_gpu(32 + bit);
                    }
                }
            }

            // 3. 本地中断（mailbox / 本地定时器）——预留
        }
    }

    fn dispatch_gpu(irq: u32) {
        let handlers = HANDLERS.lock();
        if let Some(h) = handlers[irq as usize] {
            // 调用时不能持锁，防重入死锁
            drop(handlers);
            h();
        } else {
            klog!("[irq] 未注册的 GPU IRQ #{}", irq);
        }
    }
}

#[cfg(feature = "board_virt")]
pub use virt_backend::{disable_gpu_irq, enable_gpu_irq, handle_current_irq, init, register_handler, STAGE};

/// 中断推进到哪一阶段（主线程读，兼作保活）
pub fn stage() -> u32 {
    STAGE.load(core::sync::atomic::Ordering::Relaxed)
}

#[cfg(not(feature = "board_virt"))]
pub use raspi_backend::{disable_gpu_irq, enable_gpu_irq, handle_current_irq, init, register_handler};
