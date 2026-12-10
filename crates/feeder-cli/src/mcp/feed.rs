use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};

use feeder_core::skills::{skill_package, summary};
use feeder_core::{
    FeedUpdate, MAX_MEDIA_PER_UPDATE, NewFlag, NewUpdate, PageFilter, Reply, Store, TodoItem, ago, detect_git_meta, detect_project, now_ms,
    secret_in, validate_body,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::library::{dedup_ids, validate_existing_pages, validate_flag_fields};
use super::protocol::{
    ann_destructive, ann_local_idempotent, ann_local_write, ann_read_only, decode_args, non_empty, project_path_schema, project_schema,
};
use super::{ImageBlock, Server, ToolOutput};
use crate::commands::git_folder;
use crate::render::{PendingSnapshot, ReplyShape, media_lines, reply_json};
use crate::{project_json, todo_json, update_json};
use std::fmt::Write as _;

const MAX_INLINE_SCREENSHOTS: usize = 6;
const MAX_INLINE_SCREENSHOT_BYTES: u64 = 4 * 1024 * 1024;
const MAX_INLINE_SCREENSHOT_TOTAL_BYTES: usize = 4 * 1024 * 1024;
pub(super) const MAX_BATCH_ITEMS: usize = 20;
const MAX_REPLY_IDS: usize = 100;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListProjectsArgs {
    filter: Option<String>,
    include_archived: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GetFeedArgs {
    project: Option<String>,
    project_path: Option<String>,
    task: Option<String>,
    limit: Option<u64>,
    include_screenshots: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchUpdatesArgs {
    query: Option<String>,
    project: Option<String>,
    project_path: Option<String>,
    include_archived: Option<bool>,
    limit: Option<u64>,
    include_screenshots: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GetRecentActivityArgs {
    limit: Option<u64>,
    include_screenshots: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InlineFlagLesson {
    kind: Option<String>,
    note: String,
    page_id: Option<i64>,
    suggestion: Option<String>,
    shared: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PostUpdateArgs {
    summary: String,
    project: Option<String>,
    project_path: Option<String>,
    agent: Option<String>,
    branch: Option<String>,
    diff_stat: Option<String>,
    media: Option<Vec<String>>,
    screenshot_path: Option<String>,
    screenshots: Option<Vec<String>>,
    mark_replies_read: Option<bool>,
    helped_notes: Option<Vec<i64>>,
    complete_todos: Option<Vec<i64>>,
    add_todos: Option<Vec<String>>,
    flag_lesson: Option<InlineFlagLesson>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditUpdateArgs {
    id: i64,
    summary: String,
    project: Option<String>,
    project_path: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplyToUpdateArgs {
    id: i64,
    summary: String,
    agent: Option<String>,
    mark_replies_read: Option<bool>,
    project: Option<String>,
    project_path: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PulseInput {
    status: Option<String>,
    branch: Option<String>,
    ttl_seconds: Option<u64>,
    clear: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateProjectArgs {
    project: Option<String>,
    project_path: Option<String>,
    agent: Option<String>,
    pulse: Option<PulseInput>,
    brief: Option<String>,
    clear_brief: Option<bool>,
    dismiss_attention: Option<bool>,
    dismiss_update_id: Option<i64>,
    mark_replies_read: Option<bool>,
    mark_reply_ids: Option<Vec<i64>>,
    add_todos: Option<Vec<String>>,
    complete_todos: Option<Vec<i64>>,
    reopen_todos: Option<Vec<i64>>,
}

struct ProjectUpdateOutcome {
    summary_parts: Vec<String>,
    pulse: Value,
    added_todos: Vec<TodoItem>,
    completed_todos: Vec<i64>,
    reopened_todos: Vec<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum DeleteKind {
    Update,
    Todo,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteItemArgs {
    kind: DeleteKind,
    id: i64,
    project: Option<String>,
    project_path: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyPendingArgs {
    project: Option<String>,
    project_path: Option<String>,
    mark_read: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyDismissArgs {
    id: Option<i64>,
    project: Option<String>,
    project_path: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyMarkRepliesReadArgs {
    ids: Option<Vec<i64>>,
    project: Option<String>,
    project_path: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyBriefArgs {
    brief: Option<String>,
    clear: Option<bool>,
    project: Option<String>,
    project_path: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyPulseArgs {
    status: Option<String>,
    project: Option<String>,
    project_path: Option<String>,
    agent: Option<String>,
    branch: Option<String>,
    ttl_seconds: Option<u64>,
    clear: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyListTodosArgs {
    project: Option<String>,
    project_path: Option<String>,
    open_only: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyAddTodoArgs {
    title: String,
    project: Option<String>,
    project_path: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyToggleTodoArgs {
    id: i64,
    done: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyIdArgs {
    id: i64,
}

fn validate_todo_titles(titles: Vec<String>) -> Result<Vec<String>, String> {
    if titles.len() > MAX_BATCH_ITEMS {
        return Err(format!("add at most {MAX_BATCH_ITEMS} to-dos per call"));
    }
    titles.into_iter().map(|title| feeder_core::normalize_todo_title(&title).map_err(|e| e.to_string())).collect()
}

fn validate_pulse_status(raw: Option<String>) -> Result<String, String> {
    let status = non_empty(raw).unwrap_or_else(|| "Working".into());
    if let Some(what) = secret_in(&status) {
        return Err(format!("pulse status looks like {what} — remove the secret before saving"));
    }
    Ok(status)
}

fn validate_existing_todos(store: &Store, ids: &[i64], project_id: Option<i64>, label: &str) -> Result<Vec<i64>, String> {
    let ids = dedup_ids(ids.iter().copied(), MAX_BATCH_ITEMS, label)?;
    for &id in &ids {
        let todo = store.todo(id).map_err(|e| e.to_string())?.ok_or_else(|| format!("no to-do {id}"))?;
        if let Some(pid) = project_id
            && todo.project_id != pid
        {
            return Err(format!("to-do #{id} belongs to another project"));
        }
    }
    Ok(ids)
}

fn resolve_changed_ids_scope(
    store: &Store,
    explicit_project_id: Option<i64>,
    dismiss_update: Option<&FeedUpdate>,
    complete_todos: &[i64],
    reopen_todos: &[i64],
    mark_reply_ids: &[i64],
) -> Result<Option<i64>, String> {
    let mut scope = explicit_project_id;
    let mut claim = |owner: i64, label: &str, id: i64| -> Result<(), String> {
        match scope {
            Some(current) if current != owner => Err(format!("{label} #{id} belongs to another project")),
            Some(_) => Ok(()),
            None => {
                scope = Some(owner);
                Ok(())
            }
        }
    };
    if let Some(update) = dismiss_update {
        claim(update.project_id, "update", update.id)?;
    }
    for &tid in complete_todos.iter().chain(reopen_todos) {
        let todo = store.todo(tid).map_err(|e| e.to_string())?.ok_or_else(|| format!("no to-do {tid}"))?;
        claim(todo.project_id, "to-do", tid)?;
    }
    for &rid in mark_reply_ids {
        let reply = store.reply(rid).map_err(|e| e.to_string())?.ok_or_else(|| format!("no reply {rid}"))?;
        claim(reply.project_id, "reply", rid)?;
    }
    Ok(scope)
}

fn deny_other_project(scope: Option<i64>, owner: i64, label: &str, id: i64) -> Result<(), String> {
    match scope {
        Some(scope) if scope != owner => Err(format!("{label} #{id} belongs to another project")),
        _ => Ok(()),
    }
}

impl Server {
    pub(super) fn explicit_project_id(&self, store: &Store, name: Option<String>, path: Option<String>) -> Result<Option<i64>, String> {
        let name = non_empty(name);
        let path = non_empty(path);
        if name.is_none() && path.is_none() {
            return Ok(None);
        }
        match self.resolve_project(store, name.as_deref(), path.as_deref(), false)? {
            Some(project) => Ok(Some(project.id)),
            None => Err(format!(
                "no project called {}{}",
                name.as_deref().or(path.as_deref()).unwrap_or_default(),
                self.known_projects_hint(store)
            )),
        }
    }

    fn row_scope(&self, store: &Store, name: Option<String>, path: Option<String>) -> Result<Option<i64>, String> {
        if let Some(id) = self.explicit_project_id(store, name, path)? {
            return Ok(Some(id));
        }
        Ok(self.resolve_project(store, None, None, false)?.map(|project| project.id))
    }

    pub(super) fn feed_call(&self, name: &str, args: &Value) -> Result<ToolOutput, String> {
        match FEED_TOOLS.iter().find(|tool| tool.name == name) {
            Some(tool) => (tool.call)(self, args),
            None => Err(format!("unknown tool: {name}")),
        }
    }

    fn list_projects(&self, args: &Value) -> Result<ToolOutput, String> {
        let parsed: ListProjectsArgs = decode_args("list_projects", args)?;
        let filter = match non_empty(parsed.filter).as_deref() {
            Some("active") => "active",
            Some("pending") => "pending",
            Some("archived") => "archived",
            Some("all") => "all",
            Some(other) => return Err(format!("invalid filter `{other}`: expected one of active, pending, archived, all")),
            None if parsed.include_archived == Some(true) => "all",
            None => "active",
        };
        let store = self.open_store()?;
        let summaries = store.projects().map_err(|e| e.to_string())?;
        let projects: Vec<_> = summaries
            .into_iter()
            .filter(|p| match filter {
                "active" => !p.project.archived,
                "pending" => !p.project.archived && (p.needs_you || p.unread_replies > 0),
                "archived" => p.project.archived,
                _ => true,
            })
            .collect();
        let now = now_ms();
        let mut text = if projects.is_empty() {
            match filter {
                "pending" => "No pending decisions or unread human replies.".to_string(),
                "archived" => "No archived projects.".to_string(),
                _ => "No projects yet.".to_string(),
            }
        } else {
            String::new()
        };
        let mut list = Vec::new();
        for p in &projects {
            let last = match (p.last_at, &p.last_agent) {
                (Some(at), Some(agent)) => format!("last update {} by {agent}", ago(at, now)),
                _ => "no updates".into(),
            };
            if !text.is_empty() {
                text.push('\n');
            }
            let pin = if p.project.pinned { " [pinned]" } else { "" };
            let needs = if p.needs_you { " [needs you]" } else { "" };
            let pulse = p.active_pulse.as_ref().map_or_default(|pu| format!(" [working: {}]", pu.status));
            let unread_tag = if p.unread_replies > 0 {
                format!(", {} unread repl{}", p.unread_replies, if p.unread_replies == 1 { "y" } else { "ies" })
            } else {
                String::new()
            };
            let todos = if p.open_todos > 0 { format!(", {} open to-do(s)", p.open_todos) } else { String::new() };
            let tag = if p.project.archived { " [archived]" } else { "" };
            let _ = write!(text, "{}{pin}{needs}{pulse}{tag} — {} update(s){unread_tag}{todos}, {last}", p.project.name, p.updates);
            let mut v = project_json(&p.project);
            v["updates"] = json!(p.updates);
            v["last_at"] = json!(p.last_at);
            v["last_agent"] = json!(p.last_agent);
            v["needs_you"] = json!(p.needs_you);
            v["unread_replies"] = json!(p.unread_replies);
            v["open_todos"] = json!(p.open_todos);
            v["active_pulse"] = p
                .active_pulse
                .as_ref()
                .map_or(Value::Null, |pu| {
                    json!({ "agent": pu.agent, "branch": pu.branch, "status": pu.status, "updated_at": pu.updated_at, "expires_at": pu.expires_at })
                });
            list.push(v);
        }
        if filter == "pending" {
            let pending = PendingSnapshot::load(&store, None).map_err(|e| e.to_string())?;
            if let Some(block) = pending.unread_block(now) {
                let _ = write!(text, "\n\n{block}");
            }
            if let Some(block) = pending.needs_you_block(now) {
                let _ = write!(text, "\n\n{block}");
            }
            return Ok(ToolOutput::text(
                text,
                json!({
                    "filter": filter,
                    "projects": list,
                    "unread_replies": pending.unread_json(),
                    "needs_you_updates": pending.needs_you_json(),
                }),
            ));
        }
        Ok(ToolOutput::text(text, json!({ "filter": filter, "projects": list })))
    }

    fn get_feed(&self, args: &Value) -> Result<ToolOutput, String> {
        if args.get("mark_replies_read").is_some() {
            return Err("`get_feed` is strictly read-only; pass `mark_replies_read: true` to `post_update`, `reply_to_update`, or `update_project` instead.".into());
        }
        let parsed: GetFeedArgs = decode_args("get_feed", args)?;
        let limit = parsed.limit.unwrap_or(5).clamp(1, 50) as usize;
        let include_shots = parsed.include_screenshots.unwrap_or(false);
        let task = non_empty(parsed.task);
        let project_name_arg = non_empty(parsed.project);
        let project_path_arg = non_empty(parsed.project_path);
        let store = self.open_store()?;
        let Some(project) = self.resolve_project(&store, project_name_arg.as_deref(), project_path_arg.as_deref(), false)? else {
            if let Some(name) = project_name_arg.as_deref() {
                return Err(format!("no project called {name}{}", self.known_projects_hint(&store)));
            }
            let name = detect_project(&self.base(project_path_arg.as_deref())).name;
            let mut data = json!({ "project": null, "todos": [], "updates": [], "unread_replies": [] });
            let mut text = format!("{name} has no updates yet.");
            if let Some(task) = task.as_deref() {
                data["related_notes"] = json!([]);
                data["related_skills"] = self.append_task_skills(&store, task, &mut text)?;
            }
            return Ok(ToolOutput::text(text, data));
        };
        let feed = store.feed(project.id, limit, None).map_err(|e| e.to_string())?;
        let ids: Vec<i64> = feed.iter().map(|u| u.id).collect();
        let replies = store.replies_for_updates(&ids).map_err(|e| e.to_string())?;
        let todos = store.todos(project.id).map_err(|e| e.to_string())?;
        let unread = store.unread_human_replies(Some(project.id)).map_err(|e| e.to_string())?;
        let now = now_ms();
        let needs_you = store.pending_attention(project.id).map_err(|e| e.to_string())?.is_some();
        let mut text = if feed.is_empty() {
            format!("{} has no updates yet.", project.name)
        } else {
            format!("Latest {} update(s) for {}, newest first:", feed.len(), project.name)
        };
        if needs_you && let Some(pending) = store.pending_attention(project.id).map_err(|e| e.to_string())? {
            let _ = write!(text, "\n\nStatus: Needs you (open attention on update #{}).", pending.update_id);
        }
        if let Some(brief) = &project.brief {
            let _ = write!(text, "\n\nPinned brief:\n{brief}");
        }
        let mut related_notes = Vec::new();
        if let Some(task) = task.as_ref().filter(|task| task.chars().take(160).any(char::is_alphanumeric)) {
            let query: String = task.chars().take(160).collect();
            let notes = store.search_project_notes(project.id, &query, &PageFilter::default(), 3).map_err(|e| e.to_string())?;
            if !notes.is_empty() {
                text.push_str("\n\nLibrary notes for this task (open with read_library):");
            }
            for page in notes {
                let url = format!("feeder://library/{}", page.id);
                let scope = if page.project_id.is_some() { "project" } else { "shared" };
                let excerpt = page.excerpt(160);
                let _ = write!(text, "\n- #{} {} ({scope}) — {excerpt}", page.id, page.title);
                related_notes.push(json!({ "id": page.id, "title": page.title, "excerpt": excerpt, "url": url, "scope": scope }));
            }
        }
        let related_skills = match task.as_deref() {
            Some(task) => self.append_task_skills(&store, task, &mut text)?,
            None => Value::Null,
        };
        if !todos.is_empty() {
            let open_count = todos.iter().filter(|t| !t.done).count();
            let _ = write!(text, "\n\nTo-dos ({open_count} open / {} total):", todos.len());
            for t in &todos {
                let mark = if t.done { "x" } else { " " };
                let _ = write!(text, "\n- [{mark}] {} (#{})", t.title, t.id);
            }
        }
        if !unread.is_empty() {
            let _ = write!(text, "\n\nUnread human replies ({}):", unread.len());
            for r in &unread {
                let _ = write!(text, "\n- reply #{} on update #{} ({}): {}", r.id, r.update_id, ago(r.created_at, now), r.body);
            }
        }
        for u in &feed {
            let _ = write!(text, "\n\n{}", format_update_line(None, u, &replies, now));
        }
        let images = if include_shots { collect_screenshots(store.dir(), &feed) } else { Vec::new() };
        let updates: Vec<_> = feed
            .iter()
            .map(|u| {
                let mut v = update_json(u);
                v["replies"] =
                    json!(replies.iter().filter(|r| r.update_id == u.id).map(|r| reply_json(r, ReplyShape::Record)).collect::<Vec<_>>());
                v
            })
            .collect();
        let todos_json: Vec<_> = todos.iter().map(todo_json).collect();
        let unread_json: Vec<_> = unread.iter().map(|r| reply_json(r, ReplyShape::Record)).collect();
        let mut data = json!({
            "project": project_json(&project),
            "needs_you": needs_you,
            "todos": todos_json,
            "updates": updates,
            "unread_replies": unread_json,
        });
        if task.is_some() {
            data["related_notes"] = json!(related_notes);
            data["related_skills"] = related_skills;
        }
        Ok(ToolOutput { text, data, images })
    }

    fn append_task_skills(&self, store: &Store, task: &str, text: &mut String) -> Result<Value, String> {
        let query: String = task.chars().take(160).collect();
        let skills = self.skills_for_task(store, &query)?;
        if !skills.is_empty() {
            text.push_str("\n\nSkills for this task (load with read_skill):");
        }
        for skill in &skills {
            let _ = write!(text, "\n- {} ({}): {}", skill.name, skill_package(skill).label, summary(&skill.description));
        }
        Ok(json!(skills.iter().map(|skill| json!({ "name": skill.name, "package": skill_package(skill).label })).collect::<Vec<_>>()))
    }

    fn search_updates(&self, args: &Value) -> Result<ToolOutput, String> {
        let parsed: SearchUpdatesArgs = decode_args("search_updates", args)?;
        let query = non_empty(parsed.query);
        let include_archived = parsed.include_archived.unwrap_or(false);
        let limit = parsed.limit.unwrap_or(10).clamp(1, 50) as usize;
        let include_shots = parsed.include_screenshots.unwrap_or(false);
        let project_name_arg = non_empty(parsed.project);
        let project_path_arg = non_empty(parsed.project_path);
        let store = self.open_store()?;
        let pid = if project_name_arg.is_some() || project_path_arg.is_some() {
            let resolved = self.resolve_project(&store, project_name_arg.as_deref(), project_path_arg.as_deref(), false)?;
            match (project_name_arg, resolved) {
                (Some(name), None) => return Err(format!("no project called {name}{}", self.known_projects_hint(&store))),
                (_, Some(p)) => Some(p.id),
                (None, None) => return Ok(ToolOutput::text("No updates yet for this folder.".into(), json!({ "updates": [] }))),
            }
        } else {
            None
        };
        let hits = match (&query, pid) {
            (Some(q), _) => store.search_updates(q, pid, include_archived || pid.is_some(), limit).map_err(|e| e.to_string())?,
            (None, Some(id)) => store.feed(id, limit, None).map_err(|e| e.to_string())?,
            (None, None) => store.timeline(limit).map_err(|e| e.to_string())?,
        };
        let ids: Vec<i64> = hits.iter().map(|u| u.id).collect();
        let replies = store.replies_for_updates(&ids).map_err(|e| e.to_string())?;
        let projects = store.project_names().map_err(|e| e.to_string())?;
        let now = now_ms();
        let mut text = match (&query, hits.is_empty()) {
            (Some(q), true) => format!("No updates matching \"{q}\"."),
            (Some(q), false) => format!("{} match(es) for \"{q}\":", hits.len()),
            (None, true) => "No recent updates across active projects.".to_string(),
            (None, false) => format!("Latest {} update(s):", hits.len()),
        };
        let mut list = Vec::new();
        for u in &hits {
            let pname = projects.get(&u.project_id).map_or("Unknown", String::as_str);
            let _ = write!(text, "\n\n{}", format_update_line(Some(pname), u, &replies, now));
            let mut v = update_json(u);
            v["project"] = json!(pname);
            v["replies"] =
                json!(replies.iter().filter(|r| r.update_id == u.id).map(|r| reply_json(r, ReplyShape::Record)).collect::<Vec<_>>());
            list.push(v);
        }
        let images = if include_shots { collect_screenshots(store.dir(), &hits) } else { Vec::new() };
        Ok(ToolOutput { text, data: json!({ "updates": list }), images })
    }

    fn get_recent_activity(&self, args: &Value) -> Result<ToolOutput, String> {
        let parsed: GetRecentActivityArgs = decode_args("get_recent_activity", args)?;
        self.search_updates(&json!({
            "limit": parsed.limit.unwrap_or(10),
            "include_screenshots": parsed.include_screenshots.unwrap_or(false),
        }))
    }

    fn post_update(&self, args: &Value) -> Result<ToolOutput, String> {
        let parsed: PostUpdateArgs = decode_args("post_update", args)?;
        validate_body(&parsed.summary).map_err(|e| e.to_string())?;
        if let Some(kind) = secret_in(&parsed.summary) {
            return Err(format!("update summary looks like {kind} — remove the secret before saving"));
        }
        let project_name_arg = non_empty(parsed.project);
        let project_path_arg = non_empty(parsed.project_path);
        let base = self.base(project_path_arg.as_deref());
        let resolve_path = |raw: &str| {
            let p = PathBuf::from(raw);
            if p.is_absolute() { p } else { base.join(p) }
        };
        let mut seen = HashSet::new();
        let mut media_paths = Vec::new();
        let raw_paths =
            parsed.media.unwrap_or_default().into_iter().chain(parsed.screenshot_path).chain(parsed.screenshots.unwrap_or_default());
        for raw in raw_paths {
            let t = raw.trim();
            if t.is_empty() {
                continue;
            }
            let path = resolve_path(t);
            if seen.insert(path.clone()) {
                media_paths.push(path);
            }
        }
        if media_paths.len() > MAX_MEDIA_PER_UPDATE {
            return Err(format!("an update can attach at most {MAX_MEDIA_PER_UPDATE} media files (got {})", media_paths.len()));
        }

        let store = self.open_store()?;
        let helped_ids = validate_existing_pages(&store, &parsed.helped_notes.unwrap_or_default())?;
        let add_todos = validate_todo_titles(parsed.add_todos.unwrap_or_default())?;
        let complete_todos = dedup_ids(parsed.complete_todos.unwrap_or_default(), MAX_BATCH_ITEMS, "complete_todos")?;
        let flag_checked = match &parsed.flag_lesson {
            Some(lesson) => {
                if lesson.shared == Some(true) && (project_name_arg.is_some() || project_path_arg.is_some()) {
                    return Err("pass either `project`/`project_path` or `flag_lesson.shared: true`, not both".into());
                }
                let (kind, note, suggestion) = validate_flag_fields(
                    &store,
                    non_empty(lesson.kind.clone()).as_deref(),
                    &lesson.note,
                    lesson.page_id,
                    lesson.suggestion.as_deref(),
                )?;
                Some((kind, note, lesson.page_id, suggestion, lesson.shared.unwrap_or(false)))
            }
            None => None,
        };

        let existing_project = self.resolve_project(&store, project_name_arg.as_deref(), project_path_arg.as_deref(), false)?;
        let expected_pid = existing_project.as_ref().map(|p| p.id);
        if !complete_todos.is_empty() && expected_pid.is_none() {
            return Err("no matching project found for `complete_todos`; create or name the project first".into());
        }
        validate_existing_todos(&store, &complete_todos, expected_pid, "complete_todos")?;
        let project = match existing_project {
            Some(p) => p,
            None => self.resolve_project(&store, project_name_arg.as_deref(), project_path_arg.as_deref(), true)?.ok_or("no project")?,
        };

        let agent = self.resolve_agent(non_empty(parsed.agent).as_deref());
        let git_dir = git_folder(&base, project_path_arg.is_some(), project_name_arg.is_some(), project.path.as_deref());
        let meta = git_dir.as_deref().map_or_default(detect_git_meta);
        let branch = non_empty(parsed.branch).or(meta.branch);
        let diff_stat = non_empty(parsed.diff_stat).or(meta.diff_stat);
        let commit_sha = meta.commit_sha;

        let mark_read = parsed.mark_replies_read.unwrap_or(false);
        let mut added_todos = Vec::with_capacity(add_todos.len());
        let mut flagged_id = None;
        let posted = store
            .post_with(
                project.id,
                NewUpdate { agent, body: parsed.summary, screenshot: None, screenshots: media_paths, branch, diff_stat, commit_sha },
                |posted| {
                    if mark_read {
                        store.mark_project_replies_read(project.id)?;
                    }
                    for &tid in &complete_todos {
                        store.set_todo_done(tid, true)?;
                    }
                    for title in &add_todos {
                        added_todos.push(store.add_todo(project.id, title)?);
                    }
                    for &pid in &helped_ids {
                        store.mark_page_helped(pid)?;
                    }
                    if let Some((kind, note, page_id, suggestion, shared)) = flag_checked {
                        let flag = store.flag_knowledge_with_source(
                            NewFlag { kind, page_id, project_id: if shared { None } else { Some(project.id) }, note, suggestion },
                            &posted.agent,
                            Some(posted.id),
                        )?;
                        flagged_id = Some(flag.id);
                    }
                    Ok(())
                },
            )
            .map_err(|e| e.to_string())?;

        let unread = store.unread_human_replies(Some(project.id)).map_err(|e| e.to_string())?;
        let media_note = match posted.media.len() {
            0 => String::new(),
            1 => " (1 attachment)".to_string(),
            n => format!(" ({n} attachments)"),
        };
        let mut text = format!("Posted update #{} to {}'s feed as {}{media_note}.", posted.id, project.name, posted.agent);
        if !complete_todos.is_empty() {
            let _ = write!(text, " Completed {} to-do(s).", complete_todos.len());
        }
        if !added_todos.is_empty() {
            let _ = write!(text, " Added {} to-do(s).", added_todos.len());
        }
        if !helped_ids.is_empty() {
            let _ = write!(text, " Marked {} note(s) helpful.", helped_ids.len());
        }
        if let Some(fid) = flagged_id {
            let _ = write!(text, " Flagged lesson #{fid} for Curator.");
        }
        if !unread.is_empty() {
            let now = now_ms();
            let _ = write!(
                text,
                "\n\nNote: {} has {} unread human repl{}:",
                project.name,
                unread.len(),
                if unread.len() == 1 { "y" } else { "ies" }
            );
            for r in &unread {
                let _ = write!(text, "\n- reply #{} on update #{} ({}): {}", r.id, r.update_id, ago(r.created_at, now), r.body);
            }
        }
        let unread_json: Vec<_> = unread.iter().map(|r| reply_json(r, ReplyShape::Record)).collect();
        let added_json: Vec<_> = added_todos.iter().map(todo_json).collect();
        Ok(ToolOutput::text(
            text,
            json!({
                "project": project_json(&project),
                "update": update_json(&posted),
                "unread_replies": unread_json,
                "completed_todos": complete_todos,
                "added_todos": added_json,
                "helped_notes": helped_ids,
                "flagged_lesson_id": flagged_id,
            }),
        ))
    }

    fn edit_update(&self, args: &Value) -> Result<ToolOutput, String> {
        let parsed: EditUpdateArgs = decode_args("edit_update", args)?;
        let store = self.open_store()?;
        let scope = self.row_scope(&store, parsed.project, parsed.project_path)?;
        let current = store.update(parsed.id).map_err(|e| e.to_string())?.ok_or_else(|| format!("no update {}", parsed.id))?;
        deny_other_project(scope, current.project_id, "update", parsed.id)?;
        let updated = store.edit_update(parsed.id, &parsed.summary).map_err(|e| e.to_string())?;
        Ok(ToolOutput::text(format!("Updated #{}.", parsed.id), json!({ "update": update_json(&updated) })))
    }

    fn reply_to_update(&self, args: &Value) -> Result<ToolOutput, String> {
        let parsed: ReplyToUpdateArgs = decode_args("reply_to_update", args)?;
        let agent = self.resolve_agent(non_empty(parsed.agent).as_deref());
        let store = self.open_store()?;
        let scope = self.row_scope(&store, parsed.project, parsed.project_path)?;
        let update = store.update(parsed.id).map_err(|e| e.to_string())?.ok_or_else(|| format!("no update {}", parsed.id))?;
        deny_other_project(scope, update.project_id, "update", parsed.id)?;
        let reply = store.add_reply(parsed.id, &agent, false, &parsed.summary).map_err(|e| e.to_string())?;
        let marked_read = if parsed.mark_replies_read.unwrap_or(true) {
            store.mark_update_replies_read(parsed.id).map_err(|e| e.to_string())?
        } else {
            0
        };
        let text = if marked_read > 0 {
            format!(
                "Replied (#{}) to update #{} as {} (marked {marked_read} human repl{} read).",
                reply.id,
                parsed.id,
                reply.author,
                if marked_read == 1 { "y" } else { "ies" }
            )
        } else {
            format!("Replied (#{}) to update #{} as {}.", reply.id, parsed.id, reply.author)
        };
        Ok(ToolOutput::text(text, json!({ "reply": reply_json(&reply, ReplyShape::Record), "marked_replies_read": marked_read })))
    }

    fn update_project(&self, args: &Value) -> Result<ToolOutput, String> {
        let parsed: UpdateProjectArgs = decode_args("update_project", args)?;
        let project_name_arg = non_empty(parsed.project);
        let project_path_arg = non_empty(parsed.project_path);
        let agent = self.resolve_agent(non_empty(parsed.agent).as_deref());
        let add_todos = validate_todo_titles(parsed.add_todos.unwrap_or_default())?;
        let complete_todos = dedup_ids(parsed.complete_todos.unwrap_or_default(), MAX_BATCH_ITEMS, "complete_todos")?;
        let reopen_todos = dedup_ids(parsed.reopen_todos.unwrap_or_default(), MAX_BATCH_ITEMS, "reopen_todos")?;
        let mark_reply_ids = dedup_ids(parsed.mark_reply_ids.unwrap_or_default(), MAX_REPLY_IDS, "mark_reply_ids")?;
        if complete_todos.iter().any(|id| reopen_todos.contains(id)) {
            return Err("do not pass the same to-do ID in both `complete_todos` and `reopen_todos`".into());
        }
        let clear_brief = parsed.clear_brief.unwrap_or(false);
        if clear_brief && parsed.brief.is_some() {
            return Err("pass either `brief` or `clear_brief: true`, not both".into());
        }
        let validated_brief = match &parsed.brief {
            Some(raw) => {
                let text = raw.trim().to_string();
                if text.is_empty() {
                    return Err("pass non-empty `brief` text or set `clear_brief: true`".into());
                }
                if let Some(what) = secret_in(&text) {
                    return Err(format!("brief looks like {what} — remove the secret before saving"));
                }
                Some(text)
            }
            None => None,
        };
        if parsed.dismiss_attention == Some(true) && parsed.dismiss_update_id.is_some() {
            return Err("pass either `dismiss_attention: true` or `dismiss_update_id`, not both".into());
        }
        let pulse_plan = match &parsed.pulse {
            Some(pulse) if pulse.clear.unwrap_or(false) => Some(None),
            Some(pulse) => {
                let status = validate_pulse_status(pulse.status.clone())?;
                Some(Some((status, non_empty(pulse.branch.clone()), pulse.ttl_seconds.unwrap_or(120).clamp(5, 3600))))
            }
            None => None,
        };

        let dismiss_project = parsed.dismiss_attention.unwrap_or(false);
        let mark_project_read = parsed.mark_replies_read.unwrap_or(false);
        let has_any_action = pulse_plan.is_some()
            || validated_brief.is_some()
            || clear_brief
            || dismiss_project
            || parsed.dismiss_update_id.is_some()
            || mark_project_read
            || !mark_reply_ids.is_empty()
            || !add_todos.is_empty()
            || !complete_todos.is_empty()
            || !reopen_todos.is_empty();
        if !has_any_action {
            return Err("pass at least one update field: `pulse`, `brief`, `clear_brief`, `dismiss_attention`, `dismiss_update_id`, `mark_replies_read`, `mark_reply_ids`, `add_todos`, `complete_todos`, or `reopen_todos`".into());
        }

        let store = self.open_store()?;
        let dismissed_update = match parsed.dismiss_update_id {
            Some(uid) => Some(store.update(uid).map_err(|e| e.to_string())?.ok_or_else(|| format!("no update {uid}"))?),
            None => None,
        };
        let needs_project_create = matches!(pulse_plan, Some(Some(_))) || validated_brief.is_some() || !add_todos.is_empty();
        let needs_project_existing = matches!(pulse_plan, Some(None)) || clear_brief || dismiss_project || mark_project_read;
        let explicit_project_scope = project_name_arg.is_some() || project_path_arg.is_some();
        let resolved_existing = if needs_project_create || needs_project_existing || explicit_project_scope {
            self.resolve_project(&store, project_name_arg.as_deref(), project_path_arg.as_deref(), false)?
        } else {
            None
        };
        if !needs_project_create && (needs_project_existing || explicit_project_scope) && resolved_existing.is_none() {
            return Err(format!("no matching project found{}", self.known_projects_hint(&store)));
        }
        let has_id_references =
            dismissed_update.is_some() || !complete_todos.is_empty() || !reopen_todos.is_empty() || !mark_reply_ids.is_empty();
        if explicit_project_scope && resolved_existing.is_none() && has_id_references {
            return Err(format!("no matching project found{}", self.known_projects_hint(&store)));
        }
        let explicit_project_id = if explicit_project_scope { resolved_existing.as_ref().map(|p| p.id) } else { None };
        let scope_pid = resolve_changed_ids_scope(
            &store,
            explicit_project_id,
            dismissed_update.as_ref(),
            &complete_todos,
            &reopen_todos,
            &mark_reply_ids,
        )?;
        if has_id_references && scope_pid.is_none() {
            return Err("pass `project` or `project_path` when changing ids".into());
        }
        validate_existing_todos(&store, &complete_todos, scope_pid, "complete_todos")?;
        validate_existing_todos(&store, &reopen_todos, scope_pid, "reopen_todos")?;
        let project_opt = match scope_pid {
            Some(pid) => Some(match resolved_existing {
                Some(p) if p.id == pid => p,
                _ => store.project(pid).map_err(|e| e.to_string())?.ok_or_else(|| format!("no project {pid}"))?,
            }),
            None => match resolved_existing {
                Some(p) => Some(p),
                None if needs_project_create => Some(
                    self.resolve_project(&store, project_name_arg.as_deref(), project_path_arg.as_deref(), true)?.ok_or("no project")?,
                ),
                None => None,
            },
        };
        let pulse_branch = match (&pulse_plan, &project_opt) {
            (Some(Some((_, branch_override, _))), Some(proj)) => {
                let base = self.base(project_path_arg.as_deref());
                let git_dir = git_folder(&base, project_path_arg.is_some(), project_name_arg.is_some(), proj.path.as_deref());
                let meta = git_dir.as_deref().map_or_default(detect_git_meta);
                branch_override.clone().or(meta.branch)
            }
            _ => None,
        };

        let outcome = store
            .in_transaction(|store| {
                let mut summary_parts = Vec::new();
                let mut pulse_json = Value::Null;
                if let (Some(plan), Some(proj)) = (&pulse_plan, &project_opt) {
                    match plan {
                        None => {
                            store.clear_pulse(proj.id, &agent)?;
                            summary_parts.push(format!("Cleared live pulse for {} ({agent}).", proj.name));
                            pulse_json = json!({ "cleared": true, "agent": agent });
                        }
                        Some((status, _, ttl_secs)) => {
                            let ttl_ms = (*ttl_secs * 1000) as i64;
                            let pulse = store.set_pulse(proj.id, &agent, pulse_branch.as_deref(), status, ttl_ms)?;
                            summary_parts.push(format!("Pulse active on {} ({}): {}.", proj.name, pulse.agent, pulse.status));
                            pulse_json = json!({
                                "agent": pulse.agent,
                                "branch": pulse.branch,
                                "status": pulse.status,
                                "updated_at": pulse.updated_at,
                                "expires_at": pulse.expires_at,
                            });
                        }
                    }
                }
                if let Some(proj) = &project_opt {
                    if let Some(brief) = &validated_brief {
                        store.set_project_brief(proj.id, Some(brief))?;
                        summary_parts.push(format!("Updated pinned brief for {}.", proj.name));
                    } else if clear_brief {
                        store.set_project_brief(proj.id, None)?;
                        summary_parts.push(format!("Cleared pinned brief for {}.", proj.name));
                    }
                    if dismiss_project {
                        let dismissed = store.dismiss_project_attention(proj.id)?;
                        summary_parts.push(if dismissed {
                            format!("Dismissed Needs you for {}.", proj.name)
                        } else {
                            format!("{} had no updates to dismiss.", proj.name)
                        });
                    }
                    if mark_project_read {
                        store.mark_project_replies_read(proj.id)?;
                        summary_parts.push(format!("Marked unread replies for {} as read.", proj.name));
                    }
                }
                if let Some(uid) = parsed.dismiss_update_id {
                    store.dismiss_attention(uid)?;
                    summary_parts.push(format!("Dismissed Needs you on update #{uid}."));
                }
                if !mark_reply_ids.is_empty() {
                    store.mark_replies_read(&mark_reply_ids)?;
                    summary_parts.push(format!(
                        "Marked {} repl{} as read.",
                        mark_reply_ids.len(),
                        if mark_reply_ids.len() == 1 { "y" } else { "ies" }
                    ));
                }
                let mut added_todos = Vec::new();
                if let Some(proj) = &project_opt {
                    for title in &add_todos {
                        added_todos.push(store.add_todo(proj.id, title)?);
                    }
                }
                if !added_todos.is_empty() {
                    summary_parts.push(format!("Added {} to-do(s).", added_todos.len()));
                }
                for &tid in &complete_todos {
                    store.set_todo_done(tid, true)?;
                }
                if !complete_todos.is_empty() {
                    summary_parts.push(format!("Completed {} to-do(s).", complete_todos.len()));
                }
                for &tid in &reopen_todos {
                    store.set_todo_done(tid, false)?;
                }
                if !reopen_todos.is_empty() {
                    summary_parts.push(format!("Reopened {} to-do(s).", reopen_todos.len()));
                }
                Ok(ProjectUpdateOutcome {
                    summary_parts,
                    pulse: pulse_json,
                    added_todos,
                    completed_todos: complete_todos,
                    reopened_todos: reopen_todos,
                })
            })
            .map_err(|e| e.to_string())?;
        let refreshed_project = match &project_opt {
            Some(p) => store.project(p.id).map_err(|e| e.to_string())?.map(|proj| project_json(&proj)),
            None => None,
        };
        let added_json: Vec<_> = outcome.added_todos.iter().map(todo_json).collect();
        Ok(ToolOutput::text(
            outcome.summary_parts.join(" "),
            json!({
                "project": refreshed_project.unwrap_or(Value::Null),
                "pulse": outcome.pulse,
                "added_todos": added_json,
                "completed_todos": outcome.completed_todos,
                "reopened_todos": outcome.reopened_todos,
                "marked_reply_ids": mark_reply_ids,
                "dismissed_update_id": parsed.dismiss_update_id,
            }),
        ))
    }

    fn delete_item(&self, args: &Value) -> Result<ToolOutput, String> {
        let parsed: DeleteItemArgs = decode_args("delete_item", args)?;
        let store = self.open_store()?;
        let scope = self.row_scope(&store, parsed.project, parsed.project_path)?;
        match parsed.kind {
            DeleteKind::Update => {
                let update = store.update(parsed.id).map_err(|e| e.to_string())?.ok_or_else(|| format!("no update {}", parsed.id))?;
                deny_other_project(scope, update.project_id, "update", parsed.id)?;
                store.delete_update(parsed.id).map_err(|e| e.to_string())?;
                Ok(ToolOutput::text(format!("Deleted update #{}.", parsed.id), json!({ "kind": "update", "deleted": parsed.id })))
            }
            DeleteKind::Todo => {
                let todo = store.todo(parsed.id).map_err(|e| e.to_string())?.ok_or_else(|| format!("no to-do {}", parsed.id))?;
                deny_other_project(scope, todo.project_id, "to-do", parsed.id)?;
                store.delete_todo(parsed.id).map_err(|e| e.to_string())?;
                Ok(ToolOutput::text(format!("Deleted to-do #{}.", parsed.id), json!({ "kind": "todo", "deleted": parsed.id })))
            }
        }
    }

    fn legacy_get_pending_decisions(&self, args: &Value) -> Result<ToolOutput, String> {
        let parsed: LegacyPendingArgs = decode_args("get_pending_decisions", args)?;
        let store = self.open_store()?;
        let project_name_arg = non_empty(parsed.project);
        let project_path_arg = non_empty(parsed.project_path);
        let scope_project = if project_name_arg.is_some() || project_path_arg.is_some() {
            self.resolve_project(&store, project_name_arg.as_deref(), project_path_arg.as_deref(), false)?
        } else {
            None
        };
        let pid = scope_project.as_ref().map(|p| p.id);
        let pending = PendingSnapshot::load(&store, pid).map_err(|e| e.to_string())?;
        if parsed.mark_read.unwrap_or(false) && !pending.unread.is_empty() {
            let rids: Vec<i64> = pending.unread.iter().map(|r| r.id).collect();
            store.mark_replies_read(&rids).map_err(|e| e.to_string())?;
        }
        let text = pending.text(now_ms());
        Ok(ToolOutput::text(text, json!({ "unread_replies": pending.unread_json(), "needs_you_updates": pending.needs_you_json() })))
    }

    fn legacy_dismiss_attention(&self, args: &Value) -> Result<ToolOutput, String> {
        let parsed: LegacyDismissArgs = decode_args("dismiss_attention", args)?;
        let store = self.open_store()?;
        if let Some(id) = parsed.id {
            let scope = self.row_scope(&store, parsed.project, parsed.project_path)?;
            let update = store.update(id).map_err(|e| e.to_string())?.ok_or_else(|| format!("no update {id}"))?;
            deny_other_project(scope, update.project_id, "update", id)?;
            store.dismiss_attention(id).map_err(|e| e.to_string())?;
            return Ok(ToolOutput::text(format!("Dismissed Needs you on update #{id}."), json!({ "dismissed_id": id })));
        }
        let project_name_arg = non_empty(parsed.project);
        let project_path_arg = non_empty(parsed.project_path);
        let Some(project) = self.resolve_project(&store, project_name_arg.as_deref(), project_path_arg.as_deref(), false)? else {
            return Err("no matching project found; pass `id` or a valid `project`/`project_path`".into());
        };
        let dismissed = store.dismiss_project_attention(project.id).map_err(|e| e.to_string())?;
        let text = if dismissed {
            format!("Dismissed Needs you for {}.", project.name)
        } else {
            format!("{} has no updates to dismiss.", project.name)
        };
        Ok(ToolOutput::text(text, json!({ "project": project_json(&project), "dismissed": dismissed })))
    }

    fn legacy_mark_replies_read(&self, args: &Value) -> Result<ToolOutput, String> {
        let parsed: LegacyMarkRepliesReadArgs = decode_args("mark_replies_read", args)?;
        let store = self.open_store()?;
        if let Some(ids) = parsed.ids {
            let scope = self.row_scope(&store, parsed.project, parsed.project_path)?;
            for &id in &ids {
                let reply = store.reply(id).map_err(|e| e.to_string())?.ok_or_else(|| format!("no reply {id}"))?;
                deny_other_project(scope, reply.project_id, "reply", id)?;
            }
            store.mark_replies_read(&ids).map_err(|e| e.to_string())?;
            return Ok(ToolOutput::text(
                format!("Marked {} repl{} as read.", ids.len(), if ids.len() == 1 { "y" } else { "ies" }),
                json!({ "marked_ids": ids }),
            ));
        }
        let project_name_arg = non_empty(parsed.project);
        let project_path_arg = non_empty(parsed.project_path);
        let Some(project) = self.resolve_project(&store, project_name_arg.as_deref(), project_path_arg.as_deref(), false)? else {
            return Err("no matching project found; pass `ids` or a valid `project`/`project_path`".into());
        };
        store.mark_project_replies_read(project.id).map_err(|e| e.to_string())?;
        Ok(ToolOutput::text(format!("Marked unread replies for {} as read.", project.name), json!({ "project": project_json(&project) })))
    }

    fn legacy_set_project_brief(&self, args: &Value) -> Result<ToolOutput, String> {
        let parsed: LegacyBriefArgs = decode_args("set_project_brief", args)?;
        let clear = parsed.clear.unwrap_or(false);
        let project_name_arg = non_empty(parsed.project);
        let project_path_arg = non_empty(parsed.project_path);
        let store = self.open_store()?;
        let project =
            self.resolve_project(&store, project_name_arg.as_deref(), project_path_arg.as_deref(), !clear)?.ok_or("no project")?;
        let brief = if clear {
            None
        } else {
            let text = non_empty(parsed.brief).ok_or("pass `brief` text or set `clear: true`")?;
            Some(text)
        };
        store.set_project_brief(project.id, brief.as_deref()).map_err(|e| e.to_string())?;
        let updated = store.project(project.id).map_err(|e| e.to_string())?.ok_or("project vanished")?;
        let text = match &updated.brief {
            Some(b) => format!("Updated pinned brief for {}:\n{b}", updated.name),
            None => format!("Cleared pinned brief for {}.", updated.name),
        };
        Ok(ToolOutput::text(text, json!({ "project": project_json(&updated) })))
    }

    fn legacy_pulse(&self, args: &Value) -> Result<ToolOutput, String> {
        let parsed: LegacyPulseArgs = decode_args("pulse", args)?;
        let clear = parsed.clear.unwrap_or(false);
        let project_name_arg = non_empty(parsed.project);
        let project_path_arg = non_empty(parsed.project_path);
        let agent = self.resolve_agent(non_empty(parsed.agent).as_deref());
        let store = self.open_store()?;
        let project =
            self.resolve_project(&store, project_name_arg.as_deref(), project_path_arg.as_deref(), !clear)?.ok_or("no project")?;
        if clear {
            store.clear_pulse(project.id, &agent).map_err(|e| e.to_string())?;
            return Ok(ToolOutput::text(
                format!("Cleared live pulse for {} ({agent}).", project.name),
                json!({ "cleared": true, "project": project_json(&project), "agent": agent }),
            ));
        }
        let status = validate_pulse_status(parsed.status)?;
        let git_dir = git_folder(
            &self.base(project_path_arg.as_deref()),
            project_path_arg.is_some(),
            project_name_arg.is_some(),
            project.path.as_deref(),
        );
        let meta = git_dir.as_deref().map_or_default(detect_git_meta);
        let branch = non_empty(parsed.branch).or(meta.branch);
        let ttl_secs = parsed.ttl_seconds.unwrap_or(120).clamp(5, 3600);
        let ttl_ms = (ttl_secs * 1000) as i64;
        let pulse = store.set_pulse(project.id, &agent, branch.as_deref(), &status, ttl_ms).map_err(|e| e.to_string())?;
        Ok(ToolOutput::text(
            format!("Pulse active on {} ({}): {}", project.name, pulse.agent, pulse.status),
            json!({
                "project": project_json(&project),
                "pulse": {
                    "agent": pulse.agent,
                    "branch": pulse.branch,
                    "status": pulse.status,
                    "updated_at": pulse.updated_at,
                    "expires_at": pulse.expires_at,
                }
            }),
        ))
    }

    fn legacy_list_todos(&self, args: &Value) -> Result<ToolOutput, String> {
        let parsed: LegacyListTodosArgs = decode_args("list_todos", args)?;
        let open_only = parsed.open_only.unwrap_or(false);
        let project_name_arg = non_empty(parsed.project);
        let project_path_arg = non_empty(parsed.project_path);
        let store = self.open_store()?;
        let Some(project) = self.resolve_project(&store, project_name_arg.as_deref(), project_path_arg.as_deref(), false)? else {
            let name = detect_project(&self.base(project_path_arg.as_deref())).name;
            return Ok(ToolOutput::text(format!("{name} has no to-dos."), json!({ "project": null, "todos": [] })));
        };
        let mut todos = store.todos(project.id).map_err(|e| e.to_string())?;
        if open_only {
            todos.retain(|t| !t.done);
        }
        let text = if todos.is_empty() {
            format!("{} has no{} to-dos.", project.name, if open_only { " open" } else { "" })
        } else {
            let mut out = format!("To-dos for {} ({}):", project.name, todos.len());
            for t in &todos {
                let mark = if t.done { "x" } else { " " };
                let _ = write!(out, "\n- [{mark}] {} (#{})", t.title, t.id);
            }
            out
        };
        let todos_json: Vec<_> = todos.iter().map(todo_json).collect();
        Ok(ToolOutput::text(text, json!({ "project": project_json(&project), "todos": todos_json })))
    }

    fn legacy_add_todo(&self, args: &Value) -> Result<ToolOutput, String> {
        let parsed: LegacyAddTodoArgs = decode_args("add_todo", args)?;
        let project_name_arg = non_empty(parsed.project);
        let project_path_arg = non_empty(parsed.project_path);
        let store = self.open_store()?;
        let project = self.resolve_project(&store, project_name_arg.as_deref(), project_path_arg.as_deref(), true)?.ok_or("no project")?;
        let todo = store.add_todo(project.id, &parsed.title).map_err(|e| e.to_string())?;
        Ok(ToolOutput::text(
            format!("Added to-do #{} to {}: {}", todo.id, project.name, todo.title),
            json!({ "project": project_json(&project), "todo": todo_json(&todo) }),
        ))
    }

    fn legacy_toggle_todo(&self, args: &Value) -> Result<ToolOutput, String> {
        let parsed: LegacyToggleTodoArgs = decode_args("toggle_todo", args)?;
        let store = self.open_store()?;
        let done = match parsed.done {
            Some(explicit) => explicit,
            None => !store.todo(parsed.id).map_err(|e| e.to_string())?.ok_or_else(|| format!("no to-do {}", parsed.id))?.done,
        };
        let todo = store.set_todo_done(parsed.id, done).map_err(|e| e.to_string())?;
        let state = if todo.done { "Completed" } else { "Reopened" };
        Ok(ToolOutput::text(format!("{state} to-do #{}: {}", todo.id, todo.title), json!({ "todo": todo_json(&todo) })))
    }

    fn legacy_delete_todo(&self, args: &Value) -> Result<ToolOutput, String> {
        let parsed: LegacyIdArgs = decode_args("delete_todo", args)?;
        let store = self.open_store()?;
        store.delete_todo(parsed.id).map_err(|e| e.to_string())?;
        Ok(ToolOutput::text(format!("Deleted to-do #{}.", parsed.id), json!({ "deleted": parsed.id })))
    }

    fn legacy_delete_update(&self, args: &Value) -> Result<ToolOutput, String> {
        let parsed: LegacyIdArgs = decode_args("delete_update", args)?;
        let store = self.open_store()?;
        store.delete_update(parsed.id).map_err(|e| e.to_string())?;
        Ok(ToolOutput::text(format!("Deleted update #{}.", parsed.id), json!({ "deleted": parsed.id })))
    }
}

fn format_update_line(project: Option<&str>, u: &FeedUpdate, replies: &[Reply], now: i64) -> String {
    let branch = u.branch.as_deref().map_or_default(|b| format!(" · {b}"));
    let diff = u.diff_stat.as_deref().map_or_default(|d| format!(" · {d}"));
    let header = match project {
        Some(p) => format!("── {p} · {} · {}{branch}{diff} (#{})", u.agent, ago(u.created_at, now), u.id),
        None => format!("── {} · {}{branch}{diff} (#{})", u.agent, ago(u.created_at, now), u.id),
    };
    let mut out = format!("{header}\n{}", u.body);
    for line in media_lines(u) {
        let _ = write!(out, "\n{line}");
    }
    for r in replies.iter().filter(|r| r.update_id == u.id) {
        let badge = if r.from_human && r.read_at.is_none() { " [unread]" } else { "" };
        let _ = write!(out, "\n  ↳ {} ({}){badge}: {}", r.author, ago(r.created_at, now), r.body);
    }
    out
}

fn collect_screenshots(store_dir: &Path, updates: &[FeedUpdate]) -> Vec<ImageBlock> {
    let Ok(media_root) = store_dir.join("media").canonicalize() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut total_bytes = 0usize;
    for u in updates {
        let paths: Vec<&Path> = if !u.media.is_empty() {
            u.media.iter().map(|m| m.path.as_path()).collect()
        } else {
            u.screenshot.as_deref().into_iter().collect()
        };
        for path in paths {
            let remaining = MAX_INLINE_SCREENSHOT_TOTAL_BYTES.saturating_sub(total_bytes);
            if out.len() >= MAX_INLINE_SCREENSHOTS || remaining == 0 {
                return out;
            }
            if let Some((block, size)) = read_image_block(&media_root, path, remaining) {
                total_bytes += size;
                out.push(block);
            }
        }
    }
    out
}

fn read_image_block(media_root: &Path, path: &Path, max_total_remaining: usize) -> Option<(ImageBlock, usize)> {
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    let mime_type = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => return None,
    };
    let link_meta = std::fs::symlink_metadata(path).ok()?;
    if link_meta.file_type().is_symlink() || !link_meta.is_file() {
        return None;
    }
    let canon = path.canonicalize().ok()?;
    if !canon.starts_with(media_root) {
        return None;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let file = opts.open(&canon).ok()?;
    let meta = file.metadata().ok()?;
    let cap = MAX_INLINE_SCREENSHOT_BYTES.min(u64::try_from(max_total_remaining).unwrap_or(u64::MAX));
    if !meta.is_file() || meta.len() > cap {
        return None;
    }
    let mut bytes = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    file.take(cap + 1).read_to_end(&mut bytes).ok()?;
    if (bytes.len() as u64) > cap {
        return None;
    }
    let raw_len = bytes.len();
    Some((ImageBlock { data_base64: base64_encode(&bytes), mime_type }, raw_len))
}

pub(super) fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(chunk.get(1).copied().unwrap_or(0));
        let b2 = u32::from(chunk.get(2).copied().unwrap_or(0));
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 0x3f) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 0x3f) as usize] as char } else { '=' });
    }
    out
}

fn list_projects_schema() -> Value {
    json!({
        "description": "List projects with update counts, unread replies, to-dos, pulses and attention. Pass `filter: \"pending\"` for unread replies and open Decision/Blocked updates.",
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "filter": {
                    "type": "string",
                    "enum": ["active", "pending", "archived", "all"]
                },
                "include_archived": { "type": "boolean" }
            }
        },
        "annotations": ann_read_only()
    })
}

fn get_feed_schema() -> Value {
    json!({
        "description": "Read a project's latest updates, brief, to-dos and unread replies. Pass `task` for matching Library notes and skills.",
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "project": project_schema(),
                "project_path": project_path_schema(),
                "task": { "type": "string", "maxLength": 160, "description": "Task keywords." },
                "limit": { "type": "integer", "minimum": 1, "maximum": 50, "description": "Default 5." },
                "include_screenshots": { "type": "boolean", "description": "Inline images, 4 MB total." }
            }
        },
        "annotations": ann_read_only()
    })
}

fn search_updates_schema() -> Value {
    json!({
        "description": "Search updates across or within projects. Omit `query` for recent activity.",
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "query": { "type": "string" },
                "project": project_schema(),
                "project_path": project_path_schema(),
                "include_archived": { "type": "boolean" },
                "limit": { "type": "integer", "minimum": 1, "maximum": 50, "description": "Default 10." },
                "include_screenshots": { "type": "boolean" }
            }
        },
        "annotations": ann_read_only()
    })
}

fn post_update_schema() -> Value {
    json!({
        "description": "Post a 1-3 block Markdown update (<= 900 chars: Done / Why / Next) to a project feed. Can clear replies, update to-dos and flag a lesson.",
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "summary": { "type": "string", "description": "1-3 Markdown blocks (<= 900 chars)." },
                "project": project_schema(),
                "project_path": project_path_schema(),
                "agent": { "type": "string" },
                "branch": { "type": "string" },
                "diff_stat": { "type": "string" },
                "media": {
                    "type": "array",
                    "items": { "type": "string" },
                    "maxItems": MAX_MEDIA_PER_UPDATE,
                    "description": "Up to 8 screenshot/clip paths."
                },
                "mark_replies_read": { "type": "boolean" },
                "helped_notes": { "type": "array", "items": { "type": "integer" }, "maxItems": MAX_BATCH_ITEMS },
                "complete_todos": { "type": "array", "items": { "type": "integer" }, "maxItems": MAX_BATCH_ITEMS },
                "add_todos": { "type": "array", "items": { "type": "string" }, "maxItems": MAX_BATCH_ITEMS },
                "flag_lesson": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "kind": { "type": "string", "enum": ["missing", "wrong", "outdated"] },
                        "note": { "type": "string" },
                        "page_id": { "type": "integer" },
                        "suggestion": { "type": "string", "description": "Full Markdown draft (<= 10,000 chars)." },
                        "shared": { "type": "boolean" }
                    },
                    "required": ["note"]
                }
            },
            "required": ["summary"]
        },
        "annotations": ann_local_write()
    })
}

fn reply_to_update_schema() -> Value {
    json!({
        "description": "Post an agent reply on an update and mark unread human replies on that update read by default.",
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "id": { "type": "integer" },
                "summary": { "type": "string" },
                "agent": { "type": "string" },
                "mark_replies_read": { "type": "boolean", "description": "Default true." },
                "project": project_schema(),
                "project_path": project_path_schema()
            },
            "required": ["id", "summary"]
        },
        "annotations": ann_local_write()
    })
}

fn edit_update_schema() -> Value {
    json!({
        "description": "Replace an update's Markdown body by ID.",
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "id": { "type": "integer" },
                "summary": { "type": "string" },
                "project": project_schema(),
                "project_path": project_path_schema()
            },
            "required": ["id", "summary"]
        },
        "annotations": ann_local_idempotent()
    })
}

