//! Snapshot files: `E2SN`, format version, CRC-32 of the rest, then the state in postcard form.
use crate::bench::{Bench, World};
use sim_mcu::Saved;
use sim_mcu::control::{Control, ControlError, SimConfig};

const MAGIC: &[u8; 4] = b"E2SN";
/// Goes up with every change of the stored types.
const VERSION: u32 = 12;
const HEADER: usize = 12;

/// CRC-32 of IEEE 802.3.
fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0, |crc, b| {
        (0..8).fold(crc ^ u32::from(*b), |c, _| {
            c >> 1 ^ if c & 1 != 0 { 0xEDB8_8320 } else { 0 }
        })
    })
}

fn reject<T>(message: impl std::fmt::Display) -> Control<T> {
    Err(ControlError::Snapshot {
        message: message.to_string(),
    })
}

/// Purpose: Store the complete state with the configuration it belongs to.
/// Constraints: Breakpoints and the trace choice are not part of it. The identity of each
/// program is, as its SHA-256.
/// Reference: Req: SNAP-001, SNAP-002, SNAP-003, SNAP-004, plans/20261230_215228_e200-sim-parallel-build.md
pub fn write(bench: &Bench) -> Control<Vec<u8>> {
    let body = match postcard::to_stdvec(&bench.saved()) {
        Ok(b) => b,
        Err(e) => return reject(e),
    };
    let mut out = MAGIC.to_vec();
    out.extend(VERSION.to_be_bytes());
    out.extend(crc32(&body).to_be_bytes());
    out.extend(body);
    Ok(out)
}

/// Purpose: Build a new simulation from a snapshot, without touching the present one.
/// Reference: Req: SNAP-005, SNAP-006, SNAP-007, plans/20261230_215228_e200-sim-parallel-build.md
pub fn read(bytes: &[u8], config: &SimConfig) -> Control<Bench> {
    let Some((header, body)) = bytes.split_at_checked(HEADER) else {
        return reject("the file is too short");
    };
    if &header[..4] != MAGIC {
        return reject("this is not a snapshot");
    }
    if header[4..8] != VERSION.to_be_bytes() {
        return reject("another version of the simulator wrote it");
    }
    if header[8..] != crc32(body).to_be_bytes() {
        return reject("the checksum is wrong");
    }
    let (saved, world, units): (SimConfig, World, Vec<Saved>) = match postcard::from_bytes(body) {
        Ok(s) => s,
        Err(e) => return reject(e),
    };
    if saved != *config {
        return reject("it belongs to a different configuration");
    }
    Bench::from_saved(saved, world, units).or_else(reject)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Purpose: Refuse a file with another layout before its body is decoded, because postcard
    /// could read the old bytes as wrong values.
    /// Verifies SNAP-005.
    #[test]
    fn an_older_version_is_refused() {
        let mut old = MAGIC.to_vec();
        old.extend((VERSION - 1).to_be_bytes());
        old.extend(crc32(b"").to_be_bytes());
        let config = SimConfig {
            devices: vec![],
            fidelity: sim_mcu::control::Fidelity::Functional,
            strict: false,
            allow_unmodeled: vec![],
            limits: Default::default(),
        };
        let error = format!("{:?}", read(&old, &config).err().expect("refused"));
        assert!(error.contains("another version"), "{error}");
    }

    /// Check value of the CRC catalogue for CRC-32/ISO-HDLC.
    #[test]
    fn crc_check_value() {
        assert_eq!(super::crc32(b"123456789"), 0xCBF4_3926);
    }
}
