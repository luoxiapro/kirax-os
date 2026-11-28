#!/bin/sh
# KiraX OS —— QEMU ARM virt（PC 虚拟机通用平台）启动入口。
#
# 与 raspi 的差异：virt 是 ARM 虚拟机标准平台，不依赖树莓派固件与 BCM
# 外设，PC 上用 qemu-system-arm 即可启动，是"不再绑定树莓派"的目标平台。
#
# 当前状态（2.x）：
#   - PL011 串口 @0x09000000 已跑通
#   - GICv2 中断控制器 + ARM generic timer（PPI 30，100Hz）已接管
#   - virtio-mmio 块设备（virtio-blk）已适配，磁盘由 -drive 挂入
#   - 待适配：virt 帧缓冲图形输出（当前 headless，串口心跳）
#
# 编译板级：cargo build --features board_virt --release
# 启动本脚本：sh qemu/run-virt.sh [kernel.elf]
set -e
cd "$(dirname "$0")/.."
KERNEL="${1:-build/qemu-kernel-virt.elf}"
DISK="build/disk.img"

# 32MB 空 raw 盘（首次运行自动创建；需要 FAT32 卷时用 mkfs 写入此镜像）
if [ ! -f "$DISK" ]; then
  echo "[run-virt] 创建空白磁盘 $DISK (32MB)"
  dd if=/dev/zero of="$DISK" bs=1M count=32 status=none
fi

exec qemu-system-arm \
  -M virt \
  -cpu cortex-a15 \
  -m 1024 \
  -kernel "$KERNEL" \
  -display none \
  -serial stdio \
  -drive file="$DISK",if=none,id=hd0,format=raw \
  -device virtio-blk-device,drive=hd0 \
  "$@"
