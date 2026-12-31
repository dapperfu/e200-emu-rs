/* Purpose: memory layout of the acceptance programs.
 * Reference: Req: SCN-015, ACC-010, MPC5744P Reference Manual Rev. 6, 56.4.5.1 (boot sectors), memory map
 * The programs have no initialized or zeroed variables, so the start-up code copies nothing. */
ENTRY(_start)

MEMORY
{
  boot (r)  : ORIGIN = 0x00FA0000, LENGTH = 8
  flash (rx): ORIGIN = 0x01000000, LENGTH = 256K
  ram (rw)  : ORIGIN = 0x40000000, LENGTH = 4K
}

SECTIONS
{
  .rchw    : { KEEP(*(.rchw)) } > boot
  .startup : { KEEP(*(.startup)) } > flash
  .text    : { *(.text .text.* .rodata .rodata.*) } > flash
  .stack (NOLOAD) : { __stack_start = .; . += 4K; __stack_end = .; } > ram
  .refused : { *(.data .data.* .sdata .sdata.* .bss .bss.* .sbss .sbss.* COMMON) } > ram
}
ASSERT(SIZEOF(.refused) == 0, "variables in RAM need start-up code that these programs do not have")