fn update_project_schema() -> Value {
    json!({
        "description": "Batch pulse, brief, attention, reply acks and checklist updates for a project.",
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "project": project_schema(),
                "project_path": project_path_schema(),
                "agent": { "type": "string" },
                "pulse": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "status": { "type": "string" },
                        "branch": { "type": "string" },
                        "ttl_seconds": { "type": "integer", "minimum": 5, "maximum": 3600 },
                        "clear": { "type": "boolean" }
                    }
                },
                "brief": { "type": "string", "description": "Pinned Goal/Focus (<= 600 chars)." },
                "clear_brief": { "type": "boolean" },
                "dismiss_attention": { "type": "boolean" },
                "dismiss_update_id": { "type": "integer" },
                "mark_replies_read": { "type": "boolean" },
                "mark_reply_ids": { "type": "array", "items": { "type": "integer" }, "maxItems": MAX_REPLY_IDS },
                "add_todos": { "type": "array", "items": { "type": "string" }, "maxItems": MAX_BATCH_ITEMS },
                "complete_todos": { "type": "array", "items": { "type": "integer" }, "maxItems": MAX_BATCH_ITEMS },
                "reopen_todos": { "type": "array", "items": { "type": "integer" }, "maxItems": MAX_BATCH_ITEMS }
            }
        },
        "annotations": ann_local_write()
    })
}

