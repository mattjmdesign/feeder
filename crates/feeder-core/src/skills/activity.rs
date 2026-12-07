use std::collections::HashMap;

use rusqlite::{Connection, Row, params};

use crate::{Result, Store, now_ms};

const KEEP_EVENTS: i64 = 2_000;
const READ_FOLLOWS_WITHIN_MS: i64 = 15 * 60 * 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SkillEventKind {
    Connect,
    Search,
    Overview,
    Package,
    Suggest,
    Read,
    ReadFile,
    Listing,
}

impl SkillEventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Connect => "connect",
            Self::Search => "search",
            Self::Overview => "overview",
            Self::Package => "package",
            Self::Suggest => "suggest",
            Self::Read => "read",
            Self::ReadFile => "read_file",
            Self::Listing => "listing",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::Connect, Self::Search, Self::Overview, Self::Package, Self::Suggest, Self::Read, Self::ReadFile, Self::Listing]
            .into_iter()
            .find(|kind| kind.as_str() == text)
    }

    pub fn finds_skills(self) -> bool {
        matches!(self, Self::Search | Self::Suggest)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewSkillEvent {
    pub client: Option<String>,
    pub kind: SkillEventKind,
    pub query: Option<String>,
    pub skill: Option<String>,
    pub detail: Option<String>,
    pub results: Vec<String>,
    pub left_out: usize,
    pub micros: u64,
}

impl NewSkillEvent {
    pub fn new(client: Option<&str>, kind: SkillEventKind) -> Self {
        Self {
            client: client.map(str::to_string),
            kind,
            query: None,
            skill: None,
            detail: None,
            results: Vec::new(),
            left_out: 0,
            micros: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillEvent {
    pub id: i64,
    pub at: i64,
    pub client: Option<String>,
    pub kind: SkillEventKind,
    pub query: Option<String>,
    pub skill: Option<String>,
    pub detail: Option<String>,
    pub results: Vec<String>,
    pub left_out: usize,
    pub micros: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SkillHost {
    pub client: String,
    pub loads_own: Option<String>,
    pub left_out: usize,
    pub connections: usize,
    pub last_seen: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SkillActivitySummary {
    pub searches: usize,
    pub found: usize,
    pub led_to_read: usize,
    pub reads: usize,
    pub median_micros: Option<u64>,
    pub hosts: Vec<SkillHost>,
    pub read_after: HashMap<i64, Vec<String>>,
}

impl SkillActivitySummary {
    pub fn from_events(events: &[SkillEvent]) -> Self {
        let mut oldest_first: Vec<&SkillEvent> = events.iter().collect();
        oldest_first.sort_by_key(|event| (event.at, event.id));
        let mut summary = Self::default();
        let mut timings: Vec<u64> = Vec::new();
        let mut hosts: HashMap<String, SkillHost> = HashMap::new();
        for (index, event) in oldest_first.iter().enumerate() {
            let client = event.client.clone().unwrap_or_else(|| "Unknown".to_string());
            let host = hosts.entry(client.clone()).or_insert_with(|| SkillHost { client: client.clone(), ..SkillHost::default() });
            host.last_seen = host.last_seen.max(event.at);
            match event.kind {
                SkillEventKind::Connect => {
                    host.connections += 1;
                    host.loads_own.clone_from(&event.detail);
                    host.left_out = event.left_out;
                }
                SkillEventKind::Read | SkillEventKind::ReadFile => summary.reads += usize::from(event.kind == SkillEventKind::Read),
                kind if kind.finds_skills() => {
                    summary.searches += 1;
                    timings.push(event.micros);
                    if !event.results.is_empty() {
                        summary.found += 1;
                    }
                    let read = reads_following(&oldest_first[index + 1..], event);
                    if !read.is_empty() {
                        summary.led_to_read += 1;
                        summary.read_after.insert(event.id, read);
                    }
                }
                _ => timings.push(event.micros),
            }
        }
        timings.sort_unstable();
        summary.median_micros = timings.get(timings.len() / 2).copied();
        let mut hosts: Vec<SkillHost> = hosts.into_values().collect();
        hosts.sort_by_key(|host| std::cmp::Reverse(host.last_seen));
        summary.hosts = hosts;
        summary
    }
}

fn reads_following(later: &[&SkillEvent], search: &SkillEvent) -> Vec<String> {
    let mut read = Vec::new();
    for event in later {
        if event.at - search.at > READ_FOLLOWS_WITHIN_MS {
            break;
        }
        if event.client != search.client {
            continue;
        }
        if event.kind.finds_skills() {
            break;
        }
        if event.kind == SkillEventKind::Read
            && let Some(skill) = &event.skill
            && search.results.contains(skill)
            && !read.contains(skill)
        {
            read.push(skill.clone());
        }
    }
    read
}

pub(crate) fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS skill_events (
            id INTEGER PRIMARY KEY,
            at INTEGER NOT NULL,
            client TEXT,
            kind TEXT NOT NULL,
            query TEXT,
            skill TEXT,
            detail TEXT,
            results TEXT NOT NULL DEFAULT '[]',
            left_out INTEGER NOT NULL DEFAULT 0,
            micros INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS skill_events_by_time ON skill_events(at);",
    )?;
    Ok(())
}

fn event_row(row: &Row<'_>) -> rusqlite::Result<Option<SkillEvent>> {
    let kind: String = row.get(3)?;
    let Some(kind) = SkillEventKind::parse(&kind) else { return Ok(None) };
    let results: String = row.get(7)?;
    Ok(Some(SkillEvent {
        id: row.get(0)?,
        at: row.get(1)?,
        client: row.get(2)?,
        kind,
        query: row.get(4)?,
        skill: row.get(5)?,
        detail: row.get(6)?,
        results: serde_json::from_str(&results).unwrap_or_default(),
        left_out: usize::try_from(row.get::<_, i64>(8)?).unwrap_or(0),
        micros: u64::try_from(row.get::<_, i64>(9)?).unwrap_or(0),
    }))
}

impl Store {
    pub fn record_skill_event(&self, event: &NewSkillEvent) -> Result<()> {
        let results = serde_json::to_string(&event.results).unwrap_or_else(|_| "[]".to_string());
        let conn = self.connection();
        conn.execute(
            "INSERT INTO skill_events (at, client, kind, query, skill, detail, results, left_out, micros)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                now_ms(),
                event.client,
                event.kind.as_str(),
                event.query,
                event.skill,
                event.detail,
                results,
                i64::try_from(event.left_out).unwrap_or(i64::MAX),
                i64::try_from(event.micros).unwrap_or(i64::MAX),
            ],
        )?;
        conn.execute("DELETE FROM skill_events WHERE id <= (SELECT MAX(id) FROM skill_events) - ?1", [KEEP_EVENTS])?;
        Ok(())
    }

    pub fn skill_events(&self, limit: usize) -> Result<Vec<SkillEvent>> {
        let conn = self.connection();
        let mut stmt = conn.prepare(
            "SELECT id, at, client, kind, query, skill, detail, results, left_out, micros
             FROM skill_events ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([i64::try_from(limit).unwrap_or(i64::MAX)], event_row)?;
        let mut events = Vec::new();
        for row in rows {
            if let Some(event) = row? {
                events.push(event);
            }
        }
        Ok(events)
    }

    pub fn clear_skill_events(&self) -> Result<()> {
        self.connection().execute("DELETE FROM skill_events", [])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(id: i64, at: i64, client: &str, kind: SkillEventKind, skill: Option<&str>, results: &[&str]) -> SkillEvent {
        SkillEvent {
            id,
            at,
            client: Some(client.to_string()),
            kind,
            query: None,
            skill: skill.map(str::to_string),
            detail: None,
            results: results.iter().map(|name| (*name).to_string()).collect(),
            left_out: 0,
            micros: u64::try_from(id).unwrap() * 100,
        }
    }

    #[test]
    fn a_search_counts_as_useful_only_when_the_same_host_reads_one_of_its_results() {
        let events = vec![
            event(1, 0, "codex", SkillEventKind::Search, None, &["animate", "gestures"]),
            event(2, 10, "claude-code", SkillEventKind::Read, Some("animate"), &[]),
            event(3, 20, "codex", SkillEventKind::Read, Some("gestures"), &[]),
            event(4, 30, "codex", SkillEventKind::Search, None, &[]),
            event(5, 40, "codex", SkillEventKind::Suggest, None, &["pdf"]),
            event(6, 40 + READ_FOLLOWS_WITHIN_MS + 1, "codex", SkillEventKind::Read, Some("pdf"), &[]),
        ];
        let summary = SkillActivitySummary::from_events(&events);
        assert_eq!((summary.searches, summary.found, summary.led_to_read, summary.reads), (3, 2, 1, 3));
        assert_eq!(summary.read_after.get(&1), Some(&vec!["gestures".to_string()]));
        assert!(!summary.read_after.contains_key(&5), "a read long after the search doesn't count");
    }

    #[test]
    fn hosts_report_what_their_latest_connection_left_out() {
        let mut first = event(1, 0, "codex", SkillEventKind::Connect, None, &[]);
        first.detail = Some("Codex".into());
        first.left_out = 5;
        let mut second = first.clone();
        second.id = 2;
        second.at = 50;
        second.left_out = 7;
        let summary = SkillActivitySummary::from_events(&[second, first]);
        assert_eq!(summary.hosts.len(), 1);
        assert_eq!(summary.hosts[0].connections, 2);
        assert_eq!(summary.hosts[0].left_out, 7);
        assert_eq!(summary.hosts[0].loads_own.as_deref(), Some("Codex"));
    }

    #[test]
    fn events_round_trip_newest_first_and_clear() {
        let dir = std::env::temp_dir().join(format!("feeder-skill-events-{}-{}", std::process::id(), fastrand::u32(..)));
        let store = Store::open(&dir).unwrap();
        let mut search = NewSkillEvent::new(Some("codex"), SkillEventKind::Search);
        search.query = Some("drawer animation".into());
        search.results = vec!["animate".into()];
        search.micros = 420;
        store.record_skill_event(&search).unwrap();
        let mut read = NewSkillEvent::new(Some("codex"), SkillEventKind::Read);
        read.skill = Some("animate".into());
        store.record_skill_event(&read).unwrap();
        let events = store.skill_events(10).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].kind, SkillEventKind::Read);
        assert_eq!(events[1].results, vec!["animate".to_string()]);
        assert_eq!(events[1].micros, 420);
        store.clear_skill_events().unwrap();
        assert!(store.skill_events(10).unwrap().is_empty());
        drop(store);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
