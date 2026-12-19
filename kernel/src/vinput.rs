//! virtio-mmio 输入设备（键盘 / 鼠标）驱动，legacy（version 1）接口。
//!
//! ## 为什么是 legacy 接口
//!
//! QEMU `virt` 给出的 virtio-mmio 槽位在本机是 version 1（读 0x04 得到 1），
//! 也就是「legacy」寄存器布局：队列用 PFN/align 描述，没有 modern 的
//! desc/avail/used 三段地址寄存器。这套布局更省事，也不需要 feature 协商。
//!
//! ## 槽位
//!
//! `virt` 从 0x0A00_0000 起，每 0x200 一个槽，共 32 个。设备接到哪个槽由
//! 命令行 `-device virtio-keyboard-device,bus=virtio-mmio-bus.N` 决定。
//!
//! ## 队列布局（QueueAlign = 4096）
//!
//! ```text
//! base + 0x0000  描述符表  8 * 16 字节
//! base + 0x1000  avail 环  flags/idx + ring[8]
//! base + 0x2000  used 环   flags/idx + ring[8]{id,len}
//! ```
//!
//! 每个描述符都指向 8 字节的事件缓冲，属性为「设备可写」。设备把
//! `{type, code, value}` 写进去，然后推进 used.idx。

use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};

// ---------------------------------------------------------------------------
// MMIO 寄存器偏移（legacy）
// ---------------------------------------------------------------------------
const R_MAGIC: usize = 0x00;
const R_VERSION: usize = 0x04;
const R_DEVICE_ID: usize = 0x08;
const R_HOST_FEAT: usize = 0x10;
const R_HOST_FEAT_SEL: usize = 0x14;
const R_GUEST_FEAT_SEL: usize = 0x20;
const R_GUEST_FEAT: usize = 0x24;
const R_GUEST_PAGE_SIZE: usize = 0x28;
const R_QUEUE_SEL: usize = 0x30;
const R_QUEUE_NUM_MAX: usize = 0x34;
const R_QUEUE_NUM: usize = 0x38;
const R_QUEUE_ALIGN: usize = 0x3c;
const R_QUEUE_PFN: usize = 0x40;
const R_QUEUE_NOTIFY: usize = 0x50;
const R_INT_STATUS: usize = 0x60;
const R_INT_ACK: usize = 0x64;
const R_STATUS: usize = 0x70;
const R_QUEUE_READY: usize = 0x44;
const R_QDESC_L: usize = 0x80;
const R_QDESC_H: usize = 0x84;
const R_QDRIVER_L: usize = 0x90;
const R_QDRIVER_H: usize = 0x94;
const R_QDEVICE_L: usize = 0xa0;
const R_QDEVICE_H: usize = 0xa4;
const R_CONFIG: usize = 0x80;

const MAGIC: u32 = 0x7472_6976;
const DEV_INPUT: u32 = 18;

const S_ACK: u32 = 1;
const S_DRIVER: u32 = 2;
const S_DRIVER_OK: u32 = 4;
const S_FEATURES_OK: u32 = 8;

const VQ_BASE: usize = 0x0a00_0000;
const VQ_STRIDE: usize = 0x200;
const VQ_SLOTS: usize = 32;

/// 队列深度（同时也是描述符数量）
const QN: usize = 8;
const PAGE: usize = 4096;

// ---------------------------------------------------------------------------
// 队列结构体
// ---------------------------------------------------------------------------
#[repr(C)]
#[derive(Clone, Copy)]
struct Desc {
    addr: u64,
    len: u32,
    flags: u16,
    next: u16,
}

