use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;

use std::time::Instant;

use feeder_core::skills::{
    NewSkillEvent, SKILL_FILE, Skill, SkillEventKind, SkillPackage, native_skill_dirs, package_rank, parse_skill_uri, rank_skills,
    skill_names_in, skill_package, skill_uri, summary,
};
use feeder_core::{SkillDraft, SkillManifest, Store, UpdateState};
use serde::Deserialize;
use serde_json::{Value, json};

use super::protocol::{ann_local_destructive, ann_read_only, decode_args};
use super::{Server, ToolOutput, feed};

pub(super) const SKILL_TOOLS: [&str; 5] = ["list_skills", "read_skill", "read_skill_file", "skills_status", "manage_skills"];

const PAGE: usize = 50;
const TTL_MS: u32 = 5_000;
const DEFAULT_MATCHES: usize = 8;
const MAX_LISTED: usize = 200;
const OVERVIEW_NAMES: usize = 10;
const MAX_TOOL_TEXT_BYTES: usize = 96 * 1024;
pub(super) const TASK_SKILLS: usize = 3;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListArgs {
    query: Option<String>,
    package: Option<String>,
    local: Option<bool>,
    limit: Option<u64>,
}

pub(super) struct VisibleSkills {
    native_names: HashSet<String>,
    native_skills: Vec<Skill>,
    pub skills: Vec<Skill>,
    pub hidden: usize,
    pub host: Option<&'static str>,
}

enum TaskMatches<'a> {
    Native(&'a str),
    Shared(Vec<&'a Skill>),
}

impl VisibleSkills {
    fn matches_for(&self, query: &str) -> TaskMatches<'_> {
        if let Some(name) = self.exact_native(query) {
            return TaskMatches::Native(name);
        }
        let mut ranked = rank_skills(self.skills.iter().chain(&self.native_skills), query);
        if let Some(skill) = ranked.first().filter(|skill| self.native_names.contains(&skill.name)) {
            return TaskMatches::Native(&skill.name);
        }
        ranked.retain(|skill| !self.native_names.contains(&skill.name));
        TaskMatches::Shared(ranked)
    }

    fn exact_native(&self, query: &str) -> Option<&str> {
        let normalized = feeder_core::skills::query_words(query).join("-");
        self.native_names.get(query.trim()).or_else(|| self.native_names.get(&normalized)).map(String::as_str)
    }

    fn hidden_note(&self) -> Option<String> {
        let host = self.host?;
        (self.hidden > 0).then(|| {
            let noun = if self.hidden == 1 { "skill is" } else { "skills are" };
            format!("{} {noun} installed in {host}. Search by name or task to load one through Feeder.", self.hidden)
        })
    }
}

struct PackageGroup<'a> {
    package: SkillPackage,
    skills: Vec<&'a Skill>,
}

fn group_by_package(skills: &[Skill], curated: bool) -> Vec<PackageGroup<'_>> {
    let mut groups: Vec<PackageGroup<'_>> = Vec::new();
    for skill in skills {
        let package = if curated { feeder_core::skills::catalog_package(skill) } else { skill_package(skill) };
        match groups.iter_mut().find(|group| group.package.id == package.id) {
            Some(group) => group.skills.push(skill),
            None => groups.push(PackageGroup { package, skills: vec![skill] }),
        }
    }
    groups.sort_by(|a, b| {
        package_rank(a.package.kind)
            .cmp(&package_rank(b.package.kind))
            .then_with(|| b.skills.len().cmp(&a.skills.len()))
            .then_with(|| a.package.label.cmp(&b.package.label))
    });
    groups
}

fn skill_line(skill: &Skill) -> String {
    let manual = if skill.source.is_some() { "" } else { " [manual]" };
    format!("- {}{manual} ({}): {}", skill.name, skill_package(skill).label, summary(&skill.description))
}

fn result_line(skill: &Skill, compact: bool) -> String {
    if compact { format!("- `{}` · {}", skill_uri(&skill.name, SKILL_FILE), summary(&skill.description)) } else { skill_line(skill) }
}

fn skill_json(skill: &Skill) -> Value {
    json!({
        "name": skill.name,
        "summary": summary(&skill.description),
        "package": skill_package(skill).label,
        "files": skill.files,
        "uri": skill_uri(&skill.name, SKILL_FILE),
    })
}

fn local_skill_json(skill: &Skill, host: &str) -> Value {
    let mut entry = skill_json(skill);
    entry["local"] = json!(true);
    entry["host"] = json!(host);
    entry["delivery"] = json!("read_skill");
    entry
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NameArgs {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadFileArgs {
    name: String,
    path: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StatusArgs {
    names: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManageArgs {
    action: String,
    name: Option<String>,
    path: Option<String>,
    force: Option<bool>,
    description: Option<String>,
    body: Option<String>,
    files: Option<BTreeMap<String, String>>,
    skip: Option<Vec<String>>,
}

impl ManageArgs {
    fn reject_unused(&self, allowed: &[&str]) -> Result<(), String> {
        let given = [
            ("name", self.name.is_some()),
            ("path", self.path.is_some()),
            ("force", self.force.is_some()),
            ("description", self.description.is_some()),
            ("body", self.body.is_some()),
            ("files", self.files.is_some()),
            ("skip", self.skip.is_some()),
        ];
        match given.iter().find(|(field, present)| *present && !allowed.contains(field)) {
            Some((field, _)) => Err(format!("`{field}` doesn't apply to `{}`", self.action)),
            None => Ok(()),
        }
    }
}

pub(super) fn has_tool(name: &str) -> bool {
    SKILL_TOOLS.contains(&name)
}

pub(super) fn tools() -> Vec<Value> {
    let annotations = ann_read_only();
    vec![
        json!({
            "name": "list_skills",
            "description": "Find a shared skill before unfamiliar work. Query ranks by task; load a match with read_skill.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "query": { "type": "string", "description": "Task words." },
                    "package": { "type": "string", "description": "From the overview." },
                    "local": { "type": "boolean", "description": "List skills already installed in this client." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200, "description": "Default 8." }
                }
            },
            "annotations": annotations
        }),
        json!({
            "name": "read_skill",
            "description": "Load a skill's instructions so you can follow it. Fetch supporting files with read_skill_file.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": { "name": { "type": "string" } },
                "required": ["name"]
            },
            "annotations": annotations
        }),
        json!({
            "name": "read_skill_file",
            "description": "Read one skill file by relative path or skill:// URI.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "name": { "type": "string" },
                    "path": { "type": "string", "description": "Relative path, e.g. references/check.md." }
                },
                "required": ["name", "path"]
            },
            "annotations": annotations
        }),
        json!({
            "name": "skills_status",
            "description": "Check skills against upstream: current, update, edited, missing or manual.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "names": { "type": "array", "items": { "type": "string" }, "description": "Check only these skills (default: all)." }
                }
            },
            "annotations": annotations
        }),
        json!({
            "name": "manage_skills",
            "description": "Install, update, remove or create a skill.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "action": { "type": "string", "enum": ["install", "update", "remove", "create"] },
                    "name": { "type": "string", "description": "Skill name for remove or create." },
                    "path": { "type": "string", "description": "Skill or package folder for install. Default: every agent folder." },
                    "force": { "type": "boolean", "description": "Replace conflicts or local edits." },
                    "description": { "type": "string", "description": "For create." },
                    "body": { "type": "string", "description": "For create: Markdown instructions." },
                    "files": {
                        "type": "object",
                        "additionalProperties": { "type": "string" },
                        "description": "For create: text files by relative path."
                    },
                    "skip": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "For install: skip source folders whose path contains this."
                    }
                },
                "required": ["action"]
            },
            "annotations": ann_local_destructive()
        }),
    ]
}

