//! KiraX OS 的 x86_64 UEFI 引导程序（第一个里程碑：真的把桌面画到屏幕上）。
//!
//! 这个 crate 不依赖任何第三方库，直接按 UEFI 规范手写结构体布局：
//! 从系统表拿到 BootServices，用 LocateProtocol 取 Graphics Output Protocol，
//! 再往 GOP 的线性帧缓冲里写像素。目的是验证「x86 上能引导、能拿到显存、
//! 能按我们的配色画出桌面骨架」，还不涉及中断、分页、内存管理。
//!
//! 字体数据与内核共用同一份（`font8.rs` 由 kernel/src/font8x16.rs 导出）。

#![no_std]
#![no_main]

mod font8;

use core::ffi::c_void;
use core::panic::PanicInfo;

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

type Handle = *mut c_void;
type Status = usize;

#[repr(C)]
struct Guid {
    d1: u32,
    d2: u16,
    d3: u16,
    d4: [u8; 8],
}

/// EFI_GRAPHICS_OUTPUT_PROTOCOL_GUID
const GOP_GUID: Guid = Guid {
    d1: 0x9042_a9de,
    d2: 0x23dc,
    d3: 0x4a38,
    d4: [0x96, 0xfb, 0x7a, 0xde, 0xd0, 0x80, 0x51, 0x6a],
};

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

/// 只声明到 LocateProtocol 为止，字段顺序必须与 UEFI 规范完全一致，
/// 少一个字段后面全部错位（这就是手写 ABI 最容易踩的坑）。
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

fn put(x: i32, y: i32, color: u32) {
    unsafe {
        if x < 0 || y < 0 || x >= SCREEN.w || y >= SCREEN.h {
            return;
        }
        let p = SCREEN.base.add((y * SCREEN.stride + x) as usize);
        core::ptr::write_volatile(p, color);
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

/// 画一个字符，返回下一个字符的 x 坐标
fn draw_char(x: i32, y: i32, ch: u8, color: u32) -> i32 {
    if ch < font8::FIRST_CHAR {
        return x;
    }
    let idx = (ch - font8::FIRST_CHAR) as usize;
    if idx >= 95 {
        return x;
    }
    let glyph = font8::GLYPHS[idx];
    for (row, bits) in glyph.iter().enumerate() {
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

fn paint_desktop() -> bool {
    let (w, h) = unsafe { (SCREEN.w, SCREEN.h) };
    if w <= 0 || h <= 0 {
        return false;
    }

    // 壁纸：逐行插值，避免整块重绘时的色带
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
    fill(176, h - 12, 150, 2, ACCENT);

    // 窗口
    let (wx, wy, ww, wh) = (192, 120, 640, 400);
    fill(wx, wy, ww, wh, WINDOW_BG);
    stroke(wx, wy, ww, wh, 0x005A_5A66);
    fill(wx + 1, wy + 1, ww - 2, 32, TITLE);
    fill(wx + 12, wy + 8, 16, 16, ACCENT);
    draw_str(wx + 17, wy + 8, "K", WHITE);
    draw_str(wx + 40, wy + 8, "KiraX Explorer", WHITE);
    draw_str(wx + 220, wy + 8, "x86_64 / UEFI", 0x00A8_B4C4);

    // 三个标题按钮
    let by = wy + 5;
    let close_x = wx + ww - 30;
    fill(close_x, by, 22, 22, CLOSE);
    let cx = close_x + 11;
    for i in 0..10 {
        put(cx - 5 + i, by + 6 + i, WHITE);
        put(cx + 4 - i, by + 6 + i, WHITE);
    }
    fill(close_x - 26, by, 22, 22, 0x0032_3238);
    stroke(close_x - 21, by + 7, 9, 8, WHITE);
    stroke(close_x - 24, by + 5, 9, 8, WHITE);
    fill(close_x - 52, by, 22, 22, 0x0032_3238);
    fill(close_x - 47, by + 11, 11, 2, WHITE);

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
        draw_str(wx + 28, ty, name, 0x0020_2833);
    }

    draw_str(wx + 196, body_y + 10, "KiraFS (12)", 0x0020_2833);
    let names = [
        "boot.txt", "build.info", "gic.txt", "input.txt", "kernel.txt", "kfs.txt",
        "mmu.txt", "notes.txt", "readme.txt", "timer.txt", "todo.txt", "wm.txt",
    ];
    for (i, name) in names.iter().enumerate() {
        let col = (i % 4) as i32;
        let row = (i / 4) as i32;
        let cx = wx + 196 + col * 104;
        let cy = body_y + 32 + row * 86;
        fill(cx, cy, 88, 80, 0x00D9_DFE7);
        stroke(cx, cy, 88, 80, 0x00C2_C9D4);
        fill(cx + 10, cy + 8, 68, 36, 0x00C6_CFDB);
        draw_str(cx + 6, cy + 48, name, 0x0020_2833);
    }

    draw_str(wx + 16, wy + wh - 21, "UEFI boot OK, drawn from GOP", 0x0030_3A46);
    true
}


unsafe fn outb(port: u16, v: u8) {
    core::arch::asm!("out dx, al", in("dx") port, in("al") v);
}
fn trace(ch: u8) { unsafe { outb(0x3F8, ch); } }
fn trace_hex(v: u64) {
    trace(b' ');
    for i in (0..16).rev() {
        let d = ((v >> (i * 4)) & 0xF) as u8;
        trace(if d < 10 { b'0' + d } else { b'a' + d - 10 });
    }
}

#[export_name = "efi_main"]
pub extern "efiapi" fn efi_main(_image: Handle, st: *mut SystemTable) -> Status {
    trace(b'A');
    let bs = unsafe { (*st).boot_services };
    let mut gop: *mut c_void = core::ptr::null_mut();
    let locate: LocateProtocol = unsafe { core::mem::transmute((*bs).locate_protocol) };
    let status = unsafe { locate(&GOP_GUID, core::ptr::null_mut(), &mut gop) };
    trace(b'B');
    if status != 0 || gop.is_null() {
        trace(b'X');
        return 1;
    }

    let g = gop as *mut Gop;
    let mode = unsafe { (*g).mode };
    let info = unsafe { (*mode).info };
    unsafe {
        SCREEN.base = (*mode).frame_buffer_base as *mut u32;
        SCREEN.w = (*info).horizontal_resolution as i32;
        SCREEN.h = (*info).vertical_resolution as i32;
        let stride = (*info).pixels_per_scan_line as i32;
        SCREEN.stride = if stride >= SCREEN.w && stride <= 8192 { stride } else { SCREEN.w };
    }

    trace(b'C');
    unsafe { trace_hex((*mode).frame_buffer_base); trace_hex((*g).mode as u64); trace_hex((*mode).info as u64); trace_hex(SCREEN.w as u64); trace_hex(SCREEN.h as u64); trace_hex(SCREEN.stride as u64); }
    if !paint_desktop() {
        trace(b'Y');
        return 1;
    }
    trace(b'D');

    // 画完就把 CPU 挂住；关掉看门狗，避免固件 5 分钟后复位
    let set_watchdog: unsafe extern "efiapi" fn(usize, u64, usize) -> Status =
        unsafe { core::mem::transmute((*bs).set_watchdog_timer) };
    unsafe {
        set_watchdog(0, 0, 0);
    }
    loop {
        core::hint::spin_loop();
    }
}
