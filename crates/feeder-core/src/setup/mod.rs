mod prefs;

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::{Value, json};

use crate::jsonc::{remove_jsonc_entry, splice_jsonc_entry};
use crate::path::{home, read_regular_file, same_file, search_path_env, t3_config_dirs};

pub use crate::jsonc::strip_jsonc_comments;
pub use crate::path::{cli_on_path, feeder_binary, install_cli_link, refresh_search_paths, remove_cli_links, which};
pub use prefs::{TOOL_NICKNAME_CHARS, ToolPrefs, cap_nickname};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tool {
    ClaudeCode,
    ClaudeDesktop,
    Codex,
    Cursor,
    Antigravity,
    T3Code,
    OpenCode,
}

impl Tool {
    pub const ALL: [Tool; 7] =
        [Tool::ClaudeCode, Tool::ClaudeDesktop, Tool::Codex, Tool::Cursor, Tool::Antigravity, Tool::T3Code, Tool::OpenCode];

    pub fn id(self) -> &'static str {
        match self {
            Tool::ClaudeCode => "claude-code",
            Tool::T3Code => "t3-code",
            Tool::Codex => "codex",
            Tool::ClaudeDesktop => "claude-desktop",
            Tool::Cursor => "cursor",
            Tool::Antigravity => "antigravity",
            Tool::OpenCode => "opencode",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Tool::ClaudeCode => "Claude Code",
            Tool::T3Code => "T3 Code",
            Tool::Codex => "Codex",
            Tool::ClaudeDesktop => "Claude Desktop",
            Tool::Cursor => "Cursor",
            Tool::Antigravity => "Antigravity",
            Tool::OpenCode => "OpenCode",
        }
    }

    pub fn account_backend(self) -> Option<crate::gardener::Backend> {
        match self {
            Tool::ClaudeCode => Some(crate::gardener::Backend::ClaudeCode),
            Tool::Codex => Some(crate::gardener::Backend::Codex),
            Tool::OpenCode => Some(crate::gardener::Backend::OpenCode),
            Tool::ClaudeDesktop | Tool::Cursor | Tool::Antigravity | Tool::T3Code => None,
        }
    }

    pub fn parse(s: &str) -> Option<Tool> {
        let s = s.trim().to_ascii_lowercase().replace([' ', '_'], "-");
        let alias = match s.as_str() {
            "claude" => "claude-code",
            "t3" | "t3code" => "t3-code",
            "claude-app" => "claude-desktop",
            other => other,
        };
        Tool::ALL.into_iter().find(|t| t.id() == alias)
    }
}

#[derive(Clone)]
enum Config {
    ClaudeCli { config_dir: Option<PathBuf> },
    Json { path: PathBuf, key: &'static str, opencode: bool },
    CodexToml { path: PathBuf },
}

fn configs(tool: Tool) -> Vec<Config> {
    let h = home();
    match tool {
        Tool::ClaudeCode => vec![Config::ClaudeCli { config_dir: None }],
        Tool::T3Code => {
            let mut c: Vec<Config> = t3_config_dirs().into_iter().map(|d| Config::ClaudeCli { config_dir: Some(d) }).collect();
            c.push(Config::CodexToml { path: h.join(".codex/config.toml") });
            c
        }
        Tool::Codex => vec![Config::CodexToml { path: h.join(".codex/config.toml") }],
        Tool::ClaudeDesktop => vec![Config::Json {
            path: h.join("Library/Application Support/Claude/claude_desktop_config.json"),
            key: "mcpServers",
            opencode: false,
        }],
        Tool::Cursor => vec![Config::Json { path: h.join(".cursor/mcp.json"), key: "mcpServers", opencode: false }],
        Tool::Antigravity => vec![Config::Json { path: h.join(".gemini/antigravity/mcp_config.json"), key: "mcpServers", opencode: false }],
        Tool::OpenCode => vec![Config::Json { path: h.join(".config/opencode/opencode.json"), key: "mcp", opencode: true }],
    }
}

pub fn detected(tool: Tool) -> bool {
    let h = home();
    let app = app_path(tool).is_some();
    match tool {
        Tool::ClaudeCode => which("claude").is_some(),
        Tool::T3Code => app || !t3_config_dirs().is_empty(),
        Tool::Codex => which("codex").is_some() || h.join(".codex").is_dir(),
        Tool::ClaudeDesktop => app,
        Tool::Cursor => app || h.join(".cursor").is_dir(),
        Tool::Antigravity => app || h.join(".gemini/antigravity").is_dir(),
        Tool::OpenCode => which("opencode").is_some() || app || h.join(".config/opencode").is_dir(),
    }
}

impl Tool {
    pub fn app_names(self) -> &'static [&'static str] {
        match self {
            Tool::ClaudeCode => &[],
            Tool::ClaudeDesktop => &["Claude.app"],
            Tool::Codex => &["Codex.app"],
            Tool::Cursor => &["Cursor.app"],
            Tool::Antigravity => &["Antigravity.app"],
            Tool::T3Code => &["T3 Code (Beta).app", "T3 Code.app"],
            Tool::OpenCode => &["OpenCode.app"],
        }
    }
}

