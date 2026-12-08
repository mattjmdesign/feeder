use feeder_core::{CalendarEvent, NewCalendarEvent, NewTask, Store, Task, TaskStatus, parse_timestamp};
use serde::Deserialize;
use serde_json::{Value, json};

use super::protocol::{ann_local_idempotent, ann_read_only, decode_args, non_empty};
use super::{Server, ToolOutput};

const MAX_BATCH: usize = 20;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskInput {
    title: String,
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
    notes: Option<String>,
    location: Option<String>,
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
        let source = parsed.source.as_deref();
        let mut drafts = Vec::new();
        for input in parsed.tasks {
            let status = match input.status.as_deref() {
                Some(value) => Some(TaskStatus::parse(value).map_err(|e| e.to_string())?),
                None => None,
            };
            let project_id = self.project_id(&store, input.project.as_deref(), input.project_path.as_deref(), false)?;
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
        let results = store.add_tasks(drafts).map_err(|e| e.to_string())?;
        let mut created = Vec::new();
        let mut updated = Vec::new();
        let mut tasks = Vec::new();
        for (task, is_new) in results {
            if is_new {
                created.push(task.id);
            } else {
                updated.push(task.id);
            }
            tasks.push(task_json(&task));
        }
        let text = if tasks.is_empty() {
            "No tasks supplied.".to_string()
        } else {
            format!("Added {} {}. Updated {}.", created.len(), plural(created.len(), "task"), updated.len())
        };
        Ok(ToolOutput::text(text, json!({ "created": created, "updated": updated, "tasks": tasks })))
    }

    fn add_calendar_events(&self, args: &Value) -> Result<ToolOutput, String> {
        let parsed: AddEventsArgs = decode_args("add_calendar_events", args)?;
        check_batch("calendar events", parsed.events.len())?;
        let store = self.open_store()?;
        let source = parsed.source.as_deref();
        let mut drafts = Vec::new();
        for input in parsed.events {
            let starts_at = required_timestamp(&input.starts_at, "starts_at")?;
            let ends_at = required_timestamp(&input.ends_at, "ends_at")?;
            let project_id = self.project_id(&store, input.project.as_deref(), input.project_path.as_deref(), false)?;
            drafts.push(NewCalendarEvent {
                title: input.title,
                notes: input.notes,
                location: input.location,
                starts_at,
                ends_at,
                all_day: input.all_day.unwrap_or(false),
                project_id,
                task_id: input.task_id,
                url: input.url,
                source: source.map(str::to_string),
                external_id: non_empty(input.external_id),
            });
        }
        let results = store.add_calendar_events(drafts).map_err(|e| e.to_string())?;
        let mut created = Vec::new();
        let mut updated = Vec::new();
        let mut events = Vec::new();
        for (event, is_new) in results {
            if is_new {
                created.push(event.id);
            } else {
                updated.push(event.id);
            }
            events.push(event_json(&event));
        }
        let text = if events.is_empty() {
            "No calendar events supplied.".to_string()
        } else {
            format!("Added {} {}. Updated {}.", created.len(), plural(created.len(), "event"), updated.len())
        };
        Ok(ToolOutput::text(text, json!({ "created": created, "updated": updated, "events": events })))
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
        Ok(ToolOutput::text(lines.join("\n"), json!({ "tasks": tasks_json, "events": events_json })))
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
        "description": "Relay tasks into Feeder. Repeat source and external_id to update a task's title, status and dates. Times are ISO 8601 or epoch milliseconds.",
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
                            "notes": { "type": "string" },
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
        "annotations": ann_local_idempotent()
    })
}

fn add_events_schema() -> Value {
    json!({
        "name": "add_calendar_events",
        "description": "Relay schedule or suggested time blocks into the Feeder calendar. Repeat source and external_id to update. Times are ISO 8601 or epoch milliseconds.",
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
                            "notes": { "type": "string" },
                            "location": { "type": "string" },
                            "starts_at": { "type": ["string", "integer"] },
                            "ends_at": { "type": ["string", "integer"] },
                            "all_day": { "type": "boolean" },
                            "url": { "type": "string" },
                            "project": { "type": "string" },
                            "task_id": { "type": "integer" },
                            "external_id": { "type": "string" }
                        },
                        "required": ["title", "starts_at", "ends_at"]
                    }
                }
            },
            "required": ["events"]
        },
        "annotations": ann_local_idempotent()
    })
}

fn workspace_schema() -> Value {
    json!({
        "name": "get_workspace",
        "description": "Read the Feeder task list and calendar for a status, project or ISO 8601 date range.",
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
}
