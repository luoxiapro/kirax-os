# KiraX Studio — KiraX OS 图形化 IDE

KiraX Studio 是运行在 KiraX OS 桌面上的开发工具，同时发布 **Windows 原生程序** 与 **Android APK**，
界面严格遵循 `../specs/GLASS_DESIGN.md`（深空星球主题 + 液态玻璃，三档性能）。

## 功能

| 模块 | 说明 |
|---|---|
| 项目管理器 | 扫描/新建 KiraX OS 工程（manifest.json + src/main.rs） |
| 代码编辑器 | 行号、Ctrl+S 保存、.kir 应用代码编辑 |
| 可视化 UI 设计器 | 拖拽玻璃面板/按钮/文本/轨道图标到窗口画布，实时调 Glass 参数，导出 ui-layout.json |
| 一键打包 | 封装 .kir（SKIR 魔数 + 代码段 + 图标 + manifest），与内核加载器格式一致 |
| 一键运行 | 拉起 QEMU（-M raspi2b）跑内核 |
| Glass 性能档 | 极致 / 平衡 / 性能 三档，实时切换（对应规范参数表） |

## 目录结构

```
kirax-studio/
├── src/                  # 前端（纯 HTML/CSS/JS，无构建依赖）
│   ├── index.html
│   ├── styles.css        # Glass 设计语言实现
│   └── app.js            # 逻辑（Tauri invoke / 浏览器 mock 双模式）
├── src-tauri/            # Rust 后端（Tauri 2）
│   ├── tauri.conf.json   # 窗口 + NSIS/MSI + Android 配置
│   ├── capabilities/     # 权限
│   ├── icons/            # 已生成（PNG/ICO/ICNS）
│   └── src/
│       ├── main.rs
│       ├── lib.rs        # 命令：工程/文件/打包/运行
│       └── kirpack.rs    # .kir 打包器（纯 Rust，3 个单测）
└── scripts/
    ├── build-windows.ps1 # Windows MSVC → .exe + NSIS 安装器
    └── build-android.sh  # cargo-ndk → APK
```

## 构建 Windows 程序（.exe + NSIS 安装器）

前置：Windows + VS Build Tools（C++ workload）+ Rust MSVC + WebView2 Runtime。

```powershell
powershell -ExecutionPolicy Bypass -File scripts/build-windows.ps1
# 产物：
#   src-tauri\target\x86_64-pc-windows-msvc\release\KiraXStudio.exe
#   src-tauri\target\...\bundle\nsis\KiraXStudio_0.1.0_x64-setup.exe
```

手动步骤等价：
```powershell
rustup target add x86_64-pc-windows-msvc
cargo install tauri-cli --version "^2"
cargo tauri build --target x86_64-pc-windows-msvc
```

## 构建 Android APK

前置：Android SDK + NDK + JDK 17+。

```bash
export ANDROID_HOME=/path/to/android-sdk
export ANDROID_NDK_HOME=$ANDROID_HOME/ndk/26.1.10909125   # 或让 cargo-ndk 自动探测
./scripts/build-android.sh
# 产物：
#   src-tauri/gen/android/app/build/outputs/apk/universal/debug/app-universal-debug.apk
```

## Linux 开发预览

```bash
sudo apt-get install -y libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev patchelf
cd src-tauri && cargo build --release
cargo tauri dev   # 需要 tauri-cli
```

## UI 设计器

KiraX Studio 内置可视化 UI 设计器：拖拽玻璃面板 → 导出 .kir 布局 JSON。
所有 UI 遵循 `../specs/GLASS_DESIGN.md`：三档性能、色值、模糊半径参数表内置于设计器。

## 零依赖预览（不需要 Rust、不需要 Tauri）

```bash
./scripts/preview.sh 8787
# 浏览器打开 http://127.0.0.1:8787/index.html
```

浏览器里没有 Rust 后端，前端会自动切到 mock：一份真实结构的样例工程 `hello`
（`manifest.json` / `src/main.rs` / `ui-layout.json`）。文件树、编辑器、Ctrl+S、
打包都能用，打包会在浏览器里按 SKIR 格式生成 `app.kir` 并下载，字节布局与
`src-tauri/src/kirpack.rs` 完全一致（已逐字节比对）。只有"运行内核"需要 Tauri。

## 验证状态（2026-12-26）

- [x] 品牌统一：界面、状态栏、安装器、Android 应用名、构建脚本全部为 KiraX Studio，无残留 Space 字样
- [x] 库名 `space_studio_lib` → `kirax_studio_lib`（`Cargo.toml` + `main.rs`）
- [x] 前端语法检查（`node --check`）通过
- [x] 浏览器预览实跑：工程打开、文件切换、Glass 三档切换、打包出 `app.kir`（0.6 KB）均有截图
- [x] `kirpack` 单测 3/3 通过（打包/解包往返、坏魔数拒绝、空代码段）
- [x] Rust 打包器与前端 `packKirBrowser` 输出逐字节一致（123 字节十六进制完全相同）
- [ ] Windows `.exe` / MSI：本机无 mingw-w64 与 MSVC，需在 Windows 上 `scripts/build-windows.ps1` 重新产出
- [ ] Android APK：本机无 Android SDK/NDK，需按下方命令重新产出

旧品牌（SpaceStudio）时期的二进制已从 `src-tauri/dist/` 移除，避免与 KiraX 品牌混用；
历史产物仍在 `src-tauri/target/x86_64-pc-windows-gnu/release/` 与
`src-tauri/gen/android/app/build/outputs/`，仅供比对，不再作为发行件。

## 实际构建记录（2026-09-26，Linux 主机交叉构建）

Windows：
```bash
apt-get install mingw-w64
rustup target add x86_64-pc-windows-gnu
CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc \
  cargo build --target x86_64-pc-windows-gnu --release
makensis -DSRCROOT=<kirax-os 绝对路径> installer.nsi   # NSIS 安装器
```

Android：
```bash
# SDK + NDK（cmdline-tools → sdkmanager platform-tools / platforms;android-34 / build-tools;35.0.0 / ndk;26.1.10909125）
cargo tauri android init
cargo ndk -t arm64-v8a -t armeabi-v7a -t x86_64 -o gen/android/app/src/main/jniLibs build --release
# gradle 打包（跳过 tauri WS 守护的 rust 任务，jniLibs 已手动就位）
./gradlew :app:assembleUniversalRelease -x :app:rustBuildArm64Release -x :app:rustBuildArmRelease \
  -x :app:rustBuildX86_64Release -x :app:rustBuildX86Release
# 签名
keytool -genkeypair -keystore kiraxos.keystore -alias kiraxos -keyalg RSA -keysize 2048 -validity 10000
zipalign -f 4 app-universal-release-unsigned.apk aligned.apk
apksigner sign --ks kiraxos.keystore --out KiraXStudio.apk aligned.apk
```
