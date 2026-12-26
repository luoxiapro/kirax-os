//! 清单解析结果与兼容性评估报告。

use crate::axml::{self, Node, Value};
use crate::zip::Zip;

#[derive(Debug, Default, Clone)]
pub struct Facts {
    pub package: String,
    pub version_name: String,
    pub version_code: i32,
    pub min_sdk: Option<i32>,
    pub target_sdk: Option<i32>,
    pub label: String,
    pub icon_ref: String,
    pub launcher: String,
    pub permissions: Vec<String>,
    pub activities: usize,
    pub services: usize,
    pub receivers: usize,
    pub providers: usize,
}

/// 从 AndroidManifest.xml（AXML）里把关心的东西全捞出来。
pub fn read_manifest(bytes: &[u8]) -> Result<Facts, String> {
    let mut facts = Facts::default();
    // 组件名的相对写法（.MainActivity）最后补全成包名
    let mut stack: Vec<String> = Vec::new();
    let mut cur_activity: Option<String> = None;
    let mut in_filter = false;
    let mut filter_main = false;
    let mut filter_launcher = false;

    axml::walk(bytes, |node| match node {
        Node::Start(el) => {
            let parent = stack.last().cloned().unwrap_or_default();
            match el.name.as_str() {
                "manifest" => {
                    facts.package = el.str_of("package").unwrap_or_default();
                    if let Some(v) = el.get("versionCode").and_then(|v| v.as_i32()) {
                        facts.version_code = v;
                    }
                    facts.version_name = el.str_of("versionName").unwrap_or_default();
                }
                "uses-sdk" => {
                    facts.min_sdk = el.get("minSdkVersion").and_then(|v| v.as_i32());
                    facts.target_sdk = el.get("targetSdkVersion").and_then(|v| v.as_i32());
                }
                "uses-permission" | "uses-permission-sdk-23" => {
                    if let Some(n) = el.str_of("name") {
                        facts.permissions.push(n);
                    }
                }
                "application" => {
                    facts.label = el.str_of("label").unwrap_or_default();
                    facts.icon_ref = el.str_of("icon").unwrap_or_default();
                }
                "activity" | "activity-alias" => {
                    facts.activities += 1;
                    cur_activity = el.str_of("name");
                }
                "service" => facts.services += 1,
                "receiver" => facts.receivers += 1,
                "provider" => facts.providers += 1,
                "intent-filter" if parent == "activity" || parent == "activity-alias" => {
                    in_filter = true;
                    filter_main = false;
                    filter_launcher = false;
                }
                "action" if in_filter => {
                    if el.str_of("name").as_deref() == Some("android.intent.action.MAIN") {
                        filter_main = true;
                    }
                }
                "category" if in_filter => {
                    if el.str_of("name").as_deref() == Some("android.intent.category.LAUNCHER") {
                        filter_launcher = true;
                    }
                }
                _ => {}
            }
            stack.push(el.name);
        }
        Node::End(name) => {
            if name == "intent-filter" && in_filter {
                if filter_main && filter_launcher {
                    if let Some(a) = &cur_activity {
                        facts.launcher = a.clone();
                    }
                }
                in_filter = false;
            }
            if name == "activity" || name == "activity-alias" {
                cur_activity = None;
            }
            // 出栈到匹配的那一层（AXML 正常情况下是严格配对的）
            if let Some(pos) = stack.iter().rposition(|n| *n == name) {
                stack.truncate(pos);
            }
        }
    })?;

    if !facts.launcher.is_empty() && facts.launcher.starts_with('.') {
        facts.launcher = format!("{}{}", facts.package, facts.launcher);
    }
    Ok(facts)
}

#[derive(Debug, Default, Clone)]
pub struct DexFile {
    pub name: String,
    pub size: u32,
}

