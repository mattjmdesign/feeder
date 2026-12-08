use rusqlite::{OptionalExtension, params};

use crate::{Error, Result, Store, now_ms, reject_control_chars, secret_in};

pub const MAX_RELAY_TITLE_CHARS: usize = 200;
pub const MAX_RELAY_TEXT_CHARS: usize = 20_000;
pub const MAX_RELAY_SOURCE_CHARS: usize = 80;
pub const MAX_PRIORITY_CHARS: usize = 16;
pub const MAX_REPLACE_WINDOW_MS: i64 = 92 * 24 * 60 * 60 * 1000;

const EVENT_COLUMNS: &str = "id, title, notes, location, starts_at, ends_at, all_day, project_id, task_id, url, source, external_id, created_at, updated_at, meeting_url, color";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskStatus {
    Todo,
    Doing,
    Done,
}

impl TaskStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            TaskStatus::Todo => "todo",
            TaskStatus::Doing => "doing",
            TaskStatus::Done => "done",
        }
    }

    pub fn parse(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "todo" | "open" | "not_started" => Ok(TaskStatus::Todo),
            "doing" | "in_progress" | "active" => Ok(TaskStatus::Doing),
            "done" | "complete" | "completed" => Ok(TaskStatus::Done),
            other => Err(Error::Invalid(format!("unknown task status `{other}`: expected todo, doing or done"))),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub id: i64,
    pub title: String,
    pub notes: Option<String>,
    pub project_id: Option<i64>,
    pub status: TaskStatus,
    pub priority: Option<String>,
    pub due_at: Option<i64>,
    pub url: Option<String>,
    pub source: Option<String>,
    pub external_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub completed_at: Option<i64>,
    pub removed_at: Option<i64>,
}

