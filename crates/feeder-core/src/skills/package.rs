use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::{SKILL_FILE, Skill, discover, frontmatter};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SkillPackageKind {
    Collection,
    Repo,
    Tool,
    Local,
    Manual,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillPackage {
    pub id: String,
    pub label: String,
    pub kind: SkillPackageKind,
}

const PACKAGE_ORDER: [&str; 8] = ["antigravity", "gemini", "t3-code", "claude-code", "codex", "shared", "opencode", "cursor"];

fn package_home(id: &str) -> Option<(&'static str, String)> {
    if id == "t3-code" {
        return Some(("T3 Code", "-t3/".to_string()));
    }
    let home = super::homes::find(id)?;
    Some((home.label, format!("/{}", home.dir)))
}

pub fn skill_package(skill: &Skill) -> SkillPackage {
    if let Some(repo) = skill.source_repo.as_deref().filter(|repo| !repo.is_empty()) {
        return SkillPackage { id: format!("repo:{repo}"), label: repo.to_string(), kind: SkillPackageKind::Repo };
    }
    let Some(path) = &skill.source else {
        return SkillPackage { id: "manual".to_string(), label: "Manual".to_string(), kind: SkillPackageKind::Manual };
    };
    let text = path.to_string_lossy();
    if let Some(label) = PACKAGE_ORDER.iter().find_map(|id| {
        let (label, fragment) = package_home(id)?;
        text.contains(&fragment).then_some(label)
    }) {
        return SkillPackage { id: format!("tool:{label}"), label: label.to_string(), kind: SkillPackageKind::Tool };
    }
    let folder = path
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty() && !name.starts_with('.'))
        .unwrap_or("Local folder");
    SkillPackage { id: format!("local:{folder}"), label: folder.to_string(), kind: SkillPackageKind::Local }
}

pub fn catalog_package(skill: &Skill) -> SkillPackage {
    let owner = skill.source_repo.as_deref().and_then(|repo| repo.split_once('/')).map(|(owner, _)| owner);
    let collection = if owner.is_some_and(|owner| owner.eq_ignore_ascii_case("vercel") || owner.eq_ignore_ascii_case("vercel-labs")) {
        Some(("vercel", "Vercel"))
    } else if skill.name == "design-engineering" || skill.name.starts_with("design-engineering-") {
        Some(("design-engineering", "Design Engineering"))
    } else {
        None
    };
    collection.map_or_else(
        || skill_package(skill),
        |(id, label)| SkillPackage { id: format!("collection:{id}"), label: label.into(), kind: SkillPackageKind::Collection },
    )
}

pub(super) fn is_host_managed(path: &Path) -> bool {
    let components: Vec<_> = path.components().filter_map(|part| part.as_os_str().to_str()).collect();
    let claude_synced = components
        .windows(4)
        .any(|parts| (parts[0] == ".claude" || parts[0].starts_with(".claude-")) && parts[1..3] == ["skills", "synced"]);
    claude_synced
        || components.windows(3).any(|parts| {
            parts == [".codex", "skills", ".system"] || parts == [".codex", "plugins", "cache"] || parts == [".claude", "plugins", "cache"]
        })
}

pub fn package_rank(kind: SkillPackageKind) -> u8 {
    match kind {
        SkillPackageKind::Repo | SkillPackageKind::Collection => 0,
        SkillPackageKind::Tool => 1,
        SkillPackageKind::Local => 2,
        SkillPackageKind::Manual => 3,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeSkills {
    pub tool: &'static str,
    pub dirs: Vec<PathBuf>,
}

pub fn native_skill_dirs(client: &str, home: &Path, claude_config_dir: Option<&Path>) -> Option<NativeSkills> {
    let (tool, dirs) = super::homes::native_dirs(home, claude_config_dir, client)?;
    Some(NativeSkills { tool, dirs })
}

pub fn skill_names_in(dirs: &[PathBuf]) -> HashSet<String> {
    dirs.iter()
        .flat_map(|dir| discover(dir).unwrap_or_default())
        .filter_map(|dir| {
            let parsed = std::fs::read_to_string(dir.join(SKILL_FILE)).ok().and_then(|text| frontmatter::parse(&text).ok());
            parsed.map(|front| front.name).or_else(|| dir.file_name().and_then(|name| name.to_str()).map(str::to_string))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(source: Option<&str>, repo: Option<&str>) -> Skill {
        Skill {
            id: 1,
            name: "sample".into(),
            description: String::new(),
            source: source.map(PathBuf::from),
            source_repo: repo.map(str::to_string),
            source_hash: None,
            content_hash: String::new(),
            files: 1,
            bytes: 1,
            created_at: 0,
            updated_at: 0,
            synced_at: None,
            shared_override: None,
            on_request: false,
        }
    }

    #[test]
    fn packages_prefer_the_repo_then_the_tool_folder_then_the_parent_folder() {
        assert_eq!(skill_package(&skill(Some("/u/.agents/skills/a"), Some("acme/skills"))).label, "acme/skills");
        assert_eq!(skill_package(&skill(Some("/u/.gemini/antigravity/skills/a"), None)).label, "Antigravity");
        assert_eq!(skill_package(&skill(Some("/u/.claude/skills/a"), None)).id, "tool:Claude Code");
        assert_eq!(skill_package(&skill(Some("/u/work/kit/a"), None)).label, "kit");
        assert_eq!(skill_package(&skill(None, None)).kind, SkillPackageKind::Manual);
    }

    #[test]
    fn each_host_maps_to_the_folders_it_loads_itself() {
        let home = Path::new("/u");
        let claude = native_skill_dirs("claude-code", home, None).unwrap();
        assert_eq!(claude.dirs, vec![PathBuf::from("/u/.claude/skills")]);
        let t3 = native_skill_dirs("claude-code", home, Some(Path::new("/u/.claude-t3"))).unwrap();
        assert_eq!(t3.dirs, vec![PathBuf::from("/u/.claude-t3/skills")]);
        assert_eq!(native_skill_dirs("codex-mcp-client", home, None).unwrap().tool, "Codex");
        assert_eq!(native_skill_dirs("antigravity", home, None).unwrap().tool, "Antigravity");
        assert_eq!(native_skill_dirs("some-other-host", home, None), None);
    }

    #[test]
    fn native_names_come_from_frontmatter_and_nested_folders() {
        let root = std::env::temp_dir().join(format!("feeder-native-{}-{}", std::process::id(), fastrand::u32(..)));
        let nested = root.join("synced").join("folder-name");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join(SKILL_FILE), "---\nname: real-name\ndescription: Test.\n---\nBody\n").unwrap();
        let names = skill_names_in(&[root.clone(), root.join("missing")]);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(names, HashSet::from(["real-name".to_string()]));
    }
}
