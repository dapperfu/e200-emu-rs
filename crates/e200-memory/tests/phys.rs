use e200_memory::{BusErrorKind, Memory, MemoryError, MemoryKind, ResetKind, Width};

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
    f.program(0, &[0xF0]).unwrap();
    f.program(0, &[0x3C]).unwrap();
    assert_eq!(f.read(0, Width::Byte), Ok(0x30));
    f.erase(0, 0x1000).unwrap();
    assert_eq!(f.read(0, Width::Byte), Ok(0xFF));
    assert_eq!(sram(false).erase(0, 8), Err(MemoryError::WrongKind));
}