impl Server {
    pub(super) fn skills_call(&self, name: &str, args: &Value) -> Result<ToolOutput, String> {
        match name {
            "list_skills" => self.list_skills(args),
            "read_skill" => self.read_skill(args),
            "read_skill_file" => self.read_skill_file(args),
            "skills_status" => self.skills_status(args),
            "manage_skills" => self.manage_skills(args),
            _ => Err(format!("unknown tool: {name}")),
        }
    }

    pub(super) fn visible_skills(&self, store: &Store) -> Result<VisibleSkills, String> {
        let shared: Vec<Skill> =
            store.skills().map_err(|e| e.to_string())?.into_iter().filter(|skill| skill.is_shared() && !skill.on_request).collect();
        let native = self
            .client
            .as_deref()
            .zip(self.home.as_deref())
            .and_then(|(client, home)| native_skill_dirs(client, home, self.claude_config_dir.as_deref()));
        let Some(native) = native else {
            return Ok(VisibleSkills { skills: shared, native_names: HashSet::new(), native_skills: Vec::new(), hidden: 0, host: None });
        };
        let native_names = skill_names_in(&native.dirs);
        let (native_skills, skills): (Vec<_>, Vec<_>) = shared.into_iter().partition(|skill| native_names.contains(&skill.name));
        Ok(VisibleSkills { hidden: native_skills.len(), skills, native_names, native_skills, host: Some(native.tool) })
    }

    pub(super) fn skills_for_task(&self, store: &Store, task: &str) -> Result<Vec<Skill>, String> {
        let started = Instant::now();
        let visible = self.visible_skills(store)?;
        let (available_locally, found): (Option<&str>, Vec<Skill>) = match visible.matches_for(task) {
            TaskMatches::Native(name) => {
                (Some(name), visible.native_skills.iter().find(|skill| skill.name == name).cloned().into_iter().collect())
            }
            TaskMatches::Shared(skills) => (None, skills.into_iter().take(TASK_SKILLS).cloned().collect()),
        };
        let mut event = self.skill_event(SkillEventKind::Suggest);
        event.query = Some(task.to_string());
        event.detail = available_locally.map(str::to_string);
        event.results = found.iter().map(|skill| skill.name.clone()).collect();
        event.left_out = visible.hidden;
        self.log_skill_event(store, event, started);
        Ok(found)
    }

    pub(super) fn skill_event(&self, kind: SkillEventKind) -> NewSkillEvent {
        NewSkillEvent::new(self.client.as_deref(), kind)
    }

    pub(super) fn log_skill_event(&self, store: &Store, mut event: NewSkillEvent, started: Instant) {
        event.micros = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
        let _ = store.record_skill_event(&event);
    }

    pub(super) fn log_connection(&self) {
        let started = Instant::now();
        let Ok(store) = self.open_store() else { return };
        let Ok(visible) = self.visible_skills(&store) else { return };
        let mut event = self.skill_event(SkillEventKind::Connect);
        event.detail = visible.host.map(str::to_string);
        event.left_out = visible.hidden;
        self.log_skill_event(&store, event, started);
    }

    fn list_skills(&self, args: &Value) -> Result<ToolOutput, String> {
        self.search_skill_catalog(args, false)
    }

    pub(super) fn search_skill_catalog(&self, args: &Value, compact: bool) -> Result<ToolOutput, String> {
        let started = Instant::now();
        let tool = if compact { "skills_search" } else { "list_skills" };
        let parsed: ListArgs = decode_args(tool, args)?;
        let store = self.open_store()?;
        let visible = self.visible_skills(&store)?;
        let max_limit = if compact { 20 } else { MAX_LISTED };
        let limit = parsed.limit.map(|n| usize::try_from(n.clamp(1, max_limit as u64)).unwrap_or(max_limit));
        let query = parsed.query.unwrap_or_default();
        let package = parsed.package.unwrap_or_default();
        let package = package.trim();
        let (kind, asked) = if !query.trim().is_empty() {
            (SkillEventKind::Search, Some(query.trim().to_string()))
        } else if !package.is_empty() {
            (SkillEventKind::Package, Some(package.to_string()))
        } else {
            (SkillEventKind::Overview, None)
        };
        let mut available_locally = None;
        let listing = if parsed.local == Some(true) {
            list_local(&visible.native_skills, visible.host.unwrap_or("this client"), &query, limit.unwrap_or(20), compact)
        } else {
            match (kind, asked.as_deref()) {
                (SkillEventKind::Package, Some(package)) => list_package(
                    &visible.skills,
                    package,
                    None,
                    limit.unwrap_or(if compact { DEFAULT_MATCHES } else { MAX_LISTED }),
                    compact,
                ),
                (SkillEventKind::Search, Some(query)) if !package.is_empty() => {
                    list_package(&visible.skills, package, Some(query), limit.unwrap_or(DEFAULT_MATCHES), compact)
                }
                (SkillEventKind::Search, Some(query)) => match visible.matches_for(query) {
                    TaskMatches::Native(name) => {
                        available_locally = Some(name);
                        let host = visible.host.unwrap_or("this tool");
                        let entry = visible.native_skills.iter().find(|skill| skill.name == name).map_or_else(
                            || json!({ "name": name, "local": true, "host": host, "delivery": "read_skill" }),
                            |skill| local_skill_json(skill, host),
                        );
                        Listing {
                            text: format!("`{name}` is installed in {host}. Load it through Feeder with read_skill (name: \"{name}\")."),
                            data: json!({ "skills": [entry], "available_locally": name, "local": true, "host": host }),
                            results: vec![name.to_string()],
                        }
                    }
                    TaskMatches::Shared(ranked) => list_matches(ranked, limit.unwrap_or(DEFAULT_MATCHES), compact),
                },
                _ => list_overview(&visible.skills, compact),
            }
        };
        let Listing { mut text, data, results } = listing;
        if let Some(note) = visible.hidden_note() {
            let _ = write!(text, "\n\n{note}");
        }
        let mut data = data;
        data["left_out"] = json!(visible.hidden);
        data["local"] = json!(visible.native_skills.len());
        if let Some(host) = visible.host {
            data["host"] = json!(host);
        }
        let mut event = self.skill_event(kind);
        event.query = asked;
        event.detail = available_locally.map(str::to_string);
        event.results = results;
        event.left_out = visible.hidden;
        self.log_skill_event(&store, event, started);
        Ok(ToolOutput::text(text, data))
    }

