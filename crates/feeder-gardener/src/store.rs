use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};

use feeder_core::gardener::{Backend, CuratorRuns, Run, RunStatus, Scope, SessionMode};
use feeder_core::{Error, Result, Store, ago, now_ms};

use crate::chat;
use crate::{ChatOpening, ChatSummary, StoredEvent};

const SUMMARY_CHARS: usize = 600;

pub trait GardenerStoreExt {
    fn gardener_run(&self, id: i64) -> Result<Option<Run>>;
    fn gardener_runs(&self, limit: usize) -> Result<Vec<Run>>;
    fn running_gardener(&self) -> Result<Option<Run>>;
    fn active_gardener_run(&self, id: i64) -> Result<Run>;
    fn start_gardener_run(&self, backend: Backend) -> Result<i64>;
    fn start_scoped_gardener_run(&self, backend: Backend, scope: Scope) -> Result<i64>;
    fn start_curator_run(&self, backend: Backend, scope: Scope, mode: SessionMode) -> Result<i64>;
    fn claim_curator_run(&self, backend: Backend, scope: Scope, mode: SessionMode, opening: Option<ChatOpening<'_>>) -> Result<i64>;
    fn finish_gardener_run(&self, id: i64, summary: Option<&str>, error: Option<&str>) -> Result<()>;
    fn curator_chats(&self, limit: usize) -> Result<Vec<ChatSummary>>;
    fn curator_chat_events(&self, run_id: i64) -> Result<Vec<StoredEvent>>;
    fn delete_curator_chat(&self, run_id: i64) -> Result<()>;
    fn is_curator_chat_run(&self, run_id: i64) -> Result<bool>;
    fn dismiss_gardener_flag(&self, run_id: i64, id: i64, reason: &str) -> Result<feeder_core::Flag>;
    fn curator_dismissed_flag_ids(&self, run_id: i64) -> Result<Vec<i64>>;
}

const RUN_COLS: &str = "id, backend, status, started_at, finished_at, summary, edits, error, project_id, read_only";

fn run_row(r: &Row<'_>) -> rusqlite::Result<Run> {
    let status: String = r.get(2)?;
    Ok(Run {
        id: r.get(0)?,
        backend: r.get(1)?,
        status: RunStatus::parse(&status),
        started_at: r.get(3)?,
        finished_at: r.get(4)?,
        summary: r.get(5)?,
        edits: r.get(6)?,
        error: r.get(7)?,
        scope: r.get::<_, Option<i64>>(8)?.map_or(Scope::Notebook, Scope::Project),
        mode: if r.get(9)? { SessionMode::Ask } else { SessionMode::Review },
    })
}

pub struct GardenerStore<'a> {
    store: &'a Store,
}

impl<'a> GardenerStore<'a> {
    pub fn new(store: &'a Store) -> Result<Self> {
        migrate(store)?;
        Ok(Self { store })
    }
}

impl CuratorRuns for GardenerStore<'_> {
    fn run(&self, id: i64) -> Result<Option<Run>> {
        self.store.gardener_run(id)
    }

    fn active_run(&self, id: i64) -> Result<Run> {
        self.store.active_gardener_run(id)
    }

    fn bump_edits(&self, run_id: i64) -> Result<()> {
        self.store.connection().execute("UPDATE gardener_runs SET edits = edits + 1 WHERE id = ?1", [run_id])?;
        Ok(())
    }

    fn is_chat(&self, run_id: i64) -> Result<bool> {
        self.store.is_curator_chat_run(run_id)
    }

    fn chat_roots(&self, run_id: i64) -> Result<Vec<i64>> {
        let mut stmt = self.store.connection().prepare("SELECT run_id FROM curator_chats WHERE archived_under = ?1")?;
        let mut roots = vec![run_id];
        roots.extend(stmt.query_map([run_id], |row| row.get(0))?.collect::<rusqlite::Result<Vec<i64>>>()?);
        Ok(roots)
    }
}

