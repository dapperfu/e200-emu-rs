use Permission::{Execute, Read, Write};
use e200_memory::{
    Mas, Mpu, MpuAccess, PageSizes, Permission, Tlb, TlbFault, Translation, mpu0csr0,
};

/// Writes a TLB1 entry. `size` is the 5-bit code, `perm` is UX SX UW SW UR SR.
fn put(t: &mut Tlb, i: u32, ea: u32, ra: u32, size: u32, tid: u32, perm: u32) {
    let mas = Mas {
        mas0: 1 << 28 | i << 16,
        mas1: 1 << 31 | tid << 16 | size << 7,
        mas2: ea,
        mas3: ra | perm,
        ..Default::default()
    };
    t.write(&mas).unwrap();
}

/// Req: MEM-005. e200z4RM Rev. 0, 10.2.
#[test]
fn tlb_translates_and_checks_permission() {
    let mut t = Tlb::new(16, PageSizes::PowersOfTwo);
    // 64 KB is 2^6 KB. Supervisor read and write only.
    put(&mut t, 3, 0x4000_0000, 0x5000_0000, 6, 0, 0b000101);
    let hit = |allowed| {
        Ok(Translation {
            real: 0x5000_1234,
            write_through: false,
            cache_inhibited: false,
            guarded: false,
            little_endian: false,
            vle: false,
            allowed,
        })
    };
    let ea = 0x4000_1234;
    assert_eq!(t.translate(ea, false, 9, false, Read), hit(true));
    assert_eq!(t.translate(ea, false, 9, false, Write), hit(true));
    assert_eq!(t.translate(ea, false, 9, false, Execute), hit(false));
    assert_eq!(t.translate(ea, false, 9, true, Read), hit(false));
    assert_eq!(
        t.translate(0x4001_0000, false, 9, false, Read),
        Err(TlbFault::Miss)
    );
    // The entry is in address space 0.
    assert_eq!(t.translate(ea, true, 9, false, Read), Err(TlbFault::Miss));
}

/// Verifies MEM-005.
#[test]
fn tid_selects_the_process_and_overlap_is_reported() {
    let mut t = Tlb::new(16, PageSizes::PowersOfTwo);
    put(&mut t, 0, 0, 0x1000_0000, 22, 5, 1);
    assert_eq!(
        t.translate(0xFFFF_FFFF, false, 5, false, Read)
            .map(|x| x.real),
        Ok(0xFFFF_FFFF)
    );
    assert_eq!(t.translate(0, false, 6, false, Read), Err(TlbFault::Miss));
    put(&mut t, 1, 0, 0, 2, 0, 1);
    assert!(matches!(
        t.translate(0, false, 5, false, Read),
        Err(TlbFault::Undefined(_))
    ));
}

/// e200z4RM Rev. 0, table 10-15.
/// Verifies MEM-005.
#[test]
fn miss_and_search_load_the_mas_registers() {
    let mut t = Tlb::new(16, PageSizes::PowersOfTwo);
    put(&mut t, 7, 0x2000_0000, 0x3000_0000, 2, 0, 0x3F);
    // NV 4; defaults: TLB1, TID from PID0, 4 KB, W set.
    let mut m = Mas {
        mas0: 4,
        mas4: 1 << 28 | 2 << 7 | 1 << 4,
        ..Default::default()
    };
    t.record_miss(&mut m, 0x1234_5678, true, 0x21);
    assert_eq!(m.mas0, 0x1004_0004);
    assert_eq!(m.mas1, 1 << 31 | 0x21 << 16 | 1 << 12 | 2 << 7);
    assert_eq!(m.mas2, 0x1234_5400 | 1 << 4);
    assert_eq!((m.mas3, m.mas6), (0, 0x21 << 16 | 1));

    m.mas6 = 0;
    t.search(&mut m, 0x2000_0ABC).unwrap();
    assert_eq!(m.mas0, 0x1007_0004);
    assert_eq!(m.mas1 >> 31, 1);
    assert_eq!(m.mas3, 0x3000_003F);
    t.search(&mut m, 0x7000_0000).unwrap();
    assert_eq!(m.mas1 >> 31, 0);
    assert_eq!(m.mas0, 0x1004_0004);
}

/// Verifies MEM-005.
#[test]
fn invalidation_spares_protected_entries() {
    let mut t = Tlb::new(8, PageSizes::PowersOfFour { max: 11 });
    t.reset(0x0000_0010, false);
    put(&mut t, 1, 0x1000_0000, 0, 2, 0, 0x3F);
    put(&mut t, 2, 0x2000_0000, 0, 2, 0, 0x3F);
    let mapped = |t: &Tlb, ea| t.translate(ea, false, 0, false, Read).is_ok();
    t.invalidate(0x1000_0000 | 8).unwrap();
    assert!(!mapped(&t, 0x1000_0000) && mapped(&t, 0x2000_0000));
    t.invalidate(8 | 4).unwrap();
    assert!(!mapped(&t, 0x2000_0000) && mapped(&t, 0));
    t.flash_invalidate();
    assert!(mapped(&t, 0));
}

/// e200z1CORERM Rev. 0, table 6-1: SIZE 0 is not defined, 11 is 4 GB.
/// Verifies MEM-005.
#[test]
fn reserved_page_sizes_are_reported() {
    let mut t = Tlb::new(8, PageSizes::PowersOfFour { max: 9 });
    let mas = |n: u32| Mas {
        mas0: 1 << 28,
        mas1: 1 << 31 | n << 8,
        ..Default::default()
    };
    assert!(t.write(&mas(0)).is_err());
    assert!(t.write(&mas(9)).is_ok());
    assert!(t.write(&mas(11)).is_err());
}

