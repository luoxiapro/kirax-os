//! QEMU `virt` 的 ramfb 帧缓冲后端。
//!
//! ## 为什么走 ramfb
//!
//! `-M virt` 没有 PL111 之类的 LCD 控制器，也没有 raspi 的 mailbox。
//! QEMU 给 `virt` 提供的标准出图方式是 ramfb：
//!
//! 1. 内核自己准备一块 RAM 当显存
//! 2. 通过 fw_cfg 把「显存物理地址 / 宽 / 高 / 像素格式」写进 `etc/ramfb`
//! 3. QEMU 按这份配置直接扫描这块内存，把像素画到窗口里
//!
//! 所以整条链路是：我们写像素 -> QEMU 读同一块内存 -> 窗口显示。
//! 不需要 virtio 队列、不需要中断、也不需要任何 GPU 命令流。
//!
//! ## fw_cfg 寄存器（virt 上是 big-endian MMIO）
//!
//! | 偏移 | 名称     | 作用                        |
//! |------|----------|-----------------------------|
//! | 0x00 | DATA     | 按字节顺序读/写选中条目      |
//! | 0x08 | SELECTOR | 选择条目编号（16 位 BE）      |
//! | 0x10 | DMA      | 本模块不用（走逐字节）        |
//!
//! 找条目编号的办法是先读 `FW_CFG_FILE_DIR`（编号 0x0019）：
//! 开头 4 字节是条目个数，之后每个条目 64 字节：
//! `size(4) + select(2) + reserved(2) + name(56)`。

use core::ptr;
use core::sync::atomic::{AtomicI32, AtomicU32, AtomicU8, Ordering};
use crate::font8x16;

/// fw_cfg MMIO 基址（QEMU virt 固定）
const FW_CFG_BASE: usize = 0x0902_0000;
const FW_CFG_DATA: usize = FW_CFG_BASE;
const FW_CFG_SELECTOR: usize = FW_CFG_BASE + 0x08;
const FW_CFG_DMA: usize = FW_CFG_BASE + 0x10;

/// 文件目录条目编号
pub(crate) const FW_CFG_FILE_DIR: u16 = 0x0019;
/// 每个目录条目固定 64 字节
const DIR_ENTRY_SIZE: usize = 64;

/// 显存物理地址：放在 1 GB RAM 的高端，避开内核与堆
pub const FB_ADDR: usize = 0x5000_0000;
pub const FB_W: u32 = 1024;
pub const FB_H: u32 = 768;
pub const FB_STRIDE: u32 = FB_W * 4;

// ---------------------------------------------------------------------------
// fw_cfg 基础读写
// ---------------------------------------------------------------------------

pub(crate) fn select(key: u16) {
    unsafe {
        ptr::write_volatile(FW_CFG_SELECTOR as *mut u16, key.to_be());
    }
}

pub(crate) fn read_u8() -> u8 {
    unsafe { ptr::read_volatile(FW_CFG_DATA as *const u8) }
}

fn write_u8(v: u8) {
    unsafe {
        ptr::write_volatile(FW_CFG_DATA as *mut u8, v);
    }
}

pub(crate) fn read_be32() -> u32 {
    let mut v = 0u32;
    for _ in 0..4 {
        v = (v << 8) | read_u8() as u32;
    }
    v
}

pub(crate) fn read_be16() -> u16 {
    let mut v = 0u16;
    for _ in 0..2 {
        v = (v << 8) | read_u8() as u16;
    }
    v
}

/// 在 fw_cfg 文件目录里找条目，返回它的 selector 编号
fn find_file(name: &[u8]) -> Option<u16> {
    select(FW_CFG_FILE_DIR);
    let count = read_be32() as usize;
    if count == 0 || count > 128 {
        return None;
    }

    for _ in 0..count {
        let _size = read_be32();
        let key = read_be16();
        let _reserved = read_be16();

        // 名字最多 55 字节 + 结尾 NUL
        let mut buf = [0u8; 56];
        for b in buf.iter_mut() {
            *b = read_u8();
        }

        let len = name.len();
        if len < buf.len() && buf[len] == 0 && &buf[..len] == name {
            return Some(key);
        }
    }
    None
}

/// fw_cfg DMA 描述符（字段 big-endian，16 字节对齐）
#[repr(C, align(16))]
struct DmaAccess {
    control: u32,
    length: u32,
    address: u64,
}

static mut DMA_ACCESS: DmaAccess = DmaAccess {
    control: 0,
    length: 0,
    address: 0,
};

/// ramfb 配置结构的暂存区（DMA 需要它位于可访问 RAM）
static mut CONFIG_BUF: [u8; 28] = [0u8; 28];

// ---------------------------------------------------------------------------
// 显存访问
// ---------------------------------------------------------------------------