pub fn app_path(tool: Tool) -> Option<PathBuf> {
    let h = home();
    tool.app_names().iter().flat_map(|name| [Path::new("/Applications").join(name), h.join("Applications").join(name)]).find(|p| p.exists())
}

fn entry(bin: &Path, opencode: bool) -> Value {
    let bin = bin.display().to_string();
    if opencode { json!({ "type": "local", "command": [bin, "mcp"], "enabled": true }) } else { json!({ "command": bin, "args": ["mcp"] }) }
}

fn codex_block(bin: &Path) -> String {
    format!("[mcp_servers.feeder]\ncommand = {}\nargs = [\"mcp\"]\n", toml_string(&bin.display().to_string()))
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub fn toml_string(value: &str) -> String {
    if value.contains('\'') || value.chars().any(char::is_control) {
        serde_json::to_string(value).unwrap_or_default()
    } else {
        format!("'{value}'")
    }
}

pub fn mcp_json(bin: &Path) -> String {
    serde_json::to_string_pretty(&json!({ "mcpServers": { "feeder": entry(bin, false) } })).unwrap_or_default()
}

pub fn snippet(tool: Tool, bin: &Path) -> String {
    let mut out = String::new();
    for c in configs(tool) {
        match c {
            Config::ClaudeCli { config_dir } => {
                let prefix = config_dir.map_or_default(|d| format!("CLAUDE_CONFIG_DIR={} ", shell_quote(&d.display().to_string())));
                let _ = writeln!(out, "{prefix}claude mcp add --scope user feeder -- {} mcp", shell_quote(&bin.display().to_string()));
            }
            Config::Json { path, key, opencode } => {
                let block = json!({ key: { "feeder": entry(bin, opencode) } });
                let _ = write!(out, "# {}\n{}\n", path.display(), serde_json::to_string_pretty(&block).unwrap_or_default());
            }
            Config::CodexToml { path } => {
                let _ = write!(out, "# {}\n{}", path.display(), codex_block(bin));
            }
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Connected,
    Outdated,
    Missing,
    Manual,
}

fn needs_manual(config: &Config) -> bool {
    let Config::Json { path, opencode: true, .. } = config else { return false };
    let jsonc = path.with_extension("jsonc");
    let readable = |p: &Path| {
        std::fs::read_to_string(p).is_ok_and(|raw| {
            serde_json::from_str::<Value>(&raw).is_ok() || serde_json::from_str::<Value>(&strip_jsonc_comments(&raw)).is_ok()
        })
    };
    (path.is_file() || jsonc.is_file()) && !readable(path) && !readable(&jsonc)
}

pub fn status(tool: Tool, bin: &Path) -> Status {
    status_of(configs(tool), bin)
}

fn status_of(configs: Vec<Config>, bin: &Path) -> Status {
    if configs.iter().any(needs_manual) {
        return Status::Manual;
    }
    let found: Vec<Option<bool>> = configs.into_iter().map(|c| configured_command(c).map(|cmd| same_file(&cmd, bin))).collect();
    if found.iter().all(|f| *f == Some(true)) {
        Status::Connected
    } else if found.iter().all(Option::is_none) {
        Status::Missing
    } else {
        Status::Outdated
    }
}

fn configured_command(config: Config) -> Option<PathBuf> {
    let read_json = |path: &Path| serde_json::from_str::<Value>(&std::fs::read_to_string(path).ok()?).ok();
    let read_jsonc = |path: &Path| {
        let raw = std::fs::read_to_string(path).ok()?;
        serde_json::from_str::<Value>(&strip_jsonc_comments(&raw)).ok()
    };
    match config {
        Config::ClaudeCli { config_dir } => {
            let doc = read_json(&config_dir.unwrap_or_else(home).join(".claude.json"))?;
            doc.get("mcpServers")?.get("feeder")?.get("command")?.as_str().map(PathBuf::from)
        }
        Config::Json { path, key, opencode } => {
            let doc = if opencode { read_jsonc(&path).or_else(|| read_jsonc(&path.with_extension("jsonc"))) } else { read_json(&path) }?;
            let server = doc.get(key)?.get("feeder")?;
            if opencode && server.get("enabled").and_then(Value::as_bool) == Some(false) {
                return None;
            }
            let command = if opencode { server.get("command")?.get(0)? } else { server.get("command")? };
            command.as_str().map(PathBuf::from)
        }
        Config::CodexToml { path } => {
            let text = std::fs::read_to_string(path).ok()?;
            parse_codex_command(&text)
        }
    }
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_dq = false;
    let mut in_sq = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if in_dq {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_dq = false;
            }
        } else if in_sq {
            if ch == '\'' {
                in_sq = false;
            }
        } else {
            match ch {
                '"' => in_dq = true,
                '\'' => in_sq = true,
                '#' => return &line[..idx],
                _ => {}
            }
        }
    }
    line
}

fn parse_codex_command(text: &str) -> Option<PathBuf> {
    let mut in_table = false;
    for raw in text.lines() {
        let line = strip_toml_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            in_table = line == "[mcp_servers.feeder]";
            continue;
        }
        if !in_table {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else { continue };
        if key.trim() != "command" {
            continue;
        }
        let val = val.trim();
        let parsed = if let Some(inner) = val.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
            inner.replace("\\\"", "\"").replace("\\\\", "\\")
        } else if let Some(inner) = val.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
            inner.to_string()
        } else {
            continue;
        };
        return Some(PathBuf::from(parsed));
    }
    None
}

