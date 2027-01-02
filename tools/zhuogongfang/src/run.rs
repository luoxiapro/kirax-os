//! 在解释器里真正执行 APK 里的 DEX 方法（KiraX OS 运行时雏形）。

use crate::zip::Zip;
use kirax_dex::dex::DexFile;
use kirax_dex::interp::{Interp, UiNode};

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
    let data = std::fs::read(apk).map_err(|e| format!("读不了 {}: {}", apk, e))?;
    let zip = Zip::parse(data)?;
    let dex = open_apk(apk)?.1;
    let d = DexFile::parse(&dex).map_err(|e| format!("DEX 解析失败: {:?}", e))?;
    let extras_bytes = extra_dex_bytes(&zip);
    let extra_dexs: Vec<DexFile> = extras_bytes
        .iter()
        .filter_map(|b| match DexFile::parse(b) {
            Ok(dd) => Some(dd),
            Err(e) => {
                if std::env::var("ZGF_DEBUG").is_ok() {
                    eprintln!("[dex] 附加 dex 解析失败: {:?}", e);
                }
                None
            }
        })
        .collect();
    let extra_refs: Vec<&DexFile> = extra_dexs.iter().collect();

    let cls = norm_class(class);
    let proto = norm_proto(proto);
    // 目标方法可能在任意一个 dex 里（多 dex 包）
    let mut hit: Option<(usize, &DexFile, kirax_dex::dex::Method)> = None;
    let all: Vec<&DexFile> = core::iter::once(&d).chain(extra_refs.iter().copied()).collect();
    for (i, dd) in all.iter().enumerate() {
        if let Some(m) = dd
            .methods
            .iter()
            .find(|m| m.class == cls && m.name == method && m.shorty == proto)
        {
            hit = Some((i, dd, m.clone()));
            break;
        }
    }
    let (dex_idx, dsel, target) = hit.ok_or_else(|| {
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
            kirax_dex::dex::code_insns(dsel.data, target.code_off as u32)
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
    let mut ip = Interp::new(&d).with_dexs(extra_refs);
    let out = ip
        .invoke_in_dex(dex_idx, target.idx, &raw_args, true)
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
    let (zip, bytes) = open_apk(apk)?;
    let extras_bytes = extra_dex_bytes(&zip);
    let text_res = text_resolver(&zip);
    let resolver = layout_resolver(zip);
    let d = DexFile::parse(&bytes).map_err(|e| format!("DEX 解析失败: {:?}", e))?;
    // 其余 dex 一并加载：跨 dex 调用需要它们的方法表与代码
    let extra_dexs: Vec<DexFile> = extras_bytes
        .iter()
        .filter_map(|b| DexFile::parse(b).ok())
        .collect();
    let extra_refs: Vec<&DexFile> = extra_dexs.iter().collect();
    let cls = norm_class(activity);
    if std::env::var("ZGF_DEBUG").is_ok() {
        for m in &d.methods {
            println!("DBG idx={} {}", m.idx, m.signature());
        }
    }
    let mut ip = Interp::new(&d)
        .with_dexs(extra_refs)
        .with_res_text(text_res)
        .with_layouts(Box::new(resolver));
    match ip.launch_activity(&cls) {
        Ok(v) => Ok(v),
        Err(e) => {
            eprintln!("native 日志: {:?}", ip.native_log);
            Err(format!("启动失败: {:?}（pc={} op=0x{:02x}）", e, ip.last_pc, ip.last_op))
        }
    }
}

/// 跑 Activity 生命周期，输出 content view 的 JSON 树
/// 打开 APK，返回 (zip, dex 字节)。resources.arsc 在需要时再取。
pub fn open_apk(apk: &str) -> Result<(Zip, Vec<u8>), String> {
    let data = std::fs::read(apk).map_err(|e| format!("读不了 {}: {}", apk, e))?;
    let zip = Zip::parse(data)?;
    // 主 dex 取序号最小的那个，而不是死认 classes.dex
    let first = zip
        .dex_entries()
        .first()
        .map(|e| e.name.clone())
        .ok_or_else(|| String::from("包里没有 classes*.dex"))?;
    let dex = zip.read_name(&first)?;
    Ok((zip, dex))
}

/// 除主 dex 之外的其余 dex 字节（classes2.dex 起）
pub fn extra_dex_bytes(zip: &Zip) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let names: Vec<String> = zip.dex_entries().iter().skip(1).map(|e| e.name.clone()).collect();
    for n in names {
        if let Ok(b) = zip.read_name(&n) {
            out.push(b);
        }
    }
    out
}

/// 读出全部 dex（classes.dex / classes2.dex / …），返回 (名字, 字节)
pub fn dex_set(zip: &Zip) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut out = Vec::new();
    let entries: Vec<String> = zip.dex_entries().iter().map(|e| e.name.clone()).collect();
    for n in entries {
        let b = zip.read_name(&n)?;
        out.push((n, b));
    }
    Ok(out)
}

