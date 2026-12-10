use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use rusqlite::params;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::store::SCHEMA_VERSION;
use crate::{Error, Result, Store, data_dir, now_ms};

const MANIFEST_NAME: &str = "feeder-backup.json";
const DATABASE_NAME: &str = "feeder.db";
const FORMAT_VERSION: u32 = 1;
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const TREE_NAMES: [&str; 3] = ["media", "skills", "skills-disabled"];
const FILE_NAMES: [&str; 2] = ["settings.json", "curator.json"];
const FILE_MODE: u32 = 0o600;
const DIR_MODE: u32 = 0o700;
const MAX_MODE: u32 = 0o777;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum EntryKind {
    File,
    Dir,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    path: String,
    kind: EntryKind,
    size: u64,
    sha256: Option<String>,
    #[serde(default)]
    mode: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Manifest {
    format: u32,
    schema_version: i64,
    app_version: String,
    created_at: i64,
    entries: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupReport {
    pub dir: PathBuf,
    pub app_version: String,
    pub schema_version: i64,
    pub created_at: i64,
    pub files: usize,
    pub bytes: u64,
}

pub fn create(store: &Store, dest: &Path) -> Result<BackupReport> {
    let dest = resolve(dest)?;
    let source = resolve(store.dir())?;
    if dest == source || dest.starts_with(&source) || source.starts_with(&dest) {
        return Err(Error::Invalid("choose a backup folder outside the Feeder data folder".into()));
    }
    if dest.exists() {
        require_empty_dir(&dest)?;
    } else {
        ensure_parent(&dest)?;
    }
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    let name = dest
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| Error::Invalid(format!("choose a backup folder name in {}", parent.display())))?;
    let temporary = parent.join(format!(".{name}.feeder-tmp-{}-{:08x}", std::process::id(), fastrand::u32(..)));
    private_dir(&temporary)?;

    let assembled = assemble(store, &temporary);
    let manifest = match assembled {
        Ok(manifest) => manifest,
        Err(error) => {
            let _ = fs::remove_dir_all(&temporary);
            return Err(error);
        }
    };
    let written = serde_json::to_vec_pretty(&manifest)
        .map_err(|error| Error::Invalid(format!("can't write the backup manifest: {error}")))
        .and_then(|bytes| crate::atomic::create_private(&temporary.join(MANIFEST_NAME), &bytes).map_err(Error::from));
    if let Err(error) = written {
        let _ = fs::remove_dir_all(&temporary);
        return Err(error);
    }

    if dest.exists()
        && let Err(error) = fs::remove_dir(&dest)
    {
        let _ = fs::remove_dir_all(&temporary);
        return Err(error.into());
    }
    if let Err(error) = fs::rename(&temporary, &dest) {
        let _ = fs::remove_dir_all(&temporary);
        return Err(error.into());
    }
    Ok(report_for(dest, &manifest))
}

pub fn verify(dir: &Path) -> Result<BackupReport> {
    let dir = resolve(dir)?;
    let manifest = inspect(&dir)?;
    Ok(report_for(dir, &manifest))
}

pub fn restore(source: &Path, dest: &Path) -> Result<BackupReport> {
    let source = resolve(source)?;
    let dest = resolve(dest)?;
    let live = resolve(&data_dir())?;
    check_restore_paths(&source, &dest, &live)?;
    let manifest = inspect(&source)?;
    if dest.exists() {
        require_empty_dir(&dest)?;
    } else {
        ensure_parent(&dest)?;
    }
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    let name = dest
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| Error::Invalid(format!("choose a restore folder name in {}", parent.display())))?;
    let temporary = parent.join(format!(".{name}.feeder-restore-{}-{:08x}", std::process::id(), fastrand::u32(..)));
    private_dir(&temporary)?;

    let restored = write_entries(&source, &temporary, &manifest);
    if let Err(error) = restored {
        let _ = fs::remove_dir_all(&temporary);
        return Err(error);
    }
    if dest.exists()
        && let Err(error) = fs::remove_dir(&dest)
    {
        let _ = fs::remove_dir_all(&temporary);
        return Err(error.into());
    }
    if let Err(error) = fs::rename(&temporary, &dest) {
        let _ = fs::remove_dir_all(&temporary);
        return Err(error.into());
    }
    Ok(report_for(dest, &manifest))
}

