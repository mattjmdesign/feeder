use std::collections::HashMap;
use std::fmt;
use std::str::FromStr;

use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::gardener::{CuratorRuns, MAX_EDITS_PER_RUN, Run, Scope, SessionMode};
use crate::{Error, Kind, Page, PageDraft, Result, Standing, Store, now_ms, reject_control_chars, secret_in};

pub const GARDENER: &str = "Gardener";

pub const FLAG_NOTE_CHARS: std::ops::RangeInclusive<usize> = 4..=2_000;

pub const FLAG_SUGGESTION_MAX_CHARS: usize = 10_000;

pub const REASON_MAX_CHARS: usize = 1_000;

const FLAG_RESOLUTION_MAX_CHARS: usize = 2_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FlagKind {
    Missing,
    Wrong,
    Outdated,
}

impl FlagKind {
    pub const ALL: [FlagKind; 3] = [FlagKind::Missing, FlagKind::Wrong, FlagKind::Outdated];

    pub fn as_str(self) -> &'static str {
        match self {
            FlagKind::Missing => "missing",
            FlagKind::Wrong => "wrong",
            FlagKind::Outdated => "outdated",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            FlagKind::Missing => "Missing",
            FlagKind::Wrong => "Wrong",
            FlagKind::Outdated => "Outdated",
        }
    }
}

impl fmt::Display for FlagKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for FlagKind {
    type Err = Error;

    fn from_str(s: &str) -> Result<FlagKind> {
        match s.trim().to_ascii_lowercase().as_str() {
            "missing" | "gap" => Ok(FlagKind::Missing),
            "wrong" | "incorrect" => Ok(FlagKind::Wrong),
            "outdated" | "stale" => Ok(FlagKind::Outdated),
            other => Err(Error::Invalid(format!("unknown flag kind `{other}`: use missing, wrong or outdated"))),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FlagStatus {
    Open,
    Resolved,
    Dismissed,
}

impl FlagStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            FlagStatus::Open => "open",
            FlagStatus::Resolved => "resolved",
            FlagStatus::Dismissed => "dismissed",
        }
    }

