use feeder_core::{
    CalendarEvent, EventOutcome, NewCalendarEvent, NewTask, ReplaceWindow, Store, Task, TaskStatus, agent_display_name, parse_timestamp,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::fmt::Write as _;

use super::protocol::{ann_local_write, ann_read_only, decode_args, non_empty};
use super::{Server, ToolOutput};

const MAX_BATCH: usize = 100;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskInput {
    title: String,
    #[serde(alias = "description")]
    notes: Option<String>,
    status: Option<String>,
    priority: Option<String>,
    due_at: Option<Value>,
    url: Option<String>,
    project: Option<String>,
    project_path: Option<String>,
    external_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddTasksArgs {
    source: Option<String>,
    tasks: Vec<TaskInput>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EventInput {
    title: String,
    #[serde(alias = "description")]
    notes: Option<String>,
    location: Option<String>,
    meeting_url: Option<String>,
    color: Option<String>,
    starts_at: Value,
    ends_at: Value,
    all_day: Option<bool>,
    url: Option<String>,
    project: Option<String>,
    project_path: Option<String>,
    task_id: Option<i64>,
    external_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddEventsArgs {
    source: Option<String>,
    events: Vec<EventInput>,
    replace_window: Option<WindowInput>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WindowInput {
    from: Value,
    to: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkspaceArgs {
    tasks: Option<String>,
    project: Option<String>,
    project_path: Option<String>,
    from: Option<Value>,
    to: Option<Value>,
    limit: Option<u64>,
}

impl Server {
    pub(super) fn relay_call(&self, name: &str, args: &Value) -> Result<ToolOutput, String> {
        match name {
            "add_tasks" => self.add_tasks(args),
            "add_calendar_events" => self.add_calendar_events(args),
            "get_workspace" => self.get_workspace(args),
            _ => Err(format!("unknown tool: {name}")),
        }
    }

    fn add_tasks(&self, args: &Value) -> Result<ToolOutput, String> {
        let parsed: AddTasksArgs = decode_args("add_tasks", args)?;
        check_batch("tasks", parsed.tasks.len())?;
        let store = self.open_store()?;
        let fallback = self.client.as_deref().map(agent_display_name);
        let source = parsed.source.as_deref().filter(|name| !name.trim().is_empty()).or(fallback.as_deref());
        let mut drafts = Vec::new();
        let mut unmatched = UnmatchedProjects::default();
        for input in parsed.tasks {
            let status = match input.status.as_deref() {
                Some(value) => Some(TaskStatus::parse(value).map_err(|e| e.to_string())?),
                None => None,
            };
            let project_id = self.project_id(&store, input.project.as_deref(), input.project_path.as_deref(), false)?;
            unmatched.note(input.project.as_deref().or(input.project_path.as_deref()), project_id);
            drafts.push(NewTask {
                title: input.title,
                notes: input.notes,
                project_id,
                status,
                priority: input.priority,
                due_at: timestamp_arg(input.due_at.as_ref(), "due_at")?,
                url: input.url,
                source: source.map(str::to_string),
                external_id: non_empty(input.external_id),
            });
        }
        let missing_ids = drafts.iter().filter(|task| task.source.is_some() && task.external_id.is_none()).count();
        let asked: Vec<Option<TaskStatus>> = drafts.iter().map(|task| task.status).collect();
        let results = store.add_tasks(drafts).map_err(|e| e.to_string())?;
        let mut created = Vec::new();
        let mut updated = Vec::new();
        let mut kept_removed = Vec::new();
        let mut kept_done = Vec::new();
        let mut tasks = Vec::new();
        for ((task, outcome), asked) in results.into_iter().zip(asked) {
            match outcome {
                EventOutcome::Created => created.push(task.id),
                EventOutcome::Updated => {
                    updated.push(task.id);
                    if task.status == TaskStatus::Done && matches!(asked, Some(TaskStatus::Todo | TaskStatus::Doing)) {
                        kept_done.push(task.id);
                    }
                }
                EventOutcome::KeptRemoved => {
                    kept_removed.push(task.id);
                    continue;
                }
            }
            tasks.push(task_json(&task));
        }
        let text = if created.len() + updated.len() + kept_removed.len() == 0 {
            "No tasks supplied.".to_string()
        } else {
            let mut text = format!("Added {} {}. Updated {}.", created.len(), plural(created.len(), "task"), updated.len());
            if !kept_removed.is_empty() {
                let _ =
                    write!(text, " Kept {} {} hidden that you removed in Feeder.", kept_removed.len(), plural(kept_removed.len(), "task"));
            }
            if !kept_done.is_empty() {
                let _ = write!(text, " Kept {} {} done that you completed in Feeder.", kept_done.len(), plural(kept_done.len(), "task"));
            }
            if missing_ids > 0 {
                let noun = if missing_ids == 1 { "task has" } else { "tasks have" };
                let _ =
                    write!(text, "\n{missing_ids} {noun} no external_id, so the next relay will add a duplicate instead of updating it.");
            }
            text.push_str(&unmatched.hint());
            text
        };
        Ok(ToolOutput::text(
            text,
            json!({
                "created": created,
                "updated": updated,
                "kept_removed": kept_removed,
                "kept_done": kept_done,
                "tasks": tasks,
                "unmatched_projects": unmatched.names,
                "missing_external_id": missing_ids
            }),
        ))
    }

    fn add_calendar_events(&self, args: &Value) -> Result<ToolOutput, String> {
        let parsed: AddEventsArgs = decode_args("add_calendar_events", args)?;
        check_batch("calendar events", parsed.events.len())?;
        let store = self.open_store()?;
        let fallback = self.client.as_deref().map(agent_display_name);
        let source = parsed.source.as_deref().filter(|name| !name.trim().is_empty()).or(fallback.as_deref());
        let mut drafts = Vec::new();
        let mut unmatched = UnmatchedProjects::default();
        for input in parsed.events {
            let starts_at = required_timestamp(&input.starts_at, "starts_at")?;
            let ends_at = required_timestamp(&input.ends_at, "ends_at")?;
            let project_id = self.project_id(&store, input.project.as_deref(), input.project_path.as_deref(), false)?;
            unmatched.note(input.project.as_deref().or(input.project_path.as_deref()), project_id);
            drafts.push(NewCalendarEvent {
                title: input.title,
                notes: input.notes,
                location: input.location,
                starts_at,
                ends_at,
                all_day: input.all_day,
                project_id,
                task_id: input.task_id,
                url: input.url,
                source: source.map(str::to_string),
                external_id: non_empty(input.external_id),
                meeting_url: input.meeting_url,
                color: input.color,
            });
        }
        let missing_ids = drafts.iter().filter(|event| event.source.is_some() && event.external_id.is_none()).count();
        let (results, pruned) = match parsed.replace_window {
            Some(window) => {
                let source = source.ok_or("replace_window needs a source")?;
                let window = ReplaceWindow {
                    from: required_timestamp(&window.from, "replace_window.from")?,
                    to: required_timestamp(&window.to, "replace_window.to")?,
                };
                let replaced = store.replace_calendar_window(source, window, drafts).map_err(|e| e.to_string())?;
                (replaced.events, replaced.pruned)
            }
            None => (store.add_calendar_events(drafts).map_err(|e| e.to_string())?, 0),
        };
        let mut created = Vec::new();
        let mut updated = Vec::new();
        let mut kept_removed = Vec::new();
        let mut events = Vec::new();
        for (event, outcome) in results {
            match outcome {
                EventOutcome::Created => created.push(event.id),
                EventOutcome::Updated => updated.push(event.id),
                EventOutcome::KeptRemoved => {
                    kept_removed.push(event.id);
                    continue;
                }
            }
            events.push(event_json(&event));
        }
        let mut text = if created.len() + updated.len() + kept_removed.len() == 0 {
            "No calendar events supplied.".to_string()
        } else {
            format!("Added {} {}. Updated {}.", created.len(), plural(created.len(), "event"), updated.len())
        };
        if !kept_removed.is_empty() {
            let _ = write!(text, " Kept {} hidden that you removed in Feeder.", kept_removed.len());
        }
        if missing_ids > 0 {
            let noun = if missing_ids == 1 { "event has" } else { "events have" };
            let _ = write!(text, "\n{missing_ids} {noun} no external_id, so the next relay will add a duplicate instead of updating it.");
        }
        if pruned > 0 {
            let _ = write!(text, " Removed {pruned} no longer on the calendar.");
        }
        text.push_str(&unmatched.hint());
        Ok(ToolOutput::text(
            text,
            json!({
                "created": created,
                "updated": updated,
                "kept_removed": kept_removed,
                "pruned": pruned,
                "events": events,
                "unmatched_projects": unmatched.names,
                "missing_external_id": missing_ids
            }),
        ))
    }

    fn get_workspace(&self, args: &Value) -> Result<ToolOutput, String> {
        let parsed: WorkspaceArgs = decode_args("get_workspace", args)?;
        let limit = parsed.limit.unwrap_or(50).clamp(1, 200) as usize;
        let store = self.open_store()?;
        let task_status = match parsed.tasks.as_deref() {
            Some(value) => Some(TaskStatus::parse(value).map_err(|e| e.to_string())?),
            None => None,
        };
        let project_id = self.project_id(&store, parsed.project.as_deref(), parsed.project_path.as_deref(), true)?;
        let from = timestamp_arg(parsed.from.as_ref(), "from")?.unwrap_or(0);
        let to = timestamp_arg(parsed.to.as_ref(), "to")?.unwrap_or(i64::MAX / 2);
        let tasks = store.tasks(task_status, project_id, limit).map_err(|e| e.to_string())?;
        let events = store.calendar_events_filtered(from, to, project_id, limit).map_err(|e| e.to_string())?;
        let tasks_json: Vec<_> = tasks.iter().map(task_json).collect();
        let events_json: Vec<_> = events.iter().map(event_json).collect();
        let projects_json: Vec<_> = store
            .projects()
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|summary| !summary.project.archived)
            .map(|summary| json!({ "id": summary.project.id, "name": summary.project.name }))
            .collect();
        let mut lines = Vec::new();
        if !tasks.is_empty() {
            lines.push(format!(
                "Tasks ({}): {}",
                tasks.len(),
                tasks.iter().map(|task| task.title.as_str()).take(5).collect::<Vec<_>>().join(" · ")
            ));
        }
        if !events.is_empty() {
            lines.push(format!(
                "Calendar ({}): {}",
                events.len(),
                events.iter().map(|event| event.title.as_str()).take(5).collect::<Vec<_>>().join(" · ")
            ));
        }
        if lines.is_empty() {
            lines.push("Tasks and calendar are empty.".to_string());
        }
        Ok(ToolOutput::text(lines.join("\n"), json!({ "tasks": tasks_json, "events": events_json, "projects": projects_json })))
    }

    fn project_id(&self, store: &Store, name: Option<&str>, path: Option<&str>, strict: bool) -> Result<Option<i64>, String> {
        if name.is_none() && path.is_none() {
            return Ok(None);
        }
        match self.resolve_project(store, name, path, false)? {
            Some(project) => Ok(Some(project.id)),
            None if strict => Err(format!("no project matches `{}`", name.or(path).unwrap_or("workspace"))),
            None => Ok(None),
        }
    }
}

#[derive(Default)]
struct UnmatchedProjects {
    names: Vec<String>,
}

impl UnmatchedProjects {
    fn note(&mut self, requested: Option<&str>, resolved: Option<i64>) {
        let Some(name) = requested.map(str::trim).filter(|name| !name.is_empty()) else {
            return;
        };
        if resolved.is_none() && !self.names.iter().any(|seen| seen.eq_ignore_ascii_case(name)) {
            self.names.push(name.to_string());
        }
    }

    fn hint(&self) -> String {
        if self.names.is_empty() {
            return String::new();
        }
        format!(" No Feeder project matched {}; they landed unlinked. get_workspace lists project names.", self.names.join(", "))
    }
}

fn check_batch(label: &str, len: usize) -> Result<(), String> {
    if len > MAX_BATCH {
        return Err(format!("at most {MAX_BATCH} {label} per call"));
    }
    Ok(())
}

fn plural(count: usize, word: &str) -> String {
    if count == 1 { word.to_string() } else { format!("{word}s") }
}

fn timestamp_arg(value: Option<&Value>, field: &str) -> Result<Option<i64>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    if let Some(ms) = value.as_i64() {
        if (1_000_000_000..1_000_000_000_000).contains(&ms.unsigned_abs()) {
            return Err(format!("`{field}` looks like epoch seconds; send epoch milliseconds"));
        }
        return Ok(Some(ms));
    }
    let text = value.as_str().ok_or_else(|| format!("`{field}` must be an ISO 8601 date or epoch milliseconds"))?;
    parse_timestamp(text).map(Some).ok_or_else(|| format!("`{field}` is not a valid ISO 8601 date: {text}"))
}

fn required_timestamp(value: &Value, field: &str) -> Result<i64, String> {
    timestamp_arg(Some(value), field)?.ok_or_else(|| format!("`{field}` is required"))
}

fn task_json(task: &Task) -> Value {
    json!({
        "id": task.id,
        "title": task.title,
        "notes": task.notes,
        "project_id": task.project_id,
        "status": task.status.as_str(),
        "priority": task.priority,
        "due_at": task.due_at,
        "url": task.url,
        "source": task.source,
        "external_id": task.external_id,
        "created_at": task.created_at,
        "updated_at": task.updated_at,
        "completed_at": task.completed_at,
    })
}

fn event_json(event: &CalendarEvent) -> Value {
    json!({
        "id": event.id,
        "title": event.title,
        "notes": event.notes,
        "location": event.location,
        "starts_at": event.starts_at,
        "ends_at": event.ends_at,
        "all_day": event.all_day,
        "project_id": event.project_id,
        "task_id": event.task_id,
        "url": event.url,
        "meeting_url": event.meeting_url,
        "color": event.color,
        "source": event.source,
        "external_id": event.external_id,
    })
}

pub(super) fn tools() -> Vec<Value> {
    vec![add_tasks_schema(), add_events_schema(), workspace_schema()]
}

pub(super) fn has_tool(name: &str) -> bool {
    matches!(name, "add_tasks" | "add_calendar_events" | "get_workspace")
}

fn add_tasks_schema() -> Value {
    json!({
        "name": "add_tasks",
        "description": "Relay the user's tasks into Feeder when they ask. Call it directly. Repeat source and external_id to update. Times are ISO 8601 or epoch ms.",
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "source": { "type": "string" },
                "tasks": {
                    "type": "array",
                    "maxItems": MAX_BATCH,
                    "items": {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "title": { "type": "string" },
                            "notes": { "type": "string", "description": "Description" },
                            "status": { "type": "string", "enum": ["todo", "doing", "done"] },
                            "priority": { "type": "string" },
                            "due_at": { "type": ["string", "integer"] },
                            "url": { "type": "string" },
                            "project": { "type": "string" },
                            "external_id": { "type": "string" }
                        },
                        "required": ["title"]
                    }
                }
            },
            "required": ["tasks"]
        },
        "annotations": ann_local_write()
    })
}

fn add_events_schema() -> Value {
    json!({
        "name": "add_calendar_events",
        "description": "Relay the user's calendar into Feeder when they ask. Call it directly. Repeat source and external_id to update. Times are ISO 8601 or epoch ms.",
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "source": { "type": "string" },
                "events": {
                    "type": "array",
                    "maxItems": MAX_BATCH,
                    "items": {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "title": { "type": "string" },
                            "notes": { "type": "string", "description": "Agenda" },
                            "location": { "type": "string" },
                            "meeting_url": { "type": "string", "description": "Video call link" },
                            "color": { "type": "string", "description": "#rrggbb" },
                            "starts_at": { "type": ["string", "integer"] },
                            "ends_at": { "type": ["string", "integer"] },
                            "all_day": { "type": "boolean" },
                            "url": { "type": "string" },
                            "project": { "type": "string", "description": "Feeder project name" },
                            "task_id": { "type": "integer" },
                            "external_id": { "type": "string" }
                        },
                        "required": ["title", "starts_at", "ends_at"]
                    }
                },
                "replace_window": {
                    "type": "object",
                    "additionalProperties": false,
                    "description": "Range fully sent; drops missing events. Max 92 days",
                                        "properties": { "from": { "type": ["string", "integer"] }, "to": { "type": ["string", "integer"] } },
                    "required": ["from", "to"]
                }
            },
            "required": ["events"]
        },
        "annotations": ann_local_write()
    })
}