#[inline]
fn put_pixel(x: u32, y: u32, color: u32) {
    if x >= FB_W || y >= FB_H {
        return;
    }
    let off = (y * FB_W + x) as usize;
    unsafe {
        ptr::write_volatile((FB_ADDR as *mut u32).add(off), color);
    }
}

/// 填充矩形（右开区间）
pub fn fill_rect(x: u32, y: u32, w: u32, h: u32, color: u32) {
    let x1 = core::cmp::min(x + w, FB_W);
    let y1 = core::cmp::min(y + h, FB_H);
    let mut yy = y;
    while yy < y1 {
        let mut xx = x;
        while xx < x1 {
            put_pixel(xx, yy, color);
            xx += 1;
        }
        yy += 1;
    }
}

/// 画 1 像素宽的矩形边框
pub fn stroke_rect(x: u32, y: u32, w: u32, h: u32, color: u32) {
    fill_rect(x, y, w, 1, color);
    fill_rect(x, y + h - 1, w, 1, color);
    fill_rect(x, y, 1, h, color);
    fill_rect(x + w - 1, y, 1, h, color);
}

/// 在指定位置绘制一个字符（变宽点阵），返回该字符的步进宽度
pub fn draw_char(x: u32, y: u32, ch: u8, color: u32) -> u32 {
    let idx = if ch >= font8x16::FIRST_CHAR && ch <= 126 {
        (ch - font8x16::FIRST_CHAR) as usize
    } else {
        (b'?' as u8 - font8x16::FIRST_CHAR) as usize
    };
    let glyph = &font8x16::GLYPHS[idx];
    let adv = font8x16::ADVANCE[idx] as u32;

    for row in 0..font8x16::GLYPH_H {
        let bits = glyph[row as usize];
        if bits == 0 {
            continue;
        }
        for col in 0..adv {
            if bits & (1 << (15 - col)) != 0 {
                put_pixel(x + col, y + row, color);
            }
        }
    }
    adv
}

/// 绘制字符串，返回绘制完成后的 x 坐标
pub fn draw_str(x: u32, y: u32, text: &str, color: u32) -> u32 {
    let mut cx = x;
    for b in text.bytes() {
        cx += draw_char(cx, y, b, color);
    }
    cx
}

/// 文字宽度（像素）
pub fn text_width(text: &str) -> u32 {
    let mut w = 0u32;
    for b in text.bytes() {
        let idx = if b >= font8x16::FIRST_CHAR && b <= 126 {
            (b - font8x16::FIRST_CHAR) as usize
        } else {
            (b'?' as u8 - font8x16::FIRST_CHAR) as usize
        };
        w += font8x16::ADVANCE[idx] as u32;
    }
    w
}

// ---------------------------------------------------------------------------
// 初始化
// ---------------------------------------------------------------------------

/// 把显存配置写入 fw_cfg，让 QEMU 开始扫描这块内存
pub fn init() -> Result<(), &'static str> {
    // 1. 先把显存清零，避免显示上电残留的随机内容
    unsafe {
        ptr::write_bytes(FB_ADDR as *mut u8, 0, (FB_STRIDE * FB_H) as usize);
    }

    // 2. 找到 etc/ramfb 条目
    let key = match find_file(b"etc/ramfb") {
        Some(k) => k,
        None => return Err("fw_cfg: etc/ramfb not found (QEMU 需要 -device ramfb)"),
    };

    // 3. 组装 28 字节配置结构（字段全部 big-endian）
    let mut cfg = [0u8; 28];
    cfg[0..8].copy_from_slice(&(FB_ADDR as u64).to_be_bytes());
    // fourcc 是数值 0x34325258（fourcc_code('X','R','2','4')），字段按大端存
    cfg[8..12].copy_from_slice(&0x3432_5258u32.to_be_bytes());
    cfg[12..16].copy_from_slice(&0u32.to_be_bytes()); // flags
    cfg[16..20].copy_from_slice(&FB_W.to_be_bytes());
    cfg[20..24].copy_from_slice(&FB_H.to_be_bytes());
    cfg[24..28].copy_from_slice(&FB_STRIDE.to_be_bytes());

    // 4. 逐个尝试 control 组合，用读回结果判定哪种被 QEMU 接受
    unsafe {
        CONFIG_BUF.copy_from_slice(&cfg);
    }
    let len = cfg.len() as u32;
    let candidates: [u32; 6] = [
        (len << 16) | 0x08 | 0x10,
        (len << 16) | 0x10,
        (len << 16) | 0x08,
        len << 16,
        0x08 | 0x10,
        0x10,
    ];
    for (idx, ctl) in candidates.iter().enumerate() {
        unsafe {
            let acc = &mut DMA_ACCESS;
            acc.control = ctl.to_be();
            acc.length = len.to_be();
            acc.address = (CONFIG_BUF.as_ptr() as u64).to_be();
            core::arch::asm!("dsb sy", "isb", options(nomem, nostack));
            select(key);
            ptr::write_volatile(FW_CFG_DMA as *mut u64, (&DMA_ACCESS as *const DmaAccess as u64).to_be());
            core::arch::asm!("dsb sy", "isb", options(nomem, nostack));
        }
        select(key);
        let mut back = [0u8; 28];
        for b in back.iter_mut() {
            *b = read_u8();
        }
        let rb_w = u32::from_be_bytes(back[16..20].try_into().unwrap_or([0; 4]));
        crate::klog!("[fb] probe ctl=0x{:x} -> w={}", *ctl as u32, rb_w);
        if rb_w == FB_W {
            crate::klog!("[fb] accepted control = 0x{:x}", *ctl as u32);
            // 再用传统字节写入路径写一遍，对比两种通道
            select(key);
            for b in cfg.iter() {
                write_u8(*b);
            }
            select(key);
            let mut b2 = [0u8; 28];
            for b in b2.iter_mut() {
                *b = read_u8();
            }
            let w2 = u32::from_be_bytes(b2[16..20].try_into().unwrap_or([0; 4]));
            crate::klog!("[fb] byte-write path readback w={}", w2);
            return Ok(());
        }
        let _ = idx;
    }
    return Err("ramfb: 所有 control 组合都未被接受");

    Ok(())
}

