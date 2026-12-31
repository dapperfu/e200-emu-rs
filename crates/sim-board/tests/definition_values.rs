//! Spot values copied by hand from the pinout tables and the schematics.
//!
//! Purpose: Catch extraction errors in the package and board definitions.
//! Reference: Req: BOARD-001, BOARD-002, BOARD-003, BOARD-004, PAD-003, PAD-004, PAD-031, plans/20261230_215228_e200-sim-parallel-build.md

use sim_board::definition::{
    Active, AliasError, Board, Color, Endpoint, PACKAGES, Pin, devkit_mpc5744p,
    devkit_mpc5748g_rev_b, devkit_mpc5748g_rev_d, package,
};
use sim_mcu::definition::PadKind;

/// The name of the pad or dedicated signal behind an alias.
fn signal(b: &Board, alias: &str) -> String {
    match b.resolve(alias).unwrap_or_else(|e| panic!("{e}")) {
        Endpoint::Pad(p) => p.name.clone(),
        Endpoint::Dedicated(d) => d.name.clone(),
        Endpoint::Fixed(p) => p.signal().to_owned(),
    }
}

fn aliases(b: &Board, expected: &[(&str, &str)]) {
    for (alias, name) in expected {
        assert_eq!(signal(b, alias), *name, "{alias}");
    }
}

#[test]
fn every_package_loads() {
    for name in PACKAGES {
        let (_, p) = package(name)
            .expect("known name")
            .unwrap_or_else(|e| panic!("{e:#?}"));
        assert_eq!(p.file.name, name);
    }
    assert!(package("MPC5744P-DIP40").is_none());
}

/// MPC5744P RM Addendum Rev. 2 Table 2-5, RM Rev. 6 Table 4-3.
/// Verifies PAD-001.
#[test]
fn mpc5744p_pins() {
    let (_, q) = package("MPC5744P-LQFP144").expect("name").expect("package");
    let (_, b) = package("MPC5744P-MAPBGA257")
        .expect("name")
        .expect("package");
    for (pad, pin, ball) in [
        ("PA0", "73", "P12"),
        ("PA4", "108", "D16"),
        ("PB0", "109", "C16"),
        ("PB1", "110", "C14"),
        ("PB3", "116", "B12"),
        ("PC11", "80", "P16"),
        ("PC12", "82", "M14"),
        ("PE7", "48", "T6"),
        ("PE12", "67", "T12"),
        ("PE13", "117", "A11"),
        ("PF12", "106", "D17"),
    ] {
        assert_eq!(q.pin_of_pad(pad), Some(pin), "{pad}");
        assert_eq!(b.pin_of_pad(pad), Some(ball), "{pad}");
    }
    assert_eq!(q.pin("58"), Some(&Pin::Supply("VDD_HV_ADV".to_owned())));
    assert_eq!(b.pin("T10"), Some(&Pin::Supply("VDD_HV_ADV".to_owned())));
    assert_eq!(b.pin("E4"), q.pin("1"));
    assert!(b.pin("E5").is_none(), "a depopulated position");
    assert!(b.file.unbonded.is_empty());
}

/// The signal workbook attached to MPC5748G RM Rev. 7.1.
/// Verifies PAD-001.
#[test]
fn mpc5748g_pins() {
    let [q, b, c] = [
        "MPC5748G-LQFP176",
        "MPC5748G-MAPBGA256",
        "MPC5748G-MAPBGA324",
    ]
    .map(|n| package(n).expect("name").expect("package").1);
    for (pad, pin, ball, big) in [
        ("PA0", "24", "G4", "L5"),
        ("PB0", "39", "L3", "N1"),
        ("PB4", "88", "T16", "N11"),
        ("PC8", "175", "B3", "D5"),
        ("PE12", "133", "C14", "C18"),
        ("PG2", "16", "E4", "J4"),
        ("PH1", "118", "F13", "K18"),
        ("PJ4", "5", "D3", "A1"),
    ] {
        assert_eq!(q.pin_of_pad(pad), Some(pin), "{pad}");
        assert_eq!(b.pin_of_pad(pad), Some(ball), "{pad}");
        assert_eq!(c.pin_of_pad(pad), Some(big), "{pad}");
    }
    assert_eq!(q.pin("29"), Some(&Pin::Dedicated("RESET".to_owned())));
    assert_eq!(c.pin("F6"), Some(&Pin::Dedicated("JTAG_SELECT".to_owned())));
}

/// MPC5748G RM Rev. 7.1 Table 2-2 gives the number of GPI and GPIO pads per package.
#[test]
fn mpc5748g_pad_counts() {
    for (name, gpi, gpio) in [
        ("MPC5748G-LQFP176", 17, 129),
        ("MPC5748G-MAPBGA256", 18, 178),
        ("MPC5748G-MAPBGA324", 18, 246),
    ] {
        let (d, p) = package(name).expect("name").expect("package");
        let bonded = |kind| {
            let pads = d.pads.pad.iter().filter(|x| x.kind == kind);
            pads.filter(|x| p.pin_of_pad(&x.name).is_some()).count()
        };
        assert_eq!(
            (bonded(PadKind::Input), bonded(PadKind::Io)),
            (gpi, gpio),
            "{name}"
        );
    }
}

