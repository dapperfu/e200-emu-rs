use crate::elf::LoadError;
use addr2line::{Context, Location};
use gimli::{BigEndian, Dwarf, EndianSlice};
use serde::{Deserialize, Serialize};

type Slice<'a> = EndianSlice<'a, BigEndian>;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceLine {
    /// The path as recorded by the compiler, joined with its working directory.
    pub file: String,
    pub line: u32,
    /// Zero when unknown.
    pub column: u32,
}

/// A function that is active at an address.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Frame {
    pub function: Option<String>,
    /// In the innermost frame the line of the address, in the others the line of the call.
    pub source: Option<SourceLine>,
}

/// Source lines and functions of a program, from its DWARF sections.
///
/// Reference: Req: FW-007, plans/20261230_215228_e200-sim-parallel-build.md
pub struct DebugInfo<'a>(Context<Slice<'a>>);

fn source(l: Location<'_>) -> Option<SourceLine> {
    Some(SourceLine {
        file: l.file?.into(),
        line: l.line?,
        column: l.column.unwrap_or(0),
    })
}

fn damaged(e: gimli::Error) -> LoadError {
    LoadError(format!("the debug information is damaged: {e}"))
}

/// True when `path` ends with the components of `suffix`.
fn names_file(path: &str, suffix: &str) -> bool {
    let is_separator = |c| c == '/' || c == '\\';
    path.strip_suffix(suffix).is_some_and(|rest| {
        rest.is_empty() || rest.ends_with(is_separator) || suffix.starts_with(is_separator)
    })
}

impl<'a> DebugInfo<'a> {
    /// `section` returns the content of a section, or nothing.
    pub(crate) fn new(section: impl Fn(&str) -> &'a [u8]) -> Result<Self, LoadError> {
        let load = |id: gimli::SectionId| Ok(EndianSlice::new(section(id.name()), BigEndian));
        let dwarf = Dwarf::load(load).map_err(damaged)?;
        Context::from_dwarf(dwarf).map(DebugInfo).map_err(damaged)
    }

    pub fn line(&self, address: u32) -> Result<Option<SourceLine>, LoadError> {
        let found = self.0.find_location(address.into()).map_err(damaged)?;
        Ok(found.and_then(source))
    }

    /// The functions active at an address, innermost first. More than one means inlining.
    pub fn frames(&self, address: u32) -> Result<Vec<Frame>, LoadError> {
        let lookup = self.0.find_frames(address.into());
        let mut frames = lookup.skip_all_loads().map_err(damaged)?;
        let mut out = vec![];
        while let Some(f) = frames.next().map_err(damaged)? {
            let name = f.function.map(|n| n.raw_name().map(|n| n.into_owned()));
            out.push(Frame {
                function: name.transpose().map_err(damaged)?,
                source: f.location.and_then(source),
            });
        }
        Ok(out)
    }

    /// Addresses where the code of a source line starts. `file` may be the end of a path.
    ///
    /// Purpose: Place breakpoints by source line.
    /// Constraints: When the line has no code, the next line of the file that has code is used.
    /// The first value of the result is the line that was used.
    pub fn addresses(&self, file: &str, line: u32) -> Result<Option<(u32, Vec<u32>)>, LoadError> {
        let ranges = self.0.find_location_range(0, 1 << 32).map_err(damaged)?;
        let mut best: Option<(u32, Vec<u32>)> = None;
        // End and line of the previous range, to join ranges that differ only in column.
        let mut last = (0, 0);
        for (start, size, place) in ranges {
            let here = place.line.unwrap_or(0);
            let joined = last == (start, here);
            last = (start.saturating_add(size), here);
            let usable = here >= line && place.file.is_some_and(|f| names_file(f, file));
            let Ok(start) = u32::try_from(start) else {
                continue;
            };
            match &mut best {
                _ if !usable => {}
                Some((l, _)) if *l < here => {}
                Some((l, found)) if *l == here => {
                    if !joined && !found.contains(&start) {
                        found.push(start);
                    }
                }
                _ => best = Some((here, vec![start])),
            }
        }
        Ok(best)
    }
}
