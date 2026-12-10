use feeder_core::gardener::{Scope, SessionMode, clip};
use feeder_core::{Curation, FlagStatus, Kind, PageDraft, PageFilter, Provenance, Store, ago, now_ms};
use feeder_gardener::GardenerStoreExt;
use serde::Deserialize;
use serde_json::{Value, json};

use super::protocol::{ann_local_write, ann_read_only, decode_args, non_empty};
use super::{Server, ToolOutput};
use crate::notebook::{page_json_with, page_summary_json_with, project_name};
use crate::render::flag_json;
use std::fmt::Write as _;

pub(super) fn tool_names(mode: SessionMode) -> &'static [&'static str] {
    mode.mcp_tools()
}

const MAX_TRACES: usize = 40;
const TRACE_CHARS: usize = 1_200;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchNotebookArgs {
    query: Option<String>,
    kind: Option<String>,
    topic: Option<String>,
    tag: Option<String>,
    include_archived: Option<bool>,
    limit: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadPageArgs {
    id: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListFlagsArgs {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadTracesArgs {
    limit: Option<u64>,
    update_id: Option<i64>,
    project: Option<String>,
    query: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WritePageArgs {
    id: Option<i64>,
    title: String,
    body: String,
    topic: Option<String>,
    tags: Option<Vec<String>>,
    kind: Option<String>,
    shared: Option<bool>,
    reason: Option<String>,
    flags: Option<Vec<i64>>,
    updates: Option<Vec<i64>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArchivePageArgs {
    id: i64,
    reason: Option<String>,
    flags: Option<Vec<i64>>,
    updates: Option<Vec<i64>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DismissFlagArgs {
    id: i64,
    reason: String,
}

impl Server {
    pub(super) fn curator_mode(&self, run_id: i64) -> Result<(SessionMode, bool), String> {
        let store = self.open_store()?;
        let run = store.active_gardener_run(run_id).map_err(|e| e.to_string())?;
        let is_chat = store.is_curator_chat_run(run_id).map_err(|e| e.to_string())?;
        Ok((run.mode, is_chat))
    }

    pub(super) fn gardener_call(&self, run_id: i64, name: &str, args: &Value) -> Result<ToolOutput, String> {
        let store = self.open_store()?;
        let run = store.active_gardener_run(run_id).map_err(|e| e.to_string())?;
        if !tool_names(run.mode).contains(&name) {
            return Err(format!("tool unavailable in this Curator session: {name}"));
        }
        let scope = run.scope;
        match name {
            "search_notebook" => Self::gardener_search(&store, scope, args),
            "read_page" => Self::gardener_read(&store, scope, args),
            "list_flags" => Self::list_flags(&store, scope, args),
            "read_traces" => Self::read_traces(&store, scope, args),
            "write_page" => Self::gardener_write(&store, run_id, args),
            "archive_page" => Self::gardener_archive(&store, run_id, args),
            "dismiss_flag" => Self::dismiss_flag(&store, run_id, args),
            "list_skill_inventory" => super::curator_skills::inventory(&store, args),
            "suggest_skill_cleanup" => super::curator_skills::suggest(&store, run_id, args),
            _ => Err(format!("unknown tool: {name}")),
        }
    }

    fn gardener_search(store: &Store, scope: Scope, args: &Value) -> Result<ToolOutput, String> {
        let parsed: SearchNotebookArgs = decode_args("search_notebook", args)?;
        let query = non_empty(parsed.query).unwrap_or_default();
        let kind = non_empty(parsed.kind).map(|k| k.parse::<Kind>()).transpose().map_err(|e| e.to_string())?;
        let limit = parsed.limit.unwrap_or(15).clamp(1, 25) as usize;
        let filter = PageFilter {
            kind,
            topic: non_empty(parsed.topic),
            tag: non_empty(parsed.tag).map(|t| t.to_lowercase()),
            project_id: None,
            include_archived: parsed.include_archived.unwrap_or(false),
        };
        let hits = match scope {
            Scope::Notebook => store.search_pages(&query, &filter, limit),
            Scope::Project(id) => store.search_project_notes(id, &query, &filter, limit),
        }
        .map_err(|e| e.to_string())?;
        let text = if hits.is_empty() {
            format!("Nothing matches “{query}”.")
        } else {
            hits.iter()
                .map(|p| format!("- {}{}", p.summary_line(), if p.human_edited { " [human_edited]" } else { "" }))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let projects = store.project_names().map_err(|e| e.to_string())?;
        let pages: Vec<Value> =
            hits.iter().map(|p| gardener_page_summary_json(p, p.project_id.and_then(|id| projects.get(&id).map(String::as_str)))).collect();
        Ok(ToolOutput::text(text, json!({ "query": query, "pages": pages })))
    }

    fn gardener_read(store: &Store, scope: Scope, args: &Value) -> Result<ToolOutput, String> {
        let parsed: ReadPageArgs = decode_args("read_page", args)?;
        let page = store
            .page(parsed.id)
            .map_err(|e| e.to_string())?
            .filter(|p| p.project_id.is_none() || scope.includes(p.project_id))
            .ok_or_else(|| format!("no Library note {} in this session", parsed.id))?;
        let note = if !scope.includes(page.project_id) {
            "\n\n(Shared note. This project session can read it but cannot edit it.)"
        } else if page.human_edited {
            "\n\n(human_edited: only add to the end of this page.)"
        } else {
            ""
        };
        let project = project_name(store, &page);
        Ok(ToolOutput::text(
            format!("{}{note}", page.to_markdown(project.as_deref(), now_ms())),
            gardener_page_json(&page, project.as_deref()),
        ))
    }

    fn list_flags(store: &Store, scope: Scope, args: &Value) -> Result<ToolOutput, String> {
        let _: ListFlagsArgs = decode_args("list_flags", args)?;
        let flags = store.flags_in_scope(Some(FlagStatus::Open), scope, 50).map_err(|e| e.to_string())?;
        let now = now_ms();
        let text = if flags.is_empty() {
            "No open flags.".to_string()
        } else {
            flags
                .iter()
                .map(|f| {
                    let page = f.page_id.map_or_default(|id| format!(" (page #{id})"));
                    let suggestion = f.suggestion.as_deref().map_or_default(|s| format!("\n  suggestion: {s}"));
                    let update = f.source_update_id.map_or_default(|id| format!(" (Feed update #{id})"));
                    format!("- flag #{} {}{page}{update}: {} — {}, {}{suggestion}", f.id, f.kind, f.note, f.agent, ago(f.created_at, now))
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        let data: Vec<Value> = flags.iter().map(flag_json).collect();
        Ok(ToolOutput::text(text, json!({ "flags": data })))
    }

    fn read_traces(store: &Store, scope: Scope, args: &Value) -> Result<ToolOutput, String> {
        let parsed: ReadTracesArgs = decode_args("read_traces", args)?;
        let limit = parsed.limit.map_or(20, |n| usize::try_from(n).unwrap_or(MAX_TRACES)).clamp(1, MAX_TRACES);
        let project_filter = match non_empty(parsed.project) {
            Some(name) => Some(store.find_project(&name).map_err(|e| e.to_string())?.ok_or_else(|| format!("no project called {name}"))?),
            None => None,
        };
        if let (Scope::Project(scoped_id), Some(proj)) = (scope, &project_filter)
            && proj.id != scoped_id
        {
            return Err(format!("project `{}` is outside this Curator session scope", proj.name));
        }
        let target_pid = project_filter.as_ref().map(|p| p.id).or_else(|| scope.project_id());
        let query = non_empty(parsed.query);
        let updates = match parsed.update_id {
            Some(id) => {
                let update = store
                    .update(id)
                    .map_err(|e| e.to_string())?
                    .filter(|u| scope.includes(Some(u.project_id)) && target_pid.is_none_or(|pid| u.project_id == pid))
                    .ok_or_else(|| format!("no Feed update {id} in this session"))?;
                vec![update]
            }
            None => match (&query, target_pid) {
                (Some(q), pid) => store.search_updates(q, pid, pid.is_some(), limit).map_err(|e| e.to_string())?,
                (None, Some(pid)) => store.feed(pid, limit, None).map_err(|e| e.to_string())?,
                (None, None) => store.timeline(limit).map_err(|e| e.to_string())?,
            },
        };
        let ids: Vec<i64> = updates.iter().map(|u| u.id).collect();
        let replies = store.replies_for_updates(&ids).map_err(|e| e.to_string())?;
        let projects = store.projects().map_err(|e| e.to_string())?;
        let now = now_ms();
        let mut text = String::new();
        let mut data = Vec::new();
        for u in &updates {
            let project_sum = projects.iter().find(|p| p.project.id == u.project_id);
            let project = project_sum.map_or_else(String::new, |p| p.project.name.clone());
            let brief = project_sum.and_then(|p| p.project.brief.as_deref()).map(str::trim).filter(|b| !b.is_empty());
            let rs: Vec<_> = replies.iter().filter(|r| r.update_id == u.id).collect();
            let _ = write!(
                text,
                "\n## update #{} · {project} · {} · {}\n{}\n",
                u.id,
                u.agent,
                ago(u.created_at, now),
                clip(&u.body, TRACE_CHARS)
            );
            if let Some(brief) = brief {
                let _ = writeln!(text, "_Project brief: {}_", clip(brief, 400));
            }
            for r in &rs {
                let who = if r.from_human { "the person" } else { r.author.as_str() };
                let _ = writeln!(text, "> reply from {who}: {}", clip(&r.body, TRACE_CHARS));
            }
            let rs_json: Vec<Value> =
                rs.iter().map(|r| json!({ "from_person": r.from_human, "author": r.author, "body": clip(&r.body, TRACE_CHARS) })).collect();
            data.push(json!({
                "update_id": u.id,
                "project": project,
                "project_brief": brief,
                "agent": u.agent,
                "body": clip(&u.body, TRACE_CHARS),
                "replies": rs_json,
            }));
        }
        if text.is_empty() {
            text = "No Feed updates yet.".into();
        }
        Ok(ToolOutput::text(text.trim_start().to_string(), json!({ "traces": data })))
    }

    fn gardener_write(store: &Store, run_id: i64, args: &Value) -> Result<ToolOutput, String> {
        let parsed: WritePageArgs = decode_args("write_page", args)?;
        let kind = non_empty(parsed.kind).map(|k| k.parse::<Kind>()).transpose().map_err(|e| e.to_string())?.unwrap_or(Kind::Note);
        let tags = parsed.tags.unwrap_or_default().into_iter().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
        let draft = PageDraft {
            kind,
            topic: non_empty(parsed.topic),
            title: parsed.title.trim().to_string(),
            tags,
            body: parsed.body.trim().to_string(),
        };
        let shared = parsed.shared.unwrap_or(false);
        let curation = match (parsed.id, shared) {
            (Some(_), true) => return Err("`shared` only applies when creating a new note without `id`".into()),
            (Some(page_id), false) => Curation::Revise { page_id, draft },
            (None, true) => Curation::CreateShared { draft },
            (None, false) => Curation::Create { draft, project_id: None },
        };
        let provenance = Provenance {
            reason: non_empty(parsed.reason).unwrap_or_default(),
            flags: parsed.flags.unwrap_or_default(),
            updates: parsed.updates.unwrap_or_default(),
        };
        Self::curate(store, run_id, curation, &provenance)
    }

    fn gardener_archive(store: &Store, run_id: i64, args: &Value) -> Result<ToolOutput, String> {
        let parsed: ArchivePageArgs = decode_args("archive_page", args)?;
        let provenance = Provenance {
            reason: non_empty(parsed.reason).unwrap_or_default(),
            flags: parsed.flags.unwrap_or_default(),
            updates: parsed.updates.unwrap_or_default(),
        };
        Self::curate(store, run_id, Curation::Archive { page_id: parsed.id }, &provenance)
    }

    fn curate(store: &Store, run_id: i64, curation: Curation, provenance: &Provenance) -> Result<ToolOutput, String> {
        let runs = feeder_gardener::GardenerStore::new(store).map_err(|e| e.to_string())?;
        if store.is_curator_chat_run(run_id).map_err(|e| e.to_string())? {
            let proposal = store.propose_gardener_run(&runs, run_id, curation, provenance).map_err(|e| e.to_string())?;
            let action_phrase = match proposal.action {
                feeder_core::ChangeAction::Created => "creating",
                feeder_core::ChangeAction::Revised => "revising",
                feeder_core::ChangeAction::Archived => "archiving",
                feeder_core::ChangeAction::Restored => "restoring",
            };
            let text = format!(
                "Proposed {action_phrase} “{}” (proposal #{}). The person can apply or dismiss this in chat.",
                proposal.title, proposal.id
            );
            return Ok(ToolOutput::text(
                text,
                json!({
                    "proposal_id": proposal.id,
                    "status": proposal.status.as_str(),
                    "action": proposal.action.as_str(),
                    "title": proposal.title,
                    "page_id": proposal.page_id,
                    "source_updates": proposal.source_updates,
                    "source_flags": proposal.source_flags,
                }),
            ));
        }
        let done = store.curate_gardener_run(&runs, run_id, curation, provenance).map_err(|e| e.to_string())?;
        let text = format!(
            "{} page #{}: {}. Change #{} can be reverted by the person.",
            done.change.action.label(),
            done.page.id,
            done.page.title,
            done.change.id
        );
        let page_json = gardener_page_json(&done.page, project_name(store, &done.page).as_deref());
        Ok(ToolOutput::text(
            text,
            json!({
                "change_id": done.change.id,
                "action": done.change.action.as_str(),
                "page": page_json,
                "source_updates": done.change.source_updates,
                "source_flags": done.change.source_flags,
            }),
        ))
    }

    fn dismiss_flag(store: &Store, run_id: i64, args: &Value) -> Result<ToolOutput, String> {
        let parsed: DismissFlagArgs = decode_args("dismiss_flag", args)?;
        let reason = parsed.reason.trim().to_string();
        if reason.is_empty() {
            return Err("`reason` is required: say why it isn't a real gap".into());
        }
        let flag = store.dismiss_gardener_flag(run_id, parsed.id, &reason).map_err(|e| e.to_string())?;
        Ok(ToolOutput::text(format!("Dismissed flag #{}.", flag.id), json!({ "id": flag.id, "status": flag.status.as_str() })))
    }
}

fn gardener_page_json(p: &feeder_core::Page, project: Option<&str>) -> Value {
    let mut v = page_json_with(p, project);
    v["human_edited"] = json!(p.human_edited);
    v
}

fn gardener_page_summary_json(p: &feeder_core::Page, project: Option<&str>) -> Value {
    let mut v = page_summary_json_with(p, project);
    v["human_edited"] = json!(p.human_edited);
    v
}

pub(super) fn tools(mode: SessionMode, is_chat: bool) -> Vec<Value> {
    let id = json!({ "type": "integer", "description": "Library page id." });
    let ids = |what: &str| json!({ "type": "array", "items": { "type": "integer" }, "description": what });
    let reason = json!({ "type": "string", "description": "One line on why, for the person reading the change log." });
    let write_desc = if is_chat {
        "Propose adding a page or revising one with `id` (send its full new title and body). Must cite at least one flag or update. On human_edited pages, keep the title and existing body and only append. Creates a proposal card for the person to apply or dismiss."
    } else {
        "Add a page, or revise one with `id` (send its full new title and body). Must cite at least one flag or update. On human_edited pages, keep the title and existing body and only append."
    };
    let archive_desc = if is_chat {
        "Propose archiving an outdated page out of search (kept for the record). Not allowed on human_edited pages. Must cite a flag or update. Creates a proposal card for the person to apply or dismiss."
    } else {
        "Take an outdated page out of search (kept for the record). Not allowed on human_edited pages. Must cite a flag or update."
    };
    let mut tools = vec![
        json!({
            "name": "search_notebook",
            "title": "Search the Library",
            "description": "Search Library pages by words, kind, topic, or tag. Returns titles, excerpts, and human_edited markers; open full pages with read_page.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "query": { "type": "string", "description": "Words to match in title, tags, or body." },
                    "kind": { "type": "string", "enum": ["note", "fix", "pitfall", "pattern", "decision"] },
                    "topic": { "type": "string" },
                    "tag": { "type": "string" },
                    "include_archived": { "type": "boolean" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 25 }
                }
            },
            "annotations": ann_read_only()
        }),
        json!({
            "name": "read_page",
            "title": "Read a Library page",
            "description": "Read one Library page in full.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": { "id": id },
                "required": ["id"]
            },
            "annotations": ann_read_only()
        }),
        json!({
            "name": "list_flags",
            "title": "List open flags",
            "description": "What agents reported missing, wrong or outdated, with any suggested fix.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {}
            },
            "annotations": ann_read_only()
        }),
        json!({
            "name": "read_traces",
            "title": "Read recent Feed updates",
            "description": "Agent updates in the session scope with the person's replies. Filter with update_id, project (in global sessions), or query.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "limit": { "type": "integer", "minimum": 1, "maximum": MAX_TRACES },
                    "update_id": { "type": "integer" },
                    "project": { "type": "string" },
                    "query": { "type": "string" }
                }
            },
            "annotations": ann_read_only()
        }),
        json!({
            "name": "write_page",
            "title": "Write or revise a page",
            "description": write_desc,
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "id": id,
                    "title": { "type": "string" },
                    "body": { "type": "string", "description": "Markdown. Link useful current notes as [title](feeder://library/ID)." },
                    "topic": { "type": "string", "description": "Short slug such as rust, design, tooling or general. Inferred when omitted." },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "kind": { "type": "string", "enum": ["note", "fix", "pitfall", "pattern", "decision"] },
                    "shared": { "type": "boolean", "description": "Set true in a Library-wide session to file a shared cross-project note instead of inferring a project from sources." },
                    "reason": reason,
                    "flags": ids("Open flag ids this fixes; they are resolved with it."),
                    "updates": ids("Feed update ids this draws on.")
                },
                "required": ["title", "body", "reason"]
            },
            "annotations": ann_local_write()
        }),
        json!({
            "name": "archive_page",
            "title": "Archive a page",
            "description": archive_desc,
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "id": id,
                    "reason": reason,
                    "flags": ids("Open flag ids this fixes."),
                    "updates": ids("Feed update ids this draws on.")
                },
                "required": ["id", "reason"]
            },
            "annotations": ann_local_write()
        }),
        json!({
            "name": "dismiss_flag",
            "title": "Dismiss a flag",
            "description": "Close a flag that isn't a real gap, with the reason.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "id": { "type": "integer", "description": "Flag id." },
                    "reason": { "type": "string" }
                },
                "required": ["id", "reason"]
            },
            "annotations": ann_local_write()
        }),
    ];
    tools.extend(super::curator_skills::tool_definitions());
    tools.retain(|tool| tool["name"].as_str().is_some_and(|name| tool_names(mode).contains(&name)));
    tools
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use feeder_core::gardener::{Backend, SessionMode};
    use feeder_core::{HUMAN_AUTHOR, NewUpdate, OnSimilar, PageDraft, Project};
    use feeder_gardener::GardenerStoreExt;

    fn test_server(tag: &str, home: &TempDir) -> (TempDir, Server) {
        let work = TempDir::new(&format!("{tag}-work"));
        let server = Server::new(None, work.path().to_path_buf(), Some(home.path().to_path_buf()));
        (work, server)
    }

    fn note(store: &Store, project: Option<&Project>, title: &str, body: &str) -> i64 {
        store.create_page(PageDraft::new(title, body), HUMAN_AUTHOR, project.map(|p| p.id), OnSimilar::Allow).unwrap().id
    }

    fn post(store: &Store, project: &Project, body: &str) -> i64 {
        store.post(project.id, NewUpdate { agent: "Codex".into(), body: body.into(), ..NewUpdate::default() }).unwrap().id
    }

    fn expect_err(result: Result<ToolOutput, String>) -> String {
        match result {
            Ok(_) => panic!("expected the call to be refused"),
            Err(err) => err,
        }
    }

    #[test]
    fn every_mode_advertises_only_its_allowed_tools() {
        for mode in [SessionMode::Ask, SessionMode::Review] {
            for chat in [false, true] {
                let tools = tools(mode, chat);
                let advertised: Vec<&str> = tools.iter().filter_map(|tool| tool["name"].as_str()).collect();
                assert_eq!(advertised, tool_names(mode), "{mode:?} chat={chat}");
                for tool in &tools {
                    assert!(tool["inputSchema"].is_object(), "{} has no input schema", tool["name"]);
                    assert!(tool["annotations"].is_object(), "{} has no annotations", tool["name"]);
                }
            }
        }
        let ask_tools = tools(SessionMode::Ask, false);
        let ask: Vec<&str> = ask_tools.iter().filter_map(|tool| tool["name"].as_str()).collect();
        for editing in ["write_page", "archive_page", "dismiss_flag"] {
            assert!(!ask.contains(&editing), "Ask sessions must not advertise {editing}");
        }
    }

    #[test]
    fn chat_sessions_describe_edits_as_proposals() {
        let description = |list: &[Value], name: &str| -> String {
            list.iter().find(|tool| tool["name"] == name).and_then(|tool| tool["description"].as_str()).unwrap_or_default().to_string()
        };
        let review = tools(SessionMode::Review, false);
        let chat = tools(SessionMode::Review, true);
        assert!(!description(&review, "write_page").contains("proposal card"));
        assert!(description(&chat, "write_page").contains("proposal card"));
        assert!(!description(&review, "archive_page").contains("proposal card"));
        assert!(description(&chat, "archive_page").contains("proposal card"));
    }

    #[test]
    fn list_flags_returns_the_full_flag_record_as_structured_data() {
        let home = TempDir::new("mcp-gardener-flags");
        let (_work, server) = test_server("mcp-gardener-flags", &home);
        let run = {
            let store = Store::open(home.path()).unwrap();
            store
                .flag_knowledge_with_source(
                    feeder_core::NewFlag {
                        kind: feeder_core::FlagKind::Missing,
                        page_id: None,
                        project_id: None,
                        note: "No note on deploy order.".into(),
                        suggestion: Some("Write one.".into()),
                    },
                    "Codex",
                    None,
                )
                .unwrap();
            store.start_curator_run(Backend::Codex, Scope::Notebook, SessionMode::Review).unwrap()
        };
        let listed = server.gardener_call(run, "list_flags", &json!({})).unwrap();
        assert!(listed.text.contains("No note on deploy order."));
        let flag = &listed.data["flags"][0];
        assert_eq!(flag["status"], "open");
        assert!(flag["created_at"].is_i64(), "{flag}");
    }

    #[test]
    fn curator_mode_reports_the_mode_and_drops_ended_sessions() {
        let home = TempDir::new("mcp-gardener-mode");
        let (_work, server) = test_server("mcp-gardener-mode", &home);
        let store = Store::open(home.path()).unwrap();
        let run = store.start_curator_run(Backend::Codex, Scope::Notebook, SessionMode::Ask).unwrap();
        assert_eq!(server.curator_mode(run).unwrap(), (SessionMode::Ask, false));
        store.finish_gardener_run(run, None, None).unwrap();
        assert!(server.curator_mode(run).is_err(), "an ended session has no mode");
    }

    #[test]
    fn an_ask_session_refuses_edit_tools_even_when_called_directly() {
        let home = TempDir::new("mcp-gardener-ask");
        let (_work, server) = test_server("mcp-gardener-ask", &home);
        let run = {
            let store = Store::open(home.path()).unwrap();
            store.start_curator_run(Backend::Codex, Scope::Notebook, SessionMode::Ask).unwrap()
        };
        for name in ["write_page", "archive_page", "dismiss_flag", "post_update"] {
            let args = json!({ "id": 1, "title": "T", "body": "B", "reason": "R" });
            let err = expect_err(server.gardener_call(run, name, &args));
            assert_eq!(err, format!("tool unavailable in this Curator session: {name}"));
        }
    }

    #[test]
    fn an_ask_session_can_list_skills_and_suggest_a_cleanup_without_changing_anything() {
        let home = TempDir::new("mcp-gardener-skills");
        let (_work, server) = test_server("mcp-gardener-skills", &home);
        let run = {
            let store = Store::open(home.path()).unwrap();
            for name in ["coss-forms", "impeccable"] {
                store.create_skill(&feeder_core::SkillDraft::new(name, format!("Does {name}."), "Body.")).unwrap();
            }
            store.start_curator_run(Backend::Codex, Scope::Notebook, SessionMode::Ask).unwrap()
        };
        let listed = server.gardener_call(run, "list_skill_inventory", &json!({ "query": "coss" })).unwrap();
        assert_eq!(listed.data["skills"].as_array().unwrap().len(), 1);
        assert!(listed.text.contains("coss-forms"));
        let args = json!({ "summary": "Drop coss", "skills": [{ "name": "coss-forms", "reason": "No longer used" }] });
        let suggested = server.gardener_call(run, "suggest_skill_cleanup", &args).unwrap();
        assert!(suggested.text.contains("Nothing has changed yet"));
        let store = Store::open(home.path()).unwrap();
        let pending = store.pending_skill_suggestion().unwrap().unwrap();
        assert_eq!(pending.run_id, Some(run));
        assert_eq!(pending.skills[0].name, "coss-forms");
        assert!(store.skill("coss-forms").unwrap().is_some());
        let unknown = json!({ "skills": [{ "name": "nope", "reason": "x" }] });
        assert!(expect_err(server.gardener_call(run, "suggest_skill_cleanup", &unknown)).contains("`nope`"));
    }

    #[test]
    fn gardener_arguments_reject_unknown_fields_and_missing_ids() {
        let home = TempDir::new("mcp-gardener-args");
        let (_work, server) = test_server("mcp-gardener-args", &home);
        let run = {
            let store = Store::open(home.path()).unwrap();
            store.start_curator_run(Backend::Codex, Scope::Notebook, SessionMode::Review).unwrap()
        };
        let err = expect_err(server.gardener_call(run, "read_page", &json!({})));
        assert!(err.contains("missing field `id`"), "{err}");
        let err = expect_err(server.gardener_call(run, "read_page", &json!({ "id": 1, "extra": true })));
        assert!(err.contains("unknown field"), "{err}");
        let err = expect_err(server.gardener_call(run, "list_flags", &json!({ "status": "open" })));
        assert!(err.contains("unknown field"), "{err}");
        let err = expect_err(server.gardener_call(run, "read_traces", &json!({ "updateid": 1 })));
        assert!(err.contains("unknown field"), "{err}");
    }

    #[test]
    fn writes_refuse_a_shared_revision_and_dismissals_need_a_reason() {
        let home = TempDir::new("mcp-gardener-write");
        let (_work, server) = test_server("mcp-gardener-write", &home);
        let (page_id, run) = {
            let store = Store::open(home.path()).unwrap();
            let page_id = note(&store, None, "Release order", "Run scripts/changelog.sh --check.");
            let run = store.start_curator_run(Backend::Codex, Scope::Notebook, SessionMode::Review).unwrap();
            (page_id, run)
        };
        let err = expect_err(server.gardener_call(run, "write_page", &json!({ "id": page_id, "title": "T", "body": "B", "shared": true })));
        assert!(err.contains("`shared` only applies when creating a new note without `id`"), "{err}");
        let err = expect_err(server.gardener_call(run, "dismiss_flag", &json!({ "id": 3, "reason": "   " })));
        assert!(err.contains("`reason` is required"), "{err}");
    }

    #[test]
    fn reading_a_note_from_another_project_is_refused() {
        let home = TempDir::new("mcp-gardener-read-scope");
        let (_work, server) = test_server("mcp-gardener-read-scope", &home);
        let (own, other, shared, run) = {
            let store = Store::open(home.path()).unwrap();
            let alpha = store.project_named("Alpha", None).unwrap();
            let beta = store.project_named("Beta", None).unwrap();
            let own = note(&store, Some(&alpha), "Alpha deploy", "Use the deployment checklist.");
            let other = note(&store, Some(&beta), "Beta deploy", "Use the other checklist.");
            let shared = note(&store, None, "Shared deploy", "Prefer a short smoke test.");
            let run = store.start_curator_run(Backend::Codex, Scope::Project(alpha.id), SessionMode::Review).unwrap();
            (own, other, shared, run)
        };
        let own_read = server.gardener_call(run, "read_page", &json!({ "id": own })).unwrap();
        assert_eq!(own_read.data["body"], json!("Use the deployment checklist."));
        let shared_read = server.gardener_call(run, "read_page", &json!({ "id": shared })).unwrap();
        assert_eq!(shared_read.data["body"], json!("Prefer a short smoke test."));
        assert!(shared_read.text.contains("cannot edit it"), "{}", shared_read.text);
        let err = expect_err(server.gardener_call(run, "read_page", &json!({ "id": other })));
        assert!(err.contains("in this session"), "{err}");
    }

    #[test]
    fn traces_stay_inside_a_project_scoped_session_and_clamp_the_limit() {
        let home = TempDir::new("mcp-gardener-traces");
        let (_work, server) = test_server("mcp-gardener-traces", &home);
        let (beta_update, run) = {
            let store = Store::open(home.path()).unwrap();
            let alpha = store.project_named("Alpha", None).unwrap();
            let beta = store.project_named("Beta", None).unwrap();
            post(&store, &alpha, "Done: first alpha update.");
            post(&store, &alpha, "Done: second alpha update.");
            let beta_update = post(&store, &beta, "Done: beta update.");
            let run = store.start_curator_run(Backend::Codex, Scope::Project(alpha.id), SessionMode::Review).unwrap();
            (beta_update, run)
        };

        let all = server.gardener_call(run, "read_traces", &json!({})).unwrap();
        let traces = all.data["traces"].as_array().unwrap();
        assert_eq!(traces.len(), 2);
        assert!(traces.iter().all(|trace| trace["project"] == json!("Alpha")));
        assert!(all.text.contains("second alpha update"));

        let one = server.gardener_call(run, "read_traces", &json!({ "limit": 0 })).unwrap();
        assert_eq!(one.data["traces"].as_array().map(Vec::len), Some(1), "limit 0 clamps to one");

        let err = expect_err(server.gardener_call(run, "read_traces", &json!({ "project": "Beta" })));
        assert!(err.contains("outside this Curator session scope"), "{err}");
        let err = expect_err(server.gardener_call(run, "read_traces", &json!({ "update_id": beta_update })));
        assert!(err.contains("no Feed update"), "{err}");
    }
}
