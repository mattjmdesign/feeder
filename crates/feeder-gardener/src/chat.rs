use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::Deserialize;

use feeder_core::gardener::{ChatOpening, Event, StoredEvent, ToolCall, clip};
use feeder_core::{Error, Result, Store, secret_in};

use crate::GardenerStoreExt;

const TITLE_CHARS: usize = 100;
const TEXT_BYTES: usize = 32 * 1024;
const CHAT_BYTES: i64 = 512 * 1024;
const CHAT_EVENTS: i64 = 2_048;
const END_RESERVE_BYTES: i64 = 64;
const REDACTED: &str = "[redacted]";
const OMITTED: &str = "[message exceeds saved history limit]";

const RECAP_CHARS: usize = 12_000;

pub fn continuation_prompt(earlier: &[StoredEvent], message: &str) -> String {
    let mut turns: Vec<String> = Vec::new();
    let mut reply = String::new();
    let flush = |reply: &mut String, turns: &mut Vec<String>| {
        let text = reply.trim();
        if !text.is_empty() {
            turns.push(format!("Curator: {text}"));
        }
        reply.clear();
    };
    for entry in earlier {
        match entry {
            StoredEvent::You(text) => {
                flush(&mut reply, &mut turns);
                turns.push(format!("Person: {}", text.trim()));
            }
            StoredEvent::Event(Event::ToolStarted(call)) => {
                flush(&mut reply, &mut turns);
                let detail = call
                    .text_arg("title")
                    .or_else(|| call.text_arg("query"))
                    .map(|s| format!(" ({})", clip(s, 60)))
                    .or_else(|| call.int_arg("id").map(|id| format!(" (#{id})")))
                    .unwrap_or_default();
                turns.push(format!("Curator used {}{detail}", call.name));
            }
            StoredEvent::Event(Event::Text(piece)) => reply.push_str(piece),
            StoredEvent::Event(Event::TurnFinished) => flush(&mut reply, &mut turns),
            StoredEvent::Event(_) => {}
        }
    }
    flush(&mut reply, &mut turns);
    let mut recap = turns.join("\n\n");
    if recap.chars().count() > RECAP_CHARS {
        let skip = recap.chars().count() - RECAP_CHARS;
        recap = format!("…{}", recap.chars().skip(skip).collect::<String>());
    }
    if recap.is_empty() {
        return message.to_string();
    }
    format!(
        "This continues an earlier Curator chat with the same person. The conversation so far:\n\n{recap}\n\nTheir new message:\n{message}"
    )
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum TranscriptRow {
    Batch(Vec<StoredEvent>),
    Single(StoredEvent),
}

pub fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS curator_chats (
            run_id INTEGER PRIMARY KEY REFERENCES gardener_runs(id) ON DELETE CASCADE,
            title TEXT NOT NULL,
            event_count INTEGER NOT NULL DEFAULT 0,
            payload_bytes INTEGER NOT NULL DEFAULT 0,
            truncated INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS curator_chat_events (
            run_id INTEGER NOT NULL REFERENCES curator_chats(run_id) ON DELETE CASCADE,
            position INTEGER NOT NULL,
            payload TEXT NOT NULL,
            PRIMARY KEY (run_id, position)
        ) WITHOUT ROWID;",
    )?;
    feeder_core::ensure_column(conn, "curator_chats", "archived_under", "INTEGER REFERENCES curator_chats(run_id) ON DELETE CASCADE")?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS curator_chats_archives ON curator_chats(archived_under) WHERE archived_under IS NOT NULL",
        [],
    )?;
    Ok(())
}

pub(crate) fn create(conn: &Connection, run_id: i64, opening: ChatOpening<'_>) -> Result<()> {
    if let ChatOpening::Continue { from, message } = opening {
        return carry_over(conn, from, run_id, message);
    }
    let title = match opening {
        ChatOpening::Message(text) => text,
        ChatOpening::Job { title, .. } => title,
        ChatOpening::Continue { .. } => unreachable!("handled above"),
    };
    let title = if title.trim().is_empty() {
        "Curator chat".to_string()
    } else {
        private_text(title, TITLE_CHARS).split_whitespace().collect::<Vec<_>>().join(" ")
    };
    conn.execute("INSERT INTO curator_chats (run_id, title) VALUES (?1, ?2)", params![run_id, title])?;
    if let ChatOpening::Message(text) = opening {
        append(conn, run_id, &[StoredEvent::You(bounded_private_text(text.to_string()))])?;
    }
    Ok(())
}

