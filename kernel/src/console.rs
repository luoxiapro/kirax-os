//! 控制台适配层：运行时按 SoC 自动选择串口驱动。
//!
//! - 树莓派 2（Cortex-A7）：mini UART（AUX 外设）
//! - 树莓派 3B（Cortex-A53）：PL011（UART0，GPIO14/15 主串口）
//! - AArch64（仅 Pi3）：PL011
//!
//! 一份内核镜像同时携带两个驱动，启动时通过 `soc::use_pl011()` 判定
//! 输出走哪个串口；两个驱动的 `init()` 都会执行（AUX 与 UART0 是不同
//! 外设，互不干扰），之后所有输出按选定端口转发。
//!
//! 内核其它模块一律通过 `console::CONSOLE` 与 `klog!` 输出，不感知硬件差异。

use crate::pl011::Pl011;
use crate::soc;
use crate::sync::SpinLock;
use core::fmt;

#[cfg(not(target_arch = "aarch64"))]
use crate::uart::MiniUart;

/// 串口端口选择
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SerialKind {
    Mini,
    Pl011,
}

/// 统一控制台：同时持有 mini UART 与 PL011 驱动，按 `kind` 转发输出。
pub struct Console {
    kind: SerialKind,
    #[cfg(not(target_arch = "aarch64"))]
    mini: MiniUart,
    pl011: Pl011,
}

impl Console {
    pub const fn new() -> Self {
        Console {
            kind: SerialKind::Pl011, // 初始占位，init() 时按 SoC 修正
            #[cfg(not(target_arch = "aarch64"))]
            mini: MiniUart::new(),
            pl011: Pl011::new(),
        }
    }

    /// 初始化全部串口驱动，并按 SoC 选定输出端口。
    pub fn init(&mut self) {
        // virt 平台：无 AUX mini UART，跳过其初始化；强制 PL011@0x09000000。
        #[cfg(all(not(target_arch = "aarch64"), not(feature = "board_virt")))]
        self.mini.init();
        self.pl011.init();
        #[cfg(feature = "board_virt")]
        {
            self.kind = SerialKind::Pl011;
        }
        #[cfg(not(feature = "board_virt"))]
        {
            self.kind = if soc::use_pl011() {
                SerialKind::Pl011
            } else {
                SerialKind::Mini
            };
        }
    }

    #[inline]
    pub fn putc(&self, c: u8) {
        match self.kind {
            SerialKind::Mini => {
                #[cfg(not(target_arch = "aarch64"))]
                self.mini.putc(c);
            }
            SerialKind::Pl011 => self.pl011.putc(c),
        }
    }

    #[inline]
    pub fn puts(&self, s: &str) {
        match self.kind {
            SerialKind::Mini => {
                #[cfg(not(target_arch = "aarch64"))]
                self.mini.puts(s);
            }
            SerialKind::Pl011 => self.pl011.puts(s),
        }
    }

    /// 阻塞读一个字节
    #[inline]
    pub fn getc(&self) -> u8 {
        if self.kind == SerialKind::Pl011 {
            self.pl011.getc()
        } else {
            #[cfg(not(target_arch = "aarch64"))]
            {
                self.mini.getc()
            }
            #[cfg(target_arch = "aarch64")]
            {
                unreachable!("AArch64 恒为 PL011")
            }
        }
    }

    /// 非阻塞读（无数据返回 None）
    #[inline]
    pub fn getc_nowait(&self) -> Option<u8> {
        if self.kind == SerialKind::Pl011 {
            self.pl011.getc_nowait()
        } else {
            #[cfg(not(target_arch = "aarch64"))]
            {
                self.mini.getc_nowait()
            }
            #[cfg(target_arch = "aarch64")]
            {
                unreachable!("AArch64 恒为 PL011")
            }
        }
    }
}

impl fmt::Write for Console {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.puts(s);
        Ok(())
    }
}

/// 全局控制台（内核各模块经 klog!/console::CONSOLE 使用）
pub static CONSOLE: SpinLock<Console> = SpinLock::new(Console::new());

