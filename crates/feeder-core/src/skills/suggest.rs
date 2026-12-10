use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::{Error, Result, Store, now_ms};

pub const MAX_SUGGESTED_SKILLS: usize = 60;
const MAX_REASON_CHARS: usize = 240;
const MAX_SUMMARY_CHARS: usize = 600;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuggestedSkill {
    pub name: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillSuggestion {
    pub id: i64,
    pub run_id: Option<i64>,
    pub summary: String,
    pub skills: Vec<SuggestedSkill>,
    pub created_at: i64,
}

pub(super) fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS skill_suggestions (
            id INTEGER PRIMARY KEY,
            run_id INTEGER,
            summary TEXT NOT NULL,
            skills TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'pending',
            created_at INTEGER NOT NULL,
            resolved_at INTEGER
        );",
    )?;
    Ok(())
}

impl Store {
    pub fn suggest_skill_cleanup(&self, run_id: Option<i64>, summary: &str, skills: Vec<SuggestedSkill>) -> Result<SkillSuggestion> {
        let summary = summary.trim();
        if summary.chars().count() > MAX_SUMMARY_CHARS {
            return Err(Error::Invalid(format!("keep the summary under {MAX_SUMMARY_CHARS} characters")));
        }
        if skills.is_empty() {
            return Err(Error::Invalid("suggest at least one skill".into()));
        }
        if skills.len() > MAX_SUGGESTED_SKILLS {
            return Err(Error::Invalid(format!("suggest at most {MAX_SUGGESTED_SKILLS} skills at a time")));
        }
        let mut cleaned: Vec<SuggestedSkill> = Vec::new();
        let mut unknown = Vec::new();
        for skill in skills {
            let name = skill.name.trim().to_string();
            let reason = skill.reason.trim().to_string();
            if reason.is_empty() || reason.chars().count() > MAX_REASON_CHARS {
                return Err(Error::Invalid(format!("give `{name}` a reason of 1–{MAX_REASON_CHARS} characters")));
            }
            if self.skill(&name)?.is_none() {
                unknown.push(name);
            } else if !cleaned.iter().any(|existing| existing.name == name) {
                cleaned.push(SuggestedSkill { name, reason });
            }
        }
        if !unknown.is_empty() {
            return Err(Error::NotFound(format!(
                "no skill named {} in Feeder; use names from list_skill_inventory",
                unknown.iter().map(|name| format!("`{name}`")).collect::<Vec<_>>().join(", ")
            )));
        }
        let json = serde_json::to_string(&cleaned).map_err(|e| Error::Invalid(format!("can't record the suggestion: {e}")))?;
        let now = now_ms();
        let id = self.in_transaction(|store| {
            let conn = store.connection();
            conn.execute("UPDATE skill_suggestions SET status = 'replaced', resolved_at = ?1 WHERE status = 'pending'", [now])?;
            conn.execute(
                "INSERT INTO skill_suggestions (run_id, summary, skills, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![run_id, summary, json, now],
            )?;
            Ok(conn.last_insert_rowid())
        })?;
        Ok(SkillSuggestion { id, run_id, summary: summary.to_string(), skills: cleaned, created_at: now })
    }

    pub fn pending_skill_suggestion(&self) -> Result<Option<SkillSuggestion>> {
        let row = self
            .connection()
            .query_row(
                "SELECT id, run_id, summary, skills, created_at FROM skill_suggestions WHERE status = 'pending' ORDER BY id DESC LIMIT 1",
                [],
                |row| Ok((row.get::<_, i64>(0)?, row.get(1)?, row.get::<_, String>(2)?, row.get::<_, String>(3)?, row.get(4)?)),
            )
            .optional()?;
        let Some((id, run_id, summary, skills, created_at)) = row else { return Ok(None) };
        let skills: Vec<SuggestedSkill> =
            serde_json::from_str(&skills).map_err(|e| Error::Invalid(format!("skill suggestion {id} is unreadable: {e}")))?;
        let mut present = Vec::with_capacity(skills.len());
        for skill in skills {
            if self.skill(&skill.name)?.is_some() {
                present.push(skill);
            }
        }
        if present.is_empty() {
            self.resolve_skill_suggestion(id, false)?;
            return Ok(None);
        }
        Ok(Some(SkillSuggestion { id, run_id, summary, skills: present, created_at }))
    }

    pub fn resolve_skill_suggestion(&self, id: i64, applied: bool) -> Result<()> {
        let status = if applied { "applied" } else { "dismissed" };
        self.connection().execute(
            "UPDATE skill_suggestions SET status = ?1, resolved_at = ?2 WHERE id = ?3 AND status = 'pending'",
            params![status, now_ms(), id],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SkillDraft;

    struct Scratch {
        store: Store,
        dir: std::path::PathBuf,
    }

    impl Scratch {
        fn new(names: &[&str]) -> Scratch {
            let dir = std::env::temp_dir().join(format!("feeder-suggest-{}-{:08x}", std::process::id(), fastrand::u32(..)));
            let store = Store::open(&dir).unwrap();
            for name in names {
                store.create_skill(&SkillDraft::new(*name, format!("Does {name}."), "Body.")).unwrap();
            }
            Scratch { store, dir }
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn pick(name: &str) -> SuggestedSkill {
        SuggestedSkill { name: name.into(), reason: format!("{name} duplicates another skill") }
    }

    #[test]
    fn a_new_suggestion_replaces_the_pending_one() {
        let s = Scratch::new(&["coss", "coss-forms", "impeccable"]);
        s.store.suggest_skill_cleanup(Some(1), "First pass", vec![pick("coss")]).unwrap();
        let second = s
            .store
            .suggest_skill_cleanup(Some(2), "Second pass", vec![pick("coss-forms"), pick("coss-forms"), pick("impeccable")])
            .unwrap();
        let pending = s.store.pending_skill_suggestion().unwrap().unwrap();
        assert_eq!(pending.id, second.id);
        assert_eq!(pending.skills.iter().map(|skill| skill.name.as_str()).collect::<Vec<_>>(), ["coss-forms", "impeccable"]);
        s.store.resolve_skill_suggestion(second.id, true).unwrap();
        assert!(s.store.pending_skill_suggestion().unwrap().is_none());
    }

    #[test]
    fn unknown_names_and_missing_reasons_are_refused() {
        let s = Scratch::new(&["coss"]);
        let unknown = s.store.suggest_skill_cleanup(None, "", vec![pick("coss"), pick("nope")]).unwrap_err().to_string();
        assert!(unknown.contains("`nope`"), "{unknown}");
        let empty = SuggestedSkill { name: "coss".into(), reason: " ".into() };
        assert!(s.store.suggest_skill_cleanup(None, "", vec![empty]).is_err());
        assert!(s.store.pending_skill_suggestion().unwrap().is_none());
    }

    #[test]
    fn skills_that_are_gone_drop_out_of_the_suggestion() {
        let s = Scratch::new(&["coss", "impeccable"]);
        s.store.suggest_skill_cleanup(None, "", vec![pick("coss"), pick("impeccable")]).unwrap();
        s.store.remove_skill("coss").unwrap();
        let pending = s.store.pending_skill_suggestion().unwrap().unwrap();
        assert_eq!(pending.skills, [pick("impeccable")]);
        s.store.remove_skill("impeccable").unwrap();
        assert!(s.store.pending_skill_suggestion().unwrap().is_none());
    }
}