fn check_restore_paths(source: &Path, dest: &Path, live: &Path) -> Result<()> {
    if source == dest || dest.starts_with(source) || source.starts_with(dest) {
        return Err(Error::Invalid("restore into a folder outside the backup".into()));
    }
    if dest == live || dest.starts_with(live) || live.starts_with(dest) {
        return Err(Error::Invalid("restore into a new folder, then replace the Feeder data folder while Feeder is stopped".into()));
    }
    Ok(())
}

fn assemble(store: &Store, target: &Path) -> Result<Manifest> {
    let schema_version = store.connection().query_row("PRAGMA user_version", [], |row| row.get(0))?;
    let database = target.join(DATABASE_NAME);
    let database_text = database.to_str().ok_or_else(|| Error::Invalid("the backup path is not valid UTF-8".into()))?;
    store.connection().execute("VACUUM INTO ?1", params![database_text])?;
    set_file_mode(&database, FILE_MODE)?;

    let mut entries = Vec::new();
    let (size, sha256) = digest_file(&database)?;
    entries.push(Entry { path: DATABASE_NAME.to_string(), kind: EntryKind::File, size, sha256: Some(sha256), mode: Some(FILE_MODE) });

    for name in TREE_NAMES {
        let source = store.dir().join(name);
        if source.exists() {
            copy_tree(&source, Path::new(name), &target.join(name), &mut entries)?;
        }
    }
    for name in FILE_NAMES {
        let source = store.dir().join(name);
        if source.exists() {
            let meta = fs::symlink_metadata(&source)?;
            if !meta.is_file() {
                return Err(Error::Invalid(format!("{} is not a regular file", source.display())));
            }
            let (size, sha256) = copy_file(&source, &target.join(name))?;
            entries.push(Entry { path: name.to_string(), kind: EntryKind::File, size, sha256: Some(sha256), mode: Some(file_mode(&meta)) });
        }
    }
    sort_and_check_entries(&mut entries)?;
    Ok(Manifest { format: FORMAT_VERSION, schema_version, app_version: APP_VERSION.to_string(), created_at: now_ms(), entries })
}

fn copy_tree(source: &Path, relative: &Path, target: &Path, entries: &mut Vec<Entry>) -> Result<()> {
    let meta = fs::symlink_metadata(source)?;
    if !meta.is_dir() {
        return Err(Error::Invalid(format!("{} is not a folder", source.display())));
    }
    private_dir(target)?;
    entries.push(Entry { path: path_text(relative)?, kind: EntryKind::Dir, size: 0, sha256: None, mode: Some(file_mode(&meta)) });
    for item in fs::read_dir(source)? {
        let item = item?;
        let name = item.file_name();
        let source_path = item.path();
        let target_path = target.join(&name);
        let child_relative = relative.join(&name);
        let kind = item.file_type()?;
        if kind.is_symlink() {
            return Err(Error::Invalid(format!("{} is a symlink; backups only copy regular files and folders", source_path.display())));
        }
        if kind.is_dir() {
            copy_tree(&source_path, &child_relative, &target_path, entries)?;
        } else if kind.is_file() {
            let meta = item.metadata()?;
            let (size, sha256) = copy_file(&source_path, &target_path)?;
            entries.push(Entry {
                path: path_text(&child_relative)?,
                kind: EntryKind::File,
                size,
                sha256: Some(sha256),
                mode: Some(file_mode(&meta)),
            });
        } else {
            return Err(Error::Invalid(format!("{} is not a regular file or folder", source_path.display())));
        }
    }
    Ok(())
}