#[derive(Debug)]
pub enum Outcome {
    Added,
    Updated,
    Removed,
    Already,
    Skipped(String),
}

pub fn connect(tool: Tool, bin: &Path) -> Vec<(String, Outcome)> {
    configs(tool).into_iter().map(|c| apply(c, bin)).collect()
}

fn apply(config: Config, bin: &Path) -> (String, Outcome) {
    match config {
        Config::ClaudeCli { config_dir } => {
            let place = config_dir.as_ref().map_or_else(|| "Claude Code (user scope)".into(), |d| d.display().to_string());
            if configured_command(Config::ClaudeCli { config_dir: config_dir.clone() }).is_some_and(|cmd| same_file(&cmd, bin)) {
                return (place, Outcome::Already);
            }
            let Some(claude) = which("claude") else { return (place, Outcome::Skipped("the claude CLI isn't installed".into())) };
            let env_path = search_path_env(claude.parent());
            let run = |args: &[&str]| {
                let mut cmd = Command::new(&claude);
                cmd.env("PATH", &env_path).args(args);
                if let Some(d) = &config_dir {
                    cmd.env("CLAUDE_CONFIG_DIR", d);
                }
                crate::process::output_with_timeout(&mut cmd, Duration::from_secs(30))
            };
            let existed = run(&["mcp", "get", "feeder"]).is_ok_and(|o| o.status.success());
            let bin_s = bin.display().to_string();
            let add = ["mcp", "add", "--scope", "user", "feeder", "--", &bin_s, "mcp"];
            let added = match run(&add) {
                Ok(o) if o.status.success() => Ok(o),
                Ok(o) if existed && String::from_utf8_lossy(&o.stderr).to_ascii_lowercase().contains("already") => {
                    let _ = run(&["mcp", "remove", "--scope", "user", "feeder"]);
                    run(&add)
                }
                other => other,
            };
            match added {
                Ok(o) if o.status.success() => (place, if existed { Outcome::Updated } else { Outcome::Added }),
                Ok(o) => (place, Outcome::Skipped(String::from_utf8_lossy(&o.stderr).trim().to_string())),
                Err(e) => (place, Outcome::Skipped(e.to_string())),
            }
        }
        Config::Json { path, key, opencode } => {
            let place = path.display().to_string();
            let jsonc = path.with_extension("jsonc");
            let (target, text) = if opencode && !path.is_file() && jsonc.is_file() {
                match std::fs::read_to_string(&jsonc) {
                    Ok(text) => (jsonc, text),
                    Err(e) => return (place, Outcome::Skipped(e.to_string())),
                }
            } else {
                match std::fs::read_to_string(&path) {
                    Ok(text) => (path, text),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => (path, String::new()),
                    Err(e) => return (place, Outcome::Skipped(e.to_string())),
                }
            };
            let place = target.display().to_string();
            let want = entry(bin, opencode);
            if !text.trim().is_empty() && serde_json::from_str::<Value>(&text).is_err() {
                if !opencode {
                    return (
                        place,
                        Outcome::Skipped("not plain JSON (comments?); add the snippet from `feeder setup --print` by hand".into()),
                    );
                }
                return apply_jsonc(&target, &place, key, &want, &text);
            }
            let mut doc = if text.trim().is_empty() {
                json!({})
            } else {
                match serde_json::from_str::<Value>(&text) {
                    Ok(v) if v.is_object() => v,
                    _ => return (place, Outcome::Skipped("the config's top level isn't an object".into())),
                }
            };
            let servers = doc.as_object_mut().expect("checked above").entry(key).or_insert_with(|| json!({}));
            let Some(servers) = servers.as_object_mut() else { return (place, Outcome::Skipped(format!("`{key}` isn't an object"))) };
            let outcome = match servers.get("feeder") {
                Some(v) if *v == want => return (place, Outcome::Already),
                Some(_) => Outcome::Updated,
                None => Outcome::Added,
            };
            servers.insert("feeder".into(), want);
            let Ok(json) = serde_json::to_string_pretty(&doc) else {
                return (place, Outcome::Skipped("couldn't serialize the config".into()));
            };
            match write_with_backup(&target, &format!("{json}\n")) {
                Ok(()) => (place, outcome),
                Err(e) => (place, Outcome::Skipped(e.to_string())),
            }
        }
        Config::CodexToml { path } => {
            let place = path.display().to_string();
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(e) => return (place, Outcome::Skipped(e.to_string())),
            };
            let block = codex_block(bin);
            if text.contains(&block) {
                return (place, Outcome::Already);
            }
            let (next, outcome) = match remove_toml_table(&text, "mcp_servers.feeder") {
                Some(without) => (without, Outcome::Updated),
                None => (text.clone(), Outcome::Added),
            };
            let sep = if next.is_empty() || next.ends_with("\n\n") {
                ""
            } else if next.ends_with('\n') {
                "\n"
            } else {
                "\n\n"
            };
            match write_with_backup(&path, &format!("{next}{sep}{block}")) {
                Ok(()) => (place, outcome),
                Err(e) => (place, Outcome::Skipped(e.to_string())),
            }
        }
    }
}

