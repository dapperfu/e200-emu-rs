/* Purpose: FlexPWM_0 A0 makes 1 kHz with 40 % duty on PA11, and FAULT0 on PA9 stops it.
 * Reference: Req: SCN-015, scenarios/pwm-fault-shutdown.yaml
 * Registers: MPC5744P Reference Manual Rev. 6 (06/2016), the section is given at each step.
 *
 * The hardware does the shutdown. After the start the CPU does nothing, so a fault can only be
 * handled by the fault logic of the FlexPWM. Clearing is manual and this program never clears a
 * fault, so the output stays off until a reset.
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

#define FLEXPWM_0      0xFBC00000u
#define SUB0_INIT      REG16(FLEXPWM_0 + 0x02u)
#define SUB0_CTRL2     REG16(FLEXPWM_0 + 0x04u)
#define SUB0_CTRL1     REG16(FLEXPWM_0 + 0x06u)
#define SUB0_VAL1      REG16(FLEXPWM_0 + 0x0Au)
#define SUB0_VAL2      REG16(FLEXPWM_0 + 0x0Cu)
#define SUB0_VAL3      REG16(FLEXPWM_0 + 0x0Eu)
#define SUB0_OCTRL     REG16(FLEXPWM_0 + 0x18u)
#define SUB0_DISMAP    REG16(FLEXPWM_0 + 0x22u)
#define OUTEN          REG16(FLEXPWM_0 + 0x140u)
#define MCTRL          REG16(FLEXPWM_0 + 0x148u)
#define FCTRL          REG16(FLEXPWM_0 + 0x14Cu)
#define FSTS           REG16(FLEXPWM_0 + 0x14Eu)
#define FFILT          REG16(FLEXPWM_0 + 0x150u)

enum {
    PA9 = 9,
    PA11 = 11,
    IMCR_FAULT0 = 83,
    PWM_CLOCK_HZ = 16000000, /* IRCOSC, not divided */
    PERIOD = PWM_CLOCK_HZ / 1000,
    ON_TIME = PERIOD * 40 / 100,
};

/* 27.3.13, 27.3.15: motor control clock = IRCOSC / 1. 59.3.25, 59.3.57: FlexPWM_0 runs in DRUN. */
static void start_clocks(void)
{
    MC_CGM_AC0_SC = 0;
    MC_CGM_AC0_DC0 = 0x80000000u;
    MC_ME_RUN_PC1 = 0x00000008u;
    MC_ME_PCTL255 = 1;
    MC_ME_MCTL = 0x30005AF0u; /* 59.3.2: enter DRUN again, so that the new clock gate acts */
    MC_ME_MCTL = 0x3000A50Fu;
    while (MC_ME_GS & 0x08000000u) { /* 59.3.1: S_MTRANS */
    }
}

/* 16.2.11, 16.2.12 and the pin table. A broken fault wire must stop the PWM: pull-down. */
static void connect_fault_pin(void)
{
    SIUL2_MSCR(PA9) = 0x000D0000u; /* IBE, HYS, pull enable, pull-down */
    SIUL2_IMCR(IMCR_FAULT0) = 1;   /* PA9 */
}

static void configure_pwm(void)
{
    SUB0_CTRL2 = 0x2000u;         /* 40.3.3: independent outputs, own sync, peripheral clock */
    SUB0_CTRL1 = 0x0400u;         /* 40.3.4: reload every full cycle, no prescaler */
    SUB0_INIT = 0;                /* 40.4.1.2: edge aligned, on at INIT */
    SUB0_VAL1 = PERIOD - 1;       /* 40.3.6: last count of a cycle */
    SUB0_VAL2 = 0;                /* 40.3.7: on */
    SUB0_VAL3 = ON_TIME;          /* 40.3.8: off */
    SUB0_OCTRL = 0;               /* 40.3.11: active high, low during a fault */
    SUB0_DISMAP = 0xF001u;        /* 40.3.16: FAULT0 stops A0, reserved bits read as 1 */
    FFILT = 0;                    /* 40.3.32: no filter */
    FCTRL = 0x0010u;              /* 40.3.30: active low, manual clearing, safe mode, no interrupt */
}

int main(void)
{
    start_clocks();
    connect_fault_pin();
    configure_pwm();

    /* 40.4.2.11: a fault is latched before the start too. Wait for the healthy level first. */
    while (FSTS & 0x0100u) { /* FFPIN0 */
    }
    FSTS = 0x0011u; /* FFULL0, clear FFLAG0 */

    (void)MCTRL; /* 40.3.29: LDOK is read as 0 before it is set */
    MCTRL = 0x0001u;
    OUTEN = 0x0100u;                 /* 40.3.25: A0 */
    SIUL2_MSCR(PA11) = 0x02000002u;  /* OBE, FlexPWM_0 A0. Off in SAFE mode, because SMC = 0 */
    MCTRL = 0x0100u;                 /* 40.4.3.5: run after LDOK */

    for (;;) {
    }
}