    fn parse(s: &str) -> FlagStatus {
        match s {
            "resolved" => FlagStatus::Resolved,
            "dismissed" => FlagStatus::Dismissed,
            _ => FlagStatus::Open,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedReviewStatus {
    Queued,
    Reviewed { note_id: Option<i64> },
    Dismissed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flag {
    pub id: i64,
    pub kind: FlagKind,
    pub page_id: Option<i64>,
    pub project_id: Option<i64>,
    pub agent: String,
    pub note: String,
    pub suggestion: Option<String>,
    pub status: FlagStatus,
    pub resolution: Option<String>,
    pub resolved_by: Option<String>,
    pub change_id: Option<i64>,
    pub created_at: i64,
    pub resolved_at: Option<i64>,
    pub source_update_id: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewFlag {
    pub kind: FlagKind,
    pub page_id: Option<i64>,
    pub project_id: Option<i64>,
    pub note: String,
    pub suggestion: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FlagOutcome {
    Resolved { note: String, change_id: Option<i64> },
    Dismissed { note: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChangeAction {
    Created,
    Revised,
    Archived,
    Restored,
}

impl ChangeAction {
    pub fn as_str(self) -> &'static str {
        match self {
            ChangeAction::Created => "created",
            ChangeAction::Revised => "revised",
            ChangeAction::Archived => "archived",
            ChangeAction::Restored => "restored",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ChangeAction::Created => "Wrote",
            ChangeAction::Revised => "Revised",
            ChangeAction::Archived => "Archived",
            ChangeAction::Restored => "Restored",
        }
    }

    fn parse(s: &str) -> Result<ChangeAction> {
        match s {
            "created" => Ok(ChangeAction::Created),
            "revised" => Ok(ChangeAction::Revised),
            "archived" => Ok(ChangeAction::Archived),
            "restored" => Ok(ChangeAction::Restored),
            other => Err(Error::Invalid(format!("unknown change action `{other}` in the change log"))),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageSnapshot {
    pub kind: String,
    pub topic: String,
    pub title: String,
    pub tags: Vec<String>,
    pub body: String,
}

impl PageSnapshot {
    fn of(page: &Page) -> PageSnapshot {
        PageSnapshot {
            kind: page.kind.as_str().to_string(),
            topic: page.topic.clone(),
            title: page.title.clone(),
            tags: page.tags.clone(),
            body: page.body.clone(),
        }
    }

    fn into_draft(self) -> PageDraft {
        PageDraft {
            kind: self.kind.parse().unwrap_or(Kind::Note),
            topic: Some(self.topic),
            title: self.title,
            tags: self.tags,
            body: self.body,
        }
    }
}

fn proposal_baseline(page: &Page) -> Result<String> {
    serde_json::to_string(&(PageSnapshot::of(page), page.is_archived(), page.revision, page.project_id))
        .map_err(|e| Error::Invalid(format!("can't record the proposal's original note: {e}")))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub id: i64,
    pub page_id: i64,
    pub page_title: String,
    pub action: ChangeAction,
    pub agent: String,
    pub reason: Option<String>,
    pub before: Option<PageSnapshot>,
    pub created_at: i64,
    pub reverted_at: Option<i64>,
    pub undoes: Option<i64>,
    pub source_updates: Vec<i64>,
    pub gardener_run_id: Option<i64>,
    pub source_flags: Vec<i64>,
}

impl Change {
    pub fn is_reverted(&self) -> bool {
        self.reverted_at.is_some()
    }

    pub fn is_revertible(&self) -> bool {
        !self.is_reverted() && self.undoes.is_none()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Curation {
    Create { draft: PageDraft, project_id: Option<i64> },
    CreateShared { draft: PageDraft },
    Revise { page_id: i64, draft: PageDraft },
    Archive { page_id: i64 },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Provenance {
    pub reason: String,
    pub flags: Vec<i64>,
    pub updates: Vec<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Curated {
    pub page: Page,
    pub change: Change,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProposalStatus {
    Pending,
    Applied,
    Dismissed,
}

impl ProposalStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            ProposalStatus::Pending => "pending",
            ProposalStatus::Applied => "applied",
            ProposalStatus::Dismissed => "dismissed",
        }
    }

    fn parse(s: &str) -> ProposalStatus {
        match s {
            "applied" => ProposalStatus::Applied,
            "dismissed" => ProposalStatus::Dismissed,
            _ => ProposalStatus::Pending,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proposal {
    pub id: i64,
    pub run_id: i64,
    pub action: ChangeAction,
    pub page_id: Option<i64>,
    pub project_id: Option<i64>,
    pub kind: Kind,
    pub topic: String,
    pub title: String,
    pub tags: Vec<String>,
    pub body: String,
    pub before_body: Option<String>,
    pub reason: String,
    pub source_flags: Vec<i64>,
    pub source_updates: Vec<i64>,
    pub status: ProposalStatus,
    pub change_id: Option<i64>,
    pub created_at: i64,
}

const FLAG_COLS: &str = "id, kind, page_id, project_id, agent, note, suggestion, status, resolution, resolved_by, change_id, created_at, resolved_at, source_update_id";
const CHANGE_COLS: &str = "c.id, c.page_id, c.page_title, c.action, c.agent, c.reason, c.before, c.created_at, c.reverted_at, c.undoes, c.source_updates, c.gardener_run_id, c.source_flags";
const PROPOSAL_COLS: &str = "id, run_id, action, page_id, project_id, kind, topic, title, tags, body, before_body, reason, source_flags, source_updates, status, change_id, created_at";

pub fn normalize_flag_text(note: &str, suggestion: Option<&str>) -> Result<(String, Option<String>)> {
    let note = note.trim().to_string();
    let count = note.chars().count();
    if !FLAG_NOTE_CHARS.contains(&count) {
        return Err(Error::Invalid(format!(
            "say what's missing or wrong in {}–{} characters (got {count})",
            FLAG_NOTE_CHARS.start(),
            FLAG_NOTE_CHARS.end()
        )));
    }
    let suggestion = suggestion.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    if let Some(s) = &suggestion
        && s.chars().count() > FLAG_SUGGESTION_MAX_CHARS
    {
        return Err(Error::Invalid(format!("keep the suggestion under {FLAG_SUGGESTION_MAX_CHARS} characters")));
    }
    reject_control_chars("flag note", &note)?;
    if let Some(s) = &suggestion {
        reject_control_chars("flag suggestion", s)?;
    }
    for text in std::iter::once(&note).chain(suggestion.as_ref()) {
        if let Some(what) = secret_in(text) {
            return Err(Error::Invalid(format!("this flag looks like it contains {what}; leave secrets out")));
        }
    }
    Ok((note, suggestion))
}

fn check_curator_budget(run: &Run) -> Result<()> {
    if run.mode == SessionMode::Ask {
        return Err(Error::Invalid("this Curator session is read-only".into()));
    }
    if usize::try_from(run.edits).unwrap_or(usize::MAX) >= MAX_EDITS_PER_RUN {
        return Err(Error::Invalid(format!("this session has made its {MAX_EDITS_PER_RUN} changes; leave the rest for the next session")));
    }
    Ok(())
}

impl Store {
    pub fn flag_knowledge(&self, flag: NewFlag, agent: &str) -> Result<Flag> {
        self.flag_knowledge_with_source(flag, agent, None)
    }

    pub fn flag_knowledge_with_source(&self, flag: NewFlag, agent: &str, source_update_id: Option<i64>) -> Result<Flag> {
        if let Some(uid) = source_update_id {
            self.update(uid)?.ok_or_else(|| Error::NotFound(format!("no Feed update {uid}")))?;
        }
        self.insert_flag(flag, agent, source_update_id)
    }

    pub fn flag_update_for_notebook(&self, update_id: i64, author: &str) -> Result<Flag> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let update = self.update(update_id)?.ok_or_else(|| Error::NotFound(format!("no Feed update {update_id}")))?;
        let existing = tx
            .query_row(
                &format!("SELECT {FLAG_COLS} FROM knowledge_flags WHERE source_update_id = ?1 AND status = 'open'"),
                [update_id],
                flag_row,
            )
            .optional()?;
        if let Some(flag) = existing {
            return Ok(flag);
        }
        let new_flag = NewFlag {
            kind: FlagKind::Missing,
            page_id: None,
            project_id: Some(update.project_id),
            note: "Look for a reusable lesson in this Feed update and its replies.".into(),
            suggestion: None,
        };
        let flag = self.insert_flag(new_flag, author, Some(update_id))?;
        tx.commit()?;
        Ok(flag)
    }

    fn insert_flag(&self, flag: NewFlag, agent: &str, source_update_id: Option<i64>) -> Result<Flag> {
        let NewFlag { kind, page_id, project_id, note: raw_note, suggestion: raw_suggestion } = flag;
        let (note, suggestion) = normalize_flag_text(&raw_note, raw_suggestion.as_deref())?;
        if let Some(id) = page_id
            && self.page(id)?.is_none()
        {
            return Err(Error::NotFound(format!("no Library note {id}")));
        }
        self.conn.execute(
            "INSERT INTO knowledge_flags (kind, page_id, project_id, agent, note, suggestion, status, created_at, source_update_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'open', ?7, ?8)",
            params![kind.as_str(), page_id, project_id, agent.trim(), note, suggestion, now_ms(), source_update_id],
        )?;
        let id = self.conn.last_insert_rowid();
        self.flag(id)?.ok_or_else(|| Error::NotFound(format!("flag {id} vanished")))
    }

    pub fn flag(&self, id: i64) -> Result<Option<Flag>> {
        Ok(self.conn.query_row(&format!("SELECT {FLAG_COLS} FROM knowledge_flags WHERE id = ?1"), params![id], flag_row).optional()?)
    }

    pub fn flags(&self, status: Option<FlagStatus>, limit: usize) -> Result<Vec<Flag>> {
        self.flags_in_scope(status, Scope::Notebook, limit)
    }

    pub fn flags_in_scope(&self, status: Option<FlagStatus>, scope: Scope, limit: usize) -> Result<Vec<Flag>> {
        let limit = i64::try_from(limit.max(1)).unwrap_or(i64::MAX);
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {FLAG_COLS} FROM knowledge_flags f
             WHERE (?1 IS NULL OR f.status = ?1)
               AND (?2 IS NULL OR (COALESCE(f.project_id, (SELECT p.project_id FROM notebook_pages p WHERE p.id = f.page_id)) = ?2
                   AND NOT EXISTS(SELECT 1 FROM notebook_pages p WHERE p.id = f.page_id AND p.project_id <> ?2)))
             ORDER BY f.created_at DESC, f.id DESC LIMIT ?3"
        ))?;
        let rows = stmt.query_map(params![status.map(FlagStatus::as_str), scope.project_id(), limit], flag_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn feed_review_statuses(&self, update_ids: &[i64]) -> Result<HashMap<i64, FeedReviewStatus>> {
        if update_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let ids = serde_json::json!(update_ids).to_string();
        let mut stmt = self.conn.prepare_cached(
            "SELECT requested.value, f.status, c.page_id
             FROM json_each(?1) requested
             JOIN knowledge_flags f ON f.id = (
                 SELECT id FROM knowledge_flags
                 WHERE source_update_id = requested.value
                 ORDER BY (status = 'open') DESC, id DESC LIMIT 1
             )
             LEFT JOIN notebook_changes c ON c.id = f.change_id",
        )?;
        let rows = stmt.query_map([ids], |row| {
            let status = match FlagStatus::parse(&row.get::<_, String>(1)?) {
                FlagStatus::Open => FeedReviewStatus::Queued,
                FlagStatus::Resolved => FeedReviewStatus::Reviewed { note_id: row.get(2)? },
                FlagStatus::Dismissed => FeedReviewStatus::Dismissed,
            };
            Ok((row.get(0)?, status))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn open_flag_count(&self) -> Result<usize> {
        let n: i64 = self.conn.query_row("SELECT COUNT(*) FROM knowledge_flags WHERE status = 'open'", [], |r| r.get(0))?;
        Ok(usize::try_from(n).unwrap_or(0))
    }

    pub fn close_flag(&self, id: i64, outcome: FlagOutcome, by: &str) -> Result<Flag> {
        let flag = self.flag(id)?.ok_or_else(|| Error::NotFound(format!("no flag {id}")))?;
        if flag.status != FlagStatus::Open {
            return Err(Error::Invalid(format!("flag {id} is already {}", flag.status.as_str())));
        }
        let (status, note, change_id) = match outcome {
            FlagOutcome::Resolved { note, change_id } => (FlagStatus::Resolved, note, change_id),
            FlagOutcome::Dismissed { note } => (FlagStatus::Dismissed, note, None),
        };
        if let Some(change) = change_id
            && self.change(change)?.is_none()
        {
            return Err(Error::NotFound(format!("no Library change {change}")));
        }
        let note = note.trim().to_string();
        if note.chars().count() > FLAG_RESOLUTION_MAX_CHARS {
            return Err(Error::Invalid(format!("keep the resolution under {FLAG_RESOLUTION_MAX_CHARS} characters")));
        }
        reject_control_chars("flag resolution", &note)?;
        if let Some(what) = secret_in(&note) {
            return Err(Error::Invalid(format!("flag resolution looks like {what} — remove the secret before saving")));
        }
        reject_control_chars("flag resolver", by)?;
        let changed = self.conn.execute(
            "UPDATE knowledge_flags SET status = ?1, resolution = ?2, resolved_by = ?3, change_id = ?4, resolved_at = ?5
             WHERE id = ?6 AND status = 'open'",
            params![status.as_str(), (!note.is_empty()).then_some(note), by.trim(), change_id, now_ms(), id],
        )?;
        if changed == 0 {
            let current = self.flag(id)?.ok_or_else(|| Error::NotFound(format!("no flag {id}")))?;
            return Err(Error::Invalid(format!("flag {id} is already {}", current.status.as_str())));
        }
        self.flag(id)?.ok_or_else(|| Error::NotFound(format!("no flag {id}")))
    }

    pub fn curate(&self, curation: Curation, author: &str, provenance: &Provenance) -> Result<Curated> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let result = self.curate_inner(curation, author, provenance, None)?;
        tx.commit()?;
        Ok(result)
    }

    pub fn curate_gardener_run(
        &self,
        runs: &impl CuratorRuns,
        run_id: i64,
        curation: Curation,
        provenance: &Provenance,
    ) -> Result<Curated> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let (curation, evidence) = self.prepare_gardener_curation(runs, run_id, curation, provenance)?;
        let result = self.curate_inner(curation, GARDENER, &evidence, Some(run_id))?;
        runs.bump_edits(run_id)?;
        tx.commit()?;
        Ok(result)
    }

    pub fn propose_gardener_run(
        &self,
        runs: &impl CuratorRuns,
        run_id: i64,
        curation: Curation,
        provenance: &Provenance,
    ) -> Result<Proposal> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let (curation, evidence) = self.prepare_gardener_curation(runs, run_id, curation, provenance)?;
        let reason = evidence.reason.trim().to_string();
        if reason.chars().count() > REASON_MAX_CHARS {
            return Err(Error::Invalid(format!("keep the reason under {REASON_MAX_CHARS} characters")));
        }
        self.check_gardener_edit(&curation, &evidence)?;
        let (action, page_id, project_id, draft, before) = match curation {
            Curation::Create { draft, project_id } => {
                let draft = draft.checked()?;
                if let Some(existing) = self.similar_pages(&draft)?.into_iter().find(|p| p.project_id == project_id) {
                    return Err(Error::Invalid(format!(
                        "the Library already has a note on this: #{} \"{}\". Revise it (pass id {}) rather than adding another, or file this as new only if it's a genuinely different note",
                        existing.id, existing.title, existing.id
                    )));
                }
                let duplicate_pending: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM curator_proposals WHERE run_id = ?1 AND status = 'pending' AND lower(title) = lower(?2))",
                    params![run_id, draft.title],
                    |r| r.get(0),
                )?;
                if duplicate_pending {
                    return Err(Error::Invalid(format!("a proposal for \"{}\" is already pending in this session", draft.title)));
                }
                (ChangeAction::Created, None, project_id, draft, None)
            }
            Curation::CreateShared { .. } => {
                return Err(Error::Invalid("a shared draft must be resolved before it reaches the change log".into()));
            }
            Curation::Revise { page_id, draft } => {
                let old = self.page(page_id)?.ok_or_else(|| Error::NotFound(format!("no Library note {page_id}")))?;
                let draft = draft.checked()?;
                (ChangeAction::Revised, Some(page_id), old.project_id, draft, Some(old))
            }
            Curation::Archive { page_id } => {
                let old = self.page(page_id)?.ok_or_else(|| Error::NotFound(format!("no Library note {page_id}")))?;
                let draft = PageDraft {
                    kind: old.kind,
                    topic: Some(old.topic.clone()),
                    title: old.title.clone(),
                    tags: old.tags.clone(),
                    body: old.body.clone(),
                };
                (ChangeAction::Archived, Some(page_id), old.project_id, draft, Some(old))
            }
        };
        let before_state = before.as_ref().map(proposal_baseline).transpose()?;
        let topic = draft.resolved_topic();
        tx.execute(
            "INSERT INTO curator_proposals (
                run_id, action, page_id, project_id, kind, topic, title, tags, body, before_body,
                reason, source_flags, source_updates, status, created_at, before_state
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, 'pending', ?14, ?15)",
            params![
                run_id,
                action.as_str(),
                page_id,
                project_id,
                draft.kind.as_str(),
                topic,
                draft.title,
                draft.tags.join(" "),
                draft.body,
                before.map(|page| page.body),
                reason,
                encode_ids(&evidence.flags),
                encode_ids(&evidence.updates),
                now_ms(),
                before_state,
            ],
        )?;
        let id = tx.last_insert_rowid();
        runs.bump_edits(run_id)?;
        tx.commit()?;
        self.curator_proposal(id)?.ok_or_else(|| Error::NotFound(format!("proposal {id} vanished")))
    }

    pub fn curator_proposal(&self, id: i64) -> Result<Option<Proposal>> {
        let mut stmt = self.conn.prepare(&format!("SELECT {PROPOSAL_COLS} FROM curator_proposals WHERE id = ?1"))?;
        let row = stmt.query_row([id], proposal_row).optional()?;
        row.transpose()
    }

    pub fn curator_proposals(&self, limit: usize) -> Result<Vec<Proposal>> {
        let limit = i64::try_from(limit.max(1)).unwrap_or(i64::MAX);
        let mut stmt = self.conn.prepare(&format!("SELECT {PROPOSAL_COLS} FROM curator_proposals ORDER BY id DESC LIMIT ?1"))?;
        let rows = stmt.query_map([limit], proposal_row)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?.into_iter().collect()
    }

    pub fn pending_curator_proposals(&self, limit: usize) -> Result<Vec<Proposal>> {
        let limit = i64::try_from(limit.max(1)).unwrap_or(i64::MAX);
        let mut stmt = self
            .conn
            .prepare(&format!("SELECT {PROPOSAL_COLS} FROM curator_proposals WHERE status = 'pending' ORDER BY id DESC LIMIT ?1"))?;
        let rows = stmt.query_map([limit], proposal_row)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?.into_iter().collect()
    }

    pub fn curator_proposals_for_chat(&self, runs: &impl CuratorRuns, run_id: i64) -> Result<Vec<Proposal>> {
        let roots = runs.chat_roots(run_id)?;
        let placeholders = vec!["?"; roots.len()].join(",");
        let mut stmt = self
            .conn
            .prepare(&format!("SELECT {PROPOSAL_COLS} FROM curator_proposals WHERE run_id IN ({placeholders}) ORDER BY id DESC"))?;
        let rows = stmt.query_map(rusqlite::params_from_iter(roots), proposal_row)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?.into_iter().collect()
    }

    pub fn curator_changes_for_chat(&self, runs: &impl CuratorRuns, run_id: i64) -> Result<Vec<Change>> {
        let roots = runs.chat_roots(run_id)?;
        let placeholders = vec!["?"; roots.len()].join(",");
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHANGE_COLS} FROM notebook_changes c WHERE c.gardener_run_id IN ({placeholders}) ORDER BY c.id DESC"
        ))?;
        let rows = stmt.query_map(rusqlite::params_from_iter(roots), change_row)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?.into_iter().collect()
    }

    pub fn apply_curator_proposal(&self, id: i64) -> Result<Curated> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let proposal = self.curator_proposal(id)?.ok_or_else(|| Error::NotFound(format!("no proposal {id}")))?;
        if proposal.status != ProposalStatus::Pending {
            return Err(Error::Invalid(format!("proposal {id} was already {}", proposal.status.as_str())));
        }
        if matches!(proposal.action, ChangeAction::Revised | ChangeAction::Archived) {
            let outdated = || Error::Invalid("This proposal is out of date. Ask Curator for a new proposal.".into());
            let page_id = proposal.page_id.ok_or_else(outdated)?;
            let baseline: Option<String> = tx.query_row("SELECT before_state FROM curator_proposals WHERE id = ?1", [id], |r| r.get(0))?;
            let page = self.page(page_id)?.ok_or_else(outdated)?;
            if baseline.as_deref() != Some(proposal_baseline(&page)?.as_str()) {
                return Err(outdated());
            }
        }
        let draft = PageDraft {
            kind: proposal.kind,
            topic: Some(proposal.topic.clone()),
            title: proposal.title.clone(),
            tags: proposal.tags.clone(),
            body: proposal.body.clone(),
        };
        let curation = match proposal.action {
            ChangeAction::Created => Curation::Create { draft, project_id: proposal.project_id },
            ChangeAction::Revised => {
                let page_id = proposal.page_id.ok_or_else(|| Error::Invalid("revision proposal has no page_id".into()))?;
                Curation::Revise { page_id, draft }
            }
            ChangeAction::Archived => {
                let page_id = proposal.page_id.ok_or_else(|| Error::Invalid("archive proposal has no page_id".into()))?;
                Curation::Archive { page_id }
            }
            ChangeAction::Restored => return Err(Error::Invalid("unsupported proposal action".into())),
        };
        let provenance =
            Provenance { reason: proposal.reason.clone(), flags: proposal.source_flags.clone(), updates: proposal.source_updates.clone() };
        let curated = self.curate_inner(curation, GARDENER, &provenance, Some(proposal.run_id))?;
        tx.execute(
            "UPDATE curator_proposals SET status = 'applied', change_id = ?1, page_id = ?2 WHERE id = ?3",
            params![curated.change.id, curated.page.id, id],
        )?;
        tx.commit()?;
        Ok(curated)
    }

    pub fn dismiss_curator_proposal(&self, id: i64) -> Result<Proposal> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let proposal = self.curator_proposal(id)?.ok_or_else(|| Error::NotFound(format!("no proposal {id}")))?;
        if proposal.status != ProposalStatus::Pending {
            return Err(Error::Invalid(format!("proposal {id} was already {}", proposal.status.as_str())));
        }
        tx.execute("UPDATE curator_proposals SET status = 'dismissed' WHERE id = ?1", [id])?;
        tx.commit()?;
        self.curator_proposal(id)?.ok_or_else(|| Error::NotFound(format!("no proposal {id}")))
    }

    fn prepare_gardener_curation(
        &self,
        runs: &impl CuratorRuns,
        run_id: i64,
        curation: Curation,
        provenance: &Provenance,
    ) -> Result<(Curation, Provenance)> {
        let run = runs.active_run(run_id)?;
        check_curator_budget(&run)?;
        let mut evidence = provenance.clone();
        let mut evidence_projects: Vec<i64> = Vec::new();
        let mut push_project = |source: Option<i64>| {
            if let Some(id) = source
                && !evidence_projects.contains(&id)
            {
                evidence_projects.push(id);
            }
        };
        for &id in &evidence.flags {
            let flag = self.gardener_flag(run.scope, id)?;
            if let Some(id) = flag.source_update_id
                && !evidence.updates.contains(&id)
            {
                evidence.updates.push(id);
            }
            push_project(self.flag_project(&flag)?);
        }
        for &id in &evidence.updates {
            let update = self
                .update(id)?
                .filter(|u| run.scope.includes(Some(u.project_id)))
                .ok_or_else(|| Error::NotFound(format!("no Feed update {id} in this session")))?;
            push_project(Some(update.project_id));
        }
        let resolved = match curation {
            Curation::CreateShared { draft } => {
                if run.scope.project_id().is_some() {
                    return Err(Error::Invalid("a project-scoped Curator session cannot create shared Library notes".into()));
                }
                Curation::Create { draft, project_id: None }
            }
            Curation::Create { draft, .. } => {
                let project_id = match run.scope.project_id() {
                    Some(pid) => Some(pid),
                    None => match evidence_projects.as_slice() {
                        [only] => Some(*only),
                        _ => None,
                    },
                };
                Curation::Create { draft, project_id }
            }
            Curation::Revise { page_id, draft } => {
                let page = self
                    .page(page_id)?
                    .filter(|p| run.scope.includes(p.project_id))
                    .ok_or_else(|| Error::NotFound(format!("no Library note {page_id} in this session")))?;
                if let Some(page_pid) = page.project_id
                    && evidence_projects.iter().any(|&pid| pid != page_pid)
                {
                    return Err(Error::Invalid("the evidence belongs to a different project than this note".into()));
                }
                Curation::Revise { page_id, draft }
            }
            Curation::Archive { page_id } => {
                let page = self
                    .page(page_id)?
                    .filter(|p| run.scope.includes(p.project_id))
                    .ok_or_else(|| Error::NotFound(format!("no Library note {page_id} in this session")))?;
                if let Some(page_pid) = page.project_id
                    && evidence_projects.iter().any(|&pid| pid != page_pid)
                {
                    return Err(Error::Invalid("the evidence belongs to a different project than this note".into()));
                }
                Curation::Archive { page_id }
            }
        };
        Ok((resolved, evidence))
    }

    fn flag_project(&self, flag: &Flag) -> Result<Option<i64>> {
        match (flag.project_id, flag.page_id) {
            (None, Some(id)) => Ok(self.page(id)?.and_then(|p| p.project_id)),
            (project, _) => Ok(project),
        }
    }

    fn gardener_flag(&self, scope: Scope, id: i64) -> Result<Flag> {
        let missing = || Error::NotFound(format!("no flag {id} in this session"));
        let flag = self.flag(id)?.ok_or_else(missing)?;
        if !scope.includes(self.flag_project(&flag)?) {
            return Err(missing());
        }
        if let Some(page_id) = flag.page_id
            && let Some(project_id) = self.page(page_id)?.and_then(|p| p.project_id)
            && !scope.includes(Some(project_id))
        {
            return Err(missing());
        }
        Ok(flag)
    }

    fn curate_inner(&self, curation: Curation, author: &str, provenance: &Provenance, gardener_run_id: Option<i64>) -> Result<Curated> {
        let reason = provenance.reason.trim();
        if reason.chars().count() > REASON_MAX_CHARS {
            return Err(Error::Invalid(format!("keep the reason under {REASON_MAX_CHARS} characters")));
        }
        reject_control_chars("change reason", reason)?;
        reject_control_chars("change author", author)?;
        if author == GARDENER {
            self.check_gardener_edit(&curation, provenance)?;
        }
        let (page, action, before) = match curation {
            Curation::Create { draft, project_id } => {
                let similar = if gardener_run_id.is_some() { crate::OnSimilar::RefuseInScope } else { crate::OnSimilar::Refuse };
                let page = self.create_page(draft, author, project_id, similar)?;
                (page, ChangeAction::Created, None)
            }
            Curation::CreateShared { draft } => {
                let similar = if gardener_run_id.is_some() { crate::OnSimilar::RefuseInScope } else { crate::OnSimilar::Refuse };
                let page = self.create_page(draft, author, None, similar)?;
                (page, ChangeAction::Created, None)
            }
            Curation::Revise { page_id, draft } => {
                let old = self.page(page_id)?.ok_or_else(|| Error::NotFound(format!("no Library note {page_id}")))?;
                let page = self.revise_page(page_id, draft, author)?;
                (page, ChangeAction::Revised, Some(PageSnapshot::of(&old)))
            }
            Curation::Archive { page_id } => {
                self.set_page_standing(page_id, Standing::Archived)?;
                let page = self.page(page_id)?.ok_or_else(|| Error::NotFound(format!("no Library note {page_id}")))?;
                (page, ChangeAction::Archived, None)
            }
        };
        let change_id = self.log_change(&page, action, author, reason, before.as_ref())?;
        let after = serde_json::to_string(&(PageSnapshot::of(&page), page.is_archived()))
            .map_err(|e| Error::Invalid(format!("can't record the saved note: {e}")))?;
        self.conn.execute(
            "UPDATE notebook_changes SET source_updates = ?1, source_flags = ?2, gardener_run_id = ?3, after_state = ?4 WHERE id = ?5",
            params![encode_ids(&provenance.updates), encode_ids(&provenance.flags), gardener_run_id, after, change_id],
        )?;
        for &flag in &provenance.flags {
            let found = self.flag(flag)?.ok_or_else(|| Error::NotFound(format!("no flag {flag} to cite")))?;
            if found.status == FlagStatus::Open {
                self.close_flag(flag, FlagOutcome::Resolved { note: reason.to_string(), change_id: Some(change_id) }, author)?;
            }
        }
        let change = self.change(change_id)?.ok_or_else(|| Error::NotFound(format!("change {change_id} vanished")))?;
        Ok(Curated { page, change })
    }

    fn check_gardener_edit(&self, curation: &Curation, provenance: &Provenance) -> Result<()> {
        if provenance.flags.is_empty() && provenance.updates.is_empty() {
            return Err(Error::Invalid("Curator must name the flag or Feed update an edit comes from".into()));
        }
        if provenance.reason.trim().is_empty() {
            return Err(Error::Invalid("Curator must say why it made an edit".into()));
        }
        for &id in &provenance.updates {
            if self.update(id)?.is_none() {
                return Err(Error::NotFound(format!("no Feed update {id} to cite")));
            }
        }
        let (page_id, draft) = match curation {
            Curation::Create { draft, project_id } => return self.check_gardener_links(*project_id, None, &draft.body),
            Curation::CreateShared { draft } => return self.check_gardener_links(None, None, &draft.body),
            Curation::Revise { page_id, draft } => (*page_id, Some(draft)),
            Curation::Archive { page_id } => (*page_id, None),
        };
        let page = self.page(page_id)?.ok_or_else(|| Error::NotFound(format!("no Library note {page_id}")))?;
        if let Some(draft) = draft {
            self.check_gardener_links(page.project_id, Some(&page), &draft.body)?;
        }
        if !page.human_edited {
            return Ok(());
        }
        let appends = draft.is_some_and(|d| d.title.trim() == page.title && d.body.trim().starts_with(page.body.trim()));
        if appends {
            Ok(())
        } else {
            Err(Error::Invalid(format!(
                "note #{page_id} was written by hand, so Curator may only add to its end; flag it for the person instead"
            )))
        }
    }

    fn check_gardener_links(&self, project_id: Option<i64>, previous: Option<&Page>, body: &str) -> Result<()> {
        let existing: std::collections::BTreeSet<_> = previous.into_iter().flat_map(|page| notebook_link_ids(&page.body)).collect();
        for id in notebook_link_ids(body).filter(|id| !existing.contains(id)) {
            if previous.is_some_and(|page| page.id == id) {
                return Err(Error::Invalid(format!("note #{id} cannot link to itself")));
            }
            self.page(id)?.filter(|page| !page.is_archived() && (page.project_id.is_none() || page.project_id == project_id)).ok_or_else(
                || Error::Invalid(format!("link target #{id} must be a current note in the same project or the shared Library")),
            )?;
        }
        Ok(())
    }

    pub fn change(&self, id: i64) -> Result<Option<Change>> {
        let mut stmt = self.conn.prepare(&format!("SELECT {CHANGE_COLS} FROM notebook_changes c WHERE c.id = ?1"))?;
        let row = stmt.query_row(params![id], change_row).optional()?;
        row.transpose()
    }

    pub fn changes(&self, agent: Option<&str>, page_id: Option<i64>, limit: usize) -> Result<Vec<Change>> {
        let limit = i64::try_from(limit.max(1)).unwrap_or(i64::MAX);
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHANGE_COLS} FROM notebook_changes c
             WHERE (?1 IS NULL OR c.agent = ?1) AND (?2 IS NULL OR c.page_id = ?2)
             ORDER BY c.created_at DESC, c.id DESC LIMIT ?3"
        ))?;
        let rows = stmt.query_map(params![agent, page_id, limit], change_row)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?.into_iter().collect()
    }

    pub fn gardener_run_changes(&self, run_id: i64) -> Result<Vec<Change>> {
        let mut stmt =
            self.conn.prepare(&format!("SELECT {CHANGE_COLS} FROM notebook_changes c WHERE c.gardener_run_id = ?1 ORDER BY c.id DESC"))?;
        let rows = stmt.query_map([run_id], change_row)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?.into_iter().collect()
    }

    pub fn changes_from_update(&self, update_id: i64) -> Result<Vec<Change>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHANGE_COLS} FROM notebook_changes c
             WHERE instr(' ' || c.source_updates || ' ', ' ' || ?1 || ' ') > 0
             ORDER BY c.id DESC"
        ))?;
        let rows = stmt.query_map([update_id], change_row)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?.into_iter().collect()
    }

    pub fn revert_change(&self, id: i64, by: &str) -> Result<Curated> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let change = self.change(id)?.ok_or_else(|| Error::NotFound(format!("no Library change {id}")))?;
        if change.is_reverted() {
            return Err(Error::Invalid(format!("change {id} was already reverted")));
        }
        if change.undoes.is_some() {
            return Err(Error::Invalid(format!("change {id} is itself a revert")));
        }
        let newer_live: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM notebook_changes
                           WHERE page_id = ?1 AND id > ?2 AND reverted_at IS NULL AND undoes IS NULL)",
            params![change.page_id, id],
            |r| r.get(0),
        )?;
        if newer_live {
            return Err(Error::Invalid(format!(
                "note #{} changed after this; revert its newer change first so nothing is lost",
                change.page_id
            )));
        }
        let expected: Option<String> = tx.query_row("SELECT after_state FROM notebook_changes WHERE id = ?1", [id], |r| r.get(0))?;
        if let Some(expected) = expected {
            let state: (PageSnapshot, bool) =
                serde_json::from_str(&expected).map_err(|e| Error::Invalid(format!("change {id} has unreadable saved text: {e}")))?;
            let current = self.page(change.page_id)?.ok_or_else(|| Error::NotFound(format!("no Library note {}", change.page_id)))?;
            if (PageSnapshot::of(&current), current.is_archived()) != state {
                return Err(Error::Invalid("this note was edited after Curator saved it; the current version was kept".into()));
            }
        }
        let reason = format!("Reverted: {}", change.reason.as_deref().unwrap_or(change.action.label()));
        let curated = match change.action {
            ChangeAction::Created | ChangeAction::Restored => {
                let old = self.page(change.page_id)?.ok_or_else(|| Error::NotFound(format!("no Library note {}", change.page_id)))?;
                self.set_page_standing(old.id, Standing::Archived)?;
                let page = self.page(old.id)?.ok_or_else(|| Error::NotFound(format!("no Library note {}", old.id)))?;
                let change_id = self.log_change(&page, ChangeAction::Archived, by, &reason, None)?;
                (page, change_id)
            }
            ChangeAction::Revised => {
                let before = change.before.clone().ok_or_else(|| Error::Invalid(format!("change {id} kept no earlier text")))?;
                let old = self.page(change.page_id)?.ok_or_else(|| Error::NotFound(format!("no Library note {}", change.page_id)))?;
                let page = self.revise_page(change.page_id, before.into_draft(), by)?;
                let change_id = self.log_change(&page, ChangeAction::Revised, by, &reason, Some(&PageSnapshot::of(&old)))?;
                (page, change_id)
            }
            ChangeAction::Archived => {
                self.set_page_standing(change.page_id, Standing::Current)?;
                let page = self.page(change.page_id)?.ok_or_else(|| Error::NotFound(format!("no Library note {}", change.page_id)))?;
                let change_id = self.log_change(&page, ChangeAction::Restored, by, &reason, None)?;
                (page, change_id)
            }
        };
        self.conn.execute("UPDATE notebook_changes SET reverted_at = ?1 WHERE id = ?2", params![now_ms(), id])?;
        self.conn.execute("UPDATE notebook_changes SET undoes = ?1 WHERE id = ?2", params![id, curated.1])?;
        self.conn.execute(
            "UPDATE knowledge_flags SET status = 'open', resolution = NULL, resolved_by = NULL, change_id = NULL, resolved_at = NULL
             WHERE change_id = ?1",
            params![id],
        )?;
        tx.commit()?;
        let (page, change_id) = curated;
        let change = self.change(change_id)?.ok_or_else(|| Error::NotFound(format!("change {change_id} vanished")))?;
        Ok(Curated { page, change })
    }

    fn log_change(&self, page: &Page, action: ChangeAction, agent: &str, reason: &str, before: Option<&PageSnapshot>) -> Result<i64> {
        let before =
            before.map(serde_json::to_string).transpose().map_err(|e| Error::Invalid(format!("can't record the old text: {e}")))?;
        self.conn.execute(
            "INSERT INTO notebook_changes (page_id, page_title, action, agent, reason, before, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![page.id, page.title, action.as_str(), agent.trim(), (!reason.is_empty()).then_some(reason), before, now_ms()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }
}

fn notebook_link_ids(body: &str) -> impl Iterator<Item = i64> + '_ {
    ["feeder://notebook/", "feeder://library/"].into_iter().flat_map(move |prefix| {
        body.split(prefix).skip(1).filter_map(|tail| {
            let end = tail.find(|ch: char| !ch.is_ascii_digit()).unwrap_or(tail.len());
            tail[..end].parse().ok()
        })
    })
}

