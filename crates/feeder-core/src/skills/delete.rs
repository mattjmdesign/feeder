use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, params};
use serde_json::Value;

use super::{InstallKind, SKILL_LOCK_FILE, SKILL_LOCK_SEARCH_DEPTH, SkillRoot, default_skill_roots, package_repo};
use crate::{Error, Result, Store, now_ms};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    Skill,
    Package,
}

impl BlockKind {
    fn as_str(self) -> &'static str {
        match self {
            BlockKind::Skill => "skill",
            BlockKind::Package => "package",
        }
    }

    fn parse(text: &str) -> BlockKind {
        if text == "package" { BlockKind::Package } else { BlockKind::Skill }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillBlock {
    pub kind: BlockKind,
    pub value: String,
    pub created_at: i64,
}

#[derive(Debug, Default)]
pub(super) struct Blocks {
    names: HashSet<String>,
    packages: HashSet<String>,
}

impl Blocks {
    pub(super) fn excludes(&self, name: &str, source: &Path, roots: &[SkillRoot]) -> bool {
        self.names.contains(name)
            || (!self.packages.is_empty() && package_repo(source, roots).is_some_and(|repo| self.packages.contains(&repo)))
    }
}

pub(super) fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS skill_blocks (
            kind TEXT NOT NULL,
            value TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            PRIMARY KEY (kind, value)
        );",
    )?;
    Ok(())
}

impl Store {
    pub fn delete_skills(&self, names: &[String]) -> Result<Vec<String>> {
        self.delete_skills_in(names, &default_skill_roots())
    }

    pub fn delete_skills_in(&self, names: &[String], roots: &[SkillRoot]) -> Result<Vec<String>> {
        let plans = self.disable_plans_in(names, roots)?;
        for plan in &plans {
            if plan.is_empty() && self.disabled_skill(&plan.name)?.is_none() {
                return Err(Error::NotFound(format!("no skill `{}` is installed", plan.name)));
            }
        }
        let mut deleted = Vec::new();
        for plan in plans {
            let folders: Vec<PathBuf> =
                plan.installs.iter().filter(|install| install.kind == InstallKind::Folder).map(|install| install.path.clone()).collect();
            if !plan.is_empty() {
                self.apply_disable(&plan, roots)?;
            }
            self.delete_disabled_skill(&plan.name)?;
            for folder in &folders {
                remove_lock_entry(folder);
            }
            self.block(BlockKind::Skill, &plan.name)?;
            deleted.push(plan.name);
        }
        Ok(deleted)
    }

    pub fn delete_package(&self, repo: &str, names: &[String]) -> Result<Vec<String>> {
        self.delete_package_in(repo, names, &default_skill_roots())
    }

    pub fn delete_package_in(&self, repo: &str, names: &[String], roots: &[SkillRoot]) -> Result<Vec<String>> {
        let deleted = self.delete_skills_in(names, roots)?;
        self.block(BlockKind::Package, repo)?;
        Ok(deleted)
    }

    fn block(&self, kind: BlockKind, value: &str) -> Result<()> {
        self.connection().execute(
            "INSERT INTO skill_blocks (kind, value, created_at) VALUES (?1, ?2, ?3) ON CONFLICT(kind, value) DO NOTHING",
            params![kind.as_str(), value, now_ms()],
        )?;
        Ok(())
    }

