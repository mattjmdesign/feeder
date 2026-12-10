use std::io::Write;
use std::path::{Path, PathBuf};

use feeder_core::{
    NewUpdate, Store, agent_display_name, agent_from_env, ago, detect_git_meta, detect_project, install_post_commit_hook,
    latest_commit_summary, now_ms, remove_post_commit_hook,
    setup::{self, Outcome, Tool},
    terminal_text,
};
use serde_json::json;

use crate::error::{CliError, CliResult};
use crate::{TodoCmd, absolute, current_project, default_agent, find, project_json, read_body, resolve_existing, todo_json, update_json};

pub struct PostArgs {
    pub message: Vec<String>,
    pub project: Option<String>,
    pub agent: Option<String>,
    pub screenshot: Vec<PathBuf>,
    pub branch: Option<String>,
    pub diff_stat: Option<String>,
    pub dir: Option<PathBuf>,
    pub json: bool,
}

pub(crate) fn git_folder(base: &Path, explicit_dir: bool, explicit_project: bool, project_path: Option<&Path>) -> Option<PathBuf> {
    if explicit_dir || !explicit_project { Some(base.to_path_buf()) } else { project_path.map(PathBuf::from).filter(|path| path.exists()) }
}

pub fn post(store: &Store, args: PostArgs, out: &mut dyn Write) -> CliResult<()> {
    let body = read_body(&args.message)?;
    let dir_explicit = args.dir.is_some();
    let dir = match args.dir {
        Some(dir) => dir,
        None => std::env::current_dir()?,
    };
    let explicit_project = args.project.is_some();
    let project = match args.project {
        Some(name) => store.project_named(&name, None)?,
        None => store.project_at(&detect_project(&dir))?,
    };
    let agent = agent_display_name(&args.agent.unwrap_or_else(default_agent));
    let screenshots: Vec<PathBuf> = args.screenshot.into_iter().map(|path| absolute(&path)).collect();
    let git_dir = git_folder(&dir, dir_explicit, explicit_project, project.path.as_deref());
    let meta = git_dir.as_deref().map_or_default(detect_git_meta);
    let branch = args
        .branch
        .and_then(|branch| {
            let trimmed = branch.trim().to_string();
            (!trimmed.is_empty()).then_some(trimmed)
        })
        .or(meta.branch);
    let diff_stat = args.diff_stat.or(meta.diff_stat);
    let commit_sha = meta.commit_sha;
    let posted = store.post(project.id, NewUpdate { agent, body, screenshot: None, screenshots, branch, diff_stat, commit_sha })?;
    if args.json {
        writeln!(out, "{}", json!({ "project": project_json(&project), "update": update_json(&posted) }))?;
    } else {
        writeln!(out, "Posted to {} as {}.", terminal_text(&project.name), terminal_text(&posted.agent))?;
    }
    Ok(())
}

pub struct FeedArgs {
    pub project: Option<String>,
    pub limit: usize,
    pub json: bool,
}

pub fn feed(store: &Store, args: &FeedArgs, out: &mut dyn Write) -> CliResult<()> {
    let project = resolve_existing(store, args.project.as_deref())?;
    let feed = store.feed(project.id, args.limit, None)?;
    let ids: Vec<i64> = feed.iter().map(|update| update.id).collect();
    let replies = store.replies_for_updates(&ids)?;
    let todos = store.todos(project.id)?;
    if args.json {
        let updates: Vec<_> = feed
            .iter()
            .map(|update| {
                let mut value = update_json(update);
                let replies: Vec<_> = replies
                    .iter()
                    .filter(|reply| reply.update_id == update.id)
                    .map(|reply| {
                        json!({
                            "id": reply.id,
                            "author": reply.author,
                            "from_human": reply.from_human,
                            "body": reply.body,
                            "created_at": reply.created_at,
                            "read_at": reply.read_at,
                        })
                    })
                    .collect();
                value["replies"] = json!(replies);
                value
            })
            .collect();
        let todos: Vec<_> = todos.iter().map(todo_json).collect();
        writeln!(out, "{}", json!({ "project": project_json(&project), "todos": todos, "updates": updates }))?;
        return Ok(());
    }
    if let Some(brief) = &project.brief {
        writeln!(out, "Brief:\n{}\n", terminal_text(brief))?;
    }
    if !todos.is_empty() {
        let open = todos.iter().filter(|todo| !todo.done).count();
        writeln!(out, "To-dos ({open} open / {} total):", todos.len())?;
        for todo in &todos {
            let mark = if todo.done { "x" } else { " " };
            writeln!(out, "  [{mark}] {} (#{})", terminal_text(&todo.title), todo.id)?;
        }
        writeln!(out)?;
    }
    if feed.is_empty() {
        writeln!(out, "{} has no updates yet.", terminal_text(&project.name))?;
    }
    let now = now_ms();
    for (index, update) in feed.iter().enumerate() {
        if index > 0 {
            writeln!(out)?;
        }
        let branch = update.branch.as_deref().map_or_default(|branch| format!(" · {}", terminal_text(branch)));
        let diff = update.diff_stat.as_deref().map_or_default(|diff| format!(" · {}", terminal_text(diff)));
        writeln!(out, "── {} · {}{branch}{diff} (#{})", terminal_text(&update.agent), ago(update.created_at, now), update.id)?;
        writeln!(out, "{}", terminal_text(&update.body))?;
        if !update.media.is_empty() {
            for media in &update.media {
                writeln!(out, "[media] {}", media.path.display())?;
            }
        } else if let Some(screenshot) = &update.screenshot {
            writeln!(out, "[media] {}", screenshot.display())?;
        }
        for reply in replies.iter().filter(|reply| reply.update_id == update.id) {
            writeln!(out, "  ↳ {} ({}): {}", terminal_text(&reply.author), ago(reply.created_at, now), terminal_text(&reply.body))?;
        }
    }
    Ok(())
}

