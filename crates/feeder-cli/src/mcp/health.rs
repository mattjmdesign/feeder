use std::fmt::Write as _;
use std::path::PathBuf;

use feeder_core::setup::{self, Status, Tool};
use serde::Deserialize;
use serde_json::{Value, json};

use super::protocol::{ann_read_only, decode_args};
use super::{Server, ToolOutput};

pub(super) const HEALTH_TOOLS: [&str; 1] = ["connection_health"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HealthArgs {
    check_skill_updates: Option<bool>,
}

pub(super) fn has_tool(name: &str) -> bool {
    HEALTH_TOOLS.contains(&name)
}

pub(super) fn tools() -> Vec<Value> {
    vec![json!({
        "name": "connection_health",
        "title": "Connection health",
        "description": "Show this MCP server's health and which local agent tools are connected to Feeder.",
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "check_skill_updates": { "type": "boolean", "description": "Also compare skills with their upstream folders." }
            }
        },
        "annotations": ann_read_only()
    })]
}

struct Connection {
    tool: Tool,
    status: Status,
    installed: bool,
    app: Option<PathBuf>,
    nickname: Option<String>,
    display_name: String,
}

fn format_connection_name(c: &Connection) -> String {
    match &c.nickname {
        Some(nick) => format!("{nick} ({}, {})", c.tool.name(), c.tool.id()),
        None => format!("{} ({})", c.tool.name(), c.tool.id()),
    }
}

impl Server {
    pub(super) fn health_call(&self, name: &str, args: &Value) -> Result<ToolOutput, String> {
        match name {
            "connection_health" => {
                let parsed: HealthArgs = decode_args("connection_health", args)?;
                let (text, data) = self.health_report(parsed.check_skill_updates.unwrap_or(false))?;
                Ok(ToolOutput::text(text, data))
            }
            _ => Err(format!("unknown tool: {name}")),
        }
    }

    pub(super) fn health_report(&self, check_skill_updates: bool) -> Result<(String, Value), String> {
        let store = self.open_store()?;
        let bin = setup::feeder_binary();
        let cli = setup::cli_on_path(&bin);
        let data_dir = self.store_dir.as_deref().map_or_else(feeder_core::data_dir, std::path::Path::to_path_buf);
        let tool_prefs = setup::ToolPrefs::load(&data_dir);
        let connections: Vec<Connection> = Tool::ALL
            .into_iter()
            .map(|tool| Connection {
                tool,
                status: setup::status(tool, &bin),
                installed: setup::detected(tool),
                app: setup::app_path(tool),
                nickname: tool_prefs.nickname(tool).map(str::to_string),
                display_name: tool_prefs.display_name(tool),
            })
            .collect();
        let skills = store.skills().map_err(|e| e.to_string())?;
        let updates = if check_skill_updates {
            let checks = store.check_skills(None).map_err(|e| e.to_string())?;
            json!({
                "available": checks.iter().filter(|c| c.state == feeder_core::UpdateState::Available).count(),
                "diverged": checks.iter().filter(|c| c.state == feeder_core::UpdateState::Diverged).count(),
                "missing": checks.iter().filter(|c| c.state == feeder_core::UpdateState::Missing).count(),
            })
        } else {
            Value::Null
        };

        let connected: Vec<&Connection> = connections.iter().filter(|c| c.status == Status::Connected).collect();
        let attention: Vec<&Connection> = connections.iter().filter(|c| c.status != Status::Connected).collect();
        let cli_line = match &cli {
            Some((path, true)) => format!("{} (on PATH, matches the installed feeder)", path.display()),
            Some((path, false)) => format!("{} (on PATH, but not the installed feeder at {})", path.display(), bin.display()),
            None => format!("{} (not on PATH)", bin.display()),
        };
        let mut text = format!(
            "Feeder MCP {} · protocol {} · stdio\nData: {}\nCLI: {cli_line}\nSkills: {} in the shared hub",
            env!("CARGO_PKG_VERSION"),
            self.protocol_version,
            data_dir.display(),
            skills.len()
        );
        if let Some(updates) = updates.as_object() {
            let _ = write!(
                text,
                " · {} updates available · {} edited · {} upstream missing",
                updates["available"], updates["diverged"], updates["missing"]
            );
        }
        let _ = write!(text, "\n\nConnected tools ({} of {}):", connected.len(), connections.len());
        for connection in &connected {
            let _ = write!(text, "\n- {}", format_connection_name(connection));
        }
        if connected.is_empty() {
            text.push_str("\n- none");
        }
        text.push_str("\n\nNeeds attention:");
        for connection in &attention {
            let state =
                if !connection.installed { "not installed on this Mac".to_string() } else { status_label(connection.status).to_string() };
            let app = connection.app.as_ref().map_or_else(String::new, |path| format!(" · {}", path.display()));
            let _ = write!(text, "\n- {}: {state}{app}", format_connection_name(connection));
        }

        let data = json!({
            "server": {
                "name": "feeder",
                "version": env!("CARGO_PKG_VERSION"),
                "protocol": self.protocol_version,
                "transport": "stdio",
                "data_dir": data_dir,
            },
            "cli": {
                "binary": bin,
                "on_path": cli.as_ref().map(|(path, _)| path),
                "matches_installed": cli.as_ref().map(|(_, matches)| *matches),
            },
            "connections": connections.iter().map(|c| json!({
                "id": c.tool.id(),
                "name": c.tool.name(),
                "nickname": c.nickname,
                "display_name": c.display_name,
                "installed": c.installed,
                "status": status_label(c.status),
                "connected": c.status == Status::Connected,
                "app": c.app,
            })).collect::<Vec<_>>(),
            "connected": connected.iter().map(|c| c.tool.id()).collect::<Vec<_>>(),
            "skills": { "total": skills.len(), "updates": updates },
        });
        Ok((text, data))
    }
}

