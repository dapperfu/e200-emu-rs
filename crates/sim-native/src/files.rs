//! Bounded reads and atomic writes.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;

/// Reads a whole file of at most `max` bytes.
///
/// Reference: Req: SEC-002, plans/20261230_215228_e200-sim-parallel-build.md
pub fn read(path: &Path, max: u64) -> io::Result<Vec<u8>> {
    let named = |e: io::Error| io::Error::new(e.kind(), format!("{}: {e}", path.display()));
    let file = File::open(path).map_err(named)?;
    let mut out = vec![];
    file.take(max.saturating_add(1))
        .read_to_end(&mut out)
        .map_err(named)?;
    if out.len() as u64 > max {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            format!("{}: longer than {max} bytes", path.display()),
        ));
    }
    Ok(out)
}

/// Reads a UTF-8 file of at most `max` bytes.
pub fn read_text(path: &Path, max: u64) -> io::Result<String> {
    String::from_utf8(read(path, max)?).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{}: {e}", path.display()),
        )
    })
}

/// Writes a file so that readers see the old content or all of the new content.
///
/// Rationale: A rename within one directory is atomic. An interrupted write leaves only the
/// temporary file, never a short result that looks complete.
/// Reference: Req: SAFE-009, plans/20261230_215228_e200-sim-parallel-build.md
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a file name"))?;
    let mut temp = std::ffi::OsString::from(".");
    temp.push(name);
    temp.push(format!(".{}.tmp", std::process::id()));
    let temp = path.with_file_name(temp);
    let write = || {
        let mut f = File::create_new(&temp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&temp, path)
    };
    write().inspect_err(|e| {
        // An existing temporary file belongs to another writer.
        if e.kind() != io::ErrorKind::AlreadyExists {
            let _ = fs::remove_file(&temp);
        }
    })
}
