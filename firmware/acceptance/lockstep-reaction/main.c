/* Purpose: a lockstep mismatch resets the device, and the program then stays in its safe state.
 * Reference: Req: MCU-035, SCN-023, scenarios/lockstep-fault-reaction.yaml, plans/20261231_155226_lockstep-and-fault-injection.md
 * Registers: MPC5744P Reference Manual Rev. 6, Addendum Rev. 2, chapter 3 (FCCU) and Table 2-22
 *
 *   PA5 (J1-6)  toggles once in each round of the loop
 *   PA6 (J1-8)  high in the safe state, which the program enters when NCF[11] or NCF[12] is set
 */
#include <stdint.h>

#define REG32(address) (*(volatile uint32_t *)(address))
#define REG8(address)  (*(volatile uint8_t *)(address))

#define FCCU            0xFBF58000u
#define FCCU_CTRL       REG32(FCCU + 0x00u)
#define FCCU_CTRLK      REG32(FCCU + 0x04u)
#define FCCU_NCFS_CFG0  REG32(FCCU + 0x4Cu)
#define FCCU_NCF_S0     REG32(FCCU + 0x80u)
#define FCCU_NCF_E0     REG32(FCCU + 0x94u)
#define FCCU_NCF_TOE0   REG32(FCCU + 0xA4u)
#define FCCU_TRANS_LOCK REG32(FCCU + 0xF0u)
#define SIUL2_MSCR(n)   REG32(0xFFFC0240u + 4u * (n))
#define SIUL2_GPDO(n)   REG8(0xFFFC1300u + (n))

enum {
    PA5 = 5,
    PA6 = 6,
    LOCKSTEP = 3 << 11, /* NCF[11] and NCF[12] */
    DONE = 3 << 6,      /* CTRL[OPS]: the operation was successful */
};

static void wait_for_fccu(void)
{
    while ((FCCU_CTRL & DONE) != DONE) {
    }
}

/* Each of the two faults gives a short functional reset at once, without the ALARM state. */
static void configure_fccu(void)
{
    FCCU_TRANS_LOCK = 0xBCu;
    FCCU_CTRLK = 0x913756AFu; /* key of OP1, enter CONFIG */
    FCCU_CTRL = 1;
    wait_for_fccu();
    FCCU_NCFS_CFG0 = 5u << 22;
    FCCU_NCF_TOE0 &= ~(uint32_t)LOCKSTEP;
    FCCU_NCF_E0 = LOCKSTEP;
    FCCU_CTRLK = 0x825A132Bu; /* key of OP2, back to NORMAL */
    FCCU_CTRL = 2;
    wait_for_fccu();
}

int main(void)
{
    SIUL2_MSCR(PA5) = 0x02000000u; /* OBE */
    SIUL2_MSCR(PA6) = 0x02000000u;
    FCCU_CTRL = 10; /* OP10, read NCF_S */
    wait_for_fccu();
    if (FCCU_NCF_S0 & LOCKSTEP) {
        SIUL2_GPDO(PA6) = 1;
        for (;;) {
        }
    }
    configure_fccu();
    for (uint8_t level = 1;; level ^= 1) {
        SIUL2_GPDO(PA5) = level;
        for (volatile uint32_t n = 0; n < 100; n++) {
        }
    }
}
