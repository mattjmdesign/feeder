use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::Tool;

const FILE: &str = "tools.json";
pub const TOOL_NICKNAME_CHARS: usize = 48;

pub fn cap_nickname(raw: &str) -> String {
    raw.chars().filter(|c| !c.is_control()).take(TOOL_NICKNAME_CHARS).collect()
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct ToolPrefs {
    pub nicknames: BTreeMap<String, String>,
}

impl ToolPrefs {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn load(dir: &Path) -> Self {
        let path = dir.join(FILE);
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Self::default();
        };
        serde_json::from_str(&text).unwrap_or_else(|_| {
            let _ = std::fs::rename(&path, dir.join(format!("{FILE}.bad")));
            Self::default()
        })
    }

    pub fn save(&self, dir: &Path) -> io::Result<()> {
        let data = serde_json::to_string_pretty(self).expect("tool prefs serialize");
        crate::atomic::replace_private(&dir.join(FILE), data.as_bytes())
    }

    #[must_use]
    pub fn nickname(&self, tool: Tool) -> Option<&str> {
        self.nicknames.get(tool.id()).map(String::as_str).map(str::trim).filter(|s| !s.is_empty())
    }

    #[must_use]
    pub fn display_name(&self, tool: Tool) -> String {
        self.nickname(tool).unwrap_or_else(|| tool.name()).to_string()
    }

    pub fn set_nickname(&mut self, tool: Tool, nickname: &str) {
        let capped = cap_nickname(nickname.trim());
        let trimmed = capped.trim();
        if trimmed.is_empty() {
            self.nicknames.remove(tool.id());
        } else {
            self.nicknames.insert(tool.id().to_string(), trimmed.to_string());
        }
    }

    pub fn clear_nickname(&mut self, tool: Tool) {
        self.nicknames.remove(tool.id());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::SetupScratch;

    #[test]
    fn round_trip_save_load_and_missing_file() {
        let dir = SetupScratch::new();
        assert_eq!(ToolPrefs::load(dir.path()), ToolPrefs::new());
        let mut prefs = ToolPrefs::new();
        prefs.set_nickname(Tool::ClaudeCode, "Work Claude");
        prefs.set_nickname(Tool::Codex, "Personal");
        prefs.save(dir.path()).unwrap();
        let loaded = ToolPrefs::load(dir.path());
        assert_eq!(loaded, prefs);
        assert_eq!(loaded.nickname(Tool::ClaudeCode), Some("Work Claude"));
        assert_eq!(loaded.display_name(Tool::ClaudeCode), "Work Claude");
        assert_eq!(loaded.nickname(Tool::Cursor), None);
        assert_eq!(loaded.display_name(Tool::Cursor), "Cursor");
    }

    #[test]
    fn corrupt_tools_json_is_moved_aside_as_bad() {
        let dir = SetupScratch::new();
        std::fs::write(dir.path().join("tools.json"), "{not json").unwrap();
        assert_eq!(ToolPrefs::load(dir.path()), ToolPrefs::default());
        assert_eq!(std::fs::read_to_string(dir.path().join("tools.json.bad")).unwrap(), "{not json");
    }

    #[test]
    fn nicknames_strip_controls_trim_cap_length_and_clear_when_blank() {
        let mut prefs = ToolPrefs::new();
        let long = format!("  {}  ", "a".repeat(TOOL_NICKNAME_CHARS + 12));
        prefs.set_nickname(Tool::Codex, &format!("  \x07{}\n", long.trim()));
        assert_eq!(prefs.nickname(Tool::Codex).map(|s| s.chars().count()), Some(TOOL_NICKNAME_CHARS));
        assert_eq!(prefs.display_name(Tool::Codex), "a".repeat(TOOL_NICKNAME_CHARS));

        prefs.set_nickname(Tool::Codex, "   \t\n  ");
        assert_eq!(prefs.nickname(Tool::Codex), None);
        assert!(!prefs.nicknames.contains_key(Tool::Codex.id()));
        assert_eq!(prefs.display_name(Tool::Codex), "Codex");

        prefs.set_nickname(Tool::Cursor, "Studio");
        prefs.clear_nickname(Tool::Cursor);
        assert_eq!(prefs.nickname(Tool::Cursor), None);
    }
}