/// 资源 id → 字符串：setText(int) 走这里，查 resources.arsc 里 string 类型的值
pub fn text_resolver(zip: &crate::zip::Zip) -> Box<dyn Fn(u32) -> Option<String>> {
    let table = zip
        .read_name("resources.arsc")
        .ok()
        .and_then(|b| crate::arsc::parse(&b).ok());
    Box::new(move |id: u32| match table.as_ref() {
        Some(t) => match crate::arsc::resolve_value(t, id) {
            Some(crate::arsc::Val::Str(v)) => Some(v),
            _ => None,
        },
        None => None,
    })
}

/// 资源 id → 布局树：查 resources.arsc，取出 res/layout/*.xml 再解析
pub fn layout_resolver(
    zip: Zip,
) -> impl Fn(u32) -> Option<UiNode> {
    let table = zip
        .read_name("resources.arsc")
        .ok()
        .and_then(|b| crate::arsc::parse(&b).ok())
        .unwrap_or_default();
    let dbg = std::env::var("ZGF_DEBUG").is_ok();
    if dbg {
        eprintln!("[arsc] 条目 {} 个", table.len());
        let mut keys: Vec<u32> = table.keys().copied().collect();
        keys.sort();
        for k in keys {
            let e = &table[&k];
            eprintln!("[arsc] #{:#010x} {}/{} = {:?}", k, e.type_name, e.key, e.value);
        }
    }
    move |resid: u32| -> Option<UiNode> {
        let e = match table.get(&resid) {
            Some(e) => e,
            None => {
                if dbg {
                    eprintln!("[arsc] 查不到 #{:#010x}", resid);
                }
                return None;
            }
        };
        let path = match e.file_path() {
            Some(p) => p.to_string(),
            None => {
                if dbg {
                    eprintln!("[arsc] #{:#010x} 不是文件型值：{:?}", resid, e.value);
                }
                return None;
            }
        };
        let bytes = match zip.read_name(&path) {
            Ok(b) => b,
            Err(err) => {
                if dbg {
                    eprintln!("[arsc] 读不到 {}: {}", path, err);
                }
                return None;
            }
        };
        let style_fn = |raw: &str| -> Vec<(String, String)> {
            let id = if let Some(body) = raw.trim().trim_start_matches('@').strip_prefix("0x") {
                u32::from_str_radix(body, 16).ok()
            } else {
                let body = raw.trim().trim_start_matches('@');
                body.split_once('/')
                    .and_then(|(ty, key)| crate::arsc::find_named(&table, ty, key))
            };
            id.map(|i| crate::arsc::style_attrs(&table, i)).unwrap_or_default()
        };
        match crate::layout::load_with(&bytes, Some(&style_fn)) {
            Ok(mut n) => {
                // 布局里 android:text="@string/x" 这类引用，真去资源表里解成文本
                if let Some(node) = n.as_mut() {
                    crate::layout::resolve_texts(node, &|t: &str| {
                        let v = crate::arsc::resolve_text(&table, t);
                        if dbg && v.is_some() {
                            eprintln!("[arsc] 文本 {} -> {:?}", t, v);
                        }
                        v
                    });
                }
                if let Some(node) = n.as_mut() {
                    crate::layout::resolve_bg(node, &|raw: &str| {
                        let id = if let Some(body) = raw.trim_start_matches('@').strip_prefix("0x") {
                            u32::from_str_radix(body, 16).ok()
                        } else {
                            let (ty, key) = raw.trim_start_matches('@').split_once('/')?;
                            crate::arsc::find_named(&table, ty, key)
                        };
                        let id = match id {
                            Some(i) => i,
                            None => return None,
                        };
                        match crate::arsc::resolve_value(&table, id)? {
                            crate::arsc::Val::Color(c) => Some(format!("#{:08x}", c)),
                            crate::arsc::Val::Str(p) if p.starts_with("res/") => {
                                let bytes = zip.read_name(&p).ok()?;
                                let mut hex = String::with_capacity(bytes.len() * 2);
                                for b in &bytes {
                                    hex.push_str(&format!("{:02x}", b));
                                }
                                let kind = if p.ends_with(".9.png") { "png9" } else { "png" };
                                Some(format!("{}:{}", kind, hex))
                            }
                            _ => None,
                        }
                    });
                }
                if let Some(node) = n.as_mut() {
                    crate::layout::resolve_fg(node, &|raw: &str| {
                        let id = if let Some(body) = raw.trim_start_matches('@').strip_prefix("0x") {
                            u32::from_str_radix(body, 16).ok()
                        } else {
                            let (ty, key) = raw.trim_start_matches('@').split_once('/')?;
                            crate::arsc::find_named(&table, ty, key)
                        }?;
                        match crate::arsc::resolve_value(&table, id)? {
                            crate::arsc::Val::Color(c) => Some(format!("#{:08x}", c)),
                            _ => None,
                        }
                    });
                }
                if dbg {
                    eprintln!("[arsc] inflate {} -> {}", path, if n.is_some() { "ok" } else { "空" });
                }
                n
            }
            Err(err) => {
                if dbg {
                    eprintln!("[arsc] 解析 {} 失败: {}", path, err);
                }
                None
            }
        }
    }
}

