//! KiraX OS, x86_64 UEFI stage.
//!
//! Milestone 2: the desktop drawn here is interactive. We leave boot services,
//! then drive the PS/2 controller by polling (no interrupts yet), so the pointer
//! and the title bar buttons really move windows on real firmware.
#![no_std]
#![no_main]

use core::ffi::c_void;
use core::panic::PanicInfo;

mod font8;

type Status = usize;
type Handle = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct Guid {
    a: u32,
    b: u16,
    c: u16,
    d: [u8; 8],
}

const GOP_GUID: Guid = Guid {
    a: 0x9042_a9de,
    b: 0x23dc,
    c: 0x4a38,
    d: [0x96, 0xfb, 0x7a, 0xde, 0xd0, 0x80, 0x51, 0x6a],
};

const LOADED_IMAGE_GUID: Guid = Guid {
    a: 0x5B1B_31A1,
    b: 0x9562,
    c: 0x11d2,
    d: [0x8E, 0x3F, 0x00, 0xA0, 0xC9, 0x69, 0x72, 0x3B],
};

const SIMPLE_FS_GUID: Guid = Guid {
    a: 0x964E_5B22,
    b: 0x6459,
    c: 0x11d2,
    d: [0x8E, 0x39, 0x00, 0xA0, 0xC9, 0x69, 0x72, 0x3B],
};

#[repr(C)]
struct LoadedImage {
    revision: u32,
    _pad: u32,
    parent_handle: Handle,
    system_table: *mut c_void,
    device_handle: Handle,
    file_path: *mut c_void,
    reserved: *mut c_void,
    load_options_size: usize,
    load_options: *mut c_void,
    image_base: *mut c_void,
    image_size: u64,
}

#[repr(C)]
struct SimpleFs {
    revision: u64,
    open_volume: usize,
}

#[repr(C)]
struct EfiFile {
    revision: u64,
    open: usize,
    close: usize,
    delete: usize,
    read: usize,
    write: usize,
    get_position: usize,
    set_position: usize,
    get_info: usize,
    set_info: usize,
    flush: usize,
}

type HandleProtocol = unsafe extern "efiapi" fn(Handle, *const Guid, *mut *mut c_void) -> Status;
type OpenVolume = unsafe extern "efiapi" fn(*mut c_void, *mut *mut c_void) -> Status;
type FileOpen = unsafe extern "efiapi" fn(*mut c_void, *mut *mut c_void, *const u16, u64, u64) -> Status;
type FileRead = unsafe extern "efiapi" fn(*mut c_void, *mut usize, *mut u8) -> Status;

#[repr(C)]
struct TableHeader {
    signature: u64,
    revision: u32,
    header_size: u32,
    crc32: u32,
    reserved: u32,
}

#[repr(C)]
struct SystemTable {
    hdr: TableHeader,
    firmware_vendor: *const u16,
    firmware_revision: u32,
    _pad0: u32,
    console_in_handle: Handle,
    con_in: *mut c_void,
    console_out_handle: Handle,
    con_out: *mut c_void,
    std_err_handle: Handle,
    std_err: *mut c_void,
    runtime_services: *mut c_void,
    boot_services: *mut BootServices,
    number_of_table_entries: usize,
    configuration_table: *mut c_void,
}

/// Field order must match the UEFI spec exactly; one missing field shifts all
/// the rest, which is the classic hand written ABI trap.
#[repr(C)]
struct BootServices {
    hdr: TableHeader,
    raise_tpl: usize,
    restore_tpl: usize,
    allocate_pages: usize,
    free_pages: usize,
    get_memory_map: usize,
    allocate_pool: usize,
    free_pool: usize,
    create_event: usize,
    set_timer: usize,
    wait_for_event: usize,
    signal_event: usize,
    close_event: usize,
    check_event: usize,
    install_protocol_interface: usize,
    reinstall_protocol_interface: usize,
    uninstall_protocol_interface: usize,
    handle_protocol: usize,
    reserved: usize,
    register_protocol_notify: usize,
    locate_handle: usize,
    locate_device_path: usize,
    install_configuration_table: usize,
    load_image: usize,
    start_image: usize,
    exit: usize,
    unload_image: usize,
    exit_boot_services: usize,
    get_next_monotonic_count: usize,
    stall: usize,
    set_watchdog_timer: usize,
    connect_controller: usize,
    disconnect_controller: usize,
    open_protocol: usize,
    close_protocol: usize,
    open_protocol_information: usize,
    protocols_per_handle: usize,
    locate_handle_buffer: usize,
    locate_protocol: usize,
}

#[repr(C)]
struct RuntimeServices {
    hdr: TableHeader,
    get_time: usize,
    set_time: usize,
    get_wakeup_time: usize,
    set_wakeup_time: usize,
}

