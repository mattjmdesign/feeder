use feeder_core::{GUIDE, MAX_CHARS, NOTEBOOK_GUIDE, PageFilter, ago, now_ms};
use serde_json::{Value, json};

use super::Server;
use super::protocol::rpc_error;
use crate::project_json;
use crate::render::{media_lines, pending_decision_line, unread_reply_line};
use std::fmt::Write as _;

impl Server {
    pub(super) fn resources_list(&self) -> Result<Value, String> {
        let store = self.open_store()?;
        let projects = store.projects().map_err(|e| e.to_string())?;
        let mut resources = vec![
            json!({
                "uri": "feeder://projects",
                "name": "Projects",
                "description": "All Feeder projects with update counts, attention status, active pulses, and last activity (JSON).",
                "mimeType": "application/json"
            }),
            json!({
                "uri": "feeder://pending",
                "name": "Pending decisions and unread replies",
                "description": "Unread human replies and open Decision needed / Blocked updates across active projects (Markdown).",
                "mimeType": "text/markdown"
            }),
            json!({
                "uri": "feeder://library",
                "name": "Library",
                "description": "Shared index of current Feeder Library lessons across all projects (Markdown).",
                "mimeType": "text/markdown"
            }),
            json!({
                "uri": "feeder://skills",
                "name": "Skills",
                "description": "Shared skills available through Feeder, filtered for this client (Markdown).",
                "mimeType": "text/markdown"
            }),
            json!({
                "uri": "feeder://health",
                "name": "Health",
                "description": "MCP server version, CLI link, and which local agent tools are connected (Markdown).",
                "mimeType": "text/markdown"
            }),
        ];
        for sum in projects {
            if sum.project.archived {
                continue;
            }
            resources.push(json!({
                "uri": format!("feeder://project/{}/feed", sum.project.slug),
                "name": format!("{} feed", sum.project.name),
                "description": format!("Latest updates for {}", sum.project.name),
                "mimeType": "text/markdown"
            }));
        }
        Ok(json!({ "resources": resources }))
    }

    pub(super) fn resource_templates_list(&self) -> Value {
        json!({
            "resourceTemplates": [{
                "uriTemplate": "feeder://project/{slug}/feed",
                "name": "Project feed",
                "description": "Latest updates for a Feeder project in Markdown.",
                "mimeType": "text/markdown"
            }, {
                "uriTemplate": "feeder://library/{id}",
                "name": "Library note",
                "description": "A single Feeder Library lesson in Markdown.",
                "mimeType": "text/markdown"
            }]
        })
    }

