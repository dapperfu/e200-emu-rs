//! Repeatable random values that favor the edges of arithmetic.

/// splitmix64. The seed determines the whole sequence on every host.
#[derive(Clone, Debug)]
pub struct Random(pub u64);

/// Values where carries, signs, saturation and floating-point classes change.
const EDGES: [u32; 26] = [
    0,
    1,
    2,
    0x7FFF_FFFF,
    0x8000_0000,
    0x8000_0001,
    0xFFFF_FFFF,
    0xFFFF_FFFE,
    0x0000_7FFF,
    0x0000_8000,
    0xFFFF_8000,
    0x7FFF_8000,
    0x8000_7FFF,
    0x8000_8000,
    0x0001_0000,
    0x0000_FFFF,
    0x3F80_0000, // 1.0
    0xBF80_0000, // -1.0
    0x7F80_0000, // infinity
    0xFF80_0000,
    0x7FC0_0000, // NaN
    0x7F7F_FFFF, // largest normal
    0x0080_0000, // smallest normal
    0x807F_FFFF, // largest denormal
    0x4F00_0000, // 2^31
    0xCF00_0000,
];

impl Random {
    pub fn bits(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ z >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ z >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ z >> 31
    }
    pub fn word(&mut self) -> u32 {
        (self.bits() >> 32) as u32
    }
    /// A number below `n`, or 0 for `n` = 0.
    pub fn below(&mut self, n: u32) -> u32 {
        ((u64::from(self.word()) * u64::from(n)) >> 32) as u32
    }
    /// True once in `n` calls on average.
    pub fn one_in(&mut self, n: u32) -> bool {
        self.below(n) == 0
    }
    pub fn pick<T: Copy>(&mut self, from: &[T]) -> Option<T> {
        from.get(self.below(from.len() as u32) as usize).copied()
    }
    /// A register value: random, small or an edge.
    pub fn value(&mut self) -> u32 {
        match self.below(4) {
            0 | 1 => self.word(),
            2 => self.below(64),
            _ => self.pick(&EDGES).unwrap_or(0),
        }
    }
}