pub fn todo(store: &Store, action: Option<TodoCmd>, project: Option<String>, open: bool, json: bool, out: &mut dyn Write) -> CliResult<()> {
    let command = action.unwrap_or(TodoCmd::List { project, open, json });
    match command {
        TodoCmd::List { project, open, json } => {
            let project = resolve_existing(store, project.as_deref())?;
            let mut items = store.todos(project.id)?;
            if open {
                items.retain(|todo| !todo.done);
            }
            if json {
                let todos: Vec<_> = items.iter().map(todo_json).collect();
                writeln!(out, "{}", json!({ "project": project_json(&project), "todos": todos }))?;
                return Ok(());
            }
            if items.is_empty() {
                writeln!(out, "{} has no{} to-dos.", terminal_text(&project.name), if open { " open" } else { "" })?;
                return Ok(());
            }
            for todo in &items {
                let mark = if todo.done { "x" } else { " " };
                writeln!(out, "[{mark}] {} (#{})", terminal_text(&todo.title), todo.id)?;
            }
            Ok(())
        }
        TodoCmd::Add { title, project, json } => {
            let title = if title.is_empty() || title == ["-"] {
                read_body(&title).map_err(|_| "give the to-do title as an argument or on stdin")?
            } else {
                title.join(" ")
            };
            let dir = std::env::current_dir()?;
            let project = match project {
                Some(name) => store.project_named(&name, None)?,
                None => store.project_at(&detect_project(&dir))?,
            };
            let item = store.add_todo(project.id, &title)?;
            if json {
                writeln!(out, "{}", json!({ "project": project_json(&project), "todo": todo_json(&item) }))?;
            } else {
                writeln!(out, "Added to-do #{} to {}: {}", item.id, terminal_text(&project.name), terminal_text(&item.title))?;
            }
            Ok(())
        }
        TodoCmd::Done { id, reopen, json } => {
            let item = store.set_todo_done(id, !reopen)?;
            if json {
                writeln!(out, "{}", todo_json(&item))?;
            } else {
                let state = if item.done { "Done" } else { "Reopened" };
                writeln!(out, "{state} #{}: {}", item.id, terminal_text(&item.title))?;
            }
            Ok(())
        }
        TodoCmd::Edit { id, title, json } => {
            let title = if title.is_empty() || title == ["-"] {
                read_body(&title).map_err(|_| "give the new to-do title as an argument or on stdin")?
            } else {
                title.join(" ")
            };
            let item = store.rename_todo(id, &title)?;
            if json {
                writeln!(out, "{}", todo_json(&item))?;
            } else {
                writeln!(out, "Updated to-do #{}: {}", item.id, terminal_text(&item.title))?;
            }
            Ok(())
        }
        TodoCmd::Rm { id, json } => {
            store.delete_todo(id)?;
            if json {
                writeln!(out, "{}", json!({ "deleted": id }))?;
            } else {
                writeln!(out, "Deleted to-do #{id}.")?;
            }
            Ok(())
        }
        TodoCmd::Clear { project, all, json } => {
            let project = resolve_existing(store, project.as_deref())?;
            let removed = if all { store.clear_project_todos(project.id)? } else { store.clear_completed_todos(project.id)? };
            if json {
                writeln!(out, "{}", json!({ "project": project_json(&project), "removed": removed, "all": all }))?;
            } else {
                writeln!(
                    out,
                    "Cleared {removed} {} to-do{} in {}.",
                    if all { "total" } else { "completed" },
                    if removed == 1 { "" } else { "s" },
                    project.name
                )?;
            }
            Ok(())
        }
    }
}

pub struct EditArgs {
    pub id: i64,
    pub message: Vec<String>,
    pub json: bool,
}

pub fn edit(store: &Store, args: &EditArgs, out: &mut dyn Write) -> CliResult<()> {
    let body = read_body(&args.message)?;
    let updated = store.edit_update(args.id, &body)?;
    if args.json {
        writeln!(out, "{}", update_json(&updated))?;
    } else {
        writeln!(out, "Updated #{}.", args.id)?;
    }
    Ok(())
}

pub struct ReplyArgs {
    pub id: i64,
    pub message: Vec<String>,
    pub agent: Option<String>,
    pub from_agent: bool,
    pub json: bool,
}

pub fn reply(store: &Store, args: ReplyArgs, out: &mut dyn Write) -> CliResult<()> {
    let body = read_body(&args.message)?;
    let from_human = !args.from_agent;
    let author = match args.agent {
        Some(agent) => agent_display_name(&agent),
        None if from_human => "You".to_string(),
        None => agent_display_name(&default_agent()),
    };
    let reply = store.add_reply(args.id, &author, from_human, &body)?;
    if args.json {
        writeln!(out, "{}", crate::render::reply_json(&reply, crate::render::ReplyShape::Record))?;
    } else {
        writeln!(out, "Replied to update #{} as {}.", args.id, terminal_text(&reply.author))?;
    }
    Ok(())
}

pub struct RepliesArgs {
    pub project: Option<String>,
    pub unread: bool,
    pub mark_read: bool,
    pub json: bool,
}

