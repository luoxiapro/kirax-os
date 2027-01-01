//! 布局 AXML → 视图树（UiNode）。
//!
//! 只认常用的几类控件与属性：容器的 `orientation`、文本控件的 `text`。
//! 未知元素按容器处理，保证结构不丢。

use crate::axml::{self, Node};
use kirax_dex::interp::UiNode;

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
    name: String,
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
                stack.push(Frame { name, text, kids: Vec::new() });
            }
            Node::End(_) => {
                let Some(f) = stack.pop() else {
                    err = Some(String::from("XML 结束标签多于开始标签"));
                    return;
                };
                let node = if TEXT_WIDGETS.contains(&f.name.as_str()) || f.kids.is_empty() {
                    UiNode::Text(f.name.clone(), f.text)
                } else {
                    UiNode::Container(f.name.clone(), f.kids)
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
        UiNode::Container(name, kids) => {
            out.push(format!("{}{}", pad, name));
            for k in kids {
                render(k, depth + 1, out);
            }
        }
        UiNode::Text(name, text) => match text {
            Some(t) if !t.is_empty() => out.push(format!("{}{} \"{}\"", pad, name, t)),
            _ => out.push(format!("{}{}", pad, name)),
        },
    }
}