// ---------------------------------------------------------------------------
// 桌面样张：全部用矩形拼，不依赖字体与中断
// ---------------------------------------------------------------------------

const COLOR_WALL_TOP: u32 = 0x0010_2540;
const COLOR_WALL_BOTTOM: u32 = 0x0020_4A78;
const COLOR_TASKBAR: u32 = 0x0016_1A1F;
const COLOR_ACCENT: u32 = 0x0000_78D4;
const COLOR_WINDOW_BG: u32 = 0x00F0_F2F5;
const COLOR_TITLE: u32 = 0x002B_2B30;
const COLOR_BORDER: u32 = 0x005A_5A66;
const COLOR_WHITE: u32 = 0x00FF_FFFF;
const COLOR_CLOSE: u32 = 0x00C4_2B1C;

/// 画一张桌面样张：渐变壁纸 + 任务栏 + 开始按钮 + 一个三键窗口
/// 只重画任务栏右下角的时钟区。
/// 由定时器 tick 驱动，用来直观看中断是否在正常推进。
/// secs: 开机秒数；ticks: 10ms tick 计数
pub fn paint_clock(secs: u64, ticks: u64) {
    let bar_y = FB_H - 48;
    fill_rect(FB_W - 152, bar_y + 2, 148, 44, COLOR_TASKBAR);

    // 第一行 mm:ss（按开机时长）
    let (mm, ss) = (((secs / 60) % 100) as u8, (secs % 60) as u8);
    let mut t = [b'0'; 5];
    t[0] = b'0' + mm / 10;
    t[1] = b'0' + mm % 10;
    t[2] = b':';
    t[3] = b'0' + ss / 10;
    t[4] = b'0' + ss % 10;
    if let Ok(s) = core::str::from_utf8(&t) {
        draw_str(FB_W - 132, bar_y + 8, s, 0x00E6_E9EE);
    }

    // 第二行 tick 计数，六位右对齐
    let mut u = [b'0'; 6];
    let mut v = ticks % 1_000_000;
    let mut i = 6;
    while i > 0 {
        i -= 1;
        u[i] = b'0' + (v % 10) as u8;
        v /= 10;
    }
    if let Ok(s) = core::str::from_utf8(&u) {
        draw_str(FB_W - 132, bar_y + 26, s, 0x009A_A3AE);
    }
}


// ---------------------------------------------------------------------------
// 鼠标光标
// ---------------------------------------------------------------------------
/// 光标形状：16x16 位图，1 表示实心
const CUR_MASK: [u16; 16] = [
    0b1000_0000_0000_0000,
    0b1100_0000_0000_0000,
    0b1110_0000_0000_0000,
    0b1111_0000_0000_0000,
    0b1111_1000_0000_0000,
    0b1111_1100_0000_0000,
    0b1111_1110_0000_0000,
    0b1111_1111_0000_0000,
    0b1111_1111_1000_0000,
    0b1111_1111_1100_0000,
    0b1111_1100_0000_0000,
    0b1100_1110_0000_0000,
    0b1000_0111_0000_0000,
    0b0000_0111_0000_0000,
    0b0000_0011_1000_0000,
    0b0000_0010_0000_0000,
];

const CUR_W: usize = 16;
const CUR_H: usize = 16;
// 描边向四周各扩 1 像素，备份区相应扩一圈，避免旧位置残留
const CUR_PAD: usize = 1;
const CUR_BW: usize = CUR_W + CUR_PAD * 2;
const CUR_BH: usize = CUR_H + CUR_PAD * 2;

static mut CUR_BAK: [u32; CUR_BW * CUR_BH] = [0; CUR_BW * CUR_BH];
static mut CUR_OX: i32 = -1;
static mut CUR_OY: i32 = -1;

