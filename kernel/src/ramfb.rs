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
use core::sync::atomic::{AtomicI32, Ordering};
use crate::font8x16;

/// fw_cfg MMIO 基址（QEMU virt 固定）
const FW_CFG_BASE: usize = 0x0902_0000;
const FW_CFG_DATA: usize = FW_CFG_BASE;
const FW_CFG_SELECTOR: usize = FW_CFG_BASE + 0x08;
const FW_CFG_DMA: usize = FW_CFG_BASE + 0x10;

/// 文件目录条目编号
const FW_CFG_FILE_DIR: u16 = 0x0019;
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

fn select(key: u16) {
    unsafe {
        ptr::write_volatile(FW_CFG_SELECTOR as *mut u16, key.to_be());
    }
}

fn read_u8() -> u8 {
    unsafe { ptr::read_volatile(FW_CFG_DATA as *const u8) }
}

fn write_u8(v: u8) {
    unsafe {
        ptr::write_volatile(FW_CFG_DATA as *mut u8, v);
    }
}

fn read_be32() -> u32 {
    let mut v = 0u32;
    for _ in 0..4 {
        v = (v << 8) | read_u8() as u32;
    }
    v
}

fn read_be16() -> u16 {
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
// 描边会往右下多画 1 像素，备份区要多留一圈，否则旧位置会留下黑点
const CUR_BW: usize = CUR_W + 2;
const CUR_BH: usize = CUR_H + 2;

static mut CUR_BAK: [u32; CUR_BW * CUR_BH] = [0; CUR_BW * CUR_BH];
static mut CUR_OX: i32 = -1;
static mut CUR_OY: i32 = -1;

fn peek_pixel(x: i32, y: i32) -> u32 {
    if x < 0 || y < 0 || x >= FB_W as i32 || y >= FB_H as i32 {
        return 0;
    }
    unsafe { ptr::read_volatile((FB_ADDR as *const u32).add((y as usize) * FB_W as usize + x as usize)) }
}

/// 把旧位置的背景还原回去
unsafe fn cursor_restore() {
    if CUR_OX < 0 {
        return;
    }
    for row in 0..CUR_BH {
        for col in 0..CUR_BW {
            let c = CUR_BAK[row * CUR_BW + col];
            put_pixel((CUR_OX + col as i32) as u32, (CUR_OY + row as i32) as u32, c);
        }
    }
}

/// 按当前坐标重画光标：先存背景，再画白箭头加黑描边
pub fn cursor_redraw() {
    let x = crate::vinput::CURSOR_X.load(core::sync::atomic::Ordering::Relaxed);
    let y = crate::vinput::CURSOR_Y.load(core::sync::atomic::Ordering::Relaxed);
    unsafe {
        cursor_restore();
        for row in 0..CUR_BH {
            for col in 0..CUR_BW {
                CUR_BAK[row * CUR_BW + col] = peek_pixel(x + col as i32, y + row as i32);
            }
        }
        // 描边：把掩码往右下偏一格画黑
        for row in 0..CUR_H {
            let bits = CUR_MASK[row];
            for col in 0..CUR_W {
                if bits & (0x8000 >> col) != 0 {
                    put_pixel((x + col as i32 + 1) as u32, (y + row as i32 + 1) as u32, 0x0000_0000);
                }
            }
        }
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

fn paint_chrome() {
    // 壁纸：竖直渐变，每 4 行一个色阶，避免逐行插值开销
    let mut y = 0u32;
    while y < FB_H {
        let t = (y * 255) / FB_H;
        let r = lerp((COLOR_WALL_TOP >> 16) & 0xFF, (COLOR_WALL_BOTTOM >> 16) & 0xFF, t);
        let g = lerp((COLOR_WALL_TOP >> 8) & 0xFF, (COLOR_WALL_BOTTOM >> 8) & 0xFF, t);
        let b = lerp(COLOR_WALL_TOP & 0xFF, COLOR_WALL_BOTTOM & 0xFF, t);
        fill_rect(0, y, FB_W, 4, (r << 16) | (g << 8) | b);
        y += 4;
    }

    // 任务栏
    let bar_h = 48u32;
    let bar_y = FB_H - bar_h;
    fill_rect(0, bar_y, FB_W, bar_h, COLOR_TASKBAR);

    // 开始按钮（四格）
    fill_rect(12, bar_y + 10, 28, 28, COLOR_ACCENT);
    fill_rect(16, bar_y + 14, 8, 8, COLOR_WHITE);
    fill_rect(28, bar_y + 14, 8, 8, COLOR_WHITE);
    fill_rect(16, bar_y + 26, 8, 8, COLOR_WHITE);
    fill_rect(28, bar_y + 26, 8, 8, COLOR_WHITE);

    // 任务栏上的两个「已固定应用」占位块
    fill_rect(56, bar_y + 12, 24, 24, 0x0033_3A44);
    fill_rect(92, bar_y + 12, 24, 24, 0x0033_3A44);
    fill_rect(128, bar_y + 12, 24, 24, 0x0033_3A44);

    // 任务栏上的运行中窗口标签
    fill_rect(176, bar_y + 12, 150, 24, 0x0022_2A34);
    draw_str(184, bar_y + 16, "KiraX Explorer", 0x00E6_E9EE);

    // 右侧托盘区：时间与日期
    draw_str(FB_W - 132, bar_y + 8, "23:48", 0x00E6_E9EE);
    draw_str(FB_W - 132, bar_y + 26, "2026/12/12", 0x009A_A3AE);

}

pub static WIN_X: AtomicI32 = AtomicI32::new(192);
pub static WIN_Y: AtomicI32 = AtomicI32::new(120);
pub const WIN_W: u32 = 640;
pub const WIN_H: u32 = 400;
pub const TITLE_H: u32 = 32;

/// 画一个窗口（标题栏 + 三键 + 资源管理器内容），坐标由调用者给
pub fn draw_window(wx: u32, wy: u32) {
    // 窗口
    let ww = WIN_W;
    let wh = WIN_H;
    let title_h = TITLE_H;

    // 阴影（简单的偏移深色块）
    fill_rect(wx + 8, wy + 8, ww, wh, 0x0012_1A22);
    // 窗体
    fill_rect(wx, wy, ww, wh, COLOR_WINDOW_BG);
    // 标题栏
    fill_rect(wx, wy, ww, title_h, COLOR_TITLE);
    // 边框
    stroke_rect(wx, wy, ww, wh, COLOR_BORDER);

    // 标题栏左侧图标
    fill_rect(wx + 10, wy + 8, 16, 16, COLOR_ACCENT);

    // 三个窗口按钮：最小化、最大化、关闭
    let btn = 22u32;
    let by = wy + (title_h - btn) / 2;
    // 关闭
    fill_rect(wx + ww - btn - 6, by, btn, btn, COLOR_CLOSE);
    fill_rect(wx + ww - btn - 4, by + 4, btn - 4, 2, COLOR_WHITE);
    fill_rect(wx + ww - btn - 4, by + 4, 2, btn - 8, COLOR_WHITE);
    // 最大化
    fill_rect(wx + ww - btn * 2 - 10, by, btn, btn, 0x003A_3A42);
    stroke_rect(wx + ww - btn * 2 - 6, by + 5, btn - 8, btn - 10, COLOR_WHITE);
    // 最小化
    fill_rect(wx + ww - btn * 3 - 14, by, btn, btn, 0x003A_3A42);
    fill_rect(wx + ww - btn * 3 - 10, by + btn - 7, btn - 8, 2, COLOR_WHITE);

    // 标题栏文字
    draw_str(wx + 34, wy + 8, "KiraX Explorer", COLOR_WINDOW_BG);

    // 窗口内容：模拟资源管理器左栏 + 内容区
    let content_y = wy + title_h + 1;
    fill_rect(wx + 1, content_y, 180, wh - title_h - 2, 0x00E4_E8ED);
    let side_items = [
        "Quick access",
        "Desktop",
        "Downloads",
        "Documents",
        "Pictures",
        "This PC",
        "Network",
    ];
    let mut row = content_y + 16;
    for item in side_items.iter() {
        fill_rect(wx + 12, row + 3, 6, 6, COLOR_ACCENT);
        draw_str(wx + 26, row, item, 0x0040_4650);
        row += 28;
    }
    // 内容区标题
    draw_str(wx + 200, content_y + 8, "Pictures  (12)", 0x0040_4650);

    // 内容区若干「文件卡片」
    let mut cx = wx + 200;
    let mut cy = content_y + 24;
    let mut i = 0;
    while i < 12 {
        fill_rect(cx, cy, 96, 72, 0x00D0_D6DE);
        stroke_rect(cx, cy, 96, 72, 0x00B4_BCC8);
        // 卡片内的「缩略图」线条与文件名占位
        fill_rect(cx + 12, cy + 12, 72, 30, 0x00B8_C2D0);
        fill_rect(cx + 12, cy + 52, 56, 6, 0x0080_8A96);
        cx += 112;
        if cx + 96 > wx + ww - 16 {
            cx = wx + 200;
            cy += 88;
        }
        i += 1;
    }
}

/// 命中测试：坐标是否落在当前窗口的标题栏上
pub fn titlebar_hit(x: i32, y: i32) -> bool {
    let wx = WIN_X.load(Ordering::Relaxed);
    let wy = WIN_Y.load(Ordering::Relaxed);
    x >= wx
        && x < wx + WIN_W as i32
        && y >= wy
        && y < wy + TITLE_H as i32
}

/// 整屏重画：壁纸 + 任务栏 + 窗口（按当前坐标） + 光标
/// 拖动窗口时用这个，先把光标备份作废，避免用旧背景还原
pub fn paint_scene() {
    unsafe {
        CUR_OX = -1;
    }
    paint_chrome();
    draw_window(
        WIN_X.load(Ordering::Relaxed) as u32,
        WIN_Y.load(Ordering::Relaxed) as u32,
    );
    cursor_redraw();
}

/// 时钟 + 窗口一起重画：窗口必须压在任务栏时钟之上，
/// 否则窗口挪到右下角时会被时钟文字盖住
pub fn refresh_clock_and_window(secs: u64, ticks: u64) {
    paint_clock(secs, ticks);
    draw_window(
        WIN_X.load(Ordering::Relaxed) as u32,
        WIN_Y.load(Ordering::Relaxed) as u32,
    );
    unsafe {
        CUR_OX = -1;
    }
    cursor_redraw();
}

pub fn paint_desktop() {
    paint_scene();
}

#[inline]
fn lerp(a: u32, b: u32, t: u32) -> u32 {
    if t >= 255 {
        return b;
    }
    a + ((b - a) * t) / 255
}