#[derive(Clone, Debug, Default)]
pub struct NewTask {
    pub title: String,
    pub notes: Option<String>,
    pub project_id: Option<i64>,
    pub status: Option<TaskStatus>,
    pub priority: Option<String>,
    pub due_at: Option<i64>,
    pub url: Option<String>,
    pub source: Option<String>,
    pub external_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CalendarEvent {
    pub id: i64,
    pub title: String,
    pub notes: Option<String>,
    pub location: Option<String>,
    pub starts_at: i64,
    pub ends_at: i64,
    pub all_day: bool,
    pub project_id: Option<i64>,
    pub task_id: Option<i64>,
    pub url: Option<String>,
    pub source: Option<String>,
    pub external_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub meeting_url: Option<String>,
    pub color: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct NewCalendarEvent {
    pub title: String,
    pub notes: Option<String>,
    pub location: Option<String>,
    pub starts_at: i64,
    pub ends_at: i64,
    pub all_day: Option<bool>,
    pub project_id: Option<i64>,
    pub task_id: Option<i64>,
    pub url: Option<String>,
    pub source: Option<String>,
    pub external_id: Option<String>,
    pub meeting_url: Option<String>,
    pub color: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventOutcome {
    Created,
    Updated,
    KeptRemoved,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplaceWindow {
    pub from: i64,
    pub to: i64,
}

#[derive(Debug)]
pub struct WindowReplaced {
    pub events: Vec<(CalendarEvent, EventOutcome)>,
    pub pruned: usize,
}

impl Store {
    pub fn add_tasks(&self, tasks: Vec<NewTask>) -> Result<Vec<(Task, EventOutcome)>> {
        self.in_transaction(|store| tasks.into_iter().map(|task| store.upsert_task(task)).collect())
    }

    pub fn add_task(&self, task: NewTask) -> Result<(Task, bool)> {
        let (task, outcome) = self.add_tasks(vec![task])?.pop().expect("one task in, one task out");
        Ok((task, outcome == EventOutcome::Created))
    }

    fn upsert_task(&self, task: NewTask) -> Result<(Task, EventOutcome)> {
        let title = clean_title(&task.title)?;
        let notes = clean_optional_text(task.notes, "notes", MAX_RELAY_TEXT_CHARS)?;
        let priority = clean_priority(task.priority.as_deref())?;
        let url = clean_url(task.url, "url")?;
        let source = clean_source(task.source.as_deref())?;
        let external_id = clean_external_id(task.external_id.as_deref())?;
        if external_id.is_some() && source.is_none() {
            return Err(Error::Invalid("a source is required when external_id is set".into()));
        }
        if let (Some(source), Some(external_id)) = (source.as_deref(), external_id.as_deref())
            && let Some(existing) = self.task_by_external(source, external_id)?
        {
            if existing.removed_at.is_some() {
                return Ok((existing, EventOutcome::KeptRemoved));
            }
            let status = task.status.map_or(existing.status, |requested| keep_local_progress(existing.status, requested));
            let now = now_ms();
            self.conn.execute(
                "UPDATE tasks SET title = ?1, notes = COALESCE(?2, notes), project_id = COALESCE(?3, project_id),
                     status = ?4, priority = COALESCE(?5, priority), due_at = COALESCE(?6, due_at),
                     url = COALESCE(?7, url), updated_at = ?8, completed_at = ?9 WHERE id = ?10",
                params![
                    title,
                    notes,
                    task.project_id,
                    status.as_str(),
                    priority,
                    task.due_at,
                    url,
                    now,
                    completed_at_for(status, existing.completed_at, now),
                    existing.id
                ],
            )?;
            return Ok((self.task(existing.id)?.expect("updated task exists"), EventOutcome::Updated));
        }
        let status = task.status.unwrap_or(TaskStatus::Todo);
        let now = now_ms();
        self.conn.execute(
                "INSERT INTO tasks (title, notes, project_id, status, priority, due_at, url, source, external_id, created_at, updated_at, completed_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10, ?11)",
                params![
                    title,
                    notes,
                    task.project_id,
                    status.as_str(),
                    priority,
                    task.due_at,
                    url,
                    source,
                    external_id,
                    now,
                    completed_at_for(status, None, now)
                ],
            )?;
        let id = self.conn.last_insert_rowid();
        Ok((self.task(id)?.expect("inserted task exists"), EventOutcome::Created))
    }

    pub fn task(&self, id: i64) -> Result<Option<Task>> {
        Ok(self.conn.query_row("SELECT id, title, notes, project_id, status, priority, due_at, url, source, external_id, created_at, updated_at, completed_at, removed_at FROM tasks WHERE id = ?1 AND removed_at IS NULL", params![id], task_row).optional()?)
    }

    fn task_by_external(&self, source: &str, external_id: &str) -> Result<Option<Task>> {
        Ok(self.conn.query_row("SELECT id, title, notes, project_id, status, priority, due_at, url, source, external_id, created_at, updated_at, completed_at, removed_at FROM tasks WHERE source = ?1 COLLATE NOCASE AND external_id = ?2", params![source, external_id], task_row).optional()?)
    }

    pub fn tasks(&self, status: Option<TaskStatus>, project_id: Option<i64>, limit: usize) -> Result<Vec<Task>> {
        let limit = clamp_limit(limit);
        let mut stmt = self.conn.prepare(
            "SELECT id, title, notes, project_id, status, priority, due_at, url, source, external_id, created_at, updated_at, completed_at, removed_at
             FROM tasks
             WHERE removed_at IS NULL AND (?1 IS NULL OR status = ?1) AND (?2 IS NULL OR project_id = ?2)
             ORDER BY (status = 'done') ASC, COALESCE(due_at, 9223372036854775807) ASC, created_at DESC, id DESC
             LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![status.map(TaskStatus::as_str), project_id, limit], task_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_task_status(&self, id: i64, status: TaskStatus) -> Result<Task> {
        let existing = self.task(id)?.ok_or_else(|| Error::NotFound(format!("no task {id}")))?;
        self.conn.execute(
            "UPDATE tasks SET status = ?1, completed_at = ?2, updated_at = ?3 WHERE id = ?4",
            params![status.as_str(), completed_at_for(status, existing.completed_at, now_ms()), now_ms(), id],
        )?;
        self.task(id)?.ok_or_else(|| Error::NotFound(format!("no task {id}")))
    }

    pub fn delete_task(&self, id: i64) -> Result<()> {
        let existing = self.task(id)?.ok_or_else(|| Error::NotFound(format!("no task {id}")))?;
        let changed = if existing.external_id.is_some() || existing.source.is_some() {
            self.conn.execute("UPDATE tasks SET removed_at = ?1, updated_at = ?1 WHERE id = ?2", params![now_ms(), id])?
        } else {
            self.conn.execute("DELETE FROM tasks WHERE id = ?1", params![id])?
        };
        if changed == 0 {
            return Err(Error::NotFound(format!("no task {id}")));
        }
        Ok(())
    }

    pub fn add_calendar_events(&self, events: Vec<NewCalendarEvent>) -> Result<Vec<(CalendarEvent, EventOutcome)>> {
        self.in_transaction(|store| events.into_iter().map(|event| store.upsert_calendar_event(event)).collect())
    }

    pub fn add_calendar_event(&self, event: NewCalendarEvent) -> Result<(CalendarEvent, EventOutcome)> {
        Ok(self.add_calendar_events(vec![event])?.pop().expect("one event in, one event out"))
    }

    pub fn replace_calendar_window(&self, source: &str, window: ReplaceWindow, events: Vec<NewCalendarEvent>) -> Result<WindowReplaced> {
        let source = clean_source(Some(source))?.expect("a present source stays present");
        if window.to <= window.from {
            return Err(Error::Invalid("the replace window must end after it starts".into()));
        }
        if window.to.saturating_sub(window.from) > MAX_REPLACE_WINDOW_MS {
            return Err(Error::Invalid("the replace window is limited to 92 days".into()));
        }
        if events.iter().any(|event| event.external_id.as_deref().is_none_or(|id| id.trim().is_empty())) {
            return Err(Error::Invalid("every event needs an external_id when replacing a window".into()));
        }
        self.in_transaction(|store| {
            let events = events
                .into_iter()
                .map(|event| store.upsert_calendar_event(NewCalendarEvent { source: Some(source.clone()), ..event }))
                .collect::<Result<Vec<_>>>()?;
            let kept: Vec<i64> = events.iter().map(|(event, _)| event.id).collect();
            let kept_json = serde_json::to_string(&kept).expect("ids serialise");
            let pruned = store.conn.execute(
                "DELETE FROM calendar_events
                 WHERE source = ?1 COLLATE NOCASE AND external_id IS NOT NULL
                   AND removed_at IS NULL
                   AND starts_at >= ?2 AND starts_at < ?3
                   AND id NOT IN (SELECT value FROM json_each(?4))",
                params![source, window.from, window.to, kept_json],
            )?;
            Ok(WindowReplaced { events, pruned })
        })
    }

    fn upsert_calendar_event(&self, event: NewCalendarEvent) -> Result<(CalendarEvent, EventOutcome)> {
        let title = clean_title(&event.title)?;
        if event.ends_at <= event.starts_at {
            return Err(Error::Invalid("an event must end after it starts".into()));
        }
        if let Some(task_id) = event.task_id
            && self.task(task_id)?.is_none()
        {
            return Err(Error::NotFound(format!("no task {task_id}")));
        }
        let notes = clean_optional_text(event.notes, "notes", MAX_RELAY_TEXT_CHARS)?;
        let location = clean_optional_text(event.location, "location", 500)?;
        let url = clean_url(event.url, "url")?;
        let meeting_url = clean_url(event.meeting_url, "meeting_url")?;
        let color = event.color.as_deref().and_then(normalise_color);
        let source = clean_source(event.source.as_deref())?;
        let external_id = clean_external_id(event.external_id.as_deref())?;
        if external_id.is_some() && source.is_none() {
            return Err(Error::Invalid("a source is required when external_id is set".into()));
        }
        if let (Some(source), Some(external_id)) = (source.as_deref(), external_id.as_deref())
            && let Some(existing) = self.event_by_external(source, external_id)?
        {
            self.conn.execute(
                "UPDATE calendar_events SET title = ?1, notes = COALESCE(?2, notes), location = COALESCE(?3, location),
                     starts_at = ?4, ends_at = ?5, all_day = COALESCE(?6, all_day), project_id = COALESCE(?7, project_id),
                     task_id = COALESCE(?8, task_id), url = COALESCE(?9, url), updated_at = ?10,
                     meeting_url = COALESCE(?12, meeting_url), color = COALESCE(?13, color) WHERE id = ?11",
                params![
                    title,
                    notes,
                    location,
                    event.starts_at,
                    event.ends_at,
                    event.all_day.map(i64::from),
                    event.project_id,
                    event.task_id,
                    url,
                    now_ms(),
                    existing.id,
                    meeting_url,
                    color
                ],
            )?;
            let outcome = if self.event_removed(existing.id)? { EventOutcome::KeptRemoved } else { EventOutcome::Updated };
            return Ok((self.event_with_removed(existing.id)?.expect("updated event exists"), outcome));
        }
        let now = now_ms();
        self.conn.execute(
            "INSERT INTO calendar_events (title, notes, location, starts_at, ends_at, all_day, project_id, task_id, url, source, external_id, created_at, updated_at, meeting_url, color)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12, ?13, ?14)",
                params![
                    title,
                    notes,
                    location,
                    event.starts_at,
                    event.ends_at,
                    i64::from(event.all_day.unwrap_or(false)),
                    event.project_id,
                    event.task_id,
                    url,
                    source,
                    external_id,
                    now,
                    meeting_url,
                    color
                ],
            )?;
        let id = self.conn.last_insert_rowid();
        Ok((self.calendar_event(id)?.expect("inserted event exists"), EventOutcome::Created))
    }

    pub fn calendar_event(&self, id: i64) -> Result<Option<CalendarEvent>> {
        Ok(self
            .conn
            .query_row(&format!("SELECT {EVENT_COLUMNS} FROM calendar_events WHERE id = ?1 AND removed_at IS NULL"), params![id], event_row)
            .optional()?)
    }

    fn event_with_removed(&self, id: i64) -> Result<Option<CalendarEvent>> {
        Ok(self.conn.query_row(&format!("SELECT {EVENT_COLUMNS} FROM calendar_events WHERE id = ?1"), params![id], event_row).optional()?)
    }

    fn event_removed(&self, id: i64) -> Result<bool> {
        Ok(self.conn.query_row("SELECT removed_at IS NOT NULL FROM calendar_events WHERE id = ?1", params![id], |row| row.get(0))?)
    }

    fn event_by_external(&self, source: &str, external_id: &str) -> Result<Option<CalendarEvent>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {EVENT_COLUMNS} FROM calendar_events WHERE source = ?1 COLLATE NOCASE AND external_id = ?2"),
                params![source, external_id],
                event_row,
            )
            .optional()?)
    }

    pub fn calendar_events(&self, from: i64, to: i64) -> Result<Vec<CalendarEvent>> {
        self.calendar_events_filtered(from, to, None, 500)
    }

    pub fn calendar_events_filtered(&self, from: i64, to: i64, project_id: Option<i64>, limit: usize) -> Result<Vec<CalendarEvent>> {
        let limit = clamp_limit(limit);
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {EVENT_COLUMNS}
             FROM calendar_events
             WHERE starts_at < ?2 AND ends_at > ?1 AND (?3 IS NULL OR project_id = ?3) AND removed_at IS NULL
             ORDER BY starts_at ASC, id ASC
             LIMIT ?4"
        ))?;
        let rows = stmt.query_map(params![from, to, project_id, limit], event_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn move_calendar_event(&self, id: i64, starts_at: i64, ends_at: i64) -> Result<CalendarEvent> {
        if ends_at <= starts_at {
            return Err(Error::Invalid("an event must end after it starts".into()));
        }
        let changed = self.conn.execute(
            "UPDATE calendar_events SET starts_at = ?1, ends_at = ?2, updated_at = ?3 WHERE id = ?4 AND removed_at IS NULL",
            params![starts_at, ends_at, now_ms(), id],
        )?;
        if changed == 0 {
            return Err(Error::NotFound(format!("no calendar event {id}")));
        }
        self.calendar_event(id)?.ok_or_else(|| Error::NotFound(format!("no calendar event {id}")))
    }

    pub fn delete_calendar_event(&self, id: i64) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE calendar_events SET removed_at = ?2, updated_at = ?2 WHERE id = ?1 AND external_id IS NOT NULL AND removed_at IS NULL",
            params![id, now_ms()],
        )? + self.conn.execute("DELETE FROM calendar_events WHERE id = ?1 AND external_id IS NULL", params![id])?;
        if changed == 0 {
            return Err(Error::NotFound(format!("no calendar event {id}")));
        }
        Ok(())
    }
}

fn task_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Task> {
    let status: String = row.get(4)?;
    Ok(Task {
        id: row.get(0)?,
        title: row.get(1)?,
        notes: row.get(2)?,
        project_id: row.get(3)?,
        status: TaskStatus::parse(&status).unwrap_or(TaskStatus::Todo),
        priority: row.get(5)?,
        due_at: row.get(6)?,
        url: row.get(7)?,
        source: row.get(8)?,
        external_id: row.get(9)?,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
        completed_at: row.get(12)?,
        removed_at: row.get(13)?,
    })
}

fn event_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<CalendarEvent> {
    Ok(CalendarEvent {
        id: row.get(0)?,
        title: row.get(1)?,
        notes: row.get(2)?,
        location: row.get(3)?,
        starts_at: row.get(4)?,
        ends_at: row.get(5)?,
        all_day: row.get::<_, i64>(6)? != 0,
        project_id: row.get(7)?,
        task_id: row.get(8)?,
        url: row.get(9)?,
        source: row.get(10)?,
        external_id: row.get(11)?,
        created_at: row.get(12)?,
        updated_at: row.get(13)?,
        meeting_url: row.get(14)?,
        color: row.get(15)?,
    })
}

fn check_text(part: &str, value: &str) -> Result<()> {
    reject_control_chars(part, value)?;
    if let Some(secret) = secret_in(value) {
        return Err(Error::Invalid(format!("{part} appears to contain {secret}; remove it")));
    }
    Ok(())
}

fn clean_title(value: &str) -> Result<String> {
    let title = value.trim();
    if title.is_empty() {
        return Err(Error::Invalid("a title is required".into()));
    }
    if title.chars().count() > MAX_RELAY_TITLE_CHARS {
        return Err(Error::Invalid(format!("titles are limited to {MAX_RELAY_TITLE_CHARS} characters")));
    }
    check_text("title", title)?;
    Ok(title.to_string())
}

fn clean_source(value: Option<&str>) -> Result<Option<String>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let source = value.trim();
    if source.is_empty() {
        return Err(Error::Invalid("a source cannot be blank".into()));
    }
    if source.chars().count() > MAX_RELAY_SOURCE_CHARS {
        return Err(Error::Invalid(format!("sources are limited to {MAX_RELAY_SOURCE_CHARS} characters")));
    }
    check_text("source", source)?;
    Ok(Some(source.to_string()))
}