fn inspect(dir: &Path) -> Result<Manifest> {
    let manifest_path = dir.join(MANIFEST_NAME);
    let text =
        fs::read_to_string(&manifest_path).map_err(|error| Error::Invalid(format!("can't read {}: {error}", manifest_path.display())))?;
    let mut manifest: Manifest = serde_json::from_str(&text)
        .map_err(|error| Error::Invalid(format!("{} is not a Feeder backup manifest: {error}", manifest_path.display())))?;
    if manifest.format != FORMAT_VERSION {
        return Err(Error::Invalid(format!(
            "this backup uses format {}; this version of Feeder reads format {FORMAT_VERSION}",
            manifest.format
        )));
    }
    if manifest.schema_version > SCHEMA_VERSION {
        return Err(Error::Invalid(format!(
            "this backup was written by a newer Feeder (schema {}, this version has schema {SCHEMA_VERSION})",
            manifest.schema_version
        )));
    }
    sort_and_check_entries(&mut manifest.entries)?;
    check_entry_paths(&manifest.entries)?;
    let database = dir.join(DATABASE_NAME);
    let database_meta =
        fs::symlink_metadata(&database).map_err(|error| Error::Invalid(format!("the backup has no readable database: {error}")))?;
    if !database_meta.is_file() {
        return Err(Error::Invalid("the backup database is not a regular file".into()));
    }
    verify_entries(dir, &manifest.entries)?;
    let database_version = check_database(&database)?;
    if database_version != manifest.schema_version {
        return Err(Error::Invalid(format!(
            "the backup database reports schema {database_version} but its manifest says {}",
            manifest.schema_version
        )));
    }
    Ok(manifest)
}

fn write_entries(source: &Path, target: &Path, manifest: &Manifest) -> Result<()> {
    for entry in manifest.entries.iter().filter(|entry| entry.kind == EntryKind::Dir) {
        let relative = relative_entry(&entry.path)?;
        private_dir(&target.join(relative))?;
    }
    for entry in manifest.entries.iter().filter(|entry| entry.kind == EntryKind::File) {
        let relative = relative_entry(&entry.path)?;
        let destination = target.join(&relative);
        if let Some(parent) = destination.parent() {
            private_dir(parent)?;
        }
        let (size, sha256) = copy_file(&source.join(&relative), &destination)?;
        if size != entry.size || entry.sha256.as_deref() != Some(sha256.as_str()) {
            return Err(Error::Invalid(format!("{} changed while restoring", entry.path)));
        }
        if let Some(mode) = entry.mode {
            set_file_mode(&destination, limited_mode(mode))?;
        }
    }
    for entry in manifest.entries.iter().filter(|entry| entry.kind == EntryKind::Dir) {
        if let Some(mode) = entry.mode {
            let relative = relative_entry(&entry.path)?;
            set_file_mode(&target.join(relative), limited_mode(mode))?;
        }
    }
    Ok(())
}

fn verify_entries(dir: &Path, entries: &[Entry]) -> Result<()> {
    for entry in entries {
        let relative = relative_entry(&entry.path)?;
        let path = dir.join(&relative);
        let meta = fs::symlink_metadata(&path).map_err(|error| Error::Invalid(format!("the backup is missing {}: {error}", entry.path)))?;
        if meta.file_type().is_symlink() {
            return Err(Error::Invalid(format!("the backup entry {} is a symlink", entry.path)));
        }
        match entry.kind {
            EntryKind::Dir => {
                if !meta.is_dir() {
                    return Err(Error::Invalid(format!("the backup entry {} should be a folder", entry.path)));
                }
            }
            EntryKind::File => {
                if !meta.is_file() {
                    return Err(Error::Invalid(format!("the backup entry {} should be a file", entry.path)));
                }
                let expected = entry
                    .sha256
                    .as_deref()
                    .ok_or_else(|| Error::Invalid(format!("the backup manifest has no checksum for {}", entry.path)))?;
                let (size, sha256) = digest_file(&path)?;
                if size != entry.size {
                    return Err(Error::Invalid(format!("{} is {size} bytes but the manifest says {}", entry.path, entry.size)));
                }
                if sha256 != expected {
                    return Err(Error::Invalid(format!("{} failed its checksum", entry.path)));
                }
            }
        }
    }
    Ok(())
}

