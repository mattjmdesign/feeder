use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::SkillRoot;
use crate::path::t3_config_dirs_under;

pub const SHARED: &str = "shared";
pub const CLAUDE: &str = "claude-code";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillHome {
    pub id: &'static str,
    pub label: &'static str,
    pub dir: &'static str,
    pub managed: bool,
    pub reads: &'static [&'static str],
}

pub const HOMES: [SkillHome; 7] = [
    SkillHome { id: SHARED, label: "Shared agents", dir: ".agents/skills", managed: true, reads: &[] },
    SkillHome { id: CLAUDE, label: "Claude Code", dir: ".claude/skills", managed: true, reads: &[] },
    SkillHome { id: "codex", label: "Codex", dir: ".codex/skills", managed: true, reads: &[SHARED] },
    SkillHome { id: "opencode", label: "OpenCode", dir: ".config/opencode/skills", managed: true, reads: &[CLAUDE, SHARED] },
    SkillHome { id: "antigravity", label: "Antigravity", dir: ".gemini/antigravity/skills", managed: true, reads: &[] },
    SkillHome { id: "gemini", label: "Gemini", dir: ".gemini/skills", managed: false, reads: &[] },
    SkillHome { id: "cursor", label: "Cursor", dir: ".cursor/skills", managed: false, reads: &[] },
];

pub fn find(id: &str) -> Option<SkillHome> {
    HOMES.iter().copied().find(|home| home.id == id)
}

pub fn for_client(client: &str) -> Option<SkillHome> {
    let client = client.to_ascii_lowercase();
    let id = if client.contains("claude") && !is_claude_desktop(&client) {
        CLAUDE
    } else if client.contains("codex") {
        "codex"
    } else if client.contains("antigravity") {
        "antigravity"
    } else if client.contains("gemini") {
        "gemini"
    } else if client.contains("opencode") {
        "opencode"
    } else if client.contains("cursor") {
        "cursor"
    } else {
        return None;
    };
    find(id)
}

fn is_claude_desktop(client: &str) -> bool {
    client.contains("claude-ai") || client.contains("desktop")
}

pub fn read_by(id: &str) -> Vec<&'static str> {
    HOMES.iter().filter(|spec| spec.reads.contains(&id)).map(|spec| spec.label).collect()
}

pub fn claude_dir(home: &Path, claude_config_dir: Option<&Path>) -> PathBuf {
    let base = find(CLAUDE).map_or_else(|| home.join(".claude/skills"), |spec| home.join(spec.dir));
    claude_config_dir.filter(|dir| !dir.as_os_str().is_empty()).map_or(base, |dir| dir.join("skills"))
}

pub fn roots(home: &Path, claude_config_dir: Option<&Path>) -> Vec<SkillRoot> {
    let mut candidates: Vec<(&'static str, PathBuf, Vec<&'static str>)> =
        HOMES.iter().map(|spec| (spec.label, home.join(spec.dir), read_by(spec.id))).collect();
    candidates.extend(t3_config_dirs_under(home).into_iter().map(|dir| ("T3 Code", dir.join("skills"), Vec::new())));
    if claude_config_dir.is_some_and(|dir| !dir.as_os_str().is_empty()) {
        candidates.push(("Claude Code", claude_dir(home, claude_config_dir), read_by(CLAUDE)));
    }
    let mut seen = HashSet::new();
    let mut roots = Vec::new();
    for (tool, path, read_by) in candidates {
        if !path.is_dir() {
            continue;
        }
        let key = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if seen.insert(key) {
            roots.push(SkillRoot { tool, path, read_by });
        }
    }
    roots
}

pub fn managed_dirs(home: &Path, claude_config_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = HOMES.iter().filter(|spec| spec.managed).map(|spec| home.join(spec.dir)).collect();
    dirs.extend(t3_config_dirs_under(home).into_iter().map(|dir| dir.join("skills")));
    if claude_config_dir.is_some_and(|dir| !dir.as_os_str().is_empty()) {
        dirs.push(claude_dir(home, claude_config_dir));
    }
    dirs.sort();
    dirs.dedup();
    dirs
}

pub fn native_dirs(home: &Path, claude_config_dir: Option<&Path>, client: &str) -> Option<(&'static str, Vec<PathBuf>)> {
    let spec = for_client(client)?;
    let own = if spec.id == CLAUDE { claude_dir(home, claude_config_dir) } else { home.join(spec.dir) };
    let mut dirs = vec![own];
    for read in spec.reads {
        let read_home = find(read).expect("reads entries name an existing skill home");
        dirs.push(home.join(read_home.dir));
    }
    Some((spec.label, dirs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_native_client_resolves_from_the_same_table() {
        let home = Path::new("/u");
        let claude = native_dirs(home, None, "claude-code").expect("claude");
        assert_eq!(claude.0, "Claude Code");
        assert_eq!(claude.1, vec![PathBuf::from("/u/.claude/skills")]);
        let overridden = native_dirs(home, Some(Path::new("/u/.claude-t3")), "claude-code").expect("claude");
        assert_eq!(overridden.1, vec![PathBuf::from("/u/.claude-t3/skills")]);
        let codex = native_dirs(home, None, "codex-mcp-client").expect("codex");
        assert_eq!(codex.1, vec![PathBuf::from("/u/.codex/skills"), PathBuf::from("/u/.agents/skills")]);
        let opencode = native_dirs(home, None, "opencode").expect("opencode");
        assert_eq!(
            opencode.1,
            vec![PathBuf::from("/u/.config/opencode/skills"), PathBuf::from("/u/.claude/skills"), PathBuf::from("/u/.agents/skills")]
        );
        assert_eq!(native_dirs(home, None, "antigravity").expect("antigravity").0, "Antigravity");
        assert_eq!(native_dirs(home, None, "gemini").expect("gemini").0, "Gemini");
        assert_eq!(native_dirs(home, None, "cursor").expect("cursor").0, "Cursor");
        assert!(native_dirs(home, None, "some-other-host").is_none());
        assert!(native_dirs(home, None, "claude-ai").is_none());
        assert!(native_dirs(home, None, "Claude Desktop").is_none());
    }

    #[test]
    fn managed_dirs_match_the_homes_marked_managed() {
        let home = Path::new("/u");
        let managed = managed_dirs(home, None);
        for spec in HOMES.iter().filter(|spec| spec.managed) {
            assert!(managed.contains(&home.join(spec.dir)), "{} is managed but missing", spec.id);
        }
        assert!(!managed.contains(&home.join(find("gemini").unwrap().dir)));
        assert!(!managed.contains(&home.join(find("cursor").unwrap().dir)));
    }

    #[test]
    fn roots_include_every_existing_home_once() {
        let home = std::env::temp_dir().join(format!("feeder-homes-{}-{}", std::process::id(), fastrand::u32(..)));
        for spec in HOMES {
            std::fs::create_dir_all(home.join(spec.dir)).unwrap();
        }
        let roots = roots(&home, Some(&home.join(".claude")));
        let labels: Vec<&str> = roots.iter().map(|root| root.tool).collect();
        assert_eq!(labels, ["Shared agents", "Claude Code", "Codex", "OpenCode", "Antigravity", "Gemini", "Cursor"]);
        assert_eq!(roots[0].read_by, ["Codex", "OpenCode"]);
        assert_eq!(roots[1].read_by, ["OpenCode"]);
        assert!(roots[2].read_by.is_empty());
        std::fs::remove_dir_all(home).ok();
    }
}