fn flag_row(r: &Row<'_>) -> rusqlite::Result<Flag> {
    let kind: String = r.get(1)?;
    let status: String = r.get(7)?;
    Ok(Flag {
        id: r.get(0)?,
        kind: kind.parse().unwrap_or(FlagKind::Missing),
        page_id: r.get(2)?,
        project_id: r.get(3)?,
        agent: r.get(4)?,
        note: r.get(5)?,
        suggestion: r.get(6)?,
        status: FlagStatus::parse(&status),
        resolution: r.get(8)?,
        resolved_by: r.get(9)?,
        change_id: r.get(10)?,
        created_at: r.get(11)?,
        resolved_at: r.get(12)?,
        source_update_id: r.get(13)?,
    })
}

fn change_row(r: &Row<'_>) -> rusqlite::Result<Result<Change>> {
    let action: String = r.get(3)?;
    let before: Option<String> = r.get(6)?;
    let id: i64 = r.get(0)?;
    let parsed = ChangeAction::parse(&action).and_then(|action| {
        let before = before
            .map(|json| serde_json::from_str::<PageSnapshot>(&json))
            .transpose()
            .map_err(|e| Error::Invalid(format!("change {id} has unreadable earlier text: {e}")))?;
        Ok((action, before))
    });
    let (page_id, page_title, agent, reason) = (r.get(1)?, r.get(2)?, r.get(4)?, r.get(5)?);
    let (created_at, reverted_at, undoes) = (r.get(7)?, r.get(8)?, r.get(9)?);
    let source_updates = decode_ids(r.get::<_, Option<String>>(10)?.as_deref());
    let gardener_run_id = r.get(11)?;
    let source_flags = decode_ids(r.get::<_, Option<String>>(12)?.as_deref());
    Ok(parsed.map(|(action, before)| Change {
        id,
        page_id,
        page_title,
        action,
        agent,
        reason,
        before,
        created_at,
        reverted_at,
        undoes,
        source_updates,
        gardener_run_id,
        source_flags,
    }))
}

