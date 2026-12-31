use crate::dwarf::DebugInfo;
use e200_isa::{CoreProfile, Feature};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sim_mcu::control::{Image, Segment};
use std::fmt;

/// The largest accepted file.
pub const MAX_FILE: usize = 256 << 20;
/// The largest accepted sum of segment sizes in memory. Equal to the default guest memory limit.
pub const MAX_MEMORY: u64 = 256 << 20;

const EM_PPC: u16 = 20;
const PT_LOAD: u32 = 1;
/// VLE marker of a section (SHF_PPC_VLE) and of a segment (PF_PPC_VLE).
const VLE_FLAG: u32 = 0x1000_0000;
const SHF_ALLOC: u32 = 2;
const SHF_EXECINSTR: u32 = 4;
const SHF_COMPRESSED: u32 = 0x800;
const SHT_SYMTAB: u32 = 2;
const SHT_NOBITS: u32 = 8;
/// EF_PPC_EMB, EF_PPC_RELOCATABLE and EF_PPC_RELOCATABLE_LIB.
const KNOWN_FLAGS: u32 = 0x8001_8000;

/// Why a file was rejected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadError(pub String);

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for LoadError {}

type Load<T> = Result<T, LoadError>;

fn err<T>(message: String) -> Load<T> {
    Err(LoadError(message))
}

/// A PT_LOAD program header with a size in memory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoadSegment {
    /// Position in the program header table.
    pub index: usize,
    pub offset: u32,
    pub virtual_address: u32,
    pub physical_address: u32,
    pub file_size: u32,
    pub memory_size: u32,
    pub flags: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Section {
    pub name: String,
    pub kind: u32,
    pub flags: u32,
    pub address: u32,
    pub offset: u32,
    pub size: u32,
    link: u32,
    entry_size: u32,
}

impl Section {
    pub fn contains(&self, address: u32) -> bool {
        self.flags & SHF_ALLOC != 0 && address.wrapping_sub(self.address) < self.size
    }
    pub fn is_code(&self) -> bool {
        self.flags & SHF_EXECINSTR != 0
    }
    pub fn is_vle(&self) -> bool {
        self.flags & VLE_FLAG != 0
    }
}

/// An auxiliary processing unit the program needs, from `.PPC.EMB.apuinfo`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Apu {
    pub id: u16,
    pub revision: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum SymbolKind {
    /// A symbol without a type, such as an assembler label.
    Label,
    Object,
    Function,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Symbol {
    pub name: String,
    pub address: u32,
    /// Zero when the file gives no size.
    pub size: u32,
    pub kind: SymbolKind,
    pub global: bool,
    /// A number defined by the linker, not a place in memory.
    pub absolute: bool,
}

impl Symbol {
    fn contains(&self, address: u32) -> bool {
        address.wrapping_sub(self.address) < self.size
    }
}

/// A validated firmware file: what to load, and what is known about it.
///
/// Purpose: Check everything about a file before any of it reaches the simulated device.
/// Rationale: A small reader for one class, one byte order and one machine is easier to check
/// than a general object file library, and it needs no `unsafe` code.
/// Reference: Power Architecture 32-bit ABI Supplement 1.0 Embedded, 4.1, 4.10 and 4.11
/// Reference: Req: FW-001, FW-002, FW-006, FW-007, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug)]
pub struct Firmware {
    pub image: Image,
    /// `e_flags` of the file.
    pub flags: u32,
    pub segments: Vec<LoadSegment>,
    pub sections: Vec<Section>,
    pub apus: Vec<Apu>,
    /// Remarks that do not prevent loading.
    pub notes: Vec<String>,
    /// Sorted by address, with the absolute symbols after all others. The preferred name of an
    /// address comes last.
    symbols: Vec<Symbol>,
    /// For each symbol, the closest earlier sized symbol that was still open at its address.
    parents: Vec<Option<u32>>,
    /// Positions in `symbols`, sorted by name.
    by_name: Vec<u32>,
    debug: Vec<(String, Vec<u8>)>,
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn bytes(&self, offset: u64, len: u64, what: &str) -> Load<&'a [u8]> {
        let range = usize::try_from(offset)
            .ok()
            .zip(usize::try_from(offset.saturating_add(len)).ok());
        match range.and_then(|(from, to)| self.0.get(from..to)) {
            Some(b) => Ok(b),
            None => err(format!(
                "{what} (offset 0x{offset:X}, {len} bytes) is outside the file of {} bytes",
                self.0.len()
            )),
        }
    }
    /// The records of a table whose entries must be `size` bytes long.
    fn table(&self, offset: u32, count: u64, size: u64, what: &str) -> Load<Vec<Record<'a>>> {
        let all = self.bytes(offset.into(), count * size, what)?;
        Ok(all.chunks_exact(size as usize).map(Record).collect())
    }
}

