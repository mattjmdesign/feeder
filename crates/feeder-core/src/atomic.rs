use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

pub fn create_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

pub fn replace_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let directory = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(directory)?;
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("file");
    clear_stale_temporaries(directory, name);
    let temporary = directory.join(format!(".{name}.tmp-{}-{:08x}", std::process::id(), fastrand::u32(..)));
    create_private(&temporary, bytes).and_then(|()| std::fs::rename(&temporary, path)).inspect_err(|_| {
        let _ = std::fs::remove_file(&temporary);
    })?;
    sync_directory(directory)
}

fn clear_stale_temporaries(directory: &Path, name: &str) {
    let prefix = format!(".{name}.tmp-");
    let Ok(entries) = std::fs::read_dir(directory) else { return };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with(&prefix) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(unix)]
fn sync_directory(directory: &Path) -> io::Result<()> {
    File::open(directory)?.sync_all()
}

#[cfg(not(unix))]
fn sync_directory(_directory: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("feeder-atomic-{tag}-{}-{}", std::process::id(), fastrand::u32(..)))
    }

    #[test]
    fn replaces_a_file_atomically_and_keeps_the_private_mode() {
        let dir = scratch("replace");
        let path = dir.join("settings.json");
        replace_private(&path, b"first").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        replace_private(&path, b"second").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn create_private_refuses_to_overwrite() {
        let dir = scratch("new");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("backup");
        create_private(&path, b"keep").unwrap();
        assert!(create_private(&path, b"replace").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"keep");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn replacing_clears_stale_temporaries_and_writes_the_new_bytes() {
        let dir = scratch("stale");
        let path = dir.join("settings.json");
        replace_private(&path, b"first").unwrap();
        let stale = dir.join(".settings.json.tmp-999-0badf00d");
        let unrelated = dir.join(".other.json.tmp-999-0badf00d");
        std::fs::write(&stale, b"half written").unwrap();
        std::fs::write(&unrelated, b"another file's temp").unwrap();

        replace_private(&path, b"second").unwrap();

        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        assert!(!stale.exists(), "the stale temporary for this file is gone");
        assert!(unrelated.exists(), "another file's temporary is left alone");
        std::fs::remove_dir_all(dir).ok();
    }
}