fn peek_pixel(x: i32, y: i32) -> u32 {
    if x < 0 || y < 0 || x >= FB_W as i32 || y >= FB_H as i32 {
        return 0;
    }
    unsafe { ptr::read_volatile((FB_ADDR as *const u32).add((y as usize) * FB_W as usize + x as usize)) }
}

/// 把旧位置的背景还原回去（含描边范围）
unsafe fn cursor_restore() {
    if CUR_OX < 0 {
        return;
    }
    let x0 = CUR_OX - CUR_PAD as i32;
    let y0 = CUR_OY - CUR_PAD as i32;
    for row in 0..CUR_BH {
        for col in 0..CUR_BW {
            let c = CUR_BAK[row * CUR_BW + col];
            let px = x0 + col as i32;
            let py = y0 + row as i32;
            if px >= 0 && py >= 0 && px < FB_W as i32 && py < FB_H as i32 {
                put_pixel(px as u32, py as u32, c);
            }
        }
    }
}

/// 按当前坐标重画光标。
///
/// 先按 8 邻域把掩码整体外扩一圈画黑，再回填白色实心，
/// 这样浅色窗口背景上也能看清轮廓（只往右下偏一格会有两条边没描边）。
pub fn cursor_redraw() {
    let x = crate::vinput::CURSOR_X.load(Ordering::Relaxed);
    let y = crate::vinput::CURSOR_Y.load(Ordering::Relaxed);
    unsafe {
        cursor_restore();
        let x0 = x - CUR_PAD as i32;
        let y0 = y - CUR_PAD as i32;
        for row in 0..CUR_BH {
            for col in 0..CUR_BW {
                CUR_BAK[row * CUR_BW + col] = peek_pixel(x0 + col as i32, y0 + row as i32);
            }
        }

        // 黑色外轮廓：每个掩码点向 8 邻域扩散
        for row in 0..CUR_H {
            let bits = CUR_MASK[row];
            for col in 0..CUR_W {
                if bits & (0x8000 >> col) == 0 {
                    continue;
                }
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        let px = x + col as i32 + dx;
                        let py = y + row as i32 + dy;
                        if px >= 0 && py >= 0 && px < FB_W as i32 && py < FB_H as i32 {
                            put_pixel(px as u32, py as u32, 0x0000_0000);
                        }
                    }
                }
            }
        }

        // 白色实心
        for row in 0..CUR_H {
            let bits = CUR_MASK[row];
            for col in 0..CUR_W {
                if bits & (0x8000 >> col) != 0 {
                    put_pixel((x + col as i32) as u32, (y + row as i32) as u32, 0x00FF_FFFF);
                }
            }
        }
        CUR_OX = x;
        CUR_OY = y;
    }
}


// ---------------------------------------------------------------- 窗口管理器

pub const TITLE_H: i32 = 32;
pub const TASKBAR_H: i32 = 48;

const WIN_DEF_X: i32 = 192;
const WIN_DEF_Y: i32 = 120;
const WIN_DEF_W: i32 = 640;
const WIN_DEF_H: i32 = 400;
const BTN_SIZE: i32 = 22;
const SIDEBAR_W: i32 = 180;

pub const STATE_NORMAL: u32 = 0;
pub const STATE_MIN: u32 = 1;
pub const STATE_MAX: u32 = 2;
pub const STATE_CLOSED: u32 = 3;

pub static WIN_X: AtomicI32 = AtomicI32::new(WIN_DEF_X);
pub static WIN_Y: AtomicI32 = AtomicI32::new(WIN_DEF_Y);
pub static WIN_STATE: AtomicU32 = AtomicU32::new(STATE_NORMAL);

/// 当前可见窗口的几何，最小化或关闭时返回 None
pub fn window_geom() -> Option<(i32, i32, i32, i32)> {
    match WIN_STATE.load(Ordering::Relaxed) {
        STATE_MIN | STATE_CLOSED => None,
        STATE_MAX => Some((0, 0, FB_W as i32, FB_H as i32 - TASKBAR_H)),
        _ => Some((
            WIN_X.load(Ordering::Relaxed),
            WIN_Y.load(Ordering::Relaxed),
            WIN_DEF_W,
            WIN_DEF_H,
        )),
    }
}

/// 三个标题栏按钮的矩形：最小化、最大化、关闭
fn button_rects(x: i32, y: i32, w: i32) -> [(i32, i32, i32, i32); 3] {
    let by = y + (TITLE_H - BTN_SIZE) / 2;
    let close = x + w - BTN_SIZE - 8;
    [
        (close - BTN_SIZE - 30, by, BTN_SIZE, BTN_SIZE),
        (close - BTN_SIZE - 4, by, BTN_SIZE, BTN_SIZE),
        (close, by, BTN_SIZE, BTN_SIZE),
    ]
}

