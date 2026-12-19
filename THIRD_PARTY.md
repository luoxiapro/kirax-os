# 第三方依赖与素材说明

## 内核部分（kernel/ 与 crates/kirax-core/）

- `kirax-kernel` 只依赖仓库内的 `kirax-core`，没有任何外部 crate。
- `kirax-core` 的 `Cargo.toml` 为空依赖，buddy 分配器、FAT32、`.kir` 解析、Glass 合成均为本仓库自研实现。
- 因此内核镜像不包含任何第三方代码，仅受根目录 `LICENSE` 约束。

## 桌面工具链部分（kirax-studio/ 等）

该目录下的前端/桌面外壳使用公开的开源库（如 Tauri、Web 前端框架及其构建工具），
它们各自的许可证以 `Cargo.lock`、`package.json` 与各自仓库声明为准，均未修改其
许可证声明。分发二进制时请随包附带对应许可证文本。

## 图形素材

- 位图字体：`kernel/src/font.rs`、`kernel/src/font8x16.rs` 内为手工填写字形表，未从任何
  商业字体或系统字体提取。
- 图标与界面元素：桌面壁纸、窗口边框、按钮、文件卡片、鼠标指针全部由 `ramfb` 里
  的绘制代码生成（矩形、线段、点阵字），不含任何图片文件。
- 没有任何来自 Microsoft Windows、macOS 或其他商业系统的位图、图标、字体、音效素材。

## 商标

Windows、macOS 等名称是其各自权利人的商标。本项目与这些公司没有关联，界面在
交互习惯上参考了通用桌面范式（标题栏、任务栏、最小化/最大化/关闭），但未使用其
商标、logo 或专有外观素材。