fn workspace_schema() -> Value {
    json!({
        "name": "get_workspace",
        "description": "Read back relayed tasks and calendar events; call after a relay to confirm. Filter by status, project or ISO 8601 date range.",
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "tasks": { "type": "string", "enum": ["todo", "doing", "done"] },
                "project": { "type": "string" },
                "from": { "type": ["string", "integer"] },
                "to": { "type": ["string", "integer"] },
                "limit": { "type": "integer", "minimum": 1, "maximum": 200 }
            }
        },
        "annotations": ann_read_only()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn server(dir: &TempDir) -> Server {
        let store = dir.path().join("store");
        std::fs::create_dir_all(&store).unwrap();
        Server::new(None, dir.path().to_path_buf(), Some(store))
    }

    #[test]
    fn a_source_without_an_external_id_warns_about_duplicates() {
        let dir = TempDir::new("relay-missing-id");
        let server = server(&dir);
        let added = server.relay_call("add_tasks", &json!({ "source": "Work Claude", "tasks": [{ "title": "No stable id" }] })).unwrap();
        assert!(added.text.contains("1 task has no external_id"), "{}", added.text);
        let pair = server
            .relay_call("add_tasks", &json!({ "source": "Work Claude", "tasks": [{ "title": "First" }, { "title": "Second" }] }))
            .unwrap();
        assert_eq!(pair.data["missing_external_id"], json!(2));
        assert!(pair.text.contains("2 tasks have no external_id"), "{}", pair.text);
        let event = server
            .relay_call(
                "add_calendar_events",
                &json!({
                    "source": "Work Calendar",
                    "events": [{ "title": "Standup", "starts_at": "2026-12-08T09:00:00", "ends_at": "2026-12-08T09:30:00" }]
                }),
            )
            .unwrap();
        assert!(event.text.contains("1 event has no external_id"), "{}", event.text);
        assert_eq!(event.data["missing_external_id"], json!(1));
    }

    #[test]
    fn relays_upsert_by_external_id_and_read_back() {
        let dir = TempDir::new("relay");
        let server = server(&dir);
        let added = server
            .relay_call(
                "add_tasks",
                &json!({
                    "source": "Work Claude",
                    "tasks": [{ "title": "Send the deck", "due_at": "2026-12-08", "external_id": "asana-1" }]
                }),
            )
            .unwrap();
        assert_eq!(added.data["created"].as_array().unwrap().len(), 1);
        assert_eq!(added.data["tasks"][0]["due_at"], json!(parse_timestamp("2026-12-08").unwrap()));

        let again = server
            .relay_call(
                "add_tasks",
                &json!({
                    "source": "Work Claude",
                    "tasks": [{ "title": "Send the final deck", "status": "done", "external_id": "asana-1" }]
                }),
            )
            .unwrap();
        assert_eq!(again.data["created"].as_array().unwrap().len(), 0);
        assert_eq!(again.data["updated"].as_array().unwrap().len(), 1);
        assert_eq!(again.data["tasks"][0]["title"], "Send the final deck");
        assert_eq!(again.data["tasks"][0]["status"], "done");

        let workspace = server.relay_call("get_workspace", &json!({})).unwrap();
        assert_eq!(workspace.data["tasks"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn relay_source_defaults_to_the_client_name() {
        let dir = TempDir::new("relay-source");
        let mut server = server(&dir);
        server
            .handle(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "protocolVersion": "2025-11-25", "clientInfo": { "name": "claude-code" } }
            }))
            .unwrap();
        let first = server.relay_call("add_tasks", &json!({ "tasks": [{ "title": "Ship the deck", "external_id": "asana-77" }] })).unwrap();
        assert_eq!(first.data["created"].as_array().unwrap().len(), 1);
        assert_eq!(first.data["tasks"][0]["source"], "Claude Code");
        let again =
            server.relay_call("add_tasks", &json!({ "tasks": [{ "title": "Ship the final deck", "external_id": "asana-77" }] })).unwrap();
        assert_eq!(again.data["updated"].as_array().unwrap().len(), 1);
        assert_eq!(again.data["tasks"][0]["source"], "Claude Code");
        let blank = server
            .relay_call("add_tasks", &json!({ "source": "  ", "tasks": [{ "title": "Ship it", "external_id": "asana-77" }] }))
            .unwrap();
        assert_eq!(blank.data["updated"].as_array().unwrap().len(), 1);
        assert_eq!(blank.data["tasks"][0]["source"], "Claude Code");
    }

    #[test]
    fn relay_task_with_unknown_project_still_lands() {
        let dir = TempDir::new("relay-project");
        let server = server(&dir);
        let added = server
            .relay_call(
                "add_tasks",
                &json!({
                    "source": "Work Claude",
                    "tasks": [{ "title": "Send the launch cut", "project": "Launch", "external_id": "asana-1203" }]
                }),
            )
            .unwrap();
        assert_eq!(added.data["created"].as_array().unwrap().len(), 1);
        assert!(added.data["tasks"][0]["project_id"].is_null());
    }

    #[test]
    fn calendar_rejects_bad_input_and_keeps_events_in_range() {
        let dir = TempDir::new("relay");
        let server = server(&dir);
        let bad = server.relay_call(
            "add_calendar_events",
            &json!({ "events": [{ "title": "Broken", "starts_at": "2026-12-08T10:00:00Z", "ends_at": "2026-12-08T09:00:00Z" }] }),
        );
        assert!(bad.is_err());

        let event = server
            .relay_call(
                "add_calendar_events",
                &json!({ "source": "Calendar", "events": [{ "title": "Design review", "starts_at": "2026-12-08T15:00:00Z", "ends_at": "2026-12-08T16:00:00Z" }] }),
            )
            .unwrap();
        assert_eq!(event.data["events"][0]["starts_at"], json!(parse_timestamp("2026-12-08T15:00:00Z").unwrap()));

        let window = server.relay_call("get_workspace", &json!({ "from": "2026-12-08T00:00:00Z", "to": "2026-12-09T00:00:00Z" })).unwrap();
        assert_eq!(window.data["events"].as_array().unwrap().len(), 1);
        let outside = server.relay_call("get_workspace", &json!({ "from": "2026-12-09T00:00:00Z", "to": "2026-12-10T00:00:00Z" })).unwrap();
        assert!(outside.data["events"].as_array().unwrap().is_empty());
    }

    #[test]
    fn a_full_week_relays_in_one_call_with_meeting_details() {
        let dir = TempDir::new("relay-week");
        let server = server(&dir);
        let events: Vec<_> = (0..41)
            .map(|i| {
                json!({
                    "title": format!("Block {i}"),
                    "description": "Agenda in the doc",
                    "starts_at": format!("2026-12-08T{:02}:00:00-05:00", 8 + i % 10),
                    "ends_at": format!("2026-12-08T{:02}:30:00-05:00", 8 + i % 10),
                    "meeting_url": "https://meet.google.com/abc-defg-hij",
                    "color": "#7986CB",
                    "external_id": format!("gcal-{i}")
                })
            })
            .collect();
        let added = server.relay_call("add_calendar_events", &json!({ "source": "Work Claude", "events": events })).unwrap();
        assert_eq!(added.data["created"].as_array().unwrap().len(), 41);
        let first = &added.data["events"][0];
        assert_eq!(first["notes"], "Agenda in the doc");
        assert_eq!(first["meeting_url"], "https://meet.google.com/abc-defg-hij");
        assert_eq!(first["color"], "#7986cb");

        let too_many: Vec<_> = (0..=MAX_BATCH).map(|i| json!({ "title": format!("x{i}"), "starts_at": 1_000, "ends_at": 2_000 })).collect();
        assert!(server.relay_call("add_calendar_events", &json!({ "events": too_many })).is_err());
    }

    #[test]
    fn removed_events_stay_hidden_and_a_window_replace_drops_cancelled_meetings() {
        let dir = TempDir::new("relay-replace");
        let server = server(&dir);
        let meeting = |id: &str, hour: u32| {
            json!({
                "title": format!("Meeting {id}"),
                "starts_at": format!("2026-12-08T{hour:02}:00:00Z"),
                "ends_at": format!("2026-12-08T{hour:02}:30:00Z"),
                "external_id": id
            })
        };
        let window = json!({ "from": "2026-12-07", "to": "2026-12-14" });
        let first = server
            .relay_call(
                "add_calendar_events",
                &json!({ "source": "Work Claude", "replace_window": window, "events": [meeting("a", 9), meeting("b", 10), meeting("c", 11)] }),
            )
            .unwrap();
        assert_eq!(first.data["created"].as_array().unwrap().len(), 3);
        let removed = first.data["events"][1]["id"].as_i64().unwrap();
        server.open_store().unwrap().delete_calendar_event(removed).unwrap();

        let again = server
            .relay_call(
                "add_calendar_events",
                &json!({ "source": "Work Claude", "replace_window": window, "events": [meeting("a", 9), meeting("b", 10)] }),
            )
            .unwrap();
        assert_eq!(again.data["kept_removed"], json!([removed]));
        assert_eq!(again.data["pruned"], 1);
        assert!(again.text.contains("Kept 1 hidden") && again.text.contains("Removed 1"));
        let workspace = server.relay_call("get_workspace", &json!({ "from": "2026-12-07", "to": "2026-12-14" })).unwrap();
        let titles: Vec<_> = workspace.data["events"].as_array().unwrap().iter().map(|e| e["title"].clone()).collect();
        assert_eq!(titles, [json!("Meeting a")]);

        let no_ids =
            json!({ "source": "Work Claude", "replace_window": window, "events": [{ "title": "x", "starts_at": 1, "ends_at": 2 }] });
        assert!(server.relay_call("add_calendar_events", &no_ids).is_err());
        let wide = json!({ "source": "Work Claude", "replace_window": { "from": "2026-01-01", "to": "2026-12-31" }, "events": [] });
        assert!(server.relay_call("add_calendar_events", &wide).is_err());
    }

    #[test]
    fn unknown_projects_are_reported_and_workspace_lists_projects() {
        let dir = TempDir::new("relay-projects");
        let server = server(&dir);
        let store = server.open_store().unwrap();
        store.project_named("Blue Harbor", None).unwrap();
        drop(store);
        let added = server
            .relay_call(
                "add_calendar_events",
                &json!({ "source": "Work Claude", "events": [
                    { "title": "Spec review", "starts_at": 1_000, "ends_at": 2_000, "project": "blue harbor" },
                    { "title": "Oaks sync", "starts_at": 1_000, "ends_at": 2_000, "project": "Oaks" },
                    { "title": "Oaks sync 2", "starts_at": 3_000, "ends_at": 4_000, "project": "oaks" }
                ] }),
            )
            .unwrap();
        assert!(added.data["events"][0]["project_id"].is_i64());
        assert_eq!(added.data["unmatched_projects"], json!(["Oaks"]));
        assert!(added.text.contains("No Feeder project matched Oaks"));

        let workspace = server.relay_call("get_workspace", &json!({})).unwrap();
        assert_eq!(workspace.data["projects"][0]["name"], "Blue Harbor");
    }

    #[test]
    fn relay_batch_is_atomic_and_carries_urls() {
        let dir = TempDir::new("relay");
        let server = server(&dir);
        let added = server
            .relay_call(
                "add_tasks",
                &json!({ "source": "Work Claude", "tasks": [{ "title": "Good", "url": "https://linear.app/acme/issue/ABC-1", "external_id": "u-1" }] }),
            )
            .unwrap();
        assert_eq!(added.data["tasks"][0]["url"], "https://linear.app/acme/issue/ABC-1");

        let bad = server.relay_call(
            "add_tasks",
            &json!({ "source": "Work Claude", "tasks": [
                { "title": "Also good" },
                { "title": "Secret ghp_abcdefghijklmnopqrstuvwxyz0123456789" }
            ] }),
        );
        assert!(bad.is_err());

        let workspace = server.relay_call("get_workspace", &json!({})).unwrap();
        assert_eq!(workspace.data["tasks"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn a_removed_relayed_task_is_reported_as_kept_hidden() {
        let dir = TempDir::new("relay-task-tombstone");
        let server = server(&dir);
        let added = server
            .relay_call("add_tasks", &json!({ "source": "Work Claude", "tasks": [{ "title": "Stale", "external_id": "lin-7" }] }))
            .unwrap();
        let id = added.data["created"][0].as_i64().unwrap();
        server.open_store().unwrap().delete_task(id).unwrap();

        let again = server
            .relay_call("add_tasks", &json!({ "source": "Work Claude", "tasks": [{ "title": "Stale", "external_id": "lin-7" }] }))
            .unwrap();
        assert_eq!(again.data["kept_removed"], json!([id]));
        assert_eq!(again.data["updated"], json!([]));
        assert!(again.data["tasks"].as_array().unwrap().is_empty());
        assert!(again.text.contains("Kept 1 task hidden"), "{}", again.text);

        let workspace = server.relay_call("get_workspace", &json!({})).unwrap();
        assert!(workspace.data["tasks"].as_array().unwrap().is_empty());
    }

    #[test]
    fn a_relayed_todo_keeps_the_task_the_user_completed() {
        let dir = TempDir::new("relay-task-done");
        let server = server(&dir);
        let added = server
            .relay_call("add_tasks", &json!({ "source": "Work Claude", "tasks": [{ "title": "Send the deck", "external_id": "asana-9" }] }))
            .unwrap();
        let id = added.data["created"][0].as_i64().unwrap();
        server.open_store().unwrap().set_task_status(id, TaskStatus::Done).unwrap();

        let again = server
            .relay_call(
                "add_tasks",
                &json!({ "source": "Work Claude", "tasks": [{ "title": "Send the deck", "status": "todo", "external_id": "asana-9" }] }),
            )
            .unwrap();
        assert_eq!(again.data["kept_done"], json!([id]));
        assert_eq!(again.data["tasks"][0]["status"], "done");
        assert!(again.data["tasks"][0]["completed_at"].is_i64());
        assert!(again.text.contains("Kept 1 task done"), "{}", again.text);
    }

    #[test]
    fn an_unknown_task_link_refuses_the_whole_batch() {
        let dir = TempDir::new("relay-task-link");
        let server = server(&dir);
        let bad = server.relay_call(
            "add_calendar_events",
            &json!({ "source": "Work Claude", "events": [
                { "title": "Focus", "starts_at": 1_000, "ends_at": 2_000, "external_id": "e-1" },
                { "title": "Linked", "starts_at": 3_000, "ends_at": 4_000, "external_id": "e-2", "task_id": 99999 }
            ] }),
        );
        let Err(message) = bad else {
            panic!("an unknown task link is refused");
        };
        assert!(message.contains("no task 99999"), "{message}");

        let workspace = server.relay_call("get_workspace", &json!({})).unwrap();
        assert!(workspace.data["events"].as_array().unwrap().is_empty());
    }

    #[test]
    fn epoch_seconds_are_refused_for_tasks_and_events() {
        let dir = TempDir::new("relay-seconds");
        let server = server(&dir);
        let task = server
            .relay_call("add_tasks", &json!({ "source": "Work Claude", "tasks": [{ "title": "Due soon", "due_at": 1_765_000_000 }] }));
        let Err(task_error) = task else {
            panic!("epoch seconds are refused");
        };
        assert!(task_error.contains("send epoch milliseconds"));
        let event = server.relay_call(
            "add_calendar_events",
            &json!({ "source": "Work Claude", "events": [{ "title": "Sync", "starts_at": 1_765_000_000, "ends_at": 1_765_003_600 }] }),
        );
        let Err(event_error) = event else {
            panic!("epoch seconds are refused");
        };
        assert!(event_error.contains("send epoch milliseconds"));
        let workspace = server.relay_call("get_workspace", &json!({})).unwrap();
        assert!(workspace.data["tasks"].as_array().unwrap().is_empty());
        assert!(workspace.data["events"].as_array().unwrap().is_empty());
    }

    #[test]
    fn all_day_survives_a_relay_that_omits_it() {
        let dir = TempDir::new("relay-all-day");
        let server = server(&dir);
        server
            .relay_call(
                "add_calendar_events",
                &json!({ "source": "Work Claude", "events": [
                    { "title": "Holiday", "starts_at": 1_000, "ends_at": 2_000, "all_day": true, "external_id": "day-1" }
                ] }),
            )
            .unwrap();
        let again = server
            .relay_call(
                "add_calendar_events",
                &json!({ "source": "Work Claude", "events": [
                    { "title": "Holiday", "starts_at": 3_000, "ends_at": 4_000, "external_id": "day-1" }
                ] }),
            )
            .unwrap();
        assert_eq!(again.data["events"][0]["all_day"], json!(true));
    }
}