#[derive(Debug, Default, Clone)]
pub struct ApkReport {
    pub path: String,
    pub bytes: usize,
    pub entries: usize,
    pub total_uncompressed: u64,
    pub facts: Facts,
    pub abis: Vec<String>,
    pub native_libs: usize,
    pub dex: Vec<DexFile>,
    pub has_icon: bool,
    pub icon_bytes: usize,
    pub has_arsc: bool,
    pub classes: u32,
    pub methods: usize,
    pub insn_total: u32,
    pub unsupported: Vec<(u8, &'static str, u32)>,
    pub dex_ok: bool,
    pub dex_error: String,
}

impl ApkReport {
    pub fn load(path: &str) -> Result<(ApkReport, Vec<u8>, Vec<u8>), String> {
        let data = std::fs::read(path).map_err(|e| format!("读不了 {}: {}", path, e))?;
        let zip = Zip::parse(data.clone())?;
        let man = zip.read_name("AndroidManifest.xml")?;
        let facts = read_manifest(&man)?;

        let mut rep = ApkReport {
            path: path.to_string(),
            bytes: data.len(),
            entries: zip.entries.len(),
            ..Default::default()
        };
        rep.facts = facts;

        let mut abis = std::collections::BTreeSet::new();
        for e in &zip.entries {
            if let Some(rest) = e.name.strip_prefix("lib/") {
                if let Some((abi, _)) = rest.split_once('/') {
                    abis.insert(abi.to_string());
                    rep.native_libs += 1;
                }
            }
            if e.name.starts_with("classes") && e.name.ends_with(".dex") {
                rep.dex.push(DexFile {
                    name: e.name.clone(),
                    size: e.size,
                });
            }
            rep.total_uncompressed += e.size as u64;
            if e.name == "resources.arsc" {
                rep.has_arsc = true;
            }
        }
        rep.abis = abis.into_iter().collect();

        // 图标：manifest 的 icon 引用指向 res/mipmap-*，这里取体积最大的一张 PNG
        let mut best: Option<Vec<u8>> = None;
        for e in &zip.entries {
            if e.name.starts_with("res/") && e.name.ends_with(".png") {
                let key = e.name.contains("launcher") || e.name.contains("icon");
                if key || best.is_none() {
                    if let Ok(png) = zip.read(e) {
                        if best.as_ref().map(|b| png.len() > b.len()).unwrap_or(true) {
                            best = Some(png);
                        }
                    }
                }
            }
        }
        if let Some(png) = &best {
            rep.has_icon = true;
            rep.icon_bytes = png.len();
        }

        // DEX 统计走 KiraX OS 已有的兼容层引擎，口径与真机一致
        if let Some(first) = rep.dex.first().cloned() {
            match zip.read_name(&first.name) {
                Ok(dex_bytes) => match apkcompat::dexcompat::inspect_dex(&dex_bytes) {
                    Ok(info) => {
                        rep.dex_ok = true;
                        rep.classes = info.classes;
                        rep.methods = info.methods;
                        rep.insn_total = info.insn_total;
                        rep.unsupported = info.unsupported.clone();
                    }
                    Err(e) => rep.dex_error = format!("{:?}", e),
                },
                Err(e) => rep.dex_error = e,
            }
        }

        Ok((rep, best.unwrap_or_default(), data))
    }

    pub fn blockers(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.dex.is_empty() {
            out.push("没有 classes.dex，只有资源或原生库".into());
        }
        if !self.dex_ok && !self.dex.is_empty() {
            out.push(format!("DEX 解析失败：{}", self.dex_error));
        }
        if !self.unsupported.is_empty() {
            let total: u32 = self.unsupported.iter().map(|(_, _, n)| n).sum();
            out.push(format!(
                "{} 条指令落在解释器未实现的 opcode 上（{} 种）",
                total,
                self.unsupported.len()
            ));
        }
        if self.native_libs > 0 {
            out.push(format!(
                "{} 个原生库（{}），需要 ABI 侧加载器与 JNI 桥",
                self.native_libs,
                self.abis.join("/")
            ));
        }
        if !self.has_arsc {
            out.push("缺少 resources.arsc，资源引用只能退化到字符串兜底".into());
        }
        out.push("运行时（Activity 生命周期、Java 核心类库、Binder）尚未实现，当前只能转换与静态评估".into());
        out
    }

    pub fn to_json(&self) -> String {
        let f = &self.facts;
        let mut s = String::new();
        s.push('{');
        s.push_str(&format!("\"path\":{},", jstr(&self.path)));
        s.push_str(&format!("\"bytes\":{},", self.bytes));
        s.push_str(&format!("\"entries\":{},", self.entries));
        s.push_str(&format!("\"totalUncompressed\":{},", self.total_uncompressed));
        s.push_str(&format!("\"package\":{},", jstr(&f.package)));
        s.push_str(&format!("\"versionName\":{},", jstr(&f.version_name)));
        s.push_str(&format!("\"versionCode\":{},", f.version_code));
        s.push_str(&format!(
            "\"minSdk\":{},",
            f.min_sdk.map(|v| v.to_string()).unwrap_or_else(|| "null".into())
        ));
        s.push_str(&format!(
            "\"targetSdk\":{},",
            f.target_sdk.map(|v| v.to_string()).unwrap_or_else(|| "null".into())
        ));
        s.push_str(&format!("\"labelRaw\":{},", jstr(&f.label)));
        s.push_str(&format!("\"iconRef\":{},", jstr(&f.icon_ref)));
        s.push_str(&format!("\"launcher\":{},", jstr(&f.launcher)));
        s.push_str(&format!("\"activities\":{},", f.activities));
        s.push_str(&format!("\"services\":{},", f.services));
        s.push_str(&format!("\"receivers\":{},", f.receivers));
        s.push_str(&format!("\"providers\":{},", f.providers));
        s.push_str(&format!("\"permissions\":{},", jarr(&f.permissions)));
        s.push_str(&format!("\"abis\":{},", jarr(&self.abis)));
        s.push_str(&format!("\"nativeLibs\":{},", self.native_libs));
        let dex: Vec<String> = self
            .dex
            .iter()
            .map(|d| format!("{{\"name\":{},\"size\":{}}}", jstr(&d.name), d.size))
            .collect();
        s.push_str(&format!("\"dex\":[{}],", dex.join(",")));
        s.push_str(&format!("\"hasIcon\":{},", self.has_icon));
        s.push_str(&format!("\"iconBytes\":{},", self.icon_bytes));
        s.push_str(&format!("\"hasArsc\":{},", self.has_arsc));
        s.push_str(&format!("\"classes\":{},", self.classes));
        s.push_str(&format!("\"methods\":{},", self.methods));
        s.push_str(&format!("\"insnTotal\":{},", self.insn_total));
        s.push_str(&format!("\"dexOk\":{},", self.dex_ok));
        let uns: Vec<String> = self
            .unsupported
            .iter()
            .map(|(op, m, n)| format!("{{\"opcode\":{},\"mnemonic\":{},\"count\":{}}}", op, jstr(m), n))
            .collect();
        s.push_str(&format!("\"unsupported\":[{}],", uns.join(",")));
        s.push_str(&format!("\"blockers\":{},", jarr(&self.blockers())));
        s.push_str("\"tool\":\"ZhuoGongFang 0.1.0\"");
        s.push('}');
        s
    }