    pub(super) fn resources_read(&self, params: &Value) -> Result<Value, (i64, String)> {
        let uri = params
            .get("uri")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or((-32602, "`uri` is required".to_string()))?;
        if uri.starts_with("skill://") {
            return self.skills_resource_read(uri);
        }
        let store = self.open_store().map_err(|e| (-32603, e))?;
        if uri == "feeder://skills" {
            let text = self.skills_index_markdown().map_err(|e| (-32603, e))?;
            return Ok(json!({ "contents": [{ "uri": uri, "mimeType": "text/markdown", "text": text }] }));
        }
        if uri == "feeder://health" {
            let (text, _) = self.health_report(false).map_err(|e| (-32603, e))?;
            return Ok(json!({ "contents": [{ "uri": uri, "mimeType": "text/markdown", "text": text }] }));
        }
        if uri == "feeder://projects" {
            let now = now_ms();
            let list: Vec<Value> = store
                .projects()
                .map_err(|e| (-32603, e.to_string()))?
                .into_iter()
                .map(|p| {
                    let mut v = project_json(&p.project);
                    v["updates"] = json!(p.updates);
                    v["last_at"] = json!(p.last_at);
                    v["last_ago"] = json!(p.last_at.map(|at| ago(at, now)));
                    v["last_agent"] = json!(p.last_agent);
                    v["needs_you"] = json!(p.needs_you);
                    v["unread_replies"] = json!(p.unread_replies);
                    v["open_todos"] = json!(p.open_todos);
                    v["active_pulse"] = p
                        .active_pulse
                        .as_ref()
                        .map_or(Value::Null, |pulse| json!({ "agent": pulse.agent, "branch": pulse.branch, "status": pulse.status }));
                    v
                })
                .collect();
            let text = serde_json::to_string_pretty(&list).map_err(|e| (-32603, e.to_string()))?;
            return Ok(json!({ "contents": [{ "uri": uri, "mimeType": "application/json", "text": text }] }));
        }
        if uri == "feeder://pending" {
            let now = now_ms();
            let unread = store.unread_human_replies(None).map_err(|e| (-32603, e.to_string()))?;
            let summaries = store.projects().map_err(|e| (-32603, e.to_string()))?;
            let names: std::collections::HashMap<i64, String> = summaries.iter().map(|s| (s.project.id, s.project.name.clone())).collect();
            let needs_you: Vec<_> = summaries.into_iter().filter(|s| !s.project.archived && s.needs_you).collect();
            let mut md = String::from("# Pending decisions and unread replies\n");
            if unread.is_empty() && needs_you.is_empty() {
                md.push_str("\nNo pending decisions or unread human replies.\n");
            } else {
                if !unread.is_empty() {
                    let _ = write!(md, "\n## Unread human replies ({})\n", unread.len());
                    for r in &unread {
                        let pname = names.get(&r.project_id).map_or("Unknown", String::as_str);
                        let _ = write!(md, "\n{}\n", unread_reply_line(pname, r, now));
                    }
                }
                if !needs_you.is_empty() {
                    let _ = write!(md, "\n## Open Decision / Blocked cards ({})\n", needs_you.len());
                    for s in &needs_you {
                        let Some(pending) = s.pending.as_ref() else { continue };
                        let _ = write!(md, "\n{}\n", pending_decision_line(&s.project.name, pending, s.last_at, now));
                    }
                }
            }
            return Ok(json!({ "contents": [{ "uri": uri, "mimeType": "text/markdown", "text": md }] }));
        }
        if uri == "feeder://library" || uri == "feeder://notebook" {
            let pages = store.pages(&PageFilter::default()).map_err(|e| (-32603, e.to_string()))?;
            let mut md = String::from("# Feeder Library\n");
            if pages.is_empty() {
                md.push_str("\nNo Library notes yet.\n");
            } else {
                for p in &pages {
                    let _ = write!(md, "\n- {}\n", p.summary_line());
                }
            }
            return Ok(json!({ "contents": [{ "uri": uri, "mimeType": "text/markdown", "text": md }] }));
        }
        if let Some(id_str) = uri.strip_prefix("feeder://library/").or_else(|| uri.strip_prefix("feeder://notebook/")) {
            let id = id_str.parse::<i64>().map_err(|_| (-32002, format!("resource not found: {uri}")))?;
            let page = store.page(id).map_err(|e| (-32603, e.to_string()))?.ok_or((-32002, format!("Library note not found: {id}")))?;
            let md = page.to_markdown(crate::notebook::project_name(&store, &page).as_deref(), now_ms());
            return Ok(json!({ "contents": [{ "uri": uri, "mimeType": "text/markdown", "text": md }] }));
        }
        if let Some(rest) = uri.strip_prefix("feeder://project/")
            && let Some(slug) = rest.strip_suffix("/feed")
            && !slug.is_empty()
        {
            let project =
                store.find_project(slug).map_err(|e| (-32603, e.to_string()))?.ok_or((-32002, format!("project not found: {slug}")))?;
            let feed = store.feed(project.id, 20, None).map_err(|e| (-32603, e.to_string()))?;
            let ids: Vec<i64> = feed.iter().map(|u| u.id).collect();
            let replies = store.replies_for_updates(&ids).map_err(|e| (-32603, e.to_string()))?;
            let todos = store.todos(project.id).map_err(|e| (-32603, e.to_string()))?;
            let now = now_ms();
            let mut md = format!("# {}\n", project.name);
            if let Some(brief) = &project.brief {
                let _ = write!(md, "\n> **Brief:** {}\n", brief.replace('\n', "\n> "));
            }
            if !todos.is_empty() {
                md.push_str("\n## To-dos\n\n");
                for t in &todos {
                    let mark = if t.done { "x" } else { " " };
                    let _ = writeln!(md, "- [{mark}] {} (#{})", t.title, t.id);
                }
            }
            if feed.is_empty() {
                md.push_str("\nNo updates yet.\n");
            } else {
                for u in feed {
                    let branch = u.branch.as_deref().map_or_default(|b| format!(" · `{b}`"));
                    let diff = u.diff_stat.as_deref().map_or_default(|d| format!(" · `{d}`"));
                    let _ = write!(md, "\n## {} · {}{branch}{diff} (#{})\n\n{}\n", u.agent, ago(u.created_at, now), u.id, u.body);
                    for line in media_lines(&u) {
                        let _ = write!(md, "\n{line}\n");
                    }
                    for r in replies.iter().filter(|r| r.update_id == u.id) {
                        let _ = write!(md, "\n- **{}** ({}): {}\n", r.author, ago(r.created_at, now), r.body);
                    }
                }
            }
            return Ok(json!({ "contents": [{ "uri": uri, "mimeType": "text/markdown", "text": md }] }));
        }
        Err((-32002, format!("resource not found: {uri}")))
    }