    fn read_skill(&self, args: &Value) -> Result<ToolOutput, String> {
        let started = Instant::now();
        let parsed: NameArgs = decode_args("read_skill", args)?;
        let store = self.open_store()?;
        ensure_shared(&store, &parsed.name)?;
        let manifest = store.skill_manifest(&parsed.name).map_err(|e| e.to_string())?;
        let content = store.read_skill_file(&parsed.name, SKILL_FILE).map_err(|e| e.to_string())?;
        let size = content.bytes.len();
        let instructions = String::from_utf8(content.bytes).map_err(|_| format!("{} is not valid UTF-8", SKILL_FILE))?;
        let supporting: Vec<&str> = manifest.files.iter().map(|file| file.path.as_str()).filter(|path| *path != SKILL_FILE).collect();
        let text =
            if supporting.is_empty() { instructions } else { format!("{instructions}\n\nFiles in this skill: {}", supporting.join(", ")) };
        if text.len() > MAX_TOOL_TEXT_BYTES {
            return Err(text_budget_error(SKILL_FILE, size));
        }
        let mut event = self.skill_event(SkillEventKind::Read);
        event.skill = Some(parsed.name.clone());
        self.log_skill_event(&store, event, started);
        let mut data = entry_json(&manifest);
        data["instructions"] = json!(text);
        Ok(ToolOutput::text(text, data))
    }

    fn read_skill_file(&self, args: &Value) -> Result<ToolOutput, String> {
        let started = Instant::now();
        let parsed: ReadFileArgs = decode_args("read_skill_file", args)?;
        let path = match parse_skill_uri(&parsed.path) {
            Some((owner, path)) if owner == parsed.name => path,
            Some((owner, _)) => return Err(format!("`{}` belongs to skill `{owner}`", parsed.path)),
            None => parsed.path.clone(),
        };
        let store = self.open_store()?;
        ensure_shared(&store, &parsed.name)?;
        let content = store.read_skill_file(&parsed.name, &path).map_err(|e| e.to_string())?;
        let size = content.bytes.len();
        let (text, data) = match String::from_utf8(content.bytes) {
            Ok(text) => {
                let data =
                    json!({ "name": parsed.name.clone(), "path": path.clone(), "mimeType": content.mime_type, "size": size, "text": text });
                (text, data)
            }
            Err(bytes) => {
                let encoded = feed::base64_encode(bytes.as_bytes());
                let data = json!({ "name": parsed.name.clone(), "path": path.clone(), "mimeType": content.mime_type, "size": size, "base64": encoded });
                (format!("[{} · {size} bytes, binary]\n{encoded}", content.mime_type), data)
            }
        };
        if text.len() > MAX_TOOL_TEXT_BYTES {
            return Err(text_budget_error(&path, size));
        }
        let mut event = self.skill_event(SkillEventKind::ReadFile);
        event.skill = Some(parsed.name.clone());
        event.detail = Some(path.clone());
        self.log_skill_event(&store, event, started);
        Ok(ToolOutput::text(text, data))
    }

    fn skills_status(&self, args: &Value) -> Result<ToolOutput, String> {
        let parsed: StatusArgs = decode_args("skills_status", args)?;
        let store = self.open_store()?;
        let checks = store.check_skills(parsed.names.as_deref()).map_err(|e| e.to_string())?;
        let mut lines = Vec::new();
        for (state, label) in [
            (UpdateState::Available, "Update available"),
            (UpdateState::Diverged, "Update available, but edited locally"),
            (UpdateState::Missing, "Upstream folder missing"),
        ] {
            let hits: Vec<&str> = checks.iter().filter(|check| check.state == state).map(|check| check.name.as_str()).collect();
            if !hits.is_empty() {
                lines.push(format!("{label} ({}): {}", hits.len(), hits.join(", ")));
            }
        }
        let current = checks.iter().filter(|check| check.state == UpdateState::Current).count();
        let manual = checks.iter().filter(|check| check.state == UpdateState::Manual).count();
        lines.push(format!("Current: {current} · Manual: {manual}"));
        let data = json!({
            "skills": checks.iter().map(|check| json!({
                "name": check.name,
                "state": update_state_name(check.state),
                "upstream": check.upstream,
            })).collect::<Vec<_>>()
        });
        Ok(ToolOutput::text(lines.join("\n"), data))
    }

    fn manage_skills(&self, args: &Value) -> Result<ToolOutput, String> {
        let parsed: ManageArgs = decode_args("manage_skills", args)?;
        let store = self.open_store()?;
        let force = parsed.force.unwrap_or(false);
        match parsed.action.as_str() {
            "install" => {
                parsed.reject_unused(&["path", "force", "skip"])?;
                let skip = parsed.skip.unwrap_or_default();
                let report = match parsed.path.as_deref() {
                    Some(path) => {
                        let root = self.base(Some(path));
                        if super::is_blocked_project_root(&root) {
                            return Err(format!(
                                "refusing to import skills from {}: choose a folder inside a project or agent folder",
                                root.display()
                            ));
                        }
                        store.import_skills_excluding(&root, force, &skip)
                    }
                    None => store.import_default_skills_excluding(force, &skip),
                }
                .map_err(|e| e.to_string())?;
                let text = format!(
                    "Imported {} · updated {} · unchanged {} · conflicts {} · skipped {}",
                    report.imported.len(),
                    report.updated.len(),
                    report.unchanged.len(),
                    report.conflicts.len(),
                    report.skipped.len()
                );
                let data = json!({
                    "action": "install",
                    "imported": report.imported,
                    "updated": report.updated,
                    "unchanged": report.unchanged.len(),
                    "conflicts": report.conflicts.iter().map(|c| json!({"name": c.name, "existing": c.existing, "incoming": c.incoming})).collect::<Vec<_>>(),
                    "skipped": report.skipped.iter().map(|s| json!({"name": s.name, "reason": s.reason})).collect::<Vec<_>>(),
                });
                Ok(ToolOutput::text(text, data))
            }
            "update" => {
                parsed.reject_unused(&["name", "force"])?;
                let names: Option<Vec<String>> = parsed.name.map(|name| vec![name]);
                let reports = store.sync_skills(names.as_deref(), force).map_err(|e| e.to_string())?;
                let updated: Vec<&str> =
                    reports.iter().filter(|r| r.outcome == feeder_core::SyncOutcome::Updated).map(|r| r.name.as_str()).collect();
                let text = format!(
                    "Updated {} · current {} · manual {}",
                    updated.len(),
                    reports.iter().filter(|r| r.outcome == feeder_core::SyncOutcome::UpToDate).count(),
                    reports.iter().filter(|r| r.outcome == feeder_core::SyncOutcome::Manual).count()
                );
                let data = json!({
                    "action": "update",
                    "updated": updated,
                    "skills": reports.iter().map(|r| json!({
                        "name": r.name,
                        "outcome": match &r.outcome {
                            feeder_core::SyncOutcome::Manual => "manual",
                            feeder_core::SyncOutcome::UpToDate => "current",
                            feeder_core::SyncOutcome::Updated => "updated",
                            feeder_core::SyncOutcome::Diverged => "diverged",
                            feeder_core::SyncOutcome::MissingUpstream(_) => "missing",
                            feeder_core::SyncOutcome::LocalUnreadable(_) => "unreadable",
                        }
                    })).collect::<Vec<_>>(),
                });
                Ok(ToolOutput::text(text, data))
            }
            "remove" => {
                parsed.reject_unused(&["name"])?;
                let name = parsed.name.ok_or("`name` is required to remove a skill")?;
                store.remove_skill(&name).map_err(|e| e.to_string())?;
                Ok(ToolOutput::text(format!("Removed skill {name}."), json!({ "action": "remove", "name": name })))
            }
            "create" => {
                parsed.reject_unused(&["name", "description", "body", "files"])?;
                let name = parsed.name.ok_or("`name` is required to create a skill")?;
                let description = parsed.description.ok_or("`description` is required to create a skill")?;
                let mut draft = SkillDraft::new(name, description, parsed.body.unwrap_or_default());
                for (path, text) in parsed.files.unwrap_or_default() {
                    draft = draft.with_file(path, text);
                }
                let skill = store.create_skill(&draft).map_err(|e| e.to_string())?;
                Ok(ToolOutput::text(
                    format!("Created skill {}: {}", skill.name, skill.description),
                    json!({ "action": "create", "name": skill.name, "description": skill.description, "files": skill.files }),
                ))
            }
            other => Err(format!("unknown action `{other}`; use install, update, remove or create")),
        }
    }

