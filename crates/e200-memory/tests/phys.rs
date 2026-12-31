use e200_memory::{BusErrorKind, Ecc, Memory, MemoryError, MemoryKind, ResetKind, Width};

fn sram(ecc: bool) -> Memory {
    let kind = MemoryKind::Sram {
        ecc,
        keep_destructive: false,
        keep_functional: true,
    };
    Memory::new(kind, 0x4000_0000, 0x1_0000).unwrap()
}

/// Req: MEM-004. The lowest address holds the most significant byte.
#[test]
fn big_endian_and_page_crossing() {
    let mut m = sram(false);
    m.write(0x4000_0FFC, Width::Double, 0x0102_0304_0506_0708)
        .unwrap();
    assert_eq!(m.read(0x4000_0FFC, Width::Byte), Ok(0x01));
    assert_eq!(m.read(0x4000_0FFF, Width::Half), Ok(0x0405));
    assert_eq!(m.read(0x4000_1000, Width::Word), Ok(0x0506_0708));
    assert_eq!(m.resident_pages(), 2);
}

/// Req: MEM-003, MEM-013.
#[test]
fn ranges_cannot_overflow() {
    let mut m = Memory::new(sram(false).kind(), 0xFFFF_F000, 0x1000).unwrap();
    assert!(m.write(0xFFFF_FFFC, Width::Word, 1).is_ok());
    assert_eq!(
        m.write(0xFFFF_FFFD, Width::Word, 1),
        Err(BusErrorKind::Unmapped)
    );
    assert_eq!(m.read(0, Width::Byte), Err(BusErrorKind::Unmapped));
    assert!(!m.contains(0xFFFF_F000, u32::MAX));
    assert_eq!(m.load(0xFFFF_FFFF, &[1, 2]), Err(MemoryError::OutOfRange));
    for (base, size) in [
        (0xFFFF_F000, 0x1008),
        (0, 0),
        (4, 16),
        (0, 12),
        (0, 0x8000_0000),
    ] {
        assert_eq!(
            Memory::new(MemoryKind::Flash, base, size).unwrap_err(),
            MemoryError::BadRegion
        );
    }
}

/// Req: MEM-012. MPC5744PRM Rev. 6, 30.4.
#[test]
fn uninitialized_ecc_reports_a_data_error() {
    let mut m = sram(true);
    let a = 0x4000_0100;
    assert_eq!(m.read(a, Width::Word), Err(BusErrorKind::DataError));
    // A 32-bit write reads the 64-bit granule first.
    assert_eq!(m.write(a, Width::Word, 5), Err(BusErrorKind::DataError));
    m.write(a, Width::Double, 0).unwrap();
    m.write(a, Width::Word, 5).unwrap();
    assert_eq!(m.read(a, Width::Word), Ok(5));
    // The next granule is still invalid, so an access that spans both fails.
    assert_eq!(m.read(a + 6, Width::Word), Err(BusErrorKind::DataError));
    assert_eq!(m.peek(a + 8, Width::Word), Some(0));
}

/// Req: MEM-010.
#[test]
fn retention_depends_on_the_reset() {
    let mut m = sram(true);
    m.write(0x4000_0000, Width::Double, 7).unwrap();
    m.reset(ResetKind::Functional);
    assert_eq!(m.read(0x4000_0000, Width::Double), Ok(7));
    m.reset(ResetKind::Destructive);
    assert_eq!(
        m.read(0x4000_0000, Width::Double),
        Err(BusErrorKind::DataError)
    );

    let mut f = Memory::new(MemoryKind::Flash, 0x0100_0000, 0x1000).unwrap();
    f.load(0x0100_0000, &[0x12]).unwrap();
    f.reset(ResetKind::PowerOn);
    assert_eq!(f.read(0x0100_0000, Width::Half), Ok(0x12FF));
}

/// Verifies MEM-011.
#[test]
fn flash_programs_zeros_and_erases_ones() {
    let mut f = Memory::new(MemoryKind::Flash, 0, 0x1000).unwrap();
    assert_eq!(f.write(0, Width::Word, 0), Err(BusErrorKind::Denied));
    assert_eq!(f.program(8, 0xF0), Ok(true));
    assert_eq!(f.read(8, Width::Double), Ok(0xF0));
    assert_eq!(f.program(4, 0), Err(MemoryError::OutOfRange));
    assert_eq!(f.program(0x1000, 0), Err(MemoryError::OutOfRange));
    assert_eq!(sram(false).program(0, 0), Err(MemoryError::WrongKind));
    f.erase(0, 0x1000).unwrap();
    assert_eq!(f.read(8, Width::Double), Ok(u64::MAX));
    assert_eq!(sram(false).erase(0, 8), Err(MemoryError::WrongKind));
}