/// A fixed-size record. Offsets beyond its end read as zero, which the callers never use.
#[derive(Clone, Copy)]
struct Record<'a>(&'a [u8]);

impl Record<'_> {
    fn half(&self, at: usize) -> u16 {
        let b = |i| self.0.get(at + i).copied().unwrap_or(0);
        u16::from_be_bytes([b(0), b(1)])
    }
    fn word(&self, at: usize) -> u32 {
        u32::from(self.half(at)) << 16 | u32::from(self.half(at + 2))
    }
}

/// Reads NUL-terminated names, with a limit on their total size.
///
/// Rationale: Many entries can name the same long string, so the sum is not bounded by the file.
struct Names {
    budget: usize,
}

impl Names {
    fn get(&mut self, table: &[u8], at: u32, what: &str) -> Load<String> {
        let Some(tail) = table.get(at as usize..) else {
            return err(format!(
                "name offset 0x{at:X} of {what} is outside its string table"
            ));
        };
        let Some(len) = tail.iter().position(|b| *b == 0) else {
            return err(format!("the name of {what} has no terminator"));
        };
        let Some(left) = self.budget.checked_sub(len) else {
            return err("the names in the file take more space than the file allows".into());
        };
        self.budget = left;
        Ok(String::from_utf8_lossy(&tail[..len]).into_owned())
    }
}

impl Firmware {
    pub fn parse(file: &[u8]) -> Load<Self> {
        if file.len() > MAX_FILE {
            return err(format!(
                "the file has {} bytes, the limit is {MAX_FILE}",
                file.len()
            ));
        }
        let reader = Reader(file);
        let header = check_header(file)?;
        let segments = load_segments(&reader, &header)?;
        let mut names = Names {
            budget: file.len().saturating_mul(4),
        };
        let sections = sections(&reader, &header, &mut names)?;
        let mut notes = vec![];
        let mut debug = vec![];
        let mut apus = vec![];
        for s in sections.iter().filter(|s| s.kind != SHT_NOBITS) {
            let data = reader.bytes(s.offset.into(), s.size.into(), "a section")?;
            if s.name == ".PPC.EMB.apuinfo" {
                read_apus(data, &mut apus)?;
            } else if s.name.starts_with(".debug_") {
                if s.flags & SHF_COMPRESSED != 0 {
                    notes.push(format!("{} is compressed and was not read", s.name));
                } else {
                    debug.push((s.name.clone(), data.to_vec()));
                }
            }
        }
        let symbols = symbols(&reader, &sections, &mut names)?;
        let mut by_name: Vec<u32> = (0..symbols.len() as u32).collect();
        // Global names come first, so that a lookup prefers them.
        by_name.sort_by_key(|i| {
            let s = &symbols[*i as usize];
            (s.name.as_str(), !s.global)
        });
        Ok(Firmware {
            image: Image {
                entry: header.word(24),
                segments: place(file, &segments)?,
                sha256: Sha256::digest(file).into(),
            },
            flags: header.word(36),
            segments,
            sections,
            apus,
            notes,
            parents: parents(&symbols),
            symbols,
            by_name,
            debug,
        })
    }

    /// Symbols sorted by address, then the absolute symbols sorted by value.
    pub fn symbols(&self) -> &[Symbol] {
        &self.symbols
    }

    /// Finds a symbol by its exact name. A global symbol wins over local ones.
    pub fn symbol(&self, name: &str) -> Option<&Symbol> {
        let name_of = |i: &u32| self.symbols.get(*i as usize);
        let at = self
            .by_name
            .partition_point(|i| name_of(i).is_some_and(|s| s.name.as_str() < name));
        self.by_name
            .get(at)
            .and_then(name_of)
            .filter(|s| s.name == name)
    }