fn delete_item_schema() -> Value {
    json!({
        "description": "Delete a Feed update and its media, or a to-do.",
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "kind": { "type": "string", "enum": ["update", "todo"] },
                "id": { "type": "integer" },
                "project": project_schema(),
                "project_path": project_path_schema()
            },
            "required": ["kind", "id"]
        },
        "annotations": ann_destructive()
    })
}

pub(super) struct FeedTool {
    pub name: &'static str,
    pub hidden: bool,
    pub(super) schema: Option<fn() -> Value>,
    call: fn(&Server, &Value) -> Result<ToolOutput, String>,
}

pub(super) const FEED_TOOLS: &[FeedTool] = &[
    FeedTool { name: "list_projects", hidden: false, schema: Some(list_projects_schema), call: |s, a| s.list_projects(a) },
    FeedTool { name: "get_feed", hidden: false, schema: Some(get_feed_schema), call: |s, a| s.get_feed(a) },
    FeedTool { name: "search_updates", hidden: false, schema: Some(search_updates_schema), call: |s, a| s.search_updates(a) },
    FeedTool { name: "post_update", hidden: false, schema: Some(post_update_schema), call: |s, a| s.post_update(a) },
    FeedTool { name: "reply_to_update", hidden: false, schema: Some(reply_to_update_schema), call: |s, a| s.reply_to_update(a) },
    FeedTool { name: "edit_update", hidden: false, schema: Some(edit_update_schema), call: |s, a| s.edit_update(a) },
    FeedTool { name: "update_project", hidden: false, schema: Some(update_project_schema), call: |s, a| s.update_project(a) },
    FeedTool { name: "delete_item", hidden: false, schema: Some(delete_item_schema), call: |s, a| s.delete_item(a) },
    FeedTool { name: "get_recent_activity", hidden: true, schema: None, call: |s, a| s.get_recent_activity(a) },
    FeedTool { name: "get_pending_decisions", hidden: true, schema: None, call: |s, a| s.legacy_get_pending_decisions(a) },
    FeedTool { name: "dismiss_attention", hidden: true, schema: None, call: |s, a| s.legacy_dismiss_attention(a) },
    FeedTool { name: "mark_replies_read", hidden: true, schema: None, call: |s, a| s.legacy_mark_replies_read(a) },
    FeedTool { name: "set_project_brief", hidden: true, schema: None, call: |s, a| s.legacy_set_project_brief(a) },
    FeedTool { name: "pulse", hidden: true, schema: None, call: |s, a| s.legacy_pulse(a) },
    FeedTool { name: "list_todos", hidden: true, schema: None, call: |s, a| s.legacy_list_todos(a) },
    FeedTool { name: "add_todo", hidden: true, schema: None, call: |s, a| s.legacy_add_todo(a) },
    FeedTool { name: "toggle_todo", hidden: true, schema: None, call: |s, a| s.legacy_toggle_todo(a) },
    FeedTool { name: "delete_todo", hidden: true, schema: None, call: |s, a| s.legacy_delete_todo(a) },
    FeedTool { name: "delete_update", hidden: true, schema: None, call: |s, a| s.legacy_delete_update(a) },
];