fn remove_toml_table(text: &str, name: &str) -> Option<String> {
    let exact = format!("[{name}]");
    let subprefix = format!("[{name}.");
    let mut out = String::new();
    let mut found = false;
    let mut skipping = false;
    for line in text.split_inclusive('\n') {
        let t = strip_toml_comment(line).trim();
        if t == exact || (t.starts_with(&subprefix) && t.ends_with(']')) {
            found = true;
            skipping = true;
            continue;
        }
        if skipping && t.starts_with('[') {
            skipping = false;
        }
        if !skipping {
            out.push_str(line);
        }
    }
    found.then_some(out)
}

fn apply_jsonc(target: &Path, place: &str, key: &str, want: &Value, text: &str) -> (String, Outcome) {
    let Ok(doc) = serde_json::from_str::<Value>(&strip_jsonc_comments(text)) else {
        return (place.to_string(), Outcome::Skipped("couldn't read the commented config".into()));
    };
    if !doc.is_object() {
        return (place.to_string(), Outcome::Skipped("the config's top level isn't an object".into()));
    }
    let outcome = match doc.get(key).and_then(Value::as_object).and_then(|servers| servers.get("feeder")) {
        Some(existing) if existing == want => return (place.to_string(), Outcome::Already),
        Some(_) => Outcome::Updated,
        None => Outcome::Added,
    };
    match splice_jsonc_entry(text, key, "feeder", want) {
        Ok((next, _)) => match write_with_backup(target, &next) {
            Ok(()) => (place.to_string(), outcome),
            Err(e) => (place.to_string(), Outcome::Skipped(e.to_string())),
        },
        Err(why) => (place.to_string(), Outcome::Skipped(why)),
    }
}