#[repr(C)]
#[derive(Default)]
struct EfiTime {
    year: u16,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
    second: u8,
    pad1: u8,
    nanosecond: u32,
    timezone: i16,
    daylight: u8,
    pad2: u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PixelBitmask {
    red: u32,
    green: u32,
    blue: u32,
    reserved: u32,
}

#[repr(C)]
struct GopModeInfo {
    version: u32,
    horizontal_resolution: u32,
    vertical_resolution: u32,
    pixel_format: u32,
    pixel_information: [PixelBitmask; 4],
    pixels_per_scan_line: u32,
}

#[repr(C)]
struct GopMode {
    max_mode: u32,
    mode: u32,
    info: *mut GopModeInfo,
    size_of_info: usize,
    frame_buffer_base: u64,
    frame_buffer_size: usize,
}

#[repr(C)]
struct Gop {
    query_mode: usize,
    set_mode: usize,
    blt: usize,
    mode: *mut GopMode,
}

type LocateProtocol = unsafe extern "efiapi" fn(*const Guid, *mut c_void, *mut *mut c_void) -> Status;
type GetMemoryMap = unsafe extern "efiapi" fn(*mut usize, *mut u8, *mut usize, *mut usize, *mut u32) -> Status;
type AllocatePool = unsafe extern "efiapi" fn(u32, usize, *mut *mut c_void) -> Status;
type FreePool = unsafe extern "efiapi" fn(*mut c_void) -> Status;
type ExitBootServices = unsafe extern "efiapi" fn(Handle, usize) -> Status;
type GetTime = unsafe extern "efiapi" fn(*mut EfiTime, *mut c_void) -> Status;

struct Screen {
    base: *mut u32,
    w: i32,
    h: i32,
    stride: i32,
}

static mut SCREEN: Screen = Screen {
    base: core::ptr::null_mut(),
    w: 0,
    h: 0,
    stride: 0,
};

/// Off screen copy of the whole desktop. Every repaint happens here first and is
/// copied out in one pass, so the pointer never tears.
const MAX_W: usize = 1024;
const MAX_H: usize = 768;
static mut SHADOW: [u32; MAX_W * MAX_H] = [0; MAX_W * MAX_H];

#[inline]
unsafe fn spp() -> i32 {
    SCREEN.stride
}

fn put(x: i32, y: i32, color: u32) {
    unsafe {
        if x < 0 || y < 0 || x >= SCREEN.w || y >= SCREEN.h {
            return;
        }
        let idx = (y * spp() + x) as usize;
        if idx < MAX_W * MAX_H {
            SHADOW[idx] = color;
        }
    }
}

fn fill(x: i32, y: i32, w: i32, h: i32, color: u32) {
    for yy in y..y + h {
        for xx in x..x + w {
            put(xx, yy, color);
        }
    }
}

fn stroke(x: i32, y: i32, w: i32, h: i32, color: u32) {
    fill(x, y, w, 1, color);
    fill(x, y + h - 1, w, 1, color);
    fill(x, y, 1, h, color);
    fill(x + w - 1, y, 1, h, color);
}

fn draw_char(x: i32, y: i32, ch: u8, color: u32) -> i32 {
    if ch < font8::FIRST_CHAR {
        return x;
    }
    let idx = (ch - font8::FIRST_CHAR) as usize;
    if idx >= 95 {
        return x;
    }
    for (row, bits) in font8::GLYPHS[idx].iter().enumerate() {
        for col in 0..16 {
            if bits & (0x8000 >> col) != 0 {
                put(x + col as i32, y + row as i32, color);
            }
        }
    }
    x + font8::ADVANCE[idx] as i32
}

fn draw_str(x: i32, y: i32, s: &str, color: u32) -> i32 {
    let mut cx = x;
    for b in s.bytes() {
        cx = draw_char(cx, y, b, color);
    }
    cx
}

const WALL_TOP: u32 = 0x0010_2540;
const WALL_BOTTOM: u32 = 0x0020_4A78;
const TASKBAR: u32 = 0x0016_1A1F;
const ACCENT: u32 = 0x0000_78D4;
const WINDOW_BG: u32 = 0x00F0_F2F5;
const TITLE: u32 = 0x002B_2B30;
const WHITE: u32 = 0x00FF_FFFF;
const CLOSE: u32 = 0x00C4_2B1C;
const INK: u32 = 0x0020_2833;

fn lerp_channel(a: u32, b: u32, t: u32) -> u32 {
    let mut out = 0u32;
    for shift in [16u32, 8, 0] {
        let ca = (a >> shift) & 0xff;
        let cb = (b >> shift) & 0xff;
        let c = (ca * (255 - t) + cb * t) / 255;
        out |= c << shift;
    }
    out
}


// ---------------- KiraFS ----------------
//
// 镜像随固件映像一起打包（include_bytes!），格式与 ARM 侧完全一致：
// 扇区 0 = 超级块 + 目录，每项 32 字节（name[24] + lba + size），数据从 data_lba 起。

static KFS_IMAGE: &[u8] = include_bytes!("kiraxfs.img");

#[derive(Clone, Copy)]
struct KfsEntry {
    name: [u8; 24],
    lba: u32,
    size: u32,
}

const KFS_MAX: usize = 64 * 1024;
static mut KFS_BUF: [u8; KFS_MAX] = [0; KFS_MAX];
static mut KFS_LEN: usize = 0;
static mut KFS_FROM_ESP: bool = false;

static mut KFS: [KfsEntry; 15] = [KfsEntry { name: [0; 24], lba: 0, size: 0 }; 15];
static mut KFS_COUNT: usize = 0;

fn rd32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

/// 第一个启动服务阶段做的一件有用的事：从 ESP 上把镜像文件读进内存。
/// 这样 U 盘启动时镜像跟着 ESP 走，不再依赖编译期打包。
fn kfs_load_from_esp(image: Handle, st: *mut SystemTable) -> bool {
    unsafe {
        let bs = (*st).boot_services;
        let handle_protocol: HandleProtocol = core::mem::transmute((*bs).handle_protocol);

        let mut li: *mut c_void = core::ptr::null_mut();
        if handle_protocol(image, &LOADED_IMAGE_GUID, &mut li) != 0 || li.is_null() {
            return false;
        }
        let dev = (*((li as *mut LoadedImage))).device_handle;

        let mut fs: *mut c_void = core::ptr::null_mut();
        if handle_protocol(dev, &SIMPLE_FS_GUID, &mut fs) != 0 || fs.is_null() {
            return false;
        }

        let open_volume: OpenVolume = core::mem::transmute((*(fs as *mut SimpleFs)).open_volume);
        let mut root: *mut c_void = core::ptr::null_mut();
        if open_volume(fs, &mut root) != 0 || root.is_null() {
            return false;
        }

        // \kiraxfs.img，UCS-2
        let name: [u16; 13] = [
            0x5C, 0x6B, 0x69, 0x72, 0x61, 0x78, 0x66, 0x73, 0x2E, 0x69, 0x6D, 0x67, 0,
        ];

        let open_fn: FileOpen = core::mem::transmute((*(root as *mut EfiFile)).open);
        let mut file: *mut c_void = core::ptr::null_mut();
        if open_fn(root, &mut file, name.as_ptr(), 1, 0) != 0 || file.is_null() {
            return false;
        }

        let read_fn: FileRead = core::mem::transmute((*(file as *mut EfiFile)).read);
        let mut total = 0usize;
        loop {
            if total >= KFS_MAX {
                break;
            }
            let mut chunk = KFS_MAX - total;
            let buf = core::ptr::addr_of_mut!(KFS_BUF) as *mut u8;
            if read_fn(file, &mut chunk, buf.add(total)) != 0 {
                break;
            }
            if chunk == 0 {
                break;
            }
            total += chunk;
        }
        KFS_LEN = total;

        let close_fn: unsafe extern "efiapi" fn(*mut c_void) -> Status =
            core::mem::transmute((*(file as *mut EfiFile)).close);
        close_fn(file);

        KFS_FROM_ESP = total >= 512;
        KFS_FROM_ESP
    }
}

fn kfs_image() -> &'static [u8] {
    unsafe {
        if KFS_LEN >= 512 {
            &KFS_BUF[..KFS_LEN]
        } else {
            KFS_IMAGE
        }
    }
}

