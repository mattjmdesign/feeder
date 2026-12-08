use std::collections::BTreeSet;

use super::disable::scan_skill_installs;
use super::{SkillRoot, UpdateState, default_skill_roots};
use crate::Result;
use crate::store::Store;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncPreview {
    pub new: Vec<String>,
    pub updates: Vec<String>,
    pub edited: Vec<String>,
}

impl SyncPreview {
    pub fn has_changes(&self) -> bool {
        !self.new.is_empty() || !self.updates.is_empty()
    }
}

impl Store {
    pub fn preview_skill_sync(&self) -> Result<SyncPreview> {
        self.preview_skill_sync_in(&default_skill_roots())
    }

    pub fn preview_skill_sync_in(&self, roots: &[SkillRoot]) -> Result<SyncPreview> {
        let known: BTreeSet<String> = self.skills()?.into_iter().map(|skill| skill.name).collect();
        let disabled = self.disabled_names()?;
        let blocks = self.blocks()?;
        let new = scan_skill_installs(roots)
            .into_iter()
            .filter(|(name, _)| !known.contains(name) && !disabled.contains(name))
            .filter(|(name, installs)| !installs.iter().any(|install| blocks.excludes(name, &install.path, roots)))
            .map(|(name, _)| name)
            .collect();
        let mut preview = SyncPreview { new, ..SyncPreview::default() };
        for check in self.check_skills(None)? {
            match check.state {
                UpdateState::Available => preview.updates.push(check.name),
                UpdateState::Diverged => preview.edited.push(check.name),
                UpdateState::Manual | UpdateState::Current | UpdateState::Missing => {}
            }
        }
        Ok(preview)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::skills::homes;

    fn write_skill(dir: &std::path::Path, name: &str) {
        let skill = dir.join(name);
        fs::create_dir_all(&skill).expect("skill dir");
        fs::write(skill.join("SKILL.md"), format!("---\nname: {name}\ndescription: Test skill.\n---\nBody\n")).expect("skill file");
    }

    #[test]
    fn preview_lists_new_skills_without_importing_them() {
        let dir = std::env::temp_dir().join(format!("feeder-preview-{}-{:08x}", std::process::id(), fastrand::u32(..)));
        let store = Store::open(&dir.join("data")).expect("store");
        let home = dir.join("home");
        let tool_dir = home.join(".claude/skills");
        write_skill(&tool_dir, "fresh");
        let roots = homes::roots(&home, None);

        let preview = store.preview_skill_sync_in(&roots).expect("preview");

        assert_eq!(preview.new, vec!["fresh".to_string()]);
        assert!(preview.has_changes());
        assert!(store.skills().expect("skills").is_empty());
        fs::remove_dir_all(&dir).ok();
    }
}
