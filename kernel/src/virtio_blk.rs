//! virtio-mmio 块设备驱动（QEMU `virt` 平台）。
//!
//! 树莓派走 BCM2835 EMMC（见 [`crate::sd`]）；virt 机器没有 SDHCI，磁盘由
//! QEMU 以 virtio-mmio 暴露（`-device virtio-blk-device`）。本驱动实现同一
//! [`kirax_core::fat32::BlockDevice`] 接口，上层 FAT32 / `kir` 加载器不感知后端。
//!
//! **协议**：virtio-mmio v1（32 位 MMIO 寄存器）+ split virtqueue（单队列 0）。
//! 当前为**轮询完成**（不注册 GIC 中断），请求同步下发、轮询 used ring；
//! 特性位全部取默认（不开 SEgMax / BLKSize 协商），扇区固定 512B。
//!
//! 内存布局：队列三段（descriptor table / avail / used）用三个静态数组，
//! 内核 MMU 为 1:1 映射，数组虚拟地址即物理地址，直接写入 virtqueue 描述符。
//!
//! 块请求头（`virtio_blk_outhdr`）：
//! ```text
//! type: u32   0=读 1=写 2=flush
//! reserved: u32
//! sector: u64 扇区号
//! ```

use crate::board::current as b;
use crate::klog;
use crate::sync::SpinLock;
use core::sync::atomic::{AtomicBool, Ordering};

// ---- virtio-mmio 寄存器偏移（virtio-mmio spec v1） ----
const REG_MAGIC: usize = 0x0000;
const REG_VERSION: usize = 0x0004;
const REG_DEVICE_ID: usize = 0x0008;
#[allow(dead_code)] // 协议预留寄存器（中断轮询化后未用），保留规范命名
const REG_VENDOR_ID: usize = 0x000C;
const REG_DEVICE_FEATURES: usize = 0x0100;
const REG_DEVICE_FEATURES_SEL: usize = 0x0104;
const REG_DRIVER_FEATURES: usize = 0x0200;
const REG_DRIVER_FEATURES_SEL: usize = 0x0204;
const REG_QUEUE_SEL: usize = 0x0380;
const REG_QUEUE_NUM: usize = 0x0384;
const REG_QUEUE_DESC_LOW: usize = 0x0390;
const REG_QUEUE_DESC_HIGH: usize = 0x0394;
const REG_QUEUE_AVAIL_LOW: usize = 0x0398;
const REG_QUEUE_AVAIL_HIGH: usize = 0x039C;
const REG_QUEUE_USED_LOW: usize = 0x03A0;
const REG_QUEUE_USED_HIGH: usize = 0x03A4;
const REG_QUEUE_READY: usize = 0x03A8;
const REG_QUEUE_NOTIFY: usize = 0x0400;
#[allow(dead_code)] // 中断轮询化后未用，保留规范命名
const REG_INTERRUPT_STATUS: usize = 0x0448;
#[allow(dead_code)]
const REG_INTERRUPT_ACK: usize = 0x0460;
const REG_STATUS: usize = 0x0500;

/// 设备配置空间起点（block：capacity u64 在 0x1000）
const CFG_CAPACITY: usize = 0x1000;

// ---- Status 状态位 ----
const STATUS_ACKNOWLEDGE: u32 = 1;
const STATUS_DRIVER: u32 = 2;
const STATUS_DRIVER_OK: u32 = 4;
const STATUS_FEATURES_OK: u32 = 8;

// ---- vring descriptor flags ----
const DESC_F_NEXT: u16 = 1;
const DESC_F_WRITE: u16 = 2; // device → driver（IN）

// ---- block request type ----
const BLK_T_READ: u32 = 0;
const BLK_T_WRITE: u32 = 1;

/// 队列深度
const QUEUE_NUM: usize = 16;

/// 虚拟设备 ID：block = 2
const DEVICE_ID_BLOCK: u32 = 2;

#[repr(C)]
struct VringDesc {
    addr: u64,
    len: u32,
    flags: u16,
    next: u16,
}

#[repr(C)]
struct AvailRing {
    flags: u16,
    idx: u16,
    ring: [u16; QUEUE_NUM],
}

#[repr(C)]
struct UsedElem {
    id: u16,
    len: u32,
}

#[repr(C)]
struct UsedRing {
    flags: u16,
    idx: u16,
    ring: [UsedElem; QUEUE_NUM],
}