pub fn migrate(store: &Store) -> Result<()> {
    if store.curator_ready() {
        return Ok(());
    }
    let tx = Transaction::new_unchecked(store.connection(), TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS gardener_runs (
            id INTEGER PRIMARY KEY,
            backend TEXT NOT NULL,
            status TEXT NOT NULL,
            started_at INTEGER NOT NULL,
            finished_at INTEGER,
            summary TEXT,
            edits INTEGER NOT NULL DEFAULT 0,
            error TEXT,
            owner_pid INTEGER,
            project_id INTEGER,
            read_only INTEGER NOT NULL DEFAULT 0
        );",
    )?;
    add_missing_columns(&tx)?;
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS notebook_changes_by_run
            ON notebook_changes(gardener_run_id) WHERE gardener_run_id IS NOT NULL;
         CREATE INDEX IF NOT EXISTS knowledge_flags_by_update
            ON knowledge_flags(source_update_id, (status = 'open') DESC, id DESC) WHERE source_update_id IS NOT NULL;
         CREATE INDEX IF NOT EXISTS curator_proposals_by_status ON curator_proposals(status, id DESC);
         CREATE INDEX IF NOT EXISTS gardener_runs_by_status ON gardener_runs(status, id DESC);
         CREATE TABLE IF NOT EXISTS curator_flag_dismissals (
            run_id INTEGER NOT NULL REFERENCES gardener_runs(id),
            flag_id INTEGER NOT NULL REFERENCES knowledge_flags(id),
            reason TEXT NOT NULL,
            dismissed_at INTEGER NOT NULL,
            PRIMARY KEY (run_id, flag_id)
         );",
    )?;
    chat::migrate(&tx)?;
    tx.commit()?;
    store.mark_curator_ready();
    Ok(())
}

const COLUMN_UPGRADES: &[(&str, &str, &str)] = &[
    ("gardener_runs", "owner_pid", "INTEGER"),
    ("gardener_runs", "project_id", "INTEGER"),
    ("gardener_runs", "read_only", "INTEGER NOT NULL DEFAULT 0"),
    ("notebook_changes", "gardener_run_id", "INTEGER"),
    ("notebook_changes", "source_flags", "TEXT"),
    ("notebook_changes", "after_state", "TEXT"),
    ("knowledge_flags", "source_update_id", "INTEGER REFERENCES updates(id) ON DELETE SET NULL"),
];

fn add_missing_columns(conn: &Connection) -> Result<()> {
    for (table, column, definition) in COLUMN_UPGRADES {
        feeder_core::ensure_column(conn, table, column, definition)?;
    }
    Ok(())
}

impl GardenerStoreExt for Store {
    fn gardener_run(&self, id: i64) -> Result<Option<Run>> {
        migrate(self)?;
        Ok(self.connection().query_row(&format!("SELECT {RUN_COLS} FROM gardener_runs WHERE id = ?1"), params![id], run_row).optional()?)
    }