    pub(super) fn skills_list(&self, params: &Value) -> Result<Value, (i64, String)> {
        let started = Instant::now();
        let store = self.open_store().map_err(|e| (-32603, e))?;
        let visible = self.visible_skills(&store).map_err(|e| (-32603, e))?;
        let mut event = self.skill_event(SkillEventKind::Listing);
        event.detail = Some(format!("{} skills listed", visible.skills.len()));
        event.left_out = visible.hidden;
        let all = visible.skills;
        let offset: usize = match params.get("cursor") {
            None | Some(Value::Null) => 0,
            Some(Value::String(raw)) => raw.parse().map_err(|_| (-32602, format!("invalid cursor: {raw}")))?,
            Some(_) => return Err((-32602, "`cursor` must be a string".into())),
        };
        let mut skills = Vec::new();
        for skill in all.iter().skip(offset).take(PAGE) {
            let manifest = store.skill_manifest(&skill.name).map_err(|e| (-32603, e.to_string()))?;
            skills.push(entry_json(&manifest));
        }
        let mut result = json!({
            "resultType": "complete",
            "skills": skills,
            "ttlMs": TTL_MS,
            "cacheScope": "private",
        });
        let next = offset.saturating_add(PAGE);
        if next < all.len() {
            result["nextCursor"] = json!(next.to_string());
        }
        if offset == 0 {
            self.log_skill_event(&store, event, started);
        }
        Ok(result)
    }

    pub(super) fn skills_get(&self, params: &Value) -> Result<Value, (i64, String)> {
        let uri = params.get("uri").and_then(Value::as_str).ok_or((-32602, "`uri` is required".to_string()))?;
        let (name, _) = parse_skill_uri(uri).ok_or((-32602, format!("not a skill URI: {uri}")))?;
        let store = self.open_store().map_err(|e| (-32603, e))?;
        ensure_shared(&store, name).map_err(|e| (-32602, e))?;
        let manifest = store.skill_manifest(name).map_err(|e| (-32602, e.to_string()))?;
        Ok(json!({
            "resultType": "complete",
            "skill": entry_json(&manifest),
            "ttlMs": TTL_MS,
            "cacheScope": "private",
        }))
    }

    pub(super) fn skills_resource_read(&self, uri: &str) -> Result<Value, (i64, String)> {
        self.read_skill_resource(uri, None)
    }

    pub(super) fn read_skill_resource(&self, uri: &str, text_budget: Option<usize>) -> Result<Value, (i64, String)> {
        let started = Instant::now();
        let (name, path) = parse_skill_uri(uri).ok_or((-32602, format!("not a skill URI: {uri}")))?;
        let store = self.open_store().map_err(|e| (-32603, e))?;
        ensure_shared(&store, name).map_err(|e| (-32602, e))?;
        let content = store.read_skill_file(name, &path).map_err(|e| (-32602, e.to_string()))?;
        if let Some(remaining) = text_budget {
            if content.bytes.len() > remaining {
                return Err((-32602, "Text budget exceeded. Read fewer files, or use MCP resources/read for this URI.".into()));
            }
            if std::str::from_utf8(&content.bytes).is_err() {
                return Err((-32602, "Binary file. Use MCP resources/read for this URI.".into()));
            }
        }
        let kind = if path == SKILL_FILE { SkillEventKind::Read } else { SkillEventKind::ReadFile };
        let mut event = self.skill_event(kind);
        event.skill = Some(name.to_string());
        event.detail = (kind == SkillEventKind::ReadFile).then(|| path.clone());
        self.log_skill_event(&store, event, started);
        let mut block = json!({ "uri": uri, "mimeType": content.mime_type });
        match String::from_utf8(content.bytes) {
            Ok(text) => block["text"] = json!(text),
            Err(bytes) => block["blob"] = json!(feed::base64_encode(bytes.as_bytes())),
        }
        Ok(json!({
            "resultType": "complete",
            "contents": [block],
            "ttlMs": TTL_MS,
            "cacheScope": "private",
        }))
    }

    pub(super) fn skills_directory_read(&self, params: &Value) -> Result<Value, (i64, String)> {
        let uri = params.get("uri").and_then(Value::as_str).ok_or((-32602, "`uri` is required".to_string()))?;
        let (name, path) = parse_skill_uri(uri).ok_or((-32602, format!("not a skill URI: {uri}")))?;
        let store = self.open_store().map_err(|e| (-32603, e))?;
        ensure_shared(&store, name).map_err(|e| (-32602, e))?;
        let entries = store.skill_directory(name, (!path.is_empty()).then_some(path.as_str())).map_err(|e| (-32602, e.to_string()))?;
        Ok(json!({
            "resultType": "complete",
            "resources": entries.iter().map(|entry| json!({
                "uri": skill_uri(name, &entry.path),
                "name": entry.name,
                "mimeType": entry.mime_type,
            })).collect::<Vec<_>>(),
            "ttlMs": TTL_MS,
            "cacheScope": "private",
        }))
    }

    pub(super) fn skills_index_markdown(&self) -> Result<String, String> {
        let store = self.open_store()?;
        let visible = self.visible_skills(&store)?;
        let mut out = String::from("# Feeder Skills\n\nShared skills, grouped by the package they came from. Load one with read_skill.\n");
        if visible.skills.is_empty() {
            out.push_str("\nNo skills yet.\n");
        }
        for group in group_by_package(&visible.skills, false) {
            let _ = writeln!(out, "\n## {}\n", group.package.label);
            for skill in group.skills {
                let _ = writeln!(out, "- {}: {}", skill.name, summary(&skill.description));
            }
        }
        if let Some(note) = visible.hidden_note() {
            let _ = writeln!(out, "\n{note}");
        }
        Ok(out)
    }
}

fn ensure_shared(store: &Store, name: &str) -> Result<(), String> {
    match store.skill(name).map_err(|e| e.to_string())? {
        Some(skill) if skill.is_shared() => Ok(()),
        _ => Err(format!("No shared skill named `{name}`.")),
    }
}

fn text_budget_error(path: &str, size: usize) -> String {
    format!("`{path}` is {size} bytes; the MCP text budget is {} KiB. Open it in the Skills tab.", MAX_TOOL_TEXT_BYTES / 1024)
}

struct Listing {
    text: String,
    data: Value,
    results: Vec<String>,
}

fn names(skills: &[&Skill]) -> Vec<String> {
    skills.iter().map(|skill| skill.name.clone()).collect()
}

fn list_matches(mut ranked: Vec<&Skill>, limit: usize, compact: bool) -> Listing {
    ranked.truncate(limit);
    let text = if ranked.is_empty() {
        "No skills match. Try other search terms.".to_string()
    } else {
        let lines: Vec<String> = ranked.iter().map(|skill| result_line(skill, compact)).collect();
        let reader = if compact { "skills_read" } else { "read_skill" };
        format!("Best matches, best first (load one with {reader}):\n{}", lines.join("\n"))
    };
    Listing { text, data: json!({ "skills": ranked.iter().map(|skill| skill_json(skill)).collect::<Vec<_>>() }), results: names(&ranked) }
}