pub fn replies(store: &Store, args: &RepliesArgs, out: &mut dyn Write) -> CliResult<()> {
    let target_project = match args.project.as_deref() {
        Some(name) => Some(find(store, name)?),
        None if !args.unread => current_project(store)?,
        None => None,
    };
    let mut replies = if args.unread {
        store.unread_human_replies(target_project.as_ref().map(|project| project.id))?
    } else if let Some(project) = &target_project {
        let feed = store.feed(project.id, 30, None)?;
        let ids: Vec<i64> = feed.iter().map(|update| update.id).collect();
        store.replies_for_updates(&ids)?
    } else {
        store.unread_human_replies(None)?
    };
    let names = store.project_names()?;
    if args.mark_read && !replies.is_empty() {
        let ids: Vec<i64> = replies.iter().filter(|reply| reply.from_human && reply.read_at.is_none()).map(|reply| reply.id).collect();
        if !ids.is_empty() {
            store.mark_replies_read(&ids)?;
            let read_at = now_ms();
            for reply in &mut replies {
                if reply.from_human && reply.read_at.is_none() {
                    reply.read_at = Some(read_at);
                }
            }
        }
    }
    if args.json {
        let list: Vec<_> = replies
            .iter()
            .map(|reply| {
                let mut value = crate::render::reply_json(reply, crate::render::ReplyShape::Record);
                value["project"] = json!(names.get(&reply.project_id).cloned().unwrap_or_default());
                value
            })
            .collect();
        writeln!(out, "{}", serde_json::Value::Array(list))?;
        return Ok(());
    }
    if replies.is_empty() {
        writeln!(out, "{}", if args.unread { "No unread replies." } else { "No replies yet." })?;
        return Ok(());
    }
    let now = now_ms();
    for reply in &replies {
        let project = names.get(&reply.project_id).map_or("Unknown", String::as_str);
        let badge = if reply.from_human && reply.read_at.is_none() { " [unread]" } else { "" };
        writeln!(
            out,
            "#{0} ({1} · update #{2}){badge} — {3} ({4}): {5}",
            reply.id,
            terminal_text(project),
            reply.update_id,
            terminal_text(&reply.author),
            ago(reply.created_at, now),
            terminal_text(&reply.body)
        )?;
    }
    Ok(())
}

pub struct BriefArgs {
    pub text: Vec<String>,
    pub project: Option<String>,
    pub clear: bool,
    pub json: bool,
}

pub fn brief(store: &Store, args: &BriefArgs, out: &mut dyn Write) -> CliResult<()> {
    let project = resolve_existing(store, args.project.as_deref())?;
    if args.clear {
        store.set_project_brief(project.id, None)?;
    } else if !args.text.is_empty() {
        let body = read_body(&args.text)?;
        store.set_project_brief(project.id, Some(&body))?;
    }
    let updated = store.project(project.id)?.ok_or("project vanished")?;
    if args.json {
        writeln!(out, "{}", json!({ "project": project_json(&updated) }))?;
    } else if let Some(brief) = &updated.brief {
        writeln!(out, "{}", terminal_text(brief))?;
    } else {
        writeln!(out, "{} has no pinned brief.", terminal_text(&updated.name))?;
    }
    Ok(())
}

pub struct ProjectsArgs {
    pub archived: bool,
    pub all: bool,
    pub json: bool,
}

pub fn projects(store: &Store, args: &ProjectsArgs, out: &mut dyn Write) -> CliResult<()> {
    let projects: Vec<_> = store
        .projects()?
        .into_iter()
        .filter(|project| args.all || if args.archived { project.project.archived } else { !project.project.archived })
        .collect();
    if args.json {
        let list: Vec<_> = projects
            .iter()
            .map(|summary| {
                let mut value = project_json(&summary.project);
                value["updates"] = json!(summary.updates);
                value["last_at"] = json!(summary.last_at);
                value["last_agent"] = json!(summary.last_agent);
                value["needs_you"] = json!(summary.needs_you);
                value["unread_replies"] = json!(summary.unread_replies);
                value["open_todos"] = json!(summary.open_todos);
                value["active_pulse"] = summary.active_pulse.as_ref().map_or(serde_json::Value::Null, |pulse| {
                    json!({
                        "agent": pulse.agent,
                        "branch": pulse.branch,
                        "status": pulse.status,
                        "updated_at": pulse.updated_at,
                        "expires_at": pulse.expires_at,
                    })
                });
                value
            })
            .collect();
        writeln!(out, "{}", serde_json::Value::Array(list))?;
        return Ok(());
    }
    if projects.is_empty() {
        if args.archived {
            writeln!(out, "No archived projects.")?;
        } else {
            writeln!(out, "No projects yet. Post one with: feeder post \"what changed\"")?;
        }
    }
    let now = now_ms();
    for summary in projects {
        let last = match (summary.last_at, &summary.last_agent) {
            (Some(at), Some(agent)) => format!("{} · {}", ago(at, now), terminal_text(agent)),
            _ => "no updates".into(),
        };
        let folder = summary
            .project
            .folder()
            .filter(|_| summary.project.renamed())
            .map_or_default(|folder| format!(" ({})", terminal_text(&folder)));
        let pin = if summary.project.pinned { " [pinned]" } else { "" };
        let needs = if summary.needs_you { " [needs you]" } else { "" };
        let pulse = summary.active_pulse.as_ref().map_or("", |_| " [working]");
        let todos = if summary.open_todos > 0 {
            format!(" [{} to-do{}]", summary.open_todos, if summary.open_todos == 1 { "" } else { "s" })
        } else {
            String::new()
        };
        let tag = if args.all && summary.project.archived { " [archived]" } else { "" };
        let count = if summary.updates == 1 { "1 update ".to_string() } else { format!("{} updates", summary.updates) };
        writeln!(
            out,
            "{:<36} {count:>11}   {last}",
            format!("{}{folder}{pin}{needs}{pulse}{todos}{tag}", terminal_text(&summary.project.name))
        )?;
    }
    Ok(())
}

pub struct AddArgs {
    pub dir: Option<PathBuf>,
    pub name: Option<String>,
}

