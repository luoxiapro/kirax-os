# KiraX OS on x86_64 (UEFI milestone 1)

The ARM kernel runs on QEMU virt; x86_64 needs its own boot path. Milestone 1 proves
the machine boots on real UEFI firmware and puts pixels on a GOP framebuffer.

## Build

    rustup target add x86_64-unknown-uefi
    cd arch/x86_64/uefi
    cargo build --target x86_64-unknown-uefi --release
    mkdir -p esp/EFI/BOOT
    cp target/x86_64-unknown-uefi/release/kirax-uefi.efi esp/EFI/BOOT/BOOTX64.EFI

## Run under OVMF

    qemu-system-x86_64 -machine q35 -m 512 -vga std -nic none \
      -drive if=pflash,format=raw,readonly=on,file=OVMF_CODE.fd \
      -drive if=pflash,format=raw,file=vars.fd \
      -drive format=raw,file=fat:rw:esp -vnc 127.0.0.1:97

Notes:
- GOP mode info is read directly; if PixelsPerScanLine comes back implausible the
  driver falls back to HorizontalResolution instead of writing out of bounds.
- No third-party code: BootServices and the GOP are declared by hand, fonts come
  from kernel/src/font8x16.rs.

## What is next on x86

1. ExitBootServices, own page tables, IDT and physical allocator.
2. Load the kernel proper and keep the same ramfb-style drawing layer.
3. AHCI/NVMe storage and USB HID input, then the KiraFS volume.
4. A bootable USB image (GPT + ESP) so the same build runs on real hardware.