fn list_local(skills: &[Skill], host: &str, query: &str, limit: usize, compact: bool) -> Listing {
    let mut ranked = if query.trim().is_empty() { skills.iter().collect() } else { rank_skills(skills.iter(), query) };
    let total = ranked.len();
    ranked.truncate(limit);
    let text = if ranked.is_empty() {
        format!("No skills are installed in {host} yet.")
    } else {
        let lines: Vec<String> = ranked.iter().map(|skill| result_line(skill, compact)).collect();
        let noun = if total == 1 { "skill is" } else { "skills are" };
        let shown = if ranked.len() < total { format!(" Showing {}:", ranked.len()) } else { String::new() };
        format!("{total} {noun} installed in {host}.{shown} Load one with read_skill:\n{}", lines.join("\n"))
    };
    let entries: Vec<Value> = ranked.iter().map(|skill| local_skill_json(skill, host)).collect();
    let results = names(&ranked);
    Listing { text, data: json!({ "skills": entries, "local": true, "host": host, "total": total, "shown": ranked.len() }), results }
}

fn list_package(skills: &[Skill], package: &str, query: Option<&str>, limit: usize, compact: bool) -> Listing {
    let curated = group_by_package(skills, true);
    let upstreams = group_by_package(skills, false);
    let groups = if compact { &curated } else { &upstreams };
    let Some(group) = curated.iter().chain(upstreams.iter()).find(|group| group.package.label.eq_ignore_ascii_case(package)) else {
        let known: Vec<&str> = groups.iter().map(|group| group.package.label.as_str()).collect();
        let text = format!("No package named {package}. Packages: {}.", known.join(", "));
        return Listing { text, data: json!({ "skills": [] }), results: Vec::new() };
    };
    let matches = query.map_or_else(|| group.skills.clone(), |query| rank_skills(group.skills.iter().copied(), query));
    let count = matches.len();
    let shown: Vec<&Skill> = matches.into_iter().take(limit).collect();
    let lines: Vec<String> = shown.iter().map(|skill| result_line(skill, compact)).collect();
    let text = format!("{} ({count} skills):\n{}", group.package.label, lines.join("\n"));
    let data = json!({ "package": group.package.label, "skills": shown.iter().map(|skill| skill_json(skill)).collect::<Vec<_>>() });
    Listing { text, data, results: names(&shown) }
}

fn list_overview(skills: &[Skill], compact: bool) -> Listing {
    if skills.is_empty() {
        let text = "No skills yet. The user can add them from the Skills tab in Feeder.".to_string();
        return Listing { text, data: json!({ "packages": [] }), results: Vec::new() };
    }
    let groups = group_by_package(skills, compact);
    if compact {
        let mut text = format!("{} shared skills. Use a collection to narrow a task search.\n", skills.len());
        let packages: Vec<Value> = groups
            .iter()
            .map(|group| {
                let label = &group.package.label;
                let count = group.skills.len();
                let _ = writeln!(text, "- {label} ({count})");
                json!({ "package": label, "count": count })
            })
            .collect();
        return Listing { text, data: json!({ "packages": packages }), results: Vec::new() };
    }
    let mut text = format!(
        "{} skills in {} packages. Pass `query` with task words for the best matches, or `package` to list one package.\n",
        skills.len(),
        groups.len()
    );
    for group in &groups {
        let names: Vec<&str> = group.skills.iter().take(OVERVIEW_NAMES).map(|skill| skill.name.as_str()).collect();
        let more = group.skills.len().saturating_sub(OVERVIEW_NAMES);
        let tail = if more > 0 { format!(", +{more} more") } else { String::new() };
        let _ = write!(text, "\n- {} ({}): {}{tail}", group.package.label, group.skills.len(), names.join(", "));
    }
    let packages: Vec<Value> = groups
        .iter()
        .map(|group| {
            json!({
                "package": group.package.label,
                "count": group.skills.len(),
                "skills": group.skills.iter().map(|skill| skill.name.as_str()).collect::<Vec<_>>(),
            })
        })
        .collect();
    Listing { text, data: json!({ "packages": packages }), results: Vec::new() }
}

fn update_state_name(state: UpdateState) -> &'static str {
    match state {
        UpdateState::Manual => "manual",
        UpdateState::Current => "current",
        UpdateState::Available => "available",
        UpdateState::Diverged => "diverged",
        UpdateState::Missing => "missing",
    }
}

