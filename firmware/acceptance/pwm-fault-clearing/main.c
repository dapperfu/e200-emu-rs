/* Purpose: the ways out of a fault of FlexPWM_0, with the fault filter on.
 * Reference: Req: SCN-015, scenarios/pwm-fault-clearing.yaml
 * Registers: MPC5744P Reference Manual Rev. 6 (06/2016), the section is given at each step.
 *
 * Both outputs have 1 kHz with 40 % duty from one 16 MHz clock.
 *   PA11 (J1-1)  A0. FAULT0 stops it and is cleared automatically
 *   PA9  (J6-17) FAULT0, active low
 *   PC7  (J2-9)  A1. FAULT1 stops it and is cleared by the CPU, in safe mode
 *   PG9  (J6-11) FAULT1, active low
 *   PA12 (J6-19) a rising edge makes the CPU clear both fault flags
 *   PA5  (J1-6), PA6 (J1-8)  copies of the fault flags 0 and 1
 */
#include <stdint.h>

#define REG32(address) (*(volatile uint32_t *)(address))
#define REG16(address) (*(volatile uint16_t *)(address))
#define REG8(address)  (*(volatile uint8_t *)(address))

#define MC_CGM_AC0_SC  REG32(0xFFFB0800u)
#define MC_CGM_AC0_DC0 REG32(0xFFFB0808u)
#define MC_ME_GS       REG32(0xFFFB8000u)
#define MC_ME_MCTL     REG32(0xFFFB8004u)
#define MC_ME_RUN_PC1  REG32(0xFFFB8084u)
#define MC_ME_PCTL255  REG8(0xFFFB81BFu)
#define SIUL2_MSCR(n)  REG32(0xFFFC0240u + 4u * (n))
#define SIUL2_IMCR(n)  REG32(0xFFFC0A40u + 4u * (n))
#define SIUL2_GPDO(n)  REG8(0xFFFC1300u + (n))
#define SIUL2_GPDI(n)  REG8(0xFFFC1500u + (n))

#define FLEXPWM_0      0xFBC00000u
#define SUB(n, offset) REG16(FLEXPWM_0 + 0x50u * (n) + (offset))
#define OUTEN          REG16(FLEXPWM_0 + 0x140u)
#define MCTRL          REG16(FLEXPWM_0 + 0x148u)
#define FCTRL          REG16(FLEXPWM_0 + 0x14Cu)
#define FSTS           REG16(FLEXPWM_0 + 0x14Eu)
#define FFILT          REG16(FLEXPWM_0 + 0x150u)

enum {
    PA5 = 5,
    PA6 = 6,
    PA9 = 9,
    PA11 = 11,
    PA12 = 12,
    PC7 = 39,
    PG9 = 105,
    IMCR_FAULT0 = 83,
    IMCR_FAULT1 = 84,
    PERIOD = 16000,
    ON_TIME = 6400,
    HALF = 3200, /* the half cycle is in the middle of a pulse, so a restart there would show */
};

/* As in pwm-fault/main.c. */
static void start_clocks(void)
{
    MC_CGM_AC0_SC = 0;
    MC_CGM_AC0_DC0 = 0x80000000u;
    MC_ME_RUN_PC1 = 0x00000008u;
    MC_ME_PCTL255 = 1;
    MC_ME_MCTL = 0x30005AF0u;
    MC_ME_MCTL = 0x3000A50Fu;
    while (MC_ME_GS & 0x08000000u) {
    }
}

/* 16.2.11, 16.2.12 and the pin table */
static void connect_inputs(void)
{
    SIUL2_MSCR(PA9) = 0x000D0000u;  /* IBE, HYS, pull enable, pull-down */
    SIUL2_IMCR(IMCR_FAULT0) = 1;    /* PA9 */
    SIUL2_MSCR(PG9) = 0x000D0000u;
    SIUL2_IMCR(IMCR_FAULT1) = 3;    /* PG9 */
    SIUL2_MSCR(PA12) = 0x000D0000u;
}

static void configure_submodule(unsigned n)
{
    SUB(n, 0x04u) = 0x2000u;                     /* CTRL2: independent, own sync */
    SUB(n, 0x06u) = 0x0400u;                     /* CTRL1: reload every full cycle */
    SUB(n, 0x02u) = 0;                           /* INIT */
    SUB(n, 0x08u) = HALF;                        /* VAL0: half cycle */
    SUB(n, 0x0Au) = PERIOD - 1;                  /* VAL1 */
    SUB(n, 0x0Cu) = 0;                           /* VAL2: on */
    SUB(n, 0x0Eu) = ON_TIME;                     /* VAL3: off */
    SUB(n, 0x18u) = 0;                           /* OCTRL: active high, low during a fault */
    SUB(n, 0x22u) = (uint16_t)(0xF000u | 1u << n); /* DISMAP: FAULTn stops An */
}

int main(void)
{
    uint8_t before = 0;

    start_clocks();
    connect_inputs();
    configure_submodule(0);
    configure_submodule(1);
    FFILT = 0x04C8u; /* 40.3.32: 7 equal samples, one every 200 clocks (12.5 us) */
    FCTRL = 0x0120u; /* 40.3.30: active low, FAULT0 automatic, FAULT1 manual in safe mode */

    while (FSTS & 0x0300u) { /* FFPIN0, FFPIN1: wait for the healthy level */
    }
    FSTS = 0x0033u; /* 40.3.31: restart only at a full cycle, clear both flags */

    SIUL2_GPDO(PA5) = 0;
    SIUL2_GPDO(PA6) = 0;
    SIUL2_MSCR(PA5) = 0x02000000u;
    SIUL2_MSCR(PA6) = 0x02000000u;

    (void)MCTRL; /* 40.3.29: LDOK is read as 0 before it is set */
    MCTRL = 0x0003u;
    OUTEN = 0x0300u;                /* 40.3.25: A0, A1 */
    SIUL2_MSCR(PA11) = 0x02000002u; /* FlexPWM_0 A0 */
    SIUL2_MSCR(PC7) = 0x02000002u;  /* FlexPWM_0 A1 */
    MCTRL = 0x0300u;                /* 40.4.3.5: run after LDOK */

    for (;;) {
        uint16_t flags = FSTS;
        uint8_t request = SIUL2_GPDI(PA12) & 1u;

        SIUL2_GPDO(PA5) = flags & 1u;
        SIUL2_GPDO(PA6) = (flags >> 1) & 1u;
        if (request && !before) {
            FSTS = 0x0033u;
        }
        before = request;
    }
}
