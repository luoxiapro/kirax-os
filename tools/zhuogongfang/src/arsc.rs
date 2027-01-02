//! resources.arsc 只读解析：资源 id → (包/类型/名称/值)。
//!
//! 目标是让 `setContentView(R.layout.main)` 能从真实的资源表里查出
//! `res/layout/main.xml` 这类文件路径，再去 APK 里取出该布局。
//! 普通值条目与 bag（多值）条目都解析：bag 用于 style、array、dimen 之类多值资源。

use std::collections::HashMap;

pub const RES_TABLE: u16 = 0x0002;
pub const RES_STRING_POOL: u16 = 0x0001;
pub const RES_TABLE_PACKAGE: u16 = 0x0200;
pub const RES_TABLE_TYPE: u16 = 0x0201;
pub const RES_TABLE_TYPE_SPEC: u16 = 0x0202;

#[derive(Debug, Clone, PartialEq)]
pub enum Val {
    Str(String),
    /// bag/复杂条目：父资源（0 表示无）+ (属性资源 id, 值) 列表
    Bag(u32, Vec<(u32, Val)>),
    Int(i32),
    Bool(bool),
    Ref(u32),
    Color(u32),
    /// 尺寸：数值 + 单位（0 px / 1 dip / 2 sp / 3 pt / 4 in / 5 mm）
    Dim(f32, u8),
    /// 浮点
    Float(f32),
    Null,
}

impl Val {
    pub fn as_str(&self) -> String {
        match self {
            Val::Str(s) => s.clone(),
            Val::Int(i) => i.to_string(),
            Val::Bool(b) => b.to_string(),
            Val::Ref(r) => format!("@0x{:08x}", r),
            Val::Color(c) => format!("#{:08x}", c),
            Val::Dim(f, u) => format!("{}{}", f, ["px", "dip", "sp", "pt", "in", "mm"][*u as usize % 6]),
            Val::Float(f) => f.to_string(),
            Val::Bag(p, items) => {
                let mut out = format!("bag(parent=0x{:08x}, {} 项)", p, items.len());
                for (n, v) in items {
                    out.push_str(&format!(" [0x{:08x}={}]", n, v.as_str()));
                }
                out
            }
            Val::Null => String::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub package: String,
    pub type_name: String,
    pub key: String,
    pub value: Val,
}

impl Entry {
    /// 这类条目指向 APK 内的一个文件（布局、drawable 等）
    pub fn file_path(&self) -> Option<&str> {
        match &self.value {
            Val::Str(s) if s.starts_with("res/") || s.starts_with("assets/") => Some(s.as_str()),
            _ => None,
        }
    }
}

/// Res_value 的 (dataType, data) → Val；global 是全局字符串池
fn conv(data_type: u8, data: u32, global: &[String]) -> Val {
    match data_type {
        0x03 => Val::Str(global.get(data as usize).cloned().unwrap_or_default()),
        0x10 | 0x11 => Val::Int(data as i32),
        0x12 => Val::Bool(data != 0),
        0x01 => Val::Ref(data),
        0x1c..=0x1f => Val::Color(data),
        0x05 => Val::Dim(f32::from_bits(data & 0xFFFF_FF00), (data & 0xFF) as u8),
        0x04 => Val::Float(f32::from_bits(data)),
        _ => Val::Null,
    }
}

/// 顺着引用（Val::Ref）一路解到最终值，最多 8 层，防止环
pub fn resolve_value(table: &HashMap<u32, Entry>, id: u32) -> Option<Val> {
    let mut cur = id;
    for _ in 0..8 {
        let e = table.get(&cur)?;
        match &e.value {
            Val::Ref(next) => cur = *next,
            v => return Some(v.clone()),
        }
    }
    table.get(&cur).map(|e| e.value.clone())
}

/// 按 (类型, 名称) 找条目，例如 "string/app_title"
pub fn find_named(table: &HashMap<u32, Entry>, type_name: &str, key: &str) -> Option<u32> {
    table
        .iter()
        .find(|(_, e)| e.type_name == type_name && e.key == key)
        .map(|(id, _)| *id)
}

/// 把布局里的 "@string/x"、"@0x7f030000" 解析成最终文本；解析不了返回 None
pub fn resolve_text(table: &HashMap<u32, Entry>, raw: &str) -> Option<String> {
    let t = raw.trim();
    let body = t.strip_prefix('@')?;
    if let Some(hex) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
        let id = u32::from_str_radix(hex, 16).ok()?;
        return resolve_value(table, id).map(|v| v.as_str());
    }
    let (ty, key) = body.split_once('/')?;
    let id = find_named(table, ty, key)?;
    resolve_value(table, id).map(|v| v.as_str())
}

fn u16_at(b: &[u8], o: usize) -> Result<u16, String> {
    if o + 2 > b.len() {
        return Err(format!("越界读 u16 @{}", o));
    }
    Ok(u16::from_le_bytes([b[o], b[o + 1]]))
}

fn u32_at(b: &[u8], o: usize) -> Result<u32, String> {
    if o + 4 > b.len() {
        return Err(format!("越界读 u32 @{}", o));
    }
    Ok(u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]))
}