#[repr(C)]
struct Avail {
    flags: u16,
    idx: u16,
    ring: [u16; QN],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct UsedElem {
    id: u32,
    len: u32,
}

#[repr(C)]
struct Used {
    flags: u16,
    idx: u16,
    ring: [UsedElem; QN],
}

/// 三段队列内存，必须页对齐（desc 页 + avail 页 + used 页）
#[repr(align(4096))]
struct VqMem([u8; PAGE * 3]);

/// 事件缓冲，8 字节对齐
#[repr(align(8))]
struct EvBuf([u8; 8 * QN]);

static mut KBD_MEM: VqMem = VqMem([0; PAGE * 3]);
static mut MOUSE_MEM: VqMem = VqMem([0; PAGE * 3]);
static mut KBD_EV: EvBuf = EvBuf([0; 8 * QN]);
static mut MOUSE_EV: EvBuf = EvBuf([0; 8 * QN]);

/// 一台输入设备的运行状态
struct Dev {
    base: usize,
    mem: usize,
    ev: usize,
    last_used: u16,
    alive: bool,
}

static mut KBD: Option<Dev> = None;
static mut MOUSE: Option<Dev> = None;

// ---------------------------------------------------------------------------
// 对外状态：光标与最近一次输入
// ---------------------------------------------------------------------------
pub static CURSOR_X: AtomicI32 = AtomicI32::new(512);
pub static CURSOR_Y: AtomicI32 = AtomicI32::new(384);
/// 最近按下的键：高 16 位是 code，低 16 位是 value
pub static LAST_KEY: AtomicU32 = AtomicU32::new(0);
/// 键盘事件总数
pub static KEY_COUNT: AtomicU32 = AtomicU32::new(0);
/// 是否已经接到设备
pub static READY: AtomicBool = AtomicBool::new(false);
/// 左键是否按下、是否正在拖窗口，以及按下点相对窗口原点的偏移
pub static DRAGGING: AtomicBool = AtomicBool::new(false);
/// Tab 切换的「移动窗口」模式：开着的时候鼠标移动直接搬窗口，
/// 不依赖能否精确点在标题栏上（VNC 的相对指针会漂）
pub static MOVE_MODE: AtomicBool = AtomicBool::new(false);
static GRAB_DX: AtomicI32 = AtomicI32::new(0);
static GRAB_DY: AtomicI32 = AtomicI32::new(0);

fn mmio_r(base: usize, off: usize) -> u32 {
    unsafe { core::ptr::read_volatile((base + off) as *const u32) }
}

fn mmio_w(base: usize, off: usize, v: u32) {
    unsafe { core::ptr::write_volatile((base + off) as *mut u32, v) }
}

/// 读设备名字（config 空间 select=1）。返回长度，内容写进 buf。
fn read_name(base: usize, buf: &mut [u8]) -> usize {
    unsafe {
        let p = (base + R_CONFIG) as *mut u8;
        core::ptr::write_volatile(p, 1); // select = VIRTIO_INPUT_CFG_ID_NAME
        core::ptr::write_volatile(p.add(1), 0); // subsel
        let size = core::ptr::read_volatile(p.add(2)) as usize;
        let n = if size < buf.len() { size } else { buf.len() };
        for i in 0..n {
            buf[i] = core::ptr::read_volatile(p.add(8 + i));
        }
        n
    }
}

/// 初始化一个队列并让设备开始投递事件
unsafe fn setup(base: usize, mem_ptr: *mut u8, ev_ptr: *mut u8) -> Option<Dev> {
    let max = mmio_r(base, R_QUEUE_NUM_MAX) as usize;
    if max < QN {
        return None;
    }
    let version = mmio_r(base, R_VERSION);

    // 1) 状态机：复位 -> ACK -> DRIVER
    mmio_w(base, R_STATUS, 0);
    let mut st = 0u32;
    st |= S_ACK;
    mmio_w(base, R_STATUS, st);
    st |= S_DRIVER;
    mmio_w(base, R_STATUS, st);

    // 2) 特性协商
    let version = mmio_r(base, R_VERSION);
    if version >= 2 {
        // modern 必须显式接受 VIRTIO_F_VERSION_1 = bit 32（高字 bit0）
        mmio_w(base, R_HOST_FEAT_SEL, 1);
        let hi = mmio_r(base, R_HOST_FEAT);
        if hi & 1 == 0 {
            return None; // 设备不支持 v1，无法按 modern 走
        }
        mmio_w(base, R_GUEST_FEAT_SEL, 1);
        mmio_w(base, R_GUEST_FEAT, 1);
        mmio_w(base, R_GUEST_FEAT_SEL, 0);
        mmio_w(base, R_GUEST_FEAT, 0);
    } else {
        mmio_w(base, R_HOST_FEAT_SEL, 0);
        let _host = mmio_r(base, R_HOST_FEAT);
        mmio_w(base, R_GUEST_FEAT_SEL, 0);
        mmio_w(base, R_GUEST_FEAT, 0);
    }
    st |= S_FEATURES_OK;
    mmio_w(base, R_STATUS, st);
    if mmio_r(base, R_STATUS) & S_FEATURES_OK == 0 {
        return None;
    }

    let mem = mem_ptr as usize;
    let ev = ev_ptr as usize;

    // 3) 队列 0：两套传输的寄存器语义不同
    mmio_w(base, R_QUEUE_SEL, 0);
    if version >= 2 {
        // modern：descriptor / driver(avail) / device(used) 三个地址显式给出，
        // QueueNum 真正生效，不再有 align 的概念
        mmio_w(base, R_QUEUE_READY, 0);
        mmio_w(base, R_QUEUE_NUM, QN as u32);
        mmio_w(base, R_QDESC_L, mem as u32);
        mmio_w(base, R_QDESC_H, ((mem as u64) >> 32) as u32);
        mmio_w(base, R_QDRIVER_L, (mem + PAGE) as u32);
        mmio_w(base, R_QDRIVER_H, (((mem + PAGE) as u64) >> 32) as u32);
        mmio_w(base, R_QDEVICE_L, (mem + PAGE * 2) as u32);
        mmio_w(base, R_QDEVICE_H, (((mem + PAGE * 2) as u64) >> 32) as u32);
    } else {
        // legacy：PFN + align
        mmio_w(base, R_GUEST_PAGE_SIZE, PAGE as u32);
        mmio_w(base, R_QUEUE_NUM, QN as u32);
        mmio_w(base, R_QUEUE_ALIGN, PAGE as u32);
    }

    // 描述符表
    let desc = mem as *mut Desc;
    for i in 0..QN {
        core::ptr::write_volatile(
            desc.add(i),
            Desc {
                addr: (ev + i * 8) as u64,
                len: 8,
                flags: 2, // VRING_DESC_F_WRITE：设备写入
                next: 0,
            },
        );
    }

    // avail 环：把 8 个描述符全部交出去
    let avail = (mem + PAGE) as *mut Avail;
    core::ptr::write_volatile(&mut (*avail).flags, 0);
    for i in 0..QN {
        core::ptr::write_volatile(&mut (*avail).ring[i], i as u16);
    }
    core::ptr::write_volatile(&mut (*avail).idx, QN as u16);

    // used 环清零
    let used = (mem + PAGE * 2) as *mut Used;
    core::ptr::write_volatile(&mut (*used).flags, 0);
    core::ptr::write_volatile(&mut (*used).idx, 0);

    if version >= 2 {
        mmio_w(base, R_QUEUE_READY, 1);
    } else {
        mmio_w(base, R_QUEUE_PFN, (mem >> 12) as u32);
    }
    crate::klog!(
        "[input] q0 v{} nummax={} ready={}",
        version,
        mmio_r(base, R_QUEUE_NUM_MAX),
        if version >= 2 { mmio_r(base, R_QUEUE_READY) } else { 1 }
    );

    // 4) 上线
    st |= S_DRIVER_OK;
    mmio_w(base, R_STATUS, st);
    mmio_w(base, R_QUEUE_NOTIFY, 0);

    Some(Dev {
        base,
        mem,
        ev,
        last_used: 0,
        alive: true,
    })
}

/// 扫描所有槽位，第一个输入设备当键盘，第二个当鼠标
pub fn init() -> usize {
    let mut found = 0usize;
    for i in 0..VQ_SLOTS {
        let base = VQ_BASE + i * VQ_STRIDE;
        if mmio_r(base, R_MAGIC) != MAGIC {
            continue;
        }
        if mmio_r(base, R_DEVICE_ID) != DEV_INPUT {
            continue;
        }
        let mut name = [0u8; 32];
        let n = read_name(base, &mut name);
        let name = core::str::from_utf8(&name[..n]).unwrap_or("?");

        unsafe {
            let (mem, ev): (*mut u8, *mut u8) = if found == 0 {
                (&raw mut KBD_MEM as *mut u8, &raw mut KBD_EV as *mut u8)
            } else {
                (&raw mut MOUSE_MEM as *mut u8, &raw mut MOUSE_EV as *mut u8)
            };
            match setup(base, mem, ev) {
                Some(d) => {
                    if found == 0 {
                        KBD = Some(d);
                    } else {
                        MOUSE = Some(d);
                    }
                    crate::klog!("[input] slot{} @{:#x} \"{}\" queue ready", i, base, name);
                    found += 1;
                }
                None => crate::klog!("[input] slot{} @{:#x} \"{}\" setup failed", i, base, name),
            }
        }
    }
    if found > 0 {
        READY.store(true, Ordering::Release);
    }
    found
}

/// 从 used 环取走已完成的缓冲，回收后重新投递
unsafe fn drain(d: &mut Dev, mut on_event: impl FnMut(u16, u16, u32)) {
    let used = (d.mem + PAGE * 2) as *const Used;
    let uidx = core::ptr::read_volatile(&(*used).idx);

    // 中断状态寄存器读一次即清，避免反复触发（本驱动用轮询，不接 GIC 线）
    let _is = mmio_r(d.base, R_INT_STATUS);
    mmio_w(d.base, R_INT_ACK, 0xffff_ffff);

    while d.last_used != uidx {
        let slot = (d.last_used as usize) % QN;
        let e = core::ptr::read_volatile(&(*used).ring[slot]);
        let id = e.id as usize;
        if id < QN && e.len >= 8 {
            let p = (d.ev + id * 8) as *const u16;
            let ty = core::ptr::read_volatile(p);
            let code = core::ptr::read_volatile(p.add(1));
            let val = core::ptr::read_volatile((d.ev + id * 8 + 4) as *const u32);
            on_event(ty, code, val);

            // 还回去：avail.ring[idx % QN] = id; idx++
            let avail = (d.mem + PAGE) as *mut Avail;
            let ai = core::ptr::read_volatile(&(*avail).idx);
            core::ptr::write_volatile(&mut (*avail).ring[(ai as usize) % QN], id as u16);
            core::ptr::write_volatile(&mut (*avail).idx, ai.wrapping_add(1));
            mmio_w(d.base, R_QUEUE_NOTIFY, 0);
        }
        d.last_used = d.last_used.wrapping_add(1);
    }
}

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const EV_ABS: u16 = 3;
/// QEMU virtio-tablet 的绝对坐标量程
const ABS_MAX: i32 = 0x7fff;
/// Linux input 的左键码
const BTN_LEFT: u16 = 0x110;
/// KEY_TAB：切换「移动窗口」模式
const KEY_TAB: u16 = 15;

/// 轮询键盘与鼠标，返回本次处理的按键数（用于决定是否重画）
pub fn poll() -> u32 {
    if !READY.load(Ordering::Acquire) {
        return 0;
    }
    let mut keys = 0u32;

    unsafe {
        if let Some(d) = (&raw mut KBD).as_mut().and_then(|o| o.as_mut()) {
            // 分两次借用：on_event 里不碰 KBD，避免别名
            drain(d, |ty, code, val| {
                if ty == EV_KEY {
                    LAST_KEY.store(((code as u32) << 16) | (val & 0xFFFF), Ordering::Relaxed);
                    if val == 1 && code == KEY_TAB {
                        let on = !MOVE_MODE.load(Ordering::Relaxed);
                        MOVE_MODE.store(on, Ordering::Relaxed);
                        crate::klog!("[wm] move mode {}", if on { "on" } else { "off" });
                    }
                    if val == 1 {
                        KEY_COUNT.fetch_add(1, Ordering::Relaxed);
                        keys += 1;
                    }
                }
            });
        }

        if let Some(d) = (&raw mut MOUSE).as_mut().and_then(|o| o.as_mut()) {
            drain(d, |ty, code, val| {
                // 左键：按下时若命中标题栏就开始拖
                if ty == EV_KEY && code == BTN_LEFT {
                    let (cx, cy) = (
                        CURSOR_X.load(Ordering::Relaxed),
                        CURSOR_Y.load(Ordering::Relaxed),
                    );
                    if val == 1 {
                        // 先判三键，再判任务栏标签，最后才是拖动标题栏
                        if let Some(idx) = crate::ramfb::hit_button(cx, cy) {
                            crate::ramfb::press_button(idx);
                            crate::klog!(
                                "[wm] button {} -> state {}",
                                match idx {
                                    0 => "minimize",
                                    1 => "maximize",
                                    _ => "close",
                                },
                                crate::ramfb::WIN_STATE.load(Ordering::Relaxed)
                            );
                            crate::ramfb::paint_scene();
                        } else if crate::ramfb::taskbar_item_hit(cx, cy) {
                            crate::ramfb::press_taskbar_item();
                            crate::klog!(
                                "[wm] taskbar item -> state {}",
                                crate::ramfb::WIN_STATE.load(Ordering::Relaxed)
                            );
                            crate::ramfb::paint_scene();
                        } else if crate::ramfb::view_back_hit(cx, cy) {
                            crate::ramfb::close_view();
                            crate::klog!("[wm] close viewer");
                            crate::ramfb::paint_scene();
                        } else if let Some(i) = crate::ramfb::hit_card(cx, cy) {
                            // 第一次点选中，再点同一个才是打开
                            if crate::ramfb::selected() == i as i32 {
                                if crate::ramfb::open_file(i) {
                                    crate::klog!("[wm] open file {}", i);
                                }
                            } else {
                                crate::ramfb::press_card(i);
                                crate::klog!("[wm] select file {}", i);
                            }
                            crate::ramfb::paint_scene();
                        } else if crate::ramfb::titlebar_hit(cx, cy) {
                            let (wx, wy, _, _) = crate::ramfb::window_geom().unwrap_or((0, 0, 0, 0));
                            GRAB_DX.store(cx - wx as i32, Ordering::Relaxed);
                            GRAB_DY.store(cy - wy as i32, Ordering::Relaxed);
                            DRAGGING.store(true, Ordering::Relaxed);
                            crate::klog!("[wm] grab titlebar at ({}, {})", cx, cy);
                        } else {
                            crate::klog!("[wm] click at ({}, {}) - no target", cx, cy);
                        }
                    } else if val == 0 {
                        if DRAGGING.load(Ordering::Relaxed) || MOVE_MODE.load(Ordering::Relaxed) {
                            DRAGGING.store(false, Ordering::Relaxed);
                            crate::klog!(
                                "[wm] drop at ({}, {})",
                                crate::ramfb::WIN_X.load(Ordering::Relaxed),
                                crate::ramfb::WIN_Y.load(Ordering::Relaxed)
                            );
                        }
                    }
                }

                // 绝对指针（virtio-tablet）：直接按量程换算成屏幕坐标，没有累积漂移
                if ty == EV_ABS {
                    let (w, h) = (
                        crate::ramfb::FB_W as i32,
                        crate::ramfb::FB_H as i32,
                    );
                    let mut moved = false;
                    match code {
                        0 => {
                            let v = (val as i32).clamp(0, ABS_MAX);
                            CURSOR_X.store(v * (w - 1) / ABS_MAX, Ordering::Relaxed);
                            moved = true;
                        }
                        1 => {
                            let v = (val as i32).clamp(0, ABS_MAX);
                            CURSOR_Y.store(v * (h - 1) / ABS_MAX, Ordering::Relaxed);
                            moved = true;
                        }
                        _ => {}
                    }
                    if moved {
                        if DRAGGING.load(Ordering::Relaxed) || MOVE_MODE.load(Ordering::Relaxed) {
                            let nx = CURSOR_X.load(Ordering::Relaxed) - GRAB_DX.load(Ordering::Relaxed);
                            let ny = CURSOR_Y.load(Ordering::Relaxed) - GRAB_DY.load(Ordering::Relaxed);
                            // 夹住位置：标题栏始终留在屏幕内，避免拖丢
                            let maxx = crate::ramfb::FB_W as i32 - 160;
                            let maxy = crate::ramfb::FB_H as i32 - crate::ramfb::TITLE_H as i32 - 60;
                            crate::ramfb::WIN_X.store(nx.clamp(0, maxx), Ordering::Relaxed);
                            crate::ramfb::WIN_Y.store(ny.clamp(0, maxy), Ordering::Relaxed);
                            crate::ramfb::paint_scene();
                        } else {
                            crate::ramfb::cursor_redraw();
                        }
                    }
                }

                if ty == EV_REL {
                    let (dx, dy) = match code {
                        0 => (val as i32, 0), // REL_X
                        1 => (0, val as i32), // REL_Y
                        _ => (0, 0),
                    };
                    if dx != 0 || dy != 0 {
                        let mut x = CURSOR_X.load(Ordering::Relaxed) + dx;
                        let mut y = CURSOR_Y.load(Ordering::Relaxed) + dy;
                        let (w, h) = (crate::ramfb::FB_W as i32, crate::ramfb::FB_H as i32);
                        if x < 0 {
                            x = 0;
                        }
                        if y < 0 {
                            y = 0;
                        }
                        if x > w - 2 {
                            x = w - 2;
                        }
                        if y > h - 2 {
                            y = h - 2;
                        }
                        CURSOR_X.store(x, Ordering::Relaxed);
                        CURSOR_Y.store(y, Ordering::Relaxed);

                        if DRAGGING.load(Ordering::Relaxed) || MOVE_MODE.load(Ordering::Relaxed) {
                            let nx = x - GRAB_DX.load(Ordering::Relaxed);
                            let ny = y - GRAB_DY.load(Ordering::Relaxed);
                            // 夹住位置：标题栏始终留在屏幕内，避免拖丢
                            let maxx = crate::ramfb::FB_W as i32 - 160;
                            let maxy = crate::ramfb::FB_H as i32 - crate::ramfb::TITLE_H as i32 - 60;
                            crate::ramfb::WIN_X.store(nx.clamp(0, maxx), Ordering::Relaxed);
                            crate::ramfb::WIN_Y.store(ny.clamp(0, maxy), Ordering::Relaxed);
                            crate::ramfb::paint_scene();
                        } else {
                            crate::ramfb::cursor_redraw();
                        }
                    }
                }
            });
        }
    }

    keys
}

/// 供 UI 显示：最近一次按键的可读描述
pub fn last_key_text(buf: &mut [u8; 8]) -> usize {
    let v = LAST_KEY.load(Ordering::Relaxed);
    let code = (v >> 16) as u16;
    let val = v as u16;
    // 显示成 K<code> 或 U<code>
    buf[0] = if val == 0 {
        b'U'
    } else if val == 2 {
        b'R'
    } else {
        b'K'
    };
    let mut c = code;
    let mut i = 5;
    buf[4] = b'0';
    while c > 0 && i > 1 {
        i -= 1;
        buf[i] = b'0' + (c % 10) as u8;
        c /= 10;
    }
    buf[1] = b' ';
    buf[2] = b'#';
    buf[3] = b' ';
    // 简单左移对齐，返回有效长度 6
    let _ = i;
    6
}