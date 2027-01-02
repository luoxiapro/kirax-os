//! 布局 AXML → 视图树（UiNode）。
//!
//! 只认常用的几类控件与属性：容器的 `orientation`、文本控件的 `text`。
//! 未知元素按容器处理，保证结构不丢。

use crate::axml::{self, Node};
use kirax_dex::interp::{UiNode, ViewSpec};

const TEXT_WIDGETS: [&str; 5] = ["TextView", "Button", "EditText", "CheckBox", "RadioButton"];

/// `android.widget.TextView` / `TextView` / `view.TextView` → `TextView`
fn short_name(raw: &str) -> String {
    let last = raw.rsplit('.').next().unwrap_or(raw);
    if last.is_empty() {
        String::from("View")
    } else {
        let mut c = last.chars();
        match c.next() {
            Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
            None => String::from("View"),
        }
    }
}

struct Frame {
    spec: ViewSpec,
    text: Option<String>,
    kids: Vec<UiNode>,
}

/// 把一段二进制 XML 解析成根节点；空文档返回 None
pub fn load(xml: &[u8]) -> Result<Option<UiNode>, String> {
    let mut stack: Vec<Frame> = Vec::new();
    let mut root: Option<UiNode> = None;
    let mut err: Option<String> = None;

    let r = axml::walk(xml, |n| {
        if err.is_some() {
            return;
        }
        match n {
            Node::Start(e) => {
                let name = short_name(&e.name);
                let text = e.get("text").map(|v| v.as_str()).filter(|s| !s.is_empty());
                // android:id 是资源引用（@0x7f02xxxx），android:onClick 是方法名
                let id = match e.get("id") {
                    Some(crate::axml::Value::Ref(r)) => *r,
                    Some(crate::axml::Value::Int(i)) => *i as u32,
                    Some(crate::axml::Value::Str(s)) => parse_ref(s).unwrap_or(0),
                    _ => 0,
                };
                let onclick = e.get("onClick").map(|v| v.as_str()).filter(|s| !s.is_empty());
                let bg = e
                    .get("background")
                    .map(|v| v.as_str())
                    .filter(|s| !s.is_empty());
                let fg = e
                    .get("textColor")
                    .map(|v| v.as_str())
                    .filter(|s| !s.is_empty());
                let mut spec = ViewSpec { class: name.clone(), id, onclick, bg, fg };
                if spec.id == 0 {
                    spec.id = 0;
                }
                stack.push(Frame { spec, text, kids: Vec::new() });
            }
            Node::End(_) => {
                let Some(f) = stack.pop() else {
                    err = Some(String::from("XML 结束标签多于开始标签"));
                    return;
                };
                let node = if TEXT_WIDGETS.contains(&f.spec.class.as_str()) || f.kids.is_empty() {
                    UiNode::Text(f.spec, f.text)
                } else {
                    UiNode::Container(f.spec, f.kids)
                };
                match stack.last_mut() {
                    Some(parent) => parent.kids.push(node),
                    None => root = Some(node),
                }
            }
        }
    });

    if let Err(e) = r {
        return Err(e);
    }
    if let Some(e) = err {
        return Err(e);
    }
    Ok(root)
}

/// 把视图树渲染成缩进文本（`zgf ui` 的旁证输出）
pub fn render(node: &UiNode, depth: usize, out: &mut Vec<String>) {
    let pad = "  ".repeat(depth);
    match node {
        UiNode::Container(spec, kids) => {
            out.push(format!("{}{}", pad, label(spec)));
            for k in kids {
                render(k, depth + 1, out);
            }
        }
        UiNode::Text(spec, text) => match text {
            Some(t) if !t.is_empty() => out.push(format!("{}{} \"{}\"", pad, label(spec), t)),
            _ => out.push(format!("{}{}", pad, label(spec))),
        },
    }
}

/// 递归解析文字颜色：宿主把 "@color/x" 变成 "#aarrggbb"
pub fn resolve_fg(node: &mut UiNode, f: &dyn Fn(&str) -> Option<String>) {
    let spec = match node {
        UiNode::Text(spec, _) => Some(spec),
        UiNode::Container(spec, _) => Some(spec),
    };
    if let Some(sp) = spec {
        if let Some(raw) = sp.fg.clone() {
            if raw.starts_with('@') {
                if let Some(v) = f(&raw) {
                    sp.fg = Some(v);
                }
            }
        }
    }
    if let UiNode::Container(_, kids) = node {
        for k in kids {
            resolve_fg(k, f);
        }
    }
}

/// 递归解析背景引用：宿主把 "@drawable/x" 变成 "#aarrggbb" 或 "png:<hex>"
pub fn resolve_bg(node: &mut UiNode, f: &dyn Fn(&str) -> Option<String>) {
    let spec = match node {
        UiNode::Text(spec, _) => Some(spec),
        UiNode::Container(spec, _) => Some(spec),
    };
    if let Some(sp) = spec {
        if let Some(raw) = sp.bg.clone() {
            if raw.starts_with('@') {
                if let Some(v) = f(&raw) {
                    sp.bg = Some(v);
                }
            }
        }
    }
    if let UiNode::Container(_, kids) = node {
        for k in kids {
            resolve_bg(k, f);
        }
    }
}

/// 递归把文本里以 '@' 开头的资源引用换成真实文本
pub fn resolve_texts(node: &mut UiNode, f: &dyn Fn(&str) -> Option<String>) {
    match node {
        UiNode::Text(_, text) => {
            if let Some(t) = text {
                if t.starts_with('@') {
                    if let Some(v) = f(t) {
                        *t = v;
                    }
                }
            }
        }
        UiNode::Container(_, kids) => {
            for k in kids {
                resolve_texts(k, f);
            }
        }
    }
}

fn parse_ref(s: &str) -> Option<u32> {
    let t = s.trim().trim_start_matches("@0x").trim_start_matches("@");
    u32::from_str_radix(t, 16).ok()
}

fn label(spec: &ViewSpec) -> String {
    let mut out = spec.class.clone();
    if spec.id != 0 {
        out.push_str(&format!(" #0x{:08x}", spec.id));
    }
    if let Some(n) = &spec.onclick {
        out.push_str(&format!(" onClick={}", n));
    }
    out
}