fn kfs_mount() -> bool {
    let img = kfs_image();
    if img.len() < 16 || &img[0..4] != b"KXFS" {
        return false;
    }
    let count = (rd32(img, 8) as usize).min(15);
    unsafe {
        for i in 0..count {
            let base = 16 + i * 32;
            let mut name = [0u8; 24];
            name.copy_from_slice(&img[base..base + 24]);
            KFS[i] = KfsEntry {
                name,
                lba: rd32(img, base + 24),
                size: rd32(img, base + 28),
            };
        }
        KFS_COUNT = count;
    }
    true
}

fn kfs_name(i: usize) -> &'static str {
    unsafe {
        let e = &KFS[i];
        let end = e.name.iter().position(|&c| c == 0).unwrap_or(24);
        core::str::from_utf8(&e.name[..end]).unwrap_or("?")
    }
}

fn kfs_data(i: usize) -> &'static [u8] {
    unsafe {
        let e = &KFS[i];
        let start = e.lba as usize * 512;
        let size = e.size as usize;
        if start + size <= KFS_IMAGE.len() {
            &KFS_IMAGE[start..start + size]
        } else {
            &[]
        }
    }
}

const NAMES: [&str; 12] = [
    "boot.txt", "build.info", "gic.txt", "input.txt", "kernel.txt", "kfs.txt",
    "mmu.txt", "notes.txt", "readme.txt", "timer.txt", "todo.txt", "wm.txt",
];

const ST_NORMAL: u8 = 0;
const ST_MIN: u8 = 1;
const ST_MAX: u8 = 2;
const ST_CLOSED: u8 = 3;

struct Ui {
    wx: i32,
    wy: i32,
    ww: i32,
    wh: i32,
    state: u8,
    sel: i32,
    footer: &'static str,
    mx: i32,
    my: i32,
    left: bool,
    dragging: bool,
    grab_dx: i32,
    grab_dy: i32,
    clock: [u8; 8],
    view: bool,
    view_idx: i32,
}

static mut UI: Ui = Ui {
    wx: 192,
    wy: 120,
    ww: 640,
    wh: 400,
    state: ST_NORMAL,
    sel: -1,
    footer: "UEFI boot OK, PS/2 polling online",
    mx: 512,
    my: 384,
    left: false,
    dragging: false,
    grab_dx: 0,
    grab_dy: 0,
    clock: *b"00:00:00",
    view: false,
    view_idx: -1,
};

fn window_geom() {
    unsafe {
        let (w, h) = (SCREEN.w, SCREEN.h);
        match UI.state {
            ST_MAX => {
                UI.wx = 0;
                UI.wy = 0;
                UI.ww = w;
                UI.wh = h - 48;
            }
            ST_NORMAL => {
                UI.ww = 640;
                UI.wh = 400;
                if UI.wx < 0 {
                    UI.wx = 0;
                }
                if UI.wy < 0 {
                    UI.wy = 0;
                }
                if UI.wx + UI.ww > w {
                    UI.wx = w - UI.ww;
                }
                if UI.wy + UI.wh > h - 48 {
                    UI.wy = h - 48 - UI.wh;
                }
            }
            _ => {}
        }
    }
}

struct Rects {
    min: (i32, i32, i32, i32),
    max: (i32, i32, i32, i32),
    close: (i32, i32, i32, i32),
}

fn button_rects() -> Rects {
    unsafe {
        let (wx, wy, ww) = (UI.wx, UI.wy, UI.ww);
        let by = wy + 5;
        let close_x = wx + ww - 30;
        Rects {
            min: (close_x - 52, by, 22, 22),
            max: (close_x - 26, by, 22, 22),
            close: (close_x, by, 22, 22),
        }
    }
}

fn inside(r: (i32, i32, i32, i32), x: i32, y: i32) -> bool {
    x >= r.0 && y >= r.1 && x < r.0 + r.2 && y < r.1 + r.3
}

fn card_rect(i: i32) -> (i32, i32, i32, i32) {
    unsafe {
        let col = i % 4;
        let row = i / 4;
        (UI.wx + 196 + col * 104, UI.wy + 32 + 32 + row * 86, 88, 80)
    }
}

fn card_hit(x: i32, y: i32) -> i32 {
    for i in 0..12 {
        if inside(card_rect(i), x, y) {
            return i;
        }
    }
    -1
}

fn titlebar_hit(x: i32, y: i32) -> bool {
    unsafe {
        y >= UI.wy && y < UI.wy + 32 && x >= UI.wx && x < UI.wx + UI.ww
    }
}

fn taskbar_hit(x: i32, y: i32) -> bool {
    unsafe {
        let bar_y = SCREEN.h - 48;
        y >= bar_y && x >= 160 && x < 340
    }
}

