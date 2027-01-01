//! 最小 ZIP 读取器：只做 APK 需要的那部分（EOCD → 中心目录 → 本地头 → 解压）。
//!
//! 支持 Store 与 Deflate；ZIP64 不做（Android APK 单包不超 4GB），遇到就明确报错。

use std::io::Read;

#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    pub method: u16,
    pub crc32: u32,
    pub comp_size: u32,
    pub size: u32,
    pub local_off: u32,
}

#[derive(Debug)]
pub struct Zip {
    pub entries: Vec<Entry>,
    data: Vec<u8>,
}

fn u16_at(b: &[u8], p: usize) -> u16 {
    u16::from_le_bytes([b[p], b[p + 1]])
}

fn u32_at(b: &[u8], p: usize) -> u32 {
    u32::from_le_bytes([b[p], b[p + 1], b[p + 2], b[p + 3]])
}

impl Zip {
    pub fn parse(data: Vec<u8>) -> Result<Zip, String> {
        // EOCD 固定 22 字节，注释最长 65535，从尾部往前找签名
        if data.len() < 22 {
            return Err("文件太短，不是 ZIP".into());
        }
        let mut eocd = None;
        let start = data.len().saturating_sub(22 + 65535);
        let mut p = data.len() - 22;
        loop {
            if u32_at(&data, p) == 0x0605_4b50 {
                eocd = Some(p);
                break;
            }
            if p == start || p == 0 {
                break;
            }
            p -= 1;
        }
        let eocd = eocd.ok_or("找不到 EOCD 记录")?;
        let count = u16_at(&data, eocd + 10) as usize;
        let cd_off = u32_at(&data, eocd + 16) as usize;
        if cd_off == 0xFFFF_FFFF || count == 0xFFFF {
            return Err("ZIP64 暂不支持".into());
        }

        let mut entries = Vec::with_capacity(count);
        let mut q = cd_off;
        for _ in 0..count {
            if q + 46 > data.len() || u32_at(&data, q) != 0x0201_4b50 {
                return Err("中心目录损坏".into());
            }
            let method = u16_at(&data, q + 10);
            let crc32 = u32_at(&data, q + 16);
            let comp_size = u32_at(&data, q + 20);
            let size = u32_at(&data, q + 24);
            let name_len = u16_at(&data, q + 28) as usize;
            let extra_len = u16_at(&data, q + 30) as usize;
            let comment_len = u16_at(&data, q + 32) as usize;
            let local_off = u32_at(&data, q + 42);
            let name = String::from_utf8_lossy(&data[q + 46..q + 46 + name_len]).into_owned();
            entries.push(Entry {
                name,
                method,
                crc32,
                comp_size,
                size,
                local_off,
            });
            q += 46 + name_len + extra_len + comment_len;
        }
        Ok(Zip { entries, data })
    }

    /// 多 dex 的成员：classes.dex、classes2.dex、classes3.dex……按序号升序
    pub fn dex_entries(&self) -> Vec<&Entry> {
        let mut v: Vec<&Entry> = self
            .entries
            .iter()
            .filter(|e| {
                e.name == "classes.dex"
                    || (e.name.starts_with("classes")
                        && e.name.ends_with(".dex")
                        && e.name[7..e.name.len() - 4].chars().all(|c| c.is_ascii_digit()))
            })
            .collect();
        v.sort_by_key(|e| dex_ordinal(&e.name));
        v
    }

    pub fn find(&self, name: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.name == name)
    }

    pub fn read(&self, e: &Entry) -> Result<Vec<u8>, String> {
        let p = e.local_off as usize;
        if p + 30 > self.data.len() || u32_at(&self.data, p) != 0x0403_4b50 {
            return Err(format!("{} 的本地头损坏", e.name));
        }
        let name_len = u16_at(&self.data, p + 26) as usize;
        let extra_len = u16_at(&self.data, p + 28) as usize;
        let start = p + 30 + name_len + extra_len;
        let end = start + e.comp_size as usize;
        if end > self.data.len() {
            return Err(format!("{} 数据越界", e.name));
        }
        let raw = &self.data[start..end];
        match e.method {
            0 => Ok(raw.to_vec()),
            8 => {
                let mut out = Vec::with_capacity(e.size as usize);
                let mut d = flate2::read::DeflateDecoder::new(raw);
                d.read_to_end(&mut out).map_err(|x| format!("{} 解压失败: {}", e.name, x))?;
                Ok(out)
            }
            other => Err(format!("{} 使用了不支持的压缩方法 {}", e.name, other)),
        }
    }

    pub fn read_name(&self, name: &str) -> Result<Vec<u8>, String> {
        let e = self.find(name).ok_or_else(|| format!("缺少 {}", name))?.clone();
        self.read(&e)
    }
}

pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[test]
fn crc32_matches_known_value() {
    assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
}

/// classes.dex → 1、classes2.dex → 2……非法名字返回 u32::MAX
pub fn dex_ordinal(name: &str) -> u32 {
    if name == "classes.dex" {
        return 1;
    }
    if name.starts_with("classes") && name.ends_with(".dex") {
        let mid = &name[7..name.len() - 4];
        if !mid.is_empty() && mid.chars().all(|c| c.is_ascii_digit()) {
            return mid.parse().unwrap_or(u32::MAX);
        }
    }
    u32::MAX
}