const MPU: u32 = 0xA000_0000;
const INST: u32 = 1 << 24;
const SHD: u32 = 1 << 23;
const SW: u32 = 1 << 10;
const UR: u32 = 1 << 9;
const SR: u32 = 1 << 8;

fn region(m: &mut Mpu, mas0: u32, mas1: u32, lower: u32, upper: u32) {
    m.write(&Mas {
        mas0: MPU | mas0,
        mas1,
        mas2: upper,
        mas3: lower,
        ..Default::default()
    })
    .unwrap();
}
fn ok(m: &Mpu, ea: u32, len: u32, pid: u8, user: bool, want: Permission) -> bool {
    m.check(MpuAccess {
        ea,
        len,
        pid,
        user,
        want,
    })
    .unwrap()
    .allowed
}

/// Req: MEM-006. MPC5744PRM Rev. 6, 15.9.
#[test]
fn mpu_checks_ranges_and_permissions() {
    let mut m = Mpu::default();
    region(&mut m, SR | SW | UR, 0, 0x4000_0000, 0x4000_0FFF);
    region(&mut m, INST | SR, 0, 0x0100_0000, 0x0100_00FF);
    // Disabled: everything passes.
    assert!(ok(&m, 0, 4, 0, true, Write));
    m.csr0 = mpu0csr0::MPUEN;
    assert!(ok(&m, 0x4000_0FFC, 4, 0, false, Write));
    assert!(!ok(&m, 0x4000_0FFD, 4, 0, false, Write));
    assert!(ok(&m, 0x4000_0000, 4, 0, true, Read));
    assert!(!ok(&m, 0x4000_0000, 4, 0, true, Write));
    // Data entries do not permit fetches, and instruction entries do not permit loads.
    assert!(!ok(&m, 0x4000_0000, 2, 0, false, Execute));
    assert!(ok(&m, 0x0100_0000, 2, 0, false, Execute));
    assert!(!ok(&m, 0x0100_0000, 2, 0, false, Read));
}

/// Verifies MEM-006.
#[test]
fn mpu_bypass_applies_only_without_a_match() {
    let mut m = Mpu::default();
    region(&mut m, UR, 0, 0x100, 0x1FF);
    m.csr0 = mpu0csr0::MPUEN | 1 << 15; // BYPSR
    assert!(ok(&m, 0x800, 4, 0, false, Read));
    assert!(!ok(&m, 0x800, 4, 0, false, Write));
    assert!(!ok(&m, 0x800, 4, 0, true, Read));
    assert!(!ok(&m, 0x100, 4, 0, false, Read));
}

/// Verifies MEM-006.
#[test]
fn mpu_tid_mask_and_upper_address_mask() {
    let mut m = Mpu::default();
    // TID 0x12 with the low nibble masked; the top address bit is ignored.
    region(
        &mut m,
        SHD | SR | UR | 1 << 12,
        0x12 << 16 | 0x0F,
        0x100,
        0x1FF,
    );
    m.csr0 = mpu0csr0::MPUEN;
    assert!(ok(&m, 0x100, 4, 0x1F, true, Read));
    assert!(!ok(&m, 0x100, 4, 0x2F, true, Read));
    assert!(ok(&m, 0x8000_0100, 4, 0x12, true, Read));
    m.csr0 |= mpu0csr0::TIDCTL;
    assert!(ok(&m, 0x100, 4, 0x2F, false, Read));
    assert!(!ok(&m, 0x100, 4, 0x2F, true, Read));
}

/// Verifies MEM-006.
#[test]
fn mpu_entries_read_back_and_protect_themselves() {
    let mut m = Mpu::default();
    region(&mut m, 1 << 26 | 1 << 16 | SR, 0, 0, 0xFF);
    region(&mut m, 1 << 16, 0, 7, 8);
    let mut r = Mas {
        mas0: MPU | 1 << 16,
        ..Default::default()
    };
    m.read(&mut r).unwrap();
    // VALID, SEL, RO, ESEL 1, SR and the two bits that read as one.
    assert_eq!(r.mas0, 0xA401_0130);
    assert_eq!((r.mas2, r.mas3), (0xFF, 0));
    m.flash_invalidate();
    m.csr0 = mpu0csr0::MPUEN;
    assert!(!ok(&m, 0, 4, 0, false, Read));
    r.mas0 = MPU | 12 << 16;
    assert!(m.read(&mut r).is_err());
}

/// Verifies MEM-006.
#[test]
fn mpu_attributes_combine_and_override() {
    let mut m = Mpu::default();
    let at = |m: &Mpu| {
        let r = m
            .check(MpuAccess {
                ea: 0,
                len: 4,
                pid: 0,
                user: false,
                want: Read,
            })
            .unwrap();
        (r.cache_inhibited, r.guarded)
    };
    m.csr0 = mpu0csr0::MPUEN;
    region(&mut m, SR | 1 << 3 | 1 << 1, 0, 0, 0xFF);
    assert_eq!(at(&m), (true, true));
    // The second entry overrides I with zero.
    region(&mut m, 1 << 16 | SR | 1 << 7, 0, 0, 0xFF);
    assert_eq!(at(&m), (false, true));
}
