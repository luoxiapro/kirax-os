//! 卓工坊应用包（.zgf）：把 APK 与解析结果装进一个可被 KiraX OS 读取的容器。
//!
//! 布局（全部小端）：
//!   0   4   magic "ZGF1"
//!   4   4   version u32
//!   8   4   meta_len
//!   12  4   icon_len
//!   16  4   apk_len
//!   20  4   crc32(meta || icon || apk)
//!   24  ... meta(json) | icon(png) | apk(原始字节)

use crate::zip::crc32;

pub const MAGIC: &[u8; 4] = b"ZGF1";
pub const VERSION: u32 = 1;

pub fn build(meta_json: &[u8], icon: &[u8], apk: &[u8]) -> Vec<u8> {
    let mut payload = Vec::with_capacity(meta_json.len() + icon.len() + apk.len());
    payload.extend_from_slice(meta_json);
    payload.extend_from_slice(icon);
    payload.extend_from_slice(apk);

    let mut out = Vec::with_capacity(24 + payload.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&(meta_json.len() as u32).to_le_bytes());
    out.extend_from_slice(&(icon.len() as u32).to_le_bytes());
    out.extend_from_slice(&(apk.len() as u32).to_le_bytes());
    out.extend_from_slice(&crc32(&payload).to_le_bytes());
    out.extend_from_slice(&payload);
    out
}

pub struct Package<'a> {
    pub meta: &'a [u8],
    pub icon: &'a [u8],
    pub apk: &'a [u8],
}

pub fn open(bytes: &[u8]) -> Result<Package<'_>, String> {
    if bytes.len() < 24 || &bytes[0..4] != MAGIC {
        return Err("不是卓工坊应用包（魔数不符）".into());
    }
    let meta_len = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    let icon_len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    let apk_len = u32::from_le_bytes(bytes[16..20].try_into().unwrap()) as usize;
    let want_crc = u32::from_le_bytes(bytes[20..24].try_into().unwrap());
    let end = 24 + meta_len + icon_len + apk_len;
    if end > bytes.len() {
        return Err("应用包长度越界".into());
    }
    let payload = &bytes[24..end];
    if crc32(payload) != want_crc {
        return Err("应用包校验失败（crc32 不符）".into());
    }
    let a = &payload[..meta_len];
    let b = &payload[meta_len..meta_len + icon_len];
    let c = &payload[meta_len + icon_len..];
    Ok(Package { meta: a, icon: b, apk: c })
}