/// RES_STRING_POOL 解析（UTF-8 与 UTF-16 两种编码都支持）
pub fn string_pool(b: &[u8], start: usize) -> Result<Vec<String>, String> {
    let ty = u16_at(b, start)?;
    if ty != RES_STRING_POOL {
        return Err(format!("不是字符串池：0x{:04x}", ty));
    }
    let header_size = u16_at(b, start + 2)? as usize;
    let count = u32_at(b, start + 8)? as usize;
    let flags = u32_at(b, start + 16)?;
    let strings_start = u32_at(b, start + 20)? as usize;
    let utf8 = flags & 0x100 != 0;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = u32_at(b, start + header_size + i * 4)? as usize;
        let mut p = start + strings_start + off;
        if utf8 {
            // UTF-8 池的字符串：先 1~2 字节字符数，再 1~2 字节字节数，再内容
            if p >= b.len() {
                return Err(String::from("字符串越界"));
            }
            p += if b[p] & 0x80 != 0 { 2 } else { 1 };
            let n = utf8_len(b, p)?;
            p += if b[p] & 0x80 != 0 { 2 } else { 1 };
            if p + n > b.len() {
                return Err(String::from("字符串越界"));
            }
            out.push(String::from_utf8_lossy(&b[p..p + n]).into_owned());
        } else {
            let n = u16_at(b, p)? as usize;
            p += 2;
            if n & 0x8000 != 0 {
                let extra = u16_at(b, p)? as usize;
                p += 2;
                let total = ((n & 0x7fff) << 16) | extra;
                let s = read_utf16(b, p, total)?;
                out.push(s);
            }
            if p + n * 2 > b.len() {
                return Err(String::from("UTF-16 字符串越界"));
            }
            let units: Vec<u16> = (0..n)
                .map(|k| u16::from_le_bytes([b[p + k * 2], b[p + k * 2 + 1]]))
                .collect();
            out.push(String::from_utf16_lossy(&units));
        }
    }
    Ok(out)
}

fn read_utf16(b: &[u8], p: usize, n: usize) -> Result<String, String> {
    if p + n * 2 > b.len() {
        return Err(String::from("UTF-16 长字符串越界"));
    }
    let units: Vec<u16> = (0..n)
        .map(|k| u16::from_le_bytes([b[p + k * 2], b[p + k * 2 + 1]]))
        .collect();
    Ok(String::from_utf16_lossy(&units))
}

/// 读 UTF-8 变长长度：先读 1 或 2 字节长度，返回值；p 指向起始处
fn utf8_len(b: &[u8], p: usize) -> Result<usize, String> {
    if p >= b.len() {
        return Err(String::from("UTF-8 长度越界"));
    }
    let first = b[p] as usize;
    if first & 0x80 != 0 {
        if p + 1 >= b.len() {
            return Err(String::from("UTF-8 长度越界"));
        }
        Ok(((first & 0x7f) << 8) | (b[p + 1] as usize))
    } else {
        Ok(first)
    }
}

/// 解析整张资源表；键为 0xPPTTEEEE 形式的资源 id
pub fn parse(b: &[u8]) -> Result<HashMap<u32, Entry>, String> {
    if u16_at(b, 0)? != RES_TABLE {
        return Err(format!("不是 resources.arsc：首块 0x{:04x}", u16_at(b, 0)?));
    }
    let table_header = u16_at(b, 2)? as usize;
    let table_size = u32_at(b, 4)? as usize;
    let end = table_size.min(b.len());

    let mut global: Vec<String> = Vec::new();
    let mut out: HashMap<u32, Entry> = HashMap::new();
    let mut off = table_header;
    while off + 8 <= end {
        let ty = u16_at(b, off)?;
        let hs = u16_at(b, off + 2)? as usize;
        let size = u32_at(b, off + 4)? as usize;
        if size < 8 || off + size > end {
            break;
        }
        match ty {
            RES_STRING_POOL => {
                if global.is_empty() {
                    global = string_pool(b, off)?;
                }
            }
            RES_TABLE_PACKAGE => parse_package(b, off, hs, &global, &mut out)?,
            _ => {}
        }
        off += size;
    }
    Ok(out)
}