    pub(super) fn prompts_list(&self) -> Value {
        json!({
            "prompts": [{
                "name": "update",
                "title": "Post a Feeder update",
                "description": "Write a 3-block Feed handoff (Done / Why / Next, under 900 chars) and post it with post_update."
            }, {
                "name": "lesson",
                "title": "Flag a lesson draft for Curator",
                "description": "Search the Library with search_library, then submit a full Markdown lesson draft via flag_knowledge."
            }]
        })
    }

    pub(super) fn prompts_get(&self, id: &Value, params: &Value) -> Value {
        let name = params.get("name").and_then(Value::as_str);
        match name {
            Some("update") => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "description": "Write a short 3-block Feed update and call post_update.",
                    "messages": [{
                        "role": "user",
                        "content": {
                            "type": "text",
                            "text": format!(
                                "Write a Feeder update in up to 3 short Markdown blocks separated by blank lines (under {MAX_CHARS} chars total):\n\
                                 1. `Done:`/`Shipped:`/`Fixed:` concrete outcome and proof.\n\
                                 2. `Why:`/`Benefit:` problem solved or what it unlocks.\n\
                                 3. `Next:` (or `Decision needed:` / `Blocked:`) next step and why.\n\n\
                                 Check `git status` or `git log -n 5` if useful, attach real media paths in `media` when visible, and call `post_update` (you can include `mark_replies_read`, `complete_todos`, `add_todos`, `helped_notes`, and `flag_lesson` in the same call).\n\n{GUIDE}"
                            )
                        }
                    }]
                }
            }),
            Some("lesson") => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "description": "Search the Library first, then file a lesson draft for Curator via flag_knowledge.",
                    "messages": [{
                        "role": "user",
                        "content": {
                            "type": "text",
                            "text": format!(
                                "Review this session for a reusable bug fix, pitfall, pattern, decision, or user correction. \
                                 Call `search_library` (and `read_library` on hits) first. If anything is missing or outdated, \
                                 call `flag_knowledge` with a full Markdown lesson draft in `suggestion` (symptom/mistake, root cause, verified fix or rule). Never include secrets.\n\n{NOTEBOOK_GUIDE}"
                            )
                        }
                    }]
                }
            }),
            _ => rpc_error(id, -32602, "unknown prompt; use `update` or `lesson`"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use feeder_core::{HUMAN_AUTHOR, NewUpdate, OnSimilar, PageDraft, Project, Store};

    fn test_server(tag: &str) -> (TempDir, TempDir, Server) {
        let home = TempDir::new(tag);
        let work = TempDir::new(&format!("{tag}-work"));
        let server = Server::new(Some("codex".into()), work.path().to_path_buf(), Some(home.path().to_path_buf()));
        (home, work, server)
    }

    fn read(server: &Server, uri: &str) -> Result<Value, (i64, String)> {
        server.resources_read(&json!({ "uri": uri }))
    }

    fn markdown(result: &Value) -> &str {
        result["contents"][0]["text"].as_str().unwrap()
    }

    fn post(store: &Store, project: &Project, body: &str) {
        store.post(project.id, NewUpdate { agent: "Codex".into(), body: body.into(), ..NewUpdate::default() }).unwrap();
    }

    #[test]
    fn reading_without_a_uri_is_invalid_params() {
        let (_home, _work, server) = test_server("mcp-resource-uri-required");
        for params in [json!({}), json!({ "uri": "   " }), json!({ "uri": 7 })] {
            let (code, message) = server.resources_read(&params).unwrap_err();
            assert_eq!(code, -32602);
            assert_eq!(message, "`uri` is required");
        }
    }

    #[test]
    fn documented_uris_resolve_to_markdown_and_json() {
        let (home, _work, server) = test_server("mcp-resources-parse");
        let page = {
            let store = Store::open(home.path()).unwrap();
            let project = store.project_named("Alpha", None).unwrap();
            post(&store, &project, "Done: shipped the feed resource.");
            store
                .create_page(PageDraft::new("Busy timeout", "Set PRAGMA busy_timeout = 5000."), HUMAN_AUTHOR, None, OnSimilar::Allow)
                .unwrap()
        };

        let index = read(&server, "feeder://library").unwrap();
        assert_eq!(index["contents"][0]["uri"], json!("feeder://library"));
        assert_eq!(index["contents"][0]["mimeType"], json!("text/markdown"));
        assert!(markdown(&index).contains("# Feeder Library"));
        assert!(markdown(&index).contains("Busy timeout"));

        let legacy_index = read(&server, "feeder://notebook").unwrap();
        assert!(markdown(&legacy_index).contains("Busy timeout"));

        let note_uri = format!("feeder://library/{}", page.id);
        let note = read(&server, &note_uri).unwrap();
        assert_eq!(note["contents"][0]["uri"], json!(note_uri));
        assert!(markdown(&note).contains("PRAGMA busy_timeout = 5000."));

        let legacy_note_uri = format!("feeder://notebook/{}", page.id);
        let legacy_note = read(&server, &legacy_note_uri).unwrap();
        assert!(markdown(&legacy_note).contains("PRAGMA busy_timeout = 5000."));

        let feed = read(&server, "feeder://project/alpha/feed").unwrap();
        assert!(markdown(&feed).starts_with("# Alpha"), "{}", markdown(&feed));
        assert!(markdown(&feed).contains("shipped the feed resource"));

        let projects = read(&server, "feeder://projects").unwrap();
        assert_eq!(projects["contents"][0]["mimeType"], json!("application/json"));
        let list: Value = serde_json::from_str(markdown(&projects)).unwrap();
        assert_eq!(list[0]["name"], json!("Alpha"));
        assert!(list[0].get("updates").is_some());
        assert!(list[0].get("active_pulse").is_some());
    }

    #[test]
    fn unknown_uris_and_missing_targets_are_resource_not_found() {
        let (home, _work, server) = test_server("mcp-resources-missing");
        {
            let store = Store::open(home.path()).unwrap();
            store.project_named("Alpha", None).unwrap();
        }
        for uri in [
            "feeder://nope",
            "feeder://library/",
            "feeder://library/not-a-number",
            "feeder://library/999",
            "feeder://project/missing/feed",
            "feeder://project/alpha",
            "feeder://project//feed",
            "feeder://project/alpha/feed/extra",
        ] {
            let (code, message) = read(&server, uri).unwrap_err();
            assert_eq!(code, -32002, "{uri}");
            assert!(message.contains("not found"), "{uri}: {message}");
        }
    }

    #[test]
    fn listings_cover_live_projects_and_the_templates_resolve() {
        let (home, _work, server) = test_server("mcp-resources-list");
        let page = {
            let store = Store::open(home.path()).unwrap();
            store.project_named("Alpha", None).unwrap();
            let beta = store.project_named("Beta", None).unwrap();
            store.set_archived(beta.id, true).unwrap();
            store
                .create_page(PageDraft::new("Release order", "Run scripts/changelog.sh --check."), HUMAN_AUTHOR, None, OnSimilar::Allow)
                .unwrap()
        };

        let listed = server.resources_list().unwrap();
        let resources = listed["resources"].as_array().unwrap();
        let uris: Vec<&str> = resources.iter().filter_map(|entry| entry["uri"].as_str()).collect();
        for fixed in ["feeder://projects", "feeder://pending", "feeder://library", "feeder://skills", "feeder://health"] {
            assert!(uris.contains(&fixed), "{fixed} is missing from resources/list");
        }
        assert!(uris.contains(&"feeder://project/alpha/feed"));
        assert!(!uris.contains(&"feeder://project/beta/feed"), "archived projects get no feed resource");
        for entry in resources {
            assert!(entry["name"].is_string(), "{entry} has no name");
            assert!(entry["mimeType"].is_string(), "{entry} has no mime type");
        }

        let templates = server.resource_templates_list();
        let templates = templates["resourceTemplates"].as_array().unwrap();
        let feed_template = templates.iter().find(|t| t["uriTemplate"] == "feeder://project/{slug}/feed").unwrap();
        let note_template = templates.iter().find(|t| t["uriTemplate"] == "feeder://library/{id}").unwrap();
        let feed_uri = feed_template["uriTemplate"].as_str().unwrap().replace("{slug}", "alpha");
        let note_uri = note_template["uriTemplate"].as_str().unwrap().replace("{id}", &page.id.to_string());
        assert!(read(&server, &feed_uri).is_ok(), "the feed template resolves");
        assert!(read(&server, &note_uri).is_ok(), "the note template resolves");
    }

    #[test]
    fn prompts_are_listed_and_unknown_names_report_invalid_params() {
        let (_home, _work, server) = test_server("mcp-prompts");
        let listed = server.prompts_list();
        let names: Vec<&str> = listed["prompts"].as_array().unwrap().iter().filter_map(|prompt| prompt["name"].as_str()).collect();
        assert_eq!(names, ["update", "lesson"]);

        let got = server.prompts_get(&json!(7), &json!({ "name": "update" }));
        assert_eq!(got["id"], json!(7));
        assert_eq!(got["result"]["messages"][0]["role"], json!("user"));
        let text = got["result"]["messages"][0]["content"]["text"].as_str().unwrap();
        assert!(text.contains("post_update"), "{text}");

        let missing = server.prompts_get(&json!(8), &json!({ "name": "nope" }));
        assert_eq!(missing["error"]["code"], json!(-32602));
    }
}