/// 块请求头（OUT 描述符）
#[repr(C)]
struct BlkReq {
    type_: u32,
    reserved: u32,
    sector: u64,
}

// ---- 静态队列内存（1:1 映射，地址即物理地址） ----
static DESC: SpinLock<[VringDesc; QUEUE_NUM]> = SpinLock::new([const {
    VringDesc {
        addr: 0,
        len: 0,
        flags: 0,
        next: 0,
    }
}; QUEUE_NUM]);
static AVAIL: SpinLock<AvailRing> = SpinLock::new(AvailRing {
    flags: 0,
    idx: 0,
    ring: [0; QUEUE_NUM],
});
static USED: SpinLock<UsedRing> = SpinLock::new(UsedRing {
    flags: 0,
    idx: 0,
    ring: [const { UsedElem { id: 0, len: 0 } }; QUEUE_NUM],
});

/// 单请求复用的请求头 / 状态字节（轮询同步，不会并发）
static REQ: SpinLock<BlkReq> = SpinLock::new(BlkReq {
    type_: 0,
    reserved: 0,
    sector: 0,
});
static STATUS_BYTE: SpinLock<u8> = SpinLock::new(0);

static READY: AtomicBool = AtomicBool::new(false);
static CAPACITY_SECTORS: SpinLock<u64> = SpinLock::new(0);

#[inline]
unsafe fn reg(off: usize) -> *mut u32 {
    (b::VIRTIO_MMIO_BASE + off) as *mut u32
}

#[inline]
unsafe fn rd(off: usize) -> u32 {
    core::ptr::read_volatile(reg(off))
}

#[inline]
unsafe fn wr(off: usize, v: u32) {
    core::ptr::write_volatile(reg(off), v);
}

#[inline]
fn phys<T>(v: *const T) -> u32 {
    v as usize as u32
}

fn probe() -> bool {
    unsafe {
        rd(REG_MAGIC) == 0x7472_6976
            && rd(REG_VERSION) == 1
            && rd(REG_DEVICE_ID) == DEVICE_ID_BLOCK
    }
}

/// 初始化 virtio-blk：协商 → 建队列 → DRIVER_OK
pub fn init() -> Result<(), &'static str> {
    if !probe() {
        klog!("[virtio-blk] 未探测到 virtio-mmio block 设备");
        return Err("virtio-blk 未找到");
    }

    unsafe {
        // 1. ACKNOWLEDGE | DRIVER
        wr(REG_STATUS, STATUS_ACKNOWLEDGE | STATUS_DRIVER);

        // 2. 特性协商：读两段 device features，不打开任何可选位，写 0
        wr(REG_DEVICE_FEATURES_SEL, 0);
        let _feat0 = rd(REG_DEVICE_FEATURES);
        wr(REG_DEVICE_FEATURES_SEL, 1);
        let _feat1 = rd(REG_DEVICE_FEATURES);
        wr(REG_DRIVER_FEATURES_SEL, 0);
        wr(REG_DRIVER_FEATURES, 0);
        wr(REG_DRIVER_FEATURES_SEL, 1);
        wr(REG_DRIVER_FEATURES, 0);

        // 3. 特性协商完成
        wr(REG_STATUS, STATUS_ACKNOWLEDGE | STATUS_DRIVER | STATUS_FEATURES_OK);

        // 4. 配置队列 0：三段物理地址写入 modern 地址寄存器
        wr(REG_QUEUE_SEL, 0);
        wr(REG_QUEUE_NUM, QUEUE_NUM as u32);
        let desc = DESC.lock();
        let avail = AVAIL.lock();
        let used = USED.lock();
        wr(REG_QUEUE_DESC_LOW, phys(desc.as_ptr()));
        wr(REG_QUEUE_DESC_HIGH, 0);
        wr(REG_QUEUE_AVAIL_LOW, phys(&*avail as *const AvailRing));
        wr(REG_QUEUE_AVAIL_HIGH, 0);
        wr(REG_QUEUE_USED_LOW, phys(&*used as *const UsedRing));
        wr(REG_QUEUE_USED_HIGH, 0);
        wr(REG_QUEUE_READY, 1);
        drop(used);
        drop(avail);
        drop(desc);

        // 5. DRIVER_OK
        wr(REG_STATUS, STATUS_ACKNOWLEDGE | STATUS_DRIVER | STATUS_FEATURES_OK | STATUS_DRIVER_OK);

        // 6. 读容量（配置空间 u64 小端）
        let cap_lo = rd(CFG_CAPACITY);
        let cap_hi = rd(CFG_CAPACITY + 4);
        *CAPACITY_SECTORS.lock() = ((cap_hi as u64) << 32) | cap_lo as u64;
    }

    READY.store(true, Ordering::Release);
    klog!(
        "[virtio-blk] 队列就绪，容量 {} 扇区（{} MB）",
        *CAPACITY_SECTORS.lock(),
        *CAPACITY_SECTORS.lock() * 512 / (1024 * 1024)
    );
    Ok(())
}