fn paint_scene() {
    unsafe {
        let (w, h) = (SCREEN.w, SCREEN.h);
        for y in 0..h {
            let t = (y as u32 * 255) / h as u32;
            let c = lerp_channel(WALL_TOP, WALL_BOTTOM, t);
            fill(0, y, w, 1, c);
        }

        // 任务栏
        let bar_y = h - 48;
        fill(0, bar_y, w, 48, TASKBAR);
        fill(0, bar_y, w, 1, 0x002C_3238);
        fill(12, bar_y + 10, 28, 28, ACCENT);
        stroke(12, bar_y + 10, 28, 28, 0x0030_8FD0);
        draw_str(22, bar_y + 16, "K", WHITE);
        for i in 0..3 {
            let bx = 56 + i * 40;
            fill(bx, bar_y + 10, 28, 28, 0x0022_262B);
            stroke(bx, bar_y + 10, 28, 28, 0x002E_343A);
        }
        draw_str(176, bar_y + 18, "KiraX Explorer", 0x00E8_EEF5);
        if UI.state != ST_CLOSED {
            fill(176, h - 12, 150, 2, ACCENT);
        }
        paint_clock();

        if UI.state == ST_MIN || UI.state == ST_CLOSED {
            return;
        }

        window_geom();
        let (wx, wy, ww, wh) = (UI.wx, UI.wy, UI.ww, UI.wh);
        fill(wx, wy, ww, wh, WINDOW_BG);
        stroke(wx, wy, ww, wh, 0x005A_5A66);
        fill(wx + 1, wy + 1, ww - 2, 32, TITLE);
        fill(wx + 12, wy + 8, 16, 16, ACCENT);
        draw_str(wx + 17, wy + 8, "K", WHITE);
        if UI.view {
            let name = kfs_name(UI.view_idx as usize);
            draw_str(wx + 40, wy + 8, name, WHITE);
            draw_str(wx + 300, wy + 8, "KiraFS viewer", 0x00A8_B4C4);
        } else {
            draw_str(wx + 40, wy + 8, "KiraX Explorer", WHITE);
            draw_str(wx + 220, wy + 8, "x86_64 / UEFI", 0x00A8_B4C4);
        }

        // 三个标题按钮：画在标题栏上
        let r = button_rects();
        fill(r.min.0, r.min.1, 22, 22, 0x0032_3238);
        fill(r.min.0 + 5, r.min.1 + 11, 11, 2, WHITE);
        fill(r.max.0, r.max.1, 22, 22, 0x0032_3238);
        stroke(r.max.0 + 5, r.max.1 + 7, 9, 8, WHITE);
        if UI.state != ST_MAX {
            stroke(r.max.0 + 8, r.max.1 + 5, 9, 8, WHITE);
        }
        fill(r.close.0, r.close.1, 22, 22, CLOSE);
        for i in 0..10 {
            put(r.close.0 + 6 + i, r.close.1 + 6 + i, WHITE);
            put(r.close.0 + 15 - i, r.close.1 + 6 + i, WHITE);
        }

        // 侧栏
        let body_y = wy + 32;
        fill(wx + 1, body_y, 180, wh - 32, 0x00E8_ECF2);
        let items = [
            "Quick access",
            "Desktop",
            "Downloads",
            "Documents",
            "Pictures",
            "This PC",
            "Network",
        ];
        for (i, name) in items.iter().enumerate() {
            let ty = body_y + 20 + i as i32 * 26;
            fill(wx + 14, ty + 5, 6, 6, ACCENT);
            draw_str(wx + 28, ty, name, INK);
        }

        if UI.view {
            draw_viewer(wx, wy, ww, wh, body_y);
        } else {
            draw_str(wx + 196, body_y + 10, header_label(), INK);
            for i in 0..12 {
                let r = card_rect(i);
                let hot = UI.sel == i;
                fill(r.0, r.1, r.2, r.3, if hot { 0x00CA_E4F8 } else { 0x00D9_DFE7 });
                stroke(r.0, r.1, r.2, r.3, if hot { ACCENT } else { 0x00C2_C9D4 });
                fill(r.0 + 10, r.1 + 8, 68, 36, 0x00C6_CFDB);
                draw_str(r.0 + 6, r.1 + 48, kfs_name(i as usize), INK);
            }
        }

        draw_str(wx + 16, wy + wh - 21, UI.footer, 0x0030_3A46);
    }
}


fn header_label() -> &'static str {
    unsafe {
        if KFS_FROM_ESP {
            "KiraFS (12) - esp"
        } else {
            "KiraFS (12) - embedded"
        }
    }
}

fn back_rect() -> (i32, i32, i32, i32) {
    unsafe { (UI.wx + 196, UI.wy + UI.wh - 30, 60, 20) }
}

fn draw_viewer(wx: i32, wy: i32, ww: i32, wh: i32, body_y: i32) {
    unsafe {
        let i = UI.view_idx as usize;
        if i >= KFS_COUNT {
            return;
        }
        fill(wx + 181, body_y, ww - 181, wh - 32, 0x00FB_FCFE);
        fill(wx + 181, body_y, 1, wh - 32, 0x00DF_E4EC);

        let data = kfs_data(i);
        let left = wx + 196;
        let max_x = wx + ww - 16;
        let bottom = wy + wh - 42;
        let mut x = left;
        let mut y = body_y + 12;
        let mut shown = 0usize;
        for &b in data {
            if y > bottom {
                break;
            }
            if b == b'\n' {
                x = left;
                y += 16;
                shown += 1;
                continue;
            }
            if b == b'\r' {
                continue;
            }
            // 内置字体只有 ASCII：多字节字符画成一个浅灰方块，明确表示"有内容但没字形"，
            // 而不是悄悄吞掉。
            let adv = if (32..127).contains(&b) {
                font8::ADVANCE[(b - 32) as usize] as i32
            } else {
                8
            };
            if x + adv > max_x {
                x = left;
                y += 16;
            }
            if y > bottom {
                break;
            }
            if (32..127).contains(&b) {
                draw_char(x, y, b, INK);
            } else {
                fill(x, y + 3, 6, 10, 0x00C2_C9D4);
            }
            x += adv;
            shown += 1;
        }

        let r = back_rect();
        fill(r.0, r.1, r.2, r.3, 0x00D9_DFE7);
        stroke(r.0, r.1, r.2, r.3, ACCENT);
        draw_str(r.0 + 10, r.1 + 2, "Back", INK);
        let _ = (shown, left);
    }
}

fn paint_clock() {
    unsafe {
        let (w, h) = (SCREEN.w, SCREEN.h);
        let x = w - 96;
        let y = h - 48 + 16;
        fill(x - 8, h - 48, 96, 48, TASKBAR);
        draw_str(x, y, core::str::from_utf8(&UI.clock[..]).unwrap_or("--:--:--"), 0x00E8_EEF5);
    }
}

fn blit_rect(x: i32, y: i32, w: i32, h: i32) {
    unsafe {
        let base = SCREEN.base;
        if base.is_null() {
            return;
        }
        for yy in y..y + h {
            for xx in x..x + w {
                if xx < 0 || yy < 0 || xx >= SCREEN.w || yy >= SCREEN.h {
                    continue;
                }
                let idx = (yy * SCREEN.stride + xx) as usize;
                if idx < MAX_W * MAX_H {
                    core::ptr::write_volatile(base.add(idx), SHADOW[idx]);
                }
            }
        }
    }
}

fn present_all() {
    unsafe { blit_rect(0, 0, SCREEN.w, SCREEN.h) }
}

// 光标：12x18 的箭头，先铺黑边再填白，浅色窗口上也看得见
const CUR_W: i32 = 12;
const CUR_H: i32 = 18;
const CUR_ROWS: [u16; 18] = [
    0b1000_0000_0000,
    0b1100_0000_0000,
    0b1110_0000_0000,
    0b1111_0000_0000,
    0b1111_1000_0000,
    0b1111_1100_0000,
    0b1111_1110_0000,
    0b1111_1111_0000,
    0b1111_1111_1000,
    0b1111_1111_1100,
    0b1111_1000_0000,
    0b1111_0000_0000,
    0b1101_1000_0000,
    0b1000_1100_0000,
    0b0000_1100_0000,
    0b0000_0110_0000,
    0b0000_0110_0000,
    0b0000_0010_0000,
];

static mut CUR_SAVE: [u32; (CUR_W * CUR_H) as usize] = [0; (CUR_W * CUR_H) as usize];
static mut CUR_SAVED: bool = false;

fn cur_bit(x: i32, y: i32) -> bool {
    if x < 0 || y < 0 || x >= CUR_W || y >= CUR_H {
        return false;
    }
    CUR_ROWS[y as usize] & (0x8000u16 >> x) != 0
}