fn inside(rect: (i32, i32, i32, i32), px: i32, py: i32) -> bool {
    px >= rect.0 && px < rect.0 + rect.2 && py >= rect.1 && py < rect.1 + rect.3
}

pub fn hit_button(px: i32, py: i32) -> Option<usize> {
    let (wx, wy, ww, _) = window_geom()?;
    for (i, r) in button_rects(wx, wy, ww).iter().enumerate() {
        if inside(*r, px, py) {
            return Some(i);
        }
    }
    None
}

pub fn press_button(idx: usize) {
    let st = WIN_STATE.load(Ordering::Relaxed);
    let next = match idx {
        0 => {
            if st == STATE_MIN {
                STATE_NORMAL
            } else {
                STATE_MIN
            }
        }
        1 => {
            if st == STATE_MAX {
                STATE_NORMAL
            } else {
                STATE_MAX
            }
        }
        _ => STATE_CLOSED,
    };
    WIN_STATE.store(next, Ordering::Relaxed);
}

pub fn taskbar_item_hit(px: i32, py: i32) -> bool {
    let bar_y = FB_H as i32 - TASKBAR_H;
    px >= 176 && px < 330 && py >= bar_y + 10 && py < bar_y + 38
}

pub fn press_taskbar_item() {
    let st = WIN_STATE.load(Ordering::Relaxed);
    let next = match st {
        STATE_NORMAL | STATE_MAX => STATE_MIN,
        _ => STATE_NORMAL,
    };
    if st == STATE_CLOSED {
        WIN_X.store(WIN_DEF_X, Ordering::Relaxed);
        WIN_Y.store(WIN_DEF_Y, Ordering::Relaxed);
    }
    WIN_STATE.store(next, Ordering::Relaxed);
}

pub fn titlebar_hit(px: i32, py: i32) -> bool {
    let Some((wx, wy, ww, _)) = window_geom() else {
        return false;
    };
    if WIN_STATE.load(Ordering::Relaxed) == STATE_MAX {
        return false;
    }
    py >= wy && py < wy + TITLE_H && px >= wx && px < wx + ww && hit_button(px, py).is_none()
}

fn draw_title_button(x: i32, y: i32, idx: usize, hover: bool) {
    let (color, fg) = match idx {
        2 => (COLOR_CLOSE, COLOR_WHITE),
        _ => (
            if hover { 0x003A_3A42 } else { 0x0032_3238 },
            COLOR_WHITE,
        ),
    };
    fill_rect(x as u32, y as u32, BTN_SIZE as u32, BTN_SIZE as u32, color);
    let cx = x + BTN_SIZE / 2;
    let cy = y + BTN_SIZE / 2;
    match idx {
        0 => fill_rect((cx - 5) as u32, cy as u32, 11, 2, fg),
        1 => {
            stroke_rect((cx - 5) as u32, (cy - 4) as u32, 9, 8, fg);
        }
        _ => {
            for i in 0..10i32 {
                put_pixel((cx - 5 + i) as u32, (cy - 5 + i) as u32, fg);
                put_pixel((cx + 4 - i) as u32, (cy - 5 + i) as u32, fg);
            }
        }
    }
}

/// 选中的文件下标（-1 表示未选中）
static SEL: AtomicI32 = AtomicI32::new(-1);

const CARD_W: i32 = 88;
const CARD_H: i32 = 80;
const CARD_PITCH_X: i32 = 104;
const CARD_PITCH_Y: i32 = 86;

fn card_cols(content_w: i32) -> i32 {
    ((content_w - 24) / CARD_PITCH_X).max(1)
}

/// 第 i 张卡片的左上角（相对窗口内容区原点）
fn card_pos(i: usize, ox: i32, oy: i32, cw: i32) -> (i32, i32) {
    let cols = card_cols(cw);
    let col = (i as i32) % cols;
    let row = (i as i32) / cols;
    (ox + 16 + col * CARD_PITCH_X, oy + 32 + row * CARD_PITCH_Y)
}

fn fmt_u32(mut v: u32, buf: &mut [u8; 12]) -> &str {
    let mut n = 0usize;
    if v == 0 {
        buf[0] = b'0';
        n = 1;
    } else {
        let mut tmp = [0u8; 12];
        while v > 0 && n < 12 {
            tmp[n] = b'0' + (v % 10) as u8;
            v /= 10;
            n += 1;
        }
        for i in 0..n {
            buf[i] = tmp[n - 1 - i];
        }
    }
    core::str::from_utf8(&buf[..n]).unwrap_or("?")
}

