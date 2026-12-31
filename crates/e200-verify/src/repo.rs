//! Access to the working tree and its history through `git`.

use crate::Result;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The root of the checkout this crate was built from.
pub fn root() -> PathBuf {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    here.ancestors().nth(2).unwrap_or(here).to_path_buf()
}

/// Runs a program in `dir` and returns its standard output, or an error with its messages.
pub fn output(dir: &Path, program: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(program).current_dir(dir).args(args).output()?;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stderr);
        return Err(format!("{program} {}: {}", args.join(" "), text.trim()).into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Tracked and new files, relative to `root`, without ignored files and submodule contents.
pub fn files(root: &Path) -> Result<Vec<String>> {
    let args = ["ls-files", "--cached", "--others", "--exclude-standard"];
    let mut list: Vec<String> = output(root, "git", &args)?
        .lines()
        .filter(|f| root.join(f).is_file())
        .map(str::to_string)
        .collect();
    list.sort();
    list.dedup();
    Ok(list)
}

/// The commit id, with `-dirty` when the working tree differs from it.
pub fn revision(root: &Path) -> Result<String> {
    let id = output(root, "git", &["rev-parse", "HEAD"])?;
    let dirty = !output(root, "git", &["status", "--porcelain"])?.is_empty();
    Ok(id.trim().to_string() + if dirty { "-dirty" } else { "" })
}