fn write_with_backup(path: &Path, contents: &str) -> std::io::Result<()> {
    let target = if path.is_symlink() { std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()) } else { path.to_path_buf() };
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let backup = PathBuf::from(format!("{}.feeder-backup", target.display()));
    if target.exists() && !backup.exists() {
        let existing = std::fs::read(&target)?;
        crate::atomic::create_private(&backup, &existing)?;
    }
    crate::atomic::replace_private(&target, contents.as_bytes())
}

fn skill_bodies() -> [(&'static str, String); 2] {
    [("feeder-update", crate::skill_markdown()), ("feeder-notebook", crate::notebook_skill_markdown())]
}

fn sync_managed_skill(dir: &Path, body: &[u8]) -> Option<()> {
    if !std::fs::symlink_metadata(dir).ok()?.is_dir() {
        return None;
    }
    let file = dir.join("SKILL.md");
    let receipt = dir.join(".feeder-installed");
    let installed = read_regular_file(&receipt)?;
    if installed == body || read_regular_file(&file)? != installed {
        return None;
    }
    crate::atomic::replace_private(&file, body).ok()?;
    crate::atomic::replace_private(&receipt, body).ok()
}

fn install_managed_skill(dir: &Path, body: &[u8]) -> Option<()> {
    std::fs::create_dir_all(dir).ok()?;
    if !std::fs::symlink_metadata(dir).ok()?.is_dir() {
        return None;
    }
    let receipt = dir.join(".feeder-installed");
    if std::fs::symlink_metadata(&receipt).is_ok() {
        return sync_managed_skill(dir, body);
    }
    crate::atomic::create_private(&dir.join("SKILL.md"), body).ok()?;
    crate::atomic::create_private(&receipt, body).ok()
}

fn remove_managed_skill(dir: &Path) -> Option<()> {
    if !std::fs::symlink_metadata(dir).ok()?.is_dir() {
        return None;
    }
    let file = dir.join("SKILL.md");
    let receipt = dir.join(".feeder-installed");
    if read_regular_file(&file)? != read_regular_file(&receipt)? {
        return None;
    }
    std::fs::remove_file(file).ok()?;
    std::fs::remove_file(receipt).ok()?;
    let _ = std::fs::remove_dir(dir);
    Some(())
}

pub fn install_skills() -> Vec<PathBuf> {
    let skills = skill_bodies();
    skill_roots()
        .into_iter()
        .filter(|r| r.is_dir() || r.parent().is_some_and(Path::is_dir))
        .flat_map(|r| skills.iter().map(move |(name, body)| (r.join(name), body)))
        .filter_map(|(dir, body)| install_managed_skill(&dir, body.as_bytes()).map(|()| dir))
        .collect()
}

pub fn sync_installed_skills() -> Vec<PathBuf> {
    let skills = skill_bodies();
    skill_roots()
        .into_iter()
        .flat_map(|r| skills.iter().map(move |(name, body)| (r.join(name), body)))
        .filter_map(|(dir, body)| sync_managed_skill(&dir, body.as_bytes()).map(|()| dir))
        .collect()
}

pub fn remove_skills() -> Vec<PathBuf> {
    skill_roots()
        .into_iter()
        .flat_map(|r| ["feeder-update", "feeder-notebook"].map(|name| r.join(name)))
        .filter(|dir| remove_managed_skill(dir).is_some())
        .collect()
}

pub fn disconnect(tool: Tool) -> Vec<(String, Outcome)> {
    configs(tool)
        .into_iter()
        .filter(|c| !(tool == Tool::T3Code && matches!(c, Config::CodexToml { .. }) && detected(Tool::Codex)))
        .map(unapply)
        .collect()
}

fn unapply(config: Config) -> (String, Outcome) {
    match config {
        Config::ClaudeCli { config_dir } => {
            let place = config_dir.as_ref().map_or_else(|| "Claude Code (user scope)".into(), |d| d.display().to_string());
            if configured_command(Config::ClaudeCli { config_dir: config_dir.clone() }).is_none() {
                return (place, Outcome::Already);
            }
            let Some(claude) = which("claude") else { return (place, Outcome::Skipped("the claude CLI isn't installed".into())) };
            let mut cmd = Command::new(&claude);
            cmd.env("PATH", search_path_env(claude.parent())).args(["mcp", "remove", "--scope", "user", "feeder"]);
            if let Some(d) = &config_dir {
                cmd.env("CLAUDE_CONFIG_DIR", d);
            }
            match crate::process::output_with_timeout(&mut cmd, Duration::from_secs(30)) {
                Ok(o) if o.status.success() => (place, Outcome::Removed),
                Ok(o) => (place, Outcome::Skipped(String::from_utf8_lossy(&o.stderr).trim().to_string())),
                Err(e) => (place, Outcome::Skipped(e.to_string())),
            }
        }
        Config::Json { path, key, opencode } => {
            let place = path.display().to_string();
            let jsonc = path.with_extension("jsonc");
            let (target, text) = if opencode && !path.is_file() && jsonc.is_file() {
                match std::fs::read_to_string(&jsonc) {
                    Ok(text) => (jsonc, text),
                    Err(e) => return (place, Outcome::Skipped(e.to_string())),
                }
            } else {
                match std::fs::read_to_string(&path) {
                    Ok(text) => (path, text),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (place, Outcome::Already),
                    Err(e) => return (place, Outcome::Skipped(e.to_string())),
                }
            };
            let place = target.display().to_string();
            if let Ok(mut doc) = serde_json::from_str::<Value>(&text) {
                let removed = doc.get_mut(key).and_then(Value::as_object_mut).and_then(|servers| servers.remove("feeder"));
                if removed.is_none() {
                    return (place, Outcome::Already);
                }
                let Ok(json) = serde_json::to_string_pretty(&doc) else {
                    return (place, Outcome::Skipped("couldn't serialize the config".into()));
                };
                return match write_with_backup(&target, &format!("{json}\n")) {
                    Ok(()) => (place, Outcome::Removed),
                    Err(e) => (place, Outcome::Skipped(e.to_string())),
                };
            }
            if !opencode {
                return (place, Outcome::Skipped("not plain JSON (comments?); remove the `feeder` entry by hand".into()));
            }
            match remove_jsonc_entry(&text, key, "feeder") {
                Ok(None) => (place, Outcome::Already),
                Ok(Some(next)) => match write_with_backup(&target, &next) {
                    Ok(()) => (place, Outcome::Removed),
                    Err(e) => (place, Outcome::Skipped(e.to_string())),
                },
                Err(why) => (place, Outcome::Skipped(why)),
            }
        }
        Config::CodexToml { path } => {
            let place = path.display().to_string();
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (place, Outcome::Already),
                Err(e) => return (place, Outcome::Skipped(e.to_string())),
            };
            let Some(without) = remove_toml_table(&text, "mcp_servers.feeder") else { return (place, Outcome::Already) };
            match write_with_backup(&path, &without) {
                Ok(()) => (place, Outcome::Removed),
                Err(e) => (place, Outcome::Skipped(e.to_string())),
            }
        }
    }
}

