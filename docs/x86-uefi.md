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

## Milestone 2: interactive

After the first frame we take the memory map, call ExitBootServices and never go
back to boot services. Input is polled from the PS/2 controller (no interrupts
yet): the 8042 is put in polling mode, the mouse is enabled with 0xF4 and its
3-byte packets are parsed in software.

What works in the VM:
- pointer movement, with the arrow cursor drawn over a shadow copy of the
  desktop so it never tears the frame;
- window buttons: minimize, maximize/restore, close;
- taskbar item restores a minimized or closed window;
- title bar dragging;
- file card selection with a second click reporting "open requested";
- a live taskbar clock read through the still valid runtime service GetTime.

The drawing layer renders into an off-screen shadow buffer and copies it out in
one pass, so partial updates (clock, cursor) stay cheap.

## Milestone 3: our own CPU tables

The firmware's GDT, IDT and page tables are gone. What runs now:

- GDT loaded from `load_gdt64` in assembly: null, 64-bit code at 0x08, flat data
  at 0x10, then a far return to reload CS. No TSS yet, because every interrupt
  arrives in ring 0.
- IDT with 256 entries, 32 exception stubs and vector 32 for the timer. Stubs put
  the vector in `edi` and jump to a common Rust handler, which reports the vector
  on the serial port, paints the screen dark red and halts. A bug that used to
  end in a silent triple fault is now visible.
- Page tables built in `.bss`: PML4 -> one PDPT -> four PDs, flat identity map of
  0..4G using 2M pages. The 3G..4G window (framebuffer, APIC, IOAPIC) is mapped
  with PCD|PWT so MMIO writes are not cached. `CR3` is switched after the tables
  are filled, and the runtime services still work because everything they touch
  stays identity mapped.
- Interrupts: IOAPIC redirection entries are all masked first, then GSI2 (ISA
  IRQ0, the PIT) is routed to vector 32. The PIT is programmed to 100Hz. The
  handler sends an APIC EOI, counts ticks, and every 100 ticks recomputes the
  taskbar clock from the boot time captured before the switch.

Two traps worth remembering, both caught by the serial trace:

1. `lidt` wants a packed 10 byte descriptor. A plain `#[repr(C)]` struct pads
   `base` to offset 8 and the CPU reads zeros, so the first interrupt jumps to
   address 0 and triple faults.
2. `isr3 as usize` on a `static u8` reads the byte, not the address. Handler
   gates have to be built from `core::ptr::addr_of!(isr3)`.

## Milestone 4: interrupt input and a real file viewer

PS/2 is no longer polled. IOAPIC GSI1 and GSI12 are routed to vectors 33 and 34,
the 8042 control byte gets IRQ1|IRQ12 back, and the stubs only push the data byte
into a 256 byte ring buffer before sending the APIC EOI. The main loop drains the
ring and calls the same pointer state machine as before, then `sti; hlt` until
the next interrupt (the 100Hz PIT also wakes it for the clock).

One QEMU detail that cost time: on q35 the AUX byte arrives with the status bit
0x20 set but the vector can still be 33, so the handler classifies the byte by
`inb(0x64) & 0x20` instead of trusting the vector number.

KiraFS is now really mounted on x86. The 12 file image built for the ARM port is
embedded in the firmware image with `include_bytes!`, and the same on-disk
format is parsed: magic `KXFS`, entry count, then 32 byte entries of name, LBA and
size. Double clicking a card opens the file: the content is wrapped to the window
width and drawn with the built-in 8x16 font, `Back` returns to the list.

## Milestone 5: the image comes off the ESP

The KiraFS image is no longer baked into the binary. Before `ExitBootServices` the
loader uses the EFI LoadedImage protocol to find its own device handle, opens the
Simple File System on it, and reads `\kiraxfs.img` into a 64KB buffer. That is the
same path a USB stick will take, because the image sits next to `BOOTX64.EFI` on
the ESP.

The embedded copy stays as a fallback. The window header says which one is in use:
`KiraFS (12) - esp` when the file was read from the FAT volume, `embedded` when it
was not found, so the two paths can be told apart from a screenshot instead of
from a log line.

The built-in font only covers ASCII. Bytes >= 0x80 are drawn as a grey block
instead of being silently dropped, so Chinese files look unmistakably
"content present, glyph missing" until a Unicode font is packed in.

## What is next on x86

1. Own GDT/IDT, page tables and a physical allocator, then a real IRQ path
   (APIC) instead of polling.
2. Load the kernel proper and keep the same ramfb-style drawing layer.
3. AHCI/NVMe storage and USB HID input, then the KiraFS volume.
4. A bootable USB image (GPT + ESP) so the same build runs on real hardware.
