use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::{Error, Result};

pub const MAX_SKILL_FILES: usize = 512;
pub const MAX_SKILL_BYTES: u64 = 16 * 1024 * 1024;
const MAX_DEPTH: usize = 8;
const SKIPPED_DIRS: [&str; 2] = ["node_modules", "target"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillFile {
    pub path: String,
    pub digest: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillTree {
    pub files: Vec<SkillFile>,
    pub bytes: u64,
    pub hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillContent {
    pub path: String,
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillDirEntry {
    pub path: String,
    pub name: String,
    pub mime_type: String,
    pub is_dir: bool,
}

pub fn read_tree(root: &Path) -> Result<SkillTree> {
    let root = root.canonicalize().map_err(Error::Io)?;
    if !root.is_dir() {
        return Err(Error::Invalid(format!("{} is not a skill folder", root.display())));
    }
    let mut files = Vec::new();
    let mut bytes = 0_u64;
    let mut seen = HashSet::from([root.clone()]);
    walk(&root, &root, "", 0, &mut files, &mut bytes, &mut seen)?;
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let hash = manifest_hash(&files);
    Ok(SkillTree { files, bytes, hash })
}

#[allow(clippy::too_many_arguments)]
fn walk(
    root: &Path,
    dir: &Path,
    prefix: &str,
    depth: usize,
    files: &mut Vec<SkillFile>,
    bytes: &mut u64,
    seen: &mut HashSet<PathBuf>,
) -> Result<()> {
    if depth > MAX_DEPTH {
        return Err(Error::Invalid(format!("skill folders nest deeper than {MAX_DEPTH} levels")));
    }
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let rel = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
        let real = entry.path().canonicalize()?;
        if !real.starts_with(root) {
            return Err(Error::Invalid(format!("`{rel}` points outside the skill folder")));
        }
        let meta = std::fs::metadata(&real)?;
        if meta.is_dir() {
            if SKIPPED_DIRS.contains(&name.as_str()) || !seen.insert(real.clone()) {
                continue;
            }
            walk(root, &real, &rel, depth + 1, files, bytes, seen)?;
        } else if meta.is_file() {
            if files.len() >= MAX_SKILL_FILES {
                return Err(Error::Invalid(format!("a skill may hold at most {MAX_SKILL_FILES} files")));
            }
            *bytes = bytes
                .checked_add(meta.len())
                .filter(|total| *total <= MAX_SKILL_BYTES)
                .ok_or_else(|| Error::Invalid(format!("a skill may hold at most {} MiB", MAX_SKILL_BYTES / (1024 * 1024))))?;
            let data = std::fs::read(&real)?;
            files.push(SkillFile { path: rel, digest: digest(&data), size: meta.len() });
        }
    }
    Ok(())
}

pub fn manifest_hash(files: &[SkillFile]) -> String {
    let mut hasher = Sha256::new();
    for file in files {
        hasher.update(file.path.as_bytes());
        hasher.update([0]);
        hasher.update(file.digest.as_bytes());
        hasher.update(b"\n");
    }
    hex(&hasher.finalize())
}

pub fn digest(data: &[u8]) -> String {
    format!("sha256:{}", hex(&Sha256::digest(data)))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn copy_tree(source: &Path, target: &Path, files: &[SkillFile]) -> Result<()> {
    for file in files {
        let from = source.join(&file.path);
        let to = target.join(&file.path);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(&from, &to)?;
        if digest(&std::fs::read(&to)?) != file.digest {
            return Err(Error::Invalid(format!("{} changed while it was being copied", from.display())));
        }
    }
    Ok(())
}

pub fn relative(rel: &str) -> Result<PathBuf> {
    let path = Path::new(rel);
    if path.is_absolute() || path.components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir)) {
        return Err(Error::Invalid(format!("`{rel}` must stay inside the skill folder")));
    }
    Ok(path.to_path_buf())
}

pub fn safe_join(root: &Path, rel: &str) -> Result<PathBuf> {
    let root = root.canonicalize().map_err(Error::Io)?;
    let candidate = if rel.trim().is_empty() { root.clone() } else { root.join(relative(rel)?) };
    let resolved = candidate.canonicalize().map_err(|_| Error::NotFound(format!("no skill file `{rel}`")))?;
    if !resolved.starts_with(&root) {
        return Err(Error::Invalid(format!("`{rel}` must stay inside the skill folder")));
    }
    Ok(resolved)
}

pub fn read_file(root: &Path, rel: &str) -> Result<SkillContent> {
    let path = safe_join(root, rel)?;
    let meta = std::fs::metadata(&path)?;
    if !meta.is_file() {
        return Err(Error::NotFound(format!("`{rel}` is not a file")));
    }
    if meta.len() > MAX_SKILL_BYTES {
        return Err(Error::Invalid(format!("`{rel}` is larger than {} MiB", MAX_SKILL_BYTES / (1024 * 1024))));
    }
    let bytes = std::fs::read(&path)?;
    let mime_type = mime_for(&path).to_string();
    Ok(SkillContent { path: rel.to_string(), mime_type, bytes })
}

pub fn list_dir(root: &Path, rel: &str) -> Result<Vec<SkillDirEntry>> {
    let path = safe_join(root, rel)?;
    if !path.is_dir() {
        return Err(Error::NotFound(format!("`{rel}` is not a folder")));
    }
    let mut entries: Vec<_> = std::fs::read_dir(&path)?.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().to_string();
        if name == ".DS_Store" {
            continue;
        }
        let meta = std::fs::symlink_metadata(entry.path())?;
        let real = if meta.file_type().is_symlink() {
            std::fs::canonicalize(entry.path()).map_err(|_| Error::NotFound(format!("broken link `{name}`")))?
        } else {
            entry.path()
        };
        if !real.starts_with(&path) {
            continue;
        }
        let meta = std::fs::metadata(&real)?;
        let is_dir = meta.is_dir();
        let path = if rel.trim().is_empty() { name.clone() } else { format!("{}/{}", rel.trim_end_matches('/'), name) };
        let mime_type = if is_dir { "inode/directory".to_string() } else { mime_for(&real).to_string() };
        out.push(SkillDirEntry { path, name, mime_type, is_dir });
    }
    Ok(out)
}

pub fn encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(char::from(byte));
        } else {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
    }
    out
}