    /// The symbol an address belongs to, and the offset from its start.
    ///
    /// Constraints: A symbol without a size reaches to the next symbol in the same section.
    pub fn symbol_at(&self, address: u32) -> Option<(&Symbol, u32)> {
        let last = self
            .symbols
            .partition_point(|s| !s.absolute && s.address <= address)
            .checked_sub(1)?;
        let mut next = Some(last as u32);
        while let Some(i) = next {
            let s = self.symbols.get(i as usize)?;
            if s.contains(address) {
                return Some((s, address - s.address));
            }
            next = *self.parents.get(i as usize)?;
        }
        let s = self.symbols.get(last)?;
        let together = self
            .sections
            .iter()
            .any(|x| x.contains(s.address) && x.contains(address));
        (s.size == 0 && together).then(|| (s, address - s.address))
    }

    /// `name`, `name+0x10`, or nothing for an address without a symbol.
    pub fn describe(&self, address: u32) -> Option<String> {
        self.symbol_at(address).map(|(s, offset)| match offset {
            0 => s.name.clone(),
            _ => format!("{}+0x{offset:x}", s.name),
        })
    }

    /// True when the instructions at a virtual address are marked as VLE.
    pub fn is_vle(&self, address: u32) -> bool {
        self.sections
            .iter()
            .any(|s| s.is_vle() && s.contains(address))
            || self.segments.iter().any(|s| {
                s.flags & VLE_FLAG != 0 && address.wrapping_sub(s.virtual_address) < s.memory_size
            })
    }

    /// Rejects a program that needs facilities the core does not have.
    ///
    /// Reference: Power Architecture 32-bit ABI Supplement 1.0 Embedded, table 4-8
    /// Reference: Req: FW-002, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn check_profile(&self, profile: &CoreProfile) -> Load<()> {
        const APUS: [(u16, Feature, &str); 4] = [
            (0x040, Feature::Isel, "integer select"),
            (0x100, Feature::Spe, "SPE"),
            (0x101, Feature::EfpuScalar, "embedded floating-point"),
            (0x104, Feature::Vle, "VLE"),
        ];
        let vle_section = self.sections.iter().any(|s| s.is_code() && s.is_vle());
        let missing = APUS.iter().find(|(id, feature, _)| {
            let named = self.apus.iter().any(|a| a.id == *id);
            (named || *id == 0x104 && vle_section) && !profile.has(*feature)
        });
        let Some((_, _, missing)) = missing else {
            return Ok(());
        };
        err(format!(
            "the program needs {missing} instructions, which core {} does not have",
            profile.name
        ))
    }

    /// Source information. Empty when the file has none.
    pub fn debug_info(&self) -> Load<DebugInfo<'_>> {
        DebugInfo::new(|name| {
            self.debug
                .iter()
                .find(|(n, _)| n == name)
                .map_or(&[][..], |(_, d)| d.as_slice())
        })
    }

    pub fn has_debug_info(&self) -> bool {
        self.debug.iter().any(|(n, _)| n == ".debug_info")
    }
}

fn check_header(file: &[u8]) -> Load<Record<'_>> {
    if !file.starts_with(b"\x7FELF") {
        return err("not an ELF file: the magic number is missing".into());
    }
    let Some(header) = file.get(..52).map(Record) else {
        return err(format!(
            "the ELF header needs 52 bytes, the file has {}",
            file.len()
        ));
    };
    let ident = |i: usize| header.0.get(i).copied().unwrap_or(0);
    match (ident(4), ident(5)) {
        (1, 2) => {}
        (2, _) => return err("a 64-bit ELF file. e200 firmware is 32-bit".into()),
        (1, 1) => return err("a little-endian ELF file. e200 firmware is big-endian".into()),
        (c, d) => return err(format!("unknown ELF class {c} or data encoding {d}")),
    }
    if ident(6) != 1 || header.word(20) != 1 {
        return err("unknown ELF version".into());
    }
    match header.half(16) {
        2 => {}
        1 => return err("a relocatable object file. Link it first".into()),
        3 => return err("a shared object. Only fixed-address executables can run".into()),
        4 => return err("a core dump, not a program".into()),
        t => return err(format!("unknown ELF file type {t}")),
    }
    let machine = header.half(18);
    if machine != EM_PPC {
        return err(format!(
            "built for ELF machine {machine}, not for PowerPC ({EM_PPC})"
        ));
    }
    let unknown = header.word(36) & !KNOWN_FLAGS;
    if unknown != 0 {
        return err(format!(
            "unknown processor flags 0x{unknown:08X} in the ELF header"
        ));
    }
    Ok(header)
}