// ============================================================================
// 自带格式化器（不依赖 core::fmt）
//
// 背景：QEMU virt 上 `write!` / `format_args!` 路径会让内核静默中止，
// 而裸 puts 完全正常。为了让引导日志在任何情况下都能输出，klog! 改为
// 使用本模块内的极简格式化器，支持 `{}`、`{:x}`、`{:X}`、`{:#x}`、
// `{:010x}`、`{:>8}`。
// ============================================================================

/// 一个待格式化参数
#[derive(Clone, Copy)]
pub enum Arg<'a> {
    Str(&'a str),
    U(u64),
    I(i64),
    Ch(char),
    Bool(bool),
    None,
}

/// 把常见类型转成 [`Arg`]
pub trait IntoArg<'a> {
    fn into_arg(self) -> Arg<'a>;
}

impl<'a> IntoArg<'a> for &'a str {
    fn into_arg(self) -> Arg<'a> {
        Arg::Str(self)
    }
}

impl<'a> IntoArg<'a> for &'a alloc::string::String {
    fn into_arg(self) -> Arg<'a> {
        Arg::Str(self.as_str())
    }
}

impl<'a> IntoArg<'a> for char {
    fn into_arg(self) -> Arg<'a> {
        Arg::Ch(self)
    }
}

impl<'a> IntoArg<'a> for bool {
    fn into_arg(self) -> Arg<'a> {
        Arg::Bool(self)
    }
}

macro_rules! impl_uint_arg {
    ($($t:ty),*) => {
        $(impl<'a> IntoArg<'a> for $t {
            fn into_arg(self) -> Arg<'a> { Arg::U(self as u64) }
        })*
    };
}

macro_rules! impl_int_arg {
    ($($t:ty),*) => {
        $(impl<'a> IntoArg<'a> for $t {
            fn into_arg(self) -> Arg<'a> { Arg::I(self as i64) }
        })*
    };
}

impl_uint_arg!(u8, u16, u32, u64, usize);
impl_int_arg!(i8, i16, i32, i64, isize);

/// 输出一个字符（非 ASCII 走 UTF-8 编码）
pub fn put_char(c: &Console, ch: char) {
    if (ch as u32) < 0x80 {
        c.putc(ch as u8);
    } else {
        let mut buf = [0u8; 4];
        let s = ch.encode_utf8(&mut buf);
        c.puts(s);
    }
}

/// 64 位无符号除法/取余，用移位减法实现。
///
/// 不能直接用 `v / radix`：本平台的 `__aeabi_uldivmod`
/// （compiler_builtins 的 u64 除法）在 QEMU virt 上执行即崩溃，
/// `core::fmt` 格式化整数同样要经过它，这正是此前 klog 静默自锁的根因。
fn divmod_u64(n: u64, d: u64) -> (u64, u64) {
    if d == 0 {
        return (0, n);
    }
    // 全程只用 32 位移位与比较：64 位变量移位会生成 this toolchain 下
    // 会触发未定义指令的序列（实测 r0=7 时崩在 put_u64 内）。
    let d32 = d as u32;
    let lo = n as u32;
    let hi = (n >> 32) as u32;

    let mut r = 0u32;
    let mut q_hi = 0u32;
    let mut i = 32i32;
    while i > 0 {
        i -= 1;
        r = (r << 1) | ((hi >> (i as u32)) & 1);
        if r >= d32 {
            r -= d32;
            q_hi |= 1u32 << (i as u32);
        }
    }
    let mut q_lo = 0u32;
    let mut j = 32i32;
    while j > 0 {
        j -= 1;
        r = (r << 1) | ((lo >> (j as u32)) & 1);
        if r >= d32 {
            r -= d32;
            q_lo |= 1u32 << (j as u32);
        }
    }
    (((q_hi as u64) << 32) | (q_lo as u64), r as u64)
}

