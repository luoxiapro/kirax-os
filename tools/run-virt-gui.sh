#!/usr/bin/env bash
# 启动 KiraX OS 在 QEMU virt 上的图形会话（含键盘/鼠标）。
#
# 关键点：
#   -global virtio-mmio.force-legacy=false  让 virtio-mmio 走 modern(v2) 传输，
#   否则队列寄存器语义不同，设备不会投递事件。
#   display=on                              把输入设备绑到 QEMU 的控制台，
#   这样 VNC 客户端的按键/鼠标才能走到 virtio-input。
#
# 用法: tools/run-virt-gui.sh [vnc_display=0]
set -e

ELF=${ELF:-build/qemu-kernel-virt.elf}
DISP=${1:-0}
QEMU=${QEMU:-/home/user/tools/qemu-sa}
QEMU_LIB=${QEMU_LIB:-/home/user/tools/qemu/usr/share/qemu}

exec "$QEMU" \
  -L "$QEMU_LIB" \
  -machine virt,gic-version=2 -cpu cortex-a15 -m 1024 \
  -kernel "$ELF" \
  -device ramfb \
  -global virtio-mmio.force-legacy=false \
  -device virtio-keyboard-device,bus=virtio-mmio-bus.0,display=on \
  -device virtio-mouse-device,bus=virtio-mmio-bus.1,display=on \
  -vnc "127.0.0.1:${DISP}" \
  -serial stdio