fn carry_over(conn: &Connection, from: i64, run_id: i64, message: &str) -> Result<()> {
    let moved = conn.execute(
        "INSERT INTO curator_chats (run_id, title)
         SELECT ?2, title FROM curator_chats WHERE run_id = ?1 AND archived_under IS NULL",
        params![from, run_id],
    )?;
    if moved == 0 {
        return Err(Error::NotFound(format!("no saved Curator chat {from}")));
    }
    conn.execute("UPDATE curator_chats SET archived_under = ?2 WHERE run_id = ?1 OR archived_under = ?1", params![from, run_id])?;
    append(conn, run_id, &[StoredEvent::You(bounded_private_text(message.to_string()))])?;
    Ok(())
}

pub(crate) fn append(conn: &Connection, run_id: i64, events: &[StoredEvent]) -> Result<bool> {
    let ended = matches!(events, [StoredEvent::Event(Event::Ended)]);
    let payload = serde_json::to_string(events).map_err(|_| Error::Invalid("couldn't encode a Curator event".into()))?;
    let payload_bytes = i64::try_from(payload.len()).map_err(|_| Error::Invalid("Curator event is too large".into()))?;
    let event_count = i64::try_from(events.len()).map_err(|_| Error::Invalid("too many Curator events".into()))?;
    let byte_limit = if ended { CHAT_BYTES } else { CHAT_BYTES - END_RESERVE_BYTES };
    let event_limit = if ended { CHAT_EVENTS } else { CHAT_EVENTS - 1 };
    let position: Option<i64> = conn
        .query_row(
            "UPDATE curator_chats
             SET event_count = event_count + ?6, payload_bytes = payload_bytes + ?2
             WHERE run_id = ?1 AND archived_under IS NULL
               AND event_count + ?6 <= ?3 AND payload_bytes + ?2 <= ?4 AND (truncated = 0 OR ?5)
             RETURNING event_count",
            params![run_id, payload_bytes, event_limit, byte_limit, ended, event_count],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(position) = position {
        conn.execute(
            "INSERT INTO curator_chat_events (run_id, position, payload) VALUES (?1, ?2, ?3)",
            params![run_id, position, payload],
        )?;
    } else {
        conn.execute("UPDATE curator_chats SET truncated = 1 WHERE run_id = ?1 AND archived_under IS NULL", [run_id])?;
    }
    Ok(position.is_some())
}

pub struct Recorder {
    store: Store,
    run_id: i64,
    pending: Option<PendingText>,
    capped: bool,
    pub(super) warned: bool,
}

enum PendingText {
    Reply(Deltas),
    Thinking(Deltas),
}

impl Recorder {
    pub fn new(store: Store, run_id: i64) -> Result<Self> {
        crate::migrate(&store)?;
        Ok(Self { store, run_id, pending: None, capped: false, warned: false })
    }

    pub fn warned(&self) -> bool {
        self.warned
    }

    pub fn mark_warned(&mut self) {
        self.warned = true;
    }

    pub fn record(&mut self, event: StoredEvent) -> Result<()> {
        let event = match (&mut self.pending, event) {
            (Some(PendingText::Reply(text)), StoredEvent::Event(Event::Text(delta)))
            | (Some(PendingText::Thinking(text)), StoredEvent::Event(Event::Thinking(delta))) => {
                text.push(delta);
                return Ok(());
            }
            (_, event) => event,
        };
        self.flush_text()?;
        match event {
            StoredEvent::Event(Event::Text(text)) => self.pending = Some(PendingText::Reply(Deltas::new(text))),
            StoredEvent::Event(Event::Thinking(text)) => self.pending = Some(PendingText::Thinking(Deltas::new(text))),
            event => self.save(&[sanitized_event(event)])?,
        }
        Ok(())
    }

    fn flush_text(&mut self) -> Result<()> {
        let events = match self.pending.take() {
            Some(PendingText::Reply(text)) => text.finish(Event::Text),
            Some(PendingText::Thinking(text)) => text.finish(Event::Thinking),
            None => return Ok(()),
        };
        self.save(&events)
    }

    fn save(&mut self, events: &[StoredEvent]) -> Result<()> {
        if self.capped {
            return Ok(());
        }
        let tx = Transaction::new_unchecked(self.store.connection(), TransactionBehavior::Immediate)?;
        let saved = append(&tx, self.run_id, events)?;
        tx.commit()?;
        self.capped |= !saved;
        Ok(())
    }

    pub fn finish(&mut self, summary: Option<&str>, error: Option<&str>) -> Result<()> {
        let text = self.flush_text();
        let tx = Transaction::new_unchecked(self.store.connection(), TransactionBehavior::Immediate)?;
        let ended = append(&tx, self.run_id, &[StoredEvent::Event(Event::Ended)]);
        if ended.is_err() {
            drop(tx);
            self.store.finish_gardener_run(self.run_id, summary, error)?;
            return text.and(ended.map(|_| ()));
        }
        self.store.finish_gardener_run(self.run_id, summary, error)?;
        tx.commit()?;
        text
    }
}

#[derive(Default)]
struct Deltas {
    parts: Vec<String>,
    bytes: usize,
    omitted: bool,
}

impl Deltas {
    fn new(delta: String) -> Self {
        let mut deltas = Self::default();
        deltas.push(delta);
        deltas
    }

    fn push(&mut self, delta: String) {
        if self.omitted {
            return;
        }
        if self.bytes + delta.len() > TEXT_BYTES {
            self.omitted = true;
            self.parts.clear();
            return;
        }
        self.bytes += delta.len();
        self.parts.push(delta);
    }

    fn finish(self, event: fn(String) -> Event) -> Vec<StoredEvent> {
        if self.omitted {
            return vec![StoredEvent::Event(event(OMITTED.into()))];
        }
        let joined = self.parts.concat();
        if sensitive(&joined) {
            return vec![StoredEvent::Event(event(REDACTED.into()))];
        }
        vec![StoredEvent::Event(event(joined))]
    }
}

fn sensitive(text: &str) -> bool {
    secret_in(text).is_some()
}

pub(crate) fn private_text(text: &str, chars: usize) -> String {
    if sensitive(text) { REDACTED.into() } else { clip(text, chars) }
}

pub(crate) fn bounded_private_text(text: String) -> String {
    if text.len() > TEXT_BYTES {
        OMITTED.into()
    } else if sensitive(&text) {
        REDACTED.into()
    } else {
        text
    }
}

pub(crate) fn sanitized_event(event: StoredEvent) -> StoredEvent {
    let event = match event {
        StoredEvent::You(text) => return StoredEvent::You(bounded_private_text(text)),
        StoredEvent::Event(event) => match event {
            Event::Text(text) => Event::Text(bounded_private_text(text)),
            Event::Thinking(text) => Event::Thinking(bounded_private_text(text)),
            Event::Notice(text) => Event::Notice(bounded_private_text(text)),
            Event::Failed(text) => Event::Failed(bounded_private_text(text)),
            Event::ToolStarted(ToolCall { id, name, input }) => {
                let encoded = input.to_string();
                let input = if encoded.len() > TEXT_BYTES {
                    OMITTED.into()
                } else if sensitive(&encoded) {
                    REDACTED.into()
                } else {
                    input
                };
                Event::ToolStarted(ToolCall { id: bounded_private_text(id), name: bounded_private_text(name), input })
            }
            Event::ToolFinished { id, output, failed } => {
                Event::ToolFinished { id: bounded_private_text(id), output: bounded_private_text(output), failed }
            }
            event => event,
        },
    };
    StoredEvent::Event(event)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use feeder_core::gardener::{Backend, RunStatus, Scope, SessionMode};
    use serde_json::json;

    use super::*;
    use crate::{ChatOpening, GardenerStoreExt};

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
        let dir = std::env::temp_dir().join(format!("feeder-gardener-chat-{tag}-{}-{}", std::process::id(), fastrand::u32(..)));
        let store = Store::open(&dir).expect("store opens");
        crate::migrate(&store).expect("Curator tables");
        TempStore { store, dir }
    }

    fn writer_store(dir: &Path) -> Store {
        let store = Store::open(dir).expect("writer connection");
        crate::migrate(&store).expect("Curator tables");
        store
    }

    fn chat(store: &Store, dir: &Path, opening: &str) -> (i64, Recorder) {
        let run_id = store
            .claim_curator_run(Backend::ClaudeCode, Scope::Notebook, SessionMode::Ask, Some(ChatOpening::Message(opening)))
            .expect("start chat");
        let recorder = Recorder::new(writer_store(dir), run_id).expect("recorder");
        (run_id, recorder)
    }

    #[test]
    fn streamed_deltas_coalesce_until_another_event_flushes_them() {
        let t = temp_store("coalesce");
        let (run_id, mut recorder) = chat(&t.store, &t.dir, "Explain");
        recorder.record(StoredEvent::Event(Event::Text("Run the ".into()))).expect("first delta");
        recorder.record(StoredEvent::Event(Event::Text("release.".into()))).expect("second delta");
        recorder.record(StoredEvent::Event(Event::Thinking("Check first.".into()))).expect("thinking flushes the reply");
        recorder.record(StoredEvent::Event(Event::Text(" Done.".into()))).expect("delta before the turn ends");
        recorder.record(StoredEvent::Event(Event::TurnFinished)).expect("turn ends");
        recorder.finish(None, None).expect("finish chat");
        assert_eq!(
            t.store.curator_chat_events(run_id).expect("replay"),
            [
                StoredEvent::You("Explain".into()),
                StoredEvent::Event(Event::Text("Run the release.".into())),
                StoredEvent::Event(Event::Thinking("Check first.".into())),
                StoredEvent::Event(Event::Text(" Done.".into())),
                StoredEvent::Event(Event::TurnFinished),
                StoredEvent::Event(Event::Ended),
            ]
        );
    }

    #[test]
    fn finishing_a_chat_closes_its_run_even_when_the_transcript_cannot_be_written() {
        let t = temp_store("finish");
        let (run_id, mut recorder) = chat(&t.store, &t.dir, "Explain");
        t.store.connection().execute_batch("DROP TABLE curator_chat_events").expect("drop the transcript table");
        assert!(recorder.finish(None, None).is_err());
        let run = t.store.gardener_run(run_id).expect("read the run").expect("the run exists");
        assert_ne!(run.status, RunStatus::Running);
    }

    #[test]
    fn replies_over_the_stream_limit_become_one_omitted_event_and_drop_the_rest() {
        let t = temp_store("omit");
        let (run_id, mut recorder) = chat(&t.store, &t.dir, "Explain");
        let chunk = "a".repeat(20 * 1024);
        for event in [Event::Text(chunk.clone()), Event::Text(chunk.clone()), Event::Text("tail".into())] {
            recorder.record(StoredEvent::Event(event)).expect("streamed reply");
        }
        recorder.record(StoredEvent::Event(Event::TurnFinished)).expect("turn ends");
        for event in [Event::Thinking(chunk.clone()), Event::Thinking(chunk)] {
            recorder.record(StoredEvent::Event(event)).expect("streamed thinking");
        }
        recorder.record(StoredEvent::Event(Event::TurnFinished)).expect("turn ends");
        recorder.finish(None, None).expect("finish chat");
        assert_eq!(
            t.store.curator_chat_events(run_id).expect("replay"),
            [
                StoredEvent::You("Explain".into()),
                StoredEvent::Event(Event::Text("[message exceeds saved history limit]".into())),
                StoredEvent::Event(Event::TurnFinished),
                StoredEvent::Event(Event::Thinking("[message exceeds saved history limit]".into())),
                StoredEvent::Event(Event::TurnFinished),
                StoredEvent::Event(Event::Ended),
            ]
        );
    }

    #[test]
    fn saved_events_redact_secrets_in_text_notices_calls_and_outputs() {
        let token = "ghp_0123456789abcdef0123";
        let events = [
            StoredEvent::You(format!("token {token}")),
            StoredEvent::Event(Event::Text(format!("seen {token}"))),
            StoredEvent::Event(Event::Notice(format!("never share {token}"))),
            StoredEvent::Event(Event::Failed(format!("couldn't use {token}"))),
            StoredEvent::Event(Event::ToolStarted(ToolCall {
                id: token.into(),
                name: "read_page".into(),
                input: json!({ "pages": [format!("body with {token}")] }),
            })),
            StoredEvent::Event(Event::ToolFinished { id: "call-1".into(), output: format!("result {token}"), failed: true }),
        ]
        .map(sanitized_event);
        assert_eq!(
            events,
            [
                StoredEvent::You("[redacted]".into()),
                StoredEvent::Event(Event::Text("[redacted]".into())),
                StoredEvent::Event(Event::Notice("[redacted]".into())),
                StoredEvent::Event(Event::Failed("[redacted]".into())),
                StoredEvent::Event(Event::ToolStarted(ToolCall {
                    id: "[redacted]".into(),
                    name: "read_page".into(),
                    input: json!("[redacted]")
                })),
                StoredEvent::Event(Event::ToolFinished { id: "call-1".into(), output: "[redacted]".into(), failed: true }),
            ]
        );
    }

    #[test]
    fn saved_text_keeps_exactly_the_size_limit_and_replaces_larger_payloads() {
        let limit = 32 * 1024;
        let kept = "a".repeat(limit);
        assert_eq!(bounded_private_text(kept.clone()), kept);
        assert_eq!(bounded_private_text(format!("{kept}a")), "[message exceeds saved history limit]");
        let oversized_input = json!({ "body": "a".repeat(limit + 1) });
        assert_eq!(
            sanitized_event(StoredEvent::Event(Event::ToolStarted(ToolCall {
                id: "call".into(),
                name: "read_page".into(),
                input: oversized_input
            }))),
            StoredEvent::Event(Event::ToolStarted(ToolCall {
                id: "call".into(),
                name: "read_page".into(),
                input: json!("[message exceeds saved history limit]"),
            }))
        );
        assert_eq!(
            sanitized_event(StoredEvent::Event(Event::ToolFinished { id: "call".into(), output: "b".repeat(limit + 1), failed: false })),
            StoredEvent::Event(Event::ToolFinished {
                id: "call".into(),
                output: "[message exceeds saved history limit]".into(),
                failed: false,
            })
        );
    }
}