pub fn ui(apk: &str, activity: &str) -> Result<String, String> {
    let (zip, bytes) = open_apk(apk)?;
    let extras_bytes = extra_dex_bytes(&zip);
    let text_res = text_resolver(&zip);
    let resolver = layout_resolver(zip);
    let d = DexFile::parse(&bytes).map_err(|e| format!("DEX 解析失败: {:?}", e))?;
    // 其余 dex 一并加载：跨 dex 调用需要它们的方法表与代码
    let extra_dexs: Vec<DexFile> = extras_bytes
        .iter()
        .filter_map(|b| DexFile::parse(b).ok())
        .collect();
    let extra_refs: Vec<&DexFile> = extra_dexs.iter().collect();
    let cls = norm_class(activity);
    let mut ip = Interp::new(&d)
        .with_dexs(extra_refs)
        .with_res_text(text_res)
        .with_layouts(Box::new(resolver));
    ip.launch_ui_json(&cls)
        .map_err(|e| format!("UI 构建失败: {:?}（pc={} op=0x{:02x}）", e, ip.last_pc, ip.last_op))
}

/// 与 ui 相同，但把资源解析日志和视图树一起给出（诊断用）
pub fn ui_trace(apk: &str, activity: &str) -> Result<(String, Vec<String>), String> {
    let (zip, bytes) = open_apk(apk)?;
    let extras_bytes = extra_dex_bytes(&zip);
    let text_res = text_resolver(&zip);
    let resolver = layout_resolver(zip);
    let d = DexFile::parse(&bytes).map_err(|e| format!("DEX 解析失败: {:?}", e))?;
    // 其余 dex 一并加载：跨 dex 调用需要它们的方法表与代码
    let extra_dexs: Vec<DexFile> = extras_bytes
        .iter()
        .filter_map(|b| DexFile::parse(b).ok())
        .collect();
    let extra_refs: Vec<&DexFile> = extra_dexs.iter().collect();
    let cls = norm_class(activity);
    let mut ip = Interp::new(&d)
        .with_dexs(extra_refs)
        .with_res_text(text_res)
        .with_layouts(Box::new(resolver));
    let json = ip
        .launch_ui_json(&cls)
        .map_err(|e| format!("UI 构建失败: {:?}（pc={} op=0x{:02x}）", e, ip.last_pc, ip.last_op))?;
    let log = ip.native_log.iter().cloned().collect();
    Ok((json, log))
}

pub fn pick_autorun(apk: &str) -> Result<Option<MethodRow>, String> {
    let rows = list(apk)?;
    Ok(rows
        .into_iter()
        .find(|m| m.is_static && m.has_code && m.proto.starts_with("()") && m.name != "<clinit>"))
}

/// 模拟点击：先跑 onCreate 拿到内容视图，再按资源 id 找控件并执行 XML 上绑定的 onClick
pub fn click(apk: &str, activity: &str, id: u32) -> Result<(String, Vec<String>), String> {
    let (zip, bytes) = open_apk(apk)?;
    let extras_bytes = extra_dex_bytes(&zip);
    let text_res = text_resolver(&zip);
    let resolver = layout_resolver(zip);
    let d = DexFile::parse(&bytes).map_err(|e| format!("DEX 解析失败: {:?}", e))?;
    // 其余 dex 一并加载：跨 dex 调用需要它们的方法表与代码
    let extra_dexs: Vec<DexFile> = extras_bytes
        .iter()
        .filter_map(|b| DexFile::parse(b).ok())
        .collect();
    let extra_refs: Vec<&DexFile> = extra_dexs.iter().collect();
    let cls = norm_class(activity);
    let mut ip = Interp::new(&d)
        .with_dexs(extra_refs)
        .with_res_text(text_res)
        .with_layouts(Box::new(resolver));
    ip.launch_activity(&cls)
        .map_err(|e| format!("启动失败: {:?}（pc={} op=0x{:02x}）", e, ip.last_pc, ip.last_op))?;
    let act = ip
        .activity_handle(&cls)
        .ok_or_else(|| String::from("没找到带内容视图的 Activity 实例"))?;
    ip.click(act, id)
        .map_err(|e| format!("点击失败: {:?}（pc={} op=0x{:02x}）", e, ip.last_pc, ip.last_op))?;
    let root = ip.content_view(act).ok_or_else(|| String::from("Activity 没有内容视图"))?;
    Ok((ip.ui_json(root), ip.native_log.iter().cloned().collect()))
}