pub(super) fn tools() -> Vec<Value> {
    FEED_TOOLS
        .iter()
        .filter(|tool| !tool.hidden)
        .filter_map(|tool| {
            let schema = tool.schema?;
            let mut value = schema();
            value["name"] = json!(tool.name);
            Some(value)
        })
        .collect()
}

pub(super) fn has_tool(name: &str) -> bool {
    FEED_TOOLS.iter().any(|tool| tool.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use feeder_core::{MAX_PULSE_CHARS, MAX_TODO_CHARS, MediaAttachment};

    fn feed_update(id: i64) -> FeedUpdate {
        FeedUpdate {
            id,
            project_id: 1,
            agent: "Codex".into(),
            body: "Done: shipped".into(),
            screenshot: None,
            media_w: None,
            media_h: None,
            media: Vec::new(),
            branch: None,
            created_at: 0,
            diff_stat: None,
            commit_sha: None,
            attention_dismissed_at: None,
            via: None,
        }
    }

    fn server_with_store(dir: &TempDir) -> Server {
        let store = dir.path().join("store");
        std::fs::create_dir_all(&store).unwrap();
        Server::new(None, dir.path().to_path_buf(), Some(store))
    }

    fn error(server: &Server, name: &str, args: &Value) -> String {
        server.feed_call(name, args).err().unwrap_or_else(|| panic!("{name} unexpectedly accepted {args}"))
    }

    fn pending_fixture(dir: &TempDir) -> Server {
        let store_dir = dir.path().join("store");
        {
            let store = Store::open(&store_dir).unwrap();
            let orbit = store.project_named("Orbit", None).unwrap();
            let replied =
                store.post(orbit.id, NewUpdate { agent: "Codex".into(), body: "Done: shipped.".into(), ..NewUpdate::default() }).unwrap();
            store.add_reply(replied.id, "You", true, "Ship it today").unwrap();
            let vega = store.project_named("Vega", None).unwrap();
            store.post(vega.id, NewUpdate { agent: "Codex".into(), body: PENDING_BODY.into(), ..NewUpdate::default() }).unwrap();
        }
        Server::new(None, dir.path().to_path_buf(), Some(store_dir))
    }

    const PENDING_BODY: &str = "Done: work.\n\nDecision needed: ship?";

    fn attachment(id: i64, position: usize, path: PathBuf) -> MediaAttachment {
        MediaAttachment { id, update_id: 1, position, path, width: None, height: None, caption: None }
    }

    #[test]
    fn todo_titles_are_normalised_batched_and_length_checked() {
        let titles = vec!["  Fix   the   build ".to_string(), "Ship it".to_string()];
        assert_eq!(validate_todo_titles(titles).unwrap(), vec!["Fix the build", "Ship it"]);

        assert_eq!(validate_todo_titles(vec!["   ".into()]).unwrap_err(), "to-do cannot be empty");

        let overlong = "x".repeat(MAX_TODO_CHARS + 1);
        let err = validate_todo_titles(vec![overlong]).unwrap_err();
        assert!(err.contains(&format!("{} characters", MAX_TODO_CHARS + 1)), "{err}");

        let err = validate_todo_titles(vec![String::new(); MAX_BATCH_ITEMS + 1]).unwrap_err();
        assert!(err.contains(&format!("at most {MAX_BATCH_ITEMS} to-dos")), "{err}");
    }

    #[test]
    fn pulse_status_defaults_trims_and_rejects_secrets() {
        assert_eq!(validate_pulse_status(None).unwrap(), "Working");
        assert_eq!(validate_pulse_status(Some("   ".into())).unwrap(), "Working");
        assert_eq!(validate_pulse_status(Some("  Running tests  ".into())).unwrap(), "Running tests");

        let err = validate_pulse_status(Some("push with ghp_abcdefghijklmnop".into())).unwrap_err();
        assert!(err.contains("remove the secret"), "{err}");
    }

    #[test]
    fn base64_encoder_matches_reference_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn update_line_shows_project_branch_diff_media_and_reply_state() {
        let mut update = feed_update(42);
        update.branch = Some("main".into());
        update.diff_stat = Some("+2 -1".into());
        update.screenshot = Some(PathBuf::from("/tmp/shot.png"));
        let replies = vec![
            Reply {
                id: 1,
                update_id: 42,
                project_id: 1,
                author: "You".into(),
                from_human: true,
                body: "Ship it".into(),
                created_at: 60_000,
                read_at: None,
            },
            Reply {
                id: 2,
                update_id: 42,
                project_id: 1,
                author: "Sam".into(),
                from_human: true,
                body: "Looks good".into(),
                created_at: 60_000,
                read_at: Some(90_000),
            },
            Reply {
                id: 3,
                update_id: 7,
                project_id: 1,
                author: "Other".into(),
                from_human: true,
                body: "Wrong update".into(),
                created_at: 60_000,
                read_at: None,
            },
        ];

        assert_eq!(
            format_update_line(None, &update, &replies, 120_000),
            "── Codex · 2m ago · main · +2 -1 (#42)\nDone: shipped\n[media: /tmp/shot.png]\n  ↳ You (1m ago) [unread]: Ship it\n  ↳ Sam (1m ago): Looks good"
        );
        assert_eq!(format_update_line(Some("Feeder"), &feed_update(9), &[], 120_000), "── Feeder · Codex · 2m ago (#9)\nDone: shipped");
    }

    #[test]
    fn inline_images_must_live_in_the_media_folder_and_fit_the_cap() {
        let dir = TempDir::new("mcp-feed-media");
        let media = dir.path().join("media");
        std::fs::create_dir_all(media.join("nested")).unwrap();
        let inside = media.join("nested").join("shot.png");
        std::fs::write(&inside, b"abc").unwrap();
        let outside = dir.path().join("shot.png");
        std::fs::write(&outside, b"abc").unwrap();
        let unknown = media.join("notes.txt");
        std::fs::write(&unknown, b"abc").unwrap();
        let root = media.canonicalize().unwrap();

        let (block, size) = read_image_block(&root, &inside, 100).unwrap();
        assert_eq!(block.mime_type, "image/png");
        assert_eq!(block.data_base64, "YWJj");
        assert_eq!(size, 3);

        assert!(read_image_block(&root, &inside, 2).is_none());
        assert!(read_image_block(&root, &outside, 100).is_none());
        assert!(read_image_block(&root, &unknown, 100).is_none());
        assert!(read_image_block(&root, &media.join("missing.png"), 100).is_none());
    }

    #[test]
    fn screenshot_collection_uses_media_or_legacy_shot_and_stops_at_six() {
        let dir = TempDir::new("mcp-feed-collect");
        let media = dir.path().join("media");
        std::fs::create_dir_all(&media).unwrap();
        let outside = dir.path().join("outside.png");
        std::fs::write(&outside, b"nope").unwrap();

        let mut update = feed_update(1);
        update.media.push(attachment(1, 0, outside));
        for n in 0..7 {
            let path = media.join(format!("shot-{n}.png"));
            std::fs::write(&path, b"img").unwrap();
            update.media.push(attachment(n + 2, n as usize + 1, path));
        }
        let blocks = collect_screenshots(dir.path(), &[update]);
        assert_eq!(blocks.len(), MAX_INLINE_SCREENSHOTS);
        assert!(blocks.iter().all(|block| block.mime_type == "image/png"));
        assert_eq!(blocks[0].data_base64, "aW1n");

        let mut legacy = feed_update(2);
        legacy.screenshot = Some(media.join("shot-0.png"));
        assert_eq!(collect_screenshots(dir.path(), &[legacy]).len(), 1);
        assert!(collect_screenshots(&dir.path().join("missing"), &[feed_update(3)]).is_empty());
    }

    #[test]
    fn advertised_feed_tools_have_schemas_while_legacy_aliases_stay_hidden() {
        let advertised = tools();
        let names: Vec<&str> = advertised.iter().filter_map(|tool| tool["name"].as_str()).collect();
        for tool in &advertised {
            let name = tool["name"].as_str().unwrap();
            assert!(tool["inputSchema"].is_object(), "{name} has no input schema");
            assert_eq!(tool["inputSchema"]["additionalProperties"], json!(false), "{name} accepts unknown fields");
            assert!(tool["annotations"].is_object(), "{name} has no annotations");
            assert!(has_tool(name), "{name} is advertised but not dispatched");
        }
        assert!(names.contains(&"post_update"));
        assert!(names.contains(&"delete_item"));
        assert!(!names.contains(&"pulse"));
        assert!(!names.contains(&"list_todos"));
        assert!(has_tool("pulse"));
        assert!(!has_tool("no_such_tool"));

        let post = advertised.iter().find(|tool| tool["name"].as_str() == Some("post_update")).unwrap();
        assert_eq!(post["inputSchema"]["required"], json!(["summary"]));
        let delete = advertised.iter().find(|tool| tool["name"].as_str() == Some("delete_item")).unwrap();
        assert_eq!(delete["inputSchema"]["required"], json!(["kind", "id"]));
        assert_eq!(delete["inputSchema"]["properties"]["kind"]["enum"], json!(["update", "todo"]));
    }

    #[test]
    fn update_project_rejects_conflicting_fields_before_writing() {
        let dir = TempDir::new("mcp-feed-update-project");
        let store_dir = dir.path().join("store");
        Store::open(&store_dir).unwrap().project_named("Orbit", None).unwrap();
        let server = server_with_store(&dir);
        let cases = [
            (json!({ "complete_todos": [4], "reopen_todos": [4] }), "same to-do ID"),
            (json!({ "brief": "Focus.", "clear_brief": true }), "either `brief` or `clear_brief"),
            (json!({ "brief": "   " }), "non-empty `brief`"),
            (json!({ "project": "Orbit", "pulse": { "status": "x".repeat(MAX_PULSE_CHARS + 1) } }), "pulse status is 121 characters"),
            (json!({ "dismiss_attention": true, "dismiss_update_id": 7 }), "either `dismiss_attention: true` or `dismiss_update_id`"),
        ];
        for (args, expected) in cases {
            let err = error(&server, "update_project", &args);
            assert!(err.contains(expected), "{args}: {err}");
        }
        let err = error(&server, "update_project", &json!({}));
        assert!(err.contains("pass at least one update field"), "{err}");
    }

    #[test]
    fn update_project_reports_long_and_secret_briefs_with_the_store_messages() {
        let dir = TempDir::new("mcp-feed-brief-limits");
        let store_dir = dir.path().join("store");
        Store::open(&store_dir).unwrap().project_named("Orbit", None).unwrap();
        let server = server_with_store(&dir);

        let err = error(&server, "update_project", &json!({ "project": "Orbit", "brief": "x".repeat(601) }));
        assert_eq!(err, "brief is 601 characters; keep it to 600 or fewer");

        let err = error(&server, "update_project", &json!({ "project": "Orbit", "brief": "Focus: rotate ghp_abcdefghijklmnop" }));
        assert_eq!(err, "brief looks like an API key or token — remove the secret before saving");

        let store = Store::open(&store_dir).unwrap();
        assert_eq!(store.find_project("Orbit").unwrap().unwrap().brief, None, "a rejected brief must not be saved");
    }

    #[test]
    fn post_update_validates_summary_media_count_and_flag_scope_before_writing() {
        let dir = TempDir::new("mcp-feed-post");
        let server = server_with_store(&dir);

        let err = error(&server, "post_update", &json!({ "summary": "" }));
        assert!(err.contains("update is empty"), "{err}");

        let err = error(&server, "post_update", &json!({ "summary": "Done: key ghp_abcdefghijklmnop" }));
        assert!(err.contains("remove the secret"), "{err}");

        let media: Vec<String> = (0..=MAX_MEDIA_PER_UPDATE).map(|n| format!("shot-{n}.png")).collect();
        let err = error(&server, "post_update", &json!({ "summary": "Done: x", "media": media }));
        assert!(err.contains(&format!("at most {MAX_MEDIA_PER_UPDATE} media files")), "{err}");

        let err = error(
            &server,
            "post_update",
            &json!({ "summary": "Done: x", "project": "Feeder", "flag_lesson": { "note": "Use temp dirs.", "shared": true } }),
        );
        assert!(err.contains("not both"), "{err}");
    }

    #[test]
    fn list_projects_pending_keeps_its_pending_sections() {
        let dir = TempDir::new("mcp-feed-pending-projects");
        let server = pending_fixture(&dir);
        let response = server.call(&json!({ "name": "list_projects", "arguments": { "filter": "pending" } }));
        assert_eq!(response["isError"], false, "{response}");
        assert_eq!(
            response["content"][0]["text"].as_str().unwrap(),
            "Vega [needs you] — 1 update(s), last update just now by Codex\nOrbit — 1 update(s), 1 unread reply, last update just now by Codex\n\nUnread human replies (1):\n- reply #1 (Orbit, update #1, just now): Ship it today\n\nOpen Decision/Blocked cards (1):\n- Vega #2 (just now): Done: work.\n\nDecision needed: ship?"
        );
        let data = &response["structuredContent"];
        assert_eq!(data["filter"], "pending");
        assert_eq!(data["unread_replies"][0]["project"], "Orbit");
        assert_eq!(data["unread_replies"][0]["body"], "Ship it today");
        assert_eq!(data["unread_replies"][0]["read_at"], Value::Null);
        assert!(data["unread_replies"][0]["created_at"].is_i64(), "{data}");
        assert_eq!(data["needs_you_updates"][0]["project"], "Vega");
        assert_eq!(data["needs_you_updates"][0]["agent"], "Codex");
        assert_eq!(data["needs_you_updates"][0]["body"], PENDING_BODY);
        assert_eq!(data["needs_you_updates"][0]["id"], 2);
        assert!(data["needs_you_updates"][0]["created_at"].is_i64(), "{data}");
    }

    #[test]
    fn legacy_pending_alias_keeps_its_pending_sections() {
        let dir = TempDir::new("mcp-feed-pending-legacy");
        let server = pending_fixture(&dir);
        let response = server.call(&json!({ "name": "get_pending_decisions", "arguments": {} }));
        assert_eq!(response["isError"], false, "{response}");
        assert_eq!(
            response["content"][0]["text"].as_str().unwrap(),
            "Unread human replies (1):\n- reply #1 (Orbit, update #1, just now): Ship it today\n\nOpen Decision/Blocked cards (1):\n- Vega #2 (just now): Done: work.\n\nDecision needed: ship?"
        );
        let data = &response["structuredContent"];
        assert_eq!(data["unread_replies"][0]["project"], "Orbit");
        assert_eq!(data["unread_replies"][0]["update_id"], 1);
        assert_eq!(data["needs_you_updates"][0]["project"], "Vega");
        assert_eq!(data["needs_you_updates"][0]["body"], PENDING_BODY);
        assert_eq!(data["needs_you_updates"][0]["id"], 2);
    }

    #[test]
    fn pending_resource_keeps_its_markdown() {
        let dir = TempDir::new("mcp-feed-pending-resource");
        let server = pending_fixture(&dir);
        let resource = server.resources_read(&json!({ "uri": "feeder://pending" })).unwrap();
        assert_eq!(
            resource["contents"][0]["text"].as_str().unwrap(),
            "# Pending decisions and unread replies\n\n## Unread human replies (1)\n\n- reply #1 (Orbit, update #1, just now): Ship it today\n\n## Open Decision / Blocked cards (1)\n\n- Vega #2 (just now): Done: work.\n\nDecision needed: ship?\n"
        );
    }

    #[test]
    fn get_feed_and_dispatch_reject_bad_arguments() {
        let dir = TempDir::new("mcp-feed-dispatch");
        let server = server_with_store(&dir);

        let err = error(&server, "get_feed", &json!({ "project": "Nope" }));
        assert!(err.contains("no project called Nope"), "{err}");

        let err = error(&server, "get_feed", &json!({ "mark_replies_read": true }));
        assert!(err.contains("strictly read-only"), "{err}");

        let err = error(&server, "not_a_tool", &json!({}));
        assert!(err.contains("unknown tool: not_a_tool"), "{err}");

        let err = error(&server, "delete_item", &json!({ "kind": "project", "id": 1 }));
        assert!(err.contains("invalid arguments for `delete_item`"), "{err}");

        let err = error(&server, "delete_todo", &json!({ "id": "seven" }));
        assert!(err.contains("invalid arguments for `delete_todo`"), "{err}");
    }

    #[test]
    fn id_writes_cannot_reach_a_row_from_another_project() {
        let store_dir = TempDir::new("mcp-feed-write-scope-store");
        let alpha_dir = TempDir::new("mcp-feed-write-scope-alpha");
        let beta_dir = TempDir::new("mcp-feed-write-scope-beta");
        let alpha_path = alpha_dir.path().canonicalize().unwrap();
        let beta_path = beta_dir.path().canonicalize().unwrap();
        let store = Store::open(store_dir.path()).unwrap();
        let alpha = store.project_named("Alpha", Some(&alpha_path)).unwrap();
        let beta = store.project_named("Beta", Some(&beta_path)).unwrap();
        let alpha_update =
            store.post(alpha.id, NewUpdate { agent: "Codex".into(), body: "Done: alpha work.".into(), ..NewUpdate::default() }).unwrap();
        let beta_update = store
            .post(
                beta.id,
                NewUpdate { agent: "Codex".into(), body: "Done: beta work.\n\nDecision needed: ship?".into(), ..NewUpdate::default() },
            )
            .unwrap();
        let beta_todo = store.add_todo(beta.id, "Beta task").unwrap();
        let beta_reply = store.add_reply(beta_update.id, "You", true, "Beta question").unwrap();
        drop(store);

        let server = Server::new(Some("codex".into()), alpha_path, Some(store_dir.path().to_path_buf()));
        let calls = [
            ("edit", json!({ "name": "edit_update", "arguments": { "id": beta_update.id, "summary": "Rewritten" } })),
            ("delete update", json!({ "name": "delete_item", "arguments": { "kind": "update", "id": beta_update.id } })),
            ("delete to-do", json!({ "name": "delete_item", "arguments": { "kind": "todo", "id": beta_todo.id } })),
            ("reply", json!({ "name": "reply_to_update", "arguments": { "id": beta_update.id, "summary": "Cross-project reply" } })),
            ("dismiss", json!({ "name": "dismiss_attention", "arguments": { "id": beta_update.id } })),
            ("ack", json!({ "name": "mark_replies_read", "arguments": { "ids": [beta_reply.id] } })),
        ];
        for (label, arguments) in &calls {
            let refused = server.call(arguments);
            assert_eq!(refused["isError"], true, "{label} was allowed: {refused}");
            assert!(refused.to_string().contains("another project"), "{label}: {refused}");
        }

        let store = Store::open(store_dir.path()).unwrap();
        let current = store.update(beta_update.id).unwrap().unwrap();
        assert_eq!(current.body, "Done: beta work.\n\nDecision needed: ship?");
        assert_eq!(current.attention_dismissed_at, None);
        assert!(store.todo(beta_todo.id).unwrap().is_some());
        assert!(store.reply(beta_reply.id).unwrap().unwrap().read_at.is_none());
        assert_eq!(store.replies_for_updates(&[beta_update.id]).unwrap().len(), 1);
        drop(store);

        let own = server.call(&json!({ "name": "edit_update", "arguments": { "id": alpha_update.id, "summary": "Done: alpha revised." } }));
        assert_eq!(own["isError"], false, "the cwd project can still edit its own update: {own}");
        let scoped = server.call(
            &json!({ "name": "edit_update", "arguments": { "id": beta_update.id, "summary": "Done: beta revised.", "project": "Beta" } }),
        );
        assert_eq!(scoped["isError"], false, "an explicit project overrides the cwd: {scoped}");
    }

    #[test]
    fn changed_ids_must_share_one_project_scope() {
        let dir = TempDir::new("mcp-feed-scope");
        let store = Store::open(dir.path()).unwrap();
        let alpha = store.project_named("Alpha", None).unwrap();
        let beta = store.project_named("Beta", None).unwrap();
        let alpha_todo = store.add_todo(alpha.id, "Alpha task").unwrap();
        let beta_todo = store.add_todo(beta.id, "Beta task").unwrap();
        let update = store.post(alpha.id, NewUpdate { agent: "Codex".into(), body: "Done: work".into(), ..NewUpdate::default() }).unwrap();
        let reply = store.add_reply(update.id, "You", true, "Nice").unwrap();

        assert_eq!(resolve_changed_ids_scope(&store, None, None, &[], &[], &[]).unwrap(), None);
        assert_eq!(resolve_changed_ids_scope(&store, Some(beta.id), None, &[], &[], &[]).unwrap(), Some(beta.id));
        assert_eq!(resolve_changed_ids_scope(&store, None, None, &[alpha_todo.id], &[], &[]).unwrap(), Some(alpha.id));
        assert_eq!(resolve_changed_ids_scope(&store, None, None, &[], &[beta_todo.id], &[]).unwrap(), Some(beta.id));
        assert_eq!(resolve_changed_ids_scope(&store, None, None, &[], &[], &[reply.id]).unwrap(), Some(alpha.id));
        assert_eq!(resolve_changed_ids_scope(&store, None, Some(&update), &[], &[], &[]).unwrap(), Some(alpha.id));

        let err = resolve_changed_ids_scope(&store, Some(beta.id), None, &[alpha_todo.id], &[], &[]).unwrap_err();
        assert!(err.contains("to-do") && err.contains("another project"), "{err}");
        let err = resolve_changed_ids_scope(&store, Some(beta.id), Some(&update), &[], &[], &[]).unwrap_err();
        assert!(err.contains("update") && err.contains("another project"), "{err}");
        let err = resolve_changed_ids_scope(&store, Some(beta.id), None, &[], &[], &[reply.id]).unwrap_err();
        assert!(err.contains("reply") && err.contains("another project"), "{err}");
        assert_eq!(resolve_changed_ids_scope(&store, None, None, &[9999], &[], &[]).unwrap_err(), "no to-do 9999");
    }
}