pub fn add_project(store: &Store, args: AddArgs, out: &mut dyn Write) -> CliResult<()> {
    let dir = match args.dir {
        Some(dir) => absolute(&dir),
        None => std::env::current_dir()?,
    };
    if !dir.is_dir() {
        return Err(CliError::new(format!("{} is not a folder", dir.display())));
    }
    let project = store.project_at(&detect_project(&dir))?;
    if let Some(name) = args.name {
        store.rename_project(project.id, &name)?;
    }
    let project = store.project(project.id)?.ok_or("project vanished")?;
    writeln!(out, "{} → {}", terminal_text(&project.name), project.path.as_deref().map_or_default(|path| path.display().to_string()))?;
    Ok(())
}

pub fn rename_project(store: &Store, project: &str, name: &str, out: &mut dyn Write) -> CliResult<()> {
    let project = find(store, project)?;
    store.rename_project(project.id, name)?;
    let renamed = store.project(project.id)?.ok_or("project vanished")?;
    match renamed.folder() {
        Some(folder) => writeln!(
            out,
            "Renamed {} to {} (folder: {}).",
            terminal_text(&project.name),
            terminal_text(&renamed.name),
            terminal_text(&folder)
        )?,
        None => writeln!(out, "Renamed {} to {}.", terminal_text(&project.name), terminal_text(&renamed.name))?,
    }
    Ok(())
}

pub fn set_archived(store: &Store, project: Option<&str>, archived: bool, out: &mut dyn Write) -> CliResult<()> {
    let project = resolve_existing(store, project)?;
    store.set_archived(project.id, archived)?;
    writeln!(out, "{} {}.", if archived { "Archived" } else { "Unarchived" }, terminal_text(&project.name))?;
    Ok(())
}

pub fn set_pinned(store: &Store, project: Option<&str>, pinned: bool, out: &mut dyn Write) -> CliResult<()> {
    let project = resolve_existing(store, project)?;
    store.set_pinned(project.id, pinned)?;
    writeln!(out, "{} {}.", if pinned { "Pinned" } else { "Unpinned" }, terminal_text(&project.name))?;
    Ok(())
}

pub struct PulseArgs {
    pub status: Vec<String>,
    pub project: Option<String>,
    pub agent: Option<String>,
    pub branch: Option<String>,
    pub ttl: u64,
    pub clear: bool,
    pub json: bool,
}

pub fn pulse(store: &Store, args: PulseArgs, out: &mut dyn Write) -> CliResult<()> {
    let dir = std::env::current_dir()?;
    let explicit_project = args.project.is_some();
    let project = match args.project {
        Some(name) => store.project_named(&name, None)?,
        None => store.project_at(&detect_project(&dir))?,
    };
    let agent = agent_display_name(&args.agent.unwrap_or_else(default_agent));
    if args.clear {
        store.clear_pulse(project.id, &agent)?;
        if args.json {
            writeln!(out, "{}", json!({ "cleared": true, "project": project.name, "agent": agent }))?;
        } else {
            writeln!(out, "Cleared pulse for {} ({}).", terminal_text(&project.name), terminal_text(&agent))?;
        }
        return Ok(());
    }
    let status = if args.status.is_empty() { "Working".to_string() } else { args.status.join(" ") };
    let git_dir = git_folder(&dir, false, explicit_project, project.path.as_deref());
    let branch = args.branch.or_else(|| git_dir.as_deref().and_then(|dir| detect_git_meta(dir).branch));
    let ttl = i64::try_from(args.ttl.saturating_mul(1000)).unwrap_or(120_000);
    let pulse = store.set_pulse(project.id, &agent, branch.as_deref(), &status, ttl)?;
    if args.json {
        writeln!(
            out,
            "{}",
            json!({
                "project": project.name,
                "agent": pulse.agent,
                "branch": pulse.branch,
                "status": pulse.status,
                "updated_at": pulse.updated_at,
                "expires_at": pulse.expires_at,
            })
        )?;
    } else {
        writeln!(out, "Pulse set on {} ({}): {}", terminal_text(&project.name), terminal_text(&pulse.agent), terminal_text(&pulse.status))?;
    }
    Ok(())
}

pub fn install_hook(store: &Store, dir: Option<PathBuf>, remove: bool, out: &mut dyn Write) -> CliResult<()> {
    let dir = match dir {
        Some(dir) => absolute(&dir),
        None => std::env::current_dir()?,
    };
    if remove {
        if remove_post_commit_hook(&dir)? {
            writeln!(out, "Removed Feeder post-commit hook.")?;
        } else {
            writeln!(out, "No Feeder post-commit hook found.")?;
        }
    } else {
        let binary = setup::feeder_binary();
        let hook = install_post_commit_hook(&dir, &binary)?;
        let _ = store.project_at(&detect_project(&dir))?;
        writeln!(out, "Installed post-commit hook at {}", hook.display())?;
    }
    Ok(())
}

pub fn hook_post_commit(store: &Store, dir: Option<PathBuf>) -> CliResult<()> {
    let dir = match dir {
        Some(dir) => absolute(&dir),
        None => std::env::current_dir()?,
    };
    let detected = detect_project(&dir);
    let Some(project) = store.find_detected(&detected)? else { return Ok(()) };
    let Some((subject, meta)) = latest_commit_summary(&dir) else { return Ok(()) };
    if let Some(sha) = meta.commit_sha.as_deref()
        && store.has_commit(project.id, sha)?
    {
        return Ok(());
    }
    let tag = meta.commit_sha.as_deref().map_or_default(|sha| format!(" `{sha}`"));
    let body = format!("Committed{tag}: {subject}");
    let agent = agent_from_env().unwrap_or_else(|| "Git".to_string());
    let _ = store.post(
        project.id,
        NewUpdate {
            agent,
            body,
            screenshot: None,
            screenshots: Vec::new(),
            branch: meta.branch,
            diff_stat: meta.diff_stat,
            commit_sha: meta.commit_sha,
        },
    );
    Ok(())
}