    pub fn skill_blocks(&self) -> Result<Vec<SkillBlock>> {
        let mut stmt = self.connection().prepare("SELECT kind, value, created_at FROM skill_blocks ORDER BY created_at DESC, value")?;
        let rows = stmt.query_map([], |row| {
            Ok(SkillBlock { kind: BlockKind::parse(&row.get::<_, String>(0)?), value: row.get(1)?, created_at: row.get(2)? })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn allow_skill_again(&self, kind: BlockKind, value: &str) -> Result<()> {
        let removed =
            self.connection().execute("DELETE FROM skill_blocks WHERE kind = ?1 AND value = ?2", params![kind.as_str(), value])?;
        if removed == 0 {
            return Err(Error::NotFound(format!("`{value}` isn't blocked")));
        }
        Ok(())
    }

    pub(super) fn blocks(&self) -> Result<Blocks> {
        let mut blocks = Blocks::default();
        for block in self.skill_blocks()? {
            match block.kind {
                BlockKind::Skill => blocks.names.insert(block.value),
                BlockKind::Package => blocks.packages.insert(block.value),
            };
        }
        Ok(blocks)
    }
}

fn remove_lock_entry(skill_dir: &Path) {
    let Some(folder) = skill_dir.file_name().and_then(|name| name.to_str()) else { return };
    for dir in skill_dir.ancestors().skip(1).take(SKILL_LOCK_SEARCH_DEPTH) {
        let path = dir.join(SKILL_LOCK_FILE);
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let Ok(mut lock) = serde_json::from_str::<Value>(&text) else { continue };
        let removed = lock.get_mut("skills").and_then(Value::as_object_mut).and_then(|skills| skills.shift_remove(folder)).is_some();
        if !removed {
            continue;
        }
        let Ok(mut updated) = serde_json::to_string_pretty(&lock) else { return };
        updated.push('\n');
        let staging = dir.join(format!(".{SKILL_LOCK_FILE}.feeder-{:08x}", fastrand::u32(..)));
        if std::fs::write(&staging, updated).is_ok() && std::fs::rename(&staging, &path).is_err() {
            let _ = std::fs::remove_file(&staging);
        }
        return;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::SKILL_FILE;

    struct Scratch {
        store: Store,
        dir: PathBuf,
        home: PathBuf,
    }

    impl Scratch {
        fn new() -> Scratch {
            let dir = std::env::temp_dir().join(format!("feeder-delete-{}-{:08x}", std::process::id(), fastrand::u32(..)));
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
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(SKILL_FILE), format!("---\nname: {name}\ndescription: Does {name}.\n---\n\nBody.\n")).unwrap();
            dir
        }

        fn lock(&self, entries: &[(&str, &str)]) {
            let skills: serde_json::Map<String, Value> = entries
                .iter()
                .map(|(name, repo)| ((*name).to_string(), serde_json::json!({ "sourceType": "github", "source": repo })))
                .collect();
            let lock = serde_json::json!({ "version": 3, "skills": skills });
            std::fs::write(self.home.join(".agents").join(SKILL_LOCK_FILE), serde_json::to_string_pretty(&lock).unwrap()).unwrap();
        }

        fn import(&self) -> crate::skills::ImportReport {
            let mut report = crate::skills::ImportReport::default();
            for root in self.roots() {
                report.merge(self.store.import_skills(&root.path, false).unwrap());
            }
            report
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn deleting_removes_every_copy_and_link_and_the_lock_entry() {
        let s = Scratch::new();
        let shared = s.skill(".agents/skills/frontend-design", "frontend-design");
        let link = s.home.join(".claude/skills/frontend-design");
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&shared, &link).unwrap();
        s.skill(".agents/skills/keep", "keep");
        s.lock(&[("frontend-design", "anthropics/skills"), ("keep", "someone/skills")]);
        s.import();
        let deleted = s.store.delete_skills_in(&["frontend-design".into()], &s.roots()).unwrap();
        assert_eq!(deleted, ["frontend-design"]);
        assert!(!shared.exists());
        assert!(std::fs::symlink_metadata(&link).is_err());
        assert!(s.store.skill("frontend-design").unwrap().is_none());
        assert!(s.store.disabled_skills().unwrap().is_empty());
        assert_eq!(std::fs::read_dir(s.store.disabled_root()).unwrap().count(), 0);
        let lock: Value = serde_json::from_str(&std::fs::read_to_string(s.home.join(".agents").join(SKILL_LOCK_FILE)).unwrap()).unwrap();
        assert!(lock["skills"].get("frontend-design").is_none());
        assert!(lock["skills"].get("keep").is_some());
        s.skill(".agents/skills/frontend-design", "frontend-design");
        assert_eq!(s.import().blocked, ["frontend-design"]);
        assert!(s.store.skill("frontend-design").unwrap().is_none());
        s.store.allow_skill_again(BlockKind::Skill, "frontend-design").unwrap();
        assert_eq!(s.import().imported, ["frontend-design"]);
    }

    #[test]
    fn deleting_a_package_keeps_its_other_skills_out_later() {
        let s = Scratch::new();
        s.skill(".agents/skills/docx", "docx");
        s.skill(".agents/skills/mine", "mine");
        s.lock(&[("docx", "anthropics/skills"), ("mine", "me/skills")]);
        s.import();
        s.store.delete_package_in("anthropics/skills", &["docx".into()], &s.roots()).unwrap();
        s.skill(".agents/skills/pptx", "pptx");
        s.lock(&[("pptx", "anthropics/skills"), ("mine", "me/skills")]);
        let report = s.import();
        assert_eq!(report.blocked, ["pptx"]);
        assert!(s.store.skill("pptx").unwrap().is_none());
        assert!(s.store.skill("mine").unwrap().is_some());
        let blocks = s.store.skill_blocks().unwrap();
        assert!(blocks.iter().any(|block| block.kind == BlockKind::Package && block.value == "anthropics/skills"));
    }

    #[test]
    fn a_link_to_a_folder_outside_the_agent_folders_keeps_its_target() {
        let s = Scratch::new();
        let outside = s.skill("code/my-skills/solo", "solo");
        let link = s.home.join(".claude/skills/solo");
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        s.import();
        s.store.delete_skills_in(&["solo".into()], &s.roots()).unwrap();
        assert!(outside.join(SKILL_FILE).is_file());
        assert!(std::fs::symlink_metadata(&link).is_err());
    }

    #[test]
    fn a_disabled_skill_can_be_deleted_and_an_unknown_one_is_refused() {
        let s = Scratch::new();
        s.skill(".codex/skills/coss", "coss");
        s.import();
        s.store.disable_skills_in(&["coss".into()], &s.roots()).unwrap();
        s.store.delete_skills_in(&["coss".into()], &s.roots()).unwrap();
        assert!(s.store.disabled_skills().unwrap().is_empty());
        assert!(matches!(s.store.delete_skills_in(&["nope".into()], &s.roots()), Err(Error::NotFound(_))));
        assert!(matches!(s.store.allow_skill_again(BlockKind::Skill, "nope"), Err(Error::NotFound(_))));
    }
}