fn check_database(path: &Path) -> Result<i64> {
    let connection = rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|error| Error::Invalid(format!("can't open the backup database: {error}")))?;
    let integrity: String = connection
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .map_err(|error| Error::Invalid(format!("the backup database failed its integrity check: {error}")))?;
    if integrity != "ok" {
        return Err(Error::Invalid(format!("the backup database failed its integrity check: {integrity}")));
    }
    connection
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(|error| Error::Invalid(format!("can't read the backup database schema: {error}")))
}

fn sort_and_check_entries(entries: &mut [Entry]) -> Result<()> {
    for entry in entries.iter_mut() {
        let relative = relative_entry(&entry.path)?;
        entry.path = path_text(&relative)?;
    }
    entries.sort_by(|left, right| left.path.cmp(&right.path));
    if entries.windows(2).any(|pair| pair[0].path == pair[1].path) {
        return Err(Error::Invalid("the backup manifest lists the same path twice".into()));
    }
    if !entries.iter().any(|entry| entry.path == DATABASE_NAME && entry.kind == EntryKind::File) {
        return Err(Error::Invalid("the backup manifest does not list its database".into()));
    }
    Ok(())
}

fn check_entry_paths(entries: &[Entry]) -> Result<()> {
    for entry in entries {
        let relative = relative_entry(&entry.path)?;
        check_entry_layout(&relative, entry.kind)?;
        if entry.kind == EntryKind::File {
            let expected =
                entry.sha256.as_deref().ok_or_else(|| Error::Invalid(format!("the backup manifest has no checksum for {}", entry.path)))?;
            if expected.len() != 64 || !expected.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()) {
                return Err(Error::Invalid(format!("the backup manifest has an invalid checksum for {}", entry.path)));
            }
        }
    }
    Ok(())
}

fn check_entry_layout(relative: &Path, kind: EntryKind) -> Result<()> {
    let text = relative.to_str().ok_or_else(|| Error::Invalid("the backup manifest has a path that is not valid UTF-8".into()))?;
    if text == DATABASE_NAME || FILE_NAMES.contains(&text) {
        return match kind {
            EntryKind::File => Ok(()),
            EntryKind::Dir => Err(Error::Invalid(format!("the backup manifest lists {text} as a folder"))),
        };
    }
    let mut components = relative.components();
    let Some(Component::Normal(first)) = components.next() else {
        return Err(Error::Invalid(format!("the backup manifest lists an unsafe path: {}", relative.display())));
    };
    if !is_tree_name(first) {
        return Err(Error::Invalid(format!("the backup manifest lists a path outside a Feeder data folder: {}", relative.display())));
    }
    if components.next().is_none() && kind != EntryKind::Dir {
        return Err(Error::Invalid(format!("the backup manifest lists the folder {} as a file", relative.display())));
    }
    Ok(())
}

fn is_tree_name(name: &OsStr) -> bool {
    name.to_str().is_some_and(|name| TREE_NAMES.contains(&name))
}

fn relative_entry(path: &str) -> Result<PathBuf> {
    let mut clean = PathBuf::new();
    for component in Path::new(path).components() {
        match component {
            Component::Normal(part) => clean.push(part),
            _ => return Err(Error::Invalid(format!("the backup entry {path} is not a safe relative path"))),
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(Error::Invalid("the backup manifest has an empty path".into()));
    }
    Ok(clean)
}

fn report_for(dir: PathBuf, manifest: &Manifest) -> BackupReport {
    let files = manifest.entries.iter().filter(|entry| entry.kind == EntryKind::File).collect::<Vec<_>>();
    BackupReport {
        dir,
        app_version: manifest.app_version.clone(),
        schema_version: manifest.schema_version,
        created_at: manifest.created_at,
        files: files.len(),
        bytes: files.iter().map(|entry| entry.size).sum(),
    }
}

fn digest_file(path: &Path) -> Result<(u64, String)> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        size += read as u64;
    }
    Ok((size, hex(&hasher.finalize())))
}