fn cursor_restore() {
    unsafe {
        if !CUR_SAVED {
            return;
        }
        for y in 0..CUR_H {
            for x in 0..CUR_W {
                blit_rect(UI.mx + x, UI.my + y, 1, 1);
            }
        }
    }
}

fn cursor_draw() {
    unsafe {
        let base = SCREEN.base;
        if base.is_null() {
            return;
        }
        for y in 0..CUR_H {
            for x in 0..CUR_W {
                let on = cur_bit(x, y);
                let edge = cur_bit(x - 1, y) || cur_bit(x + 1, y) || cur_bit(x, y - 1) || cur_bit(x, y + 1);
                if !on && !edge {
                    continue;
                }
                let px = UI.mx + x;
                let py = UI.my + y;
                if px < 0 || py < 0 || px >= SCREEN.w || py >= SCREEN.h {
                    continue;
                }
                let idx = (py * SCREEN.stride + px) as usize;
                if idx >= MAX_W * MAX_H {
                    continue;
                }
                CUR_SAVE[(y * CUR_W + x) as usize] = SHADOW[idx];
                core::ptr::write_volatile(base.add(idx), if on { WHITE } else { 0x0010_1014 });
            }
        }
        CUR_SAVED = true;
    }
}

fn redraw() {
    cursor_restore();
    unsafe { CUR_SAVED = false; }
    paint_scene();
    present_all();
    cursor_draw();
}

// ---------------- PS/2 controller, polled ----------------

unsafe fn outb(port: u16, v: u8) {
    core::arch::asm!("out dx, al", in("dx") port, in("al") v, options(nomem, nostack));
}

unsafe fn inb(port: u16) -> u8 {
    let v: u8;
    core::arch::asm!("in al, dx", in("dx") port, out("al") v, options(nomem, nostack));
    v
}

fn ps2_write(cmd: bool, v: u8) {
    unsafe {
        for _ in 0..100_000 {
            if inb(0x64) & 0x02 == 0 {
                outb(if cmd { 0x64 } else { 0x60 }, v);
                return;
            }
        }
    }
}

fn ps2_read() -> Option<u8> {
    unsafe {
        for _ in 0..100_000 {
            if inb(0x64) & 0x01 != 0 {
                return Some(inb(0x60));
            }
        }
    }
    None
}


const RING: usize = 256;
static mut KBD_BUF: [u8; RING] = [0; RING];
static mut KBD_H: usize = 0;
static mut KBD_T: usize = 0;
static mut MS_BUF: [u8; RING] = [0; RING];
static mut MS_H: usize = 0;
static mut MS_T: usize = 0;
static mut IRQ_KB: u64 = 0;
static mut IRQ_MS: u64 = 0;

/// 33 = 键盘, 34 = 鼠标。中断里只做一件小事：把 8042 的数据字节塞进环形缓冲。
#[no_mangle]
pub extern "C" fn io_irq(vector: u64) {
    unsafe {
        let status = inb(0x64);
        if status & 0x01 != 0 {
            let b = inb(0x60);
            // QEMU 的 q35 上 AUX 数据会挂在 IRQ1 上一起送，所以按状态位判来源，
            // 不能只看进来的向量号。
            let _ = vector;
            if status & 0x20 != 0 {
                IRQ_MS += 1;
                let t = MS_T;
                let n = (t + 1) % RING;
                if n != MS_H {
                    MS_BUF[t] = b;
                    MS_T = n;
                }
            } else {
                IRQ_KB += 1;
                let t = KBD_T;
                let n = (t + 1) % RING;
                if n != KBD_H {
                    KBD_BUF[t] = b;
                    KBD_T = n;
                }
            }
        }
        let apic = apic_base();
        core::ptr::write_volatile((apic + 0xB0) as *mut u32, 0);
    }
}

fn ps2_init() {
    // 关掉两个设备，清空缓冲区，改成轮询模式（中断位清零）
    ps2_write(true, 0xAD);
    ps2_write(true, 0xA7);
    unsafe {
        for _ in 0..32 {
            if inb(0x64) & 0x01 != 0 {
                let _ = inb(0x60);
            } else {
                break;
            }
        }
    }
    ps2_write(true, 0x20);
    let mut cfg = ps2_read().unwrap_or(0x40);
    cfg |= 0x03; // 打开 IRQ1（键盘）与 IRQ12（鼠标）
    cfg &= !0x20;
    cfg |= 0x40;
    ps2_write(true, 0x60);
    ps2_write(false, cfg);

    ps2_write(true, 0xAE); // 键盘
    ps2_write(true, 0xA8); // 鼠标

    // 鼠标：默认设置 + 打开数据上报
    ps2_write(true, 0xD4);
    ps2_write(false, 0xF6);
    let _ = ps2_read();
    ps2_write(true, 0xD4);
    ps2_write(false, 0xF4);
    let _ = ps2_read();
}

struct Mouse {
    buf: [u8; 3],
    n: usize,
}

static mut MOUSE: Mouse = Mouse { buf: [0; 3], n: 0 };

fn mouse_feed(b: u8) {
    unsafe {
        if MOUSE.n == 0 && b & 0x08 == 0 {
            return; // 丢掉残包
        }
        MOUSE.buf[MOUSE.n] = b;
        MOUSE.n += 1;
        if MOUSE.n < 3 {
            return;
        }
        MOUSE.n = 0;
        let f = MOUSE.buf[0];
        if f & 0xC0 != 0 {
            return; // 溢出包
        }
        let dx = MOUSE.buf[1] as i8 as i32;
        let dy = -(MOUSE.buf[2] as i8 as i32);
        let left = f & 0x01 != 0;
        on_mouse(dx, dy, left);
    }
}

