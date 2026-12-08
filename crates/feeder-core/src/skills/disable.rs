use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::{MANAGED_MARKER, SKILL_FILE, SkillRoot, default_skill_roots, discover, frontmatter, insert_files, package_repo, read_tree};
use crate::{Error, Result, Store, now_ms};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallKind {
    Folder,
    Link(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillInstall {
    pub tool: &'static str,
    pub read_by: Vec<&'static str>,
    pub path: PathBuf,
    pub kind: InstallKind,
}

impl SkillInstall {
    pub fn is_link(&self) -> bool {
        matches!(self.kind, InstallKind::Link(_))
    }

    pub fn effect(&self, others: &[SkillInstall]) -> &'static str {
        match &self.kind {
            InstallKind::Folder => "The folder moves to Feeder's saved copies.",
            InstallKind::Link(_) if self.points_into(others) => "The link is removed.",
            InstallKind::Link(_) => "The link is removed. The folder it points to stays.",
        }
    }

    pub fn delete_effect(&self, others: &[SkillInstall]) -> &'static str {
        match &self.kind {
            InstallKind::Folder => "The folder is deleted.",
            InstallKind::Link(_) if self.points_into(others) => "The link is removed.",
            InstallKind::Link(_) => "The link is removed. The folder it points to stays.",
        }
    }

    pub fn points_into(&self, others: &[SkillInstall]) -> bool {
        let Ok(target) = std::fs::canonicalize(&self.path) else { return false };
        others
            .iter()
            .filter(|other| other.kind == InstallKind::Folder)
            .any(|other| std::fs::canonicalize(&other.path).is_ok_and(|path| target.starts_with(path)))
    }

    pub fn also_read_by(&self) -> Option<String> {
        (!self.read_by.is_empty()).then(|| format!("Also read by {}", and_list(&self.read_by)))
    }
}

pub fn agents_reached<'a>(installs: impl IntoIterator<Item = &'a SkillInstall>) -> Vec<&'static str> {
    let shared = super::homes::find(super::homes::SHARED).map(|home| home.label);
    let mut tools: Vec<&'static str> = Vec::new();
    for install in installs {
        for tool in std::iter::once(install.tool).chain(install.read_by.iter().copied()) {
            if Some(tool) != shared && !tools.contains(&tool) {
                tools.push(tool);
            }
        }
    }
    tools
}

