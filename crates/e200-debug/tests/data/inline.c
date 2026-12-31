/* Source of inline.elf, a VLE program whose functions are inlined two levels deep.
 * clang --target=powerpc-unknown-eabi -mcpu=e200z4251n3 -mvle -O2 -g -fdebug-compilation-dir=/src -c inline.c
 * powerpc-eabivle-ld -z max-page-size=4 -Ttext=0x1000000 -o inline.elf inline.o
 */
volatile int x;

static inline __attribute__((always_inline)) int square(int a)
{
    x = a;
    return a * a;
}

static inline __attribute__((always_inline)) int squares(int a)
{
    x = 1;
    return square(a) + square(a + 1);
}

int work(int a)
{
    return squares(a) + 3;
}

void _start(void)
{
    for (;;)
        work(x);
}