fn clean_url(value: Option<String>, part: &str) -> Result<Option<String>> {
    let url = clean_text(value, 2_048)?;
    let Some(url) = url else {
        return Ok(None);
    };
    check_text(part, &url)?;
    let lower = url.to_ascii_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return Err(Error::Invalid(format!("{part} must start with http:// or https://")));
    }
    Ok(Some(url))
}

fn normalise_color(raw: &str) -> Option<String> {
    let digits = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let full = match digits.len() {
        6 => digits.to_ascii_lowercase(),
        3 => digits.chars().flat_map(|c| [c, c]).collect::<String>().to_ascii_lowercase(),
        _ => return None,
    };
    Some(format!("#{full}"))
}

fn clean_optional_text(value: Option<String>, part: &str, max: usize) -> Result<Option<String>> {
    let text = clean_text(value, max)?;
    if let Some(text) = text.as_deref() {
        check_text(part, text)?;
    }
    Ok(text)
}

fn clean_external_id(value: Option<&str>) -> Result<Option<String>> {
    let Some(id) = value.map(str::trim).filter(|id| !id.is_empty()) else {
        return Ok(None);
    };
    if id.chars().count() > 200 {
        return Err(Error::Invalid("external ids are limited to 200 characters".into()));
    }
    Ok(Some(id.to_string()))
}

