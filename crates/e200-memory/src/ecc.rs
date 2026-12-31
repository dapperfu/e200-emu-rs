//! The code that protects a doubleword of flash with eight check bits.
//!
//! Sources: MPC5744PRM Rev. 6, 30.5.1, Table 30-1 and 31.5.9.1.1; MPC5748GRM Rev. 7.1, Table 72-2
//! and 74.6.1.2.4
use crate::Ecc;

/// Column of each data bit in the H matrix, from the least significant bit of the doubleword up.
/// Bit 7 of a column belongs to check bit 7.
const COLUMNS: [u8; 64] = [
    0xC1, 0x43, 0x9E, 0x83, 0x15, 0x4C, 0x4A, 0x8C, 0x31, 0x1C, 0xA2, 0xE0, 0x51, 0x2C, 0xC2, 0xD0,
    0x19, 0x1A, 0x26, 0xEA, 0x29, 0x94, 0x16, 0x64, 0x37, 0xA4, 0x0D, 0xC4, 0x75, 0x38, 0x4F, 0x58,
    0x46, 0x91, 0x86, 0x61, 0x49, 0x98, 0x89, 0x68, 0x32, 0x34, 0x07, 0xC8, 0x92, 0xA8, 0xA7, 0x54,
    0xA1, 0xD9, 0x25, 0xF8, 0x0E, 0x0B, 0x8A, 0x2A, 0x52, 0x45, 0x13, 0x85, 0x62, 0x70, 0x23, 0xB0,
];

/// Purpose: Give the check bits that the flash stores with a doubleword.
/// Rationale: The flash stores them inverted and without the address, so that an erased
/// doubleword is a valid code word.
/// Reference: MPC5744PRM Rev. 6, 31.5.9.1.1
/// Reference: Req: MEM-012, plans/20261230_215228_e200-sim-parallel-build.md
pub fn flash_check(data: u64) -> u8 {
    let ones = COLUMNS
        .iter()
        .enumerate()
        .filter(|(i, _)| data >> i & 1 != 0);
    ones.fold(0xFF, |check, (_, column)| check ^ column)
}

/// Purpose: Decode a doubleword and its check bits as read from the cells.
/// Returns the data after a correction, and what was wrong.
/// Reference: MPC5744PRM Rev. 6, 30.5.1
/// Reference: Req: MEM-012, plans/20261230_215228_e200-sim-parallel-build.md
pub fn flash_decode(data: u64, check: u8) -> (u64, Ecc) {
    let syndrome = check ^ flash_check(data);
    match syndrome.count_ones() {
        0 => (data, Ecc::Clean),
        // A check bit is wrong.
        1 => (data, Ecc::Corrected),
        _ => match COLUMNS.iter().position(|c| *c == syndrome) {
            Some(i) => (data ^ 1 << i, Ecc::Corrected),
            None => (data, Ecc::Uncorrectable),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verifies MEM-012. The data and check bits of the example in MPC5744PRM Rev. 6,
    /// 31.5.9.1.1, and the erased state.
    #[test]
    fn codes_of_the_manual() {
        assert_eq!(flash_check(0xBABE_FACE_DEAD_BEEF), 0xD8);
        assert_eq!(flash_check(u64::MAX), 0xFF);
    }

    /// Verifies MEM-012. Every single error is corrected and every double error is found, as a
    /// code with distinct columns of odd weight must do.
    #[test]
    fn one_error_is_corrected_and_two_are_found() {
        let data = 0x0123_4567_89AB_CDEF;
        let flip = |i: u32| match i {
            0..64 => (1u64 << i, 0),
            _ => (0, 1u8 << (i - 64)),
        };
        let good = flash_check(data);
        for i in 0..72 {
            let (d, c) = flip(i);
            assert_eq!(flash_decode(data ^ d, good ^ c), (data, Ecc::Corrected));
            for j in 0..i {
                let (e, f) = flip(j);
                let found = flash_decode(data ^ d ^ e, good ^ c ^ f).1;
                assert_eq!(found, Ecc::Uncorrectable, "{i} {j}");
            }
        }
    }
}
