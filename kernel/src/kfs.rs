//! KiraFS：KiraX OS 自己的极简只读文件系统。
//!
//! 磁盘镜像由 QEMU 以 fw_cfg 文件的形式提供（`-fw_cfg name=opt/kirax/fs,file=...`），
//! 固件配置接口在 `0x0902_0000` 上，通过 selector + data 端口逐字节读取。
//! 走这条通路的原因：fw_cfg 的读路径已经被 ramfb 显存初始化验证过，不依赖任何
//! DMA 队列；virtio-blk 的请求队列本身是通的（设备能解析描述符、回 512 字节长度
//! 和 0 状态），但设备写进内存的数据在 CPU 侧读出来全是 0，属于传输层遗留问题，
//! 单独排查之后再让 kfs 切回真正的块设备。
//!
//! 镜像格式：
//!
//! ```text
//! 扇区 0   超级块 + 目录
//!   0x00  "KXFS"      魔数
//!   0x04  version     u32 当前为 1
//!   0x08  count       u32 条目数
//!   0x0C  data_lba    u32 第一个数据扇区
//!   0x10  条目[0]     32 字节一项
//!           name[24]  文件名（NUL 补齐，ASCII）
//!           lba   u32 起始扇区
//!           size  u32 字节数
//! 扇区 N   文件内容，按目录顺序紧密排列
//! ```

/// 单扇区目录最多容纳的条目数
pub const MAX_ENTRIES: usize = 15;
const ENTRY_SIZE: usize = 32;
const DIR_OFFSET: usize = 16;
const MAGIC: &[u8; 4] = b"KXFS";

/// 镜像上限：64KB，够放几十个源码/文本文件
pub const IMAGE_MAX: usize = 64 * 1024;

// ---- fw_cfg 端口 ----
const CFG_SIGNATURE: u16 = 0x0000;

use crate::ramfb::{read_be16, read_be32, read_u8, select, FW_CFG_FILE_DIR};

/// 目录项
#[derive(Clone, Copy)]
pub struct Entry {
    pub name: [u8; 24],
    pub lba: u32,
    pub size: u32,
}

impl Entry {
    pub fn name_str(&self) -> &str {
        let end = self.name.iter().position(|&c| c == 0).unwrap_or(24);
        core::str::from_utf8(&self.name[..end]).unwrap_or("?")
    }
}

static mut IMAGE: [u8; IMAGE_MAX] = [0; IMAGE_MAX];
static mut IMAGE_LEN: usize = 0;
static mut ENTRIES: [Entry; MAX_ENTRIES] = [Entry {
    name: [0; 24],
    lba: 0,
    size: 0,
}; MAX_ENTRIES];
static mut COUNT: usize = 0;

/// 在 fw_cfg 文件目录里找 `name`，返回 (selector, size)
fn find_file(name: &[u8]) -> Option<(u16, u32)> {
    select(FW_CFG_FILE_DIR);
    let count = read_be32() as usize;
    if count == 0 || count > 128 {
        return None;
    }
    for _ in 0..count {
        let size = read_be32();
        let key = read_be16();
        let _reserved = read_be16();
        let mut buf = [0u8; 56];
        for b in buf.iter_mut() {
            *b = read_u8();
        }
        let len = name.len();
        if len < buf.len() && buf[len] == 0 && &buf[..len] == name {
            // fw_cfg 目录里的 select 值已经含 0x0020 基址，不能再加一次
            return Some((key, size));
        }
    }
    None
}

/// 把镜像从 fw_cfg 读进内核缓冲
fn load_image() -> Result<usize, &'static str> {
    select(CFG_SIGNATURE);
    let sig: [u8; 4] = [read_u8(), read_u8(), read_u8(), read_u8()];
    if &sig != b"QEMU" {
        return Err("fw_cfg 不可用");
    }

    let (key, size) = find_file(b"opt/kirax/fs").ok_or("fw_cfg 里没有 opt/kirax/fs")?;
    crate::klog!("[kfs] fw_cfg file key {:#x} size {}", key, size);
    if size as usize > IMAGE_MAX {
        return Err("镜像超过 64KB 上限");
    }
    select(key);
    unsafe {
        for i in 0..size as usize {
            IMAGE[i] = read_u8();
        }
        IMAGE_LEN = size as usize;
    }
    Ok(size as usize)
}

/// 挂载：读镜像并解析目录，返回条目数
pub fn mount() -> Result<usize, &'static str> {
    let len = load_image()?;
    let img = unsafe { &IMAGE[..len] };

    crate::klog!(
        "[kfs] image len {} head {:02x} {:02x} {:02x} {:02x}",
        len, img[0], img[1], img[2], img[3]
    );
    if img.len() < 512 || &img[0..4] != MAGIC {
        return Err("KiraFS 魔数不匹配");
    }
    let count = u32::from_le_bytes([img[8], img[9], img[10], img[11]]) as usize;
    let data_lba = u32::from_le_bytes([img[12], img[13], img[14], img[15]]) as usize;
    if count > MAX_ENTRIES {
        return Err("KiraFS 目录条目过多");
    }

    unsafe {
        COUNT = count;
        for i in 0..count {
            let off = DIR_OFFSET + i * ENTRY_SIZE;
            if off + ENTRY_SIZE > img.len() {
                return Err("目录越界");
            }
            let mut name = [0u8; 24];
            name.copy_from_slice(&img[off..off + 24]);
            let lba = u32::from_le_bytes([img[off + 24], img[off + 25], img[off + 26], img[off + 27]]);
            let size = u32::from_le_bytes([img[off + 28], img[off + 29], img[off + 30], img[off + 31]]);
            ENTRIES[i] = Entry { name, lba, size };
        }
        let _ = data_lba;
    }
    Ok(count)
}

pub fn count() -> usize {
    unsafe { COUNT }
}

pub fn entry(i: usize) -> Option<Entry> {
    unsafe {
        if i < COUNT {
            Some(ENTRIES[i])
        } else {
            None
        }
    }
}

/// 读文件内容到 `buf`，返回实际字节数
pub fn read_file(i: usize, buf: &mut [u8]) -> Result<usize, &'static str> {
    let e = entry(i).ok_or("目录下标越界")?;
    let size = e.size as usize;
    let want = size.min(buf.len());
    unsafe {
        let start = e.lba as usize * 512;
        if start + want > IMAGE_LEN {
            return Err("文件越界");
        }
        buf[..want].copy_from_slice(&IMAGE[start..start + want]);
    }
    Ok(want)
}
