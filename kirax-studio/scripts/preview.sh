#!/bin/sh
# KiraX Studio 浏览器预览：不起 Rust 后端，只把 src/ 静态目录开成一个本地站点。
# 界面会把 Tauri 命令替换成本地样例工程（hello），文件树、编辑器、打包都能点。
# 用法：./scripts/preview.sh [端口]
set -e
PORT="${1:-8787}"
DIR="$(cd "$(dirname "$0")/../src" && pwd)"
echo "KiraX Studio 预览: http://127.0.0.1:${PORT}/index.html"
echo "提示：运行内核需要 Tauri 后端（Windows 客户端或 cargo tauri dev）。"
cd "$DIR" && exec python3 -m http.server "$PORT"