fn load_segments(reader: &Reader, header: &Record) -> Load<Vec<LoadSegment>> {
    let (count, size) = (header.half(44), header.half(42));
    if count == 0 {
        return err("the file has no program headers, so nothing can be loaded".into());
    }
    if count == 0xFFFF {
        return err("extended program header numbering is not supported".into());
    }
    if size != 32 {
        return err(format!("program headers of {size} bytes, 32 expected"));
    }
    let table = reader.table(
        header.word(28),
        count.into(),
        32,
        "the program header table",
    )?;
    let mut out = vec![];
    let mut total = 0u64;
    for (index, h) in table.iter().enumerate() {
        match h.word(0) {
            PT_LOAD => {}
            2 | 3 => return err("a dynamically linked program. Link it statically".into()),
            _ => continue,
        }
        let s = LoadSegment {
            index,
            offset: h.word(4),
            virtual_address: h.word(8),
            physical_address: h.word(12),
            file_size: h.word(16),
            memory_size: h.word(20),
            flags: h.word(24),
        };
        if s.file_size > s.memory_size {
            return err(format!(
                "segment {index} has {} bytes in the file and only {} in memory",
                s.file_size, s.memory_size
            ));
        }
        if s.memory_size == 0 {
            continue;
        }
        reader.bytes(
            s.offset.into(),
            s.file_size.into(),
            &format!("segment {index}"),
        )?;
        for start in [s.virtual_address, s.physical_address] {
            if u64::from(start) + u64::from(s.memory_size) > 1 << 32 {
                return err(format!(
                    "segment {index} at 0x{start:08X} with {} bytes passes the end of the address space",
                    s.memory_size
                ));
            }
        }
        total += u64::from(s.memory_size);
        if total > MAX_MEMORY {
            return err(format!(
                "the segments need {total} bytes or more, the limit is {MAX_MEMORY}"
            ));
        }
        out.push(s);
    }
    if out.is_empty() {
        return err("the file has no loadable segments".into());
    }
    Ok(out)
}

/// Purpose: Place file bytes at physical addresses, and the zero tail where the program runs.
/// Rationale: A segment with different physical and virtual addresses is a flash copy of RAM
/// contents. The program has its zeroed tail in RAM. Zeros after the flash copy would cover
/// whatever the linker placed there.
/// Reference: Req: FW-003, FW-006, plans/20261230_215228_e200-sim-parallel-build.md
fn place(file: &[u8], segments: &[LoadSegment]) -> Load<Vec<Segment>> {
    // Start, bytes from the file, zeros, and the header they come from.
    let mut parts: Vec<(u32, u32, u32, &LoadSegment)> = vec![];
    for s in segments {
        let zeros = s.memory_size - s.file_size;
        if s.physical_address == s.virtual_address {
            parts.push((s.physical_address, s.file_size, zeros, s));
            continue;
        }
        if s.file_size > 0 {
            parts.push((s.physical_address, s.file_size, 0, s));
        }
        if zeros > 0 {
            // The end of the segment fits the address space, so its middle does too.
            parts.push((s.virtual_address + s.file_size, 0, zeros, s));
        }
    }
    let mut order: Vec<_> = parts.iter().collect();
    order.sort_by_key(|p| p.0);
    for pair in order.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if u64::from(a.0) + u64::from(a.1) + u64::from(a.2) > b.0.into() {
            return err(format!(
                "segments {} and {} overlap at 0x{:08X}",
                a.3.index, b.3.index, b.0
            ));
        }
    }
    let reader = Reader(file);
    parts
        .iter()
        .map(|(address, len, zero_fill, s)| {
            let data = reader.bytes(s.offset.into(), (*len).into(), "a segment")?;
            Ok(Segment {
                address: *address,
                data: data.to_vec(),
                zero_fill: *zero_fill,
            })
        })
        .collect()
}

