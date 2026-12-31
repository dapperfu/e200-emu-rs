/* Purpose: a control loop. FlexPWM_0 A0 on PA11 drives a plant, CTU_0 triggers ADC_0 at a fixed
 * point of each PWM cycle, and the CPU sets the next duty cycle from the result.
 * Reference: Req: ACC-010, docs/acceptance.html
 * Registers: MPC5744P Reference Manual Rev. 6 (06/2016), the section is given at each step.
 *
 * All clocks are 16 MHz, so 1 count is 62.5 ns.
 *   PA11 (J1-1)  FlexPWM_0 A0, 10 kHz, active high from the start of a cycle
 *   PB7  (J4-11) ADC_0 channel 0
 *   PC14 (J2-4)  CTU_0 external trigger. It changes at each trigger of the ADC
 *   PA5  (J1-6)  changes when the CPU has set the new duty cycle
 *
 * The controller is proportional: on time = ON_NOMINAL + (SETPOINT - code) counts, limited.
 */
#include <stdint.h>

#define REG32(address) (*(volatile uint32_t *)(address))
#define REG16(address) (*(volatile uint16_t *)(address))
#define REG8(address)  (*(volatile uint8_t *)(address))

#define MC_CGM_AC0_SC  REG32(0xFFFB0800u)
#define MC_CGM_AC0_DC0 REG32(0xFFFB0808u)
#define MC_CGM_AC0_DC2 REG32(0xFFFB0810u)
#define MC_ME_GS       REG32(0xFFFB8000u)
#define MC_ME_MCTL     REG32(0xFFFB8004u)
#define MC_ME_RUN_PC1  REG32(0xFFFB8084u)
#define MC_ME_PCTL(n)  REG8(0xFFFB80C0u + (n))
#define SIUL2_MSCR(n)  REG32(0xFFFC0240u + 4u * (n))
#define SIUL2_GPDO(n)  REG8(0xFFFC1300u + (n))

#define FLEXPWM_0      0xFBC00000u
#define SUB0_INIT      REG16(FLEXPWM_0 + 0x02u)
#define SUB0_CTRL2     REG16(FLEXPWM_0 + 0x04u)
#define SUB0_CTRL1     REG16(FLEXPWM_0 + 0x06u)
#define SUB0_VAL1      REG16(FLEXPWM_0 + 0x0Au)
#define SUB0_VAL2      REG16(FLEXPWM_0 + 0x0Cu)
#define SUB0_VAL3      REG16(FLEXPWM_0 + 0x0Eu)
#define SUB0_DISMAP    REG16(FLEXPWM_0 + 0x22u)
#define OUTEN          REG16(FLEXPWM_0 + 0x140u)
#define MCTRL          REG16(FLEXPWM_0 + 0x148u)

#define CTU_0          0xFBC10000u
#define CTU_TGSISR     REG32(CTU_0 + 0x00u)
#define CTU_TGSCR      REG16(CTU_0 + 0x04u)
#define CTU_T0CR       REG16(CTU_0 + 0x06u)
#define CTU_TGSCCR     REG16(CTU_0 + 0x16u)
#define CTU_TGSCRR     REG16(CTU_0 + 0x18u)
#define CTU_CLCR1      REG32(CTU_0 + 0x1Cu)
#define CTU_THCR1      REG32(CTU_0 + 0x24u)
#define CTU_CLR(n)     REG16(CTU_0 + 0x2Cu + 2u * ((n) - 1u))
#define CTU_FST        REG32(CTU_0 + 0x7Cu)
#define CTU_FR0        REG32(CTU_0 + 0x80u)
#define CTU_CR         REG16(CTU_0 + 0xC8u)

#define ADC_0          0xFBE00000u
#define ADC_MCR        REG32(ADC_0 + 0x000u)
#define ADC_CTR0       REG32(ADC_0 + 0x094u)
#define ADC_CALBISTREG REG32(ADC_0 + 0x3A0u)

enum {
    PA5 = 5,
    PA11 = 11,
    PB7 = 23,
    PC14 = 46,
    PCTL_ADC_0 = 237,
    PCTL_CTU_0 = 251,
    PCTL_FLEXPWM_0 = 255,
    PERIOD = 1600,        /* 100 us */
    TRIGGER = 400,        /* 25 us after the start of the cycle */
    SAMPLE_CYCLES = 20,
    SETPOINT = 2048,      /* half of the reference voltage */
    ON_NOMINAL = 800,
    ON_MIN = 80,
    ON_MAX = 1520,
};

/* 27.3.13, 27.3.15, 27.3.17: IRCOSC / 1 for the motor control and the ADC clock, which must be
 * equal or 2 to 1 (Addendum Rev. 2, 2.21.4). 59.3.25: the three modules run in DRUN. */
