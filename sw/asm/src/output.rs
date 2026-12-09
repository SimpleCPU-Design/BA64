//! Writing the program image to disk.
//!
//! 'write_files' produces '<base>.bin' and '<base>.hex' together: both are
//! first written to temporary files and only renamed into place once both
//! writes have succeeded, so a failed run never leaves a mismatched pair.

use std::env::temp_dir;
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::image::to_hex;
use crate::output;

/// An I/O error together with the path it happened on
#[derive(Debug)]
pub struct WriteError {
    pub path: PathBuf,
    pub source: io::Error,
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "cannot write {}: {}", self.path.display(), self.source)
    }
}

impl std::error::Error for WriteError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

/// '<base>.<ext>', appending instead of replacing, so 'build/example.v1' becomes 'build/example.v1.bin'
pub fn output_path(base: &Path, ext: &str) -> PathBuf {
    let mut s = OsString::from(base.as_os_str());
    s.push(".");
    s.push(ext);
    PathBuf::from(s)
}

fn tmp_path(path: &Path) -> PathBuf {
    let mut s = OsString::from(path.as_os_str());
    s.push(".tmp");
    PathBuf::from(s)
}

fn err(path: &Path) -> impl FnOnce(io::Error) -> WriteError + '_ {
    move |source| WriteError {
        path: path.to_path_buf(),
        source,
    }
}

/// Writes '<base>.bin' (the image bytes) and '<base>.hex' ('to_hex' of
/// them). Creates the parent directory if needed. On error, the existing
/// output files are left as they were and no temp file remains.
pub fn write_files(base: &Path, image: &[u8]) -> Result<(), WriteError> {
    let bin = output_path(base, "bin");
    let hex = output_path(base, "hex");
    let bin_tmp = tmp_path(&bin);
    let hex_tmp = tmp_path(&hex);

    if let Some(dir) = bin.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir).map_err(err(dir))?;
    }

    let staged = fs::write(&bin_tmp, image)
        .map_err(err(&bin_tmp))
        .and_then(|()| fs::write(&hex_tmp, to_hex(image)).map_err(err(&hex_tmp)));
    if let Err(e) = staged {
        let _ = fs::remove_file(&bin_tmp);
        let _ = fs::remove_file(&hex_tmp);
        return Err(e);
    }

    fs::rename(&bin_tmp, &bin).map_err(err(&bin))?;
    fs::rename(&hex_tmp, &hex).map_err(err(&hex))?;
    Ok(())
}

/// Deletes '<base>.bin' and '<base>.hex' if they exist. Called when
/// assembly fails, so a stale image from an earlier run cannot be
/// picked up by the diff runner.
pub fn remove_files(base: &Path) -> Result<(), WriteError> {
    for ext in ["bin", "hex"] {
        let path = output_path(base, ext);
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(WriteError { path, source: e }),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh, empty directory under the system temp dir.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ba64-asm-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn image() -> Vec<u8> {
        (1..=16).collect()
    }

    #[test]
    fn output_path_appends_extension() {
        assert_eq!(
            output_path(Path::new("build/prog"), "bin"),
            PathBuf::from("build/prog.bin")
        );
        assert_eq!(
            output_path(Path::new("build/prog.v1"), "hex"),
            PathBuf::from("build/prog.v1.hex")
        );
    }

    #[test]
    fn writes_both_files() {
        let dir = scratch("both");
        let base = dir.join("prog");
        write_files(&base, &image()).unwrap();

        assert_eq!(fs::read(dir.join("prog.bin")).unwrap(), image());
        assert_eq!(
            fs::read_to_string(dir.join("prog.hex")).unwrap(),
            to_hex(&image())
        );

        let mut names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["prog.bin", "prog.hex"], "no temporary files left");
    }

    #[test]
    fn creates_missing_parent_directory() {
        let dir = scratch("parent");
        let base = dir.join("a/b/prog");
        write_files(&base, &image()).unwrap();
        assert!(dir.join("a/b/prog.bin").is_file());
        assert!(dir.join("a/b/prog.hex").is_file());
    }

    #[test]
    fn failure_keeps_old_files_and_cleans_up() {
        let dir = scratch("failure");
        let base = dir.join("prog");
        fs::write(dir.join("prog.bin"), b"old bin").unwrap();
        fs::write(dir.join("prog.hex"), b"old hex").unwrap();
        // A directory where the .hex temp file should go makes that write fail.
        fs::create_dir(dir.join("prog.hex.tmp")).unwrap();

        assert!(write_files(&base, &image()).is_err());
        assert_eq!(fs::read(dir.join("prog.bin")).unwrap(), b"old bin");
        assert_eq!(fs::read(dir.join("prog.hex")).unwrap(), b"old hex");
        assert!(!dir.join("prog.bin.tmp").exists());
    }

    #[test]
    fn remove_files_deletes_both() {
        let dir = scratch("remove");
        let base = dir.join("prog");
        write_files(&base, &image()).unwrap();
        remove_files(&base).unwrap();
        assert!(!dir.join("prog.bin").exists());
        assert!(!dir.join("prog.hex").exists());
    }

    #[test]
    fn remove_files_when_absent_is_ok() {
        let dir = scratch("absent");
        remove_files(&dir.join("prog")).unwrap();
    }
}