fn clean_priority(value: Option<&str>) -> Result<Option<String>> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if value.chars().count() > MAX_PRIORITY_CHARS {
        return Err(Error::Invalid(format!("priorities are limited to {MAX_PRIORITY_CHARS} characters")));
    }
    Ok(Some(value.to_ascii_lowercase()))
}

fn clean_text(value: Option<String>, max: usize) -> Result<Option<String>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > max {
        return Err(Error::Invalid(format!("text is limited to {max} characters")));
    }
    Ok(Some(trimmed.to_string()))
}

fn keep_local_progress(local: TaskStatus, relayed: TaskStatus) -> TaskStatus {
    let rank = |status: TaskStatus| match status {
        TaskStatus::Todo => 0,
        TaskStatus::Doing => 1,
        TaskStatus::Done => 2,
    };
    if rank(relayed) < rank(local) { local } else { relayed }
}

fn completed_at_for(status: TaskStatus, existing: Option<i64>, now: i64) -> Option<i64> {
    match status {
        TaskStatus::Done => existing.or(Some(now)),
        TaskStatus::Todo | TaskStatus::Doing => None,
    }
}

fn clamp_limit(limit: usize) -> i64 {
    limit.clamp(1, 500) as i64
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn store() -> (Store, PathBuf) {
        let dir = std::env::temp_dir().join(format!("feeder-workspace-{}-{}", std::process::id(), fastrand::u32(..)));
        let store = Store::open(&dir).unwrap();
        (store, dir)
    }

    #[test]
    fn task_and_event_upserts_normalise_ids_and_preserve_omitted_fields() {
        let (store, dir) = store();
        let (task, _) = store
            .add_task(NewTask {
                title: "Send the deck".into(),
                priority: Some("high".into()),
                due_at: Some(1_000),
                source: Some("Linear".into()),
                external_id: Some(" LIN-42 ".into()),
                ..NewTask::default()
            })
            .unwrap();
        let (updated, created) = store
            .add_task(NewTask {
                title: "Send the deck".into(),
                status: Some(TaskStatus::Done),
                source: Some("Linear".into()),
                external_id: Some("LIN-42".into()),
                ..NewTask::default()
            })
            .unwrap();
        assert!(!created);
        assert_eq!(updated.id, task.id);
        assert_eq!(updated.priority.as_deref(), Some("high"));
        assert_eq!(updated.due_at, Some(1_000));

        let (event, _) = store
            .add_calendar_event(NewCalendarEvent {
                title: "Design review".into(),
                notes: Some("Keep the agenda".into()),
                starts_at: 1_000,
                ends_at: 2_000,
                source: Some("Calendar".into()),
                external_id: Some(" evt-1 ".into()),
                ..NewCalendarEvent::default()
            })
            .unwrap();
        let (moved, created) = store
            .add_calendar_event(NewCalendarEvent {
                title: "Design review".into(),
                starts_at: 2_000,
                ends_at: 3_000,
                source: Some("Calendar".into()),
                external_id: Some("evt-1".into()),
                ..NewCalendarEvent::default()
            })
            .unwrap();
        assert_eq!(created, EventOutcome::Updated);
        assert_eq!(moved.id, event.id);
        assert_eq!(moved.notes.as_deref(), Some("Keep the agenda"));

        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tasks_upsert_by_source_and_complete_once() {
        let (store, dir) = store();
        let (task, created) = store
            .add_task(NewTask {
                title: "Send the deck".into(),
                source: Some("Linear".into()),
                external_id: Some("LIN-42".into()),
                due_at: Some(1_000),
                ..NewTask::default()
            })
            .unwrap();
        assert!(created);
        assert_eq!(store.tasks(None, None, 10).unwrap().len(), 1);

        let (same, created) = store
            .add_task(NewTask {
                title: "Send the deck".into(),
                source: Some("Linear".into()),
                external_id: Some("LIN-42".into()),
                status: Some(TaskStatus::Done),
                ..NewTask::default()
            })
            .unwrap();
        assert!(!created);
        assert_eq!(same.id, task.id);
        assert_eq!(same.status, TaskStatus::Done);
        assert!(same.completed_at.is_some());
        assert_eq!(same.due_at, Some(1_000));

        let reopened = store.set_task_status(task.id, TaskStatus::Todo).unwrap();
        assert!(reopened.completed_at.is_none());
        assert_eq!(store.tasks(Some(TaskStatus::Todo), None, 10).unwrap().len(), 1);
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn removing_a_relayed_task_keeps_it_hidden_when_the_source_sends_it_again() {
        let (store, dir) = store();
        let (task, _) = store
            .add_task(NewTask {
                title: "Stale assignment".into(),
                source: Some("Linear".into()),
                external_id: Some("LIN-7".into()),
                ..NewTask::default()
            })
            .unwrap();
        store.delete_task(task.id).unwrap();
        assert!(store.tasks(None, None, 10).unwrap().is_empty());
        assert!(store.task(task.id).unwrap().is_none());

        let (again, outcome) = store
            .add_tasks(vec![NewTask {
                title: "Stale assignment".into(),
                source: Some("Linear".into()),
                external_id: Some("LIN-7".into()),
                ..NewTask::default()
            }])
            .unwrap()
            .pop()
            .expect("one task back");
        assert_eq!(outcome, EventOutcome::KeptRemoved);
        assert_eq!(again.id, task.id);
        assert!(store.tasks(None, None, 10).unwrap().is_empty(), "a removed relayed task stays hidden");

        let (manual, _) = store.add_task(NewTask { title: "Write the note".into(), ..NewTask::default() }).unwrap();
        store.delete_task(manual.id).unwrap();
        assert!(store.task(manual.id).unwrap().is_none(), "a manual task is deleted for good");
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn calendar_events_upsert_and_filter_by_overlap() {
        let (store, dir) = store();
        let (event, created) = store
            .add_calendar_event(NewCalendarEvent {
                title: "Design review".into(),
                starts_at: 1_000,
                ends_at: 2_000,
                source: Some("Calendar".into()),
                external_id: Some("evt-1".into()),
                ..NewCalendarEvent::default()
            })
            .unwrap();
        assert_eq!(created, EventOutcome::Created);
        assert_eq!(store.calendar_events(0, 1_500).unwrap().len(), 1);
        assert_eq!(store.calendar_events(2_001, 3_000).unwrap().len(), 0);

        let (moved, created) = store
            .add_calendar_event(NewCalendarEvent {
                title: "Design review".into(),
                starts_at: 1_500,
                ends_at: 2_500,
                source: Some("Calendar".into()),
                external_id: Some("evt-1".into()),
                ..NewCalendarEvent::default()
            })
            .unwrap();
        assert_eq!(created, EventOutcome::Updated);
        assert_eq!(moved.id, event.id);
        assert_eq!(moved.starts_at, 1_500);
        assert_eq!(store.calendar_events(0, 3_000).unwrap().len(), 1);

        assert!(
            store
                .add_calendar_event(NewCalendarEvent { title: "Bad".into(), starts_at: 5, ends_at: 5, ..NewCalendarEvent::default() })
                .is_err()
        );
        store.delete_calendar_event(event.id).unwrap();
        assert!(store.calendar_events(0, 3_000).unwrap().is_empty());
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn batch_rolls_back_and_sources_match_case_insensitively() {
        let (store, dir) = store();
        let bad = store.add_tasks(vec![
            NewTask { title: "Good".into(), source: Some("Work Claude".into()), external_id: Some("t-1".into()), ..NewTask::default() },
            NewTask { title: "   ".into(), source: Some("Work Claude".into()), ..NewTask::default() },
        ]);
        assert!(bad.is_err());
        assert!(store.tasks(None, None, 10).unwrap().is_empty());

        let (task, _) = store
            .add_task(NewTask {
                title: "Good".into(),
                source: Some("Work Claude".into()),
                external_id: Some("t-1".into()),
                ..NewTask::default()
            })
            .unwrap();
        let (same, created) = store
            .add_task(NewTask {
                title: "Good, updated".into(),
                source: Some("work claude".into()),
                external_id: Some("t-1".into()),
                ..NewTask::default()
            })
            .unwrap();
        assert!(!created);
        assert_eq!(same.id, task.id);
        assert_eq!(same.title, "Good, updated");
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn relay_rejects_secrets_control_characters_and_bad_urls() {
        let (store, dir) = store();
        let secret = store.add_task(NewTask { title: "Token ghp_abcdefghijklmnopqrstuvwxyz0123456789".into(), ..NewTask::default() });
        assert!(secret.is_err());
        let control = store.add_task(NewTask { title: "Bad\u{7}title".into(), ..NewTask::default() });
        assert!(control.is_err());
        let url = store.add_task(NewTask { title: "Link".into(), url: Some("file:///etc/passwd".into()), ..NewTask::default() });
        assert!(url.is_err());
        let (task, _) =
            store.add_task(NewTask { title: "Link".into(), url: Some("https://asana.com/t/1".into()), ..NewTask::default() }).unwrap();
        assert_eq!(task.url.as_deref(), Some("https://asana.com/t/1"));
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn events_keep_meeting_links_and_drop_unreadable_colours() {
        let (store, dir) = store();
        let relay = |starts_at: i64, color: &str| NewCalendarEvent {
            title: "Team weekly".into(),
            starts_at,
            ends_at: starts_at + 1_000,
            color: Some(color.into()),
            source: Some("Calendar".into()),
            external_id: Some("evt-9".into()),
            ..NewCalendarEvent::default()
        };
        let (event, _) = store
            .add_calendar_event(NewCalendarEvent {
                meeting_url: Some("https://meet.google.com/abc-defg-hij".into()),
                ..relay(1_000, "#4285F4")
            })
            .unwrap();
        assert_eq!(event.meeting_url.as_deref(), Some("https://meet.google.com/abc-defg-hij"));
        assert_eq!(event.color.as_deref(), Some("#4285f4"));

        let (moved, _) = store.add_calendar_event(relay(3_000, "0b8")).unwrap();
        assert_eq!(moved.meeting_url, event.meeting_url);
        assert_eq!(moved.color.as_deref(), Some("#00bb88"));

        let batch = store.add_calendar_events(vec![
            NewCalendarEvent { external_id: Some("evt-10".into()), ..relay(5_000, "Tomato") },
            NewCalendarEvent { external_id: Some("evt-11".into()), ..relay(6_000, "11") },
        ]);
        let batch = batch.unwrap();
        assert!(batch.iter().all(|(event, _)| event.color.is_none()));
        assert!(
            store
                .add_calendar_event(NewCalendarEvent {
                    meeting_url: Some("zoommtg://join".into()),
                    external_id: Some("evt-12".into()),
                    ..relay(7_000, "#fff")
                })
                .is_err()
        );
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    fn relayed(id: &str, starts_at: i64) -> NewCalendarEvent {
        NewCalendarEvent {
            title: format!("Meeting {id}"),
            starts_at,
            ends_at: starts_at + 100,
            source: Some("Work Claude".into()),
            external_id: Some(id.into()),
            ..NewCalendarEvent::default()
        }
    }

    #[test]
    fn a_removed_relayed_event_stays_removed_when_relayed_again() {
        let (store, dir) = store();
        let (event, _) = store.add_calendar_event(relayed("gcal-1", 1_000)).unwrap();
        let (local, _) = store
            .add_calendar_event(NewCalendarEvent { title: "Focus".into(), starts_at: 1_000, ends_at: 2_000, ..NewCalendarEvent::default() })
            .unwrap();

        store.delete_calendar_event(event.id).unwrap();
        store.delete_calendar_event(local.id).unwrap();
        assert!(store.calendar_events(0, 10_000).unwrap().is_empty());
        assert!(store.delete_calendar_event(event.id).is_err());

        let (again, outcome) = store.add_calendar_event(NewCalendarEvent { title: "Renamed".into(), ..relayed("gcal-1", 1_500) }).unwrap();
        assert_eq!(outcome, EventOutcome::KeptRemoved);
        assert_eq!(again.id, event.id);
        assert_eq!(again.title, "Renamed");
        assert!(store.calendar_events(0, 10_000).unwrap().is_empty());
        assert!(store.calendar_event(event.id).unwrap().is_none());
        let rows: i64 = store.connection().query_row("SELECT COUNT(*) FROM calendar_events", [], |row| row.get(0)).unwrap();
        assert_eq!(rows, 1);
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn replacing_a_window_prunes_cancelled_events_from_that_source_only() {
        let (store, dir) = store();
        let week = ReplaceWindow { from: 1_000, to: 8_000 };
        store.replace_calendar_window("Work Claude", week, vec![relayed("a", 1_000), relayed("b", 2_000), relayed("c", 3_000)]).unwrap();
        store.add_calendar_event(relayed("next-week", 9_000)).unwrap();
        store.add_calendar_event(NewCalendarEvent { source: Some("Linear".into()), ..relayed("other", 2_500) }).unwrap();
        store
            .add_calendar_event(NewCalendarEvent { title: "Mine".into(), starts_at: 2_000, ends_at: 2_100, ..NewCalendarEvent::default() })
            .unwrap();
        let removed = store.calendar_events(0, 10_000).unwrap().into_iter().find(|e| e.external_id.as_deref() == Some("c")).unwrap();
        store.delete_calendar_event(removed.id).unwrap();

        let replaced = store.replace_calendar_window("work claude", week, vec![relayed("a", 1_200), relayed("c", 3_000)]).unwrap();
        assert_eq!(replaced.pruned, 1);
        assert_eq!(replaced.events[1].1, EventOutcome::KeptRemoved);
        let titles: Vec<String> = store.calendar_events(0, 10_000).unwrap().into_iter().map(|e| e.external_id.unwrap_or(e.title)).collect();
        assert_eq!(titles, ["a", "Mine", "other", "next-week"]);

        let again = store.replace_calendar_window("Work Claude", week, vec![relayed("a", 1_200), relayed("c", 3_000)]).unwrap();
        assert_eq!(again.pruned, 0);

        assert!(store.replace_calendar_window("Work Claude", ReplaceWindow { from: 5, to: 5 }, vec![]).is_err());
        assert!(store.replace_calendar_window("Work Claude", ReplaceWindow { from: 0, to: MAX_REPLACE_WINDOW_MS + 1 }, vec![]).is_err());
        assert!(store.replace_calendar_window("Work Claude", ReplaceWindow { from: i64::MIN, to: 0 }, vec![]).is_err());
        let no_id = NewCalendarEvent { external_id: None, ..relayed("x", 1_000) };
        assert!(store.replace_calendar_window("Work Claude", week, vec![no_id]).is_err());
        assert_eq!(store.calendar_events(0, 10_000).unwrap().len(), 4);
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stores_from_before_meeting_links_gain_the_columns() {
        let (store, dir) = store();
        store
            .connection()
            .execute_batch(
                "ALTER TABLE calendar_events DROP COLUMN meeting_url;
                 ALTER TABLE calendar_events DROP COLUMN color;
                 ALTER TABLE calendar_events DROP COLUMN removed_at;
                 INSERT INTO calendar_events (title, starts_at, ends_at, created_at, updated_at) VALUES ('Old', 1, 2, 0, 0);",
            )
            .unwrap();
        drop(store);

        let store = Store::open(&dir).unwrap();
        let events = store.calendar_events(0, 10).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].title, "Old");
        assert!(events[0].meeting_url.is_none() && events[0].color.is_none());
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn external_ids_require_a_source() {
        let (store, dir) = store();
        assert!(store.add_task(NewTask { title: "No source".into(), external_id: Some("x-1".into()), ..NewTask::default() }).is_err());
        assert!(
            store
                .add_calendar_event(NewCalendarEvent {
                    title: "No source".into(),
                    starts_at: 1,
                    ends_at: 2,
                    external_id: Some("x-1".into()),
                    ..NewCalendarEvent::default()
                })
                .is_err()
        );
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_relayed_todo_keeps_a_task_you_started_in_progress() {
        let (store, dir) = store();
        let relayed = || NewTask {
            title: "Review the brief".into(),
            status: Some(TaskStatus::Todo),
            source: Some("Claude".into()),
            external_id: Some("brief-1".into()),
            ..NewTask::default()
        };
        let (task, _) = store.add_task(relayed()).unwrap();
        store.set_task_status(task.id, TaskStatus::Doing).unwrap();

        let (again, _) = store.add_tasks(vec![relayed()]).unwrap().pop().expect("one task back");

        assert_eq!(again.status, TaskStatus::Doing);
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_relayed_todo_does_not_reopen_a_completed_task() {
        let (store, dir) = store();
        let (task, _) = store
            .add_task(NewTask {
                title: "Send the deck".into(),
                source: Some("Linear".into()),
                external_id: Some("LIN-9".into()),
                ..NewTask::default()
            })
            .unwrap();
        let completed = store.set_task_status(task.id, TaskStatus::Done).unwrap();
        let completed_at = completed.completed_at.expect("a completed task records when");

        let (again, outcome) = store
            .add_tasks(vec![NewTask {
                title: "Send the deck".into(),
                status: Some(TaskStatus::Todo),
                source: Some("Linear".into()),
                external_id: Some("LIN-9".into()),
                ..NewTask::default()
            }])
            .unwrap()
            .pop()
            .expect("one task back");

        assert_eq!(outcome, EventOutcome::Updated);
        assert_eq!(again.status, TaskStatus::Done);
        assert_eq!(again.completed_at, Some(completed_at));
        assert_eq!(store.tasks(Some(TaskStatus::Done), None, 10).unwrap().len(), 1);
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_window_replace_keeps_a_removed_event_hidden() {
        let (store, dir) = store();
        let week = ReplaceWindow { from: 1_000, to: 8_000 };
        store.replace_calendar_window("Work Claude", week, vec![relayed("a", 1_000), relayed("b", 2_000), relayed("c", 3_000)]).unwrap();
        let hidden = store.calendar_events(0, 10_000).unwrap().into_iter().find(|e| e.external_id.as_deref() == Some("c")).unwrap();
        store.delete_calendar_event(hidden.id).unwrap();

        let replaced = store.replace_calendar_window("Work Claude", week, vec![relayed("a", 1_000), relayed("b", 2_000)]).unwrap();
        assert_eq!(replaced.pruned, 0, "a removed event keeps its tombstone out of the prune");

        let (again, outcome) = store.add_calendar_event(relayed("c", 3_000)).unwrap();
        assert_eq!(outcome, EventOutcome::KeptRemoved);
        assert_eq!(again.id, hidden.id);
        assert!(store.calendar_events(0, 10_000).unwrap().iter().all(|event| event.external_id.as_deref() != Some("c")));

        let rows: i64 = store.connection().query_row("SELECT COUNT(*) FROM calendar_events", [], |row| row.get(0)).unwrap();
        assert_eq!(rows, 3);
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn events_refuse_unknown_or_removed_task_links_without_writing() {
        let (store, dir) = store();
        let message = store
            .add_calendar_events(vec![relayed("ok", 1_000), NewCalendarEvent { task_id: Some(9_999), ..relayed("linked", 2_000) }])
            .expect_err("an unknown task link is refused")
            .to_string();
        assert!(message.contains("no task 9999"), "{message}");
        assert!(store.calendar_events(0, 10_000).unwrap().is_empty(), "the batch wrote nothing");

        let (task, _) = store.add_task(NewTask { title: "Gone".into(), ..NewTask::default() }).unwrap();
        store.delete_task(task.id).unwrap();
        assert!(store.add_calendar_event(NewCalendarEvent { task_id: Some(task.id), ..relayed("linked", 2_000) }).is_err());
        assert!(store.calendar_events(0, 10_000).unwrap().is_empty());
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_all_day_event_stays_all_day_when_a_relay_omits_it() {
        let (store, dir) = store();
        let (event, _) = store.add_calendar_event(NewCalendarEvent { all_day: Some(true), ..relayed("evt-day", 1_000) }).unwrap();
        assert!(event.all_day);

        let (same, outcome) = store.add_calendar_event(relayed("evt-day", 2_000)).unwrap();
        assert_eq!(outcome, EventOutcome::Updated);
        assert!(same.all_day, "omitting all_day keeps the existing value");

        let (timed, _) = store.add_calendar_event(NewCalendarEvent { all_day: Some(false), ..relayed("evt-day", 3_000) }).unwrap();
        assert!(!timed.all_day, "an explicit false still clears it");
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }
}