pub struct SetupArgs {
    pub tools: Vec<String>,
    pub all: bool,
    pub print: bool,
    pub remove: bool,
    pub nickname: Option<String>,
}

pub fn delete_update(store: &Store, id: i64, yes: bool, out: &mut dyn Write) -> CliResult<()> {
    if !yes {
        return Err(format!("this deletes update #{id}; run again with --yes").into());
    }
    store.delete_update(id)?;
    writeln!(out, "Deleted update #{id}.")?;
    Ok(())
}

pub struct FlagArgs {
    pub note: Vec<String>,
    pub update: Option<i64>,
    pub kind: Option<String>,
    pub page: Option<i64>,
    pub suggest: Option<String>,
    pub suggest_file: Option<PathBuf>,
    pub project: Option<String>,
    pub shared: bool,
    pub agent: Option<String>,
    pub json: bool,
}

pub fn flag(store: &Store, args: FlagArgs) -> CliResult<()> {
    if let Some(id) = args.update {
        let author = args.agent.as_deref().map_or_else(|| feeder_core::HUMAN_AUTHOR.to_string(), agent_display_name);
        let flag = store.flag_update_for_notebook(id, &author)?;
        crate::gardener::print_flag(&flag, args.json);
        return Ok(());
    }
    let kind = args.kind.as_deref().unwrap_or("missing").parse().map_err(|e: feeder_core::Error| e.to_string())?;
    let project_id = if args.shared {
        None
    } else {
        match args.project {
            Some(name) => Some(store.find_project(&name)?.ok_or(format!("no project called {name}"))?.id),
            None => current_project(store)?.map(|p| p.id),
        }
    };
    let suggestion = match args.suggest_file {
        Some(path) => Some(std::fs::read_to_string(&path).map_err(|e| format!("can't read {}: {e}", path.display()))?),
        None => args.suggest,
    };
    let author =
        args.agent.as_deref().map_or_else(|| agent_from_env().unwrap_or_else(|| feeder_core::HUMAN_AUTHOR.to_string()), agent_display_name);
    let flag = feeder_core::NewFlag { kind, page_id: args.page, project_id, note: args.note.join(" "), suggestion };
    crate::gardener::flag(store, flag, &author, args.json)
}

pub struct SearchArgs {
    pub query: String,
    pub project: Option<String>,
    pub archived: bool,
    pub limit: usize,
    pub json: bool,
}

pub fn search(store: &Store, args: &SearchArgs, out: &mut dyn Write) -> CliResult<()> {
    let pid = match args.project.as_deref() {
        Some(name) => Some(find(store, name)?.id),
        None => None,
    };
    let hits = store.search_updates(&args.query, pid, args.archived || pid.is_some(), args.limit)?;
    let names = store.project_names()?;
    if args.json {
        let list: Vec<_> = hits
            .iter()
            .map(|u| {
                let mut v = update_json(u);
                v["project"] = json!(names.get(&u.project_id).cloned().unwrap_or_default());
                v
            })
            .collect();
        writeln!(out, "{}", serde_json::Value::Array(list))?;
        return Ok(());
    }
    if hits.is_empty() {
        writeln!(out, "No matches for \"{}\".", terminal_text(&args.query))?;
        return Ok(());
    }
    let now = now_ms();
    for (i, u) in hits.iter().enumerate() {
        if i > 0 {
            writeln!(out)?;
        }
        let proj = names.get(&u.project_id).map_or("Unknown", String::as_str);
        let branch = u.branch.as_deref().map_or_default(|b| format!(" · {}", terminal_text(b)));
        writeln!(out, "── {} · {} · {}{branch} (#{})", terminal_text(proj), terminal_text(&u.agent), ago(u.created_at, now), u.id)?;
        writeln!(out, "{}", terminal_text(&u.body))?;
        if !u.media.is_empty() {
            for m in &u.media {
                writeln!(out, "[media] {}", m.path.display())?;
            }
        } else if let Some(shot) = &u.screenshot {
            writeln!(out, "[media] {}", shot.display())?;
        }
    }
    Ok(())
}

pub fn seen(store: &Store, project: Option<&str>, all: bool, out: &mut dyn Write) -> CliResult<()> {
    if all {
        store.mark_all_seen()?;
        writeln!(out, "Marked all active projects as read.")?;
    } else {
        let p = resolve_existing(store, project)?;
        store.mark_seen(p.id)?;
        writeln!(out, "Marked {} as read.", terminal_text(&p.name))?;
    }
    Ok(())
}

pub fn dismiss(store: &Store, project: Option<&str>, id: Option<i64>, out: &mut dyn Write) -> CliResult<()> {
    if let Some(update_id) = id {
        store.dismiss_attention(update_id)?;
        writeln!(out, "Dismissed update #{update_id}.")?;
    } else {
        let p = resolve_existing(store, project)?;
        if store.dismiss_project_attention(p.id)? {
            writeln!(out, "Dismissed {}'s latest update.", terminal_text(&p.name))?;
        } else {
            writeln!(out, "{} has no updates to dismiss.", terminal_text(&p.name))?;
        }
    }
    Ok(())
}

pub fn remove(store: &Store, project: &str, yes: bool, out: &mut dyn Write) -> CliResult<()> {
    let p = find(store, project)?;
    if !yes {
        return Err(format!("this deletes {} and its whole feed; run again with --yes", p.name).into());
    }
    store.remove_project(p.id)?;
    writeln!(out, "Removed {}.", terminal_text(&p.name))?;
    Ok(())
}

pub fn setup_tools(args: &SetupArgs, out: &mut dyn Write) -> CliResult<()> {
    setup_tools_in(args, &feeder_core::data_dir(), out)
}

