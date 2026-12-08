mod activity;
mod delete;
mod disable;
mod files;
mod frontmatter;
pub(crate) mod homes;
mod package;
mod preview;
mod search;
mod suggest;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::{Map, Value};

pub use activity::{NewSkillEvent, SkillActivitySummary, SkillEvent, SkillEventKind, SkillHost, SkillUse, ToolActivity, client_name};
pub use delete::{BlockKind, SkillBlock};
pub use disable::{
    DisablePlan, DisabledSkill, InstallKind, Moved, SkillInstall, agents_reached, and_list, scan_skill_installs, skill_installs,
};
pub use files::{
    MAX_SKILL_BYTES, MAX_SKILL_FILES, SkillContent, SkillDirEntry, SkillFile, SkillTree, decode_path, encode_path, parse_skill_uri,
    read_file, read_tree, skill_uri,
};
pub use frontmatter::{Frontmatter, parse as parse_frontmatter};
pub use package::{
    NativeSkills, SkillPackage, SkillPackageKind, catalog_package, native_skill_dirs, package_rank, skill_names_in, skill_package,
};
pub use preview::SyncPreview;
pub use search::{query_words, rank_skills, summary};
pub use suggest::{MAX_SUGGESTED_SKILLS, SkillSuggestion, SuggestedSkill};

const MANAGED_MARKER: &str = ".feeder-installed";

use crate::{Error, Result, Store, now_ms};

pub const SKILL_FILE: &str = "SKILL.md";

const SKILL_COLS: &str = "s.id, s.name, s.description, s.source, s.source_hash, s.content_hash,
    (SELECT COUNT(*) FROM skill_files f WHERE f.skill_id = s.id),
    (SELECT COALESCE(SUM(f.size), 0) FROM skill_files f WHERE f.skill_id = s.id),
    s.created_at, s.updated_at, s.synced_at, s.source_repo,
    (SELECT shared FROM skill_sharing WHERE name = s.name), s.on_request";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    pub id: i64,
    pub name: String,
    pub description: String,
    pub source: Option<PathBuf>,
    pub source_repo: Option<String>,
    pub source_hash: Option<String>,
    pub content_hash: String,
    pub files: usize,
    pub bytes: u64,
    pub created_at: i64,
    pub updated_at: i64,
    pub synced_at: Option<i64>,
    pub shared_override: Option<bool>,
    pub on_request: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillState {
    Manual,
    Synced,
    Edited,
}

impl Skill {
    pub fn is_shared(&self) -> bool {
        self.shared_override.unwrap_or_else(|| !self.source.as_deref().is_some_and(package::is_host_managed))
    }