/// 输出一个无符号整数（含符号前缀、补零、右对齐宽度）
pub fn put_u64(c: &Console, v: u64, radix: u64, upper: bool, prefix: bool, zero: bool, width: usize) {
    let mut cur = v;
    let mut buf = [0u8; 32];
    let mut n = 0usize;
    if cur == 0 {
        buf[0] = b'0';
        n = 1;
    } else {
        while cur > 0 && n < 32 {
            let (q, r) = divmod_u64(cur, radix);
            let d = r as u8;
            buf[n] = if d < 10 {
                b'0' + d
            } else if upper {
                b'A' + d - 10
            } else {
                b'a' + d - 10
            };
            n += 1;
            cur = q;
        }
    }
    let total = n + if prefix { 2 } else { 0 };
    let pad = if width > total { width - total } else { 0 };
    if !zero {
        let mut i = 0;
        while i < pad {
            c.putc(b' ');
            i += 1;
        }
    }
    if prefix {
        c.putc(b'0');
        c.putc(if upper { b'X' } else { b'x' });
    }
    if zero {
        let mut i = 0;
        while i < pad {
            c.putc(b'0');
            i += 1;
        }
    }
    let mut i = n;
    while i > 0 {
        i -= 1;
        c.putc(buf[i]);
    }
}

/// 十进制快捷输出（panic 处理器等场景使用）
pub fn put_dec(c: &Console, v: u64) {
    put_u64(c, v, 10, false, false, false, 0);
}

fn emit_arg(c: &Console, a: Arg, spec: &[u8]) {
    let mut radix = 10u64;
    let mut upper = false;
    let mut prefix = false;
    let mut zero = false;
    let mut width = 0usize;

    for &b in spec {
        if b == b'x' {
            radix = 16;
        } else if b == b'X' {
            radix = 16;
            upper = true;
        } else if b == b'#' {
            prefix = true;
        }
    }
    let mut i = 0usize;
    if i < spec.len() && spec[i] == b'0' {
        zero = true;
        i += 1;
    }
    while i < spec.len() {
        let b = spec[i];
        if b.is_ascii_digit() {
            width = width * 10 + (b - b'0') as usize;
        }
        i += 1;
    }

    match a {
        Arg::Str(s) => {
            for ch in s.chars() {
                put_char(c, ch);
            }
        }
        Arg::U(v) => put_u64(c, v, radix, upper, prefix, zero, width),
        Arg::I(v) => {
            if v < 0 {
                c.putc(b'-');
                // 不用 i128 / 除法，避免再踩 builtins
                let u = if v == i64::MIN {
                    1u64 << 63
                } else {
                    (-v) as u64
                };
                put_u64(c, u, radix, upper, prefix, zero, width);
            } else {
                put_u64(c, v as u64, radix, upper, prefix, zero, width);
            }
        }
        Arg::Ch(ch) => put_char(c, ch),
        Arg::Bool(b) => {
            if b {
                c.puts("true");
            } else {
                c.puts("false");
            }
        }
        Arg::None => c.puts("(?)"),
    }
}

/// klog! 的实现体：打印前缀 + 逐步替换 `{}` / `{:spec}`
pub fn klog_impl<'a>(fmt: &str, args: &[Arg<'a>]) {
    let mut c = CONSOLE.lock();
    c.puts("[KiraXOS] ");
    let mut ai = 0usize;
    let mut it = fmt.chars();
    while let Some(ch) = it.next() {
        match ch {
            '{' => {
                let mut spec = [0u8; 16];
                let mut sn = 0usize;
                loop {
                    match it.next() {
                        Some('}') | None => break,
                        Some(c2) => {
                            if sn < spec.len() {
                                spec[sn] = c2 as u8;
                                sn += 1;
                            }
                        }
                    }
                }
                let a = if ai < args.len() { args[ai] } else { Arg::None };
                ai += 1;
                emit_arg(&c, a, &spec[..sn]);
            }
            '}' => c.putc(b'}'),
            other => put_char(&c, other),
        }
    }
    c.puts("\n");
}

/// 打印格式化日志（内核各模块使用）：`klog!("...", args)`
///
/// 走本模块自带格式化器，不经过 `core::fmt`。
#[macro_export]
macro_rules! klog {
    ($fmt:literal) => {{
        $crate::console::klog_impl($fmt, &[] as &[$crate::console::Arg<'_>]);
    }};
    ($fmt:literal, $($arg:expr),+ $(,)?) => {{
        let __args = [ $($crate::console::IntoArg::into_arg($arg)),+ ];
        $crate::console::klog_impl($fmt, &__args);
    }};
}