/// 内容区网格：文件名来自 KiraFS，读不到目录时退回占位卡片
fn draw_cards(ox: i32, oy: i32, cw: i32, max_y: i32) {
    let viewing = view_file() >= 0;
    let n = crate::kfs::count();
    let total = if n > 0 { n } else { 12 };
    let sel = SEL.load(Ordering::Relaxed);

    for i in 0..total {
        let (cx, cy) = card_pos(i, ox, oy, cw);
        if cy + CARD_H > max_y {
            break;
        }
        let selected = sel == i as i32;
        fill_rect(cx as u32, cy as u32, CARD_W as u32, CARD_H as u32, 0x00D9_DFE7);
        stroke_rect(
            cx as u32,
            cy as u32,
            CARD_W as u32,
            CARD_H as u32,
            if selected { COLOR_ACCENT } else { 0x00C2_C9D4 },
        );
        if selected {
            stroke_rect((cx + 1) as u32, (cy + 1) as u32, (CARD_W - 2) as u32, (CARD_H - 2) as u32, COLOR_ACCENT);
        }
        fill_rect((cx + 10) as u32, (cy + 8) as u32, (CARD_W - 20) as u32, 36, 0x00C6_CFDB);

        if let Some(e) = crate::kfs::entry(i) {
            let name = e.name_str();
            let mut shown = name;
            if shown.len() > 10 {
                shown = &shown[..10];
            }
            draw_str((cx + 6) as u32, (cy + 48) as u32, shown, 0x0020_2833);
            let mut buf = [0u8; 12];
            draw_str((cx + 6) as u32, (cy + 62) as u32, fmt_u32(e.size, &mut buf), 0x0058_6472);
        }
    }
}

/// 光标是否落在某张卡片上
pub fn hit_card(px: i32, py: i32) -> Option<usize> {
    let (wx, wy, ww, wh) = window_geom()?;
    let ox = wx + SIDEBAR_W;
    let oy = wy + TITLE_H;
    let cw = ww - SIDEBAR_W;
    let n = crate::kfs::count();
    let total = if n > 0 { n } else { 12 };
    for i in 0..total {
        let (cx, cy) = card_pos(i, ox, oy, cw);
        if cy + CARD_H > wy + wh - 8 {
            break;
        }
        if px >= cx && px < cx + CARD_W && py >= cy && py < cy + CARD_H {
            return Some(i);
        }
    }
    None
}

pub fn press_card(i: usize) {
    SEL.store(i as i32, Ordering::Relaxed);
}

pub fn selected() -> i32 {
    SEL.load(Ordering::Relaxed)
}

/// 打开的文件下标（-1 表示还在文件列表）
static VIEW: AtomicI32 = AtomicI32::new(-1);
static mut VIEW_BUF: [u8; 8192] = [0; 8192];
static mut VIEW_LEN: usize = 0;

pub fn view_file() -> i32 {
    VIEW.load(Ordering::Relaxed)
}

/// 真的从 KiraFS 把文件内容读进内核缓冲，再进预览模式
pub fn open_file(i: usize) -> bool {
    unsafe {
        let buf = &mut *core::ptr::addr_of_mut!(VIEW_BUF);
        match crate::kfs::read_file(i, buf) {
            Ok(n) => {
                VIEW_LEN = n;
                VIEW.store(i as i32, Ordering::Relaxed);
                true
            }
            Err(_) => false,
        }
    }
}

pub fn close_view() {
    VIEW.store(-1, Ordering::Relaxed);
}

const BACK_W: i32 = 64;
const BACK_H: i32 = 20;

fn back_rect(x: i32, footer_y: i32) -> (i32, i32, i32, i32) {
    (x + 12, footer_y + 3, BACK_W, BACK_H)
}

pub fn view_back_hit(px: i32, py: i32) -> bool {
    let Some((wx, wy, _, wh)) = window_geom() else {
        return false;
    };
    if view_file() < 0 {
        return false;
    }
    inside(back_rect(wx, wy + wh - 26), px, py)
}

/// 文本预览：把缓冲按行切开、超宽折行，只画能放下的部分
fn draw_viewer(x: i32, y: i32, w: i32, h: i32, footer_y: i32) {
    let idx = view_file() as usize;
    let mut nbuf = [0u8; 24];
    let mut size = 0u32;
    if let Some(e) = crate::kfs::entry(idx) {
        nbuf = e.name;
        size = e.size;
    }
    let end = nbuf.iter().position(|&c| c == 0).unwrap_or(24);
    let name = core::str::from_utf8(&nbuf[..end]).unwrap_or("?");

    let content_x = x + SIDEBAR_W + 12;
    let content_w = w - SIDEBAR_W - 24;
    let max_chars = (content_w / 8).max(8) as usize;
    let mut ty = y + TITLE_H + 12;
    let bottom = footer_y - 6;

    let mut buf = [0u8; 12];
    draw_str(
        (x + SIDEBAR_W + 12) as u32,
        (y + TITLE_H + 4) as u32,
        name,
        0x0020_2833,
    );
    draw_str(
        (x + SIDEBAR_W + 24 + text_width(name) as i32) as u32,
        (y + TITLE_H + 4) as u32,
        fmt_u32(size, &mut buf),
        0x0058_6472,
    );
    ty += 8;

    let bytes = unsafe {
        let ptr = core::ptr::addr_of!(VIEW_BUF) as *const u8;
        core::slice::from_raw_parts(ptr, VIEW_LEN)
    };
    let mut line = [b' '; 128];
    let mut used = 0usize;
    for &b in bytes {
        let ch = if b >= 0x20 && b < 0x7f { b } else { b' ' };
        if ch == b'\n' || used == max_chars.min(120) {
            if ty + 16 > bottom {
                break;
            }
            let text = core::str::from_utf8(&line[..used]).unwrap_or("");
            draw_str(content_x as u32, ty as u32, text, 0x0028_3038);
            ty += 16;
            used = 0;
            if ch == b'\n' {
                continue;
            }
        }
        line[used] = ch;
        used += 1;
    }
    if used > 0 && ty + 16 <= bottom {
        let text = core::str::from_utf8(&line[..used]).unwrap_or("");
        draw_str(content_x as u32, ty as u32, text, 0x0028_3038);
    }
}