fn setup_tools_in(args: &SetupArgs, data_dir: &Path, out: &mut dyn Write) -> CliResult<()> {
    let bin = setup::feeder_binary();
    let mut tools = Vec::new();
    for name in &args.tools {
        tools.push(Tool::parse(name).ok_or_else(|| CliError::new(format!("unknown tool `{name}`; run `feeder setup` to list them")))?);
    }
    if args.all {
        tools.extend(Tool::ALL.into_iter().filter(|tool| args.remove || setup::detected(*tool)));
    }
    let mut unique: Vec<Tool> = Vec::with_capacity(tools.len());
    for tool in tools {
        if !unique.contains(&tool) {
            unique.push(tool);
        }
    }
    tools = unique;
    if let Some(raw) = &args.nickname {
        if tools.len() != 1 {
            return Err(CliError::new("pass one tool name with `--nickname`, e.g. `feeder setup claude-code --nickname Work`"));
        }
        let tool = tools[0];
        let mut prefs = setup::ToolPrefs::load(data_dir);
        prefs.set_nickname(tool, raw);
        prefs.save(data_dir)?;
        match prefs.nickname(tool) {
            Some(saved) => writeln!(out, "Named {} as \"{}\".", tool.name(), terminal_text(saved))?,
            None => writeln!(out, "Cleared nickname for {}.", tool.name())?,
        }
        return Ok(());
    }
    if tools.is_empty() {
        let prefs = setup::ToolPrefs::load(data_dir);
        writeln!(out, "Feeder's MCP server is local: each tool runs `{} mcp` on this Mac.\n", bin.display())?;
        for tool in Tool::ALL {
            let found = if setup::detected(tool) { "found" } else { "not found" };
            let label = match prefs.nickname(tool) {
                Some(nick) => format!("{} [{}]", tool.name(), terminal_text(nick)),
                None => tool.name().to_string(),
            };
            writeln!(out, "  {:<16} {:<30} {found}", tool.id(), label)?;
        }
        writeln!(
            out,
            "\nConnect some:  feeder setup codex cursor\nConnect all:   feeder setup --all\nNickname one:  feeder setup claude-code --nickname \"Work\"\nJust show it:  feeder setup --print opencode\nUndo all:      feeder setup --remove --all"
        )?;
        return Ok(());
    }
    if args.print {
        for tool in tools {
            writeln!(out, "── {}\n{}", tool.name(), setup::snippet(tool, &bin))?;
        }
        return Ok(());
    }
    for tool in tools {
        writeln!(out, "{}", tool.name())?;
        let results = if args.remove { setup::disconnect(tool) } else { setup::connect(tool, &bin) };
        for (place, outcome) in results {
            let what = match outcome {
                Outcome::Added => "connected".to_string(),
                Outcome::Updated => "updated".to_string(),
                Outcome::Removed => "disconnected".to_string(),
                Outcome::Already if args.remove => "not connected".to_string(),
                Outcome::Already => "already connected".to_string(),
                Outcome::Skipped(why) => format!("skipped: {why}"),
            };
            writeln!(out, "  {what:<20} {place}")?;
        }
    }
    if args.remove {
        if args.all {
            for skill in setup::remove_skills() {
                writeln!(out, "  removed skill        {}", skill.display())?;
            }
        }
        writeln!(out, "\nRestart the tools to stop them starting Feeder.")?;
        return Ok(());
    }
    let skills = setup::install_skills();
    if !skills.is_empty() {
        writeln!(out, "Skills (feeder-update, feeder-notebook)")?;
        for skill in skills {
            writeln!(out, "  installed            {}", skill.display())?;
        }
    }
    writeln!(out, "\nRestart the tools (or start a new session) to pick it up.")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use feeder_core::{NewUpdate, Store};
    use serde_json::Value;

    use super::*;

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempStore {
        store: Store,
        dir: PathBuf,
    }

    impl TempStore {
        fn new(tag: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("feeder-cli-{tag}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            let store = Store::open(&dir).unwrap();
            Self { store, dir }
        }
    }

    impl Drop for TempStore {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn output(run: impl FnOnce(&mut Vec<u8>) -> CliResult<()>) -> String {
        let mut out = Vec::new();
        run(&mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn git_folder_prefers_an_explicit_dir_and_checks_the_stored_path() {
        let temp = TempStore::new("git-folder");
        let existing = temp.dir.join("project");
        std::fs::create_dir_all(&existing).unwrap();
        let base = PathBuf::from("/tmp/feeder-git-base");

        assert_eq!(git_folder(&base, true, true, Some(existing.as_path())), Some(base.clone()));
        assert_eq!(git_folder(&base, true, false, None), Some(base.clone()));
        assert_eq!(git_folder(&base, false, false, None), Some(base.clone()));
        assert_eq!(git_folder(&base, false, true, Some(existing.as_path())), Some(existing));
        assert_eq!(git_folder(&base, false, true, Some(Path::new("/definitely/missing/feeder-project"))), None);
        assert_eq!(git_folder(&base, false, true, None), None);
    }

    #[test]
    fn post_writes_the_update_and_reports_json() {
        let temp = TempStore::new("post");
        let text = output(|out| {
            post(
                &temp.store,
                PostArgs {
                    message: vec!["Done: tests pass.".into()],
                    project: Some("Alpha".into()),
                    agent: Some("codex".into()),
                    screenshot: Vec::new(),
                    branch: None,
                    diff_stat: None,
                    dir: None,
                    json: true,
                },
                out,
            )
        });
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["project"]["name"], "Alpha");
        assert_eq!(value["update"]["agent"], "Codex");
        assert_eq!(value["update"]["body"], "Done: tests pass.");
        let project = temp.store.find_project("Alpha").unwrap().unwrap();
        assert_eq!(temp.store.feed(project.id, 5, None).unwrap().len(), 1);
    }

    #[test]
    fn feed_json_lists_updates_todos_and_replies() {
        let temp = TempStore::new("feed");
        let project = temp.store.project_named("Alpha", None).unwrap();
        let update = temp
            .store
            .post(project.id, NewUpdate { agent: "Codex".into(), body: "Done: shipped.".into(), ..NewUpdate::default() })
            .unwrap();
        temp.store.add_todo(project.id, "Ship the build").unwrap();
        temp.store.add_reply(update.id, "You", true, "Looks good.").unwrap();
        let text = output(|out| feed(&temp.store, &FeedArgs { project: Some("Alpha".into()), limit: 5, json: true }, out));
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["project"]["name"], "Alpha");
        assert_eq!(value["updates"].as_array().unwrap().len(), 1);
        assert_eq!(value["updates"][0]["replies"].as_array().unwrap().len(), 1);
        assert_eq!(value["todos"].as_array().unwrap()[0]["title"], "Ship the build");
    }

    #[test]
    fn todo_adds_lists_and_completes() {
        let temp = TempStore::new("todo");
        temp.store.project_named("Alpha", None).unwrap();
        let added = output(|out| {
            todo(
                &temp.store,
                Some(TodoCmd::Add { title: vec!["Ship".into()], project: Some("Alpha".into()), json: true }),
                None,
                false,
                false,
                out,
            )
        });
        let value: Value = serde_json::from_str(&added).unwrap();
        let id = value["todo"]["id"].as_i64().unwrap();
        let listed = output(|out| {
            todo(&temp.store, Some(TodoCmd::List { project: Some("Alpha".into()), open: true, json: true }), None, false, false, out)
        });
        let value: Value = serde_json::from_str(&listed).unwrap();
        assert_eq!(value["todos"].as_array().unwrap().len(), 1);
        let done = output(|out| todo(&temp.store, Some(TodoCmd::Done { id, reopen: false, json: true }), None, false, false, out));
        let value: Value = serde_json::from_str(&done).unwrap();
        assert_eq!(value["done"], true);
    }

    #[test]
    fn feed_output_strips_terminal_controls_from_stored_text() {
        let temp = TempStore::new("control-output");
        let project = temp.store.project_named("Alpha", None).unwrap();
        let conn = temp.store.connection();
        conn.execute(
            "INSERT INTO updates (project_id, agent, body, created_at, attention) VALUES (?1, ?2, ?3, ?4, ?5)",
            (project.id, "Codex\u{1b}[31m", "Done: \u{1b}[31mred", 1_i64, 0_i64),
        )
        .unwrap();
        let update_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO replies (update_id, project_id, author, from_human, body, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            (update_id, project.id, "You\u{1b}[31m", 1_i64, "reply \u{1b}[31mtext", 2_i64),
        )
        .unwrap();
        let text = output(|out| feed(&temp.store, &FeedArgs { project: Some("Alpha".into()), limit: 10, json: false }, out));
        assert!(!text.contains('\u{1b}'), "terminal escape survived: {text:?}");
        assert!(text.contains("Codex[31m"));
        assert!(text.contains("Done: [31mred"));
        assert!(text.contains("You[31m"));
        assert!(text.contains("reply [31mtext"));
    }

    #[test]
    fn search_reports_json_matches_and_an_empty_message() {
        let temp = TempStore::new("search");
        let project = temp.store.project_named("Alpha", None).unwrap();
        temp.store
            .post(project.id, NewUpdate { agent: "Codex".into(), body: "Done: shipped the search.".into(), ..NewUpdate::default() })
            .unwrap();
        let text = output(|out| {
            search(&temp.store, &SearchArgs { query: "shipped".into(), project: None, archived: false, limit: 10, json: true }, out)
        });
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value[0]["project"], "Alpha");
        let empty = output(|out| {
            search(&temp.store, &SearchArgs { query: "nothing".into(), project: None, archived: false, limit: 10, json: false }, out)
        });
        assert_eq!(empty, "No matches for \"nothing\".\n");
    }

    #[test]
    fn destructive_commands_require_yes_before_touching_the_store() {
        let temp = TempStore::new("guards");
        let project = temp.store.project_named("Alpha", None).unwrap();
        let update = temp
            .store
            .post(project.id, NewUpdate { agent: "Codex".into(), body: "Done: keep me.".into(), ..NewUpdate::default() })
            .unwrap();
        let mut out = Vec::new();
        assert!(delete_update(&temp.store, update.id, false, &mut out).is_err());
        assert!(temp.store.update(update.id).unwrap().is_some());
        assert!(remove(&temp.store, "Alpha", false, &mut out).is_err());
        assert!(temp.store.find_project("Alpha").unwrap().is_some());
        delete_update(&temp.store, update.id, true, &mut out).unwrap();
        assert!(temp.store.update(update.id).unwrap().is_none());
    }

    #[test]
    fn setup_print_shows_the_snippet_and_rejects_unknown_tools() {
        let printed = output(|out| {
            setup_tools(&SetupArgs { tools: vec!["codex".into()], all: false, print: true, remove: false, nickname: None }, out)
        });
        assert!(printed.contains("[mcp_servers.feeder]"));
        assert!(printed.contains("feeder"));
        let mut out = Vec::new();
        let error =
            setup_tools(&SetupArgs { tools: vec!["not-a-tool".into()], all: false, print: true, remove: false, nickname: None }, &mut out)
                .unwrap_err();
        assert!(error.to_string().contains("unknown tool"));
    }

    #[test]
    fn setup_nicknames_set_list_and_clear() {
        let temp = TempStore::new("setup-nick");
        let set = output(|out| {
            setup_tools_in(
                &SetupArgs { tools: vec!["claude".into()], all: false, print: false, remove: false, nickname: Some("Work Claude".into()) },
                &temp.dir,
                out,
            )
        });
        assert_eq!(set, "Named Claude Code as \"Work Claude\".\n");
        let listed = output(|out| {
            setup_tools_in(&SetupArgs { tools: Vec::new(), all: false, print: false, remove: false, nickname: None }, &temp.dir, out)
        });
        assert!(listed.contains("Claude Code [Work Claude]"));
        let cleared = output(|out| {
            setup_tools_in(
                &SetupArgs { tools: vec!["claude".into()], all: false, print: false, remove: false, nickname: Some(String::new()) },
                &temp.dir,
                out,
            )
        });
        assert_eq!(cleared, "Cleared nickname for Claude Code.\n");
        assert_eq!(setup::ToolPrefs::load(&temp.dir).nickname(Tool::ClaudeCode), None);
    }

    fn posted(store: &Store, project_id: i64) -> i64 {
        store.post(project_id, NewUpdate { agent: "Codex".into(), body: "Done: shipped.".into(), ..NewUpdate::default() }).unwrap().id
    }

    #[test]
    fn edit_rewrites_the_update_body() {
        let temp = TempStore::new("edit");
        let project = temp.store.project_named("Alpha", None).unwrap();
        let id = posted(&temp.store, project.id);
        let text = output(|out| edit(&temp.store, &EditArgs { id, message: vec!["Changed: new body".into()], json: true }, out));
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["body"], "Changed: new body");
        assert_eq!(temp.store.update(id).unwrap().unwrap().body, "Changed: new body");
    }

    #[test]
    fn reply_and_replies_json_round_trip() {
        let temp = TempStore::new("reply");
        let project = temp.store.project_named("Alpha", None).unwrap();
        let id = posted(&temp.store, project.id);
        let text = output(|out| {
            reply(
                &temp.store,
                ReplyArgs { id, message: vec!["Ship it".into()], agent: Some("codex".into()), from_agent: true, json: true },
                out,
            )
        });
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["author"], "Codex");
        assert_eq!(value["body"], "Ship it");
        let listed = output(|out| {
            replies(&temp.store, &RepliesArgs { project: Some("Alpha".into()), unread: false, mark_read: false, json: true }, out)
        });
        let value: Value = serde_json::from_str(&listed).unwrap();
        assert_eq!(value.as_array().unwrap().len(), 1);
        assert_eq!(value[0]["project"], "Alpha");
    }

    #[test]
    fn brief_sets_reads_and_clears() {
        let temp = TempStore::new("brief");
        temp.store.project_named("Alpha", None).unwrap();
        let set = output(|out| {
            brief(&temp.store, &BriefArgs { text: vec!["Goal: ship".into()], project: Some("Alpha".into()), clear: false, json: true }, out)
        });
        let value: Value = serde_json::from_str(&set).unwrap();
        assert_eq!(value["project"]["brief"], "Goal: ship");
        let cleared =
            output(|out| brief(&temp.store, &BriefArgs { text: Vec::new(), project: Some("Alpha".into()), clear: true, json: true }, out));
        let value: Value = serde_json::from_str(&cleared).unwrap();
        assert!(value["project"]["brief"].is_null());
    }

    #[test]
    fn project_management_updates_the_list() {
        let temp = TempStore::new("project");
        let repo = temp.dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        output(|out| add_project(&temp.store, AddArgs { dir: Some(repo), name: Some("Renamed".into()) }, out));
        output(|out| rename_project(&temp.store, "Renamed", "Beta", out));
        output(|out| set_archived(&temp.store, Some("Beta"), true, out));
        output(|out| set_pinned(&temp.store, Some("Beta"), true, out));
        let listed = output(|out| projects(&temp.store, &ProjectsArgs { archived: false, all: true, json: true }, out));
        let value: Value = serde_json::from_str(&listed).unwrap();
        let beta = value.as_array().unwrap().iter().find(|project| project["name"] == "Beta").unwrap();
        assert_eq!(beta["archived"], true);
        assert_eq!(beta["pinned"], true);
    }

    #[test]
    fn pulse_sets_and_clears() {
        let temp = TempStore::new("pulse");
        let project = temp.store.project_named("Alpha", None).unwrap();
        let set = output(|out| {
            pulse(
                &temp.store,
                PulseArgs {
                    status: vec!["Shipping".into()],
                    project: Some("Alpha".into()),
                    agent: Some("codex".into()),
                    branch: None,
                    ttl: 120,
                    clear: false,
                    json: true,
                },
                out,
            )
        });
        let value: Value = serde_json::from_str(&set).unwrap();
        assert_eq!(value["status"], "Shipping");
        assert_eq!(value["agent"], "Codex");
        assert!(temp.store.projects().unwrap()[0].active_pulse.is_some());
        output(|out| {
            pulse(
                &temp.store,
                PulseArgs {
                    status: Vec::new(),
                    project: Some("Alpha".into()),
                    agent: Some("codex".into()),
                    branch: None,
                    ttl: 120,
                    clear: true,
                    json: true,
                },
                out,
            )
        });
        assert!(temp.store.projects().unwrap()[0].active_pulse.is_none());
        assert_eq!(project.id, temp.store.projects().unwrap()[0].project.id);
    }

    #[test]
    fn hook_installs_and_removes_only_its_block() {
        let temp = TempStore::new("hook");
        let repo = temp.dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        assert!(std::process::Command::new("git").args(["init", "-q"]).arg(&repo).status().unwrap().success());
        output(|out| install_hook(&temp.store, Some(repo.clone()), false, out));
        let hook = repo.join(".git").join("hooks").join("post-commit");
        assert!(std::fs::read_to_string(&hook).unwrap().contains("feeder-hook"));
        hook_post_commit(&temp.store, Some(repo.clone())).unwrap();
        output(|out| install_hook(&temp.store, Some(repo.clone()), true, out));
        assert!(!hook.exists());
    }
}
