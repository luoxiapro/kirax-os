/* ============================================================================
 * Space OS 链接脚本
 * 树莓派 2 固件把 kernel7.img（原始二进制）加载到 0x8000 并跳转。
 * 布局：
 *   0x00008000        _start（异常向量表 + 启动代码）
 *   ...               .text / .rodata / .data / .bss
 *   ...               .stacks（4 核 × 64KB 内核栈，NOBITS 不占文件空间）
 *   __kernel_end      内核镜像结束（伙伴分配器从此处开始）
 * ==========================================================================*/

ENTRY(_start)

/* 栈区布局：每核 64KB，共 256KB */
__STACK_SIZE = 64K;

SECTIONS
{
    /* QEMU -M virt：0x00000000-0x03FFFFFF 是只读 pflash，RAM 从 0x40000000
       开始。内核链接在 0x10000 会让所有栈/数据写入落进 flash 被静默丢弃
       （QEMU 报 pflash_write: Unimplemented flash cmd sequence），
       表现为函数返回与异常保存全乱、启动后静默死机。 */
    . = 0x40000000;

    .text : ALIGN(4) {
        KEEP(*(.text._start))          /* 保证 _start 位于 0x8000（向量表基址） */
        *(.text .text.*)
    }

    .rodata : ALIGN(4) {
        *(.rodata .rodata.*)
    }

    .data : ALIGN(4) {
        __data_start = .;
        *(.data .data.*)
        __data_end = .;
    }

    .bss (NOLOAD) : ALIGN(4) {
        __bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        __bss_end = .;
    }

    /* 4 核内核栈（NOBITS：不占 kernel7.img 文件空间） */
    /* 独立的 IRQ 栈：不再与 core0 的 SVC 栈区间重叠 */
    .irqstack (NOLOAD) : ALIGN(16) {
        __irq_stack_base = .;
        . += 16K;
        __irq_stack_top = .;
    }

    .stacks (NOLOAD) : ALIGN(16) {
        __stacks_start = .;
        . += 4 * __STACK_SIZE;
        __stacks_end = .;
    }

    . = ALIGN(4096);
    __kernel_end = .;

    /* 丢弃 ARM 展开表（panic=abort，无需栈展开） */
    /DISCARD/ : {
        *(.ARM.exidx*)
        *(.ARM.extab*)
    }
}

/* 每核栈顶（栈向下增长） */
__stack_top_core0 = __stacks_start + 1 * __STACK_SIZE;
__stack_top_core1 = __stacks_start + 2 * __STACK_SIZE;
__stack_top_core2 = __stacks_start + 3 * __STACK_SIZE;
__stack_top_core3 = __stacks_start + 4 * __STACK_SIZE;

/* 异常模式专用栈顶（IRQ / ABT / UND / FIQ 各自一份）。
   ARM 异常入口用 srsdb 保存现场到"当前模式的 SP"，若该 banked SP 为 0
   会写入 0xFFFFFFFx 直接二次故障，表现为启动后静默重启、看不到任何
   故障信息。这里从 core0 栈区底部划出 4×1KB 专供异常模式使用。 */
/* 四个异常模式各占独立区间的顶端（16KB 区切 4 份 4KB），
   绝不与 __stacks_start 起的 core0 SVC 栈重叠 */
__stack_irq_top = __irq_stack_base + 0x4000;
__stack_abt_top = __irq_stack_base + 0x1000;
__stack_und_top = __irq_stack_base + 0x2000;
__stack_fiq_top = __irq_stack_base + 0x3000;