fn on_mouse(dx: i32, dy: i32, left: bool) {
    unsafe {
        cursor_restore();
        CUR_SAVED = false;

        let mut dirty = false;

        if dx != 0 || dy != 0 {
            UI.mx = (UI.mx + dx).clamp(0, SCREEN.w - 1);
            UI.my = (UI.my + dy).clamp(0, SCREEN.h - 1);
            if UI.dragging && UI.left && UI.state == ST_NORMAL {
                UI.wx = UI.mx - UI.grab_dx;
                UI.wy = UI.my - UI.grab_dy;
                dirty = true;
            }
        }

        if left != UI.left {
            dirty = true;
            if left {
                let (x, y) = (UI.mx, UI.my);
                if UI.state == ST_MIN || UI.state == ST_CLOSED {
                    if taskbar_hit(x, y) {
                        UI.state = ST_NORMAL;
                        UI.footer = "restored from taskbar";
                    }
                } else {
                    let r = button_rects();
                    if inside(r.close, x, y) {
                        UI.state = ST_CLOSED;
                        UI.footer = "window closed, click the taskbar item";
                    } else if inside(r.min, x, y) {
                        UI.state = ST_MIN;
                        UI.footer = "window minimized";
                    } else if inside(r.max, x, y) {
                        UI.state = if UI.state == ST_MAX { ST_NORMAL } else { ST_MAX };
                        UI.footer = if UI.state == ST_MAX { "window maximized" } else { "window restored" };
                    } else if UI.view {
                        if inside(back_rect(), x, y) {
                            UI.view = false;
                            UI.footer = "back to KiraFS";
                        }
                    } else if card_hit(x, y) >= 0 {
                        let i = card_hit(x, y);
                        if UI.sel == i {
                            UI.view = true;
                            UI.view_idx = i;
                            UI.footer = "opened from KiraFS";
                        } else {
                            UI.sel = i;
                            UI.footer = "file selected";
                        }
                    } else if titlebar_hit(x, y) {
                        UI.dragging = true;
                        UI.grab_dx = x - UI.wx;
                        UI.grab_dy = y - UI.wy;
                    } else if taskbar_hit(x, y) {
                        UI.state = ST_NORMAL;
                        UI.footer = "taskbar item";
                    }
                }
            } else {
                UI.dragging = false;
            }
            UI.left = left;
        }

        if dirty {
            window_geom();
            paint_scene();
            present_all();
        }
        cursor_draw();
    }
}

fn clock_seconds() -> u64 {
    unsafe {
        let mut t = EfiTime::default();
        let rt = (*ST).runtime_services as *mut RuntimeServices;
        let get: GetTime = core::mem::transmute((*rt).get_time);
        if get(&mut t, core::ptr::null_mut()) != 0 {
            return 0;
        }
        (t.hour as u64) * 3600 + (t.minute as u64) * 60 + t.second as u64
    }
}

fn now_string() -> [u8; 8] {
    unsafe {
        let secs = if BASE_SECONDS == 0 {
            clock_seconds()
        } else {
            (BASE_SECONDS + TICKS / 100) % 86_400
        };
        let mut out = *b"00:00:00";
        out[0] = b'0' + ((secs / 3600) / 10) as u8;
        out[1] = b'0' + ((secs / 3600) % 10) as u8;
        out[3] = b'0' + ((secs / 60) % 60 / 10) as u8;
        out[4] = b'0' + ((secs / 60) % 60 % 10) as u8;
        out[6] = b'0' + (secs % 60 / 10) as u8;
        out[7] = b'0' + (secs % 60 % 10) as u8;
        out
    }
}


// ---------------- 自有 GDT / IDT / 页表 / APIC ----------------
//
// 固件留下的表能用，但内核不能永远借别人的。这里换成自己的一整套：
// 平铺身份映射 0..4G（2M 大页），MMIO 区改成非缓存；GDT 自己装；
// 中断走 IOAPIC + PIT，100Hz 的 tick 用来走时钟。

core::arch::global_asm!(
    r#"
    .section .text
    .global load_gdt64
load_gdt64:
    lgdt gdtr_desc(%rip)
    pushq $0x08
    leaq 1f(%rip), %rax
    pushq %rax
    lretq
1:
    movw $0x10, %ax
    movw %ax, %ds
    movw %ax, %es
    movw %ax, %ss
    movw %ax, %fs
    movw %ax, %gs
    ret

    .align 8
gdt_table:
    .quad 0
    .quad 0x00AF9A000000FFFF
    .quad 0x00CF92000000FFFF
gdt_end:
gdtr_desc:
    .word gdt_end - gdt_table - 1
    .quad gdt_table

    .macro ISR n
    .global isr\n
isr\n:
    movl $\n, %edi
    jmp isr_common
    .endm

    ISR 0
    ISR 1
    ISR 2
    ISR 3
    ISR 4
    ISR 5
    ISR 6
    ISR 7
    ISR 8
    ISR 9
    ISR 10
    ISR 11
    ISR 12
    ISR 13
    ISR 14
    ISR 15
    ISR 16
    ISR 17
    ISR 18
    ISR 19
    ISR 20
    ISR 21
    ISR 22
    ISR 23
    ISR 24
    ISR 25
    ISR 26
    ISR 27
    ISR 28
    ISR 29
    ISR 30
    ISR 31

isr_common:
    and $-16, %rsp
    call exception_halt
2:
    cli
    hlt
    jmp 2b

    .global isr_timer
isr_timer:
    push %rax
    push %rbx
    push %rcx
    push %rdx
    push %rsi
    push %rdi
    push %r8
    push %r9
    push %r10
    push %r11
    mov %rsp, %rbx
    and $-16, %rsp
    call timer_tick
    mov %rbx, %rsp
    pop %r11
    pop %r10
    pop %r9
    pop %r8
    pop %rdi
    pop %rsi
    pop %rdx
    pop %rcx
    pop %rbx
    pop %rax
    iretq

    .macro IRQ n
    .global irq\n
irq\n:
    push %rax
    push %rbx
    push %rcx
    push %rdx
    push %rsi
    push %rdi
    push %r8
    push %r9
    push %r10
    push %r11
    movl $\n, %edi
    mov %rsp, %rbx
    and $-16, %rsp
    call io_irq
    mov %rbx, %rsp
    pop %r11
    pop %r10
    pop %r9
    pop %r8
    pop %rdi
    pop %rsi
    pop %rdx
    pop %rcx
    pop %rbx
    pop %rax
    iretq
    .endm

    IRQ 33
    IRQ 34
"#,
    options(att_syntax)
);

extern "C" {
    fn load_gdt64();
    static isr_timer: u8;
    static isr0: u8;
    static irq33: u8;
    static irq34: u8;
}

#[repr(C, align(4096))]
struct PageTable {
    entries: [u64; 512],
}

static mut PML4: PageTable = PageTable { entries: [0; 512] };
static mut PDPT: PageTable = PageTable { entries: [0; 512] };
static mut PDS: [PageTable; 4] = [
    PageTable { entries: [0; 512] },
    PageTable { entries: [0; 512] },
    PageTable { entries: [0; 512] },
    PageTable { entries: [0; 512] },
];

static mut TICKS: u64 = 0;
static mut BASE_SECONDS: u64 = 0;
static mut CLOCK_DIRTY: bool = false;