/// 画窗口本体（标题栏 + 侧栏 + 内容区）
pub fn draw_window(x: i32, y: i32, w: i32, h: i32) {
    fill_rect(x as u32, y as u32, w as u32, h as u32, COLOR_WINDOW_BG);
    stroke_rect(x as u32, y as u32, w as u32, h as u32, COLOR_BORDER);

    // 标题栏
    fill_rect((x + 1) as u32, (y + 1) as u32, (w - 2) as u32, TITLE_H as u32, COLOR_TITLE);
    fill_rect((x + 12) as u32, (y + 8) as u32, 16, 16, COLOR_ACCENT);
    draw_str((x + 16) as u32, (y + 11) as u32, "K", COLOR_WHITE);
    let mut title = "KiraX Explorer";
    let mut tbuf = [0u8; 24];
    if view_file() >= 0 {
        if let Some(e) = crate::kfs::entry(view_file() as usize) {
            tbuf = e.name;
            let end = tbuf.iter().position(|&c| c == 0).unwrap_or(24);
            title = core::str::from_utf8(&tbuf[..end]).unwrap_or("KiraX Explorer");
        }
    }
    draw_str((x + 40) as u32, (y + 12) as u32, title, COLOR_WHITE);

    for (i, r) in button_rects(x, y, w).iter().enumerate() {
        draw_title_button(r.0, r.1, i, false);
    }

    // 侧栏
    let body_y = y + TITLE_H;
    let body_h = h - TITLE_H;
    fill_rect((x + 1) as u32, body_y as u32, SIDEBAR_W as u32, body_h as u32, 0x00E8_ECF2);
    for (i, name) in ["Quick access", "Desktop", "Downloads", "Documents", "Pictures", "This PC", "Network"]
        .iter()
        .enumerate()
    {
        let ty = body_y + 20 + i as i32 * 26;
        if ty + 16 > y + h {
            break;
        }
        fill_rect((x + 14) as u32, (ty + 4) as u32, 6, 6, COLOR_ACCENT);
        draw_str((x + 28) as u32, ty as u32, name, 0x0020_2833);
    }

    // 内容区
    let viewing = view_file() >= 0;
    let content_x = x + SIDEBAR_W;
    let content_w = w - SIDEBAR_W;
    let n = crate::kfs::count();
    let mut hdr = [0u8; 24];
    let label = if n > 0 { "KiraFS" } else { "Pictures" };
    let hl = label.len();
    hdr[..hl].copy_from_slice(label.as_bytes());
    hdr[hl] = b' ';
    hdr[hl + 1] = b'(';
    let mut num = [0u8; 12];
    let ns = fmt_u32(n as u32, &mut num);
    let mut hw = hl + 2;
    for b in ns.as_bytes() {
        hdr[hw] = *b;
        hw += 1;
    }
    hdr[hw] = b')';
    hw += 1;
    let header = core::str::from_utf8(&hdr[..hw]).unwrap_or("Files");
    if !viewing {
        draw_str((content_x + 16) as u32, (body_y + 10) as u32, header, 0x0020_2833);
    }

    // 状态条：显示选中文件名与大小，没选中就提示
    let footer_y = y + h - 26;
    fill_rect((x + 1) as u32, footer_y as u32, w as u32, 25, 0x00DF_E5EE);
    fill_rect((x + 1) as u32, footer_y as u32, w as u32, 1, 0x00C2_C9D4);
    let sel = selected();
    let mut sbuf = [0u8; 64];
    let mut used = 0usize;
    if sel >= 0 {
        if let Some(e) = crate::kfs::entry(sel as usize) {
            for b in e.name_str().as_bytes() {
                if used < 40 {
                    sbuf[used] = *b;
                    used += 1;
                }
            }
            for b in b"   " {
                sbuf[used] = *b;
                used += 1;
            }
            let mut num = [0u8; 12];
            for b in fmt_u32(e.size, &mut num).as_bytes() {
                sbuf[used] = *b;
                used += 1;
            }
            for b in b" bytes" {
                sbuf[used] = *b;
                used += 1;
            }
        }
    } else if viewing {
        for b in b"Esc-like: click Back to return" {
            sbuf[used] = *b;
            used += 1;
        }
    }
    let text = core::str::from_utf8(&sbuf[..used]).unwrap_or("");
    let tx = if viewing { x + 16 + BACK_W + 16 } else { x + 16 };
    draw_str(tx as u32, (footer_y + 5) as u32, text, 0x0030_3A46);

    if viewing {
        // 返回按钮 + 预览正文
        let (bx, by, bw, bh) = back_rect(x, footer_y);
        fill_rect(bx as u32, by as u32, bw as u32, bh as u32, 0x00EAF0F7);
        stroke_rect(bx as u32, by as u32, bw as u32, bh as u32, COLOR_ACCENT);
        draw_str((bx + 10) as u32, (by + 3) as u32, "Back", 0x0018_2028);
        draw_viewer(x, y, w, h, footer_y);
    } else {
        draw_cards(content_x, body_y, content_w, footer_y - 4);
    }
}