    pub fn state(&self) -> SkillState {
        match (&self.source, &self.source_hash) {
            (None, _) => SkillState::Manual,
            (Some(_), Some(hash)) if hash == &self.content_hash => SkillState::Synced,
            (Some(_), _) => SkillState::Edited,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillRoot {
    pub tool: &'static str,
    pub path: PathBuf,
    pub read_by: Vec<&'static str>,
}

pub fn default_skill_roots() -> Vec<SkillRoot> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let claude_config = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from);
    homes::roots(&home, claude_config.as_deref())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillManifest {
    pub name: String,
    pub description: String,
    pub frontmatter: Value,
    pub files: Vec<SkillFile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillConflict {
    pub name: String,
    pub existing: PathBuf,
    pub incoming: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillSkip {
    pub name: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub imported: Vec<String>,
    pub updated: Vec<String>,
    pub unchanged: Vec<String>,
    pub conflicts: Vec<SkillConflict>,
    pub skipped: Vec<SkillSkip>,
    pub disabled: Vec<String>,
    pub blocked: Vec<String>,
}

impl ImportReport {
    pub(crate) fn merge(&mut self, other: ImportReport) {
        self.imported.extend(other.imported);
        self.updated.extend(other.updated);
        self.unchanged.extend(other.unchanged);
        self.conflicts.extend(other.conflicts);
        self.skipped.extend(other.skipped);
        self.disabled.extend(other.disabled);
        self.blocked.extend(other.blocked);
    }

    pub fn changed(&self) -> usize {
        self.imported.len() + self.updated.len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncReport {
    pub name: String,
    pub outcome: SyncOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncOutcome {
    Manual,
    UpToDate,
    Updated,
    Diverged,
    MissingUpstream(PathBuf),
    LocalUnreadable(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillCheck {
    pub name: String,
    pub state: UpdateState,
    pub upstream: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateState {
    Manual,
    Current,
    Available,
    Diverged,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillAttachment {
    pub path: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillDraft {
    pub name: String,
    pub description: String,
    pub body: String,
    pub files: Vec<SkillAttachment>,
}

impl SkillDraft {
    pub fn new(name: impl Into<String>, description: impl Into<String>, body: impl Into<String>) -> Self {
        Self { name: name.into(), description: description.into(), body: body.into(), files: Vec::new() }
    }

    pub fn with_file(mut self, path: impl Into<String>, text: impl Into<String>) -> Self {
        self.files.push(SkillAttachment { path: path.into(), text: text.into() });
        self
    }
}

pub(crate) fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS skills (
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL UNIQUE,
            description TEXT NOT NULL,
            source TEXT,
            source_hash TEXT,
            content_hash TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            synced_at INTEGER,
            source_repo TEXT
        );
        CREATE TABLE IF NOT EXISTS skill_sharing (
            name TEXT PRIMARY KEY NOT NULL,
            shared INTEGER NOT NULL CHECK (shared IN (0, 1))
        );
        CREATE INDEX IF NOT EXISTS skills_by_source ON skills(source) WHERE source IS NOT NULL;
        CREATE TABLE IF NOT EXISTS skill_files (
            skill_id INTEGER NOT NULL REFERENCES skills(id) ON DELETE CASCADE,
            path TEXT NOT NULL,
            digest TEXT NOT NULL,
            size INTEGER NOT NULL,
            PRIMARY KEY (skill_id, path)
        );",
    )?;
    crate::ensure_column(conn, "skills", "source_repo", "TEXT")?;
    crate::ensure_column(conn, "skills", "on_request", "INTEGER NOT NULL DEFAULT 0")?;
    activity::migrate(conn)?;
    disable::migrate(conn)?;
    delete::migrate(conn)?;
    suggest::migrate(conn)
}

fn skill_row(row: &Row<'_>) -> rusqlite::Result<Skill> {
    Ok(Skill {
        id: row.get(0)?,
        name: row.get(1)?,
        description: row.get(2)?,
        source: row.get::<_, Option<String>>(3)?.map(PathBuf::from),
        source_hash: row.get(4)?,
        content_hash: row.get(5)?,
        files: usize::try_from(row.get::<_, i64>(6)?).unwrap_or(usize::MAX),
        bytes: u64::try_from(row.get::<_, i64>(7)?).unwrap_or(u64::MAX),
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
        synced_at: row.get(10)?,
        source_repo: row.get(11)?,
        shared_override: row.get(12)?,
        on_request: row.get(13)?,
    })
}

impl Store {
    pub fn skill_root(&self) -> PathBuf {
        self.dir().join("skills")
    }

    pub fn skills(&self) -> Result<Vec<Skill>> {
        let mut stmt = self.connection().prepare(&format!("SELECT {SKILL_COLS} FROM skills s ORDER BY s.name"))?;
        let rows = stmt.query_map([], skill_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn skill(&self, name: &str) -> Result<Option<Skill>> {
        Ok(self.connection().query_row(&format!("SELECT {SKILL_COLS} FROM skills s WHERE s.name = ?1"), [name], skill_row).optional()?)
    }

    pub fn set_skill_shared(&self, name: &str, shared: bool) -> Result<()> {
        let changed = self.connection().execute(
            "INSERT INTO skill_sharing (name, shared)
             SELECT name, ?2 FROM skills WHERE name = ?1
             ON CONFLICT (name) DO UPDATE SET shared = excluded.shared",
            params![name, shared],
        )?;
        if changed == 0 {
            return Err(Error::NotFound(format!("no skill `{name}`")));
        }
        Ok(())
    }

    pub fn import_skills(&self, root: &Path, force: bool) -> Result<ImportReport> {
        self.import_skills_excluding(root, force, &[])
    }

    pub fn import_skills_excluding(&self, root: &Path, force: bool, skip: &[String]) -> Result<ImportReport> {
        self.import_skills_inner(root, force, skip, false)
    }

    fn import_skills_inner(&self, root: &Path, force: bool, skip: &[String], skip_managed: bool) -> Result<ImportReport> {
        let mut report = ImportReport::default();
        let roots = default_skill_roots();
        let disabled = self.disabled_names()?;
        let blocks = self.blocks()?;
        for dir in
            discover(root)?.into_iter().filter(|dir| !is_skipped(dir, skip) && (!skip_managed || !dir.join(MANAGED_MARKER).is_file()))
        {
            match self.import_one(&dir, force, &roots, &disabled, &blocks) {
                Ok(ImportOutcome::New(name)) => report.imported.push(name),
                Ok(ImportOutcome::Updated(name)) => report.updated.push(name),
                Ok(ImportOutcome::Unchanged(name)) => report.unchanged.push(name),
                Ok(ImportOutcome::Conflict(conflict)) => report.conflicts.push(conflict),
                Ok(ImportOutcome::Disabled(name)) => report.disabled.push(name),
                Ok(ImportOutcome::Blocked(name)) => report.blocked.push(name),
                Err(Error::Invalid(reason) | Error::NotFound(reason)) => {
                    report.skipped.push(SkillSkip { name: dir.display().to_string(), reason });
                }
                Err(e) => return Err(e),
            }
        }
        Ok(report)
    }

    pub fn import_default_skills(&self, force: bool) -> Result<ImportReport> {
        self.import_default_skills_excluding(force, &[])
    }

    pub fn import_default_skills_excluding(&self, force: bool, skip: &[String]) -> Result<ImportReport> {
        let mut report = ImportReport::default();
        for root in default_skill_roots() {
            report.merge(self.import_skills_inner(&root.path, force, skip, true)?);
        }
        Ok(report)
    }

    fn import_one(
        &self,
        dir: &Path,
        force: bool,
        roots: &[SkillRoot],
        disabled: &HashSet<String>,
        blocks: &delete::Blocks,
    ) -> Result<ImportOutcome> {
        let parsed = frontmatter::parse(&std::fs::read_to_string(dir.join(SKILL_FILE))?)?;
        if disabled.contains(&parsed.name) {
            return Ok(ImportOutcome::Disabled(parsed.name));
        }
        if blocks.excludes(&parsed.name, dir, roots) {
            return Ok(ImportOutcome::Blocked(parsed.name));
        }
        let tree = read_tree(dir)?;
        if !tree.files.iter().any(|file| file.path == SKILL_FILE) {
            return Err(Error::Invalid(format!("{} has no {SKILL_FILE}", dir.display())));
        }
        let source = dir.canonicalize()?;
        let Some(existing) = self.skill(&parsed.name)? else {
            self.install_tree(dir, &tree, &parsed, Some(&source), roots)?;
            return Ok(ImportOutcome::New(parsed.name));
        };
        if existing.content_hash == tree.hash {
            if existing.source.is_none() {
                self.connection().execute(
                    "UPDATE skills SET source = ?1, source_repo = ?2, source_hash = ?3, synced_at = ?4 WHERE id = ?5",
                    params![source.display().to_string(), package_repo(&source, roots), tree.hash, now_ms(), existing.id],
                )?;
            } else if existing.source_repo.is_none()
                && let Some(repo) = package_repo(&source, roots)
            {
                self.connection().execute("UPDATE skills SET source_repo = ?1 WHERE id = ?2", params![repo, existing.id])?;
            }
            return Ok(ImportOutcome::Unchanged(parsed.name));
        }
        if !force {
            return Ok(ImportOutcome::Conflict(SkillConflict {
                name: parsed.name,
                existing: existing.source.unwrap_or_else(|| self.skill_root().join(&existing.name)),
                incoming: source,
            }));
        }
        self.install_tree(dir, &tree, &parsed, Some(&source), roots)?;
        Ok(ImportOutcome::Updated(parsed.name))
    }

    fn install_tree(
        &self,
        source_dir: &Path,
        tree: &SkillTree,
        parsed: &Frontmatter,
        source: Option<&Path>,
        roots: &[SkillRoot],
    ) -> Result<()> {
        let name = &parsed.name;
        let description = &parsed.description;
        let on_request = parsed.on_request;
        let staging = self.stage_tree(name, |staging| files::copy_tree(source_dir, staging, &tree.files))?;
        self.swap_in(name, &staging)?;
        let now = now_ms();
        let recorded = source.map(|path| path.display().to_string());
        let source_repo = source.and_then(|path| package_repo(path, roots));
        let source_hash = source.map(|_| tree.hash.as_str());
        self.in_transaction(|store| {
            let conn = store.connection();
            conn.execute(
                "INSERT INTO skills (name, description, source, source_hash, content_hash, created_at, updated_at, synced_at, source_repo, on_request)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?6, ?7, ?8)
                 ON CONFLICT(name) DO UPDATE SET description = excluded.description, source = excluded.source,
                     source_hash = excluded.source_hash, content_hash = excluded.content_hash,
                     updated_at = excluded.updated_at, synced_at = excluded.synced_at, source_repo = excluded.source_repo,
                     on_request = excluded.on_request",
                params![name, description, recorded, source_hash, tree.hash, now, source_repo, on_request],
            )?;
            let id: i64 = conn.query_row("SELECT id FROM skills WHERE name = ?1", [name], |row| row.get(0))?;
            conn.execute("DELETE FROM skill_files WHERE skill_id = ?1", [id])?;
            insert_files(conn, id, &tree.files)?;
            Ok(())
        })
    }

    fn stage_tree(&self, name: &str, fill: impl FnOnce(&Path) -> Result<()>) -> Result<PathBuf> {
        let root = self.skill_root();
        std::fs::create_dir_all(&root)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700));
        }
        let staging = root.join(format!(".staging-{name}-{:08x}", fastrand::u32(..)));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging)?;
        if let Err(e) = fill(&staging) {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(e);
        }
        Ok(staging)
    }

    fn swap_in(&self, name: &str, staging: &Path) -> Result<()> {
        let root = self.skill_root();
        let target = root.join(name);
        let previous = root.join(format!(".previous-{name}-{:08x}", fastrand::u32(..)));
        if target.exists() {
            std::fs::rename(&target, &previous)?;
        }
        if let Err(e) = std::fs::rename(staging, &target) {
            if previous.exists() {
                let _ = std::fs::rename(&previous, &target);
            }
            let _ = std::fs::remove_dir_all(staging);
            return Err(e.into());
        }
        let _ = std::fs::remove_dir_all(&previous);
        Ok(())
    }

    pub fn sync_skills(&self, names: Option<&[String]>, force: bool) -> Result<Vec<SyncReport>> {
        let targets = match names {
            Some(names) => names
                .iter()
                .map(|name| self.skill(name)?.ok_or_else(|| Error::NotFound(format!("no skill `{name}`"))))
                .collect::<Result<Vec<_>>>()?,
            None => self.skills()?,
        };
        let roots = default_skill_roots();
        targets.iter().map(|skill| Ok(SyncReport { name: skill.name.clone(), outcome: self.sync_one(skill, force, &roots)? })).collect()
    }

    fn sync_one(&self, skill: &Skill, force: bool, roots: &[SkillRoot]) -> Result<SyncOutcome> {
        let Some(source) = &skill.source else {
            return Ok(SyncOutcome::Manual);
        };
        if !source.is_dir() {
            return Ok(SyncOutcome::MissingUpstream(source.clone()));
        }
        let parsed = frontmatter::parse(&std::fs::read_to_string(source.join(SKILL_FILE))?)?;
        let tree = read_tree(source)?;
        if skill.source_hash.as_deref() == Some(tree.hash.as_str()) {
            return Ok(SyncOutcome::UpToDate);
        }
        let local_dir = self.skill_root().join(&skill.name);
        let local = if local_dir.exists() {
            match read_tree(&local_dir) {
                Ok(tree) => tree.hash,
                Err(error) => return Ok(SyncOutcome::LocalUnreadable(format!("{}: {error}", local_dir.display()))),
            }
        } else {
            skill.source_hash.clone().unwrap_or_default()
        };
        if !force && skill.source_hash.as_deref() != Some(local.as_str()) {
            return Ok(SyncOutcome::Diverged);
        }
        self.install_tree(source, &tree, &parsed, Some(source), roots)?;
        Ok(SyncOutcome::Updated)
    }

    pub fn check_skills(&self, names: Option<&[String]>) -> Result<Vec<SkillCheck>> {
        let targets = match names {
            Some(names) => names
                .iter()
                .map(|name| self.skill(name)?.ok_or_else(|| Error::NotFound(format!("no skill `{name}`"))))
                .collect::<Result<Vec<_>>>()?,
            None => self.skills()?,
        };
        targets
            .iter()
            .map(|skill| {
                let Some(source) = &skill.source else {
                    return Ok(SkillCheck { name: skill.name.clone(), state: UpdateState::Manual, upstream: None });
                };
                let upstream = Some(source.clone());
                if !source.is_dir() {
                    return Ok(SkillCheck { name: skill.name.clone(), state: UpdateState::Missing, upstream });
                }
                let tree = read_tree(source)?;
                let state = if skill.source_hash.as_deref() == Some(tree.hash.as_str()) {
                    UpdateState::Current
                } else {
                    let local = read_tree(&self.skill_root().join(&skill.name)).map_or_else(|_| String::new(), |tree| tree.hash);
                    if skill.source_hash.as_deref() == Some(local.as_str()) { UpdateState::Available } else { UpdateState::Diverged }
                };
                Ok(SkillCheck { name: skill.name.clone(), state, upstream })
            })
            .collect()
    }

    pub fn create_skill(&self, draft: &SkillDraft) -> Result<Skill> {
        frontmatter::validate_name(&draft.name)?;
        if self.skill(&draft.name)?.is_some() {
            return Err(Error::Invalid(format!("a skill named `{}` already exists", draft.name)));
        }
        let description = draft.description.trim();
        if description.is_empty() {
            return Err(Error::Invalid("a skill needs a description".into()));
        }
        let staging = self.stage_tree(&draft.name, |staging| write_draft(staging, draft, description))?;
        let tree = read_tree(&staging)?;
        self.swap_in(&draft.name, &staging)?;
        let now = now_ms();
        let inserted = self.in_transaction(|store| {
            let conn = store.connection();
            conn.execute(
                "INSERT INTO skills (name, description, content_hash, created_at, updated_at, on_request)
                 VALUES (?1, ?2, ?3, ?4, ?4, 0)",
                params![draft.name, description, tree.hash, now],
            )?;
            let id: i64 = conn.query_row("SELECT id FROM skills WHERE name = ?1", [&draft.name], |row| row.get(0))?;
            insert_files(conn, id, &tree.files)?;
            Ok(())
        });
        if let Err(e) = inserted {
            let _ = std::fs::remove_dir_all(self.skill_root().join(&draft.name));
            return Err(e);
        }
        self.skill(&draft.name)?.ok_or_else(|| Error::NotFound(format!("no skill `{}`", draft.name)))
    }

    pub fn skill_manifest(&self, name: &str) -> Result<SkillManifest> {
        let skill = self.skill(name)?.ok_or_else(|| Error::NotFound(format!("no skill `{name}`")))?;
        let text = std::fs::read_to_string(self.skill_root().join(&skill.name).join(SKILL_FILE))?;
        let parsed = frontmatter::parse(&text)?;
        let tree = read_tree(&self.skill_root().join(&skill.name))?;
        Ok(SkillManifest { name: skill.name, description: skill.description, frontmatter: Value::Object(parsed.fields), files: tree.files })
    }

    pub fn read_skill_file(&self, name: &str, rel: &str) -> Result<SkillContent> {
        self.skill(name)?.ok_or_else(|| Error::NotFound(format!("no skill `{name}`")))?;
        read_file(&self.skill_root().join(name), rel)
    }

    pub fn skill_directory(&self, name: &str, rel: Option<&str>) -> Result<Vec<SkillDirEntry>> {
        self.skill(name)?.ok_or_else(|| Error::NotFound(format!("no skill `{name}`")))?;
        files::list_dir(&self.skill_root().join(name), rel.unwrap_or(""))
    }

    pub fn remove_skill(&self, name: &str) -> Result<()> {
        let skill = self.skill(name)?.ok_or_else(|| Error::NotFound(format!("no skill `{name}`")))?;
        let dir = self.skill_root().join(&skill.name);
        if dir.exists() {
            std::fs::remove_dir_all(&dir)?;
        }
        self.connection().execute("DELETE FROM skills WHERE id = ?1", [skill.id])?;
        Ok(())
    }
}

enum ImportOutcome {
    New(String),
    Updated(String),
    Unchanged(String),
    Conflict(SkillConflict),
    Disabled(String),
    Blocked(String),
}

fn insert_files(conn: &Connection, skill_id: i64, files: &[SkillFile]) -> Result<()> {
    for file in files {
        conn.execute(
            "INSERT INTO skill_files (skill_id, path, digest, size) VALUES (?1, ?2, ?3, ?4)",
            params![skill_id, file.path, file.digest, i64::try_from(file.size).unwrap_or(i64::MAX)],
        )?;
    }
    Ok(())
}

fn write_draft(staging: &Path, draft: &SkillDraft, description: &str) -> Result<()> {
    let mut fields = Map::new();
    fields.insert("name".into(), Value::String(draft.name.clone()));
    fields.insert("description".into(), Value::String(description.to_string()));
    let yaml =
        serde_yaml_ng::to_string(&Value::Object(fields)).map_err(|e| Error::Invalid(format!("can't write skill frontmatter: {e}")))?;
    let body = draft.body.trim();
    let skill_md =
        if body.is_empty() { format!("---\n{}\n---\n", yaml.trim_end()) } else { format!("---\n{}\n---\n\n{body}\n", yaml.trim_end()) };
    std::fs::write(staging.join(SKILL_FILE), skill_md)?;
    for attachment in &draft.files {
        let rel = files::relative(&attachment.path)?;
        if rel == Path::new(SKILL_FILE) {
            return Err(Error::Invalid(format!("write the instructions in `body`, not in `{}`", attachment.path)));
        }
        let target = staging.join(rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&target, &attachment.text)?;
    }
    Ok(())
}

fn is_skipped(dir: &Path, skip: &[String]) -> bool {
    let path = dir.to_string_lossy().to_lowercase();
    skip.iter().any(|fragment| !fragment.trim().is_empty() && path.contains(&fragment.trim().to_lowercase()))
}

const SKILL_LOCK_FILE: &str = ".skill-lock.json";
const SKILL_LOCK_SEARCH_DEPTH: usize = 3;

fn package_repo(path: &Path, roots: &[SkillRoot]) -> Option<String> {
    let in_agent_folder = roots.iter().any(|root| path.starts_with(&root.path));
    let shared_lock_dir = dirs::home_dir().filter(|_| in_agent_folder).map(|home| home.join(".agents"));
    package_repo_with_shared_lock(path, shared_lock_dir.as_deref())
}

fn package_repo_with_shared_lock(path: &Path, shared_lock_dir: Option<&Path>) -> Option<String> {
    let nearby = path.ancestors().skip(1).take(SKILL_LOCK_SEARCH_DEPTH);
    nearby
        .clone()
        .find_map(|dir| lock_file_repo(dir, path))
        .or_else(|| github_repo(path))
        .or_else(|| shared_lock_dir.filter(|dir| !nearby.clone().any(|near| near == *dir)).and_then(|dir| lock_file_repo(dir, path)))
}

fn lock_file_repo(lock_dir: &Path, skill_dir: &Path) -> Option<String> {
    let folder = skill_dir.file_name()?.to_str()?;
    let lock: Value = serde_json::from_str(&std::fs::read_to_string(lock_dir.join(SKILL_LOCK_FILE)).ok()?).ok()?;
    locked_repo(lock.get("skills")?.get(folder)?)
}

fn locked_repo(entry: &Value) -> Option<String> {
    if entry.get("sourceType").and_then(Value::as_str) != Some("github") {
        return None;
    }
    if let Some(repo) = entry.get("sourceUrl").and_then(Value::as_str).and_then(parse_github_url) {
        return Some(repo);
    }
    let source = entry.get("source").and_then(Value::as_str)?;
    parse_github_url(&format!("https://github.com/{source}"))
}

fn github_repo(path: &Path) -> Option<String> {
    let output = std::process::Command::new("git").args(["-C", path.to_str()?, "remote", "get-url", "origin"]).output().ok()?;
    if !output.status.success() {
        return None;
    }
    parse_github_url(String::from_utf8(output.stdout).ok()?.trim())
}

fn parse_github_url(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("http://github.com/"))
        .or_else(|| url.strip_prefix("ssh://git@github.com/"))
        .or_else(|| url.strip_prefix("git@github.com:"))?;
    let rest = rest.trim_end_matches('/').trim_end_matches(".git");
    let mut parts = rest.split('/');
    let owner = parts.next().filter(|part| !part.is_empty())?;
    let repo = parts.next().filter(|part| !part.is_empty())?;
    parts.next().is_none().then(|| format!("{owner}/{repo}"))
}

fn discover(root: &Path) -> Result<Vec<PathBuf>> {
    if !root.is_dir() {
        return Ok(Vec::new());
    }
    if root.join(SKILL_FILE).is_file() {
        return Ok(vec![root.to_path_buf()]);
    }
    let mut found = Vec::new();
    collect_skill_dirs(root, 0, &mut found)?;
    found.sort();
    Ok(found)
}

fn collect_skill_dirs(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) -> Result<()> {
    if depth > 2 {
        return Ok(());
    }
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        if path.join(SKILL_FILE).is_file() {
            found.push(path);
        } else {
            collect_skill_dirs(&path, depth + 1, found)?;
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
        upstream: PathBuf,
    }

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("feeder-skills-{tag}-{}-{}", std::process::id(), fastrand::u32(..)));
            std::fs::create_dir_all(&dir).unwrap();
            let upstream = dir.join("upstream");
            std::fs::create_dir_all(upstream.join("references")).unwrap();
            std::fs::write(
                upstream.join(SKILL_FILE),
                "---\nname: sample-skill\ndescription: Use when testing skills.\n---\n\n# Sample\n\nRead `references/check.md`.\n",
            )
            .unwrap();
            std::fs::write(upstream.join("references/check.md"), "check one\n").unwrap();
            let store = Store::open(&dir.join("data")).unwrap();
            Self { store, dir, upstream }
        }

        fn edit_upstream(&self, body: &str) {
            std::fs::write(self.upstream.join("references/check.md"), body).unwrap();
        }

        fn local(&self, rel: &str) -> PathBuf {
            self.store.skill_root().join("sample-skill").join(rel)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn importing_copies_the_tree_records_provenance_and_is_idempotent() {
        let t = Scratch::new("import");
        let report = t.store.import_skills(&t.upstream, false).unwrap();
        assert_eq!(report.imported, ["sample-skill"]);
        assert_eq!(report.changed(), 1);
        assert!(report.conflicts.is_empty() && report.skipped.is_empty());

        let skill = t.store.skill("sample-skill").unwrap().unwrap();
        assert_eq!(skill.description, "Use when testing skills.");
        assert_eq!(skill.files, 2);
        let skill_md = std::fs::metadata(t.local(SKILL_FILE)).unwrap().len();
        assert_eq!(skill.bytes, skill_md + 10);
        assert_eq!(skill.source.as_deref(), Some(t.upstream.canonicalize().unwrap().as_path()));
        assert_eq!(skill.state(), SkillState::Synced);
        assert_eq!(std::fs::read(t.local("references/check.md")).unwrap(), b"check one\n");

        let again = t.store.import_skills(&t.upstream, false).unwrap();
        assert_eq!(again.unchanged, ["sample-skill"]);
        assert_eq!(t.store.skills().unwrap().len(), 1);
    }

    #[test]
    fn importing_a_different_copy_conflicts_until_forced() {
        let t = Scratch::new("conflict");
        t.store.import_skills(&t.upstream, false).unwrap();
        t.edit_upstream("check two\n");
        let report = t.store.import_skills(&t.upstream, false).unwrap();
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].name, "sample-skill");
        assert_eq!(std::fs::read(t.local("references/check.md")).unwrap(), b"check one\n");

        let forced = t.store.import_skills(&t.upstream, true).unwrap();
        assert_eq!(forced.updated, ["sample-skill"]);
        assert_eq!(std::fs::read(t.local("references/check.md")).unwrap(), b"check two\n");
    }

    #[test]
    fn sync_updates_clean_skills_and_reports_divergence_missing_sources_and_manual_ones() {
        let t = Scratch::new("sync");
        t.store.import_skills(&t.upstream, false).unwrap();
        assert_eq!(t.store.sync_skills(None, false).unwrap()[0].outcome, SyncOutcome::UpToDate);

        t.edit_upstream("check two\n");
        assert_eq!(t.store.check_skills(None).unwrap()[0].state, UpdateState::Available);
        assert_eq!(t.store.sync_skills(None, false).unwrap()[0].outcome, SyncOutcome::Updated);
        assert_eq!(std::fs::read(t.local("references/check.md")).unwrap(), b"check two\n");
        assert_eq!(t.store.check_skills(None).unwrap()[0].state, UpdateState::Current);

        t.edit_upstream("check three\n");
        std::fs::write(t.local("references/check.md"), "local edit\n").unwrap();
        assert_eq!(t.store.check_skills(None).unwrap()[0].state, UpdateState::Diverged);
        assert_eq!(t.store.sync_skills(None, false).unwrap()[0].outcome, SyncOutcome::Diverged);
        assert_eq!(std::fs::read(t.local("references/check.md")).unwrap(), b"local edit\n");
        assert_eq!(t.store.sync_skills(None, true).unwrap()[0].outcome, SyncOutcome::Updated);
        assert_eq!(std::fs::read(t.local("references/check.md")).unwrap(), b"check three\n");

        std::fs::remove_dir_all(&t.upstream).unwrap();
        assert_eq!(t.store.check_skills(None).unwrap()[0].state, UpdateState::Missing);
        assert!(matches!(t.store.sync_skills(None, false).unwrap()[0].outcome, SyncOutcome::MissingUpstream(_)));

        t.store.create_skill(&SkillDraft::new("hand-written", "Kept by hand.", "Body")).unwrap();
        assert_eq!(t.store.skill("hand-written").unwrap().unwrap().state(), SkillState::Manual);
        let checks = t.store.check_skills(None).unwrap();
        assert_eq!(checks.iter().find(|c| c.name == "hand-written").unwrap().state, UpdateState::Manual);
        assert_eq!(checks.iter().find(|c| c.name == "sample-skill").unwrap().state, UpdateState::Missing);
        assert_eq!(t.store.sync_skills(Some(&["hand-written".to_string()]), false).unwrap()[0].outcome, SyncOutcome::Manual);
        assert!(t.store.sync_skills(Some(&["absent".to_string()]), false).is_err());
    }

    #[test]
    fn manifests_match_the_copied_bytes() {
        let t = Scratch::new("manifest");
        t.store.import_skills(&t.upstream, false).unwrap();
        let manifest = t.store.skill_manifest("sample-skill").unwrap();
        assert_eq!(manifest.name, "sample-skill");
        assert_eq!(manifest.frontmatter["description"], "Use when testing skills.");
        assert_eq!(manifest.files.len(), 2);
        let check = manifest.files.iter().find(|file| file.path == "references/check.md").unwrap();
        assert_eq!(check.digest, files::digest(b"check one\n"));
        assert_eq!(check.size, 10);
        assert!(t.store.skill_manifest("absent").is_err());
    }

    #[test]
    fn file_reads_stay_inside_the_skill_and_directories_list() {
        let t = Scratch::new("read");
        t.store.import_skills(&t.upstream, false).unwrap();
        let content = t.store.read_skill_file("sample-skill", "references/check.md").unwrap();
        assert_eq!(content.mime_type, "text/markdown");
        assert_eq!(content.bytes, b"check one\n");
        assert!(t.store.read_skill_file("sample-skill", "../../feeder.db").is_err());
        assert!(t.store.read_skill_file("sample-skill", "/etc/passwd").is_err());
        assert!(t.store.read_skill_file("absent", "SKILL.md").is_err());

        let entries = t.store.skill_directory("sample-skill", None).unwrap();
        let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, [SKILL_FILE, "references"]);
        assert!(entries[1].is_dir);
    }

    #[test]
    fn creating_a_skill_writes_frontmatter_and_supporting_files() {
        let t = Scratch::new("create");
        let draft = SkillDraft::new("manual-skill", "Use for manual notes.", "# Manual\n\nDo the thing.")
            .with_file("references/detail.md", "More detail.\n");
        let skill = t.store.create_skill(&draft).unwrap();
        assert_eq!(skill.name, "manual-skill");
        assert_eq!(skill.state(), SkillState::Manual);
        assert_eq!(skill.files, 2);
        let manifest = t.store.skill_manifest("manual-skill").unwrap();
        assert_eq!(manifest.frontmatter["name"], "manual-skill");
        assert_eq!(manifest.frontmatter["description"], "Use for manual notes.");
        let body = t.store.read_skill_file("manual-skill", SKILL_FILE).unwrap();
        let text = String::from_utf8(body.bytes).unwrap();
        assert!(text.starts_with("---\nname: manual-skill\ndescription: Use for manual notes.\n---\n\n# Manual"));
        assert_eq!(t.store.read_skill_file("manual-skill", "references/detail.md").unwrap().bytes, b"More detail.\n");

        assert!(t.store.create_skill(&draft).is_err(), "names are unique");
        assert!(t.store.create_skill(&SkillDraft::new("Bad Name", "x", "y")).is_err());
        assert!(t.store.create_skill(&SkillDraft::new("ok-name", "", "y")).is_err());
        assert!(t.store.create_skill(&SkillDraft::new("other", "x", "y").with_file("../escape", "z")).is_err());
        assert!(t.store.create_skill(&SkillDraft::new("third", "x", "y").with_file(SKILL_FILE, "z")).is_err());
    }

    #[test]
    fn sync_never_overwrites_a_local_copy_it_cannot_read() {
        let t = Scratch::new("sync-unreadable");
        t.store.import_skills(&t.upstream, false).unwrap();
        std::os::unix::fs::symlink(t.dir.join("missing-target"), t.local("references/broken.md")).unwrap();
        t.edit_upstream("check two\n");
        let report = &t.store.sync_skills(None, false).unwrap()[0];
        assert!(matches!(&report.outcome, SyncOutcome::LocalUnreadable(reason) if reason.contains("No such file")), "{report:?}");
        assert_eq!(std::fs::read(t.local("references/check.md")).unwrap(), b"check one\n");
        std::fs::remove_file(t.local("references/broken.md")).unwrap();
        assert_eq!(t.store.sync_skills(None, false).unwrap()[0].outcome, SyncOutcome::Updated);
    }

    #[test]
    fn removing_a_skill_deletes_its_folder_and_row() {
        let t = Scratch::new("remove");
        t.store.import_skills(&t.upstream, false).unwrap();
        let dir = t.store.skill_root().join("sample-skill");
        assert!(dir.is_dir());
        t.store.remove_skill("sample-skill").unwrap();
        assert!(!dir.exists());
        assert!(t.store.skills().unwrap().is_empty());
        assert!(t.store.remove_skill("sample-skill").is_err());
    }

    #[test]
    fn github_origins_are_parsed_from_common_remote_urls() {
        assert_eq!(parse_github_url("https://github.com/emilkowalski/skills.git").as_deref(), Some("emilkowalski/skills"));
        assert_eq!(parse_github_url("https://github.com/emilkowalski/skills").as_deref(), Some("emilkowalski/skills"));
        assert_eq!(parse_github_url("git@github.com:emilkowalski/skills.git").as_deref(), Some("emilkowalski/skills"));
        assert_eq!(parse_github_url("ssh://git@github.com/emilkowalski/skills.git").as_deref(), Some("emilkowalski/skills"));
        assert_eq!(parse_github_url("https://gitlab.com/owner/repo.git"), None);
        assert_eq!(parse_github_url("https://github.com/owner/repo/tree/main"), None);
        assert_eq!(parse_github_url("not a url"), None);
    }

    #[test]
    fn importing_from_a_github_checkout_records_the_repo() {
        let t = Scratch::new("repo");
        let ok = std::process::Command::new("git").args(["init", "-q"]).current_dir(&t.upstream).status().unwrap().success();
        assert!(ok);
        let ok = std::process::Command::new("git")
            .args(["remote", "add", "origin", "https://github.com/example/skills.git"])
            .current_dir(&t.upstream)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        t.store.import_skills(&t.upstream, false).unwrap();
        assert_eq!(t.store.skill("sample-skill").unwrap().unwrap().source_repo.as_deref(), Some("example/skills"));
        let manifest = t.store.skill_manifest("sample-skill").unwrap();
        assert_eq!(manifest.name, "sample-skill");
    }

    #[test]
    fn importing_from_a_skills_cli_folder_records_the_package_from_its_lock_file() {
        let t = Scratch::new("lock");
        let agents = t.dir.join("agents");
        let skill = agents.join("skills").join("sample-skill");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::copy(t.upstream.join(SKILL_FILE), skill.join(SKILL_FILE)).unwrap();
        let lock = serde_json::json!({
            "version": 3,
            "skills": {
                "sample-skill": {"source": "example/design-skills", "sourceType": "github", "sourceUrl": "https://github.com/example/design-skills.git"},
                "local-skill": {"source": "./mine", "sourceType": "local"}
            }
        });
        std::fs::write(agents.join(SKILL_LOCK_FILE), lock.to_string()).unwrap();
        t.store.import_skills(&agents.join("skills"), false).unwrap();
        assert_eq!(t.store.skill("sample-skill").unwrap().unwrap().source_repo.as_deref(), Some("example/design-skills"));
        assert_eq!(locked_repo(&lock["skills"]["local-skill"]), None);
    }

    #[test]
    fn a_copy_in_another_tool_folder_uses_the_shared_lock_file() {
        let t = Scratch::new("lock-shared");
        let shared = t.dir.join("agents");
        std::fs::create_dir_all(&shared).unwrap();
        let lock = serde_json::json!({"skills": {"upstream": {"source": "example/design-skills", "sourceType": "github"}}});
        std::fs::write(shared.join(SKILL_LOCK_FILE), lock.to_string()).unwrap();
        assert_eq!(package_repo_with_shared_lock(&t.upstream, Some(&shared)).as_deref(), Some("example/design-skills"));
        assert_eq!(package_repo_with_shared_lock(&t.upstream, None), None);
    }

    #[test]
    fn reimporting_an_unchanged_skill_fills_in_a_missing_package() {
        let t = Scratch::new("lock-backfill");
        let agents = t.dir.join("agents");
        let skill = agents.join("skills").join("sample-skill");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::copy(t.upstream.join(SKILL_FILE), skill.join(SKILL_FILE)).unwrap();
        t.store.import_skills(&agents.join("skills"), false).unwrap();
        assert_eq!(t.store.skill("sample-skill").unwrap().unwrap().source_repo, None);
        let lock = serde_json::json!({"skills": {"sample-skill": {"source": "example/design-skills", "sourceType": "github"}}});
        std::fs::write(agents.join(SKILL_LOCK_FILE), lock.to_string()).unwrap();
        let report = t.store.import_skills(&agents.join("skills"), false).unwrap();
        assert_eq!(report.unchanged, vec!["sample-skill".to_string()]);
        assert_eq!(t.store.skill("sample-skill").unwrap().unwrap().source_repo.as_deref(), Some("example/design-skills"));
    }

    #[test]
    fn skipped_source_fragments_are_left_out_of_the_import() {
        let t = Scratch::new("skip-source");
        let nested = t.dir.join("root").join("synced").join("plugin");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join(SKILL_FILE), "---\nname: plugin-skill\ndescription: Anthropic plugin.\n---\nBody\n").unwrap();
        let kept = t.dir.join("root").join("kept");
        std::fs::create_dir_all(&kept).unwrap();
        std::fs::write(kept.join(SKILL_FILE), "---\nname: kept-skill\ndescription: Mine.\n---\nBody\n").unwrap();
        let all = t.store.import_skills(&t.dir.join("root"), false).unwrap();
        assert_eq!(all.imported.len(), 2);
        t.store.remove_skill("plugin-skill").unwrap();
        t.store.remove_skill("kept-skill").unwrap();
        let filtered = t.store.import_skills_excluding(&t.dir.join("root"), false, &["synced".into()]).unwrap();
        assert_eq!(filtered.imported, ["kept-skill"]);
    }

    #[test]
    fn a_broken_skill_is_skipped_without_stopping_the_rest() {
        let t = Scratch::new("skip");
        let broken = t.dir.join("broken");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join(SKILL_FILE), "no frontmatter").unwrap();
        let report = t.store.import_skills(&t.dir, false).unwrap();
        assert_eq!(report.imported, ["sample-skill"]);
        assert_eq!(report.skipped.len(), 1);
        assert!(report.skipped[0].reason.contains("frontmatter"));
    }

    #[test]
    fn managed_marker_is_skipped_only_when_requested_and_extra_roots_discover_deduped() {
        let t = Scratch::new("managed-and-roots");
        let home = t.dir.join("home");
        let antigravity = home.join(".gemini/antigravity/skills");
        let t3 = home.join(".claude-work-t3/skills");
        let claude = home.join(".claude/skills");
        let managed = antigravity.join("feeder-update");
        let user_skill = t3.join("custom-skill");
        std::fs::create_dir_all(&managed).unwrap();
        std::fs::create_dir_all(&user_skill).unwrap();
        std::fs::create_dir_all(&claude).unwrap();
        std::fs::write(managed.join(SKILL_FILE), "---\nname: feeder-update\ndescription: Managed.\n---\nBody\n").unwrap();
        std::fs::write(managed.join(MANAGED_MARKER), "feeder\n").unwrap();
        std::fs::write(user_skill.join(SKILL_FILE), "---\nname: custom-skill\ndescription: Custom.\n---\nBody\n").unwrap();

        let roots = homes::roots(&home, Some(&home.join(".claude")));
        let tools: Vec<&str> = roots.iter().map(|r| r.tool).collect();
        assert_eq!(tools, vec!["Claude Code", "Antigravity", "T3 Code"]);

        let skipped = t.store.import_skills_inner(&antigravity, false, &[], true).unwrap();
        assert!(skipped.imported.is_empty());

        let explicit = t.store.import_skills_excluding(&antigravity, false, &[]).unwrap();
        assert_eq!(explicit.imported, vec!["feeder-update"]);
    }
}