fn build_page_tables() -> u64 {
    unsafe {
        let pml4 = core::ptr::addr_of_mut!(PML4) as u64;
        let pdpt = core::ptr::addr_of_mut!(PDPT) as u64;
        let pds = core::ptr::addr_of_mut!(PDS) as u64;
        PML4.entries[0] = pdpt | 0x3;
        for i in 0..4usize {
            let pd = pds + (i as u64) * 4096;
            PDPT.entries[i] = pd | 0x3;
            for j in 0..512usize {
                let phys = (i as u64) * 0x4000_0000 + (j as u64) * 0x20_0000;
                // 3G..4G 基本是 MMIO（帧缓冲、APIC、IOAPIC），关掉缓存
                let flags = if i == 3 { 0x9Bu64 } else { 0x83u64 };
                PDS[i].entries[j] = phys | flags;
            }
        }
        pml4
    }
}

fn load_cr3(v: u64) {
    unsafe { core::arch::asm!("mov cr3, {}", in(reg) v, options(nostack)) }
}

#[repr(C, packed)]
struct IdtPtr {
    limit: u16,
    base: u64,
}

static mut IDT: [[u64; 2]; 256] = [[0; 2]; 256];

fn gate(off: u64) -> [u64; 2] {
    let low = (off & 0xFFFF)
        | (0x08u64 << 16)
        | (0x8E00u64 << 32)
        | (((off >> 16) & 0xFFFF) << 48);
    let high = (off >> 32) & 0xFFFF_FFFF;
    [low, high]
}

fn install_idt() {
    unsafe {
        let base = core::ptr::addr_of_mut!(IDT) as *mut u64;
        let _ = base;
        // 异常桩在 asm 里是连续排列的，但每个桩长度不定，只能逐个取符号；
        // 这里用 32 个已知入口：isr0 起每段独立，因此逐个引用。
        let entries = exceptions_table();
        for i in 0..32usize {
            let g = gate(entries[i]);
            core::ptr::write_volatile(base.add(i * 2), g[0]);
            core::ptr::write_volatile(base.add(i * 2 + 1), g[1]);
        }
        let t = gate(core::ptr::addr_of!(isr_timer) as u64);
        core::ptr::write_volatile(base.add(32 * 2), t[0]);
        core::ptr::write_volatile(base.add(32 * 2 + 1), t[1]);
        let k = gate(core::ptr::addr_of!(irq33) as u64);
        core::ptr::write_volatile(base.add(33 * 2), k[0]);
        core::ptr::write_volatile(base.add(33 * 2 + 1), k[1]);
        let m = gate(core::ptr::addr_of!(irq34) as u64);
        core::ptr::write_volatile(base.add(34 * 2), m[0]);
        core::ptr::write_volatile(base.add(34 * 2 + 1), m[1]);
        let idtr = IdtPtr {
            limit: (256 * 16 - 1) as u16,
            base: base as u64,
        };
        core::arch::asm!("lidt [{}]", in(reg) &idtr, options(readonly, nostack, preserves_flags));
    }
}

fn exceptions_table() -> [u64; 32] {
    extern "C" {
        static isr0: u8; static isr1: u8; static isr2: u8; static isr3: u8;
        static isr4: u8; static isr5: u8; static isr6: u8; static isr7: u8;
        static isr8: u8; static isr9: u8; static isr10: u8; static isr11: u8;
        static isr12: u8; static isr13: u8; static isr14: u8; static isr15: u8;
        static isr16: u8; static isr17: u8; static isr18: u8; static isr19: u8;
        static isr20: u8; static isr21: u8; static isr22: u8; static isr23: u8;
        static isr24: u8; static isr25: u8; static isr26: u8; static isr27: u8;
        static isr28: u8; static isr29: u8; static isr30: u8; static isr31: u8;
    }
    unsafe {
        let a = |p: *const u8| p as u64;
        [
            a(core::ptr::addr_of!(isr0)), a(core::ptr::addr_of!(isr1)),
            a(core::ptr::addr_of!(isr2)), a(core::ptr::addr_of!(isr3)),
            a(core::ptr::addr_of!(isr4)), a(core::ptr::addr_of!(isr5)),
            a(core::ptr::addr_of!(isr6)), a(core::ptr::addr_of!(isr7)),
            a(core::ptr::addr_of!(isr8)), a(core::ptr::addr_of!(isr9)),
            a(core::ptr::addr_of!(isr10)), a(core::ptr::addr_of!(isr11)),
            a(core::ptr::addr_of!(isr12)), a(core::ptr::addr_of!(isr13)),
            a(core::ptr::addr_of!(isr14)), a(core::ptr::addr_of!(isr15)),
            a(core::ptr::addr_of!(isr16)), a(core::ptr::addr_of!(isr17)),
            a(core::ptr::addr_of!(isr18)), a(core::ptr::addr_of!(isr19)),
            a(core::ptr::addr_of!(isr20)), a(core::ptr::addr_of!(isr21)),
            a(core::ptr::addr_of!(isr22)), a(core::ptr::addr_of!(isr23)),
            a(core::ptr::addr_of!(isr24)), a(core::ptr::addr_of!(isr25)),
            a(core::ptr::addr_of!(isr26)), a(core::ptr::addr_of!(isr27)),
            a(core::ptr::addr_of!(isr28)), a(core::ptr::addr_of!(isr29)),
            a(core::ptr::addr_of!(isr30)), a(core::ptr::addr_of!(isr31)),
        ]
    }
}

unsafe fn serial_str(s: &str) {
    for b in s.bytes() {
        outb(0x3F8, b);
    }
}

unsafe fn serial_hex(v: u64) {
    for i in (0..16).rev() {
        let d = ((v >> (i * 4)) & 0xF) as u8;
        outb(0x3F8, if d < 10 { b'0' + d } else { b'a' + d - 10 });
    }
}

#[no_mangle]
pub extern "C" fn exception_halt(vector: u64) -> ! {
    unsafe {
        serial_str("\n[exc] vector ");
        serial_hex(vector);
        serial_str("\n");
        let base = SCREEN.base;
        if !base.is_null() {
            for i in 0..(1024 * 768) / 2 {
                core::ptr::write_volatile(base.add(i), 0x00A0_0010);
            }
        }
    }
    loop {
        unsafe { core::arch::asm!("cli; hlt", options(nomem, nostack)) }
    }
}

#[no_mangle]
pub extern "C" fn timer_tick() {
    unsafe {
        TICKS += 1;
        if TICKS % 100 == 0 {
            let s = now_string();
            if s != UI.clock {
                UI.clock = s;
                CLOCK_DIRTY = true;
            }
        }
        // EOI 给 APIC
        let apic = apic_base();
        core::ptr::write_volatile((apic + 0xB0) as *mut u32, 0);
    }
}

