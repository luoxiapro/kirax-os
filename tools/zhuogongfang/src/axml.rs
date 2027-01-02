//! Android 二进制 XML（AXML）读取：字符串池 + 元素/属性流。
//!
//! 只做只读解析，够用即可：AndroidManifest.xml 与 res 里的 AXML 都能过。

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Str(String),
    Int(i32),
    Bool(bool),
    Ref(u32),
    /// 尺寸：数值 + 单位（0 px / 1 dip / 2 sp / 3 pt / 4 in / 5 mm）
    Dim(f32, u8),
    Null,
}

impl Value {
    pub fn as_str(&self) -> String {
        match self {
            Value::Str(s) => s.clone(),
            Value::Int(i) => i.to_string(),
            Value::Bool(b) => b.to_string(),
            Value::Ref(r) => format!("@0x{:08x}", r),
            Value::Dim(f, u) => format!("{}{}", f, ["px", "dip", "sp", "pt", "in", "mm"][*u as usize % 6]),
            Value::Null => String::new(),
        }
    }
    /// 尺寸值取数值部分（不限单位），非尺寸返回 None
    pub fn as_dim(&self) -> Option<f32> {
        match self {
            Value::Dim(f, _) => Some(*f),
            _ => None,
        }
    }
    pub fn as_i32(&self) -> Option<i32> {
        match self {
            Value::Int(i) => Some(*i),
            Value::Dim(f, _) => Some(*f as i32),
            Value::Str(s) => s.parse().ok(),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Attr {
    pub name: String,
    pub value: Value,
}

#[derive(Debug, Clone)]
pub struct Element {
    pub name: String,
    pub attrs: Vec<Attr>,
}

impl Element {
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.attrs
            .iter()
            .find(|a| a.name == name)
            .map(|a| &a.value)
    }
    pub fn str_of(&self, name: &str) -> Option<String> {
        self.get(name).map(|v| v.as_str())
    }
}

const CHUNK_STRING: u16 = 0x0001;
const CHUNK_START: u16 = 0x0102;
const CHUNK_END: u16 = 0x0103;

fn u16_at(b: &[u8], p: usize) -> u16 {
    u16::from_le_bytes([b[p], b[p + 1]])
}
fn u32_at(b: &[u8], p: usize) -> u32 {
    u32::from_le_bytes([b[p], b[p + 1], b[p + 2], b[p + 3]])
}

/// 读取 UTF-8 池里的变长长度（1~2 字节）
fn read_len8(b: &[u8], p: &mut usize) -> usize {
    let a = b[*p];
    *p += 1;
    if a & 0x80 != 0 {
        let v = ((a & 0x7F) as usize) << 8 | b[*p] as usize;
        *p += 1;
        v
    } else {
        a as usize
    }
}

fn read_pool_string(b: &[u8], at: usize, utf8: bool) -> Result<String, String> {
    if utf8 {
        let mut p = at;
        let _utf16_len = read_len8(b, &mut p);
        let byte_len = read_len8(b, &mut p);
        if p + byte_len > b.len() {
            return Err("字符串池越界".into());
        }
        Ok(String::from_utf8_lossy(&b[p..p + byte_len]).into_owned())
    } else {
        if at + 2 > b.len() {
            return Err("字符串池越界".into());
        }
        let len = u16_at(b, at) as usize;
        let start = at + 2;
        if start + len * 2 > b.len() {
            return Err("字符串池越界".into());
        }
        let mut units = Vec::with_capacity(len);
        for i in 0..len {
            units.push(u16_at(b, start + i * 2));
        }
        Ok(String::from_utf16_lossy(&units))
    }
}

/// 遍历 AXML，按出现顺序回调 (Element) 与 End(name)
pub fn walk<F: FnMut(Node)>(bytes: &[u8], mut f: F) -> Result<(), String> {
    if bytes.len() < 8 {
        return Err("AXML 太短".into());
    }
    let mut strings: Vec<String> = Vec::new();
    let mut p = 8usize;
    while p + 8 <= bytes.len() {
        let ty = u16_at(bytes, p);
        let header_size = u16_at(bytes, p + 2) as usize;
        let size = u32_at(bytes, p + 4) as usize;
        if size == 0 || p + size > bytes.len() {
            break;
        }
        match ty {
            CHUNK_STRING => {
                let count = u32_at(bytes, p + 8) as usize;
                let flags = u32_at(bytes, p + 16);
                let utf8 = (flags & (1 << 8)) != 0;
                let strings_start = u32_at(bytes, p + 20) as usize;
                let mut off = p + header_size;
                let mut s_offsets = Vec::with_capacity(count);
                for _ in 0..count {
                    s_offsets.push(u32_at(bytes, off) as usize);
                    off += 4;
                }
                strings.clear();
                // 注意：字符串偏移对 UTF-8 池与 UTF-16 池都是字节偏移（AOSP 口径）
                for o in s_offsets {
                    strings.push(read_pool_string(bytes, p + strings_start + o, utf8)?);
                }
            }
            CHUNK_START => {
                let ns_and_name = p + 16;
                if ns_and_name + 20 > bytes.len() {
                    break;
                }
                let name_idx = u32_at(bytes, ns_and_name + 4) as usize;
                let name = strings.get(name_idx).cloned().unwrap_or_default();
                let attr_start = u16_at(bytes, ns_and_name + 8) as usize;
                let attr_size = u16_at(bytes, ns_and_name + 10) as usize;
                let attr_count = u16_at(bytes, ns_and_name + 12) as usize;
                let mut attrs = Vec::with_capacity(attr_count);
                for i in 0..attr_count {
                    let a = ns_and_name + 20 + attr_start - 20 + i * attr_size;
                    if a + 20 > bytes.len() {
                        break;
                    }
                    let n_idx = u32_at(bytes, a + 4) as usize;
                    let raw = u32_at(bytes, a + 8);
                    let dtype = bytes[a + 15];
                    let data = u32_at(bytes, a + 16);
                    let attr_name = strings.get(n_idx).cloned().unwrap_or_default();
                    let value = if raw != 0xFFFF_FFFF {
                        Value::Str(strings.get(raw as usize).cloned().unwrap_or_default())
                    } else {
                        match dtype {
                            0x03 => Value::Str(strings.get(data as usize).cloned().unwrap_or_default()),
                            0x10 | 0x11 => Value::Int(data as i32),
                            0x12 => Value::Bool(data != 0),
                            0x01 => Value::Ref(data),
                            0x05 => Value::Dim(f32::from_bits(data & 0xFFFF_FF00), (data & 0xFF) as u8),
                            0x04 => Value::Int(f32::from_bits(data) as i32),
                            _ => Value::Null,
                        }
                    };
                    attrs.push(Attr { name: attr_name, value });
                }
                f(Node::Start(Element { name, attrs }));
            }
            CHUNK_END => {
                let name_idx = u32_at(bytes, p + 20) as usize;
                let name = strings.get(name_idx).cloned().unwrap_or_default();
                f(Node::End(name));
            }
            _ => {}
        }
        p += size;
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub enum Node {
    Start(Element),
    End(String),
}