pub fn is_ready() -> bool {
    READY.load(Ordering::Acquire)
}

/// 一次同步扇区传输。`buf` 必须为 512B；`write` 决定方向。
fn transfer(lba: u64, buf: &mut [u8], write: bool) -> Result<(), &'static str> {
    if buf.len() < 512 {
        return Err("缓冲区不足 512B");
    }

    let mut desc = DESC.lock();
    let mut avail = AVAIL.lock();
    let used = USED.lock();
    let mut req = REQ.lock();
    let mut st = STATUS_BYTE.lock();

    // 组装请求头
    req.type_ = if write { BLK_T_WRITE } else { BLK_T_READ };
    req.reserved = 0;
    req.sector = lba;
    *st = 0;

    // 描述符链：0=header(OUT) → 1=data(方向) → 2=status(IN)
    let req_addr = phys(&*req as *const BlkReq);
    let buf_addr = phys(buf.as_ptr());
    let st_addr = phys(&*st as *const u8);

    desc[0] = VringDesc {
        addr: req_addr as u64,
        len: 16,
        flags: DESC_F_NEXT,
        next: 1,
    };
    desc[1] = VringDesc {
        addr: buf_addr as u64,
        len: 512,
        flags: if write { 0 } else { DESC_F_WRITE },
        next: 2,
    };
    desc[2] = VringDesc {
        addr: st_addr as u64,
        len: 1,
        flags: DESC_F_WRITE,
        next: 0,
    };

    // 记录提交前的 used 下标；avail 提交
    let old_used = used.idx;
    let avail_idx = avail.idx as usize;
    avail.ring[avail_idx % QUEUE_NUM] = 0;
    avail.idx = (avail.idx.wrapping_add(1)) as u16;

    // 内存屏障：先刷队列描述符，再通知设备（ARMv7 DMB ISH）
    unsafe { core::arch::asm!("dmb ish", options(nostack, nomem)) };

    unsafe { wr(REG_QUEUE_NOTIFY, 0) };

    // 轮询 used ring 递增
    let mut spins = 0u32;
    while used.idx == old_used {
        spins += 1;
        if spins > 10_000_000 {
            return Err("virtio-blk 传输超时");
        }
        core::hint::spin_loop();
    }

    // 取最新完成项（设备在 used.idx 前一项写完成）
    let done = (used.idx.wrapping_sub(1)) as usize;
    let elem = &used.ring[done % QUEUE_NUM];
    if elem.id != 0 {
        return Err("virtio-blk 完成项 ID 不匹配");
    }
    if *st != 0 {
        return Err("virtio-blk 设备报告错误状态");
    }
    Ok(())
}

/// 块设备适配（供 FAT32 / `kir` 挂载）
pub struct VirtioBlkDevice;

impl kirax_core::fat32::BlockDevice for VirtioBlkDevice {
    fn read_sectors(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), &'static str> {
        let n = buf.len() / 512;
        for i in 0..n {
            transfer(lba + i as u64, &mut buf[i * 512..(i + 1) * 512], false)?;
        }
        Ok(())
    }

    fn write_sectors(&mut self, lba: u64, buf: &[u8]) -> Result<(), &'static str> {
        let n = buf.len() / 512;
        for i in 0..n {
            let chunk = &buf[i * 512..(i + 1) * 512];
            // transfer 需要可变引用；写方向数据由 guest → device，借用安全
            let mut tmp: [u8; 512] = [0; 512];
            tmp.copy_from_slice(chunk);
            transfer(lba + i as u64, &mut tmp, true)?;
        }
        Ok(())
    }

    fn sector_size(&self) -> u16 {
        512
    }
}