    fn gardener_runs(&self, limit: usize) -> Result<Vec<Run>> {
        migrate(self)?;
        let limit = i64::try_from(limit.max(1)).unwrap_or(i64::MAX);
        let mut stmt = self.connection().prepare(&format!("SELECT {RUN_COLS} FROM gardener_runs ORDER BY id DESC LIMIT ?1"))?;
        let rows = stmt.query_map(params![limit], run_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn running_gardener(&self) -> Result<Option<Run>> {
        migrate(self)?;
        let mut stmt = self
            .connection()
            .prepare(&format!("SELECT {RUN_COLS}, owner_pid FROM gardener_runs WHERE status = 'running' ORDER BY id DESC"))?;
        let rows = stmt.query_map([], |r| Ok((run_row(r)?, r.get::<_, Option<i64>>(10)?)))?;
        for row in rows {
            let (run, owner) = row?;
            if owner.is_some_and(feeder_core::process::is_alive) {
                return Ok(Some(run));
            }
        }
        Ok(None)
    }

    fn active_gardener_run(&self, id: i64) -> Result<Run> {
        migrate(self)?;
        self.running_gardener()?.filter(|run| run.id == id).ok_or_else(|| Error::Invalid("this Curator session has ended".into()))
    }

    fn start_gardener_run(&self, backend: Backend) -> Result<i64> {
        migrate(self)?;
        self.start_scoped_gardener_run(backend, Scope::Notebook)
    }

    fn start_scoped_gardener_run(&self, backend: Backend, scope: Scope) -> Result<i64> {
        migrate(self)?;
        self.start_curator_run(backend, scope, SessionMode::Review)
    }

    fn start_curator_run(&self, backend: Backend, scope: Scope, mode: SessionMode) -> Result<i64> {
        migrate(self)?;
        self.claim_curator_run(backend, scope, mode, None)
    }

    fn claim_curator_run(&self, backend: Backend, scope: Scope, mode: SessionMode, opening: Option<ChatOpening<'_>>) -> Result<i64> {
        migrate(self)?;
        let tx = Transaction::new_unchecked(self.connection(), TransactionBehavior::Immediate)?;
        if let Some(running) = self.running_gardener()? {
            return Err(Error::Invalid(format!("a Curator session is already running (started {})", ago(running.started_at, now_ms()))));
        }
        if let Some(ChatOpening::Continue { from, .. }) = opening {
            let previous = self.gardener_run(from)?.ok_or_else(|| Error::NotFound(format!("no saved Curator chat {from}")))?;
            if previous.scope != scope || previous.mode != mode {
                return Err(Error::Invalid("continue the Curator chat with its original scope and mode".into()));
            }
        }
        if let Scope::Project(id) = scope
            && self.project(id)?.is_none()
        {
            return Err(Error::NotFound(format!("no project {id}")));
        }
        tx.execute(
            "UPDATE gardener_runs SET status = 'failed', finished_at = ?1, error = 'Session interrupted'
             WHERE status = 'running'",
            [now_ms()],
        )?;
        tx.execute(
            "INSERT INTO gardener_runs (backend, status, started_at, owner_pid, project_id, read_only)
             VALUES (?1, 'running', ?2, ?3, ?4, ?5)",
            params![backend.as_str(), now_ms(), std::process::id(), scope.project_id(), mode == SessionMode::Ask],
        )?;
        let id = tx.last_insert_rowid();
        if let Some(opening) = opening {
            chat::create(&tx, id, opening)?;
        }
        tx.commit()?;
        Ok(id)
    }

    fn finish_gardener_run(&self, id: i64, summary: Option<&str>, error: Option<&str>) -> Result<()> {
        migrate(self)?;
        let status = if error.is_some() { RunStatus::Failed } else { RunStatus::Done };
        let summary = summary.map(str::trim).filter(|s| !s.is_empty()).map(|s| chat::private_text(s, SUMMARY_CHARS));
        let error = error.map(|s| chat::private_text(s, SUMMARY_CHARS));
        self.connection().execute(
            "UPDATE gardener_runs
             SET status = ?1, finished_at = ?2, summary = ?3, error = ?4
             WHERE id = ?5 AND status = 'running'",
            params![status.as_str(), now_ms(), summary, error, id],
        )?;
        Ok(())
    }

    fn curator_chats(&self, limit: usize) -> Result<Vec<ChatSummary>> {
        migrate(self)?;
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut stmt = self.connection().prepare(
            "SELECT r.id, r.started_at, r.read_only, r.project_id, c.title,
                    r.edits + COALESCE((
                        SELECT SUM(pr.edits) FROM curator_chats past
                        JOIN gardener_runs pr ON pr.id = past.run_id
                        WHERE past.archived_under = c.run_id
                    ), 0),
                    c.truncated OR EXISTS (
                        SELECT 1 FROM curator_chats past WHERE past.archived_under = c.run_id AND past.truncated
                    )
             FROM curator_chats c JOIN gardener_runs r ON r.id = c.run_id
             WHERE c.archived_under IS NULL
             ORDER BY r.id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit], |row| {
            Ok(ChatSummary {
                run_id: row.get(0)?,
                started_at: row.get(1)?,
                mode: if row.get(2)? { SessionMode::Ask } else { SessionMode::Review },
                scope: row.get::<_, Option<i64>>(3)?.map_or(Scope::Notebook, Scope::Project),
                title: row.get(4)?,
                edits: row.get(5)?,
                truncated: row.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn curator_chat_events(&self, run_id: i64) -> Result<Vec<StoredEvent>> {
        migrate(self)?;
        let mut stmt = self.connection().prepare(
            "SELECT e.payload FROM curator_chats current
             JOIN curator_chats segment ON segment.run_id = current.run_id OR segment.archived_under = current.run_id
             LEFT JOIN curator_chat_events e ON e.run_id = segment.run_id
             WHERE current.run_id = ?1 AND current.archived_under IS NULL
             ORDER BY segment.run_id, e.position",
        )?;
        let mut rows = stmt.query([run_id])?;
        let Some(mut row) = rows.next()? else { return Err(Error::NotFound(format!("no saved Curator chat {run_id}"))) };
        let mut events = Vec::new();
        loop {
            if let Some(payload) = row.get::<_, Option<String>>(0)? {
                let entry = serde_json::from_str(&payload).map_err(|_| Error::Invalid("couldn't read a saved Curator event".into()))?;
                match entry {
                    chat::TranscriptRow::Batch(batch) => events.extend(batch),
                    chat::TranscriptRow::Single(event) => events.push(event),
                }
            }
            let Some(next) = rows.next()? else { break };
            row = next;
        }
        Ok(events)
    }

    fn delete_curator_chat(&self, run_id: i64) -> Result<()> {
        migrate(self)?;
        let tx = Transaction::new_unchecked(self.connection(), TransactionBehavior::Immediate)?;
        if self.running_gardener()?.is_some_and(|run| run.id == run_id) {
            return Err(Error::Invalid("end the active Curator session before deleting its chat".into()));
        }
        let cleared = tx.execute(
            "UPDATE gardener_runs SET summary = NULL, error = NULL
             WHERE id = ?1 OR id IN (SELECT run_id FROM curator_chats WHERE archived_under = ?1)",
            [run_id],
        )?;
        if cleared == 0 {
            return Err(Error::NotFound(format!("no Curator run {run_id}")));
        }
        tx.execute("DELETE FROM curator_chats WHERE run_id = ?1 AND archived_under IS NULL", [run_id])?;
        tx.commit()?;
        Ok(())
    }

    fn is_curator_chat_run(&self, run_id: i64) -> Result<bool> {
        migrate(self)?;
        Ok(self.connection().query_row("SELECT EXISTS(SELECT 1 FROM curator_chats WHERE run_id = ?1)", [run_id], |r| r.get(0))?)
    }

    fn curator_dismissed_flag_ids(&self, run_id: i64) -> Result<Vec<i64>> {
        migrate(self)?;
        let mut statement = self.connection().prepare("SELECT flag_id FROM curator_flag_dismissals WHERE run_id = ?1 ORDER BY rowid")?;
        Ok(statement.query_map([run_id], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    fn dismiss_gardener_flag(&self, run_id: i64, id: i64, reason: &str) -> Result<feeder_core::Flag> {
        migrate(self)?;
        let tx = Transaction::new_unchecked(self.connection(), TransactionBehavior::Immediate)?;
        let run = curator_run_with_budget(self, run_id)?;
        gardener_flag(self, run.scope, id)?;
        let reason = reason.trim();
        if reason.is_empty() || reason.chars().count() > feeder_core::REASON_MAX_CHARS || feeder_core::secret_in(reason).is_some() {
            return Err(Error::Invalid(format!("give a reason of 1–{} characters without secrets", feeder_core::REASON_MAX_CHARS)));
        }
        let flag = self.close_flag(id, feeder_core::FlagOutcome::Dismissed { note: reason.to_string() }, feeder_core::GARDENER)?;
        tx.execute(
            "INSERT INTO curator_flag_dismissals (run_id, flag_id, reason, dismissed_at) VALUES (?1, ?2, ?3, ?4)",
            params![run_id, id, reason, now_ms()],
        )?;
        tx.execute("UPDATE gardener_runs SET edits = edits + 1 WHERE id = ?1", [run_id])?;
        tx.commit()?;
        Ok(flag)
    }
}

fn curator_run_with_budget(store: &Store, run_id: i64) -> Result<Run> {
    let run = store.active_gardener_run(run_id)?;
    if run.mode == SessionMode::Ask {
        return Err(Error::Invalid("this Curator session is read-only".into()));
    }
    if usize::try_from(run.edits).unwrap_or(usize::MAX) >= feeder_core::gardener::MAX_EDITS_PER_RUN {
        return Err(Error::Invalid(format!(
            "this session has made its {} changes; leave the rest for the next session",
            feeder_core::gardener::MAX_EDITS_PER_RUN
        )));
    }
    Ok(run)
}

fn flag_project(store: &Store, flag: &feeder_core::Flag) -> Result<Option<i64>> {
    match (flag.project_id, flag.page_id) {
        (None, Some(id)) => Ok(store.page(id)?.and_then(|p| p.project_id)),
        (project, _) => Ok(project),
    }
}

fn gardener_flag(store: &Store, scope: Scope, id: i64) -> Result<feeder_core::Flag> {
    let missing = || Error::NotFound(format!("no flag {id} in this session"));
    let flag = store.flag(id)?.ok_or_else(missing)?;
    if !scope.includes(flag_project(store, &flag)?) {
        return Err(missing());
    }
    if let Some(page_id) = flag.page_id
        && let Some(project_id) = store.page(page_id)?.and_then(|p| p.project_id)
        && !scope.includes(Some(project_id))
    {
        return Err(missing());
    }
    Ok(flag)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use feeder_core::gardener::{Backend, Event, RunStatus, Scope, SessionMode, StoredEvent, ToolCall};
    use feeder_core::{Error, Store};
    use rusqlite::params;

    use super::*;
    use crate::ChatOpening;
    use crate::chat::{Recorder, continuation_prompt};

    struct TempStore {
        store: Store,
        dir: PathBuf,
    }

    impl Drop for TempStore {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn temp_store(tag: &str) -> TempStore {
        let dir = std::env::temp_dir().join(format!("feeder-gardener-test-{tag}-{}-{}", std::process::id(), fastrand::u32(..)));
        let store = Store::open(&dir).expect("store opens");
        migrate(&store).expect("Curator tables");
        TempStore { store, dir }
    }

    fn writer_store(dir: &Path) -> Store {
        let store = Store::open(dir).expect("writer connection");
        migrate(&store).expect("Curator tables");
        store
    }

    #[test]
    fn one_session_runs_at_a_time_and_logs_its_end() {
        let t = temp_store("runs");
        let s = &t.store;
        let id = s.start_gardener_run(Backend::ClaudeCode).expect("starts");
        assert!(s.start_gardener_run(Backend::Codex).is_err(), "a second session waits for the first");
        assert_eq!(s.running_gardener().expect("reads").map(|r| r.id), Some(id));

        s.finish_gardener_run(id, Some("  Nothing needed changing.  "), None).expect("finishes");
        let run = s.gardener_run(id).expect("reads").expect("exists");
        assert_eq!(run.status, RunStatus::Done);
        assert_eq!(run.summary.as_deref(), Some("Nothing needed changing."));
        assert_eq!(run.edits, 0);
        assert!(s.running_gardener().expect("reads").is_none());

        s.connection()
            .execute("UPDATE gardener_runs SET status = 'running', owner_pid = ?1 WHERE id = ?2", params![i32::MAX, id])
            .expect("fakes a dead owner");
        assert!(s.running_gardener().expect("reads").is_none(), "a dead owner's run isn't running");

        let failed = s.start_gardener_run(Backend::Codex).expect("starts again");
        s.finish_gardener_run(failed, None, Some("not signed in")).expect("finishes");
        assert_eq!(s.gardener_runs(5).expect("lists")[0].status, RunStatus::Failed);
    }

    #[test]
    fn simultaneous_starts_on_separate_connections_have_one_winner() {
        let t = temp_store("concurrent-start");
        let a = Store::open(&t.dir).expect("open app connection");
        let b = Store::open(&t.dir).expect("open CLI connection");
        let start = std::sync::Barrier::new(2);
        let results = std::thread::scope(|threads| {
            let start = &start;
            let a = threads.spawn(move || {
                start.wait();
                a.start_gardener_run(Backend::ClaudeCode)
            });
            let b = threads.spawn(move || {
                start.wait();
                b.start_gardener_run(Backend::Codex)
            });
            [a.join().expect("app attempt returns"), b.join().expect("CLI attempt returns")]
        });
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert!(results.iter().any(|result| matches!(result, Err(Error::Invalid(_)))));
        assert_eq!(t.store.gardener_runs(10).expect("read run log").len(), 1);
    }

    #[test]
    fn backends_parse_from_their_cli_names() {
        for b in Backend::ALL {
            assert_eq!(b.as_str().parse::<Backend>().expect("round-trips"), b);
        }
        assert!("gemini".parse::<Backend>().is_err());
    }

    #[test]
    fn run_status_strings_round_trip() {
        for status in [RunStatus::Running, RunStatus::Done, RunStatus::Failed] {
            assert_eq!(RunStatus::parse(status.as_str()), status);
        }
    }

    #[test]
    fn a_saved_chat_continues_as_one_thread_with_its_history() {
        let t = temp_store("chat-continue");
        let s = &t.store;
        let first = s
            .claim_curator_run(Backend::OpenCode, Scope::Notebook, SessionMode::Ask, Some(ChatOpening::Message("How do we ship?")))
            .expect("start chat");
        let mut recorder = Recorder::new(writer_store(&t.dir), first).expect("recorder");
        for event in [Event::Text("Run the release script.".into()), Event::TurnFinished] {
            recorder.record(StoredEvent::Event(event)).expect("save event");
        }
        recorder.finish(None, None).expect("finish chat");
        drop(recorder);

        let earlier = s.curator_chat_events(first).expect("replay");
        let prompt = continuation_prompt(&earlier, "And the appcast?");
        assert!(prompt.contains("Person: How do we ship?"));
        assert!(prompt.contains("Curator: Run the release script."));
        assert!(prompt.ends_with("And the appcast?"));

        let follow_up = Some(ChatOpening::Continue { from: first, message: "And the appcast?" });
        let project = s.project_named("Other project", None).expect("create project");
        assert!(matches!(
            s.claim_curator_run(Backend::OpenCode, Scope::Project(project.id), SessionMode::Ask, follow_up),
            Err(Error::Invalid(_))
        ));
        assert!(matches!(s.claim_curator_run(Backend::OpenCode, Scope::Notebook, SessionMode::Review, follow_up), Err(Error::Invalid(_))));
        assert_eq!(s.curator_chat_events(first).expect("original chat is intact"), earlier);
        let next = s.claim_curator_run(Backend::OpenCode, Scope::Notebook, SessionMode::Ask, follow_up).expect("continue chat");
        let list = s.curator_chats(10).expect("list chats");
        assert_eq!(list.iter().map(|c| c.run_id).collect::<Vec<_>>(), vec![next], "one thread, not two");
        assert_eq!(list[0].title, "How do we ship?");
        let events = s.curator_chat_events(next).expect("carried transcript");
        assert_eq!(events.first(), Some(&StoredEvent::You("How do we ship?".into())));
        assert_eq!(events.last(), Some(&StoredEvent::You("And the appcast?".into())));
        assert!(s.curator_chat_events(first).is_err(), "the old row moved to the new run");
    }

    #[test]
    fn conversations_reopen_in_order_with_their_original_scope_and_title() {
        let t = temp_store("chat-replay");
        let s = &t.store;
        let project = s.project_named("Demo", None).expect("create project");
        let id = s
            .claim_curator_run(Backend::Codex, Scope::Project(project.id), SessionMode::Ask, Some(ChatOpening::Message("How do we ship?")))
            .expect("start chat");
        let mut recorder = Recorder::new(writer_store(&t.dir), id).expect("recorder");
        let call = ToolCall { id: "read-1".into(), name: "read_page".into(), input: serde_json::json!({ "id": 42 }) };
        let read = Event::ToolFinished { id: call.id.clone(), output: "Use the checklist.".into(), failed: false };
        for event in [
            Event::Started,
            Event::ToolStarted(call.clone()),
            read.clone(),
            Event::Text("Use the ".into()),
            Event::Text("checklist.".into()),
            Event::TurnFinished,
        ] {
            recorder.record(StoredEvent::Event(event)).expect("save event");
        }
        recorder.record(StoredEvent::You("Where is it?".into())).expect("save follow-up");
        recorder.record(StoredEvent::Event(Event::Text("In the Notebook.".into()))).expect("buffer text");
        recorder.finish(None, None).expect("finish chat");
        drop(recorder);

        let job = ChatOpening::Job { title: "Review Open Flags", prompt: "internal instructions" };
        let second = s.claim_curator_run(Backend::ClaudeCode, Scope::Notebook, SessionMode::Review, Some(job)).expect("start job");
        let reopened = Store::open(&t.dir).expect("reopen store");
        let list = reopened.curator_chats(2).expect("list chats");
        assert_eq!(list.iter().map(|chat| chat.run_id).collect::<Vec<_>>(), vec![second, id]);
        assert_eq!(list[0].title, "Review Open Flags");
        assert_eq!(list[1].title, "How do we ship?");
        assert_eq!(list[1].scope, Scope::Project(project.id));
        assert_eq!(list[1].mode, SessionMode::Ask);
        assert!(reopened.curator_chats(0).expect("zero limit").is_empty());
        assert!(reopened.curator_chat_events(second).expect("empty job transcript").is_empty());
        assert_eq!(
            reopened.curator_chat_events(id).expect("replay"),
            [
                StoredEvent::You("How do we ship?".into()),
                StoredEvent::Event(Event::Started),
                StoredEvent::Event(Event::ToolStarted(call)),
                StoredEvent::Event(read),
                StoredEvent::Event(Event::Text("Use the checklist.".into())),
                StoredEvent::Event(Event::TurnFinished),
                StoredEvent::You("Where is it?".into()),
                StoredEvent::Event(Event::Text("In the Notebook.".into())),
                StoredEvent::Event(Event::Ended),
            ]
        );
    }

    #[test]
    fn long_streamed_replies_coalesce_thousands_of_deltas_without_truncating() {
        let t = temp_store("chat-coalesce");
        let s = &t.store;
        let id = s
            .claim_curator_run(Backend::ClaudeCode, Scope::Notebook, SessionMode::Ask, Some(ChatOpening::Message("Explain")))
            .expect("start chat");
        let mut recorder = Recorder::new(writer_store(&t.dir), id).expect("recorder");
        for _ in 0..2_500 {
            recorder.record(StoredEvent::Event(Event::Text("ab ".into()))).expect("buffer delta");
        }
        recorder.record(StoredEvent::Event(Event::TurnFinished)).expect("flush");
        recorder.finish(None, None).expect("finish");
        let events = s.curator_chat_events(id).expect("replay");
        assert_eq!(events.len(), 4);
        assert_eq!(events[1], StoredEvent::Event(Event::Text("ab ".repeat(2_500))));
    }

    #[test]
    fn chat_redacts_openings_nested_tool_output_errors_and_split_streams_before_saving() {
        let t = temp_store("chat-redaction");
        let s = &t.store;
        let token = "ghp_0123456789abcdef0123";
        let opening = format!("What is [{token}]?");
        let id = s
            .claim_curator_run(Backend::ClaudeCode, Scope::Notebook, SessionMode::Review, Some(ChatOpening::Message(&opening)))
            .expect("start chat");
        let mut recorder = Recorder::new(writer_store(&t.dir), id).expect("recorder");
        let call = ToolCall { id: "tool".into(), name: "read_page".into(), input: serde_json::json!({ "nested": [opening] }) };
        for event in [
            Event::ToolStarted(call),
            Event::ToolFinished { id: "tool".into(), output: format!("token={token}."), failed: false },
            Event::Text("Try ghp_0123".into()),
            Event::Text("456789abcdef0123.".into()),
            Event::Thinking("Try ghp_0123".into()),
            Event::Thinking("456789abcdef0123.".into()),
            Event::Failed(format!("couldn't use ({token})")),
        ] {
            recorder.record(StoredEvent::Event(event)).expect("record");
        }
        recorder.finish(Some(token), Some(token)).expect("finish");
        assert_eq!(s.curator_chats(1).expect("list")[0].title, "[redacted]");
        let transcript = serde_json::to_string(&s.curator_chat_events(id).expect("read transcript")).expect("encode");
        assert_eq!(transcript.matches("[redacted]").count(), 6);
        assert!(!transcript.contains("ghp_0123"));
        assert!(!transcript.contains("456789abcdef0123"));
        let run = s.gardener_run(id).expect("read run").expect("exists");
        assert_eq!(run.summary.as_deref(), Some("[redacted]"));
        assert_eq!(run.error.as_deref(), Some("[redacted]"));
    }

    #[test]
    fn capped_chats_keep_committed_history_and_the_end_event() {
        let t = temp_store("chat-cap");
        let s = &t.store;
        let id = s
            .claim_curator_run(Backend::Codex, Scope::Notebook, SessionMode::Ask, Some(ChatOpening::Message("Question")))
            .expect("start chat");
        let mut recorder = Recorder::new(writer_store(&t.dir), id).expect("recorder");
        let large = "a".repeat(30 * 1024);
        for _ in 0..32 {
            recorder.record(StoredEvent::Event(Event::Failed(large.clone()))).expect("append up to the limit");
        }
        recorder.finish(None, None).expect("end");
        let replay = s.curator_chat_events(id).expect("replay");
        assert_eq!(replay.first(), Some(&StoredEvent::You("Question".into())));
        assert_eq!(replay.last(), Some(&StoredEvent::Event(Event::Ended)));
        assert!(replay.len() < 34);
        assert!(serde_json::to_vec(&replay).expect("encode").len() <= 512 * 1024);
        assert!(s.curator_chats(1).expect("list")[0].truncated);
    }

    #[test]
    fn continuing_a_capped_chat_preserves_history_and_saves_new_turns() {
        let t = temp_store("chat-continue-capped");
        let s = &t.store;
        let first = s
            .claim_curator_run(Backend::Codex, Scope::Notebook, SessionMode::Ask, Some(ChatOpening::Message("Original question")))
            .expect("start chat");
        let mut recorder = Recorder::new(writer_store(&t.dir), first).expect("recorder");
        recorder.record(StoredEvent::Event(Event::Text("Original reply".into()))).expect("save reply");
        let large = "a".repeat(30 * 1024);
        for _ in 0..18 {
            recorder.record(StoredEvent::Event(Event::Thinking(large.clone()))).expect("fill history");
            recorder.record(StoredEvent::Event(Event::TurnFinished)).expect("flush thinking");
        }
        recorder.finish(None, None).expect("finish capped run");
        assert!(s.curator_chats(1).expect("list chats")[0].truncated);
        let mut expected = s.curator_chat_events(first).expect("read original history");
        let mut previous = first;

        for (question, reply) in [("First follow-up", "First answer"), ("Second follow-up", "Second answer")] {
            let run_id = s
                .claim_curator_run(
                    Backend::Codex,
                    Scope::Notebook,
                    SessionMode::Ask,
                    Some(ChatOpening::Continue { from: previous, message: question }),
                )
                .expect("continue chat");
            let mut recorder = Recorder::new(writer_store(&t.dir), run_id).expect("recorder");
            recorder.record(StoredEvent::Event(Event::Text(reply.into()))).expect("save follow-up reply");
            recorder.record(StoredEvent::Event(Event::TurnFinished)).expect("finish follow-up turn");
            recorder.finish(None, None).expect("finish continued run");
            let new_events = [
                StoredEvent::You(question.into()),
                StoredEvent::Event(Event::Text(reply.into())),
                StoredEvent::Event(Event::TurnFinished),
                StoredEvent::Event(Event::Ended),
            ];
            let reopened = Store::open(&t.dir).expect("reopen database");
            let replay = reopened.curator_chat_events(run_id).expect("replay continued chat");
            assert!(replay.starts_with(&expected), "all earlier events remain intact");
            assert_eq!(&replay[expected.len()..], &new_events);
            expected.extend(new_events);
            assert!(matches!(reopened.curator_chat_events(previous), Err(Error::NotFound(_))));
            let chats = reopened.curator_chats(10).expect("list chats");
            assert_eq!(chats.len(), 1);
            assert_eq!(chats[0].run_id, run_id);
            assert!(chats[0].truncated);
            previous = run_id;
        }

        s.delete_curator_chat(previous).expect("delete thread");
        let remaining_events: i64 =
            s.connection().query_row("SELECT COUNT(*) FROM curator_chat_events", [], |row| row.get(0)).expect("count remaining events");
        assert_eq!(remaining_events, 0);
    }

    #[test]
    fn continuing_a_chat_starts_its_segment_with_a_fresh_storage_budget() {
        let t = temp_store("chat-continue-small");
        let s = &t.store;
        let first = s
            .claim_curator_run(Backend::Codex, Scope::Notebook, SessionMode::Ask, Some(ChatOpening::Message("Original question")))
            .expect("start chat");
        let mut recorder = Recorder::new(writer_store(&t.dir), first).expect("recorder");
        recorder.record(StoredEvent::Event(Event::Text("Original reply".into()))).expect("save reply");
        recorder.record(StoredEvent::Event(Event::TurnFinished)).expect("finish original turn");
        recorder.finish(None, None).expect("finish original run");
        let history = s.curator_chat_events(first).expect("read original history");

        let run_id = s
            .claim_curator_run(
                Backend::Codex,
                Scope::Notebook,
                SessionMode::Ask,
                Some(ChatOpening::Continue { from: first, message: "Follow-up" }),
            )
            .expect("continue chat");
        let (count, truncated): (i64, bool) = s
            .connection()
            .query_row("SELECT event_count, truncated FROM curator_chats WHERE run_id = ?1", [run_id], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("read segment counters");
        assert_eq!(count, 1, "the continued segment counts only its own question");
        assert!(!truncated, "the continued segment starts uncapped");

        let mut recorder = Recorder::new(writer_store(&t.dir), run_id).expect("recorder");
        recorder.record(StoredEvent::Event(Event::Text("Answer".into()))).expect("save follow-up reply");
        recorder.record(StoredEvent::Event(Event::TurnFinished)).expect("finish follow-up turn");
        recorder.finish(None, None).expect("finish continued run");
        let replay = s.curator_chat_events(run_id).expect("replay continued chat");
        assert!(replay.starts_with(&history), "all earlier events remain intact");
        assert_eq!(
            &replay[history.len()..],
            &[
                StoredEvent::You("Follow-up".into()),
                StoredEvent::Event(Event::Text("Answer".into())),
                StoredEvent::Event(Event::TurnFinished),
                StoredEvent::Event(Event::Ended),
            ]
        );
    }

    #[test]
    fn deleting_history_preserves_note_edits_and_accepts_legacy_runs() {
        use feeder_core::{Curation, FlagKind, FlagStatus, Kind, NewFlag, PageDraft, Provenance};

        let t = temp_store("chat-delete");
        let s = &t.store;
        let runs = GardenerStore::new(s).expect("Curator store");
        let legacy = s.start_gardener_run(Backend::ClaudeCode).expect("start legacy run");
        s.finish_gardener_run(legacy, Some("Old answer"), None).expect("finish legacy run");
        let id = s
            .claim_curator_run(Backend::Codex, Scope::Notebook, SessionMode::Review, Some(ChatOpening::Message("Save the rule")))
            .expect("start chat");
        let flag = s
            .flag_knowledge(
                NewFlag { kind: FlagKind::Missing, page_id: None, project_id: None, note: "Missing rollout rule".into(), suggestion: None },
                "Codex",
            )
            .expect("create a flag");
        let edit = s
            .curate_gardener_run(
                &runs,
                id,
                Curation::Create {
                    draft: PageDraft {
                        kind: Kind::Note,
                        topic: None,
                        title: "Rollout rule".into(),
                        tags: vec![],
                        body: "Run the checklist first.".into(),
                    },
                    project_id: None,
                },
                &Provenance { flags: vec![flag.id], updates: vec![], reason: "Record the missing rule.".into() },
            )
            .expect("save a note");
        assert!(matches!(s.delete_curator_chat(id), Err(Error::Invalid(_))));
        s.finish_gardener_run(id, Some("Saved the note"), None).expect("finish current run");
        s.delete_curator_chat(id).expect("delete transcript");
        s.delete_curator_chat(legacy).expect("clear legacy summary");
        assert!(s.curator_chats(10).expect("list").is_empty());
        assert!(matches!(s.curator_chat_events(id), Err(Error::NotFound(_))));
        assert_eq!(s.gardener_run(id).expect("read run").expect("run remains").edits, 1);
        assert!(s.gardener_run(legacy).expect("read legacy run").expect("legacy remains").summary.is_none());
        assert_eq!(s.gardener_run_changes(id).expect("edit remains")[0].id, edit.change.id);
        assert!(s.page(edit.page.id).expect("page remains readable").is_some());
        assert_eq!(s.flag(flag.id).expect("read flag").expect("flag remains").status, FlagStatus::Resolved);
    }
}