/// 壁纸 + 任务栏
pub fn paint_chrome() {
    let h = FB_H as u32;
    for y in 0..h {
        let t = (y * 255) / h;
        let c = lerp(COLOR_WALL_TOP, COLOR_WALL_BOTTOM, t);
        fill_rect(0, y, FB_W as u32, 1, c);
    }

    let bar_y = FB_H as i32 - TASKBAR_H;
    fill_rect(0, bar_y as u32, FB_W as u32, TASKBAR_H as u32, COLOR_TASKBAR);
    fill_rect(0, bar_y as u32, FB_W as u32, 1, 0x002C_3238);

    // 开始按钮
    let st_y = bar_y + 10;
    // 开始按钮：KiraX 自己的 K 标，不使用任何第三方厂商 logo 的四格造型
    fill_rect(12, st_y as u32, 28, 28, COLOR_ACCENT);
    stroke_rect(12, st_y as u32, 28, 28, 0x0030_8FD0);
    draw_str(22, (st_y + 6) as u32, "K", COLOR_WHITE);
    // 三个占位按钮
    for i in 0..3 {
        let bx = 56 + i * 40;
        fill_rect(bx as u32, st_y as u32, 28, 28, 0x0022_262B);
        stroke_rect(bx as u32, st_y as u32, 28, 28, 0x002E_343A);
    }

    // 任务栏窗口标签
    let st = WIN_STATE.load(Ordering::Relaxed);
    let (label_color, underline) = match st {
        STATE_NORMAL => (0x00E8_EEF5, COLOR_ACCENT),
        STATE_MAX => (0x00E8_EEF5, COLOR_ACCENT),
        STATE_MIN => (0x0080_878F, 0x0050_565C),
        _ => (0x0060_666D, 0x003A_4046),
    };
    draw_str(176, (bar_y + 18) as u32, "KiraX Explorer", label_color);
    fill_rect(176, (FB_H - 12) as u32, 150, 2, underline);
}

/// 整屏合成：壁纸、任务栏、窗口、时钟、光标
pub fn paint_scene() {
    paint_chrome();
    let ticks = crate::timer::ticks();
    paint_clock(ticks / 100, ticks);
    if let Some((wx, wy, ww, wh)) = window_geom() {
        draw_window(wx, wy, ww, wh);
    }
    unsafe {
        CUR_OX = -1;
    }
    cursor_redraw();
}


/// 时钟走字时的局部刷新：只有窗口和时钟区域相交才重画窗口，
/// 避免整块重刷导致光标在窗口与光标两次绘制之间短暂消失
pub fn refresh_clock_and_window(secs: u64, ticks: u64) {
    paint_clock(secs, ticks);

    let clock_x = FB_W as i32 - 152;
    let clock_y = FB_H as i32 - TASKBAR_H;
    let overlap = window_geom()
        .map(|(wx, wy, ww, wh)| {
            wx < FB_W as i32 && wx + ww > clock_x && wy < FB_H as i32 && wy + wh > clock_y
        })
        .unwrap_or(false);

    if overlap {
        if let Some((wx, wy, ww, wh)) = window_geom() {
            draw_window(wx, wy, ww, wh);
        }
        unsafe {
            CUR_OX = -1;
        }
    }
    cursor_redraw();
}

pub fn paint_desktop() {
    paint_scene();
}

#[inline]
/// 按通道插值，不能对打包后的 0xRRGGBB 直接做乘加，否则会串色出条纹
fn lerp(a: u32, b: u32, t: u32) -> u32 {
    let t = t.min(255);
    let mut out = 0u32;
    for shift in [16u32, 8, 0] {
        let ca = (a >> shift) & 0xFF;
        let cb = (b >> shift) & 0xFF;
        let c = (ca * (255 - t) + cb * t) / 255;
        out |= (c & 0xFF) << shift;
    }
    out
}