fn parse_package(
    b: &[u8],
    pkg: usize,
    header_size: usize,
    global: &[String],
    out: &mut HashMap<u32, Entry>,
) -> Result<(), String> {
    let pkg_id = u32_at(b, pkg + 8)?;
    let name_units: Vec<u16> = (0..128)
        .map(|k| u16_at(b, pkg + 12 + k * 2).unwrap_or(0))
        .take_while(|u| *u != 0)
        .collect();
    let pkg_name = String::from_utf16_lossy(&name_units);
    let type_strings = u32_at(b, pkg + 268)? as usize;
    let key_strings = u32_at(b, pkg + 276)? as usize;

    let mut type_names: Vec<String> = Vec::new();
    let mut key_names: Vec<String> = Vec::new();
    let pkg_size = u32_at(b, pkg + 4)? as usize;
    let pkg_end = (pkg + pkg_size).min(b.len());

    let mut off = pkg + header_size;
    while off + 8 <= pkg_end {
        let ty = u16_at(b, off)?;
        let hs = u16_at(b, off + 2)? as usize;
        let size = u32_at(b, off + 4)? as usize;
        if size < 8 || off + size > pkg_end {
            break;
        }
        match ty {
            RES_STRING_POOL => {
                let pool = string_pool(b, off)?;
                if off - pkg == type_strings {
                    type_names = pool;
                } else if off - pkg == key_strings {
                    key_names = pool;
                }
            }
            RES_TABLE_TYPE => {
                parse_type(b, off, hs, pkg_id, &pkg_name, &type_names, &key_names, global, out)?;
            }
            _ => {}
        }
        off += size;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn parse_type(
    b: &[u8],
    ch: usize,
    header_size: usize,
    pkg_id: u32,
    pkg_name: &str,
    type_names: &[String],
    key_names: &[String],
    global: &[String],
    out: &mut HashMap<u32, Entry>,
) -> Result<(), String> {
    let type_id = b.get(ch + 8).copied().unwrap_or(0) as u32;
    let entry_count = u32_at(b, ch + 12)? as usize;
    let entries_start = u32_at(b, ch + 16)? as usize;
    let type_name = type_names
        .get(type_id.wrapping_sub(1) as usize)
        .cloned()
        .unwrap_or_else(|| format!("type{}", type_id));

    for i in 0..entry_count {
        let rel = u32_at(b, ch + header_size + i * 4)?;
        if rel == 0xFFFF_FFFF {
            continue;
        }
        let e = ch + entries_start + rel as usize;
        if e + 8 > b.len() {
            continue;
        }
        let flags = u16_at(b, e + 2)?;
        let key = u32_at(b, e + 4)? as usize;
        let key_name = key_names.get(key).cloned().unwrap_or_else(|| format!("k{}", key));
        let value = if flags & 0x0001 != 0 {
            // bag：entry(8) + parent(4) + count(4)，随后 count 个 ResTable_map(12 字节)
            let parent = u32_at(b, e + 8)?;
            let count = u32_at(b, e + 12)? as usize;
            let mut items = Vec::with_capacity(count);
            for k in 0..count {
                let m = e + 16 + k * 12;
                if m + 12 > b.len() {
                    break;
                }
                let name = u32_at(b, m)?;
                let dt = b.get(m + 7).copied().unwrap_or(0);
                let data = u32_at(b, m + 8)?;
                items.push((name, conv(dt, data, global)));
            }
            Val::Bag(parent, items)
        } else {
            let data_type = b.get(e + 11).copied().unwrap_or(0);
            let data = u32_at(b, e + 12)?;
            conv(data_type, data, global)
        };
        let resid = (pkg_id << 24) | (type_id << 16) | (i as u32);
        out.insert(
            resid,
            Entry {
                package: pkg_name.to_string(),
                type_name: type_name.clone(),
                key: key_name,
                value,
            },
        );
    }
    Ok(())
}

/// 从资源 id 猜属性名；只认布局里真正会用到的那几个
pub fn attr_name(id: u32) -> Option<&'static str> {
    match id {
        0x0101_0095 => Some("textSize"),
        0x0101_0098 => Some("textColor"),
        0x0101_00d4 => Some("background"),
        _ => None,
    }
}

/// 展开一条 style：先取自身 bag，再沿 parent 往上，先出现者优先
/// 返回值形如 [("textColor","@0x7f050000"), ("textSize","18sp")]
pub fn style_attrs(table: &HashMap<u32, Entry>, style_id: u32) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut taken: Vec<String> = Vec::new();
    let mut cur = Some(style_id);
    let mut guard = 0;
    while let Some(id) = cur {
        guard += 1;
        if guard > 12 {
            break;
        }
        let Some(Val::Bag(parent, items)) = resolve_value(table, id) else {
            break;
        };
        for (attr, v) in items {
            let Some(name) = attr_name(attr) else { continue };
            if taken.iter().any(|n| n == name) {
                continue;
            }
            let text = match &v {
                Val::Ref(r) => format!("@0x{:08x}", r),
                Val::Color(c) => format!("#{:08x}", c),
                Val::Dim(f, u) => format!("{}{}", f, ["px", "dip", "sp", "pt", "in", "mm"][*u as usize % 6]),
                Val::Str(sv) => sv.clone(),
                Val::Int(i) => i.to_string(),
                Val::Float(f) => f.to_string(),
                _ => continue,
            };
            if text.is_empty() {
                continue;
            }
            taken.push(name.to_string());
            out.push((name.to_string(), text));
        }
        cur = if parent == 0 { None } else { Some(parent) };
    }
    out
}