fn skill_roots() -> Vec<PathBuf> {
    let claude_config = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from);
    crate::skills::homes::managed_dirs(&home(), claude_config.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::SetupScratch;

    #[test]
    fn skill_updates_and_uninstall_preserve_user_files() {
        let root = SetupScratch::new();
        let dir = root.path().join("feeder-update");
        let file = dir.join("SKILL.md");
        install_managed_skill(&dir, b"original").unwrap();
        sync_managed_skill(&dir, b"updated").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"updated");
        let extra = dir.join("notes.md");
        std::fs::write(&extra, "my notes").unwrap();
        std::fs::write(&file, "my guide").unwrap();
        assert!(install_managed_skill(&dir, b"replacement").is_none());
        assert!(remove_managed_skill(&dir).is_none());
        assert_eq!(std::fs::read(&file).unwrap(), b"my guide");
        std::fs::write(&file, "updated").unwrap();
        remove_managed_skill(&dir).unwrap();
        assert!(!file.exists());
        assert_eq!(std::fs::read(&extra).unwrap(), b"my notes");
    }

    #[test]
    fn tool_names_parse_with_aliases() {
        assert_eq!(Tool::parse("Claude"), Some(Tool::ClaudeCode));
        assert_eq!(Tool::parse("t3"), Some(Tool::T3Code));
        assert_eq!(Tool::parse("OpenCode"), Some(Tool::OpenCode));
        assert_eq!(Tool::parse("vim"), None);
    }

    #[test]
    fn json_configs_keep_their_other_servers_and_order() {
        let dir = std::env::temp_dir().join(format!("feeder-setup-{}", std::process::id()));
        let path = dir.join("mcp.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, r#"{"zeta": 1, "mcpServers": {"other": {"url": "x"}}, "alpha": 2}"#).unwrap();
        let bin = Path::new("/usr/local/bin/feeder");
        let cfg = || Config::Json { path: path.clone(), key: "mcpServers", opencode: false };
        assert!(matches!(apply(cfg(), bin).1, Outcome::Added));
        assert!(matches!(apply(cfg(), bin).1, Outcome::Already));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.find("zeta").unwrap() < text.find("alpha").unwrap(), "order kept: {text}");
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["mcpServers"]["other"]["url"], "x");
        assert_eq!(v["mcpServers"]["feeder"]["args"][0], "mcp");
        assert!(dir.join("mcp.json.feeder-backup").exists());
        std::fs::write(&path, "{ // comment\n}").unwrap();
        assert!(matches!(apply(cfg(), bin).1, Outcome::Skipped(_)));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn status_reads_each_config_shape() {
        let dir = std::env::temp_dir().join(format!("feeder-status-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("feeder");
        std::fs::write(&bin, "").unwrap();
        let json = |p: &str| Config::Json { path: dir.join(p), key: "mcpServers", opencode: false };
        assert_eq!(configured_command(json("missing.json")), None);
        apply(json("mcp.json"), &bin);
        assert_eq!(configured_command(json("mcp.json")), Some(bin.clone()));
        let toml = dir.join("config.toml");
        apply(Config::CodexToml { path: toml.clone() }, Path::new("/old/feeder"));
        assert_eq!(configured_command(Config::CodexToml { path: toml.clone() }), Some(PathBuf::from("/old/feeder")));
        let opencode = Config::Json { path: dir.join("opencode.json"), key: "mcp", opencode: true };
        apply(opencode, &bin);
        assert_eq!(configured_command(Config::Json { path: dir.join("opencode.json"), key: "mcp", opencode: true }), Some(bin.clone()));
        let disabled = json!({ "mcp": { "feeder": { "type": "local", "command": [bin, "mcp"], "enabled": false } } });
        std::fs::write(dir.join("opencode.json"), disabled.to_string()).expect("disable the saved connection");
        assert_eq!(configured_command(Config::Json { path: dir.join("opencode.json"), key: "mcp", opencode: true }), None);
        let link = dir.join("link");
        std::os::unix::fs::symlink(&bin, &link).unwrap();
        assert!(same_file(&link, &bin), "a link to the same CLI counts as connected");
        assert!(mcp_json(&bin).contains("\"args\": [\n        \"mcp\"\n      ]"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn disconnect_removes_only_feeders_entry() {
        let dir = std::env::temp_dir().join(format!("feeder-unsetup-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = Path::new("/usr/local/bin/feeder");
        let path = dir.join("mcp.json");
        std::fs::write(&path, r#"{"mcpServers": {"other": {"url": "x"}}}"#).unwrap();
        let json = || Config::Json { path: path.clone(), key: "mcpServers", opencode: false };
        apply(json(), bin);
        assert!(matches!(unapply(json()).1, Outcome::Removed));
        assert!(matches!(unapply(json()).1, Outcome::Already), "a second disconnect changes nothing");
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(v["mcpServers"].get("feeder").is_none() && v["mcpServers"]["other"]["url"] == "x");
        let toml = dir.join("config.toml");
        std::fs::write(&toml, "model = \"x\"\n").unwrap();
        apply(Config::CodexToml { path: toml.clone() }, bin);
        assert!(matches!(unapply(Config::CodexToml { path: toml.clone() }).1, Outcome::Removed));
        assert!(!std::fs::read_to_string(&toml).unwrap().contains("feeder"));
        assert!(matches!(unapply(Config::Json { path: dir.join("none.json"), key: "mcpServers", opencode: false }).1, Outcome::Already));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_commented_opencode_config_is_updated_in_place() {
        let dir = SetupScratch::new();
        let path = dir.path().join("opencode.json");
        let original = "{\n  // keep this comment\n  \"mcp\": {\n    \"feeder\": { \"type\": \"local\", \"command\": [\"/old/feeder\", \"mcp\"], \"enabled\": true }\n  }\n}\n";
        std::fs::write(&path, original).unwrap();
        let bin = Path::new("/new/feeder");
        let config = Config::Json { path: path.clone(), key: "mcp", opencode: true };
        assert_eq!(status_of(vec![config.clone()], bin), Status::Outdated);
        assert!(!needs_manual(&config));
        let (_, outcome) = apply(config.clone(), bin);
        assert!(matches!(outcome, Outcome::Updated));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("// keep this comment"), "the comment is preserved");
        assert!(text.contains("/new/feeder") && !text.contains("/old/feeder"));
        assert_eq!(configured_command(config), Some(bin.to_path_buf()));
    }

    #[test]
    fn a_jsonc_only_opencode_config_is_updated_in_place() {
        let dir = SetupScratch::new();
        let path = dir.path().join("opencode.jsonc");
        std::fs::write(&path, "{\n  // keep this comment\n  \"mcp\": {}\n}\n").unwrap();
        let config = Config::Json { path: dir.path().join("opencode.json"), key: "mcp", opencode: true };
        assert_eq!(status_of(vec![config.clone()], Path::new("/new/feeder")), Status::Missing);
        assert!(!needs_manual(&config));
        assert!(matches!(apply(config.clone(), Path::new("/new/feeder")).1, Outcome::Added));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("// keep this comment"), "the comment is preserved");
        assert_eq!(status_of(vec![config.clone()], Path::new("/new/feeder")), Status::Connected);
        assert!(matches!(unapply(config.clone()).1, Outcome::Removed));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("// keep this comment") && !text.contains("feeder"));
        assert_eq!(status_of(vec![config], Path::new("/new/feeder")), Status::Missing);
    }

    #[test]
    fn an_unreadable_opencode_config_stays_manual_and_untouched() {
        let dir = SetupScratch::new();
        let path = dir.path().join("opencode.json");
        let original = "{ this is not json or jsonc\n";
        std::fs::write(&path, original).unwrap();
        let config = Config::Json { path: path.clone(), key: "mcp", opencode: true };
        assert!(needs_manual(&config));
        assert_eq!(status_of(vec![config.clone()], Path::new("/new/feeder")), Status::Manual);
        assert!(matches!(apply(config, Path::new("/new/feeder")).1, Outcome::Skipped(_)));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn snippets_quote_paths_for_shell_and_toml() {
        assert_eq!(shell_quote("/plain/bin"), "'/plain/bin'");
        assert_eq!(shell_quote("it's $(rm -rf)"), "'it'\\''s $(rm -rf)'");
        assert_eq!(toml_string("/plain/bin"), "'/plain/bin'");
        assert_eq!(toml_string("a'b"), "\"a'b\"");
        let snippet = snippet(Tool::ClaudeCode, Path::new("/tmp/my feeder/feeder"));
        assert!(snippet.contains("-- '/tmp/my feeder/feeder' mcp"), "{snippet}");
        let codex = codex_block(Path::new("/tmp/it's/feeder"));
        assert!(codex.contains("command = \"/tmp/it's/feeder\""), "{codex}");
    }

    #[test]
    fn codex_toml_gets_one_feeder_table() {
        let dir = std::env::temp_dir().join(format!("feeder-codex-{}", std::process::id()));
        let path = dir.join("config.toml");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            &path,
            "model = \"x\"\n\n[mcp_servers.feeder]\ncommand = \"/old/feeder\"\nargs = [\"mcp\"]\n\n[mcp_servers.other]\nurl = \"y\"\n",
        )
        .unwrap();
        let bin = Path::new("/new/feeder");
        assert!(matches!(apply(Config::CodexToml { path: path.clone() }, bin).1, Outcome::Updated));
        assert!(matches!(apply(Config::CodexToml { path: path.clone() }, bin).1, Outcome::Already));
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches("[mcp_servers.feeder]").count(), 1);
        assert!(text.contains("/new/feeder") && !text.contains("/old/feeder") && text.contains("[mcp_servers.other]"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn an_unreadable_config_is_not_overwritten() {
        let dir = std::env::temp_dir().join(format!("feeder-codex-bad-{}", std::process::id()));
        let path = dir.join("config.toml");
        std::fs::create_dir_all(&dir).unwrap();
        let original = [0xff_u8, 0xfe, 0x00];
        std::fs::write(&path, original).unwrap();
        let (_, outcome) = apply(Config::CodexToml { path: path.clone() }, Path::new("/new/feeder"));
        assert!(matches!(outcome, Outcome::Skipped(_)), "unreadable configs are skipped");
        assert_eq!(std::fs::read(&path).unwrap(), original);
        std::fs::remove_dir_all(dir).ok();
    }
}