fn apic_base() -> u64 {
    unsafe {
        let lo: u32;
        let hi: u32;
        core::arch::asm!("rdmsr", in("ecx") 0x1Bu32, out("eax") lo, out("edx") hi, options(nostack));
        let v = ((hi as u64) << 32) | lo as u64;
        v & 0xFFFF_F000
    }
}

fn ioapic_read(reg: u32) -> u32 {
    unsafe {
        core::ptr::write_volatile(0xFEC0_0000u64 as *mut u32, reg);
        core::ptr::read_volatile((0xFEC0_0000u64 + 0x10) as *const u32)
    }
}

fn ioapic_write(reg: u32, val: u32) {
    unsafe {
        core::ptr::write_volatile(0xFEC0_0000u64 as *mut u32, reg);
        core::ptr::write_volatile((0xFEC0_0000u64 + 0x10) as *mut u32, val);
    }
}

fn arch_init() {
    unsafe {
        serial_str("\n[arch] gdt");
        load_gdt64();
        serial_str(" ok idt");
        install_idt();
        serial_str(" ok paging");
        serial_str(" idt-no-trap paging");
        let cr3 = build_page_tables();
        load_cr3(cr3);
        serial_str(" ok apic");

        // APIC：打开，屏蔽所有 LVT，只留定时器不用（用 PIT）
        let lo: u32;
        let hi: u32;
        core::arch::asm!("rdmsr", in("ecx") 0x1Bu32, out("eax") lo, out("edx") hi, options(nostack));
        let base = (((hi as u64) << 32) | lo as u64) | 0x800;
        core::arch::asm!("wrmsr", in("ecx") 0x1Bu32, in("eax") base as u32, in("edx") (base >> 32) as u32, options(nostack));
        let apic = base & 0xFFFF_F000;
        core::ptr::write_volatile((apic + 0xF0) as *mut u32, 0x1FF);

        // IOAPIC：PIT 在 GSI2，其余先屏蔽，避免固件留下的重定向乱进
        let max = (ioapic_read(1) >> 16) & 0xFF;
        for gsi in 0..=max {
            let reg = 0x10 + gsi * 2;
            ioapic_write(reg, 0x0001_0000); // masked
            ioapic_write(reg + 1, 0);
        }
        ioapic_write(0x10 + 2 * 2, 32); // GSI2 -> vector 32, PIT
        ioapic_write(0x10 + 2 * 2 + 1, 0);
        ioapic_write(0x10 + 1 * 2, 33); // GSI1 -> vector 33, keyboard
        ioapic_write(0x10 + 1 * 2 + 1, 0);
        ioapic_write(0x10 + 12 * 2, 34); // GSI12 -> vector 34, mouse
        ioapic_write(0x10 + 12 * 2 + 1, 0);

        // PIT 通道 0：100Hz
        outb(0x43, 0x34);
        outb(0x40, (11932 & 0xFF) as u8);
        outb(0x40, (11932 >> 8) as u8);

        serial_str(" ok pic sti");
        core::arch::asm!("sti", options(nomem, nostack));
        serial_str("\n");
    }
}

static mut ST: *mut SystemTable = core::ptr::null_mut();

#[export_name = "efi_main"]
pub extern "efiapi" fn efi_main(image: Handle, st: *mut SystemTable) -> Status {
    unsafe {
        ST = st;
        let bs = (*st).boot_services;
        let mut gop: *mut c_void = core::ptr::null_mut();
        let locate: LocateProtocol = core::mem::transmute((*bs).locate_protocol);
        if locate(&GOP_GUID, core::ptr::null_mut(), &mut gop) != 0 || gop.is_null() {
            return 1;
        }

        let g = gop as *mut Gop;
        let mode = (*g).mode;
        let info = (*mode).info;
        SCREEN.base = (*mode).frame_buffer_base as *mut u32;
        SCREEN.w = (*info).horizontal_resolution as i32;
        SCREEN.h = (*info).vertical_resolution as i32;
        if SCREEN.w > MAX_W as i32 || SCREEN.h > MAX_H as i32 {
            SCREEN.w = MAX_W as i32;
            SCREEN.h = MAX_H as i32;
        }
        let stride = (*info).pixels_per_scan_line as i32;
        SCREEN.stride = if stride >= SCREEN.w && stride <= MAX_W as i32 { stride } else { SCREEN.w };

        let from_esp = kfs_load_from_esp(image, st);
        let mounted = kfs_mount();
        let _ = (from_esp, mounted);
        // 第一帧：证明固件这段代码在自己的栈上真的能画
        paint_scene();
        present_all();

        // 让固件把控制权交出来，后面不再有 BootServices 可用
        let get_map: GetMemoryMap = core::mem::transmute((*bs).get_memory_map);
        let alloc: AllocatePool = core::mem::transmute((*bs).allocate_pool);
        let free: FreePool = core::mem::transmute((*bs).free_pool);
        let exit_bs: ExitBootServices = core::mem::transmute((*bs).exit_boot_services);

        let mut size: usize = 4096 * 8;
        let mut key: usize = 0;
        let mut desc_size: usize = 0;
        let mut desc_ver: u32 = 0;
        let mut map: *mut u8 = core::ptr::null_mut();
        if alloc(2, size, &mut map as *mut *mut u8 as *mut *mut c_void) != 0 {
            return 2;
        }
        let mut attempts = 0;
        loop {
            if get_map(&mut size, map, &mut key, &mut desc_size, &mut desc_ver) != 0 {
                size *= 2;
                let _ = free(map as *mut c_void);
                if alloc(2, size, &mut map as *mut *mut u8 as *mut *mut c_void) != 0 {
                    return 2;
                }
            }
            if exit_bs(image, key) == 0 {
                break;
            }
            attempts += 1;
            if attempts > 8 {
                return 3;
            }
        }

        core::arch::asm!("cli", options(nomem, nostack));
        ps2_init();
        BASE_SECONDS = clock_seconds();
        arch_init();

        UI.clock = now_string();
        redraw();

        loop {
            let mut busy = false;
            loop {
                let h = MS_H;
                if h == MS_T {
                    break;
                }
                let b = MS_BUF[h];
                MS_H = (h + 1) % RING;
                mouse_feed(b);
                busy = true;
            }
            while KBD_H != KBD_T {
                KBD_H = (KBD_H + 1) % RING;
            }

            if CLOCK_DIRTY {
                CLOCK_DIRTY = false;
                paint_clock();
                blit_rect(SCREEN.w - 112, SCREEN.h - 48, 112, 48);
                cursor_draw();
                busy = true;
            }

            if !busy {
                core::arch::asm!("sti; hlt", options(nomem, nostack));
            }
        }
    }
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
