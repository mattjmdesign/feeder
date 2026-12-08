use std::collections::HashSet;

use feeder_core::{FlagKind, Kind, NewFlag, PageFilter, Store, now_ms};
use serde::Deserialize;
use serde_json::{Value, json};

use super::protocol::{ann_local_write, ann_read_only, decode_args, non_empty, project_path_schema, project_schema};
use super::{Server, ToolOutput};
use crate::notebook::{page_json_with, page_summaries_json, project_name};
use std::fmt::Write as _;

pub(super) const TOOLS: [&str; 6] =
    ["search_library", "read_library", "flag_knowledge", "search_notebook", "read_page", "mark_page_helped"];

const MAX_READ_NOTES: usize = 5;
const MAX_BATCH_IDS: usize = 20;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchLibraryArgs {
    query: Option<String>,
    kind: Option<String>,
    topic: Option<String>,
    tag: Option<String>,
    project: Option<String>,
    project_path: Option<String>,
    include_archived: Option<bool>,
    limit: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadLibraryArgs {
    id: Option<i64>,
    ids: Option<Vec<i64>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FlagKnowledgeArgs {
    kind: Option<String>,
    note: String,
    page_id: Option<i64>,
    update_id: Option<i64>,
    suggestion: Option<String>,
    project: Option<String>,
    project_path: Option<String>,
    shared: Option<bool>,
    helped_notes: Option<Vec<i64>>,
    agent: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MarkPageHelpedArgs {
    id: i64,
}

pub(super) fn dedup_ids(ids: impl IntoIterator<Item = i64>, max: usize, label: &str) -> Result<Vec<i64>, String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for id in ids {
        if seen.insert(id) {
            out.push(id);
            if out.len() > max {
                return Err(format!("pass at most {max} {label} per call"));
            }
        }
    }
    Ok(out)
}

pub(super) fn validate_existing_pages(store: &Store, ids: &[i64]) -> Result<Vec<i64>, String> {
    let ids = dedup_ids(ids.iter().copied(), MAX_BATCH_IDS, "helped_notes")?;
    for &id in &ids {
        store.page(id).map_err(|e| e.to_string())?.ok_or_else(|| format!("no Library note {id}"))?;
    }
    Ok(ids)
}

pub(super) fn validate_flag_fields(
    store: &Store,
    kind_raw: Option<&str>,
    note_raw: &str,
    page_id: Option<i64>,
    suggestion_raw: Option<&str>,
) -> Result<(FlagKind, String, Option<String>), String> {
    let kind: FlagKind = kind_raw.unwrap_or("missing").parse().map_err(|e: feeder_core::Error| e.to_string())?;
    let (note, suggestion) = feeder_core::normalize_flag_text(note_raw, suggestion_raw).map_err(|e| e.to_string())?;
    if let Some(id) = page_id {
        store.page(id).map_err(|e| e.to_string())?.ok_or_else(|| format!("no Library note {id}"))?;
    }
    Ok((kind, note, suggestion))
}

impl Server {
    pub(super) fn library_call(&self, name: &str, args: &Value) -> Result<ToolOutput, String> {
        match name {
            "search_library" | "search_notebook" => self.search_library(name, args),
            "read_library" | "read_page" => self.read_library(name, args),
            "flag_knowledge" => self.flag_knowledge(args),
            "mark_page_helped" => self.mark_page_helped(args),
            _ => Err(format!("unknown tool: {name}")),
        }
    }

    fn search_library(&self, tool_name: &str, args: &Value) -> Result<ToolOutput, String> {
        let parsed: SearchLibraryArgs = decode_args(tool_name, args)?;
        let query = non_empty(parsed.query).unwrap_or_default();
        let limit = parsed.limit.unwrap_or(8).clamp(1, 25) as usize;
        let kind = non_empty(parsed.kind).map(|k| k.parse::<Kind>()).transpose().map_err(|e| e.to_string())?;
        let topic = non_empty(parsed.topic);
        let tag = non_empty(parsed.tag).map(|t| t.to_lowercase());
        let project = non_empty(parsed.project);
        let project_path = non_empty(parsed.project_path);
        let store = self.open_store()?;
        let scoped_project = match self.explicit_project_id(&store, project, project_path)? {
            Some(id) => Some(store.project(id).map_err(|e| e.to_string())?.ok_or_else(|| format!("no project {id}"))?),
            None => None,
        };
        let filter = PageFilter { kind, topic, tag, project_id: None, include_archived: parsed.include_archived.unwrap_or(false) };
        let hits = match &scoped_project {
            Some(p) => store.search_project_notes(p.id, &query, &filter, limit),
            None => store.search_pages(&query, &filter, limit),
        }
        .map_err(|e| e.to_string())?;
        let text = if hits.is_empty() {
            if query.is_empty() {
                "No Library notes match those filters. Use flag_knowledge with a lesson draft in suggestion for Curator.".to_string()
            } else {
                format!(
                    "Nothing in the Library matches “{query}”. If you work out a reusable answer, use flag_knowledge with a lesson draft in suggestion for Curator."
                )
            }
        } else {
            let mut out = format!("{} note(s), best match first. Open one with read_library:", hits.len());
            for p in &hits {
                let _ = write!(out, "\n- {}", p.summary_line());
            }
            out
        };
        let pages = page_summaries_json(&store, &hits)?;
        Ok(ToolOutput::text(
            text,
            json!({
                "query": query,
                "project": scoped_project.as_ref().map(|p| p.name.as_str()),
                "pages": pages,
            }),
        ))
    }

    fn read_library(&self, tool_name: &str, args: &Value) -> Result<ToolOutput, String> {
        let parsed: ReadLibraryArgs = decode_args(tool_name, args)?;
        let used_ids_array = parsed.ids.is_some();
        let combined = parsed.id.into_iter().chain(parsed.ids.unwrap_or_default());
        let ids = dedup_ids(combined, MAX_READ_NOTES, "Library note IDs")?;
        if ids.is_empty() {
            return Err("pass `id` or non-empty `ids` (up to 5 Library note IDs)".into());
        }
        let store = self.open_store()?;
        let now = now_ms();
        let mut rendered = Vec::with_capacity(ids.len());
        let mut data_pages = Vec::with_capacity(ids.len());
        for id in ids {
            let page = store.page(id).map_err(|e| e.to_string())?.ok_or_else(|| format!("no Library note {id}"))?;
            let project = project_name(&store, &page);
            rendered.push(page.to_markdown(project.as_deref(), now));
            data_pages.push(page_json_with(&page, project.as_deref()));
        }
        if !used_ids_array && data_pages.len() == 1 {
            let text = rendered.into_iter().next().unwrap_or_default();
            let data = data_pages.into_iter().next().unwrap_or_default();
            return Ok(ToolOutput::text(text, data));
        }
        Ok(ToolOutput::text(rendered.join("\n\n---\n\n"), json!({ "pages": data_pages })))
    }

    fn mark_page_helped(&self, args: &Value) -> Result<ToolOutput, String> {
        let parsed: MarkPageHelpedArgs = decode_args("mark_page_helped", args)?;
        let store = self.open_store()?;
        let page = store.mark_page_helped(parsed.id).map_err(|e| e.to_string())?;
        let project = project_name(&store, &page);
        Ok(ToolOutput::text(format!("Noted: page #{} has helped {}×.", page.id, page.helped), page_json_with(&page, project.as_deref())))
    }

    fn flag_knowledge(&self, args: &Value) -> Result<ToolOutput, String> {
        let parsed: FlagKnowledgeArgs = decode_args("flag_knowledge", args)?;
        let shared = parsed.shared.unwrap_or(false);
        let project = non_empty(parsed.project);
        let project_path = non_empty(parsed.project_path);
        if shared && (project.is_some() || project_path.is_some()) {
            return Err("pass either `project`/`project_path` or `shared: true`, not both".into());
        }
        let store = self.open_store()?;
        let (kind, note, suggestion) =
            validate_flag_fields(&store, non_empty(parsed.kind).as_deref(), &parsed.note, parsed.page_id, parsed.suggestion.as_deref())?;
        let helped_ids = validate_existing_pages(&store, &parsed.helped_notes.unwrap_or_default())?;
        let update_project_id = match parsed.update_id {
            Some(uid) => Some(store.update(uid).map_err(|e| e.to_string())?.ok_or_else(|| format!("no Feed update {uid}"))?.project_id),
            None => None,
        };
        let project_id = if shared {
            None
        } else if let Some(id) = self.explicit_project_id(&store, project, project_path)? {
            Some(id)
        } else if let Some(pid) = update_project_id {
            Some(pid)
        } else {
            self.resolve_project(&store, None, None, false)?.map(|p| p.id)
        };
        let agent = self.resolve_agent(non_empty(parsed.agent).as_deref());
        let flag = NewFlag { kind, page_id: parsed.page_id, project_id, note, suggestion };
        let flag = store.flag_knowledge_with_source(flag, &agent, parsed.update_id).map_err(|e| e.to_string())?;
        for &pid in &helped_ids {
            store.mark_page_helped(pid).map_err(|e| e.to_string())?;
        }
        let mut text = format!("Flagged #{} ({}) for the next Curator review.", flag.id, flag.kind);
        if !helped_ids.is_empty() {
            let _ = write!(text, " Marked {} note(s) helpful.", helped_ids.len());
        }
        Ok(ToolOutput::text(
            text,
            json!({
                "id": flag.id,
                "kind": flag.kind.as_str(),
                "page_id": flag.page_id,
                "project_id": flag.project_id,
                "source_update_id": flag.source_update_id,
                "helped_notes": helped_ids,
                "status": "open"
            }),
        ))
    }
}

pub(super) fn tools() -> Vec<Value> {
    let kind = json!({
        "type": "string",
        "enum": ["note", "fix", "pitfall", "pattern", "decision"]
    });
    let id = json!({ "type": "integer" });
    vec![
        json!({
            "name": "search_library",
            "description": "Search the shared Library across projects or one project plus shared notes. Omit query to browse. Returns titles and excerpts; open notes with read_library.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "query": { "type": "string" },
                    "kind": kind,
                    "topic": { "type": "string" },
                    "tag": { "type": "string" },
                    "project": project_schema(),
                    "project_path": project_path_schema(),
                    "include_archived": { "type": "boolean" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 25, "description": "Default 8." }
                }
            },
            "annotations": ann_read_only()
        }),
        json!({
            "name": "read_library",
            "description": "Read one (`id`) or up to 5 (`ids`) Library notes.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "id": id,
                    "ids": { "type": "array", "items": { "type": "integer" }, "maxItems": MAX_READ_NOTES }
                }
            },
            "annotations": ann_read_only()
        }),
        json!({
            "name": "flag_knowledge",
            "description": "Search the Library first. Flag missing, wrong or outdated knowledge for Curator with a lesson draft in `suggestion`.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "kind": { "type": "string", "enum": ["missing", "wrong", "outdated"] },
                    "note": { "type": "string", "description": "What is missing or wrong (4-2000 chars)." },
                    "page_id": { "type": "integer" },
                    "update_id": { "type": "integer" },
                    "suggestion": { "type": "string", "description": "Lesson draft (<= 10,000 chars)." },
                    "project": project_schema(),
                    "project_path": project_path_schema(),
                    "shared": { "type": "boolean" },
                    "helped_notes": { "type": "array", "items": { "type": "integer" }, "maxItems": MAX_BATCH_IDS },
                    "agent": { "type": "string" }
                },
                "required": ["note"]
            },
            "annotations": ann_local_write()
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALIASES: [(&str, &str); 2] = [("search_notebook", "search_library"), ("read_page", "read_library")];
    const HIDDEN: [&str; 3] = ["search_notebook", "read_page", "mark_page_helped"];

    #[test]
    fn every_callable_library_tool_is_advertised_or_a_named_alias() {
        let list = tools();
        let advertised: Vec<&str> = list.iter().filter_map(|tool| tool["name"].as_str()).collect();
        for name in TOOLS {
            assert!(advertised.contains(&name) || HIDDEN.contains(&name), "{name} is callable but neither advertised nor declared hidden");
            assert!(!(advertised.contains(&name) && HIDDEN.contains(&name)), "{name} is both advertised and hidden");
        }
        for (alias, target) in ALIASES {
            assert!(HIDDEN.contains(&alias), "alias {alias} must be hidden");
            assert!(advertised.contains(&target), "alias {alias} points at unadvertised {target}");
        }
        for name in &advertised {
            assert!(TOOLS.contains(name), "{name} is advertised but not dispatched");
        }
        for tool in &list {
            assert!(tool["inputSchema"].is_object(), "{} has no input schema", tool["name"]);
            assert!(tool["annotations"].is_object(), "{} has no annotations", tool["name"]);
        }
    }

    use crate::test_support::TempDir;
    use feeder_core::{HUMAN_AUTHOR, OnSimilar, PageDraft};

    fn test_server(tag: &str) -> (TempDir, TempDir, Server) {
        let home = TempDir::new(tag);
        let work = TempDir::new(&format!("{tag}-work"));
        let server = Server::new(Some("codex".into()), work.path().to_path_buf(), Some(home.path().to_path_buf()));
        (home, work, server)
    }

    fn note(store: &Store, title: &str, body: &str) -> feeder_core::Page {
        store.create_page(PageDraft::new(title, body), HUMAN_AUTHOR, None, OnSimilar::Allow).unwrap()
    }

    fn expect_err(result: Result<ToolOutput, String>) -> String {
        match result {
            Ok(_) => panic!("expected the call to be refused"),
            Err(err) => err,
        }
    }

    #[test]
    fn dedup_ids_keeps_first_seen_order_and_caps_unique_ids() {
        assert_eq!(dedup_ids([3, 1, 3, 2, 1], 10, "ids").unwrap(), [3, 1, 2]);
        assert_eq!(dedup_ids([7, 7], 1, "ids").unwrap(), [7], "repeats do not count against the cap");
        assert!(dedup_ids(std::iter::empty(), 3, "ids").unwrap().is_empty());
        let err = dedup_ids([1, 2], 1, "Library note IDs").unwrap_err();
        assert_eq!(err, "pass at most 1 Library note IDs per call");
    }

    #[test]
    fn read_library_requires_an_id_and_rejects_unknown_or_mistyped_arguments() {
        let (_home, _work, server) = test_server("mcp-read-library-args");
        for args in [json!({}), json!({ "ids": [] })] {
            let err = expect_err(server.library_call("read_library", &args));
            assert!(err.contains("pass `id` or non-empty `ids`"), "{err}");
        }
        let err = expect_err(server.library_call("read_library", &json!({ "id": "42" })));
        assert!(err.contains("invalid arguments for `read_library`"), "{err}");
        let err = expect_err(server.library_call("read_library", &json!({ "id": 1, "idz": 2 })));
        assert!(err.contains("unknown field"), "{err}");
        let err = expect_err(server.library_call("read_library", &json!(42)));
        assert!(err.contains("expected a JSON object"), "{err}");
    }

    #[test]
    fn reading_one_id_returns_the_page_while_ids_returns_a_pages_envelope() {
        let (home, _work, server) = test_server("mcp-read-library-shape");
        let page = {
            let store = Store::open(home.path()).unwrap();
            note(&store, "Busy timeout", "Set PRAGMA busy_timeout = 5000.")
        };

        let single = server.library_call("read_library", &json!({ "id": page.id })).unwrap();
        assert_eq!(single.data["title"], json!("Busy timeout"));
        assert_eq!(single.data["body"], json!("Set PRAGMA busy_timeout = 5000."));
        assert!(single.data.get("pages").is_none(), "a single id returns the page itself");
        assert!(single.text.contains("PRAGMA busy_timeout"));

        let batch = server.library_call("read_library", &json!({ "ids": [page.id, page.id] })).unwrap();
        assert_eq!(batch.data["pages"].as_array().map(Vec::len), Some(1), "repeated ids read once");
        assert_eq!(batch.data["pages"][0]["id"], json!(page.id));
        assert!(batch.text.contains("PRAGMA busy_timeout"));

        let combined = server.library_call("read_library", &json!({ "id": page.id, "ids": [page.id] })).unwrap();
        assert_eq!(combined.data["pages"].as_array().map(Vec::len), Some(1));
    }

    #[test]
    fn read_library_refuses_more_than_five_unique_ids() {
        let (_home, _work, server) = test_server("mcp-read-library-cap");
        let err = expect_err(server.library_call("read_library", &json!({ "ids": [1, 2, 3, 4, 5, 6] })));
        assert_eq!(err, "pass at most 5 Library note IDs per call");
        let err = expect_err(server.library_call("read_library", &json!({ "ids": [9, 9, 9, 9, 9, 9] })));
        assert_eq!(err, "no Library note 9", "repeats dedup before the cap is checked");
    }

    #[test]
    fn search_library_clamps_the_limit_and_rejects_unknown_filters() {
        let (home, _work, server) = test_server("mcp-search-library-args");
        {
            let store = Store::open(home.path()).unwrap();
            for title in ["One", "Two", "Three"] {
                note(&store, title, "Body.");
            }
        }
        let floor = server.library_call("search_library", &json!({ "limit": 0 })).unwrap();
        assert_eq!(floor.data["pages"].as_array().map(Vec::len), Some(1), "limit 0 clamps to one");
        let ceiling = server.library_call("search_library", &json!({ "limit": 100 })).unwrap();
        assert_eq!(ceiling.data["pages"].as_array().map(Vec::len), Some(3));
        assert_eq!(ceiling.data["query"], json!(""));

        let err = expect_err(server.library_call("search_library", &json!({ "kind": "tutorial" })));
        assert!(err.contains("unknown kind"), "{err}");
        let err = expect_err(server.library_call("search_library", &json!({ "querry": "x" })));
        assert!(err.contains("unknown field"), "{err}");
        let err = expect_err(server.library_call("search_library", &json!({ "project": "Nope" })));
        assert!(err.contains("no project called Nope"), "{err}");
    }

    #[test]
    fn flag_knowledge_validates_kind_note_page_and_shared_scope() {
        let (home, _work, server) = test_server("mcp-flag-args");
        let page = {
            let store = Store::open(home.path()).unwrap();
            note(&store, "Release order", "Run scripts/changelog.sh --check.")
        };

        let err =
            expect_err(server.library_call("flag_knowledge", &json!({ "note": "A long enough note", "shared": true, "project": "Alpha" })));
        assert!(err.contains("not both"), "{err}");

        let err = expect_err(server.library_call("flag_knowledge", &json!({ "note": "A long enough note", "kind": "guess" })));
        assert!(err.contains("unknown flag kind"), "{err}");

        let err = expect_err(server.library_call("flag_knowledge", &json!({ "note": "no" })));
        assert!(err.contains("say what's missing or wrong"), "{err}");

        let err = expect_err(server.library_call("flag_knowledge", &json!({ "note": "A long enough note", "page_id": 999 })));
        assert_eq!(err, "no Library note 999");

        let err = expect_err(server.library_call("flag_knowledge", &json!({ "note": "A long enough note", "project": "Nope" })));
        assert!(err.contains("no project called Nope"), "{err}");
        let store = Store::open(home.path()).unwrap();
        assert!(store.flags(None, 50).unwrap().is_empty(), "an unresolved project must not file a shared flag");

        let accepted = server.library_call("flag_knowledge", &json!({ "note": "A long enough note", "page_id": page.id })).unwrap();
        assert_eq!(accepted.data["page_id"], json!(page.id));
    }

    #[test]
    fn flag_knowledge_dedups_helped_notes_and_marks_each_once() {
        let (home, _work, server) = test_server("mcp-flag-helped");
        let page = {
            let store = Store::open(home.path()).unwrap();
            note(&store, "Busy timeout", "Set PRAGMA busy_timeout = 5000.")
        };

        let out = server
            .library_call(
                "flag_knowledge",
                &json!({
                    "note": "Capture the busy timeout rule",
                    "suggestion": "## Timeout\n\nSet PRAGMA busy_timeout.",
                    "helped_notes": [page.id, page.id]
                }),
            )
            .unwrap();
        assert_eq!(out.data["kind"], json!("missing"), "kind defaults to missing");
        assert_eq!(out.data["helped_notes"], json!([page.id]));
        assert_eq!(out.data["status"], json!("open"));
        assert!(out.text.contains("Marked 1 note(s) helpful"), "{}", out.text);

        let store = Store::open(home.path()).unwrap();
        assert_eq!(store.page(page.id).unwrap().unwrap().helped, 1, "a repeated id is marked once");
        assert_eq!(store.flags(Some(feeder_core::FlagStatus::Open), 10).unwrap().len(), 1);
    }

    #[test]
    fn flag_knowledge_caps_helped_notes_and_rejects_missing_ones() {
        let (_home, _work, server) = test_server("mcp-flag-helped-cap");
        let many: Vec<i64> = (1..=21).collect();
        let err = expect_err(server.library_call("flag_knowledge", &json!({ "note": "A long enough note", "helped_notes": many })));
        assert_eq!(err, "pass at most 20 helped_notes per call");
        let err = expect_err(server.library_call("flag_knowledge", &json!({ "note": "A long enough note", "helped_notes": [999] })));
        assert_eq!(err, "no Library note 999");
    }
}
