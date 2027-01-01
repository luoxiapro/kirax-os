//! 卓工坊核心库：ZIP 读取、Android 二进制 XML 解析、兼容性报告、.zgf 容器。
//! 命令行入口在 `src/main.rs`，GUI 侧（KiraX Studio）直接复用这里的类型。

pub mod arsc;
pub mod axml;
pub mod package;
pub mod layout;
pub mod report;
pub mod run;
pub mod zip;
