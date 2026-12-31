//! Verifies CPU-004, CPU-009, CPU-023: the start-up code of the example firmware runs without an
//! exception up to its first read from a peripheral. That covers the watchdog writes, the SRAM and
//! register initialization, the MPU or cache set-up and the copy of initialized data.
//!
//! The submodules are optional. `E200_FIRMWARE` names another checkout of them.
use e200_core::{Core, CoreConfig, StopReason};
use e200_isa::CoreProfile;
use e200_memory::{
    Access, Attrs, Bus, BusError, BusErrorKind, BusResponse, Memory, MemoryKind, Width,
};
use std::path::{Path, PathBuf};

/// Flash and SRAM of the MPC5744P. Writes elsewhere are lost, and reads are reported as not modeled.
struct Board(Vec<Memory>);

impl Board {
    fn access<T>(
        &mut self,
        addr: u32,
        width: Width,
        access: Access,
        run: impl FnOnce(&mut Memory) -> Result<T, BusErrorKind>,
    ) -> Result<Option<T>, BusError> {
        let what = "peripheral".into();
        match self.0.iter_mut().find(|m| m.contains(addr, 1)) {
            Some(m) => run(m).map(Some),
            None if access == Access::Write => return Ok(None),
            None => Err(BusErrorKind::Unsupported { what }),
        }
        .map_err(|kind| BusError {
            addr,
            access,
            width,
            kind,
        })
    }
}

impl Bus for Board {
    fn read(
        &mut self,
        addr: u32,
        width: Width,
        access: Access,
        _: Attrs,
    ) -> Result<BusResponse, BusError> {
        self.access(addr, width, access, |m| m.read(addr, width))
            .map(|data| BusResponse {
                data: data.unwrap_or(0),
                wait_states: 0,
            })
    }
    fn write(
        &mut self,
        addr: u32,
        width: Width,
        data: u64,
        _: Attrs,
    ) -> Result<BusResponse, BusError> {
        self.access(addr, width, Access::Write, |m| m.write(addr, width, data))
            .map(|_| BusResponse::default())
    }
    fn write_conditional(
        &mut self,
        addr: u32,
        width: Width,
        data: u64,
        attrs: Attrs,
    ) -> Result<bool, BusError> {
        self.write(addr, width, data, attrs).map(|_| true)
    }
    fn peek(&self, addr: u32, width: Width) -> Option<u64> {
        self.0.iter().find_map(|m| m.peek(addr, width))
    }
}

/// Loads the program headers of a big-endian ELF32 file. Returns the board and the entry point.
fn board(elf: &[u8]) -> (Board, u32) {
    let half = |at: usize| usize::from(u16::from_be_bytes([elf[at], elf[at + 1]]));
    let word = |at: usize| u32::from_be_bytes(elf[at..at + 4].try_into().unwrap());
    let sram = MemoryKind::Sram {
        ecc: true,
        keep_destructive: false,
        keep_functional: true,
    };
    // MPC5744P RM Addendum Rev. 2, table 2-6.
    let mut memories: Vec<_> = [
        (MemoryKind::Flash, 0x00F9_8000, 0x0006_8000),
        (MemoryKind::Flash, 0x0100_0000, 0x0020_0000),
        (sram, 0x4000_0000, 0x0006_0000),
        (sram, 0x5080_0000, 0x0001_0000),
    ]
    .map(|(kind, base, size)| Memory::new(kind, base, size).unwrap())
    .into();
    for i in 0..half(0x2C) {
        let h = word(0x1C) as usize + i * half(0x2A);
        let (offset, at, len) = (word(h + 4) as usize, word(h + 12), word(h + 16) as usize);
        if word(h) == 1
            && len > 0
            && let Some(m) = memories[..2].iter_mut().find(|m| m.contains(at, 1))
        {
            m.load(at, &elf[offset..offset + len]).unwrap();
        }
    }
    (Board(memories), word(0x18))
}

fn elf_files(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            elf_files(&path, found);
        } else if path.extension().is_some_and(|e| e == "elf") {
            found.push(path);
        }
    }
}

#[test]
fn startup_code_reaches_the_first_peripheral() {
    let root = std::env::var_os("E200_FIRMWARE").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../firmware"),
        PathBuf::from,
    );
    let mut files = vec![];
    elf_files(&root.join("DEVKIT-MPC5744P-Examples"), &mut files);
    files.sort();
    if files.is_empty() {
        eprintln!("skipped: no .elf files under {}", root.display());
    }
    for path in files {
        let name = path.file_name().unwrap().to_string_lossy();
        let (mut board, entry) = board(&std::fs::read(&path).unwrap());
        let config = CoreConfig {
            reset_vector: entry,
            ..Default::default()
        };
        let mut core = Core::new(CoreProfile::by_name("e200z4251n3").unwrap(), config).unwrap();
        let stop = loop {
            let s = core.step(&mut board);
            assert_eq!(s.interrupt, None, "{name} after {}", core.retired());
            assert!(core.retired() < 5_000_000, "{name} runs on");
            if let Some(stop) = s.stop {
                break stop;
            }
        };
        println!("{name}: {} instructions, {stop}", core.retired());
        assert!(
            matches!(&stop.reason, StopReason::Unsupported { what } if what.ends_with("peripheral")),
            "{name}: {stop}"
        );
        assert!(core.retired() > 1000, "{name}");
    }
}