pub fn decode_path(encoded: &str) -> Result<String> {
    let bytes = encoded.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = encoded.get(i + 1..i + 3).ok_or_else(|| Error::Invalid("truncated percent escape in skill URI".into()))?;
            out.push(u8::from_str_radix(hex, 16).map_err(|_| Error::Invalid("invalid percent escape in skill URI".into()))?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| Error::Invalid("skill URI is not valid UTF-8".into()))
}

pub fn skill_uri(name: &str, path: &str) -> String {
    format!("skill://{name}/{}", encode_path(path))
}

pub fn parse_skill_uri(uri: &str) -> Option<(&str, String)> {
    let rest = uri.strip_prefix("skill://")?;
    let (name, path) = rest.split_once('/')?;
    if name.is_empty() {
        return None;
    }
    decode_path(path).ok().map(|path| (name, path))
}

pub fn mime_for(path: &Path) -> &'static str {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    match ext.as_str() {
        "md" | "markdown" => "text/markdown",
        "json" => "application/json",
        "yaml" | "yml" => "application/yaml",
        "toml" => "application/toml",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" | "cjs" => "text/javascript",
        "ts" | "mts" | "cts" => "text/typescript",
        "jsx" | "tsx" => "text/plain",
        "rs" | "py" | "rb" | "go" | "java" | "kt" | "swift" | "c" | "h" | "cpp" | "hpp" | "txt" | "log" | "xml" | "csv" | "tsv" | "sql"
        | "ini" | "conf" | "env" => "text/plain",
        "sh" | "bash" | "zsh" => "text/x-shellscript",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("feeder-skill-files-{tag}-{}-{}", std::process::id(), fastrand::u32(..)));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn tree_hashes_sorted_files_skips_build_dirs_and_rejects_escaped_links() {
        let dir = Scratch::new("tree");
        std::fs::create_dir_all(dir.0.join("references")).unwrap();
        std::fs::create_dir_all(dir.0.join("target")).unwrap();
        std::fs::write(dir.0.join("SKILL.md"), b"# Skill\n").unwrap();
        std::fs::write(dir.0.join("references/check.md"), b"check\n").unwrap();
        std::fs::write(dir.0.join("target/junk"), b"junk\n").unwrap();
        let tree = read_tree(&dir.0).unwrap();
        let paths: Vec<&str> = tree.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["SKILL.md", "references/check.md"]);
        assert_eq!(tree.bytes, 14);
        assert_eq!(tree.files[0].digest, "sha256:74daeff849609b74a42500aff45eb6229a086907ab1b2badae4c29ed4fc10e3c");

        let outside = dir.0.join("../outside.txt");
        std::fs::write(&outside, b"outside\n").unwrap();
        std::os::unix::fs::symlink(&outside, dir.0.join("escape.md")).unwrap();
        assert!(read_tree(&dir.0).is_err());
        std::fs::remove_file(outside).ok();
    }

    #[test]
    fn hidden_files_and_folders_never_enter_the_tree() {
        let dir = Scratch::new("hidden");
        std::fs::create_dir_all(dir.0.join(".config")).unwrap();
        std::fs::create_dir_all(dir.0.join(".aws")).unwrap();
        std::fs::write(dir.0.join("SKILL.md"), b"# Skill\n").unwrap();
        std::fs::write(dir.0.join("notes.md"), b"notes\n").unwrap();
        for hidden in [".env", ".npmrc", ".source", ".DS_Store", ".config/token", ".aws/credentials"] {
            std::fs::write(dir.0.join(hidden), b"secret\n").unwrap();
        }
        let tree = read_tree(&dir.0).unwrap();
        let paths: Vec<&str> = tree.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["SKILL.md", "notes.md"]);
        assert_eq!(tree.bytes, 14);
    }

    #[test]
    fn links_that_stay_inside_the_skill_are_copied() {
        let dir = Scratch::new("inside-link");
        std::fs::create_dir_all(dir.0.join("references")).unwrap();
        std::fs::write(dir.0.join("SKILL.md"), b"# Skill\n").unwrap();
        std::fs::write(dir.0.join("references/check.md"), b"check\n").unwrap();
        std::os::unix::fs::symlink(dir.0.join("references/check.md"), dir.0.join("alias.md")).unwrap();
        let tree = read_tree(&dir.0).unwrap();
        let paths: Vec<&str> = tree.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["SKILL.md", "alias.md", "references/check.md"]);
        assert_eq!(tree.files[1].digest, tree.files[2].digest);
    }

    #[test]
    fn copy_tree_reproduces_every_listed_file() {
        let source = Scratch::new("copy-src");
        let target = Scratch::new("copy-dst");
        std::fs::create_dir_all(source.0.join("scripts")).unwrap();
        std::fs::write(source.0.join("SKILL.md"), b"one\n").unwrap();
        std::fs::write(source.0.join("scripts/run.sh"), b"two\n").unwrap();
        let tree = read_tree(&source.0).unwrap();
        copy_tree(&source.0, &target.0, &tree.files).unwrap();
        assert_eq!(std::fs::read(target.0.join("SKILL.md")).unwrap(), b"one\n");
        assert_eq!(std::fs::read(target.0.join("scripts/run.sh")).unwrap(), b"two\n");
        assert_eq!(read_tree(&target.0).unwrap().hash, tree.hash);
    }

    #[test]
    fn safe_join_rejects_traversal_and_absolute_paths() {
        let dir = Scratch::new("join");
        std::fs::write(dir.0.join("ok.md"), b"ok").unwrap();
        assert!(safe_join(&dir.0, "ok.md").is_ok());
        for bad in ["../secret", "/etc/passwd", "a/../../b", "~/x"] {
            assert!(safe_join(&dir.0, bad).is_err(), "{bad} should be rejected");
        }
    }

    #[test]
    fn uris_round_trip_spaces_unicode_and_slashes() {
        let path = "references/with space/naïve-文件.md";
        let uri = skill_uri("my-skill", path);
        assert!(uri.starts_with("skill://my-skill/references/with%20space/"));
        let (name, decoded) = parse_skill_uri(&uri).unwrap();
        assert_eq!(name, "my-skill");
        assert_eq!(decoded, path);
        assert!(parse_skill_uri("skill://only-name").is_none());
        assert!(parse_skill_uri("not-a-skill://x/y").is_none());
        assert!(decode_path("%zz").is_err());
    }

    #[test]
    fn directory_listing_marks_folders_and_files() {
        let dir = Scratch::new("list");
        std::fs::create_dir_all(dir.0.join("references")).unwrap();
        std::fs::write(dir.0.join("SKILL.md"), b"x").unwrap();
        std::fs::write(dir.0.join("references/a.md"), b"y").unwrap();
        let root = list_dir(&dir.0, "").unwrap();
        assert_eq!(root[0].name, "SKILL.md");
        assert_eq!(root[0].mime_type, "text/markdown");
        assert_eq!(root[1].name, "references");
        assert!(root[1].is_dir);
        assert_eq!(root[1].mime_type, "inode/directory");
        let nested = list_dir(&dir.0, "references").unwrap();
        assert_eq!(nested[0].path, "references/a.md");
        assert_eq!(nested[0].mime_type, "text/markdown");
    }

    #[test]
    fn a_skill_over_the_file_cap_is_rejected() {
        let dir = Scratch::new("cap");
        for i in 0..=MAX_SKILL_FILES {
            std::fs::write(dir.0.join(format!("f{i}")), b"x").unwrap();
        }
        assert!(read_tree(&dir.0).is_err());
    }

    #[test]
    fn mime_types_cover_markdown_code_and_media() {
        assert_eq!(mime_for(Path::new("SKILL.md")), "text/markdown");
        assert_eq!(mime_for(Path::new("a.json")), "application/json");
        assert_eq!(mime_for(Path::new("run.sh")), "text/x-shellscript");
        assert_eq!(mime_for(Path::new("shot.PNG")), "image/png");
        assert_eq!(mime_for(Path::new("blob.bin")), "application/octet-stream");
    }
}
