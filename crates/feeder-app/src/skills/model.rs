use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use feeder_core::setup::Tool;
use feeder_core::skills::{
    DisabledSkill, SKILL_FILE, Skill, SkillActivitySummary, SkillBlock, SkillEvent, SkillFile, SkillInstall, SkillState, SkillSuggestion,
    ToolActivity, catalog_package, client_name, package_rank, parse_frontmatter, read_file, read_tree, skill_package,
};
use rune::{Latest, TextEdit, Waker};
use rune_kit::TreeModel;

use super::files::FileBrowser;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum StatusFilter {
    #[default]
    All,
    Synced,
    Edited,
    Manual,
}

impl StatusFilter {
    pub const ALL: [Self; 4] = [Self::All, Self::Synced, Self::Edited, Self::Manual];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Synced => "Synced",
            Self::Edited => "Edited",
            Self::Manual => "Manual",
        }
    }

    pub fn matches(self, state: SkillState) -> bool {
        match self {
            Self::All => true,
            Self::Synced => state == SkillState::Synced,
            Self::Edited => state == SkillState::Edited,
            Self::Manual => state == SkillState::Manual,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DomainCategory {
    DesignMotion,
    Engineering,
    WritingDocs,
    ToolingOps,
    Workflow,
    General,
}

impl DomainCategory {
    pub fn id(self) -> &'static str {
        match self {
            Self::DesignMotion => "domain:design-motion",
            Self::Engineering => "domain:engineering",
            Self::WritingDocs => "domain:writing-docs",
            Self::ToolingOps => "domain:tooling-ops",
            Self::Workflow => "domain:workflow",
            Self::General => "domain:general",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::DesignMotion => "Design & Motion",
            Self::Engineering => "Engineering",
            Self::WritingDocs => "Writing & Docs",
            Self::ToolingOps => "Tooling & Ops",
            Self::Workflow => "Workflow",
            Self::General => "General",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollectionKind {
    Suite,
    Domain(DomainCategory),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillCollection {
    pub id: String,
    pub label: String,
    pub kind: CollectionKind,
    pub members: Vec<String>,
}

pub use feeder_core::skills::SkillPackageKind as SkillSourceKind;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillSource {
    pub id: String,
    pub label: String,
    pub kind: SkillSourceKind,
    pub members: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum SkillShelf {
    #[default]
    All,
    Installed,
    Collection(String),
    Source(String),
    Activity,
    Disabled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillReview {
    pub action: ReviewAction,
    pub names: Vec<String>,
    pub package: Option<String>,
    pub repo: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewAction {
    Disable,
    Delete,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SceneReview {
    Skill(ReviewAction),
    Package(String, ReviewAction),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkillNavNode {
    Package { id: String, label: String, kind: SkillSourceKind, count: usize },
    Skill { name: String, label: String, search_blob: String },
}

impl SkillNavNode {
    pub fn label(&self) -> &str {
        match self {
            Self::Package { label, .. } | Self::Skill { label, .. } => label.as_str(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrontmatterPair {
    pub key: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileBody {
    Markdown(String),
    Text { text: String, lang: &'static str },
    Binary { mime_type: String, bytes: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillDetail {
    pub name: String,
    pub active_file: String,
    pub content_hash: String,
    pub files: Vec<SkillFile>,
    pub frontmatter: Vec<FrontmatterPair>,
    pub copy_source: Option<String>,
    pub body: Option<FileBody>,
    pub error: Option<String>,
}

struct SkillLoadDone {
    skill_name: String,
    active_file: String,
    detail: SkillDetail,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManageTarget {
    Skill(String),
    Package(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncCheck {
    Checking,
    Ready(feeder_core::skills::SyncPreview),
    Failed(String),
}

pub struct Skills {
    pub list: Vec<Skill>,
    pub main_w: f32,
    pub tree: TreeModel<SkillNavNode>,
    pub query: TextEdit,
    pub shelf: SkillShelf,
    pub browse_installed: bool,
    pub status_filter: StatusFilter,
    pub open: Option<String>,
    pub active_file: String,
    pub detail: Option<SkillDetail>,
    pub loading_file: Option<String>,
    pub(super) file_browser: FileBrowser,
    pub syncing: bool,
    pub sync_check: Option<SyncCheck>,
    pub copy_seq: u64,
    pub collections: Vec<SkillCollection>,
    pub skill_collection: HashMap<String, usize>,
    pub sources: Vec<SkillSource>,
    pub skill_source: HashMap<String, String>,
    pub root_override: Option<PathBuf>,
    pub activity: Vec<SkillEvent>,
    pub activity_summary: SkillActivitySummary,
    pub activity_hidden: Vec<String>,
    pub show_other_clients: bool,
    pub scene_activity: bool,
    pub manage_menu: Option<ManageTarget>,
    pub installs: BTreeMap<String, Vec<SkillInstall>>,
    pub disabled: Vec<DisabledSkill>,
    pub blocks: Vec<SkillBlock>,
    pub review: Option<SkillReview>,
    pub confirm_delete: Option<String>,
    pub confirm_clear: bool,
    pub suggestion: Option<SkillSuggestion>,
    pub suggestion_skipped: HashSet<String>,
    scene_candidates: Vec<String>,
    scene_review: Option<SceneReview>,
    in_flight: Option<(String, String, String)>,
    detail_load: Latest<SkillLoadDone>,
    load_waker_set: bool,
    #[cfg(test)]
    rebuilds: usize,
}

const OTHER_TOOL_LABELS: &[&str] = &["Amp", "Claude", "Copilot", "Gemini", "OpenBot", "Shared agents", "Windsurf", "Zed"];

pub fn is_other_client(tool: &ToolActivity) -> bool {
    !is_known_tool_label(&tool.name)
}

fn is_known_tool_label(name: &str) -> bool {
    Tool::ALL.iter().any(|tool| tool.name().eq_ignore_ascii_case(name))
        || OTHER_TOOL_LABELS.iter().any(|label| label.eq_ignore_ascii_case(name))
}

impl Default for Skills {
    fn default() -> Self {
        Self {
            list: Vec::new(),
            main_w: 840.0,
            tree: TreeModel::new(),
            query: TextEdit::new(""),
            shelf: SkillShelf::All,
            browse_installed: false,
            status_filter: StatusFilter::All,
            open: None,
            active_file: SKILL_FILE.to_string(),
            detail: None,
            loading_file: None,
            file_browser: FileBrowser::default(),
            syncing: false,
            sync_check: None,
            copy_seq: 1,
            collections: Vec::new(),
            skill_collection: HashMap::new(),
            sources: Vec::new(),
            skill_source: HashMap::new(),
            root_override: None,
            activity: Vec::new(),
            activity_summary: SkillActivitySummary::default(),
            activity_hidden: Vec::new(),
            show_other_clients: false,
            scene_activity: false,
            manage_menu: None,
            installs: BTreeMap::new(),
            disabled: Vec::new(),
            blocks: Vec::new(),
            review: None,
            confirm_delete: None,
            confirm_clear: false,
            suggestion: None,
            suggestion_skipped: HashSet::new(),
            scene_candidates: Vec::new(),
            scene_review: None,
            in_flight: None,
            detail_load: Latest::default(),
            load_waker_set: false,
            #[cfg(test)]
            rebuilds: 0,
        }
    }
}

impl Skills {
    pub fn is_typing(&self) -> bool {
        self.query.focused || self.file_browser.open && self.file_browser.query.focused
    }

    pub fn close_file_browser(&mut self) {
        self.file_browser.close();
    }

    pub fn skill(&self, name: &str) -> Option<&Skill> {
        self.list.iter().find(|s| s.name == name)
    }

    pub fn collection_for(&self, name: &str) -> Option<&SkillCollection> {
        self.skill_collection.get(name).and_then(|&idx| self.collections.get(idx))
    }

    pub fn collection_by_id(&self, id: &str) -> Option<&SkillCollection> {
        self.collections.iter().find(|c| c.id == id)
    }

    pub fn source_for(&self, name: &str) -> Option<&SkillSource> {
        let id = self.skill_source.get(name)?;
        self.sources.iter().find(|s| s.id == *id)
    }

    pub fn source_by_id(&self, id: &str) -> Option<&SkillSource> {
        self.sources.iter().find(|s| s.id == id)
    }

    pub fn skill_root(&self) -> PathBuf {
        self.root_override.clone().unwrap_or_else(|| feeder_core::data_dir().join("skills"))
    }

    pub fn set_suggestion(&mut self, suggestion: Option<SkillSuggestion>) {
        if suggestion.as_ref().map(|s| s.id) != self.suggestion.as_ref().map(|s| s.id) {
            self.suggestion_skipped.clear();
        }
        self.suggestion = suggestion;
    }

    pub fn toggle_suggested(&mut self, name: &str) {
        if !self.suggestion_skipped.remove(name) {
            self.suggestion_skipped.insert(name.to_string());
        }
    }

    pub fn suggested_names(&self) -> Vec<String> {
        self.suggestion.as_ref().map_or_default(|suggestion| {
            suggestion
                .skills
                .iter()
                .filter(|skill| !self.suggestion_skipped.contains(&skill.name) && self.skill(&skill.name).is_some())
                .map(|skill| skill.name.clone())
                .collect()
        })
    }

    pub fn installs_for(&self, name: &str) -> &[SkillInstall] {
        self.installs.get(name).map_or(&[], Vec::as_slice)
    }

    pub fn review_skill(&mut self, name: &str, action: ReviewAction) {
        self.review = Some(SkillReview { action, names: vec![name.to_string()], package: None, repo: None });
    }

    pub fn review_package(&mut self, id: &str, action: ReviewAction) {
        let Some(source) = self.source_by_id(id) else { return };
        let names: Vec<String> = source.members.iter().filter(|name| self.skill(name).is_some()).cloned().collect();
        if names.is_empty() {
            return;
        }
        let repo = id.strip_prefix("repo:").map(str::to_string);
        self.review = Some(SkillReview { action, names, package: Some(source.label.clone()), repo });
    }

    pub fn reviewing_skill(&self, name: &str) -> bool {
        self.review.as_ref().is_some_and(|review| review.package.is_none() && review.names.iter().any(|n| n == name))
    }

    pub fn set_activity(&mut self, events: Vec<SkillEvent>) {
        if events == self.activity {
            return;
        }
        self.activity = events;
        self.summarize_activity();
    }

    pub fn toggle_other_clients(&mut self) {
        self.show_other_clients = !self.show_other_clients;
        self.summarize_activity();
    }

    pub fn activity_shown(&self, event: &SkillEvent) -> bool {
        let tool = self.activity_summary.tool_for(client_name(event));
        self.show_other_clients || !self.activity_hidden.iter().any(|hidden| hidden == tool)
    }

    fn summarize_activity(&mut self) {
        let all = SkillActivitySummary::from_events(&self.activity);
        let hidden: Vec<&ToolActivity> = all.tools.iter().filter(|tool| is_other_client(tool)).collect();
        self.activity_hidden = hidden.iter().map(|tool| tool.name.clone()).collect();
        if self.show_other_clients || hidden.is_empty() {
            self.activity_summary = all;
            return;
        }
        let hidden_clients: HashSet<&str> = hidden.iter().flat_map(|tool| tool.clients.iter().map(String::as_str)).collect();
        let kept: Vec<SkillEvent> = self.activity.iter().filter(|event| !hidden_clients.contains(client_name(event))).cloned().collect();
        let mut summary = SkillActivitySummary::from_events(&kept);
        summary.tools.extend(all.tools.into_iter().filter(is_other_client));
        self.activity_summary = summary;
    }

    pub fn set_skills(&mut self, mut list: Vec<Skill>, wake: Option<&Waker>) {
        list.sort_by(|a, b| a.name.cmp(&b.name));
        if list != self.list {
            self.list = list;
            self.rebuild_derived();
            self.resolve_scene_candidates();
            self.resolve_scene_review();
            self.sync_tree();
        }
        if let Some(name) = self.open.clone() {
            let need_reload = match &self.detail {
                Some(d) if d.name == name && d.active_file == self.active_file => {
                    let current_hash = self.skill(&name).map_or("", |s| s.content_hash.as_str());
                    d.content_hash != current_hash && !current_hash.is_empty()
                }
                _ => true,
            };
            if need_reload {
                if rune::tooling::headless_run().is_some() {
                    self.load_detail_sync();
                } else {
                    self.request_detail(wake);
                }
            }
        }
    }

    fn resolve_scene_candidates(&mut self) {
        if self.scene_candidates.is_empty() || self.list.is_empty() {
            return;
        }
        let chosen =
            self.scene_candidates.iter().find(|c| self.skill(c).is_some()).cloned().or_else(|| self.list.first().map(|s| s.name.clone()));
        self.scene_candidates.clear();
        if let Some(name) = chosen {
            self.open = Some(name.clone());
            if let Some(SceneReview::Skill(action)) = self.scene_review {
                self.scene_review = None;
                self.review_skill(&name, action);
            }
            if self.active_file != SKILL_FILE {
                let root = self.skill_root();
                let detail = read_skill_detail(&root, &name, &self.active_file, "");
                if detail.error.is_some() {
                    self.active_file = SKILL_FILE.to_string();
                }
            }
        }
    }

    pub fn set_scene_review(&mut self, review: SceneReview) {
        if let SceneReview::Package(id, _) = &review {
            self.shelf = SkillShelf::Source(id.clone());
        }
        self.scene_review = Some(review);
    }

    fn resolve_scene_review(&mut self) {
        if let Some(SceneReview::Package(id, action)) = self.scene_review.clone()
            && self.source_by_id(&id).is_some()
        {
            self.scene_review = None;
            self.review_package(&id, action);
        }
    }

    pub fn select_scene_skill(&mut self, preferred: &[&str], file: Option<&str>) {
        self.open = preferred.first().map(|s| (*s).to_string());
        self.active_file = file.unwrap_or(SKILL_FILE).to_string();
        self.scene_candidates = preferred.iter().map(|s| (*s).to_string()).collect();
        self.detail = None;
        if !self.list.is_empty() {
            self.resolve_scene_candidates();
            self.load_detail_sync();
            self.sync_tree_selection();
        }
    }

    fn rebuild_derived(&mut self) {
        #[cfg(test)]
        {
            self.rebuilds += 1;
        }
        let collections = classify_skills(&self.list);
        let mut skill_collection = HashMap::new();
        for (idx, col) in collections.iter().enumerate() {
            for member in &col.members {
                skill_collection.insert(member.clone(), idx);
            }
        }
        let (sources, skill_source) = group_sources(&self.list, self.browse_installed);
        self.collections = collections;
        self.skill_collection = skill_collection;
        self.sources = sources;
        self.skill_source = skill_source;
    }

    pub fn sync_tree(&mut self) {
        let mut was_expanded = HashMap::new();
        for src in &self.sources {
            let folder_id = package_node_id(&src.id);
            if self.tree.contains(&folder_id) {
                was_expanded.insert(folder_id.clone(), self.tree.is_expanded(&folder_id));
            }
        }
        self.tree.clear();
        for src in &self.sources {
            let folder_id = package_node_id(&src.id);
            self.tree.insert(
                None,
                &folder_id,
                SkillNavNode::Package { id: src.id.clone(), label: src.label.clone(), kind: src.kind, count: src.members.len() },
            );
            for member in &src.members {
                let Some(skill) = self.skill(member) else { continue };
                let collection_label = self.collection_for(member).map_or("", |c| c.label.as_str());
                let search_blob = format!("{} {} {} {}", skill.name, skill.description, src.label, collection_label).to_lowercase();
                self.tree.insert(
                    Some(&folder_id),
                    format!("skill:{}", skill.name),
                    SkillNavNode::Skill { name: skill.name.clone(), label: skill.name.clone(), search_blob },
                );
            }
            let open = was_expanded.get(&folder_id).copied().unwrap_or(self.sources.len() <= 2);
            self.tree.set_expanded(&folder_id, open);
        }
        self.apply_tree_filter();
        self.sync_tree_selection();
    }

    pub fn apply_tree_filter(&mut self) {
        let words: Vec<String> = self.query.text.split_whitespace().map(str::to_lowercase).collect();
        if words.is_empty() {
            self.tree.clear_filter();
        } else {
            self.tree.filter(|node| match node {
                SkillNavNode::Package { .. } => false,
                SkillNavNode::Skill { search_blob, .. } => words.iter().all(|w| search_blob.contains(w.as_str())),
            });
        }
    }

    pub fn sync_tree_selection(&mut self) {
        if let Some(name) = &self.open {
            let id = format!("skill:{name}");
            self.tree.expand_to(&id);
            self.tree.select(&id);
        } else if let SkillShelf::Source(id) = &self.shelf {
            self.tree.select(&package_node_id(id));
        } else {
            self.tree.clear_selection();
        }
    }

    pub fn set_shelf(&mut self, shelf: SkillShelf) {
        self.file_browser.close();
        self.manage_menu = None;
        let browse_installed = match shelf {
            SkillShelf::All => false,
            SkillShelf::Installed => true,
            _ => self.browse_installed,
        };
        self.shelf = shelf;
        self.sync_check = None;
        self.review = None;
        self.confirm_delete = None;
        self.confirm_clear = false;
        self.open = None;
        self.active_file = SKILL_FILE.to_string();
        self.loading_file = None;
        if self.browse_installed == browse_installed {
            self.sync_tree_selection();
        } else {
            self.browse_installed = browse_installed;
            self.rebuild_derived();
            self.sync_tree();
        }
        if !self.available_statuses().contains(&self.status_filter) {
            self.status_filter = StatusFilter::All;
        }
    }

    pub fn reset_to_all(&mut self) {
        self.manage_menu = None;
        self.set_shelf(SkillShelf::All);
        self.status_filter = StatusFilter::All;
        self.open = None;
        self.active_file = SKILL_FILE.to_string();
        self.detail = None;
        self.loading_file = None;
        self.in_flight = None;
        self.sync_tree_selection();
    }

    pub fn open_skill(&mut self, name: &str, wake: Option<&Waker>) {
        self.file_browser.close();
        if self.open.as_deref() == Some(name)
            && self.active_file == SKILL_FILE
            && self.detail.as_ref().is_some_and(|d| d.name == name && d.active_file == SKILL_FILE)
        {
            return;
        }
        self.open = Some(name.to_string());
        self.review = None;
        self.active_file = SKILL_FILE.to_string();
        self.copy_seq = self.copy_seq.wrapping_add(1);
        if !self.detail.as_ref().is_some_and(|d| d.name == name) {
            self.detail = None;
        }
        self.sync_tree_selection();
        self.request_detail(wake);
    }

    pub fn open_file(&mut self, rel: &str, wake: Option<&Waker>) {
        self.file_browser.close();
        self.manage_menu = None;
        if self.open.is_none() || self.active_file == rel && self.detail.as_ref().is_some_and(|d| d.active_file == rel) {
            return;
        }
        self.active_file = rel.to_string();
        self.copy_seq = self.copy_seq.wrapping_add(1);
        self.request_detail(wake);
    }

    pub fn load_detail_sync(&mut self) {
        let Some(name) = self.open.clone() else { return };
        let hash = self.skill(&name).map_or("", |s| s.content_hash.as_str());
        let result = read_skill_detail(&self.skill_root(), &name, &self.active_file, hash);
        self.detail_load.cancel();
        self.detail = Some(result);
        self.loading_file = None;
        self.in_flight = None;
    }

    pub fn request_detail(&mut self, wake: Option<&Waker>) {
        let Some(name) = self.open.clone() else { return };
        let file = self.active_file.clone();
        let hash = self.skill(&name).map_or_else(String::new, |s| s.content_hash.clone());
        if let Some(d) = &self.detail
            && d.name == name
            && d.active_file == file
            && (d.content_hash == hash || hash.is_empty())
        {
            self.loading_file = None;
            return;
        }
        if self.in_flight.as_ref().is_some_and(|(n, f, h)| *n == name && *f == file && *h == hash) {
            return;
        }
        self.attach_load_waker(wake);
        if wake.is_none() || !self.load_waker_set {
            self.load_detail_sync();
            return;
        }
        let root = self.skill_root();
        self.in_flight = Some((name.clone(), file.clone(), hash.clone()));
        self.loading_file = Some(file.clone());
        self.detail_load.request((root, name, file, hash), |(root, skill_name, active_file, hash)| SkillLoadDone {
            detail: read_skill_detail(&root, &skill_name, &active_file, &hash),
            skill_name,
            active_file,
        });
    }

    fn attach_load_waker(&mut self, wake: Option<&Waker>) {
        if self.load_waker_set {
            return;
        }
        let Some(wake) = wake else { return };
        self.detail_load.set_waker(wake.clone());
        self.load_waker_set = true;
    }

    pub fn poll(&mut self) -> bool {
        let Some(done) = self.detail_load.take() else { return false };
        if self.open.as_deref() != Some(done.skill_name.as_str()) || self.active_file != done.active_file {
            return false;
        }
        self.loading_file = None;
        self.in_flight = None;
        self.detail = Some(done.detail);
        true
    }

    pub fn close(&mut self) {
        self.file_browser.close();
        self.manage_menu = None;
        self.open = None;
        self.active_file = SKILL_FILE.to_string();
        self.loading_file = None;
        self.in_flight = None;
        self.sync_tree_selection();
    }

    pub fn escape(&mut self, wake: Option<&Waker>) -> bool {
        if self.file_browser.close() {
            return true;
        }
        if self.review.is_some() || self.confirm_delete.is_some() || self.confirm_clear {
            self.review = None;
            self.confirm_delete = None;
            self.confirm_clear = false;
            return true;
        }
        if self.open.is_some() && self.active_file != SKILL_FILE {
            self.open_file(SKILL_FILE, wake);
            return true;
        }
        if self.open.is_some() {
            self.close();
            return true;
        }
        if self.status_filter != StatusFilter::All {
            self.status_filter = StatusFilter::All;
            return true;
        }
        if !self.query.text.is_empty() {
            self.query = TextEdit::new("");
            self.apply_tree_filter();
            return true;
        }
        if self.shelf != SkillShelf::All {
            self.set_shelf(SkillShelf::All);
            return true;
        }
        false
    }

    pub fn shelf_skills(&self) -> Vec<&Skill> {
        self.list
            .iter()
            .filter(|skill| self.browse_installed || skill.is_shared())
            .filter(|skill| match &self.shelf {
                SkillShelf::All | SkillShelf::Installed => true,
                SkillShelf::Collection(col_id) => self.collection_for(&skill.name).is_some_and(|c| c.id == *col_id),
                SkillShelf::Source(src_id) => self.skill_source.get(&skill.name).is_some_and(|id| id == src_id),
                SkillShelf::Activity | SkillShelf::Disabled => false,
            })
            .collect()
    }

    pub fn available_statuses(&self) -> Vec<StatusFilter> {
        let mut has_synced = false;
        let mut has_edited = false;
        let mut has_manual = false;
        for s in self.shelf_skills() {
            match s.state() {
                SkillState::Synced => has_synced = true,
                SkillState::Edited => has_edited = true,
                SkillState::Manual => has_manual = true,
            }
        }
        let mut out = vec![StatusFilter::All];
        if has_synced {
            out.push(StatusFilter::Synced);
        }
        if has_edited {
            out.push(StatusFilter::Edited);
        }
        if has_manual {
            out.push(StatusFilter::Manual);
        }
        out
    }

    pub fn filtered_skills(&self) -> Vec<&Skill> {
        let words: Vec<String> = self.query.text.split_whitespace().map(str::to_lowercase).collect();
        let mut matched: Vec<(usize, &Skill)> = self
            .shelf_skills()
            .into_iter()
            .filter(|s| self.status_filter.matches(s.state()))
            .filter_map(|s| {
                if words.is_empty() {
                    return Some((0, s));
                }
                let col_label = self.collection_for(&s.name).map_or("", |c| c.label.as_str());
                let src_label = self.source_for(&s.name).map_or("", |src| src.label.as_str());
                score_skill(s, col_label, src_label, &words).map(|sc| (sc, s))
            })
            .collect();
        if !words.is_empty() {
            matched.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
        }
        matched.into_iter().map(|(_, s)| s).collect()
    }

    pub fn related_skills(&self, name: &str, limit: usize) -> Vec<&Skill> {
        let Some(col) = self.collection_for(name) else {
            return Vec::new();
        };
        col.members.iter().filter(|m| m.as_str() != name).filter_map(|m| self.skill(m)).take(limit).collect()
    }
}

fn score_skill(s: &Skill, collection_label: &str, source_label: &str, words: &[String]) -> Option<usize> {
    let name = s.name.to_lowercase();
    let desc = s.description.to_lowercase();
    let col = collection_label.to_lowercase();
    let src = source_label.to_lowercase();
    words.iter().try_fold(0, |acc, w| {
        let hit = if name.contains(w.as_str()) {
            6
        } else if col.contains(w.as_str()) || src.contains(w.as_str()) {
            4
        } else if desc.contains(w.as_str()) {
            2
        } else {
            return None;
        };
        Some(acc + hit)
    })
}

pub fn read_skill_detail(root: &Path, name: &str, active_file: &str, content_hash: &str) -> SkillDetail {
    if !is_safe_skill_name(name) {
        return SkillDetail {
            name: name.to_string(),
            active_file: active_file.to_string(),
            content_hash: content_hash.to_string(),
            files: Vec::new(),
            frontmatter: Vec::new(),
            copy_source: None,
            body: None,
            error: Some("Skill name cannot leave the skills library.".to_string()),
        };
    }
    let dir = root.join(name);
    let files = read_tree(&dir).map_or_default(|tree| tree.files);
    let mut frontmatter = Vec::new();
    let mut copy_source = None;
    if let Ok(skill_md) = read_file(&dir, SKILL_FILE)
        && let Ok(text) = String::from_utf8(skill_md.bytes)
    {
        copy_source = Some(text.clone());
        if let Ok(fm) = parse_frontmatter(&text) {
            frontmatter = extract_extra_frontmatter(&fm);
            if active_file == SKILL_FILE {
                return SkillDetail {
                    name: name.to_string(),
                    active_file: active_file.to_string(),
                    content_hash: content_hash.to_string(),
                    files,
                    frontmatter,
                    copy_source,
                    body: Some(FileBody::Markdown(fm.body)),
                    error: None,
                };
            }
        }
    }

    match read_file(&dir, active_file) {
        Ok(content) => {
            let is_md = active_file.to_ascii_lowercase().ends_with(".md");
            let len = content.bytes.len() as u64;
            let mime = content.mime_type;
            let body = if !content.bytes.contains(&0)
                && let Ok(text) = String::from_utf8(content.bytes)
            {
                copy_source = Some(text.clone());
                if is_md {
                    if active_file == SKILL_FILE
                        && let Ok(fm) = parse_frontmatter(&text)
                    {
                        FileBody::Markdown(fm.body)
                    } else {
                        FileBody::Markdown(text)
                    }
                } else {
                    FileBody::Text { text, lang: code_fence_lang(active_file) }
                }
            } else {
                FileBody::Binary { mime_type: mime, bytes: len }
            };
            SkillDetail {
                name: name.to_string(),
                active_file: active_file.to_string(),
                content_hash: content_hash.to_string(),
                files,
                frontmatter,
                copy_source,
                body: Some(body),
                error: None,
            }
        }
        Err(e) => SkillDetail {
            name: name.to_string(),
            active_file: active_file.to_string(),
            content_hash: content_hash.to_string(),
            files,
            frontmatter,
            copy_source,
            body: None,
            error: Some(format!("Couldn't open {active_file}: {e}")),
        },
    }
}

fn is_safe_skill_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains('/') && !name.contains('\\') && !name.contains('\0')
}

fn extract_extra_frontmatter(fm: &feeder_core::skills::Frontmatter) -> Vec<FrontmatterPair> {
    let mut pairs = Vec::new();
    for (key, value) in &fm.fields {
        if key == "name" || key == "description" {
            continue;
        }
        let formatted = if let Some(s) = value.as_str() {
            s.trim().to_string()
        } else if let Some(b) = value.as_bool() {
            b.to_string()
        } else if value.is_number() {
            value.to_string()
        } else if let Some(arr) = value.as_array() {
            arr.iter()
                .filter_map(|item| item.as_str().map(str::trim).map(str::to_string).or_else(|| (!item.is_null()).then(|| item.to_string())))
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(", ")
        } else if !value.is_null() {
            value.to_string()
        } else {
            String::new()
        };
        if !formatted.is_empty() {
            pairs.push(FrontmatterPair { key: key.clone(), value: formatted });
        }
    }
    pairs
}

const SUITE_MIN_MEMBERS: usize = 3;

const GENERIC_SUITE_PREFIXES: &[&str] = &[
    "add", "build", "check", "create", "develop", "find", "get", "improve", "install", "maintain", "make", "run", "setup", "test",
    "update", "use", "write",
];

pub fn classify_skills(skills: &[Skill]) -> Vec<SkillCollection> {
    let mut assigned = HashSet::new();
    let mut suites = collect_two_token_suites(skills, &mut assigned);
    suites.extend(collect_one_token_suites(skills, &mut assigned));
    suites.sort_by(|a, b| b.members.len().cmp(&a.members.len()).then_with(|| a.label.cmp(&b.label)));

    let mut by_domain: HashMap<DomainCategory, Vec<String>> = HashMap::new();
    for skill in skills {
        if assigned.contains(&skill.name) {
            continue;
        }
        let domain = classify_domain(skill);
        by_domain.entry(domain).or_default().push(skill.name.clone());
    }

    let domain_order = [
        DomainCategory::DesignMotion,
        DomainCategory::Engineering,
        DomainCategory::WritingDocs,
        DomainCategory::ToolingOps,
        DomainCategory::Workflow,
        DomainCategory::General,
    ];
    for domain in domain_order {
        if let Some(mut members) = by_domain.remove(&domain) {
            members.sort();
            suites.push(SkillCollection {
                id: domain.id().to_string(),
                label: domain.label().to_string(),
                kind: CollectionKind::Domain(domain),
                members,
            });
        }
    }
    suites
}

fn collect_two_token_suites(skills: &[Skill], assigned: &mut HashSet<String>) -> Vec<SkillCollection> {
    let mut groups: HashMap<(String, String), Vec<String>> = HashMap::new();
    for skill in skills {
        if assigned.contains(&skill.name) {
            continue;
        }
        let tokens: Vec<&str> = skill.name.split('-').filter(|t| !t.is_empty()).collect();
        if tokens.len() < 2 {
            continue;
        }
        let first = tokens[0].to_ascii_lowercase();
        let second = tokens[1].to_ascii_lowercase();
        if first == second || GENERIC_SUITE_PREFIXES.contains(&first.as_str()) {
            continue;
        }
        groups.entry((first, second)).or_default().push(skill.name.clone());
    }
    let mut suites = Vec::new();
    for ((first, second), mut members) in groups {
        if members.len() < SUITE_MIN_MEMBERS {
            continue;
        }
        members.sort();
        for name in &members {
            assigned.insert(name.clone());
        }
        suites.push(SkillCollection {
            id: format!("suite:{first}-{second}"),
            label: format!("{} {}", title_token(&first), title_token(&second)),
            kind: CollectionKind::Suite,
            members,
        });
    }
    suites
}

fn collect_one_token_suites(skills: &[Skill], assigned: &mut HashSet<String>) -> Vec<SkillCollection> {
    let mut groups: HashMap<String, Vec<String>> = HashMap::new();
    for skill in skills {
        if assigned.contains(&skill.name) {
            continue;
        }
        let tokens: Vec<&str> = skill.name.split('-').filter(|t| !t.is_empty()).collect();
        let Some(&head) = tokens.first() else { continue };
        let head = head.to_ascii_lowercase();
        if head.len() < 3 || GENERIC_SUITE_PREFIXES.contains(&head.as_str()) {
            continue;
        }
        if tokens.len() >= 2 || skills.iter().any(|other| other.name.starts_with(&format!("{head}-"))) {
            groups.entry(head).or_default().push(skill.name.clone());
        }
    }
    let mut suites = Vec::new();
    for (head, mut members) in groups {
        if members.len() < SUITE_MIN_MEMBERS {
            continue;
        }
        members.sort();
        for name in &members {
            assigned.insert(name.clone());
        }
        suites.push(SkillCollection { id: format!("suite:{head}"), label: title_token(&head), kind: CollectionKind::Suite, members });
    }
    suites
}

fn title_token(raw: &str) -> String {
    match raw {
        "ui" => "UI".to_string(),
        "ux" => "UX".to_string(),
        "ai" => "AI".to_string(),
        "mcp" => "MCP".to_string(),
        "cli" => "CLI".to_string(),
        "sdk" => "SDK".to_string(),
        _ => {
            let mut chars = raw.chars();
            let Some(first) = chars.next() else { return String::new() };
            let mut out = first.to_uppercase().collect::<String>();
            out.push_str(chars.as_str());
            out
        }
    }
}

pub fn classify_domain(skill: &Skill) -> DomainCategory {
    let name_tokens = split_tokens(&skill.name);
    let desc_tokens = split_tokens(&skill.description);
    let design = [
        "emil",
        "design",
        "apple",
        "animate",
        "animation",
        "motion",
        "ui",
        "ux",
        "css",
        "layout",
        "typography",
        "color",
        "figma",
        "interface",
        "tactile",
        "steel",
        "impeccable",
        "shadcn",
        "coss",
        "frontend",
        "component",
        "accessibility",
        "wcag",
        "craft",
        "polish",
        "interaction",
    ];
    let engineering = [
        "rust",
        "swift",
        "typescript",
        "react",
        "next",
        "code",
        "architect",
        "debug",
        "diagnos",
        "tdd",
        "test",
        "review",
        "interrogate",
        "blast",
        "domain",
        "security",
        "audit",
        "threat",
        "refactor",
        "api",
        "sdk",
        "database",
        "sql",
        "performance",
        "lint",
        "slop",
        "verification",
        "verify",
    ];
    let writing = [
        "writing", "unslop", "copy", "doc", "docs", "readme", "rfc", "bro", "teach", "how", "why", "pdf", "comments", "glossary", "adr",
        "markdown",
    ];
    let tooling = [
        "deploy",
        "cloudflare",
        "vercel",
        "ci",
        "sentry",
        "browser",
        "playwright",
        "screenshot",
        "imagegen",
        "herdr",
        "git",
        "mcp",
        "cli",
        "docker",
        "release",
        "webhook",
        "tailscale",
        "feeder",
    ];
    let workflow = [
        "brainstorm",
        "grill",
        "plan",
        "swarm",
        "arena",
        "prototype",
        "recall",
        "reflect",
        "figure",
        "automate",
        "workflow",
        "pstack",
        "poteto",
        "mode",
    ];

    let candidates: [(DomainCategory, &[&str]); 5] = [
        (DomainCategory::DesignMotion, &design),
        (DomainCategory::ToolingOps, &tooling),
        (DomainCategory::WritingDocs, &writing),
        (DomainCategory::Engineering, &engineering),
        (DomainCategory::Workflow, &workflow),
    ];
    let mut best = (0usize, DomainCategory::General);
    for (cat, kws) in candidates {
        let sc = domain_score(&name_tokens, &desc_tokens, kws);
        if sc > best.0 {
            best = (sc, cat);
        }
    }
    best.1
}

fn split_tokens(src: &str) -> Vec<String> {
    src.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_ascii_lowercase).collect()
}

fn token_matches(tokens: &[String], kw: &str) -> usize {
    tokens.iter().filter(|t| if kw.len() <= 3 { t.as_str() == kw } else { t.as_str() == kw || t.starts_with(kw) }).count()
}

fn domain_score(name_tokens: &[String], desc_tokens: &[String], keywords: &[&str]) -> usize {
    keywords.iter().map(|kw| token_matches(name_tokens, kw) * 4 + token_matches(desc_tokens, kw)).sum()
}

pub fn package_node_id(source_id: &str) -> String {
    format!("pkg:{source_id}")
}

pub fn group_sources(skills: &[Skill], installed: bool) -> (Vec<SkillSource>, HashMap<String, String>) {
    let mut by_id: HashMap<String, SkillSource> = HashMap::new();
    let mut skill_source = HashMap::new();
    for skill in skills.iter().filter(|skill| installed || skill.is_shared()) {
        let (id, label, kind) = if installed {
            detect_source(skill)
        } else {
            let group = catalog_package(skill);
            (group.id, group.label, group.kind)
        };
        skill_source.insert(skill.name.clone(), id.clone());
        by_id.entry(id.clone()).or_insert_with(|| SkillSource { id, label, kind, members: Vec::new() }).members.push(skill.name.clone());
    }
    let mut sources: Vec<SkillSource> = by_id.into_values().collect();
    for source in &mut sources {
        source.members.sort();
    }
    sources.sort_by(|a, b| {
        package_rank(a.kind)
            .cmp(&package_rank(b.kind))
            .then_with(|| b.members.len().cmp(&a.members.len()))
            .then_with(|| a.label.cmp(&b.label))
    });
    (sources, skill_source)
}

pub fn detect_source(skill: &Skill) -> (String, String, SkillSourceKind) {
    let package = skill_package(skill);
    (package.id, package.label, package.kind)
}

pub fn format_files_count(n: usize) -> String {
    if n == 1 { "1 file".to_string() } else { format!("{n} files") }
}

pub fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

pub fn longest_backtick_run(text: &str) -> usize {
    let mut max_run = 0;
    let mut cur = 0;
    for ch in text.chars() {
        if ch == '`' {
            cur += 1;
            max_run = max_run.max(cur);
        } else {
            cur = 0;
        }
    }
    max_run
}

pub fn code_fence_lang(path: &str) -> &'static str {
    let ext = Path::new(path).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "rs" => "rust",
        "py" => "python",
        "sh" | "zsh" | "bash" => "sh",
        "ts" | "mts" => "ts",
        "tsx" => "tsx",
        "js" | "mjs" => "js",
        "jsx" => "jsx",
        "json" => "json",
        "toml" => "toml",
        "yml" | "yaml" => "yaml",
        "css" => "css",
        "html" => "html",
        "sql" => "sql",
        "swift" => "swift",
        "go" => "go",
        _ => "text",
    }
}

pub fn relative_skill_target(url: &str, files: &[SkillFile]) -> Option<String> {
    if url.starts_with("http://") || url.starts_with("https://") || url.starts_with("feeder://") || url.starts_with('#') {
        return None;
    }
    let clean = url.split('#').next().unwrap_or(url).trim_start_matches("./");
    files.iter().find(|f| f.path == clean).map(|f| f.path.clone())
}

pub fn is_safe_external_url(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use feeder_core::skills::SkillEventKind;

    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("feeder-skills-{label}-{}-{id}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn collection(id: &str, label: &str, members: &[&str]) -> SkillCollection {
        SkillCollection {
            id: id.to_string(),
            label: label.to_string(),
            kind: CollectionKind::Suite,
            members: members.iter().map(|name| (*name).to_string()).collect(),
        }
    }

    fn source(id: &str, label: &str, members: &[&str]) -> SkillSource {
        SkillSource {
            id: id.to_string(),
            label: label.to_string(),
            kind: SkillSourceKind::Tool,
            members: members.iter().map(|name| (*name).to_string()).collect(),
        }
    }

    fn names<'a>(skills: &[&'a Skill]) -> Vec<&'a str> {
        skills.iter().map(|skill| skill.name.as_str()).collect()
    }

    fn sample_skill(name: &str, desc: &str, source: Option<&str>, repo: Option<&str>) -> Skill {
        Skill {
            id: 1,
            name: name.to_string(),
            description: desc.to_string(),
            source: source.map(PathBuf::from),
            source_repo: repo.map(str::to_string),
            source_hash: source.map(|_| "abc".to_string()),
            content_hash: "abc".to_string(),
            files: 2,
            bytes: 1200,
            created_at: 1000,
            updated_at: 2000,
            synced_at: source.map(|_| 2000),
            shared_override: None,
            on_request: false,
        }
    }

    #[test]
    fn classification_prefers_dynamic_suites_then_domains_without_verb_false_positives() {
        let skills = vec![
            sample_skill("design-engineering-page-layout", "Page shell layout.", None, None),
            sample_skill("design-engineering-user-flow", "Task flow design.", None, None),
            sample_skill("design-engineering-state-coverage", "Empty and error states.", None, None),
            sample_skill("better-ui", "Surface polish.", None, None),
            sample_skill("better-colors", "Color palettes.", None, None),
            sample_skill("better-typography", "Type rendering.", None, None),
            sample_skill("emil-design-eng", "Fluid motion and interface craft.", None, None),
            sample_skill("apple-design", "Native macOS craft.", None, None),
            sample_skill("create-verification-skill", "Generate test script.", None, None),
            sample_skill("create-widget-helper", "Generate helper.", None, None),
            sample_skill("create-db-seed", "Database seed helper for building sql fixtures.", None, None),
            sample_skill("cloudflare-deploy", "Deploy workers and pages.", None, None),
            sample_skill("unslop", "Tighten writing and remove AI tells.", None, None),
            sample_skill("grilling", "Stress-test a plan.", None, None),
        ];

        let cols = classify_skills(&skills);
        let labels: Vec<&str> = cols.iter().map(|c| c.label.as_str()).collect();
        assert!(labels.contains(&"Design Engineering"));
        assert!(labels.contains(&"Better"));
        assert!(!labels.contains(&"Create"));
        assert_eq!(classify_domain(&skills[6]), DomainCategory::DesignMotion);
        assert_eq!(classify_domain(&skills[7]), DomainCategory::DesignMotion);
        assert_eq!(classify_domain(&skills[10]), DomainCategory::Engineering);
        assert_eq!(classify_domain(&skills[11]), DomainCategory::ToolingOps);
        assert_eq!(classify_domain(&skills[12]), DomainCategory::WritingDocs);
        assert_eq!(classify_domain(&skills[13]), DomainCategory::Workflow);
    }

    #[test]
    fn sources_formatting_and_safety_checks_behave_cleanly() {
        let gh = sample_skill("a", "Desc", Some("/Users/x/.claude/skills/a"), Some("acme/skills"));
        let antigravity = sample_skill("b", "Desc", Some("/Users/x/.gemini/antigravity/skills/b"), None);
        let t3 = sample_skill("c", "Desc", Some("/Users/x/.claude-work-t3/skills/c"), None);
        let manual = sample_skill("d", "Desc", None, None);

        assert_eq!(detect_source(&gh).1, "acme/skills");
        assert_eq!(detect_source(&antigravity).1, "Antigravity");
        assert_eq!(detect_source(&t3).1, "T3 Code");
        assert_eq!(detect_source(&manual).1, "Manual");

        assert_eq!(format_files_count(1), "1 file");
        assert_eq!(format_files_count(3), "3 files");
        assert_eq!(format_bytes(800), "800 B");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(longest_backtick_run("a ``` b ```` c"), 4);

        let files = vec![SkillFile { path: "references/motion.md".into(), digest: "x".into(), size: 10 }];
        assert_eq!(relative_skill_target("./references/motion.md#springs", &files).as_deref(), Some("references/motion.md"));
        assert!(relative_skill_target("https://example.com", &files).is_none());
        assert!(is_safe_external_url("https://example.com"));
        assert!(!is_safe_external_url("javascript:alert(1)"));
    }

    #[test]
    fn reading_skill_detail_extracts_frontmatter_and_rejects_traversal() {
        let dir = std::env::temp_dir().join(format!("feeder-skill-model-{}-{}", std::process::id(), feeder_core::now_ms()));
        let skill_dir = dir.join("emil-design-eng");
        std::fs::create_dir_all(skill_dir.join("references")).unwrap();
        std::fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: emil-design-eng\ndescription: Interface motion craft.\nversion: 1.2\ntags:\n  - motion\n  - tactile\n---\n\n# Motion\n\nSee [springs](references/springs.md).\n",
        )
        .unwrap();
        std::fs::write(skill_dir.join("references/springs.md"), "# Springs\n\nKeep duration < 300ms.\n").unwrap();

        let bad = read_skill_detail(&dir, "../etc", "SKILL.md", "h");
        assert!(bad.error.is_some());

        let traversal = read_skill_detail(&dir, "emil-design-eng", "../secret.txt", "h");
        assert!(traversal.error.is_some());

        let md = read_skill_detail(&dir, "emil-design-eng", "SKILL.md", "h");
        assert!(md.error.is_none());
        assert_eq!(md.files.len(), 2);
        assert_eq!(md.frontmatter.len(), 2);
        assert!(md.frontmatter.iter().any(|p| p.key == "version" && p.value == "1.2"));
        assert!(md.frontmatter.iter().any(|p| p.key == "tags" && p.value == "motion, tactile"));
        assert!(matches!(md.body, Some(FileBody::Markdown(ref b)) if b.contains("# Motion")));

        let sub = read_skill_detail(&dir, "emil-design-eng", "references/springs.md", "h");
        assert!(matches!(sub.body, Some(FileBody::Markdown(ref b)) if b.contains("300ms")));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn escape_unwinds_file_then_detail_then_status_then_query_then_shelf() {
        let mut s = Skills {
            shelf: SkillShelf::Source("manual".into()),
            query: TextEdit::new("motion"),
            status_filter: StatusFilter::Edited,
            open: Some("emil-design-eng".into()),
            active_file: "references/springs.md".into(),
            ..Default::default()
        };

        assert!(s.escape(None));
        assert_eq!(s.active_file, SKILL_FILE);
        assert!(s.open.is_some());

        assert!(s.escape(None));
        assert!(s.open.is_none());

        assert!(s.escape(None));
        assert_eq!(s.status_filter, StatusFilter::All);

        assert!(s.escape(None));
        assert!(s.query.text.is_empty());

        assert!(s.escape(None));
        assert_eq!(s.shelf, SkillShelf::All);

        assert!(!s.escape(None));
    }

    #[test]
    fn unsafe_names_are_rejected_before_touching_the_filesystem() {
        for name in ["", ".", "..", "../etc", "a/b", "a\\b", "a\0b"] {
            assert!(!is_safe_skill_name(name), "{name:?} should be unsafe");
        }
        for name in ["emil-design-eng", "v1.2", ".hidden", "skill with spaces"] {
            assert!(is_safe_skill_name(name), "{name:?} should be safe");
        }
    }

    #[test]
    fn search_ranks_name_then_source_and_collection_then_description() {
        let mut skills = Skills {
            list: vec![
                sample_skill("better-ui", "Surface polish and motion.", None, None),
                sample_skill("motion-craft", "Spring animations.", None, None),
                sample_skill("screen-reader", "Accessibility checks.", None, None),
                sample_skill("spring-physics", "Damping.", None, None),
                sample_skill("damping", "Motion details.", None, None),
            ],
            query: TextEdit::new("motion"),
            ..Default::default()
        };
        skills.collections = vec![collection("suite:motion", "Motion & Interaction", &["screen-reader"])];
        skills.skill_collection.insert("screen-reader".to_string(), 0);
        skills.sources = vec![source("tool:motion", "Motion Tools", &["spring-physics"])];
        skills.skill_source.insert("spring-physics".to_string(), "tool:motion".to_string());

        assert_eq!(names(&skills.filtered_skills()), vec!["motion-craft", "screen-reader", "spring-physics", "better-ui", "damping"]);
    }

    #[test]
    fn search_requires_every_word_and_ignores_case() {
        let mut skills = Skills {
            list: vec![
                sample_skill("motion-craft", "Uses springs.", None, None),
                sample_skill("motion-blur", "Visual smear.", None, None),
                sample_skill("colour", "Motion and wobble.", None, None),
            ],
            query: TextEdit::new("SPRING motion"),
            ..Default::default()
        };

        assert_eq!(names(&skills.filtered_skills()), vec!["motion-craft"]);

        skills.query = TextEdit::new("MOTION");
        assert_eq!(names(&skills.filtered_skills()), vec!["motion-blur", "motion-craft", "colour"]);
    }

    #[test]
    fn status_and_shelf_filters_narrow_the_same_list() {
        let mut edited = sample_skill("edited", "Edited skill.", Some("/Users/x/.claude/skills/edited"), None);
        edited.source_hash = Some("older".to_string());
        let mut skills = Skills {
            list: vec![
                sample_skill("synced", "Synced skill.", Some("/Users/x/.claude/skills/synced"), None),
                edited,
                sample_skill("manual", "Manual skill.", None, None),
                sample_skill("other", "Other skill.", None, None),
            ],
            ..Default::default()
        };
        skills.collections = vec![collection("suite:one", "One", &["synced", "edited", "manual"])];
        for name in ["synced", "edited", "manual"] {
            skills.skill_collection.insert(name.to_string(), 0);
        }
        skills.sources = vec![source("tool:two", "Two", &["other"])];
        skills.skill_source.insert("other".to_string(), "tool:two".to_string());

        assert_eq!(skills.available_statuses(), vec![StatusFilter::All, StatusFilter::Synced, StatusFilter::Edited, StatusFilter::Manual]);

        skills.status_filter = StatusFilter::Synced;
        assert_eq!(names(&skills.filtered_skills()), vec!["synced"]);

        skills.status_filter = StatusFilter::Edited;
        assert_eq!(names(&skills.filtered_skills()), vec!["edited"]);

        skills.status_filter = StatusFilter::Manual;
        assert_eq!(names(&skills.filtered_skills()), vec!["manual", "other"]);

        skills.status_filter = StatusFilter::All;
        skills.shelf = SkillShelf::Collection("suite:one".to_string());
        assert_eq!(names(&skills.filtered_skills()), vec!["synced", "edited", "manual"]);

        skills.shelf = SkillShelf::Source("tool:two".to_string());
        assert_eq!(names(&skills.filtered_skills()), vec!["other"]);

        skills.shelf = SkillShelf::Activity;
        assert!(skills.filtered_skills().is_empty());
    }

    #[test]
    fn a_status_filter_the_new_shelf_cannot_offer_falls_back_to_all() {
        let mut edited = sample_skill("edited", "Edited skill.", Some("/Users/x/.claude/skills/edited"), None);
        edited.source_hash = Some("older".to_string());
        let mut skills = Skills {
            list: vec![sample_skill("synced", "Synced skill.", Some("/Users/x/.claude/skills/synced"), None), edited],
            status_filter: StatusFilter::Edited,
            ..Default::default()
        };
        skills.sources = vec![source("tool:one", "One", &["synced"]), source("tool:two", "Two", &["edited"])];
        skills.skill_source.insert("synced".to_string(), "tool:one".to_string());
        skills.skill_source.insert("edited".to_string(), "tool:two".to_string());

        skills.set_shelf(SkillShelf::Source("tool:two".to_string()));
        assert_eq!(skills.status_filter, StatusFilter::Edited);

        skills.set_shelf(SkillShelf::Source("tool:one".to_string()));
        assert_eq!(skills.status_filter, StatusFilter::All);
    }

    #[test]
    fn related_skills_skip_the_open_skill_and_respect_the_limit() {
        let mut skills = Skills {
            list: vec![sample_skill("a", "A.", None, None), sample_skill("b", "B.", None, None), sample_skill("c", "C.", None, None)],
            ..Default::default()
        };
        skills.collections = vec![collection("suite:abc", "ABC", &["b", "a", "c"])];
        for name in ["a", "b", "c"] {
            skills.skill_collection.insert(name.to_string(), 0);
        }

        assert_eq!(names(&skills.related_skills("a", 1)), vec!["b"]);
        assert_eq!(names(&skills.related_skills("a", 5)), vec!["b", "c"]);
        assert!(skills.related_skills("missing", 5).is_empty());
    }

    #[test]
    fn shared_catalog_groups_publishers_and_inventory_keeps_provenance() {
        let mut skills = Skills::default();
        skills.set_skills(
            vec![
                sample_skill("browser-helper", "Bundled.", Some("/u/.claude/skills/synced/vendor/browser-helper"), None),
                sample_skill("react-rules", "React guidance.", None, Some("vercel-labs/agent-skills")),
                sample_skill("deployment-rules", "Deployment guidance.", None, Some("vercel-labs/vercel-plugin")),
            ],
            None,
        );

        assert_eq!(names(&skills.shelf_skills()), ["deployment-rules", "react-rules"]);
        assert_eq!(skills.sources.len(), 1);
        assert_eq!(skills.sources[0].label, "Vercel");
        skills.set_shelf(SkillShelf::Installed);
        assert_eq!(names(&skills.shelf_skills()), ["browser-helper", "deployment-rules", "react-rules"]);
        assert!(skills.source_by_id("repo:vercel-labs/agent-skills").is_some());
        assert!(skills.source_by_id("repo:vercel-labs/vercel-plugin").is_some());
        skills.set_shelf(SkillShelf::All);
        assert_eq!(skills.sources[0].label, "Vercel");
    }

    #[test]
    fn tree_filter_keeps_matching_skills_and_clears_back_to_everything() {
        let mut skills = Skills::default();
        skills.set_skills(
            vec![sample_skill("motion-craft", "Spring animations.", None, None), sample_skill("burnt-toast", "Debugging.", None, None)],
            None,
        );

        skills.query = TextEdit::new("motion");
        skills.apply_tree_filter();
        assert!(skills.tree.visible_row("skill:motion-craft").is_some());
        assert!(skills.tree.visible_row("skill:burnt-toast").is_none());
        assert!(skills.tree.visible_row(&package_node_id("manual")).is_some());
        assert!(!skills.tree.is_match(&package_node_id("manual")));

        skills.query = TextEdit::new("");
        skills.apply_tree_filter();
        assert!(skills.tree.visible_row("skill:motion-craft").is_some());
        assert!(skills.tree.visible_row("skill:burnt-toast").is_some());
        assert!(skills.tree.visible_row(&package_node_id("manual")).is_some());
    }

    #[test]
    fn opening_a_skill_selects_its_tree_row_and_shelves_select_packages() {
        let root = TempDir::new("selection");
        let mut skills = Skills { root_override: Some(root.path().to_path_buf()), ..Default::default() };
        skills.set_skills(vec![sample_skill("motion-craft", "Spring animations.", None, None)], None);

        skills.open_skill("motion-craft", None);
        assert!(skills.tree.is_selected("skill:motion-craft"));
        assert_eq!(skills.open.as_deref(), Some("motion-craft"));

        skills.set_shelf(SkillShelf::Source("manual".to_string()));
        assert!(skills.open.is_none());
        assert_eq!(skills.active_file, SKILL_FILE);
        assert!(skills.tree.is_selected("pkg:manual"));
    }

    #[test]
    fn opening_files_moves_the_preview_and_escape_returns_to_the_main_file() {
        let root = TempDir::new("preview");
        let dir = root.path().join("demo");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(SKILL_FILE), "---\nname: demo\ndescription: Demo skill.\n---\n\n# Demo\n").unwrap();
        std::fs::write(dir.join("run.sh"), "echo hi\n").unwrap();

        let mut skills = Skills {
            list: vec![sample_skill("demo", "Demo skill.", None, None)],
            root_override: Some(root.path().to_path_buf()),
            ..Default::default()
        };
        let idle_seq = skills.copy_seq;
        skills.open_file("run.sh", None);
        assert!(skills.open.is_none());
        assert_eq!(skills.active_file, SKILL_FILE);
        assert_eq!(skills.copy_seq, idle_seq);

        skills.open_skill("demo", None);
        assert_eq!(skills.copy_seq, idle_seq + 1);
        assert!(skills.loading_file.is_none());
        let detail = skills.detail.as_ref().expect("detail loads synchronously");
        assert_eq!(detail.files.len(), 2);
        assert_eq!(detail.copy_source.as_deref(), Some("---\nname: demo\ndescription: Demo skill.\n---\n\n# Demo\n"));
        assert!(matches!(&detail.body, Some(FileBody::Markdown(body)) if body.contains("# Demo")));

        skills.open_skill("demo", None);
        assert_eq!(skills.copy_seq, idle_seq + 1);

        skills.open_file("run.sh", None);
        assert_eq!(skills.active_file, "run.sh");
        assert_eq!(skills.copy_seq, idle_seq + 2);
        let detail = skills.detail.as_ref().expect("file preview loads synchronously");
        assert_eq!(detail.active_file, "run.sh");
        assert_eq!(detail.copy_source.as_deref(), Some("echo hi\n"));
        assert!(matches!(&detail.body, Some(FileBody::Text { text, lang }) if text == "echo hi\n" && *lang == "sh"));

        skills.open_file("run.sh", None);
        assert_eq!(skills.copy_seq, idle_seq + 2);

        assert!(skills.escape(None));
        assert_eq!(skills.active_file, SKILL_FILE);
        assert_eq!(skills.copy_seq, idle_seq + 3);
        assert!(matches!(
            skills.detail.as_ref().and_then(|detail| detail.body.as_ref()),
            Some(FileBody::Markdown(body)) if body.contains("# Demo")
        ));

        skills.close();
        assert!(skills.open.is_none());
        assert_eq!(skills.active_file, SKILL_FILE);
        assert!(skills.loading_file.is_none());
    }

    #[test]
    fn a_slower_older_read_cannot_replace_a_newer_one() {
        let root = TempDir::new("latest");
        let dir = root.path().join("demo");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(SKILL_FILE), "---\nname: demo\ndescription: Demo skill.\n---\n\n# Demo\n").unwrap();
        std::fs::write(dir.join("notes.md"), "# Notes\n\nOlder.\n").unwrap();

        let (wake_tx, wake_rx) = std::sync::mpsc::channel();
        let wake: Waker = std::sync::Arc::new(move || {
            let _ = wake_tx.send(());
        });
        let mut skills = Skills { root_override: Some(root.path().to_path_buf()), ..Default::default() };
        skills.set_skills(vec![sample_skill("demo", "Demo skill.", None, None)], None);

        skills.open_skill("demo", Some(&wake));
        skills.open_file("notes.md", Some(&wake));
        assert_eq!(skills.loading_file.as_deref(), Some("notes.md"));
        skills.open_file(SKILL_FILE, Some(&wake));
        assert_eq!(skills.loading_file.as_deref(), Some(SKILL_FILE));

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !skills.poll() {
            assert!(std::time::Instant::now() < deadline, "the newest read never lands");
            wake_rx.recv_timeout(std::time::Duration::from_secs(5)).expect("a read lands");
        }
        let detail = skills.detail.as_ref().expect("the newest read lands");
        assert_eq!(detail.active_file, SKILL_FILE);
        assert!(matches!(&detail.body, Some(FileBody::Markdown(body)) if body.contains("# Demo")));
        assert!(skills.loading_file.is_none());
        assert!(skills.in_flight.is_none());
        assert!(!skills.poll(), "the older read's answer never replaces the newest");
    }

    #[test]
    fn repeating_the_same_skill_list_leaves_the_derived_work_alone() {
        let list = vec![sample_skill("better-ui", "Surface polish.", None, None), sample_skill("better-colors", "Palettes.", None, None)];
        let mut skills = Skills::default();
        skills.set_skills(list.clone(), None);
        let first = skills.rebuilds;
        assert_eq!(first, 1);
        let sources = skills.sources.clone();

        skills.set_skills(list.clone(), None);
        assert_eq!(skills.rebuilds, first, "an unchanged list is not reclassified or rebuilt");

        skills.set_skills(vec![sample_skill("better-ui", "Surface polish and motion.", None, None)], None);
        assert_eq!(skills.rebuilds, first + 1, "a changed list is reclassified");
        assert_ne!(skills.sources, sources);
        assert_eq!(skills.sources.iter().map(|source| source.members.len()).sum::<usize>(), 1);
    }

    #[test]
    fn changing_where_you_look_drops_a_menu_left_open_elsewhere() {
        let target = ManageTarget::Package("repo:acme/skills".to_string());
        let mut skills = Skills { manage_menu: Some(target.clone()), ..Default::default() };

        skills.set_shelf(SkillShelf::Installed);
        assert_eq!(skills.manage_menu, None);

        skills.manage_menu = Some(target.clone());
        skills.close();
        assert_eq!(skills.manage_menu, None);

        skills.manage_menu = Some(target.clone());
        skills.open_file("notes.md", None);
        assert_eq!(skills.manage_menu, None);

        skills.manage_menu = Some(target);
        skills.reset_to_all();
        assert_eq!(skills.manage_menu, None);
    }

    #[test]
    fn set_shelf_and_reset_to_all_clear_selection_state() {
        let mut skills = Skills {
            shelf: SkillShelf::Source("tool:codex".to_string()),
            status_filter: StatusFilter::Edited,
            open: Some("demo".to_string()),
            active_file: "notes.md".to_string(),
            ..Default::default()
        };

        skills.set_shelf(SkillShelf::Collection("suite:one".to_string()));
        assert_eq!(skills.shelf, SkillShelf::Collection("suite:one".to_string()));
        assert!(skills.open.is_none());
        assert_eq!(skills.active_file, SKILL_FILE);

        skills.open = Some("demo".to_string());
        skills.active_file = "notes.md".to_string();
        skills.status_filter = StatusFilter::Edited;
        skills.reset_to_all();
        assert_eq!(skills.shelf, SkillShelf::All);
        assert_eq!(skills.status_filter, StatusFilter::All);
        assert!(skills.open.is_none());
        assert_eq!(skills.active_file, SKILL_FILE);
    }

    #[test]
    fn activity_summary_follows_a_search_that_leads_to_a_read() {
        let mut skills = Skills::default();
        skills.set_activity(vec![
            SkillEvent {
                id: 1,
                at: 1_000,
                client: Some("codex".to_string()),
                kind: SkillEventKind::Search,
                query: Some("motion".to_string()),
                skill: None,
                detail: None,
                results: vec!["motion-craft".to_string()],
                left_out: 0,
                micros: 750,
            },
            SkillEvent {
                id: 2,
                at: 2_000,
                client: Some("codex".to_string()),
                kind: SkillEventKind::Read,
                query: None,
                skill: Some("motion-craft".to_string()),
                detail: None,
                results: Vec::new(),
                left_out: 0,
                micros: 0,
            },
        ]);

        assert_eq!(skills.activity.len(), 2);
        let summary = &skills.activity_summary;
        assert_eq!(summary.searches, 1);
        assert_eq!(summary.found, 1);
        assert_eq!(summary.led_to_read, 1);
        assert_eq!(summary.reads, 1);
        assert_eq!(summary.median_micros, Some(750));
        assert_eq!(summary.read_after.get(&1).map(Vec::as_slice), Some(["motion-craft".to_string()].as_slice()));
    }

    #[test]
    fn test_clients_stay_out_of_the_figures_until_shown() {
        let read = |id: i64, client: &str| SkillEvent {
            id,
            at: id * 1_000,
            client: Some(client.to_string()),
            kind: SkillEventKind::Read,
            query: None,
            skill: Some("motion-craft".to_string()),
            detail: None,
            results: Vec::new(),
            left_out: 0,
            micros: 0,
        };
        let connect = SkillEvent {
            id: 0,
            at: 0,
            client: Some("probe".to_string()),
            kind: SkillEventKind::Connect,
            query: None,
            skill: None,
            detail: Some("probe".to_string()),
            results: Vec::new(),
            left_out: 0,
            micros: 0,
        };
        let mut skills = Skills::default();
        skills.set_activity(vec![connect, read(1, "codex"), read(2, "probe"), read(3, "probe")]);

        assert_eq!(skills.activity_hidden, vec!["probe".to_string()], "a connect event must not make an unknown client known");
        assert_eq!(skills.activity_summary.reads, 1);
        assert_eq!(skills.activity_summary.skills[0].tools, vec!["Codex".to_string()]);
        assert!(skills.activity_shown(&skills.activity[1]));
        assert!(!skills.activity_shown(&skills.activity[2]));
        assert!(skills.activity_summary.tools.iter().any(|tool| tool.name == "probe"), "hidden clients can still be named");

        skills.toggle_other_clients();
        assert_eq!(skills.activity_summary.reads, 3);
        assert!(skills.activity_shown(&skills.activity[2]));
    }

    #[test]
    fn recognized_hosts_count_as_known_without_logos_or_connect_events() {
        let read = |id: i64, client: &str| SkillEvent {
            id,
            at: id * 1_000,
            client: Some(client.to_string()),
            kind: SkillEventKind::Read,
            query: None,
            skill: Some("motion-craft".to_string()),
            detail: None,
            results: Vec::new(),
            left_out: 0,
            micros: 0,
        };
        let mut skills = Skills::default();
        skills.set_activity(vec![
            read(1, "claude-ai"),
            read(2, "openbot"),
            read(3, "t3-code"),
            read(4, "amp"),
            read(5, "probe"),
            read(6, "harness-debate"),
        ]);

        assert_eq!(skills.activity_hidden, vec!["harness-debate".to_string(), "probe".to_string()]);
        assert_eq!(skills.activity_summary.reads, 4);
        for event in &skills.activity[..4] {
            assert!(skills.activity_shown(event), "{:?} should be shown", event.client);
        }
        for event in &skills.activity[4..] {
            assert!(!skills.activity_shown(event), "{:?} should be hidden", event.client);
        }
        let dummy = |name: &str| ToolActivity {
            name: name.to_string(),
            clients: vec![],
            own_skills: None,
            searches: 0,
            matched: 0,
            loads: 1,
            last_used: None,
            last_connected: None,
        };
        assert!(!is_other_client(&dummy("OpenBot")));
        assert!(!is_other_client(&dummy("T3 Code")));
        assert!(!is_other_client(&dummy("Amp")));
        assert!(is_other_client(&dummy("probe")));
    }

    #[test]
    fn only_curated_tool_labels_count_as_known_clients() {
        let dummy = |name: &str| ToolActivity {
            name: name.to_string(),
            clients: vec![],
            own_skills: None,
            searches: 0,
            matched: 0,
            loads: 0,
            last_used: None,
            last_connected: None,
        };

        for label in ["Claude Code", "Codex", "OpenCode", "Cursor", "Antigravity", "T3 Code", "Claude", "OpenBot", "Amp", "Copilot"] {
            assert!(!is_other_client(&dummy(label)), "{label} is a tool Feeder knows");
        }
        for rogue in ["cursor-bench", "claude-harness", "harness-debate", "probe"] {
            assert!(is_other_client(&dummy(rogue)), "{rogue} is not a curated label");
        }
    }

    #[test]
    fn display_parsers_map_code_languages_and_relative_links() {
        assert_eq!(code_fence_lang("src/main.rs"), "rust");
        assert_eq!(code_fence_lang("scripts/run.ZSH"), "sh");
        assert_eq!(code_fence_lang("data/table.yaml"), "yaml");
        assert_eq!(code_fence_lang("Makefile"), "text");
        assert_eq!(code_fence_lang("notes.txt"), "text");

        let files = vec![
            SkillFile { path: "references/motion.md".to_string(), digest: "a".to_string(), size: 10 },
            SkillFile { path: "assets/diagram.png".to_string(), digest: "b".to_string(), size: 20 },
        ];
        assert_eq!(relative_skill_target("./references/motion.md#springs", &files).as_deref(), Some("references/motion.md"));
        assert_eq!(relative_skill_target("references/motion.md", &files).as_deref(), Some("references/motion.md"));
        assert!(relative_skill_target("#springs", &files).is_none());
        assert!(relative_skill_target("https://example.com/motion.md", &files).is_none());
        assert!(relative_skill_target("feeder://skills/motion", &files).is_none());
        assert!(relative_skill_target("references/missing.md", &files).is_none());
    }

    #[test]
    fn frontmatter_pairs_drop_identity_keys_and_flatten_values() {
        let frontmatter = parse_frontmatter(
            "---\nname: demo\ndescription: Demo skill.\nversion: 2\ndraft: true\ntags:\n  - motion\n  - tactile\nblank:\n---\n\nBody\n",
        )
        .unwrap();
        let pairs = extract_extra_frontmatter(&frontmatter);

        assert_eq!(pairs.len(), 3);
        assert!(pairs.iter().any(|pair| pair.key == "version" && pair.value == "2"));
        assert!(pairs.iter().any(|pair| pair.key == "draft" && pair.value == "true"));
        assert!(pairs.iter().any(|pair| pair.key == "tags" && pair.value == "motion, tactile"));
        assert!(!pairs.iter().any(|pair| pair.key == "name" || pair.key == "description" || pair.key == "blank"));
    }

    #[test]
    fn suggestion_ticks_reset_for_a_new_suggestion_and_skip_skills_that_are_gone() {
        use feeder_core::skills::SuggestedSkill;
        let suggestion = |id: i64, names: &[&str]| SkillSuggestion {
            id,
            run_id: None,
            summary: String::new(),
            skills: names.iter().map(|name| SuggestedSkill { name: (*name).into(), reason: "old".into() }).collect(),
            created_at: 0,
        };
        let mut skills = Skills::default();
        skills.set_skills(vec![sample_skill("coss", "", None, None), sample_skill("impeccable", "", None, None)], None);
        skills.set_suggestion(Some(suggestion(1, &["coss", "impeccable", "gone"])));
        assert_eq!(skills.suggested_names(), ["coss", "impeccable"]);
        skills.toggle_suggested("coss");
        assert_eq!(skills.suggested_names(), ["impeccable"]);
        skills.set_suggestion(Some(suggestion(1, &["coss", "impeccable"])));
        assert_eq!(skills.suggested_names(), ["impeccable"]);
        skills.toggle_suggested("coss");
        skills.toggle_suggested("impeccable");
        skills.set_suggestion(Some(suggestion(2, &["coss", "impeccable"])));
        assert_eq!(skills.suggested_names(), ["coss", "impeccable"]);
    }

    #[test]
    fn escape_closes_a_review_before_anything_else() {
        let mut skills = Skills::default();
        skills.set_skills(vec![sample_skill("coss", "", None, None)], None);
        skills.open_skill("coss", None);
        skills.review_skill("coss", ReviewAction::Delete);
        assert!(skills.reviewing_skill("coss"));
        assert!(skills.escape(None));
        assert!(skills.review.is_none());
        assert_eq!(skills.open.as_deref(), Some("coss"));
    }

    #[test]
    fn a_pending_clear_waits_for_a_second_press_or_escape() {
        let mut skills = Skills::default();
        assert!(!skills.confirm_clear);

        skills.confirm_clear = true;
        assert!(skills.escape(None));
        assert!(!skills.confirm_clear);

        skills.confirm_clear = true;
        skills.set_shelf(SkillShelf::All);
        assert!(!skills.confirm_clear, "changing where you look drops a pending clear");
    }
}