pub fn and_list(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisablePlan {
    pub name: String,
    pub in_hub: bool,
    pub installs: Vec<SkillInstall>,
}

impl DisablePlan {
    pub fn is_empty(&self) -> bool {
        !self.in_hub && self.installs.is_empty()
    }

    pub fn tools(&self) -> Vec<&'static str> {
        agents_reached(&self.installs)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Moved {
    Folder {
        tool: String,
        original: PathBuf,
        stashed: PathBuf,
    },
    Link {
        tool: String,
        original: PathBuf,
        target: PathBuf,
    },
    Hub {
        stashed: PathBuf,
        source: Option<PathBuf>,
        source_repo: Option<String>,
        source_hash: Option<String>,
        created_at: i64,
        #[serde(default)]
        on_request: bool,
    },
}

#[derive(Clone, Copy)]
struct HubRestore<'a> {
    source: Option<&'a Path>,
    source_repo: Option<&'a str>,
    source_hash: Option<&'a str>,
    created_at: i64,
    on_request: bool,
}

impl Moved {
    fn original(&self, hub_root: &Path, name: &str) -> PathBuf {
        match self {
            Moved::Folder { original, .. } | Moved::Link { original, .. } => original.clone(),
            Moved::Hub { .. } => hub_root.join(name),
        }
    }

    fn stashed(&self) -> Option<&Path> {
        match self {
            Moved::Folder { stashed, .. } | Moved::Hub { stashed, .. } => Some(stashed),
            Moved::Link { .. } => None,
        }
    }

    fn restore_order(&self) -> u8 {
        match self {
            Moved::Folder { .. } => 0,
            Moved::Hub { .. } => 1,
            Moved::Link { .. } => 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisabledSkill {
    pub name: String,
    pub description: String,
    pub source_repo: Option<String>,
    pub disabled_at: i64,
    pub moved: Vec<Moved>,
}

impl DisabledSkill {
    pub fn was_in_hub(&self) -> bool {
        self.moved.iter().any(|item| matches!(item, Moved::Hub { .. }))
    }

    pub fn tools(&self) -> Vec<&str> {
        let mut tools = Vec::new();
        for item in &self.moved {
            if let Moved::Folder { tool, .. } | Moved::Link { tool, .. } = item
                && !tools.contains(&tool.as_str())
            {
                tools.push(tool.as_str());
            }
        }
        tools
    }
}

pub(super) fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS skill_disabled (
            name TEXT PRIMARY KEY,
            description TEXT NOT NULL,
            source_repo TEXT,
            disabled_at INTEGER NOT NULL,
            moved TEXT NOT NULL
        );",
    )?;
    Ok(())
}

pub fn scan_skill_installs(roots: &[SkillRoot]) -> BTreeMap<String, Vec<SkillInstall>> {
    let mut found: BTreeMap<String, Vec<SkillInstall>> = BTreeMap::new();
    for root in roots {
        let Ok(dirs) = discover(&root.path) else {
            continue;
        };
        for dir in dirs {
            if dir == root.path || dir.join(MANAGED_MARKER).is_file() {
                continue;
            }
            let install = SkillInstall { tool: root.tool, read_by: root.read_by.clone(), kind: install_kind(&dir), path: dir };
            found.entry(skill_name(&install.path)).or_default().push(install);
        }
    }
    found
}

pub fn skill_installs(name: &str) -> Vec<SkillInstall> {
    scan_skill_installs(&default_skill_roots()).remove(name).unwrap_or_default()
}

fn install_kind(dir: &Path) -> InstallKind {
    match std::fs::read_link(dir) {
        Ok(target) => InstallKind::Link(target),
        Err(_) => InstallKind::Folder,
    }
}

fn skill_name(dir: &Path) -> String {
    std::fs::read_to_string(dir.join(SKILL_FILE))
        .ok()
        .and_then(|text| frontmatter::parse(&text).ok())
        .map_or_else(|| dir.file_name().map_or_default(|name| name.to_string_lossy().into_owned()), |parsed| parsed.name)
}

fn skill_description(dir: &Path) -> Option<String> {
    let parsed = frontmatter::parse(&std::fs::read_to_string(dir.join(SKILL_FILE)).ok()?).ok()?;
    Some(parsed.description)
}

impl Store {
    pub fn disabled_root(&self) -> PathBuf {
        self.dir().join("skills-disabled")
    }

    pub fn disable_plans(&self, names: &[String]) -> Result<Vec<DisablePlan>> {
        self.disable_plans_in(names, &default_skill_roots())
    }

    pub fn disable_plans_in(&self, names: &[String], roots: &[SkillRoot]) -> Result<Vec<DisablePlan>> {
        let mut installs = scan_skill_installs(roots);
        names
            .iter()
            .map(|name| {
                Ok(DisablePlan {
                    name: name.clone(),
                    in_hub: self.skill(name)?.is_some(),
                    installs: installs.remove(name).unwrap_or_default(),
                })
            })
            .collect()
    }

    pub fn disable_skills(&self, names: &[String]) -> Result<Vec<DisabledSkill>> {
        self.disable_skills_in(names, &default_skill_roots())
    }

    pub fn disable_skills_in(&self, names: &[String], roots: &[SkillRoot]) -> Result<Vec<DisabledSkill>> {
        let plans = self.disable_plans_in(names, roots)?;
        if let Some(missing) = plans.iter().find(|plan| plan.is_empty()) {
            return Err(Error::NotFound(format!("no skill `{}` is installed", missing.name)));
        }
        plans.iter().map(|plan| self.apply_disable(plan, roots)).collect()
    }

    pub(super) fn apply_disable(&self, plan: &DisablePlan, roots: &[SkillRoot]) -> Result<DisabledSkill> {
        let hub = self.skill(&plan.name)?;
        let first_install = plan.installs.iter().find(|install| install.kind == InstallKind::Folder).or(plan.installs.first());
        let description = hub
            .as_ref()
            .map(|skill| skill.description.clone())
            .or_else(|| first_install.and_then(|install| skill_description(&install.path)))
            .unwrap_or_default();
        let source_repo = hub
            .as_ref()
            .and_then(|skill| skill.source_repo.clone())
            .or_else(|| first_install.and_then(|install| package_repo(&install.path, roots)));
        let stash = self.disabled_root().join(format!("{}-{}", stash_name(&plan.name), now_ms()));
        std::fs::create_dir_all(&stash)?;
        let mut moved = Vec::new();
        if let Err(error) = self.move_out(plan, hub.as_ref(), &stash, &mut moved) {
            if self.put_back(&plan.name, &moved).is_ok() {
                let _ = std::fs::remove_dir_all(&stash);
            }
            return Err(error);
        }
        let recorded = self.in_transaction(|store| {
            if let Some(skill) = &hub {
                store.connection().execute("DELETE FROM skills WHERE id = ?1", [skill.id])?;
            }
            store.record_disabled(&plan.name, &description, source_repo.as_deref(), moved.clone())
        });
        match recorded {
            Ok(record) => Ok(record),
            Err(error) => {
                if self.put_back(&plan.name, &moved).is_ok() {
                    let _ = std::fs::remove_dir_all(&stash);
                }
                Err(error)
            }
        }
    }

    fn move_out(&self, plan: &DisablePlan, hub: Option<&super::Skill>, stash: &Path, moved: &mut Vec<Moved>) -> Result<()> {
        for (index, install) in plan.installs.iter().enumerate() {
            let tool = install.tool.to_string();
            let original = install.path.clone();
            match &install.kind {
                InstallKind::Link(target) => {
                    std::fs::remove_file(&original)?;
                    moved.push(Moved::Link { tool, original, target: target.clone() });
                }
                InstallKind::Folder => {
                    let stashed = stash.join(index.to_string());
                    move_dir(&original, &stashed)?;
                    moved.push(Moved::Folder { tool, original, stashed });
                }
            }
        }
        if let Some(skill) = hub {
            let dir = self.skill_root().join(&skill.name);
            if dir.is_dir() {
                let stashed = stash.join("hub");
                move_dir(&dir, &stashed)?;
                moved.push(Moved::Hub {
                    stashed,
                    source: skill.source.clone(),
                    source_repo: skill.source_repo.clone(),
                    source_hash: skill.source_hash.clone(),
                    created_at: skill.created_at,
                    on_request: skill.on_request,
                });
            }
        }
        Ok(())
    }

    fn put_back(&self, name: &str, moved: &[Moved]) -> Result<()> {
        for item in moved.iter().rev() {
            self.restore_item(name, item)?;
        }
        Ok(())
    }

    fn record_disabled(&self, name: &str, description: &str, source_repo: Option<&str>, moved: Vec<Moved>) -> Result<DisabledSkill> {
        let mut all = self.disabled_skill(name)?.map_or_default(|existing| existing.moved);
        all.extend(moved);
        let json = serde_json::to_string(&all).map_err(|e| Error::Invalid(format!("can't record disabled skill: {e}")))?;
        let now = now_ms();
        self.connection().execute(
            "INSERT INTO skill_disabled (name, description, source_repo, disabled_at, moved) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(name) DO UPDATE SET description = excluded.description,
                 source_repo = COALESCE(excluded.source_repo, skill_disabled.source_repo),
                 disabled_at = excluded.disabled_at, moved = excluded.moved",
            params![name, description, source_repo, now, json],
        )?;
        self.disabled_skill(name)?.ok_or_else(|| Error::NotFound(format!("no disabled skill `{name}`")))
    }

    pub fn disabled_skills(&self) -> Result<Vec<DisabledSkill>> {
        let mut stmt = self
            .connection()
            .prepare("SELECT name, description, source_repo, disabled_at, moved FROM skill_disabled ORDER BY disabled_at DESC, name")?;
        let rows = stmt.query_map([], disabled_row)?;
        rows.map(|row| row?).collect()
    }

    pub fn disabled_skill(&self, name: &str) -> Result<Option<DisabledSkill>> {
        self.connection()
            .query_row(
                "SELECT name, description, source_repo, disabled_at, moved FROM skill_disabled WHERE name = ?1",
                [name],
                disabled_row,
            )
            .optional()?
            .transpose()
    }

    pub(super) fn disabled_names(&self) -> Result<HashSet<String>> {
        let mut stmt = self.connection().prepare("SELECT name FROM skill_disabled")?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn restore_skill(&self, name: &str) -> Result<DisabledSkill> {
        let record = self.disabled_skill(name)?.ok_or_else(|| Error::NotFound(format!("no disabled skill `{name}`")))?;
        let conflicts = self.restore_conflicts(&record)?;
        if !conflicts.is_empty() {
            let paths: Vec<String> = conflicts.iter().map(|path| path.display().to_string()).collect();
            return Err(Error::Invalid(format!(
                "can't restore `{name}`: something already exists at {}. Move or remove it, then try again.",
                paths.join(", ")
            )));
        }
        let mut pending = record.moved.clone();
        pending.sort_by_key(Moved::restore_order);
        while let Some(item) = pending.first() {
            if let Err(error) = self.restore_item(name, item) {
                let json = serde_json::to_string(&pending).map_err(|e| Error::Invalid(format!("can't record disabled skill: {e}")))?;
                self.connection().execute("UPDATE skill_disabled SET moved = ?1 WHERE name = ?2", params![json, name])?;
                return Err(error);
            }
            pending.remove(0);
        }
        self.connection().execute("DELETE FROM skill_disabled WHERE name = ?1", [name])?;
        remove_empty_stashes(&record.moved);
        Ok(record)
    }

    fn restore_conflicts(&self, record: &DisabledSkill) -> Result<Vec<PathBuf>> {
        let mut conflicts = Vec::new();
        for item in &record.moved {
            if let Some(stashed) = item.stashed()
                && !stashed.exists()
            {
                return Err(Error::NotFound(format!("the saved copy of `{}` at {} is missing", record.name, stashed.display())));
            }
            let original = item.original(&self.skill_root(), &record.name);
            let occupied =
                std::fs::symlink_metadata(&original).is_ok() || (matches!(item, Moved::Hub { .. }) && self.skill(&record.name)?.is_some());
            if occupied {
                conflicts.push(original);
            }
        }
        Ok(conflicts)
    }

    fn restore_item(&self, name: &str, item: &Moved) -> Result<()> {
        match item {
            Moved::Folder { original, stashed, .. } => {
                if let Some(parent) = original.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                move_dir(stashed, original)
            }
            Moved::Link { original, target, .. } => {
                if let Some(parent) = original.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::os::unix::fs::symlink(target, original)?;
                Ok(())
            }
            Moved::Hub { stashed, source, source_repo, source_hash, created_at, on_request } => {
                let dir = self.skill_root().join(name);
                std::fs::create_dir_all(self.skill_root())?;
                move_dir(stashed, &dir)?;
                let registered = self.register_hub_copy(
                    name,
                    &dir,
                    HubRestore {
                        source: source.as_deref(),
                        source_repo: source_repo.as_deref(),
                        source_hash: source_hash.as_deref(),
                        created_at: *created_at,
                        on_request: *on_request,
                    },
                );
                if registered.is_err() {
                    let _ = move_dir(&dir, stashed);
                }
                registered
            }
        }
    }

    fn register_hub_copy(&self, name: &str, dir: &Path, restore: HubRestore<'_>) -> Result<()> {
        let tree = read_tree(dir)?;
        let description = skill_description(dir).unwrap_or_default();
        let source = restore.source.map(|path| path.display().to_string());
        let (source_repo, source_hash, created_at, on_request) =
            (restore.source_repo, restore.source_hash, restore.created_at, restore.on_request);
        self.in_transaction(|store| {
            let conn = store.connection();
            conn.execute(
                "INSERT INTO skills (name, description, source, source_hash, content_hash, created_at, updated_at, synced_at, source_repo, on_request)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, ?9)
                 ON CONFLICT(name) DO UPDATE SET description = excluded.description, source = excluded.source,
                     source_hash = excluded.source_hash, content_hash = excluded.content_hash,
                     updated_at = excluded.updated_at, synced_at = excluded.synced_at,
                     source_repo = excluded.source_repo, on_request = excluded.on_request",
                params![name, description, source, source_hash, tree.hash, created_at, now_ms(), source_repo, on_request],
            )?;
            let id: i64 = conn.query_row("SELECT id FROM skills WHERE name = ?1", [name], |row| row.get(0))?;
            conn.execute("DELETE FROM skill_files WHERE skill_id = ?1", [id])?;
            insert_files(conn, id, &tree.files)
        })
    }

    pub fn delete_disabled_skill(&self, name: &str) -> Result<()> {
        let record = self.disabled_skill(name)?.ok_or_else(|| Error::NotFound(format!("no disabled skill `{name}`")))?;
        for stashed in record.moved.iter().filter_map(Moved::stashed) {
            if stashed.exists() {
                std::fs::remove_dir_all(stashed)?;
            }
        }
        self.connection().execute("DELETE FROM skill_disabled WHERE name = ?1", [name])?;
        remove_empty_stashes(&record.moved);
        Ok(())
    }
}

fn disabled_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Result<DisabledSkill>> {
    let moved: String = row.get(4)?;
    let name: String = row.get(0)?;
    let parsed = serde_json::from_str(&moved).map_err(|e| Error::Invalid(format!("disabled skill `{name}` has an unreadable record: {e}")));
    Ok(parsed.map(|moved| DisabledSkill {
        name,
        description: row.get(1).unwrap_or_default(),
        source_repo: row.get(2).unwrap_or_default(),
        disabled_at: row.get(3).unwrap_or_default(),
        moved,
    }))
}

fn remove_empty_stashes(moved: &[Moved]) {
    let parents: HashSet<&Path> = moved.iter().filter_map(Moved::stashed).filter_map(Path::parent).collect();
    for parent in parents {
        let _ = std::fs::remove_dir(parent);
    }
}

fn stash_name(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect()
}

fn move_dir(from: &Path, to: &Path) -> Result<()> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {
            copy_dir(from, to)?;
            std::fs::remove_dir_all(from)?;
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            std::os::unix::fs::symlink(std::fs::read_link(entry.path())?, &target)?;
        } else if kind.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch {
        store: Store,
        dir: PathBuf,
        home: PathBuf,
    }

    impl Scratch {
        fn new() -> Scratch {
            let dir = std::env::temp_dir().join(format!("feeder-disable-{}-{:08x}", std::process::id(), fastrand::u32(..)));
            let home = dir.join("home");
            std::fs::create_dir_all(&home).unwrap();
            let store = Store::open(&dir.join("data")).unwrap();
            Scratch { store, dir, home }
        }

        fn roots(&self) -> Vec<SkillRoot> {
            super::super::homes::roots(&self.home, None)
        }

        fn skill(&self, rel: &str, name: &str) -> PathBuf {
            let dir = self.home.join(rel);
            std::fs::create_dir_all(dir.join("references")).unwrap();
            std::fs::write(dir.join(SKILL_FILE), format!("---\nname: {name}\ndescription: Does {name} things.\n---\n\nBody of {name}.\n"))
                .unwrap();
            std::fs::write(dir.join("references/notes.md"), "notes").unwrap();
            dir
        }

        fn link(&self, rel: &str, target: &Path) -> PathBuf {
            let path = self.home.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(target, &path).unwrap();
            path
        }

        fn import(&self) {
            for root in self.roots() {
                self.store.import_skills(&root.path, false).unwrap();
            }
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn plan_lists_every_copy_and_link_with_the_tools_that_read_it() {
        let s = Scratch::new();
        let shared = s.skill(".agents/skills/vercel-deploy", "vercel-deploy");
        s.link(".claude/skills/vercel-deploy", &shared);
        s.skill(".codex/skills/other", "other");
        s.import();
        let plans = s.store.disable_plans_in(&["vercel-deploy".into()], &s.roots()).unwrap();
        let plan = &plans[0];
        assert!(plan.in_hub);
        assert_eq!(plan.installs.len(), 2);
        assert_eq!(plan.installs[0].tool, "Shared agents");
        assert_eq!(plan.installs[0].kind, InstallKind::Folder);
        assert_eq!(plan.installs[1].tool, "Claude Code");
        assert_eq!(plan.installs[1].kind, InstallKind::Link(shared));
        assert_eq!(plan.tools(), ["Codex", "OpenCode", "Claude Code"]);
        assert_eq!(plan.installs[1].effect(&plan.installs), "The link is removed.");
        let outside = s.skill("code/mine/solo", "solo");
        let link = SkillInstall {
            tool: "Claude Code",
            read_by: Vec::new(),
            path: s.link(".claude/skills/solo", &outside),
            kind: InstallKind::Link(outside),
        };
        assert_eq!(link.effect(&plan.installs), "The link is removed. The folder it points to stays.");
    }

    #[test]
    fn a_failed_disable_record_keeps_the_hub_copy() {
        let s = Scratch::new();
        s.skill(".agents/skills/vercel-deploy", "vercel-deploy");
        s.import();
        s.store
            .connection()
            .execute_batch("CREATE TRIGGER fail_disabled BEFORE INSERT ON skill_disabled BEGIN SELECT RAISE(ABORT,'forced failure'); END;")
            .unwrap();
        let error = s.store.disable_skills_in(&["vercel-deploy".into()], &s.roots()).unwrap_err();
        assert!(error.to_string().contains("forced failure"), "{error}");
        assert!(s.store.skill("vercel-deploy").unwrap().is_some(), "the hub row survives the rollback");
        assert!(s.store.skill_root().join("vercel-deploy").join(SKILL_FILE).is_file(), "the hub copy survives the rollback");
        assert!(s.store.disabled_skills().unwrap().is_empty());
    }

    #[test]
    fn restore_keeps_an_on_request_skill_on_request() {
        let s = Scratch::new();
        let dir = s.skill(".agents/skills/grilling", "grilling");
        std::fs::write(
            dir.join(SKILL_FILE),
            "---\nname: grilling\ndescription: Ask hard questions.\ndisable-model-invocation: true\n---\n\nBody.\n",
        )
        .unwrap();
        s.import();
        assert!(s.store.skill("grilling").unwrap().unwrap().on_request);
        s.store.disable_skills_in(&["grilling".into()], &s.roots()).unwrap();
        s.store.restore_skill("grilling").unwrap();
        assert!(s.store.skill("grilling").unwrap().unwrap().on_request);
    }

    #[test]
    fn disabling_moves_copies_out_and_keeps_them_from_coming_back() {
        let s = Scratch::new();
        let shared = s.skill(".agents/skills/vercel-deploy", "vercel-deploy");
        let link = s.link(".claude/skills/vercel-deploy", &shared);
        s.import();
        let disabled = s.store.disable_skills_in(&["vercel-deploy".into()], &s.roots()).unwrap();
        assert_eq!(disabled[0].moved.len(), 3);
        assert!(!shared.exists());
        assert!(std::fs::symlink_metadata(&link).is_err());
        assert!(s.store.skill("vercel-deploy").unwrap().is_none());
        assert!(!s.store.skill_root().join("vercel-deploy").exists());
        s.skill(".agents/skills/vercel-deploy", "vercel-deploy");
        let report = s.store.import_skills(&s.home.join(".agents/skills"), false).unwrap();
        assert_eq!(report.disabled, ["vercel-deploy"]);
        assert!(s.store.skill("vercel-deploy").unwrap().is_none());
    }

    #[test]
    fn restore_puts_everything_back_where_it_was() {
        let s = Scratch::new();
        let shared = s.skill(".agents/skills/vercel-deploy", "vercel-deploy");
        let link = s.link(".claude/skills/vercel-deploy", &shared);
        s.import();
        let before = s.store.skill("vercel-deploy").unwrap().unwrap();
        s.store.disable_skills_in(&["vercel-deploy".into()], &s.roots()).unwrap();
        s.store.restore_skill("vercel-deploy").unwrap();
        assert!(shared.join(SKILL_FILE).is_file());
        assert_eq!(std::fs::read_link(&link).unwrap(), shared);
        let after = s.store.skill("vercel-deploy").unwrap().unwrap();
        assert_eq!(after.content_hash, before.content_hash);
        assert_eq!(after.source, before.source);
        assert_eq!(after.files, before.files);
        assert!(s.store.disabled_skills().unwrap().is_empty());
        assert_eq!(std::fs::read_dir(s.store.disabled_root()).unwrap().count(), 0);
    }

    #[test]
    fn restore_refuses_when_a_new_copy_took_the_place() {
        let s = Scratch::new();
        let shared = s.skill(".agents/skills/vercel-deploy", "vercel-deploy");
        s.import();
        s.store.disable_skills_in(&["vercel-deploy".into()], &s.roots()).unwrap();
        s.skill(".agents/skills/vercel-deploy", "vercel-deploy");
        let error = s.store.restore_skill("vercel-deploy").unwrap_err().to_string();
        assert!(error.contains(&shared.display().to_string()), "{error}");
        assert!(s.store.disabled_skill("vercel-deploy").unwrap().is_some());
        assert!(s.store.skill("vercel-deploy").unwrap().is_none());
    }

    #[test]
    fn a_link_to_a_folder_outside_the_agent_folders_keeps_its_target() {
        let s = Scratch::new();
        let outside = s.skill("code/my-skills/impeccable", "impeccable");
        let link = s.link(".claude/skills/impeccable", &outside);
        s.store.disable_skills_in(&["impeccable".into()], &s.roots()).unwrap();
        assert!(outside.join(SKILL_FILE).is_file());
        assert!(std::fs::symlink_metadata(&link).is_err());
        s.store.delete_disabled_skill("impeccable").unwrap();
        assert!(outside.join(SKILL_FILE).is_file());
        assert!(s.store.disabled_skill("impeccable").unwrap().is_none());
    }

    #[test]
    fn deleting_a_disabled_skill_removes_the_saved_copies() {
        let s = Scratch::new();
        s.skill(".codex/skills/coss", "coss");
        s.import();
        s.store.disable_skills_in(&["coss".into()], &s.roots()).unwrap();
        s.store.delete_disabled_skill("coss").unwrap();
        assert_eq!(std::fs::read_dir(s.store.disabled_root()).unwrap().count(), 0);
        assert!(s.store.disabled_skills().unwrap().is_empty());
        let report = s.store.import_skills(&s.home.join(".codex/skills"), false).unwrap();
        assert!(report.disabled.is_empty());
    }

    #[test]
    fn disabling_an_unknown_skill_changes_nothing() {
        let s = Scratch::new();
        s.skill(".codex/skills/coss", "coss");
        s.import();
        let error = s.store.disable_skills_in(&["coss".into(), "nope".into()], &s.roots()).unwrap_err();
        assert!(matches!(error, Error::NotFound(_)));
        assert!(s.store.skill("coss").unwrap().is_some());
        assert!(s.home.join(".codex/skills/coss").is_dir());
    }

    #[test]
    fn and_list_reads_like_a_sentence() {
        assert_eq!(and_list(&[]), "");
        assert_eq!(and_list(&["Codex"]), "Codex");
        assert_eq!(and_list(&["Codex", "OpenCode"]), "Codex and OpenCode");
        assert_eq!(and_list(&["A", "B", "C"]), "A, B and C");
    }

    #[test]
    fn feeder_guide_skills_are_left_alone() {
        let s = Scratch::new();
        let guide = s.skill(".claude/skills/feeder-update", "feeder-update");
        std::fs::write(guide.join(MANAGED_MARKER), "feeder\n").unwrap();
        assert!(scan_skill_installs(&s.roots()).is_empty());
    }
}