fn status_label(status: Status) -> &'static str {
    match status {
        Status::Connected => "connected",
        Status::Outdated => "connected to a different feeder build",
        Status::Missing => "not connected",
        Status::Manual => "needs a manual config edit",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn every_callable_health_tool_is_advertised_and_dispatched() {
        let list = tools();
        let advertised: Vec<&str> = list.iter().filter_map(|tool| tool["name"].as_str()).collect();
        for name in HEALTH_TOOLS {
            assert!(advertised.contains(&name), "{name} is callable but never advertised");
            assert!(has_tool(name));
        }
        for name in &advertised {
            assert!(HEALTH_TOOLS.contains(name), "{name} is advertised but not dispatched");
        }
    }

    #[test]
    fn connection_health_reports_server_cli_tools_and_skills() {
        let store_dir = TempDir::new("mcp-health-store");
        let work_dir = TempDir::new("mcp-health-work");
        let mut server = Server::new(None, work_dir.path().to_path_buf(), Some(store_dir.path().to_path_buf()));
        let response = server
            .handle(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "connection_health", "arguments": { "check_skill_updates": true } }
            }))
            .unwrap();
        assert_eq!(response.pointer("/result/isError"), Some(&json!(false)), "{response}");
        let data = &response["result"]["structuredContent"];
        assert_eq!(data["server"]["name"], "feeder");
        assert_eq!(data["server"]["transport"], "stdio");
        assert_eq!(data["cli"]["binary"], setup::feeder_binary().display().to_string());
        let connections = data["connections"].as_array().unwrap();
        let ids: Vec<&str> = connections.iter().filter_map(|c| c["id"].as_str()).collect();
        let expected: Vec<&str> = Tool::ALL.iter().map(|tool| tool.id()).collect();
        assert_eq!(ids, expected);
        assert!(connections.iter().all(|c| c["status"].is_string() && c["installed"].is_boolean()));
        assert_eq!(data["skills"]["total"], 0);
        assert_eq!(data["skills"]["updates"]["available"], 0);
        let text = response.pointer("/result/content/0/text").and_then(Value::as_str).unwrap();
        assert!(text.contains("Feeder MCP"));
        assert!(text.contains("Connected tools"));
        assert!(text.contains("Needs attention"));

        let resource = server
            .handle(&json!({ "jsonrpc": "2.0", "id": 2, "method": "resources/read", "params": { "uri": "feeder://health" } }))
            .unwrap();
        let markdown = resource.pointer("/result/contents/0/text").and_then(Value::as_str).unwrap();
        assert!(markdown.contains("Skills: 0"));
        assert!(markdown.contains("Claude Code"));

        let mut prefs = setup::ToolPrefs::new();
        prefs.set_nickname(Tool::ClaudeCode, "Work Claude");
        prefs.save(store_dir.path()).unwrap();
        let renamed = server
            .handle(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "connection_health" }
            }))
            .unwrap();
        let claude =
            renamed["result"]["structuredContent"]["connections"].as_array().unwrap().iter().find(|c| c["id"] == "claude-code").unwrap();
        assert_eq!(claude["nickname"], "Work Claude");
        assert_eq!(claude["display_name"], "Work Claude");
        let renamed_text = renamed.pointer("/result/content/0/text").and_then(Value::as_str).unwrap();
        assert!(renamed_text.contains("Work Claude (Claude Code, claude-code)"));
        let renamed_resource = server
            .handle(&json!({ "jsonrpc": "2.0", "id": 4, "method": "resources/read", "params": { "uri": "feeder://health" } }))
            .unwrap();
        assert!(
            renamed_resource
                .pointer("/result/contents/0/text")
                .and_then(Value::as_str)
                .unwrap()
                .contains("Work Claude (Claude Code, claude-code)")
        );
    }
}
