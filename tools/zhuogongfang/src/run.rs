//! 在解释器里真正执行 APK 里的 DEX 方法（KiraX OS 运行时雏形）。

use crate::zip::Zip;
use kirax_dex::dex::DexFile;
use kirax_dex::interp::Interp;

/// 从 APK 里取出 classes.dex（Deflate 由 zip 模块负责）
pub fn load_dex_bytes(apk: &str) -> Result<Vec<u8>, String> {
    let data = std::fs::read(apk).map_err(|e| format!("读不了 {}: {}", apk, e))?;
    let zip = Zip::parse(data)?;
    zip.read_name("classes.dex")
}

fn norm_class(c: &str) -> String {
    if c.starts_with('L') && c.ends_with(';') {
        c.to_string()
    } else {
        format!("L{};", c.replace('.', "/"))
    }
}

fn norm_proto(p: &str) -> String {
    // 用户写 "(II)I" 就是 DEX 短原型；允许省略返回类型，按 void 处理
    if p.contains(')') && p.len() > p.find(')').unwrap() + 1 {
        p.to_string()
    } else if p.contains(')') {
        format!("{}V", p)
    } else {
        p.to_string()
    }
}

pub struct MethodRow {
    pub class: String,
    pub name: String,
    pub proto: String,
    pub has_code: bool,
    pub is_static: bool,
    pub ret: String,
}

pub fn list(apk: &str) -> Result<Vec<MethodRow>, String> {
    let dex = load_dex_bytes(apk)?;
    let d = DexFile::parse(&dex).map_err(|e| format!("DEX 解析失败: {:?}", e))?;
    Ok(d
        .methods
        .iter()
        .map(|m| MethodRow {
            class: m.class.clone(),
            name: m.name.clone(),
            proto: m.shorty.clone(),
            has_code: m.code_off >= 0,
            is_static: m.access_flags & 0x0008 != 0,
            ret: m.ret.clone(),
        })
        .collect())
}

pub struct RunOutcome {
    pub class: String,
    pub method: String,
    pub proto: String,
    pub exit: String,
}

pub fn run(apk: &str, class: &str, method: &str, proto: &str, args: &[i32]) -> Result<RunOutcome, String> {
    let dex = load_dex_bytes(apk)?;
    let d = DexFile::parse(&dex).map_err(|e| format!("DEX 解析失败: {:?}", e))?;

    let cls = norm_class(class);
    let proto = norm_proto(proto);
    let target = d
        .methods
        .iter()
        .find(|m| m.class == cls && m.name == method && m.shorty == proto)
        .ok_or_else(|| {
            format!(
                "找不到方法 {}{}{}；用 zgf run {} --list 看看有哪些",
                cls, method, proto, apk
            )
        })?;
    if target.code_off < 0 {
        return Err(format!("{}{}{} 没有字节码（native/abstract）", cls, method, proto));
    }
    let ret = target.ret.clone();

    if std::env::var("ZGF_DEBUG").is_ok() {
        if let Some((insns, regs, ins, outs)) =
            kirax_dex::dex::code_insns(d.data, target.code_off as u32)
        {
            println!("DBG code regs={} ins={} outs={} len={}", regs, ins, outs, insns.len());
            let mut k = 0;
            while k + 2 <= insns.len() {
                let w = u16::from_le_bytes([insns[k], insns[k + 1]]);
                println!("  u{:02x} op=0x{:02x} w=0x{:04x}", k / 2, (w & 0xff) as u8, w);
                k += 2;
            }
        }
    }
    let raw_args: Vec<u32> = args.iter().map(|v| *v as u32).collect();
    let mut ip = Interp::new(&d);
    let out = ip
        .invoke_static(&cls, method, &proto, &raw_args)
        .map_err(|e| {
            if std::env::var("ZGF_LOG").is_ok() {
                for l in &ip.native_log {
                    eprintln!("[log] {}", l);
                }
            }
            format!("执行中断: {:?}（pc={} op=0x{:02x}）", e, ip.last_pc, ip.last_op)
        })?;

    let exit = match ret.as_str() {
        "V" => "void（无返回值）".to_string(),
        "I" => format!("{}（0x{:08x}）", out as i32, out as u32),
        "J" => format!("{}", out),
        "Z" => format!("{}", out != 0),
        _ => format!("0x{:016x}", out),
    };
    if std::env::var("ZGF_LOG").is_ok() {
        for l in &ip.native_log {
            eprintln!("[log] {}", l);
        }
    }
    Ok(RunOutcome {
        class: cls,
        method: method.to_string(),
        proto,
        exit,
    })
}

/// 没指定方法时，找一个「静态、无参、有字节码」的方法直接跑（演示用）
/// 启动 Activity：造实例 -> onCreate(Bundle=null) -> onResume()V（若存在）
pub fn launch(apk: &str, activity: &str) -> Result<Vec<String>, String> {
    let bytes = load_dex_bytes(apk)?;
    let d = DexFile::parse(&bytes).map_err(|e| format!("DEX 解析失败: {:?}", e))?;
    let cls = norm_class(activity);
    if std::env::var("ZGF_DEBUG").is_ok() {
        for m in &d.methods {
            println!("DBG idx={} {}", m.idx, m.signature());
        }
    }
    let mut ip = Interp::new(&d);
    match ip.launch_activity(&cls) {
        Ok(v) => Ok(v),
        Err(e) => {
            eprintln!("native 日志: {:?}", ip.native_log);
            Err(format!("启动失败: {:?}（pc={} op=0x{:02x}）", e, ip.last_pc, ip.last_op))
        }
    }
}

/// 跑 Activity 生命周期，输出 content view 的 JSON 树
pub fn ui(apk: &str, activity: &str) -> Result<String, String> {
    let bytes = load_dex_bytes(apk)?;
    let d = DexFile::parse(&bytes).map_err(|e| format!("DEX 解析失败: {:?}", e))?;
    let cls = norm_class(activity);
    let mut ip = Interp::new(&d);
    ip.launch_ui_json(&cls)
        .map_err(|e| format!("UI 构建失败: {:?}（pc={} op=0x{:02x}）", e, ip.last_pc, ip.last_op))
}

pub fn pick_autorun(apk: &str) -> Result<Option<MethodRow>, String> {
    let rows = list(apk)?;
    Ok(rows
        .into_iter()
        .find(|m| m.is_static && m.has_code && m.proto.starts_with("()") && m.name != "<clinit>"))
}