fn encode_ids(ids: &[i64]) -> Option<String> {
    (!ids.is_empty()).then(|| ids.iter().map(i64::to_string).collect::<Vec<_>>().join(" "))
}

fn decode_ids(ids: Option<&str>) -> Vec<i64> {
    ids.unwrap_or_default().split_whitespace().filter_map(|id| id.parse().ok()).collect()
}

fn proposal_row(r: &Row<'_>) -> rusqlite::Result<Result<Proposal>> {
    let action_str: String = r.get(2)?;
    let kind_str: String = r.get(5)?;
    let tags_str: String = r.get(8)?;
    let status_str: String = r.get(14)?;
    let id: i64 = r.get(0)?;
    let run_id: i64 = r.get(1)?;
    let page_id: Option<i64> = r.get(3)?;
    let project_id: Option<i64> = r.get(4)?;
    let topic: String = r.get(6)?;
    let title: String = r.get(7)?;
    let body: String = r.get(9)?;
    let before_body: Option<String> = r.get(10)?;
    let reason: String = r.get(11)?;
    let source_flags = decode_ids(r.get::<_, Option<String>>(12)?.as_deref());
    let source_updates = decode_ids(r.get::<_, Option<String>>(13)?.as_deref());
    let change_id: Option<i64> = r.get(15)?;
    let created_at: i64 = r.get(16)?;
    Ok(ChangeAction::parse(&action_str).map(|action| Proposal {
        id,
        run_id,
        action,
        page_id,
        project_id,
        kind: kind_str.parse().unwrap_or(Kind::Note),
        topic,
        title,
        tags: tags_str.split_whitespace().map(str::to_string).collect(),
        body,
        before_body,
        reason,
        source_flags,
        source_updates,
        status: ProposalStatus::parse(&status_str),
        change_id,
        created_at,
    }))
}