fn copy_file(source: &Path, target: &Path) -> Result<(u64, String)> {
    let mut input = File::open(source)?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true).mode(FILE_MODE);
    let mut output = options.open(target)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        output.write_all(&buffer[..read])?;
        size += read as u64;
    }
    output.sync_all()?;
    Ok((size, hex(&hasher.finalize())))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(DIGITS[usize::from(byte >> 4)] as char);
        text.push(DIGITS[usize::from(byte & 0x0f)] as char);
    }
    text
}

fn path_text(path: &Path) -> Result<String> {
    path.to_str().map(str::to_string).ok_or_else(|| Error::Invalid(format!("the backup path {} is not valid UTF-8", path.display())))
}

fn absolute(path: &Path) -> Result<PathBuf> {
    std::path::absolute(path).map_err(Error::from)
}

fn normalize(path: &Path) -> PathBuf {
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                clean.pop();
            }
            Component::CurDir => {}
            other => clean.push(other.as_os_str()),
        }
    }
    clean
}

fn resolve(path: &Path) -> Result<PathBuf> {
    let normalized = normalize(&absolute(path)?);
    let mut probe = normalized.as_path();
    let mut missing = Vec::new();
    loop {
        match fs::canonicalize(probe) {
            Ok(mut resolved) => {
                for part in missing.iter().rev() {
                    resolved.push(part);
                }
                return Ok(resolved);
            }
            Err(_) => {
                let Some(name) = probe.file_name() else {
                    return Ok(normalized);
                };
                missing.push(name.to_os_string());
                let Some(parent) = probe.parent() else {
                    return Ok(normalized);
                };
                probe = parent;
            }
        }
    }
}

fn ensure_parent(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    Ok(())
}

fn require_empty_dir(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(Error::Invalid(format!("{} is not a folder", path.display())));
    }
    if let Some(first) = fs::read_dir(path)?.next() {
        let name = first?.file_name();
        return Err(Error::Invalid(format!("{} is not empty: it already contains {}", path.display(), name.to_string_lossy())));
    }
    Ok(())
}

fn private_dir(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true).mode(DIR_MODE);
    builder.create(path)?;
    set_file_mode(path, DIR_MODE)?;
    Ok(())
}

fn set_file_mode(path: &Path, mode: u32) -> Result<()> {
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    Ok(())
}

fn file_mode(meta: &fs::Metadata) -> u32 {
    meta.permissions().mode() & MAX_MODE
}