fn sections(reader: &Reader, header: &Record, names: &mut Names) -> Load<Vec<Section>> {
    let (offset, count, size) = (header.word(32), header.half(48), header.half(46));
    if count == 0 {
        return match offset {
            0 => Ok(vec![]),
            _ => err("extended section numbering is not supported".into()),
        };
    }
    if size != 40 {
        return err(format!("section headers of {size} bytes, 40 expected"));
    }
    let table = reader.table(offset, count.into(), 40, "the section header table")?;
    let strings = match table.get(usize::from(header.half(50))) {
        Some(h) => reader.bytes(
            h.word(16).into(),
            h.word(20).into(),
            "the section name table",
        )?,
        None => return err("the section name table does not exist".into()),
    };
    let mut out = vec![];
    for (i, h) in table.iter().enumerate() {
        let s = Section {
            // An inactive header has no name.
            name: match h.word(4) {
                0 => String::new(),
                _ => names.get(strings, h.word(0), &format!("section {i}"))?,
            },
            kind: h.word(4),
            flags: h.word(8),
            address: h.word(12),
            offset: h.word(16),
            size: h.word(20),
            link: h.word(24),
            entry_size: h.word(36),
        };
        if s.kind == 0 {
            // Keep the position, because other headers refer to it by number.
            out.push(Section { size: 0, ..s });
            continue;
        }
        let what = format!("section {i} '{}'", s.name);
        if s.kind != SHT_NOBITS {
            reader.bytes(s.offset.into(), s.size.into(), &what)?;
        }
        if s.flags & SHF_ALLOC != 0 && u64::from(s.address) + u64::from(s.size) > 1 << 32 {
            return err(format!("{what} passes the end of the address space"));
        }
        out.push(s);
    }
    Ok(out)
}

fn symbols(reader: &Reader, sections: &[Section], names: &mut Names) -> Load<Vec<Symbol>> {
    const ABSOLUTE: u16 = 0xFFF1;
    let mut out = vec![];
    for table in sections.iter().filter(|s| s.kind == SHT_SYMTAB) {
        if table.entry_size != 16 {
            return err(format!(
                "symbol entries of {} bytes, 16 expected",
                table.entry_size
            ));
        }
        let strings = match sections.get(table.link as usize) {
            Some(s) if s.kind == 3 => {
                reader.bytes(s.offset.into(), s.size.into(), "the symbol name table")?
            }
            _ => return err("the symbol table names no string table".into()),
        };
        let records = reader.table(
            table.offset,
            u64::from(table.size) / 16,
            16,
            "the symbol table",
        )?;
        for (i, r) in records.iter().enumerate() {
            let info = r.word(12) >> 24;
            let place = r.half(14);
            let kind = match info & 15 {
                0 => SymbolKind::Label,
                1 => SymbolKind::Object,
                2 => SymbolKind::Function,
                _ => continue,
            };
            let reserved = place >= 0xFF00 && place != ABSOLUTE;
            if place == 0 || reserved || r.word(0) == 0 {
                continue;
            }
            out.push(Symbol {
                name: names.get(strings, r.word(0), &format!("symbol {i}"))?,
                address: r.word(4),
                size: r.word(8),
                kind,
                global: info >> 4 != 0,
                absolute: place == ABSOLUTE,
            });
        }
    }
    out.sort_by(|a, b| {
        let key = |s: &Symbol| (s.absolute, s.address, s.kind, s.global);
        key(a).cmp(&key(b)).then_with(|| a.name.cmp(&b.name))
    });
    Ok(out)
}

fn parents(symbols: &[Symbol]) -> Vec<Option<u32>> {
    let mut open: Vec<u32> = vec![];
    let mut out = vec![];
    for (i, s) in symbols.iter().enumerate() {
        while let Some(top) = open.last() {
            if symbols[*top as usize].contains(s.address) {
                break;
            }
            open.pop();
        }
        out.push(open.last().copied());
        if s.size > 0 && !s.absolute {
            open.push(i as u32);
        }
    }
    out
}

/// Reference: Variable-Length Encoding (VLE) Extension Programming Interface Manual, 2.2.1
fn read_apus(mut data: &[u8], out: &mut Vec<Apu>) -> Load<()> {
    while !data.is_empty() {
        let head = Record(data);
        let (name, len, kind) = (head.word(0), head.word(4), head.word(8));
        let body = (len as usize)
            .checked_add(20)
            .and_then(|end| data.get(20..end));
        let well_formed = name == 8 && kind == 2 && data.get(12..20) == Some(b"APUinfo\0");
        let Some(body) = body.filter(|_| well_formed && len % 4 == 0) else {
            return err("the .PPC.EMB.apuinfo section is malformed".into());
        };
        out.extend(body.as_chunks::<4>().0.iter().map(|w| Apu {
            id: Record(w).half(0),
            revision: Record(w).half(2),
        }));
        data = &data[20 + body.len()..];
    }
    Ok(())
}