pub(crate) fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS notebook_changes (
            id INTEGER PRIMARY KEY,
            page_id INTEGER NOT NULL REFERENCES notebook_pages(id) ON DELETE CASCADE,
            page_title TEXT NOT NULL,
            action TEXT NOT NULL,
            agent TEXT NOT NULL,
            reason TEXT,
            before TEXT,
            created_at INTEGER NOT NULL,
            reverted_at INTEGER,
            undoes INTEGER REFERENCES notebook_changes(id) ON DELETE SET NULL,
            source_updates TEXT,
            gardener_run_id INTEGER,
            source_flags TEXT,
            after_state TEXT
        );
        CREATE INDEX IF NOT EXISTS notebook_changes_by_page ON notebook_changes(page_id, id DESC);
        CREATE INDEX IF NOT EXISTS notebook_changes_by_time ON notebook_changes(created_at DESC, id DESC);
        CREATE TABLE IF NOT EXISTS knowledge_flags (
            id INTEGER PRIMARY KEY,
            kind TEXT NOT NULL,
            page_id INTEGER REFERENCES notebook_pages(id) ON DELETE SET NULL,
            project_id INTEGER REFERENCES projects(id) ON DELETE SET NULL,
            agent TEXT NOT NULL,
            note TEXT NOT NULL,
            suggestion TEXT,
            status TEXT NOT NULL DEFAULT 'open',
            resolution TEXT,
            resolved_by TEXT,
            change_id INTEGER REFERENCES notebook_changes(id) ON DELETE SET NULL,
            created_at INTEGER NOT NULL,
            resolved_at INTEGER,
            source_update_id INTEGER REFERENCES updates(id) ON DELETE SET NULL
        );
        CREATE INDEX IF NOT EXISTS knowledge_flags_by_status ON knowledge_flags(status, created_at DESC, id DESC);
        CREATE TABLE IF NOT EXISTS curator_proposals (
            id INTEGER PRIMARY KEY,
            run_id INTEGER NOT NULL,
            action TEXT NOT NULL,
            page_id INTEGER REFERENCES notebook_pages(id) ON DELETE SET NULL,
            project_id INTEGER REFERENCES projects(id) ON DELETE SET NULL,
            kind TEXT NOT NULL,
            topic TEXT NOT NULL,
            title TEXT NOT NULL,
            tags TEXT NOT NULL,
            body TEXT NOT NULL,
            before_body TEXT,
            reason TEXT NOT NULL,
            source_flags TEXT,
            source_updates TEXT,
            status TEXT NOT NULL DEFAULT 'pending',
            change_id INTEGER REFERENCES notebook_changes(id) ON DELETE SET NULL,
            created_at INTEGER NOT NULL,
            before_state TEXT
        );
        CREATE INDEX IF NOT EXISTS curator_proposals_by_run ON curator_proposals(run_id, id DESC);",
    )?;
    crate::ensure_column(conn, "curator_proposals", "before_state", "TEXT")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempStore {
        store: Store,
        dir: std::path::PathBuf,
    }

    impl Drop for TempStore {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn temp_store(tag: &str) -> TempStore {
        let dir = std::env::temp_dir().join(format!("feeder-knowledge-{tag}-{}-{}", std::process::id(), fastrand::u32(..)));
        TempStore { store: Store::open(&dir).expect("store opens"), dir }
    }

    fn draft(title: &str, body: &str) -> PageDraft {
        PageDraft { kind: Kind::Note, topic: Some("tooling".into()), title: title.into(), tags: vec![], body: body.into() }
    }

    fn cites(reason: &str, flags: &[i64]) -> Provenance {
        Provenance { reason: reason.into(), flags: flags.to_vec(), updates: vec![] }
    }

    fn missing(note: &str) -> NewFlag {
        NewFlag { kind: FlagKind::Missing, page_id: None, project_id: None, note: note.into(), suggestion: None }
    }

    #[test]
    fn feed_review_status_follows_note_changes_and_undo() {
        let t = temp_store("review-status");
        let s = &t.store;
        let project = s.project_named("Alpha", None).expect("project");
        let post = |body: &str| {
            s.post(project.id, crate::NewUpdate { agent: "Codex".into(), body: body.into(), ..Default::default() }).expect("post").id
        };
        let update = post("Done: documented how to ship.");
        let unrelated = post("Done: fixed the editor.");
        let ids = [update, unrelated, update];
        let status = || s.feed_review_statuses(&ids).expect("read review states");
        assert!(status().is_empty(), "an update starts without a review");
        let flag = s.flag_update_for_notebook(update, "You").expect("queue update");
        assert_eq!(s.flag_update_for_notebook(update, "You").expect("retry queue").id, flag.id);
        assert_eq!(status(), HashMap::from([(update, FeedReviewStatus::Queued)]));

        let saved = s
            .curate(
                Curation::Create { draft: draft("Shipping", "Run the release script."), project_id: Some(project.id) },
                GARDENER,
                &cites("Document the shipping steps", &[flag.id]),
            )
            .expect("save note");
        assert_eq!(status().get(&update), Some(&FeedReviewStatus::Reviewed { note_id: Some(saved.page.id) }));

        let reopened = Store::open(&t.dir).expect("reopen store");
        assert_eq!(reopened.feed_review_statuses(&ids).expect("read persisted outcome"), status());
        drop(reopened);

        let again = s.flag_update_for_notebook(update, "You").expect("queue again");
        s.close_flag(again.id, FlagOutcome::Dismissed { note: "Already documented".into() }, GARDENER).expect("dismiss review");
        assert_eq!(status().get(&update), Some(&FeedReviewStatus::Dismissed));
        s.revert_change(saved.change.id, "You").expect("revert note");
        assert_eq!(status().get(&update), Some(&FeedReviewStatus::Queued), "undo reopens the earlier review");
    }

    #[test]
    fn flags_are_checked_listed_and_closed_once() {
        let t = temp_store("flags");
        let s = &t.store;
        assert!(s.flag_knowledge(missing("no"), "Codex").is_err(), "a too-short note is refused");
        let leaked = NewFlag { suggestion: Some("use ghp_0123456789abcdefghijklmnopqrstuvwxyzAB".into()), ..missing("token for CI") };
        assert!(s.flag_knowledge(leaked, "Codex").is_err(), "a secret in the suggestion is refused");
        let bad_page = NewFlag { page_id: Some(999), ..missing("page 999 is wrong") };
        assert!(matches!(s.flag_knowledge(bad_page, "Codex"), Err(Error::NotFound(_))));

        let flag = s.flag_knowledge(missing("  How to run the site build  "), "Codex").expect("flag saves");
        assert_eq!(flag.note, "How to run the site build");
        assert_eq!(flag.status, FlagStatus::Open);
        assert_eq!(s.open_flag_count().expect("count"), 1);

        let closed = s.close_flag(flag.id, FlagOutcome::Dismissed { note: "Already in README".into() }, "You").expect("closes");
        assert_eq!(closed.status, FlagStatus::Dismissed);
        assert_eq!(closed.resolution.as_deref(), Some("Already in README"));
        assert!(s.close_flag(flag.id, FlagOutcome::Dismissed { note: String::new() }, "You").is_err(), "closing twice is refused");
        assert_eq!(s.open_flag_count().expect("count"), 0);
        assert_eq!(s.flags(Some(FlagStatus::Open), 10).expect("list").len(), 0);
        assert_eq!(s.flags(None, 10).expect("list").len(), 1);
    }

    #[test]
    fn flag_resolutions_reject_secrets_and_very_long_notes() {
        let t = temp_store("flag-resolution-guards");
        let s = &t.store;
        let flag = s.flag_knowledge(missing("How to run the site build"), "Codex").expect("flag saves");
        let leaked = FlagOutcome::Dismissed { note: "rotate sk-abcdefghijklmnopqrstuvwxyz123456 first".into() };
        let refused = s.close_flag(flag.id, leaked, "You").expect_err("a secret is refused");
        assert!(refused.to_string().contains("remove the secret before saving"), "{refused}");
        let long = FlagOutcome::Dismissed { note: "a".repeat(FLAG_RESOLUTION_MAX_CHARS + 1) };
        let refused = s.close_flag(flag.id, long, "You").expect_err("a long note is refused");
        assert!(refused.to_string().contains("keep the resolution under 2000 characters"), "{refused}");
        assert_eq!(s.flag(flag.id).expect("read").expect("exists").status, FlagStatus::Open);
        s.close_flag(flag.id, FlagOutcome::Dismissed { note: "Already in README".into() }, "You").expect("closes");
    }

    #[test]
    fn curate_logs_the_change_and_resolves_its_flags_atomically() {
        let t = temp_store("curate");
        let s = &t.store;
        let flag = s.flag_knowledge(missing("Nothing on running the site build"), "Codex").expect("flag");
        let made = s
            .curate(
                Curation::Create { draft: draft("Run the site build", "Run `pnpm --dir site build`."), project_id: None },
                GARDENER,
                &cites("Codex couldn't find how to build the site", &[flag.id]),
            )
            .expect("curates");
        assert_eq!(made.change.action, ChangeAction::Created);
        assert_eq!(made.page.agent, GARDENER);
        let flag = s.flag(flag.id).expect("read").expect("exists");
        assert_eq!(flag.status, FlagStatus::Resolved);
        assert_eq!(flag.change_id, Some(made.change.id));

        let other = s.flag_knowledge(missing("Nothing on deploys"), "Codex").expect("flag");
        let before = s.changes(None, None, 50).expect("log").len();
        let refused = s.curate(Curation::Revise { page_id: made.page.id, draft: draft("x", "") }, GARDENER, &cites("bad", &[other.id]));
        assert!(refused.is_err());
        assert_eq!(s.changes(None, None, 50).expect("log").len(), before);
        assert_eq!(s.flag(other.id).expect("read").expect("exists").status, FlagStatus::Open);
    }

    #[test]
    fn reverting_does_not_archive_a_note_someone_edited_after_it_was_saved() {
        let t = temp_store("revert-after-human-edit");
        let s = &t.store;
        let flag = s.flag_knowledge(missing("Missing a release check"), "Codex").expect("flag");
        let saved = s
            .curate(
                Curation::Create { draft: draft("Run the release check", "Run the check."), project_id: None },
                GARDENER,
                &Provenance { flags: vec![flag.id], reason: "The flag has evidence.".into(), updates: vec![] },
            )
            .expect("save the note");
        let edited = s
            .revise_page(saved.page.id, draft("Run the release check", "Run the check after building."), crate::HUMAN_AUTHOR)
            .expect("edit the note");
        assert!(s.revert_change(saved.change.id, crate::HUMAN_AUTHOR).is_err());
        assert_eq!(s.page(edited.id).expect("load current note"), Some(edited));
    }

    #[test]
    fn reverts_restore_the_old_text_in_order_and_reopen_flags() {
        let t = temp_store("revert");
        let s = &t.store;
        let page = s.create_page(draft("Release steps", "Run release.sh."), "Codex", None, crate::OnSimilar::Refuse).expect("page");
        let flag = s.flag_knowledge(NewFlag { page_id: Some(page.id), ..missing("release.sh moved to scripts/") }, "Codex").expect("flag");
        let project = s.project_named("Alpha", None).expect("project");
        let update = s
            .post(
                project.id,
                crate::NewUpdate { agent: "Codex".into(), body: "Done: moved docs to AGENTS.md.".into(), ..Default::default() },
            )
            .expect("post")
            .id;
        let first = s
            .curate(
                Curation::Revise { page_id: page.id, draft: draft("Release steps", "Run scripts/release.sh.") },
                GARDENER,
                &cites("The script moved", &[flag.id]),
            )
            .expect("revise");
        assert_eq!(first.change.before.as_ref().map(|b| b.body.as_str()), Some("Run release.sh."));
        let second = s
            .curate(
                Curation::Archive { page_id: page.id },
                GARDENER,
                &Provenance { reason: "Superseded by AGENTS.md".into(), flags: vec![], updates: vec![update] },
            )
            .expect("archive");

        let early = s.revert_change(first.change.id, "You");
        assert!(matches!(early, Err(Error::Invalid(_))), "an older change can't jump the queue");

        let undo = s.revert_change(second.change.id, "You").expect("unarchive");
        assert_eq!(undo.change.action, ChangeAction::Restored);
        assert!(!undo.page.is_archived());

        let undo = s.revert_change(first.change.id, "You").expect("restore text");
        assert_eq!(undo.page.body, "Run release.sh.");
        assert_eq!(s.flag(flag.id).expect("read").expect("exists").status, FlagStatus::Open, "its flag is open again");
        assert!(s.change(first.change.id).expect("read").expect("exists").is_reverted());
        assert!(s.revert_change(first.change.id, "You").is_err(), "a change reverts once");
        assert!(!undo.change.is_revertible(), "an undo isn't offered for revert");
        assert_eq!(undo.change.undoes, Some(first.change.id));
    }

    #[test]
    fn the_gardener_cites_a_source_and_only_adds_to_hand_written_pages() {
        let t = temp_store("guard");
        let s = &t.store;
        let mine =
            s.create_page(draft("Deploy checklist", "1. Run checks."), crate::HUMAN_AUTHOR, None, crate::OnSimilar::Refuse).expect("page");
        assert!(mine.human_edited);
        let flag = s.flag_knowledge(NewFlag { page_id: Some(mine.id), ..missing("Missing the signing step") }, "Codex").expect("flag");

        let unsourced = s.curate(
            Curation::Create { draft: draft("Something new", "Body."), project_id: None },
            GARDENER,
            &Provenance { reason: "Seemed useful".into(), ..Provenance::default() },
        );
        assert!(unsourced.is_err(), "no flag or update, no edit");

        let rewrite = s.curate(
            Curation::Revise { page_id: mine.id, draft: draft("Deploy checklist", "1. Sign.") },
            GARDENER,
            &cites("Add signing", &[flag.id]),
        );
        assert!(rewrite.is_err(), "a hand-written page isn't rewritten");
        let archive = s.curate(Curation::Archive { page_id: mine.id }, GARDENER, &cites("Old", &[flag.id]));
        assert!(archive.is_err(), "a hand-written page isn't archived");

        let added = s
            .curate(
                Curation::Revise { page_id: mine.id, draft: draft("Deploy checklist", "1. Run checks.\n2. Sign the build.") },
                GARDENER,
                &cites("Add signing", &[flag.id]),
            )
            .expect("appending is allowed");
        assert!(added.page.human_edited, "the page stays marked as hand-written");

        s.curate(Curation::Archive { page_id: mine.id }, crate::HUMAN_AUTHOR, &Provenance::default()).expect("person archives");
    }

    #[test]
    fn a_follow_up_edit_may_cite_the_flag_its_page_already_resolved() {
        let t = temp_store("follow-up");
        let s = &t.store;
        let flag = s.flag_knowledge(missing("Nothing on appcast signing"), "Codex").expect("flag");
        let made = s
            .curate(
                Curation::Create { draft: draft("How the appcast is signed", "Signed with an EdDSA key. Extra tip."), project_id: None },
                GARDENER,
                &cites("From the person", &[flag.id]),
            )
            .expect("creates");
        let trimmed = s
            .curate(
                Curation::Revise { page_id: made.page.id, draft: draft("How the appcast is signed", "Signed with an EdDSA key.") },
                GARDENER,
                &cites("Trim the unsupported tip", &[flag.id]),
            )
            .expect("a closed flag still counts as the source");
        assert_eq!(trimmed.page.body, "Signed with an EdDSA key.");
        assert_eq!(
            s.flag(flag.id).expect("read").expect("exists").change_id,
            Some(made.change.id),
            "the flag keeps the change that resolved it"
        );
        let ghost = s.curate(
            Curation::Revise { page_id: made.page.id, draft: draft("How the appcast is signed", "x y z") },
            GARDENER,
            &cites("Made up", &[999]),
        );
        assert!(matches!(ghost, Err(Error::NotFound(_))), "a flag that doesn't exist isn't a source");
    }

    #[test]
    fn flag_text_is_trimmed_and_validated_once_for_every_caller() {
        let (note, suggestion) =
            normalize_flag_text("  Missing the site build step  ", Some("  Add it under Development.  ")).expect("valid flag text");
        assert_eq!(note, "Missing the site build step");
        assert_eq!(suggestion.as_deref(), Some("Add it under Development."));

        let short = normalize_flag_text("no", None).expect_err("short notes are refused");
        assert!(short.to_string().contains("4–2000"), "{short}");

        let secret = normalize_flag_text("Use ghp_abcdefghijklmnopqrstuvwxyz0123456789", None).expect_err("secrets are refused");
        assert!(secret.to_string().contains("API key or token"), "{secret}");

        let blank = normalize_flag_text("A valid note", Some("   ")).expect("blank suggestions are dropped");
        assert!(blank.1.is_none());
    }

    #[test]
    fn flag_text_rejects_terminal_control_characters() {
        let dir = std::env::temp_dir().join(format!("feeder-flag-control-{}-{}", std::process::id(), fastrand::u32(..)));
        let store = Store::open(&dir).unwrap();
        let escape = "\u{1b}[31mred";
        assert!(store.flag_knowledge(missing(&format!("missing {escape}")), "Codex").is_err());
        assert!(
            store.flag_knowledge(NewFlag { suggestion: Some(format!("suggest {escape}")), ..missing("missing rule") }, "Codex").is_err()
        );
        let flag = store.flag_knowledge(missing("missing rule."), "Codex").unwrap();
        assert!(store.close_flag(flag.id, FlagOutcome::Dismissed { note: format!("note {escape}") }, "Codex").is_err());
        assert!(store.close_flag(flag.id, FlagOutcome::Dismissed { note: "fine".into() }, &format!("Codex{escape}")).is_err());
        store.close_flag(flag.id, FlagOutcome::Dismissed { note: "fine".into() }, "Codex").unwrap();
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn flag_kinds_parse_from_their_names_and_synonyms() {
        for kind in FlagKind::ALL {
            assert_eq!(kind.as_str().parse::<FlagKind>().expect("round-trips"), kind);
        }
        assert_eq!("Stale".parse::<FlagKind>().expect("synonym"), FlagKind::Outdated);
        assert!("bogus".parse::<FlagKind>().is_err());
    }

    #[test]
    fn flag_knowledge_with_source_links_update_and_rejects_missing_update() {
        let t = temp_store("flag-source-update");
        let s = &t.store;
        let p = s.project_named("Alpha", None).unwrap();
        let u = s
            .post(p.id, crate::NewUpdate { agent: "Codex".into(), body: "Done: fixed SQLite lock.".into(), ..Default::default() })
            .unwrap();
        let flagged = s
            .flag_knowledge_with_source(
                NewFlag {
                    kind: FlagKind::Missing,
                    page_id: None,
                    project_id: Some(p.id),
                    note: "Record the busy_timeout rule.".into(),
                    suggestion: Some("Always set PRAGMA busy_timeout = 5000.".into()),
                },
                "Codex",
                Some(u.id),
            )
            .unwrap();
        assert_eq!(flagged.source_update_id, Some(u.id));
        assert_eq!(flagged.project_id, Some(p.id));

        let missing_update = s.flag_knowledge_with_source(
            NewFlag { kind: FlagKind::Missing, page_id: None, project_id: Some(p.id), note: "Missing update".into(), suggestion: None },
            "Codex",
            Some(999_999),
        );
        assert!(matches!(missing_update, Err(Error::NotFound(_))));
    }
}