fn entry_json(manifest: &SkillManifest) -> Value {
    json!({
        "uri": skill_uri(&manifest.name, SKILL_FILE),
        "frontmatter": manifest.frontmatter,
        "resources": manifest.files.iter().map(|file| json!({
            "uri": skill_uri(&manifest.name, &file.path),
            "path": file.path,
            "digest": file.digest,
            "size": file.size,
        })).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use std::path::{Path, PathBuf};

    #[expect(clippy::needless_pass_by_value, reason = "test helper takes JSON literals by value")]
    fn call(server: &mut Server, name: &str, args: Value) -> Value {
        server.handle(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": name, "arguments": args } })).unwrap()
    }

    fn text(response: &Value) -> &str {
        response.pointer("/result/content/0/text").and_then(Value::as_str).unwrap()
    }

    #[expect(clippy::needless_pass_by_value, reason = "test helper takes JSON literals by value")]
    fn rpc(server: &mut Server, id: i64, method: &str, params: Value) -> Value {
        server.handle(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })).unwrap()
    }

    fn upstream(dir: &Path) -> PathBuf {
        let root = dir.join("upstream").join("my-skill");
        std::fs::create_dir_all(root.join("references")).unwrap();
        std::fs::write(
            root.join(SKILL_FILE),
            "---\nname: my-skill\ndescription: Use when sharing skills.\n---\n\n# My skill\n\nRead `references/check.md`.\n",
        )
        .unwrap();
        std::fs::write(root.join("references/check.md"), "check one\n").unwrap();
        root
    }

    #[test]
    fn install_refuses_the_filesystem_root() {
        let store_dir = TempDir::new("mcp-skills-root-store");
        let work_dir = TempDir::new("mcp-skills-root-work");
        let mut server = Server::new(None, work_dir.path().to_path_buf(), Some(store_dir.path().to_path_buf()));
        let refused = call(&mut server, "manage_skills", json!({ "action": "install", "path": "/" }));
        assert_eq!(refused.pointer("/result/isError"), Some(&json!(true)), "{refused}");
        assert!(text(&refused).contains("refusing to import skills"), "{}", text(&refused));
    }

    #[test]
    fn oversized_skill_text_is_refused_by_the_mcp_budget() {
        let store_dir = TempDir::new("mcp-skills-budget-store");
        let work_dir = TempDir::new("mcp-skills-budget-work");
        let root = work_dir.path().join("big-files");
        std::fs::create_dir_all(root.join("references")).unwrap();
        std::fs::write(root.join(SKILL_FILE), "---\nname: big-files\ndescription: Use when checking the text budget.\n---\n\n# Big\n")
            .unwrap();
        std::fs::write(root.join("references/large.md"), "x".repeat(MAX_TOOL_TEXT_BYTES + 1)).unwrap();
        let mut server = Server::new(None, work_dir.path().to_path_buf(), Some(store_dir.path().to_path_buf()));
        let installed = call(&mut server, "manage_skills", json!({ "action": "install", "path": root }));
        assert_eq!(installed.pointer("/result/isError"), Some(&json!(false)), "{installed}");

        let refused = call(&mut server, "read_skill_file", json!({ "name": "big-files", "path": "references/large.md" }));
        assert_eq!(refused.pointer("/result/isError"), Some(&json!(true)), "{refused}");
        assert!(text(&refused).contains("MCP text budget is 96 KiB"), "{}", text(&refused));

        let skill = call(&mut server, "read_skill", json!({ "name": "big-files" }));
        assert_eq!(skill.pointer("/result/isError"), Some(&json!(false)), "{skill}");
        assert_eq!(skill.pointer("/result/structuredContent/instructions").and_then(Value::as_str), Some(text(&skill)));

        let body_root = work_dir.path().join("big-body");
        std::fs::create_dir_all(&body_root).unwrap();
        let body = format!(
            "---\nname: big-body\ndescription: Use when checking an oversized body.\n---\n\n{}",
            "y".repeat(MAX_TOOL_TEXT_BYTES + 1)
        );
        std::fs::write(body_root.join(SKILL_FILE), body).unwrap();
        let installed_body = call(&mut server, "manage_skills", json!({ "action": "install", "path": body_root }));
        assert_eq!(installed_body.pointer("/result/isError"), Some(&json!(false)), "{installed_body}");

        let refused_body = call(&mut server, "read_skill", json!({ "name": "big-body" }));
        assert_eq!(refused_body.pointer("/result/isError"), Some(&json!(true)), "{refused_body}");
        assert!(text(&refused_body).contains("MCP text budget is 96 KiB"), "{}", text(&refused_body));
    }

    #[test]
    fn skills_round_trip_through_tools_and_the_official_extension() {
        let store_dir = TempDir::new("mcp-skills-store");
        let work_dir = TempDir::new("mcp-skills-work");
        let source = upstream(work_dir.path());
        let mut server = Server::new(None, work_dir.path().to_path_buf(), Some(store_dir.path().to_path_buf()));

        let init = rpc(&mut server, 1, "initialize", json!({ "protocolVersion": "2025-11-25" }));
        assert_eq!(init.pointer("/result/capabilities/extensions/io.modelcontextprotocol~1skills/directoryRead"), Some(&json!(true)));

        let installed = call(&mut server, "manage_skills", json!({ "action": "install", "path": source }));
        assert_eq!(installed.pointer("/result/isError"), Some(&json!(false)), "{installed}");
        assert!(text(&installed).contains("Imported 1"));

        let listed = call(&mut server, "list_skills", json!({}));
        assert!(text(&listed).contains("1 skills in 1 packages"), "{}", text(&listed));
        assert!(text(&listed).contains(": my-skill"));
        assert!(!text(&listed).contains("Read `references"), "listing must not leak the body");
        let matched = call(&mut server, "list_skills", json!({ "query": "sharing skills" }));
        assert!(text(&matched).contains("my-skill"));
        assert!(text(&matched).contains("- my-skill (") && text(&matched).contains("): Use when sharing skills."));
        let missed = call(&mut server, "list_skills", json!({ "query": "kubernetes" }));
        assert!(text(&missed).contains("No skills match"));

        let read = call(&mut server, "read_skill", json!({ "name": "my-skill" }));
        assert!(text(&read).contains("# My skill"));
        assert!(text(&read).contains("Files in this skill: references/check.md"));
        assert_eq!(read.pointer("/result/structuredContent/resources/1/size"), Some(&json!(10)));
        assert_eq!(
            read.pointer("/result/structuredContent/instructions").and_then(Value::as_str),
            Some(text(&read)),
            "clients that show only structured content still get the instructions"
        );

        let file = call(&mut server, "read_skill_file", json!({ "name": "my-skill", "path": "references/check.md" }));
        assert_eq!(text(&file), "check one\n");
        assert_eq!(
            file.pointer("/result/structuredContent/text"),
            Some(&json!("check one\n")),
            "clients that show only structured content still get the file"
        );
        assert_eq!(file.pointer("/result/structuredContent/size"), Some(&json!(10)));
        assert_eq!(file.pointer("/result/structuredContent/path"), Some(&json!("references/check.md")));
        let by_uri = call(&mut server, "read_skill_file", json!({ "name": "my-skill", "path": "skill://my-skill/references/check.md" }));
        assert_eq!(text(&by_uri), "check one\n");
        assert_eq!(by_uri.pointer("/result/structuredContent/path"), Some(&json!("references/check.md")));
        let wrong_owner = call(&mut server, "read_skill_file", json!({ "name": "my-skill", "path": "skill://other/references/check.md" }));
        assert!(wrong_owner.pointer("/result/isError") == Some(&json!(true)));
        let escape = call(&mut server, "read_skill_file", json!({ "name": "my-skill", "path": "../../feeder.db" }));
        assert_eq!(escape.pointer("/result/isError"), Some(&json!(true)));

        let status = call(&mut server, "skills_status", json!({}));
        assert!(text(&status).contains("Current: 1"));

        let extension = rpc(&mut server, 2, "skills/list", json!({}));
        assert_eq!(extension.pointer("/result/resultType"), Some(&json!("complete")));
        assert_eq!(extension.pointer("/result/cacheScope"), Some(&json!("private")));
        let skill = &extension["result"]["skills"][0];
        assert_eq!(skill["uri"], "skill://my-skill/SKILL.md");
        assert_eq!(skill["frontmatter"]["description"], "Use when sharing skills.");
        let resources = skill["resources"].as_array().unwrap();
        assert_eq!(resources.len(), 2);
        assert!(resources.iter().all(|resource| resource["digest"].as_str().unwrap().starts_with("sha256:")));
        assert_eq!(resources[1]["uri"], "skill://my-skill/references/check.md");
        assert_eq!(resources[1]["path"], "references/check.md");

        let fetched = rpc(&mut server, 3, "skills/get", json!({ "uri": "skill://my-skill/SKILL.md" }));
        assert_eq!(fetched.pointer("/result/skill/uri"), Some(&json!("skill://my-skill/SKILL.md")));
        let unknown = rpc(&mut server, 4, "skills/get", json!({ "uri": "skill://missing/SKILL.md" }));
        assert_eq!(unknown.pointer("/error/code"), Some(&json!(-32602)));

        let content = rpc(&mut server, 5, "resources/read", json!({ "uri": "skill://my-skill/SKILL.md" }));
        assert!(
            content.pointer("/result/contents/0/text").and_then(Value::as_str).unwrap().contains("description: Use when sharing skills.")
        );
        let directory = rpc(&mut server, 6, "resources/directory/read", json!({ "uri": "skill://my-skill/references" }));
        assert_eq!(directory.pointer("/result/resources/0/uri"), Some(&json!("skill://my-skill/references/check.md")));
        assert_eq!(directory.pointer("/result/resources/0/mimeType"), Some(&json!("text/markdown")));

        std::fs::write(source.join("references/check.md"), "check two\n").unwrap();
        let changed = call(&mut server, "skills_status", json!({}));
        assert!(text(&changed).contains("Update available (1): my-skill"));
        let updated = call(&mut server, "manage_skills", json!({ "action": "update", "name": "my-skill" }));
        assert!(text(&updated).contains("Updated 1"));

        let removed = call(&mut server, "manage_skills", json!({ "action": "remove", "name": "my-skill" }));
        assert!(text(&removed).contains("Removed skill my-skill"));
        assert!(call(&mut server, "list_skills", json!({})).pointer("/result/structuredContent/skills/0").is_none());
    }

    #[test]
    fn manage_skills_rejects_arguments_for_another_action() {
        let store_dir = TempDir::new("mcp-skills-args");
        let mut server = Server::new(None, store_dir.path().to_path_buf(), Some(store_dir.path().to_path_buf()));
        let wrong = call(&mut server, "manage_skills", json!({ "action": "remove", "name": "x", "path": "/tmp" }));
        assert!(text(&wrong).contains("`path` doesn't apply to `remove`"), "{wrong}");
        let created =
            call(&mut server, "manage_skills", json!({ "action": "create", "name": "ok-skill", "description": "Fine.", "body": "Body" }));
        assert_eq!(created.pointer("/result/isError"), Some(&json!(false)), "{created}");
        let extra = call(&mut server, "manage_skills", json!({ "action": "create", "name": "other", "force": true }));
        assert!(text(&extra).contains("`force` doesn't apply to `create`"), "{extra}");
    }

    #[test]
    fn every_callable_skill_tool_is_advertised_and_dispatched() {
        let list = tools();
        let advertised: Vec<&str> = list.iter().filter_map(|tool| tool["name"].as_str()).collect();
        for name in SKILL_TOOLS {
            assert!(advertised.contains(&name), "{name} is callable but never advertised");
            assert!(has_tool(name));
        }
        for name in &advertised {
            assert!(SKILL_TOOLS.contains(name), "{name} is advertised but not dispatched");
        }
    }

    #[test]
    fn skills_list_rejects_a_bad_cursor_and_pages_by_offset() {
        let store_dir = TempDir::new("mcp-skills-cursor");
        let store = Store::open(store_dir.path()).unwrap();
        for name in ["alpha", "beta", "gamma"] {
            store.create_skill(&SkillDraft::new(name, format!("{name} skill"), "Body")).unwrap();
        }
        drop(store);
        let mut server = Server::new(None, store_dir.path().to_path_buf(), Some(store_dir.path().to_path_buf()));
        for cursor in [json!("not-a-number"), json!("999999999999999999999999999"), json!(3)] {
            let response = rpc(&mut server, 1, "skills/list", json!({ "cursor": cursor }));
            assert_eq!(response.pointer("/error/code"), Some(&json!(-32602)), "{response}");
        }
        let all = rpc(&mut server, 2, "skills/list", json!({}));
        let names: Vec<&str> = all["result"]["skills"].as_array().unwrap().iter().filter_map(|s| s["uri"].as_str()).collect();
        assert_eq!(names, ["skill://alpha/SKILL.md", "skill://beta/SKILL.md", "skill://gamma/SKILL.md"]);
        let page = rpc(&mut server, 3, "skills/list", json!({ "cursor": "2" }));
        assert_eq!(page["result"]["skills"][0]["uri"], "skill://gamma/SKILL.md");
        assert_eq!(page["result"]["skills"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn the_skills_index_resource_lists_the_hub() {
        let store_dir = TempDir::new("mcp-skills-index");
        let mut server = Server::new(None, store_dir.path().to_path_buf(), Some(store_dir.path().to_path_buf()));
        let created = call(
            &mut server,
            "manage_skills",
            json!({
                "action": "create",
                "name": "manual-skill",
                "description": "Hand written.",
                "body": "# Manual",
                "files": { "references/note.md": "note\n" }
            }),
        );
        assert_eq!(created.pointer("/result/isError"), Some(&json!(false)), "{created}");
        let index = rpc(&mut server, 1, "resources/read", json!({ "uri": "feeder://skills" }));
        let markdown = index.pointer("/result/contents/0/text").and_then(Value::as_str).unwrap();
        assert!(markdown.contains("## Manual\n\n- manual-skill: Hand written."), "{markdown}");
    }

    fn write_skill(dir: &Path, name: &str, description: &str) {
        std::fs::create_dir_all(dir.join(name)).unwrap();
        std::fs::write(dir.join(name).join(SKILL_FILE), format!("---\nname: {name}\ndescription: {description}\n---\nBody\n")).unwrap();
    }

    #[test]
    fn on_request_skills_stay_out_of_catalogs_but_load_by_name() {
        let store_dir = TempDir::new("mcp-on-request-store");
        let work_dir = TempDir::new("mcp-on-request-work");
        let root = work_dir.path().join("grilling");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join(SKILL_FILE),
            "---\nname: grilling\ndescription: Ask hard questions.\ndisable-model-invocation: true\n---\n\nBody.\n",
        )
        .unwrap();
        let mut server = Server::new(None, work_dir.path().to_path_buf(), Some(store_dir.path().to_path_buf()));
        let installed = call(&mut server, "manage_skills", json!({ "action": "install", "path": root }));
        assert_eq!(installed.pointer("/result/isError"), Some(&json!(false)), "{installed}");

        let listed = call(&mut server, "list_skills", json!({}));
        assert!(!text(&listed).contains("grilling"), "{}", text(&listed));
        let extension = rpc(&mut server, 2, "skills/list", json!({}));
        let names: Vec<_> = extension
            .pointer("/result/skills")
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .filter_map(|skill| skill["name"].as_str())
            .collect();
        assert!(!names.contains(&"grilling"), "{names:?}");

        let read = call(&mut server, "read_skill", json!({ "name": "grilling" }));
        assert_eq!(read.pointer("/result/isError"), Some(&json!(false)), "on-request skills still load by name: {read}");
        assert!(text(&read).contains("Body."));
    }

    #[test]
    fn skills_only_guides_discovery_and_enforces_sharing_on_reads() {
        let workspace = TempDir::new("mcp-compact");
        let bundle = workspace.path().join(".claude/skills/synced/vendor-bundle");
        write_skill(&bundle, "vendor-pdf", "A bundled PDF workflow.");
        let own = workspace.path().join("mine");
        write_skill(&own, "design-engineering-smoke", "Responsive grid and layout guidance.");
        let upstream = upstream(workspace.path());
        let store_dir = workspace.path().join("store");
        let mut server = Server::new(None, workspace.path().to_path_buf(), Some(store_dir));
        server.role = super::super::Role::Skills;
        server.home = Some(workspace.path().to_path_buf());
        {
            let store = server.open_store().unwrap();
            for path in [bundle, own, upstream] {
                assert_eq!(store.import_skills(&path, false).unwrap().imported.len(), 1);
            }
        }

        let init = rpc(
            &mut server,
            1,
            "initialize",
            json!({
                "protocolVersion": "2025-11-25", "clientInfo": { "name": "smoke-client" }
            }),
        );
        assert!(init["result"]["instructions"].as_str().unwrap().contains("collection glossary"));
        let tools = rpc(&mut server, 2, "tools/list", json!({}));
        let names: Vec<_> = tools["result"]["tools"].as_array().unwrap().iter().map(|tool| tool["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["skills_search", "skills_read"]);
        let setup_bytes =
            serde_json::to_string(&tools["result"]["tools"]).unwrap().len() + init["result"]["instructions"].as_str().unwrap().len();
        assert!(setup_bytes <= 1600, "skills-only setup uses {setup_bytes} bytes");

        assert_eq!(call(&mut server, "manage_skills", json!({ "action": "remove", "name": "my-skill" }))["result"]["isError"], true);
        assert!(rpc(&mut server, 3, "resources/read", json!({ "uri": "feeder://library" }))["error"].is_object());

        let overview = call(&mut server, "skills_search", json!({}));
        assert!(text(&overview).contains("Design Engineering (1)"));
        assert!(!text(&overview).contains("design-engineering-smoke"));
        let filtered = call(&mut server, "skills_search", json!({ "query": "responsive layout", "package": "Design Engineering" }));
        assert_eq!(filtered["result"]["structuredContent"]["skills"][0]["uri"], "skill://design-engineering-smoke/SKILL.md");
        let miss = call(&mut server, "skills_search", json!({ "query": "sharing skills", "package": "Design Engineering" }));
        assert_eq!(miss["result"]["structuredContent"]["skills"], json!([]));

        let hidden = "skill://vendor-pdf/SKILL.md";
        let listing = rpc(&mut server, 4, "skills/list", json!({}));
        assert_eq!(listing["result"]["skills"].as_array().unwrap().len(), 2);
        assert!(rpc(&mut server, 5, "skills/get", json!({ "uri": hidden }))["error"].is_object());
        assert!(rpc(&mut server, 6, "resources/read", json!({ "uri": hidden }))["error"].is_object());
        assert!(rpc(&mut server, 7, "resources/directory/read", json!({ "uri": "skill://vendor-pdf/" }))["error"].is_object());

        let read = call(
            &mut server,
            "skills_read",
            json!({
                "uris": ["skill://my-skill/SKILL.md", "skill://my-skill/references/check.md", hidden], "file_list": true
            }),
        );
        assert!(text(&read).contains("# My skill") && text(&read).contains("check one"));
        let files = read["result"]["structuredContent"]["files"].as_array().unwrap();
        assert_eq!(files.iter().map(|file| file["status"].as_str().unwrap()).collect::<Vec<_>>(), ["read", "read", "error"]);
        assert!(files[0]["text"].as_str().unwrap().contains("# My skill"), "structured content carries each body too");
        assert_eq!(files[1]["text"], "check one\n");

        server.open_store().unwrap().set_skill_shared("vendor-pdf", true).unwrap();
        assert!(rpc(&mut server, 8, "skills/get", json!({ "uri": hidden }))["result"]["skill"].is_object());
        server.open_store().unwrap().set_skill_shared("vendor-pdf", false).unwrap();
        server.role = super::super::Role::Agent;
        assert_eq!(call(&mut server, "read_skill", json!({ "name": "vendor-pdf" }))["result"]["isError"], true);
    }

    #[test]
    fn agents_find_skills_by_task_and_package_without_ones_their_host_already_loads() {
        let store_dir = TempDir::new("mcp-skills-find");
        let home = TempDir::new("mcp-skills-home");
        let shared = home.path().join("shared");
        write_skill(&shared, "animate", "Build an animation from scratch. Pick curves and durations.");
        write_skill(&shared, "rust-review", "Review Rust code for idiom and safety.");
        write_skill(&shared, "pdf", "Read and fill PDF files.");
        let native = home.path().join(".claude/skills");
        write_skill(&native, "pdf", "Read and fill PDF files.");

        let mut server = Server::new(Some("claude-code".into()), store_dir.path().to_path_buf(), Some(store_dir.path().to_path_buf()));
        server.home = Some(home.path().to_path_buf());
        server.claude_config_dir = None;
        let installed = call(&mut server, "manage_skills", json!({ "action": "install", "path": shared }));
        assert_eq!(installed.pointer("/result/isError"), Some(&json!(false)), "{installed}");

        let matched = call(&mut server, "list_skills", json!({ "query": "spring animation for a drawer" }));
        let first = matched.pointer("/result/structuredContent/skills/0/name").and_then(Value::as_str);
        assert_eq!(first, Some("animate"), "{}", text(&matched));
        assert!(text(&matched).contains("1 skill is installed in Claude Code"), "{}", text(&matched));

        let overview = call(&mut server, "list_skills", json!({}));
        assert!(text(&overview).contains("2 skills in 1 packages"), "{}", text(&overview));
        assert_eq!(overview["result"]["structuredContent"]["local"], 1);
        let local = call(&mut server, "list_skills", json!({ "local": true }));
        assert!(text(&local).contains("1 skill is installed in Claude Code"), "{}", text(&local));
        assert_eq!(local["result"]["structuredContent"]["skills"][0]["name"], "pdf");
        assert_eq!(local["result"]["structuredContent"]["skills"][0]["local"], true);
        assert!(!text(&overview).contains("pdf"));
        let package = overview.pointer("/result/structuredContent/packages/0/package").and_then(Value::as_str).unwrap().to_string();
        let listed = call(&mut server, "list_skills", json!({ "package": package }));
        assert!(text(&listed).contains("- animate (") && text(&listed).contains("- rust-review ("), "{}", text(&listed));
        let unknown = call(&mut server, "list_skills", json!({ "package": "nobody/nothing" }));
        assert!(text(&unknown).contains("No package named nobody/nothing"));

        let extension = rpc(&mut server, 2, "skills/list", json!({}));
        assert_eq!(extension.pointer("/result/skills").and_then(Value::as_array).map(Vec::len), Some(2));
        let exact = call(&mut server, "list_skills", json!({ "query": "PDF" }));
        assert_eq!(exact["result"]["structuredContent"]["available_locally"], "pdf");
        assert_eq!(exact["result"]["structuredContent"]["skills"][0]["name"], "pdf");
        assert_eq!(exact["result"]["structuredContent"]["skills"][0]["local"], true);
        let task = call(&mut server, "list_skills", json!({ "query": "read and fill PDF documents" }));
        assert_eq!(task["result"]["structuredContent"]["available_locally"], "pdf");
        assert_eq!(task["result"]["structuredContent"]["skills"][0]["host"], "Claude Code");
        let feed_task = call(&mut server, "get_feed", json!({ "task": "read and fill PDF documents" }));
        assert_eq!(feed_task.pointer("/result/structuredContent/related_skills/0/name"), Some(&json!("pdf")));
        let read = call(&mut server, "read_skill", json!({ "name": "pdf" }));
        assert_eq!(read.pointer("/result/isError"), Some(&json!(false)), "a left-out skill still loads by name");

        let feed = call(&mut server, "get_feed", json!({ "task": "review my rust changes" }));
        assert!(text(&feed).contains("Skills for this task (load with read_skill):\n- rust-review ("), "{}", text(&feed));
        assert_eq!(feed.pointer("/result/structuredContent/related_skills/0/name"), Some(&json!("rust-review")));

        let events = server.open_store().unwrap().skill_events(50).unwrap();
        let search = events.iter().find(|event| event.query.as_deref() == Some("spring animation for a drawer")).unwrap();
        assert_eq!(search.kind, SkillEventKind::Search);
        assert_eq!(search.results.first().map(String::as_str), Some("animate"));
        assert_eq!((search.left_out, search.client.as_deref()), (1, Some("claude-code")));
        assert!(events.iter().any(|event| event.kind == SkillEventKind::Read && event.skill.as_deref() == Some("pdf")));
        let suggest = events.iter().find(|event| event.kind == SkillEventKind::Suggest).unwrap();
        assert_eq!(suggest.results, vec!["rust-review".to_string()]);
        assert!(events.iter().any(|event| event.kind == SkillEventKind::Listing));
    }
}