    pub fn to_text(&self) -> String {
        let f = &self.facts;
        let mut s = String::new();
        s.push_str("卓工坊 · APK 解析报告\n");
        s.push_str("=====================\n");
        s.push_str(&format!("文件      {}\n", self.path));
        s.push_str(&format!(
            "体积      {} 字节（解压后 {} 字节，{} 个条目）\n",
            self.bytes, self.total_uncompressed, self.entries
        ));
        s.push_str(&format!("包名      {}\n", f.package));
        s.push_str(&format!(
            "版本      {} (versionCode {})\n",
            if f.version_name.is_empty() { "-" } else { &f.version_name },
            f.version_code
        ));
        s.push_str(&format!(
            "SDK       最低 {} / 目标 {}\n",
            f.min_sdk.map(|v| v.to_string()).unwrap_or_else(|| "-".into()),
            f.target_sdk.map(|v| v.to_string()).unwrap_or_else(|| "-".into())
        ));
        s.push_str(&format!("入口      {}\n", if f.launcher.is_empty() { "未声明 LAUNCHER" } else { &f.launcher }));
        s.push_str(&format!(
            "组件      活动 {} / 服务 {} / 广播 {} / 提供者 {}\n",
            f.activities, f.services, f.receivers, f.providers
        ));
        s.push_str(&format!("权限      {} 项\n", f.permissions.len()));
        for p in f.permissions.iter().take(8) {
            s.push_str(&format!("          {}\n", p));
        }
        if f.permissions.len() > 8 {
            s.push_str(&format!("          ...另有 {} 项\n", f.permissions.len() - 8));
        }
        s.push_str(&format!(
            "原生库    {} 个，ABI：{}\n",
            self.native_libs,
            if self.abis.is_empty() { "无".into() } else { self.abis.join(", ") }
        ));
        let dex_desc: Vec<String> = self
            .dex
            .iter()
            .map(|d| format!("{} {}KB", d.name, d.size / 1024))
            .collect();
        s.push_str(&format!("字节码    {}\n", if dex_desc.is_empty() { "无".into() } else { dex_desc.join(", ") }));
        if self.dex_ok {
            s.push_str(&format!(
                "DEX 统计  类 {} / 方法 {} / 指令 {}\n",
                self.classes, self.methods, self.insn_total
            ));
        }
        s.push_str(&format!("图标      {}\n", if self.has_icon { format!("已提取 {} 字节", self.icon_bytes) } else { "未找到 PNG".into() }));
        s.push_str("\n兼容性清单\n");
        s.push_str(&format!("  [{}] ZIP 容器解析\n", "通过"));
        s.push_str(&format!("  [{}] AndroidManifest 二进制解析\n", if f.package.is_empty() { "失败" } else { "通过" }));
        s.push_str(&format!("  [{}] DEX 解码\n", if self.dex_ok { "通过" } else { "未完成" }));
        s.push_str("  [未实现] 运行时：Activity 生命周期 / Java 核心类库 / Binder\n");
        s.push_str("\n阻碍项\n");
        for b in self.blockers() {
            s.push_str(&format!("  - {}\n", b));
        }
        s
    }
}

fn jstr(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn jarr(items: &[String]) -> String {
    let v: Vec<String> = items.iter().map(|s| jstr(s)).collect();
    format!("[{}]", v.join(","))
}

// 让 `Value` 的导入不被误判为未使用（downcast 辅助）
#[allow(dead_code)]
fn _value_used(v: &Value) -> String {
    v.as_str()
}