/// Schematic SCH-29333 Rev E1.
/// Verifies PAD-001.
#[test]
fn devkit_mpc5744p_rev_e1() {
    let b = devkit_mpc5744p().unwrap_or_else(|e| panic!("{e:#?}"));
    aliases(
        &b,
        &[
            ("J1-1", "PA11"),
            ("J1-16", "PB6"),
            ("J2-3", "PG7"),
            ("J2-19", "PA13"),
            ("J3-5", "RESET_B"),
            ("J3-16", "PF15"),
            ("J4-8", "PE2"),
            ("J5-1", "PA0"),
            ("J5-20", "PB14"),
            ("J6-15", "PB0"),
            ("LED_RED", "PC11"),
            ("LED_GREEN", "PC12"),
            ("LED_BLUE", "PC13"),
            ("SW1", "PF12"),
            ("SW2", "PF13"),
            ("RV1", "PE12"),
            ("MCU-73", "PA0"),
            ("PA[0]", "PA0"),
        ],
    );
    let f = &b.file;
    assert!(f.led.iter().all(|l| l.active == Active::Low));
    assert!(
        f.switch
            .iter()
            .all(|s| s.active == Active::High && s.pull_ohms == 10_000)
    );
    assert_eq!(
        (f.crystal[0].hz, f.crystal[0].clock.as_str()),
        (40_000_000, "XOSC")
    );
    assert_eq!((f.can[0].tx.as_str(), f.can[0].rx.as_str()), ("PB0", "PB1"));
    assert_eq!(
        (f.uart[0].tx.as_str(), f.uart[0].rx.as_str()),
        ("PB2", "PB3")
    );
    assert_eq!(b.open_jumper("J6-15"), Some("J174"));
    assert_eq!(b.open_jumper("J5-1"), None);
}

/// Schematic SCH-29030 Rev B and Rev D.
#[test]
fn devkit_mpc5748g() {
    let old = devkit_mpc5748g_rev_b().unwrap_or_else(|e| panic!("{e:#?}"));
    let new = devkit_mpc5748g_rev_d().unwrap_or_else(|e| panic!("{e:#?}"));
    for b in [&old, &new] {
        aliases(
            b,
            &[
                ("J2-1", "PA6"),
                ("J2-16", "PE13"),
                ("J3-17", "PI0"),
                ("J3-20", "PG9"),
                ("J4-1", "PG2"),
                ("J4-20", "PE5"),
                ("J12-1", "PD15"),
                ("J12-19", "PJ0"),
                ("J13-2", "PF11"),
                ("J13-5", "RESET"),
                ("J14-2", "PB4"),
                ("J14-15", "PI15"),
                ("DS9", "PJ4"),
                ("DS10", "PA0"),
                ("SW2", "PE12"),
                ("SW4", "PA3"),
                ("RV1", "PB4"),
                ("MCU-133", "PE12"),
            ],
        );
        assert_eq!(b.file.led.len(), 8);
        assert_eq!(
            (b.file.uart[0].tx.as_str(), b.file.uart[0].rx.as_str()),
            ("PC8", "PC9")
        );
        let phy = b
            .file
            .part
            .iter()
            .find(|p| p.name == "ENET_PHY")
            .expect("PHY");
        assert_eq!(phy.pin.get("TXD0").map(String::as_str), Some("PH1"));
    }
    let color = |b: &Board| b.file.led.iter().find(|l| l.name == "DS4").map(|l| l.color);
    assert_eq!(
        (color(&old), color(&new)),
        (Some(Color::Orange), Some(Color::Red))
    );
    assert_eq!(
        (old.file.can[0].part.as_str(), new.file.can[0].part.as_str()),
        ("MC33901WEF", "TJA1044GT/3")
    );
    let sd = |b: &Board| b.file.part.iter().any(|p| p.name == "SD_CARD");
    assert_eq!((sd(&old), sd(&new)), (false, true));
}

/// Verifies ARCH-005.
#[test]
fn names_that_cannot_be_driven_are_refused() {
    let b = devkit_mpc5744p().expect("board");
    for (alias, why) in [
        ("J5-12", "ground"),
        ("J5-10", "supply"),
        ("J2-16", "not connected"),
        ("MCU-58", "supply"),
        ("MCU-69", "ballast transistor"),
        ("XTAL", "crystal output"),
    ] {
        match b.drivable(alias) {
            Err(AliasError::NotDrivable { reason, .. }) => {
                assert!(reason.contains(why), "{reason}")
            }
            other => panic!("{alias}: {other:?}"),
        }
    }
    assert!(b.drivable("J5-1").is_ok());
    assert!(b.drivable("RESET_B").is_ok());
    assert_eq!(
        b.drivable("PH4").err(),
        Some(AliasError::Unbonded("PH4".to_owned()))
    );
    for unknown in ["J5-21", "J99-1", "MCU-145", "LED_PINK", "", "-"] {
        assert_eq!(
            b.resolve(unknown).err(),
            Some(AliasError::Unknown(unknown.to_owned()))
        );
    }
}

/// Verifies ARCH-005.
#[test]
fn listed_endpoint_names_resolve() {
    for b in [
        devkit_mpc5744p(),
        devkit_mpc5748g_rev_b(),
        devkit_mpc5748g_rev_d(),
    ] {
        let b = b.expect("board");
        let names = b.endpoint_names();
        assert_eq!(names, b.endpoint_names());
        let unique: std::collections::BTreeSet<_> = names.iter().collect();
        assert_eq!(unique.len(), names.len());
        for n in &names {
            assert!(
                !matches!(b.resolve(n), Err(_) | Ok(Endpoint::Fixed(_))),
                "{n}"
            );
        }
        assert!(names.iter().any(|n| n == "J3-2") && names.iter().any(|n| n == "SW2"));
    }
}
