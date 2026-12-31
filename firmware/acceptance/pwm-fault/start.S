/* Purpose: boot header and start-up code of the PWM fault acceptance program.
 * Reference: Req: SCN-015, MPC5744P Reference Manual Rev. 6, 56.4.5.2 (boot header), 43.4.3 (SWT)
 */
        .section .rchw, "a"
        .long   0x015A0000              /* VLE, BOOT_ID 5Ah */
        .long   _start

        .section .startup, "ax"
        .globl  _start
        .type   _start, @function
_start:
        /* Unlock the watchdog and stop it: SWT_SR takes the key, WEN = 0 in SWT_CR. */
        e_lis   %r4, 0xFC05
        e_li    %r3, 0xC520
        e_stw   %r3, 0x10(%r4)
        e_li    %r3, 0xD928
        e_stw   %r3, 0x10(%r4)
        e_lis   %r3, 0xFF00             /* all masters keep their access, WEN = 0 */
        e_stw   %r3, 0(%r4)

        /* Write the stack once, because the ECC of the RAM is undefined after power-on. */
        e_lis   %r5, __stack_start@h
        e_or2i  %r5, __stack_start@l
        e_lis   %r6, __stack_end@h
        e_or2i  %r6, __stack_end@l
fill:   e_stmw  %r0, 0(%r5)
        e_addi  %r5, %r5, 128
        cmplw   %cr0, %r5, %r6
        e_blt   %cr0, fill

        /* The EABI stack pointer is a multiple of 8, with a zero back chain. */
        e_addi  %r1, %r6, -16
        e_li    %r0, 0
        e_stw   %r0, 0(%r1)
        e_bl    main
hang:   e_b     hang
