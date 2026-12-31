use crate::dwarf::{DebugInfo, SourceLine};
use crate::elf::Firmware;
use e200_isa::{CoreProfile, Decoder, Op, disassemble};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;

/// One instruction, or bytes that are no instruction of the profile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListingLine {
    pub address: u32,
    /// The encoding, right aligned.
    pub word: u32,
    /// Length in bytes.
    pub size: u8,
    pub text: String,
    /// The symbol that starts here.
    pub symbol: Option<String>,
    /// Name of the branch target, with an offset when it is inside a function.
    pub target: Option<String>,
    pub source: Option<SourceLine>,
}

/// Disassembles memory for one core profile and one encoding mode.
///
/// Purpose: Show mixed 16-bit and 32-bit streams with names and source lines.
/// Reference: Req: FW-008, plans/20261230_215228_e200-sim-parallel-build.md
pub struct Disassembler<'a> {
    decoder: Decoder,
    vle: bool,
    pub firmware: Option<&'a Firmware>,
    pub debug: Option<&'a DebugInfo<'a>>,
}

impl<'a> Disassembler<'a> {
    pub fn new(profile: &CoreProfile, vle: bool) -> Self {
        Disassembler {
            decoder: Decoder::new(profile, vle),
            vle,
            firmware: None,
            debug: None,
        }
    }

    /// Lists `bytes`, which start at `address`. An instruction cut off by the end is data.
    pub fn list(&self, mut address: u32, mut bytes: &[u8]) -> Vec<ListingLine> {
        let mut out = vec![];
        while let Some((line, rest)) = self.next(address, bytes) {
            address = address.wrapping_add(line.size.into());
            bytes = rest;
            out.push(line);
        }
        out
    }

    fn next<'b>(&self, address: u32, bytes: &'b [u8]) -> Option<(ListingLine, &'b [u8])> {
        let size = match bytes {
            [] => return None,
            [a, b, ..] if self.vle => Decoder::vle_length(u16::from_be_bytes([*a, *b])) as usize,
            _ => 4,
        };
        let (code, rest) = bytes.split_at_checked(size).unwrap_or((bytes, &[]));
        let word = code.iter().fold(0, |w, b| w << 8 | u32::from(*b));
        let op = match code.len() {
            n if n == size => self.decoder.decode(word, address).ok(),
            _ => None,
        };
        let text = match (&op, code.len()) {
            (Some(op), _) => disassemble(op),
            (None, 4) => format!(".long 0x{word:08x}"),
            (None, 2) => format!(".short 0x{word:04x}"),
            (None, _) => {
                let list: Vec<_> = code.iter().map(|b| format!("0x{b:02x}")).collect();
                format!(".byte {}", list.join(", "))
            }
        };
        let named = self.firmware.and_then(|f| f.symbol_at(address));
        let target = op.as_ref().and_then(branch_target);
        let line = ListingLine {
            address,
            word,
            size: code.len() as u8,
            text,
            symbol: named
                .filter(|(_, at)| *at == 0)
                .map(|(s, _)| s.name.clone()),
            target: target.and_then(|t| self.firmware?.describe(t)),
            // Damaged debug information only costs the source lines.
            source: self.debug.and_then(|d| d.line(address).ok().flatten()),
        };
        Some((line, rest))
    }
}

/// The operand that the inventory marks as a branch target.
fn branch_target(op: &Op) -> Option<u32> {
    let operand = |name: &str| {
        let i = op.def.fields.iter().position(|f| f.name == name)?;
        op.args.get(i).copied()
    };
    let (before, _) = op.def.syntax.split_once(":pc}")?;
    let (_, name) = before.rsplit_once('{')?;
    let base = match operand("absolute") {
        None | Some(0) => op.pc,
        Some(_) => 0,
    };
    Some(base.wrapping_add(operand(name)?))
}

/// Formats a listing as text. A source line is printed where it changes.
pub fn render(lines: &[ListingLine]) -> String {
    let mut out = String::new();
    let mut last = None;
    for l in lines {
        // Writing to a String cannot fail.
        if let Some(s) = &l.symbol {
            let _ = writeln!(out, "\n{:08x} <{s}>:", l.address);
        }
        let place = l.source.as_ref().map(|s| (&s.file, s.line));
        if let Some((file, line)) = place.filter(|_| place != last) {
            let _ = writeln!(out, "; {file}:{line}");
        }
        last = place;
        let code = format!("{:0width$x}", l.word, width = usize::from(l.size) * 2);
        let _ = write!(out, "{:8x}:  {code:8}  {}", l.address, l.text);
        if let Some(t) = &l.target {
            let _ = write!(out, " <{t}>");
        }
        out.push('\n');
    }
    out
}