static void start_clocks(void)
{
    MC_CGM_AC0_SC = 0;
    MC_CGM_AC0_DC0 = 0x80000000u;
    MC_CGM_AC0_DC2 = 0x80000000u;
    MC_ME_RUN_PC1 = 0x00000008u;
    MC_ME_PCTL(PCTL_ADC_0) = 1;
    MC_ME_PCTL(PCTL_CTU_0) = 1;
    MC_ME_PCTL(PCTL_FLEXPWM_0) = 1;
    MC_ME_MCTL = 0x30005AF0u; /* 59.3.2: enter DRUN again, so that the new clock gates act */
    MC_ME_MCTL = 0x3000A50Fu;
    while (MC_ME_GS & 0x08000000u) { /* 59.3.1: S_MTRANS */
    }
}

/* 36.5.10.1. The clock of 16 MHz is below the limit of 40 MHz, so it needs no division. */
static int start_adc(void)
{
    ADC_MCR = 0x00000101u; /* 36.4.1: power-down, ADCLKSEL = 1 */
    ADC_MCR = 0x00000100u;
    ADC_CALBISTREG = 0xC03706F1u; /* 36.4.41: reset value and TEST_EN */
    while (ADC_CALBISTREG & 0x8000u) { /* C_T_BUSY */
    }
    if (ADC_CALBISTREG & 0x0008u) { /* TEST_FAIL */
        return 0;
    }
    ADC_CTR0 = SAMPLE_CYCLES;
    ADC_MCR = 0x00020100u; /* CTUEN */
    return 1;
}

/* 41.5: each master reload of the PWM starts the counter, and trigger 0 comes TRIGGER counts later.
 * The first reload of the PWM loads the double-buffered registers (41.6.10). */
static void configure_ctu(void)
{
    CTU_TGSISR = 0x00000001u; /* input 0, the master reload of FlexPWM_0 (table 7-26) */
    CTU_TGSCR = 0x0100u;      /* triggered mode, no prescaler, external trigger toggles */
    CTU_TGSCRR = 0;
    CTU_TGSCCR = PERIOD / 2;  /* the counter stops after the trigger */
    CTU_T0CR = TRIGGER;
    CTU_CLCR1 = 0;            /* trigger 0 starts at command 1 */
    CTU_CLR(1) = 0x0000u;     /* 41.5.10: ADC port A, channel 0, FIFO 0 */
    CTU_CLR(2) = 0x4000u;     /* LC: the list ends before this command */
    CTU_THCR1 = 0x00000061u;  /* trigger 0: enabled, external trigger and ADC command */
    CTU_CR = 0x0003u;         /* GRE, TGSISR_RE */
}

static void configure_pwm(void)
{
    SUB0_CTRL2 = 0x2000u;   /* 40.3.3: independent outputs, own sync, peripheral clock */
    SUB0_CTRL1 = 0x0400u;   /* 40.3.4: reload every full cycle, no prescaler */
    SUB0_INIT = 0;          /* 40.4.1.2: edge aligned, on at INIT */
    SUB0_VAL1 = PERIOD - 1; /* 40.3.6: last count of a cycle */
    SUB0_VAL2 = 0;          /* 40.3.7: on */
    SUB0_VAL3 = ON_NOMINAL; /* 40.3.8: off */
    SUB0_DISMAP = 0xF000u;  /* 40.3.16: no fault input is used */
}

int main(void)
{
    uint8_t done = 0;

    start_clocks();
    SIUL2_MSCR(PB7) = 0x00400000u; /* 16.2.11: APC, the pad is an analog input */
    if (!start_adc()) {
        for (;;) { /* No PWM without a calibrated ADC. */
        }
    }
    configure_ctu();
    configure_pwm();
    SIUL2_GPDO(PA5) = 0;
    SIUL2_MSCR(PA5) = 0x02000000u;  /* OBE, GPIO */
    SIUL2_MSCR(PC14) = 0x02000002u; /* OBE, CTU_0 EXT_TGR */
    SIUL2_MSCR(PA11) = 0x02000002u; /* OBE, FlexPWM_0 A0 */

    (void)MCTRL; /* 40.3.29: LDOK is read as 0 before it is set */
    MCTRL = 0x0001u;
    OUTEN = 0x0100u; /* 40.3.25: A0 */
    MCTRL = 0x0100u; /* 40.4.3.5: run after LDOK */

    for (;;) {
        int32_t on;

        while (CTU_FST & 0x00000002u) { /* 41.5.16: EMP0 */
        }
        on = ON_NOMINAL + SETPOINT - (int32_t)(CTU_FR0 & 0x0FFFu);
        if (on < ON_MIN) {
            on = ON_MIN;
        } else if (on > ON_MAX) {
            on = ON_MAX;
        }
        /* 40.4.3.1: the last reload has cleared LDOK, so the buffer is free. The new value acts
         * from the next cycle on. */
        (void)MCTRL;
        SUB0_VAL3 = (uint16_t)on;
        MCTRL = 0x0101u;
        done ^= 1u;
        SIUL2_GPDO(PA5) = done;
    }
}
