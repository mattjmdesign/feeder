use std::collections::HashMap;
use std::fmt::Write as _;

use feeder_core::skills::{InstallKind, SkillEventKind, SuggestedSkill, and_list, scan_skill_installs, skill_package, summary};
use feeder_core::{Store, default_skill_roots};
use serde::Deserialize;
use serde_json::{Value, json};

use super::ToolOutput;
use super::protocol::{ann_local_write, ann_read_only, decode_args, non_empty};

const LOG_EVENTS_READ: usize = 2_000;
const DEFAULT_LIMIT: u64 = 200;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InventoryArgs {
    query: Option<String>,
    limit: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SuggestArgs {
    summary: Option<String>,
    skills: Vec<SuggestedSkillArg>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SuggestedSkillArg {
    name: String,
    reason: String,
}

pub(super) fn inventory(store: &Store, args: &Value) -> Result<ToolOutput, String> {
    let parsed: InventoryArgs = decode_args("list_skill_inventory", args)?;
    let words: Vec<String> = non_empty(parsed.query).map_or_default(|q| q.split_whitespace().map(str::to_lowercase).collect());
    let limit = usize::try_from(parsed.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, 500)).unwrap_or(500);
    let skills = store.skills().map_err(|e| e.to_string())?;
    let installs = scan_skill_installs(&default_skill_roots());
    let mut loads: HashMap<String, usize> = HashMap::new();
    for event in store.skill_events(LOG_EVENTS_READ).map_err(|e| e.to_string())? {
        if event.kind == SkillEventKind::Read
            && let Some(skill) = event.skill
        {
            *loads.entry(skill).or_default() += 1;
        }
    }
    let mut lines = Vec::new();
    let mut data = Vec::new();
    for skill in &skills {
        let package = skill_package(skill);
        let haystack = format!("{} {} {}", skill.name, skill.description, package.label).to_lowercase();
        if !words.iter().all(|word| haystack.contains(word.as_str())) {
            continue;
        }
        if data.len() >= limit {
            break;
        }
        let copies = installs.get(&skill.name).map_or(&[][..], Vec::as_slice);
        let places: Vec<String> = copies
            .iter()
            .map(|install| match install.kind {
                InstallKind::Link(_) => format!("{} (link)", install.tool),
                InstallKind::Folder => install.tool.to_string(),
            })
            .collect();
        let loaded = loads.get(&skill.name).copied().unwrap_or(0);
        let used = if loaded == 0 { "not loaded in the log".to_string() } else { format!("loaded {loaded}× in the log") };
        let where_text = if places.is_empty() { "Feeder only".to_string() } else { format!("Feeder, {}", places.join(", ")) };
        lines.push(format!("- {} · {} · {where_text} · {used} · {}", skill.name, package.label, summary(&skill.description)));
        data.push(json!({
            "name": skill.name,
            "package": package.label,
            "installed_in": places,
            "loaded": loaded,
            "description": skill.description,
        }));
    }
    let disabled: Vec<String> = store.disabled_skills().map_err(|e| e.to_string())?.into_iter().map(|skill| skill.name).collect();
    let mut text = format!("{} of {} skills.\n{}", data.len(), skills.len(), lines.join("\n"));
    if !disabled.is_empty() {
        let names: Vec<&str> = disabled.iter().map(String::as_str).collect();
        let _ = write!(text, "\nAlready disabled: {}.", and_list(&names));
    }
    Ok(ToolOutput::text(text, json!({ "skills": data, "disabled": disabled })))
}

pub(super) fn suggest(store: &Store, run_id: i64, args: &Value) -> Result<ToolOutput, String> {
    let parsed: SuggestArgs = decode_args("suggest_skill_cleanup", args)?;
    let skills = parsed.skills.into_iter().map(|skill| SuggestedSkill { name: skill.name, reason: skill.reason }).collect();
    let suggestion =
        store.suggest_skill_cleanup(Some(run_id), parsed.summary.as_deref().unwrap_or_default(), skills).map_err(|e| e.to_string())?;
    let count = suggestion.skills.len();
    Ok(ToolOutput::text(
        format!(
            "Suggested disabling {count} skill{}. The person reviews it in Feeder's Skills tab, can untick any, and decides. Nothing has changed yet.",
            if count == 1 { "" } else { "s" }
        ),
        json!({ "suggestion": suggestion.id, "skills": suggestion.skills.iter().map(|skill| &skill.name).collect::<Vec<_>>() }),
    ))
}

pub(super) fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "list_skill_inventory",
            "title": "List skills and where they're installed",
            "description": "Every skill in Feeder with its package, which agent tool folders also have a copy or link, how often agents loaded it in the recent log, and a one-line description. Also lists skills already disabled.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "query": { "type": "string", "description": "Only skills whose name, description or package contain all these words." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500 }
                }
            },
            "annotations": ann_read_only()
        }),
        json!({
            "name": "suggest_skill_cleanup",
            "title": "Suggest skills to disable",
            "description": "Put a suggestion in Feeder's Skills tab listing skills to disable, each with a one-line reason. The person reviews it, can untick any, and decides. Changes nothing by itself. A new suggestion replaces the previous one.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "summary": { "type": "string", "description": "One or two sentences on the overall cleanup." },
                    "skills": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {
                                "name": { "type": "string", "description": "Exact skill name from list_skill_inventory." },
                                "reason": { "type": "string", "description": "One line, e.g. duplicate of X, old copy, or never loaded." }
                            },
                            "required": ["name", "reason"]
                        }
                    }
                },
                "required": ["skills"]
            },
            "annotations": ann_local_write()
        }),
    ]
}