/// Verifies MEM-012. MPC5744PRM Rev. 6, 7.12.2 and 30.5.1.1.
#[test]
fn faulty_cells_of_sram() {
    let mut m = sram(true);
    let a = 0x4000_0100;
    m.write(a, Width::Double, 0x1122_3344_5566_7788).unwrap();
    m.write(a + 8, Width::Double, 0).unwrap();
    // One wrong bit: every read gives good data and leaves the cell as it is.
    m.upset(a + 5, false).unwrap();
    for _ in 0..2 {
        assert_eq!(m.read(a, Width::Word), Ok(0x1122_3344));
        assert_eq!(m.ecc(a, Width::Word), Ecc::Corrected);
    }
    assert!(m.is_upset(a + 7, Width::Byte) && !m.is_upset(a + 8, Width::Byte));
    assert!(m.is_upset(a + 6, Width::Word), "spans both doublewords");
    // A partial write reads, corrects and writes the doubleword back.
    m.write(a, Width::Byte, 0xAA).unwrap();
    assert_eq!(m.ecc(a, Width::Double), Ecc::Clean);
    assert_eq!(m.read(a, Width::Double), Ok(0xAA22_3344_5566_7788));
    // Two wrong bits: no data, no partial write, and a full write repairs it.
    m.upset(a, true).unwrap();
    assert_eq!(m.read(a + 4, Width::Half), Err(BusErrorKind::DataError));
    assert_eq!(m.write(a, Width::Word, 0), Err(BusErrorKind::DataError));
    assert_eq!(m.peek(a, Width::Double), Some(0xAA22_3344_5566_7788));
    m.write(a, Width::Double, 9).unwrap();
    assert_eq!(m.read(a, Width::Double), Ok(9));
    // Writing the data that is there already repairs the cells as well, and counts as a change.
    assert_eq!(m.replace(a, Width::Double, 9), Ok(false));
    for double in [false, true] {
        m.upset(a, double).unwrap();
        assert_eq!(m.replace(a, Width::Double, 9), Ok(true));
        assert_eq!(m.ecc(a, Width::Double), Ecc::Clean);
    }
    m.upset(a, false).unwrap();
    assert_eq!(m.replace(a + 7, Width::Byte, 9), Ok(true));
    assert_eq!(m.ecc(a, Width::Double), Ecc::Clean);
    // Lost contents take the fault with them, and count as uncorrectable themselves.
    m.upset(a, false).unwrap();
    m.reset(ResetKind::Functional);
    assert_eq!(m.ecc(a, Width::Word), Ecc::Corrected);
    m.reset(ResetKind::PowerOn);
    assert_eq!(m.ecc(a, Width::Word), Ecc::Uncorrectable);
    m.write(a, Width::Double, 1).unwrap();
    assert_eq!(m.ecc(a, Width::Word), Ecc::Clean);
    assert_eq!(m.upset(0, false), Err(MemoryError::OutOfRange));
    assert_eq!(
        sram(false).upset(0x4000_0000, false),
        Err(MemoryError::WrongKind)
    );
}

/// Verifies MEM-012, MEM-011.
#[test]
fn faulty_cells_of_flash_stay_until_an_erase() {
    let mut f = Memory::new(MemoryKind::Flash, 0, 0x1000).unwrap();
    f.load(0, &[1, 2, 3, 4]).unwrap();
    f.upset(0, true).unwrap();
    f.upset(8, false).unwrap();
    f.reset(ResetKind::PowerOn);
    f.program(0, 0).unwrap();
    assert_eq!(f.read(0, Width::Word), Err(BusErrorKind::DataError));
    assert_eq!(f.read(8, Width::Word), Ok(0xFFFF_FFFF));
    assert_eq!(f.ecc(8, Width::Word), Ecc::Corrected);
    f.erase(0, 0x1000).unwrap();
    assert_eq!(f.read(0, Width::Word), Ok(0xFFFF_FFFF));
    assert!(!f.is_upset(8, Width::Word));
}

/// Verifies MEM-011, MEM-012. MPC5744PRM Rev. 6, 32.4.1.2, with the check bits of Table 30-1. The
/// first two pairs are those of the NXP example FLASH_ECC_Error_Injection, whose author states two
/// and one wrong bits.
#[test]
fn programming_twice_merges_the_check_bits() {
    let mut f = Memory::new(MemoryKind::Flash, 0, 0x1000).unwrap();
    // Check bits 0xF1 & 0x83 = 0x81. The code of the merged data is 0x75, syndrome 0xF4.
    assert_eq!(f.program(0, 0x0045_0000_0000_0000), Ok(true));
    assert_eq!(f.program(0, 0x0058_0000_0000_0000), Ok(false));
    assert_eq!(f.ecc(0, Width::Word), Ecc::Uncorrectable);
    assert_eq!(f.read(0, Width::Word), Err(BusErrorKind::DataError));
    // 0xFF & 0x3E = 0x3E. The syndrome 0xC1 is the column of data bit 0, which reads as one.
    assert_eq!(f.program(8, 0xFFFF_FFFF_0000_0000), Ok(true));
    assert_eq!(f.program(8, 0xFFFF_FFFF_0000_0001), Ok(false));
    assert_eq!(f.ecc(8, Width::Word), Ecc::Corrected);
    assert_eq!(f.read(8, Width::Double), Ok(0xFFFF_FFFF_0000_0001));
    // The cell itself is zero: programming the first value again finds the check bits too low.
    assert_eq!(f.program(8, 0xFFFF_FFFF_0000_0000), Ok(false));
    assert_eq!(f.read(8, Width::Double), Ok(0xFFFF_FFFF_0000_0001));
    // The same value twice changes nothing.
    assert_eq!(f.program(16, 0x55), Ok(true));
    assert_eq!(f.program(16, 0x55), Ok(true));
    assert_eq!(f.ecc(16, Width::Double), Ecc::Clean);
    f.reset(ResetKind::PowerOn);
    assert_eq!(f.ecc(0, Width::Double), Ecc::Uncorrectable);
    f.erase(0, 8).unwrap();
    assert_eq!(f.ecc(0, Width::Double), Ecc::Clean);
    assert_eq!(f.ecc(8, Width::Double), Ecc::Corrected);
}