fn limited_mode(mode: u32) -> u32 {
    mode & MAX_MODE
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::SkillDraft;
    use crate::{NewUpdate, Settings, Theme};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89";

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!("feeder-backup-{tag}-{}-{:08x}", std::process::id(), fastrand::u32(..)));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn seeded(tag: &str) -> (Scratch, Store, PathBuf) {
        let scratch = Scratch::new(tag);
        let data = scratch.path().join("data");
        let store = Store::open(&data).unwrap();
        let project = store.project_named("Alpha", None).unwrap();
        let image = scratch.path().join("shot.png");
        fs::write(&image, PNG).unwrap();
        store
            .post(
                project.id,
                NewUpdate {
                    agent: "Claude Code".into(),
                    body: "Done: added portable backups.".into(),
                    screenshots: vec![image],
                    ..NewUpdate::default()
                },
            )
            .unwrap();
        store.create_skill(&SkillDraft::new("sample-skill", "Use when testing backups.", "# Sample\n\nRead this.\n")).unwrap();
        Settings { theme: Theme::Light, ..Settings::default() }.save(&data).unwrap();
        fs::write(data.join("curator.json"), r#"{"default":"codex"}"#).unwrap();
        (scratch, store, data)
    }

    #[test]
    fn backup_and_restore_keep_rows_media_skills_and_settings() {
        let (scratch, store, _data) = seeded("round-trip");
        let backup = scratch.path().join("backup");
        let report = create(&store, &backup).unwrap();
        assert!(report.files >= 4);
        assert_eq!(report.schema_version, SCHEMA_VERSION);
        drop(store);

        let dest = scratch.path().join("restore");
        let restored = restore(&backup, &dest).unwrap();
        assert_eq!(restored.schema_version, report.schema_version);
        assert_eq!(restored.files, report.files);

        let reopened = Store::open(&dest).unwrap();
        let project = reopened.find_project("Alpha").unwrap().unwrap();
        let feed = reopened.feed(project.id, 10, None).unwrap();
        assert_eq!(feed.len(), 1);
        assert_eq!(feed[0].body, "Done: added portable backups.");
        assert_eq!(feed[0].media.len(), 1);
        assert!(feed[0].media[0].path.starts_with(&dest));
        assert_eq!(fs::read(&feed[0].media[0].path).unwrap(), PNG);
        assert_eq!(reopened.skill("sample-skill").unwrap().unwrap().description, "Use when testing backups.");
        assert!(fs::read_to_string(dest.join("skills/sample-skill/SKILL.md")).unwrap().contains("# Sample"));
        assert_eq!(Settings::load(&dest), Settings { theme: Theme::Light, ..Settings::default() });
        assert_eq!(fs::read_to_string(dest.join("curator.json")).unwrap(), r#"{"default":"codex"}"#);
    }

    #[test]
    fn backup_reads_the_store_without_changing_it() {
        let (scratch, store, data) = seeded("read-only");
        store.connection().execute_batch("PRAGMA user_version = 9").unwrap();
        drop(store);
        let database = data.join(DATABASE_NAME);
        let before = digest_file(&database).unwrap();
        let backup = scratch.path().join("backup");
        let store = Store::open_read_only(&data).unwrap();
        let report = create(&store, &backup).unwrap();
        assert_eq!(report.schema_version, 9);
        drop(store);
        assert_eq!(digest_file(&database).unwrap(), before);
        let version = check_database(&database).unwrap();
        assert_eq!(version, 9);
    }

    #[test]
    fn backup_and_restore_keep_file_modes() {
        let (scratch, store, data) = seeded("modes");
        let script = data.join("skills/sample-skill/run.sh");
        fs::write(&script, "#!/bin/sh\n").unwrap();
        set_file_mode(&script, 0o755).unwrap();
        let backup = scratch.path().join("backup");
        create(&store, &backup).unwrap();
        drop(store);

        let dest = scratch.path().join("restore");
        restore(&backup, &dest).unwrap();
        let restored = dest.join("skills/sample-skill/run.sh");
        assert_eq!(fs::metadata(&restored).unwrap().permissions().mode() & 0o777, 0o755);
    }

    #[test]
    fn verify_rejects_a_changed_media_file() {
        let (scratch, store, _data) = seeded("corrupt-media");
        let backup = scratch.path().join("backup");
        create(&store, &backup).unwrap();
        let media = backup.join("media");
        let file = fs::read_dir(&media).unwrap().next().unwrap().unwrap().path();
        let mut bytes = fs::read(&file).unwrap();
        bytes[0] ^= 0xff;
        fs::write(&file, bytes).unwrap();
        let error = verify(&backup).unwrap_err();
        assert!(error.to_string().contains("checksum") || error.to_string().contains("bytes"), "{error}");
    }

    #[test]
    fn verify_rejects_a_truncated_database() {
        let (scratch, store, _data) = seeded("truncated-db");
        let backup = scratch.path().join("backup");
        create(&store, &backup).unwrap();
        let database = backup.join(DATABASE_NAME);
        let length = fs::metadata(&database).unwrap().len();
        OpenOptions::new().write(true).open(&database).unwrap().set_len(length / 2).unwrap();
        assert!(check_database(&database).is_err());
        let error = verify(&backup).unwrap_err();
        assert!(error.to_string().contains("checksum") || error.to_string().contains("bytes"), "{error}");
    }

    #[test]
    fn verify_rejects_a_newer_schema() {
        let (scratch, store, _data) = seeded("newer-schema");
        let backup = scratch.path().join("backup");
        create(&store, &backup).unwrap();
        let manifest_path = backup.join(MANIFEST_NAME);
        let mut manifest: serde_json::Value = serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
        manifest["schema_version"] = serde_json::json!(SCHEMA_VERSION + 1);
        fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
        let error = verify(&backup).unwrap_err();
        assert!(error.to_string().contains("newer Feeder"), "{error}");
    }

    #[test]
    fn verify_rejects_a_manifest_path_listed_twice() {
        let (scratch, store, _data) = seeded("duplicate-path");
        let backup = scratch.path().join("backup");
        create(&store, &backup).unwrap();
        let manifest_path = backup.join(MANIFEST_NAME);
        let mut manifest: serde_json::Value = serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
        let entries = manifest["entries"].as_array_mut().unwrap();
        let mut duplicate = entries.iter().find(|entry| entry["kind"] == serde_json::json!("dir")).cloned().expect("a folder entry");
        duplicate["path"] = serde_json::json!(format!("{}/.", duplicate["path"].as_str().unwrap()));
        entries.push(duplicate);
        fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
        let error = verify(&backup).unwrap_err();
        assert!(error.to_string().contains("twice"), "{error}");
    }

    #[test]
    fn verify_rejects_a_manifest_path_outside_the_layout() {
        let (scratch, store, _data) = seeded("foreign-path");
        let backup = scratch.path().join("backup");
        create(&store, &backup).unwrap();
        let manifest_path = backup.join(MANIFEST_NAME);
        let mut manifest: serde_json::Value = serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
        let entries = manifest["entries"].as_array_mut().unwrap();
        let mut extra = entries.iter().find(|entry| entry["path"] == serde_json::json!(DATABASE_NAME)).cloned().expect("a database entry");
        extra["path"] = serde_json::json!("hooks/start.sh");
        entries.push(extra);
        fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
        let error = verify(&backup).unwrap_err();
        assert!(error.to_string().contains("outside a Feeder data folder"), "{error}");
    }

    #[test]
    fn create_refuses_a_destination_that_resolves_into_the_data_folder() {
        let (scratch, store, _data) = seeded("create-containment");
        fs::create_dir_all(scratch.path().join("other")).unwrap();
        let dest = scratch.path().join("other/../data/backup");
        let error = create(&store, &dest).unwrap_err();
        assert!(error.to_string().contains("outside the Feeder data folder"), "{error}");
    }

    #[test]
    fn restore_refuses_a_destination_that_resolves_into_the_live_folder() {
        let (scratch, store, data) = seeded("live-containment");
        let backup = scratch.path().join("backup");
        create(&store, &backup).unwrap();
        fs::create_dir_all(scratch.path().join("other")).unwrap();
        let source = resolve(&backup).unwrap();
        let dest = resolve(&scratch.path().join("other/../data/restore")).unwrap();
        let live = resolve(&data).unwrap();
        let error = check_restore_paths(&source, &dest, &live).unwrap_err();
        assert!(error.to_string().contains("Feeder data folder"), "{error}");
    }

    #[test]
    fn restore_refuses_a_non_empty_folder() {
        let (scratch, store, _data) = seeded("occupied");
        let backup = scratch.path().join("backup");
        create(&store, &backup).unwrap();
        let dest = scratch.path().join("occupied");
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("keep.txt"), "keep").unwrap();
        let error = restore(&backup, &dest).unwrap_err();
        assert!(error.to_string().contains("not empty"), "{error}");
        assert!(error.to_string().contains("keep.txt"), "{error}");
        assert_eq!(fs::read_to_string(dest.join("keep.txt")).unwrap(), "keep");
    }
}
