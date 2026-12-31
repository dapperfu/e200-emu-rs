//! The search for a boot header in flash, as the boot hardware or the boot code does it.
use crate::definition::Device;
use crate::unit::FlashStore;
use e200_memory::Width;

/// What the header asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BootInfo {
    pub header: u32,
    pub vle: bool,
    /// Start address of each core that the header enables.
    pub starts: Vec<(u8, u32)>,
}

/// Purpose: Find the first valid header, lowest priority number first.
/// Rationale: MPC5744P: the SSCM reads eight locations and takes the one with BOOT_ID 5Ah.
/// MPC5748G: the boot assist flash reads its list and starts the enabled cores.
/// Constraints: The HSM boundary cases of the MPC5748G are not searched, because the HSM is not
/// modeled. Its list assumes a disabled HSM.
/// Reference: MPC5744PRM Rev. 6, 55.4 and 56.4.5; MPC5748GRM Rev. 7.1, 57.1.3 to 57.1.7
/// Reference: Req: FW-004, MCU-007, plans/20261230_215228_e200-sim-parallel-build.md
pub fn search(device: &Device, flash: &FlashStore) -> Option<BootInfo> {
    let boot = &device.silicon.boot;
    let word = |a: u32| flash.peek(a, Width::Word).map(|v| v as u32);
    boot.locations.iter().find_map(|&header| {
        let id = word(header)?;
        if id & boot.mask != boot.value {
            return None;
        }
        let enabled =
            |v: &&crate::definition::BootVector| v.enable_mask.is_none_or(|m| id & m != 0);
        let starts = boot.vector.iter().filter(enabled);
        Some(BootInfo {
            header,
            vle: boot.vle_mask.is_none_or(|m| id & m != 0),
            starts: starts
                .map(|v| Some((v.core, word(header + v.offset)?)))
                .collect::<Option<_>>()?,
        })
    })
}

/// Tells the user where a header was expected.
pub fn missing(device: &Device) -> String {
    let at = device.silicon.boot.locations.iter();
    let at: Vec<String> = at.map(|a| format!("0x{a:08X}")).collect();
    format!(
        "no boot header in flash. {} looks at {}. Without one it starts its serial boot, which \
         is not modeled",
        device.name(),
        at.join(", ")
    )
}
