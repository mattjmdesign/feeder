use serde::Deserialize;
use serde_json::{Value, json};
use std::fmt::Write as _;

use feeder_core::skills::{SKILL_FILE, parse_skill_uri};

use super::{Server, ToolOutput, protocol::ann_read_only};

const MAX_FILES: usize = 8;
const MAX_TEXT_BYTES: usize = 96 * 1024;

pub(super) const INSTRUCTIONS: &str = "Feeder shares skills from this Mac. If asked to check Feeder for skills, search for the task. \
     Use native Skills discovery if available, or call skills_search with the task in query. \
     Omit the query for a collection glossary, or add package to narrow the search. \
     Use an exact local skill when Feeder identifies one. Otherwise use skills_read for the best relevant SKILL.md and only the references you need. \
     Append relative paths to the skill:// root. Continue without a Feeder skill if none fits.";

pub(super) fn tools() -> Vec<Value> {
    vec![
        json!({
            "name": "skills_search",
            "description": "Find shared skills by task, optionally within a collection. Omit query and package for the collection glossary.",
            "inputSchema": {
                "type": "object", "additionalProperties": false,
                "properties": { "query": { "type": "string" }, "package": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 20 } }
            },
            "annotations": ann_read_only()
        }),
        json!({
            "name": "skills_read",
            "description": "Read selected skill:// text files in one call. Use file_list to include supporting paths for SKILL.md.",
            "inputSchema": {
                "type": "object", "additionalProperties": false, "required": ["uris"],
                "properties": {
                    "uris": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": MAX_FILES, "uniqueItems": true },
                    "file_list": { "type": "boolean" }
                }
            },
            "annotations": ann_read_only()
        }),
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
    uris: Vec<String>,
    #[serde(default)]
    file_list: bool,
}

impl Server {
    pub(super) fn compact_skill_call(&self, tool: &str, args: &Value) -> Result<ToolOutput, String> {
        match tool {
            "skills_search" => self.search_skill_catalog(args, true),
            "skills_read" => self.read_skill_batch(args),
            _ => Err(format!("unknown tool: {tool}; call tools/list to see available tools")),
        }
    }

    pub(super) fn skills_only_resource_read(&self, params: &Value) -> Result<Value, (i64, String)> {
        let uri = params.get("uri").and_then(Value::as_str).ok_or((-32602, "`uri` is required".to_string()))?;
        self.skills_resource_read(uri)
    }

    fn read_skill_batch(&self, args: &Value) -> Result<ToolOutput, String> {
        let args: ReadArgs = super::protocol::decode_args("skills_read", args)?;
        if !(1..=MAX_FILES).contains(&args.uris.len()) {
            return Err(format!("Choose 1 to {MAX_FILES} file URIs."));
        }
        let mut text = String::new();
        let mut files = Vec::new();
        let mut remaining = MAX_TEXT_BYTES;
        let mut seen = std::collections::HashSet::new();
        for uri in args.uris {
            if !seen.insert(uri.clone()) {
                continue;
            }
            let result: Result<Value, String> = (|| {
                let mut paths = String::new();
                if args.file_list
                    && let Some((_, path)) = parse_skill_uri(&uri)
                    && path == SKILL_FILE
                {
                    let manifest = self.skills_get(&json!({ "uri": uri })).map_err(|(_, message)| message)?;
                    if let Some(resources) = manifest["skill"]["resources"].as_array() {
                        for resource in resources {
                            if let Some(file) = resource["uri"].as_str().filter(|file| *file != uri) {
                                let _ = writeln!(paths, "- {file}");
                            }
                        }
                    }
                }
                let available = remaining.checked_sub(paths.len()).ok_or("File list exceeds the text budget.")?;
                let response = self.read_skill_resource(&uri, Some(available)).map_err(|(_, message)| message)?;
                let block = &response["contents"][0];
                let body = block["text"].as_str().ok_or("The requested file has no text.")?;
                remaining -= body.len() + paths.len();
                let _ = writeln!(text, "\n## {uri}\n\n{body}");
                if !paths.is_empty() {
                    let _ = writeln!(text, "\nSupporting files\n\n{paths}");
                }
                Ok(
                    json!({ "uri": uri, "status": "read", "mimeType": block["mimeType"], "text": body, "supporting_files": paths.lines().map(|line| line.trim_start_matches("- ")).collect::<Vec<_>>() }),
                )
            })();
            match result {
                Ok(file) => files.push(file),
                Err(error) => {
                    let _ = writeln!(text, "\n{uri}: {error}");
                    files.push(json!({ "uri": uri, "status": "error", "error": error }));
                }
            }
        }
        Ok(ToolOutput::text(text.trim_start().to_string(), json!({ "files": files })))
    }
}
