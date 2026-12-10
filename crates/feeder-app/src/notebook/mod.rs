use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

use feeder_core::{
    CANONICAL_TOPICS, Kind, Page, PageDraft, Standing, TopicSummary, ago, infer_topic, normalize_topic, toggle_markdown_task, topic_counts,
    topic_label,
};
use rune::{
    Color, Cursor, El, Icon, Key, KeyEvent, ScrollSpec, Span, TextEdit, Transition, Tx, auto_grow, col, el, icon, memo, oklch, row, text,
    text_input,
};
use rune_kit::shell::{SidebarPeek, SidebarToggle};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, ControlSize, Divider, Kit, Menu, MenuItem, Placement, SegmentedControl, Select,
    SelectAppearance, SidebarHeader, SidebarRow, SplitView, TextInput, Toolbar, Tree, TreeItem, TreeModel, TreeRow, TreeStyle, scroll_bar,
};

use crate::style::{self, Palette};
use crate::watch::NotebookOp;
use crate::{CopyTarget, State, ToastItem, ToastKind, agents};

pub(crate) const INDEX_MAX_W: f32 = 720.0;
const CARD_H: f32 = 112.0;
const CARD_PAD: f32 = 8.0;
const TILE: f32 = CARD_H - 2.0 * CARD_PAD;
pub(crate) const INDEX_PAD: f32 = style::PAGE_PAD;
const CARD_GAP: f32 = 12.0;
const DOC_MAX_W: f32 = 720.0;
const BANNER_H: f32 = 132.0;

pub(crate) static PLUS_ICON: Icon = Icon {
    name: "nb-plus",
    view: 16.0,
    body: r#"<path d="M8 3.25V12.75M3.25 8H12.75" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

pub(crate) static NOTES_ICON: Icon = Icon {
    name: "nb-notes",
    view: 16.0,
    body: r#"<rect x="3" y="2.25" width="10" height="11.5" rx="2" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="M5.75 5.5h4.5M5.75 8h4.5M5.75 10.5h2.5" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

static CAPTURE_ICON: Icon = Icon {
    name: "nb-capture",
    view: 16.0,
    body: r#"<path d="M4 2.75h8a1.25 1.25 0 0 1 1.25 1.25v9.25L8 10.5l-5.25 2.75V4A1.25 1.25 0 0 1 4 2.75Z" stroke="currentColor" stroke-width="1.3" fill="none" stroke-linejoin="round"/>"#,
};

static MORE_ICON: Icon = Icon {
    name: "nb-more",
    view: 16.0,
    body: r#"<circle cx="3.5" cy="8" r="1.2" fill="currentColor"/><circle cx="8" cy="8" r="1.2" fill="currentColor"/><circle cx="12.5" cy="8" r="1.2" fill="currentColor"/>"#,
};

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Shelf {
    #[default]
    All,
    Topic(String),
    Archived,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NavNode {
    Topic { slug: String, label: String, count: usize },
    Page { id: i64, title: String, kind: Kind, topic: String },
}

impl NavNode {
    fn label(&self) -> &str {
        match self {
            NavNode::Topic { label, .. } => label,
            NavNode::Page { title, .. } => title,
        }
    }
}

struct SearchText {
    title: String,
    topic_slug: String,
    topic_label: String,
    tags: Vec<String>,
    body: String,
}

impl SearchText {
    fn new(p: &Page) -> SearchText {
        SearchText {
            title: p.title.to_lowercase(),
            topic_slug: p.topic.to_lowercase(),
            topic_label: topic_label(&p.topic).to_lowercase(),
            tags: p.tags.iter().map(|t| t.to_lowercase()).collect(),
            body: p.body.to_lowercase(),
        }
    }
}

#[derive(Default)]
struct Derived {
    pages_revision: u64,
    index: HashMap<i64, usize>,
    topics: Vec<TopicSummary>,
    backlinks: HashMap<i64, Vec<i64>>,
    related: HashMap<i64, Vec<i64>>,
    search: Vec<SearchText>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct VisibleKey {
    pages_revision: u64,
    query: String,
    shelf: Shelf,
}

#[derive(Default)]
struct VisibleCache {
    key: Option<VisibleKey>,
    ids: Vec<i64>,
}

pub struct Notebook {
    pub pages: Vec<Page>,
    pub main_w: f32,
    pub tree: TreeModel<NavNode>,
    pub query: TextEdit,
    pub shelf: Shelf,
    pub open: Option<i64>,
    pub editor: Option<Editor>,
    pub capture: Option<CaptureEditor>,
    pub delete_confirm: Option<i64>,
    pub action_menu_open: bool,
    pub auto_open_first: bool,
    pub pending_open_created: bool,
    pub gardener: crate::watch::GardenerView,
    pub chat: crate::curator_chat::Chat,
    pub preview_chats: Option<Vec<feeder_core::gardener::ChatSummary>>,
    pub preview_changes: Option<Vec<feeder_core::Change>>,
    pub preview_backends: Option<Vec<feeder_core::gardener::Backend>>,
    pub curator_backend: Option<feeder_core::gardener::Backend>,
    pub provider_open: bool,
    derived: Derived,
    visible: RefCell<VisibleCache>,
}

impl Default for Notebook {
    fn default() -> Self {
        Notebook {
            pages: vec![],
            main_w: 0.0,
            tree: TreeModel::new().key("nb-tree"),
            query: TextEdit::new(""),
            shelf: Shelf::All,
            open: None,
            editor: None,
            capture: None,
            delete_confirm: None,
            action_menu_open: false,
            auto_open_first: false,
            pending_open_created: false,
            gardener: crate::watch::GardenerView::default(),
            chat: crate::curator_chat::Chat::default(),
            preview_chats: None,
            preview_changes: None,
            preview_backends: None,
            curator_backend: None,
            provider_open: false,
            derived: Derived::default(),
            visible: RefCell::new(VisibleCache::default()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TopicChoice {
    Auto,
    Selected(String),
    Custom,
}

pub struct Editor {
    pub id: Option<i64>,
    pub kind: Kind,
    pub tags: Vec<String>,
    pub topic_choice: TopicChoice,
    pub topic_open: bool,
    pub topic_custom: TextEdit,
    pub title: TextEdit,
    pub body: TextEdit,
    pub preview: bool,
    pub discard_confirm: bool,
    pub error: Option<String>,
    decorations: DecorationCache,
    initial: (Kind, TopicChoice, String, String, String, Vec<String>),
}

type DecorationCache = RefCell<Option<(u64, usize, bool, Vec<Span>)>>;

fn decoration_key(text: &str, dark: bool) -> (u64, usize, bool) {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    (hasher.finish(), text.len(), dark)
}

fn cached_decorations(cache: &DecorationCache, text: &str, dark: bool, build: impl FnOnce() -> Vec<Span>) -> Vec<Span> {
    let key = decoration_key(text, dark);
    if let Some((hash, len, cached_dark, spans)) = cache.borrow().as_ref()
        && (*hash, *len, *cached_dark) == key
    {
        return spans.clone();
    }
    let spans = build();
    *cache.borrow_mut() = Some((key.0, key.1, key.2, spans.clone()));
    spans
}

pub struct CaptureEditor {
    pub url: TextEdit,
    pub author: TextEdit,
    pub title: TextEdit,
    pub text: TextEdit,
    pub error: Option<String>,
}

impl Default for CaptureEditor {
    fn default() -> Self {
        let mut text = TextEdit::new("");
        text.focused = true;
        Self { url: TextEdit::new(""), author: TextEdit::new(""), title: TextEdit::new(""), text, error: None }
    }
}

impl Editor {
    fn blank(default_topic: Option<&str>) -> Editor {
        let mut title = TextEdit::new("");
        title.focused = true;
        let topic_choice = match default_topic {
            Some(t) if !t.is_empty() => TopicChoice::Selected(t.to_string()),
            _ => TopicChoice::Auto,
        };
        let initial = (Kind::Note, topic_choice.clone(), String::new(), String::new(), String::new(), Vec::new());
        Editor {
            id: None,
            kind: Kind::Note,
            tags: Vec::new(),
            topic_choice,
            topic_open: false,
            topic_custom: TextEdit::new(""),
            title,
            body: TextEdit::new(""),
            preview: false,
            discard_confirm: false,
            error: None,
            decorations: RefCell::new(None),
            initial,
        }
    }

    fn from_page(p: &Page) -> Editor {
        let mut body = TextEdit::new(&p.body);
        body.focused = true;
        let topic_choice = TopicChoice::Selected(p.topic.clone());
        let initial = (p.kind, topic_choice.clone(), String::new(), p.title.clone(), p.body.clone(), p.tags.clone());
        Editor {
            id: Some(p.id),
            kind: p.kind,
            tags: p.tags.clone(),
            topic_choice,
            topic_open: false,
            topic_custom: TextEdit::new(""),
            title: TextEdit::new(&p.title),
            body,
            preview: false,
            discard_confirm: false,
            error: None,
            decorations: RefCell::new(None),
            initial,
        }
    }

    pub fn from_failed_draft(id: Option<i64>, draft: PageDraft, err: Option<String>) -> Editor {
        let mut body = TextEdit::new(&draft.body);
        body.focused = true;
        let topic_choice = match draft.topic {
            Some(t) if !t.is_empty() => TopicChoice::Selected(t),
            _ => TopicChoice::Auto,
        };
        Editor {
            id,
            kind: draft.kind,
            tags: draft.tags.clone(),
            topic_choice: topic_choice.clone(),
            topic_open: false,
            topic_custom: TextEdit::new(""),
            title: TextEdit::new(&draft.title),
            body,
            preview: false,
            discard_confirm: false,
            error: err,
            decorations: RefCell::new(None),
            initial: (draft.kind, topic_choice, String::new(), String::new(), String::new(), Vec::new()),
        }
    }

    pub fn is_dirty(&self) -> bool {
        (
            self.kind,
            self.topic_choice.clone(),
            self.topic_custom.text.clone(),
            self.title.text.clone(),
            self.body.text.clone(),
            self.tags.clone(),
        ) != self.initial
    }

    fn resolved_topic_arg(&self) -> Option<String> {
        match &self.topic_choice {
            TopicChoice::Auto => None,
            TopicChoice::Selected(slug) => Some(slug.clone()),
            TopicChoice::Custom => normalize_topic(&self.topic_custom.text),
        }
    }

    fn draft(&self) -> PageDraft {
        PageDraft {
            kind: self.kind,
            topic: self.resolved_topic_arg(),
            title: self.title.text.clone(),
            tags: self.tags.clone(),
            body: self.body.text.clone(),
        }
    }

    fn is_typing(&self) -> bool {
        self.title.focused || self.topic_custom.focused || self.body.focused
    }

    fn decorations(&self, p: &Palette, k: &Kit) -> Vec<Span> {
        cached_decorations(&self.decorations, &self.body.text, p.dark, || markdown_decorations(&self.body.text, p, k))
    }
}

impl Notebook {
    pub fn is_typing(&self) -> bool {
        self.query.focused || self.chat.input.focused || self.editor.as_ref().is_some_and(Editor::is_typing)
    }

    pub fn page(&self, id: i64) -> Option<&Page> {
        self.pages.iter().find(|p| p.id == id)
    }

    fn current(&self) -> impl Iterator<Item = &Page> {
        self.pages.iter().filter(|p| !p.is_archived())
    }

    pub fn set_pages(&mut self, pages: Vec<Page>) {
        self.pages = pages;
        self.rebuild_derived();
        if self.auto_open_first {
            self.auto_open_first = false;
            let first_id = if self.open.is_none() { self.current().next().map(|p| p.id) } else { None };
            if let Some(first_id) = first_id {
                self.open = Some(first_id);
            }
        }
        self.sync_tree();
    }

    fn rebuild_derived(&mut self) {
        let topics = topic_counts(&self.pages);
        let index = self.pages.iter().enumerate().map(|(i, p)| (p.id, i)).collect();
        let search = self.pages.iter().map(SearchText::new).collect();
        let (backlinks, related) = link_index(&self.pages);
        let visible = self.visible.get_mut();
        visible.key = None;
        visible.ids.clear();
        let derived = &mut self.derived;
        derived.pages_revision = derived.pages_revision.wrapping_add(1);
        derived.index = index;
        derived.topics = topics;
        derived.backlinks = backlinks;
        derived.related = related;
        derived.search = search;
    }

    fn topics(&self) -> &[TopicSummary] {
        &self.derived.topics
    }

    fn backlinks(&self, id: i64) -> Vec<&Page> {
        self.derived.backlinks.get(&id).map_or_else(Vec::new, |ids| self.pages_by_ids(ids))
    }

    fn related(&self, id: i64) -> Vec<&Page> {
        self.derived.related.get(&id).map_or_else(Vec::new, |ids| self.pages_by_ids(ids))
    }

    fn pages_by_ids(&self, ids: &[i64]) -> Vec<&Page> {
        ids.iter().filter_map(|id| self.derived.index.get(id).map(|&i| &self.pages[i])).collect()
    }

    pub fn sync_tree(&mut self) {
        let topics = self.derived.topics.clone();
        let mut was_expanded: HashMap<String, bool> = HashMap::new();
        for ts in &topics {
            let id = format!("topic:{}", ts.topic);
            if self.tree.contains(&id) {
                was_expanded.insert(id.clone(), self.tree.is_expanded(&id));
            }
        }
        self.tree.clear();

        for ts in &topics {
            let folder_id = format!("topic:{}", ts.topic);
            self.tree.insert(None, &folder_id, NavNode::Topic { slug: ts.topic.clone(), label: ts.label.clone(), count: ts.pages });
            let mut topic_pages: Vec<&Page> = self.pages.iter().filter(|p| !p.is_archived() && p.topic == ts.topic).collect();
            topic_pages.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(b.id.cmp(&a.id)));
            for pg in topic_pages {
                self.tree.insert(
                    Some(&folder_id),
                    format!("page:{}", pg.id),
                    NavNode::Page { id: pg.id, title: pg.title.clone(), kind: pg.kind, topic: pg.topic.clone() },
                );
            }
            let open = was_expanded.get(&folder_id).copied().unwrap_or(true);
            self.tree.set_expanded(&folder_id, open);
        }

        self.apply_tree_filter();
        self.sync_tree_selection();
    }

    pub fn apply_tree_filter(&mut self) {
        let words = query_words(&self.query.text);
        if words.is_empty() {
            self.tree.clear_filter();
            return;
        }
        let keep: HashSet<i64> = self
            .pages
            .iter()
            .zip(&self.derived.search)
            .filter(|(_, text)| score(text, &words).is_some())
            .map(|(page, _)| page.id)
            .collect();
        self.tree.filter(|node| match node {
            NavNode::Topic { .. } => false,
            NavNode::Page { id, .. } => keep.contains(id),
        });
    }

    pub fn sync_tree_selection(&mut self) {
        if let Some(id) = self.open {
            self.tree.select(&format!("page:{id}"));
        } else if let Shelf::Topic(t) = &self.shelf {
            self.tree.select(&format!("topic:{t}"));
        } else {
            self.tree.clear_selection();
        }
    }

    pub fn visible(&self) -> Vec<&Page> {
        self.refresh_visible();
        let cache = self.visible.borrow();
        cache.ids.iter().filter_map(|id| self.derived.index.get(id).map(|&i| &self.pages[i])).collect()
    }

    fn refresh_visible(&self) {
        let key = VisibleKey { pages_revision: self.derived.pages_revision, query: self.query.text.clone(), shelf: self.shelf.clone() };
        let cached = {
            let cache = self.visible.borrow();
            cache.key.as_ref() == Some(&key)
        };
        if cached {
            return;
        }
        let words = query_words(&self.query.text);
        let search_all_active = !words.is_empty() && !matches!(self.shelf, Shelf::Archived);
        let on_shelf = |p: &&Page| -> bool {
            if search_all_active {
                return !p.is_archived();
            }
            match &self.shelf {
                Shelf::All => !p.is_archived(),
                Shelf::Topic(t) => !p.is_archived() && p.topic == *t,
                Shelf::Archived => p.is_archived(),
            }
        };
        let mut scored: Vec<(usize, &Page)> = self
            .pages
            .iter()
            .zip(&self.derived.search)
            .filter(|(p, _)| on_shelf(p))
            .filter_map(|(p, text)| score(text, &words).map(|sc| (sc, p)))
            .collect();
        if !words.is_empty() {
            scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.updated_at.cmp(&a.1.updated_at)));
        }
        let mut cache = self.visible.borrow_mut();
        cache.key = Some(key);
        cache.ids = scored.into_iter().map(|(_, p)| p.id).collect();
    }
}

fn query_words(query: &str) -> Vec<String> {
    query.split_whitespace().map(str::to_lowercase).collect()
}

fn score(text: &SearchText, words: &[String]) -> Option<usize> {
    if words.is_empty() {
        return Some(0);
    }
    words.iter().try_fold(0, |acc, w| {
        let hit = if text.title.contains(w.as_str()) {
            6
        } else if text.topic_slug.contains(w.as_str()) || text.topic_label.contains(w.as_str()) {
            5
        } else if text.tags.iter().any(|t| t.contains(w.as_str())) {
            4
        } else if text.body.contains(w.as_str()) {
            2
        } else {
            return None;
        };
        Some(acc + hit)
    })
}

impl State {
    fn notebook_send(&self, op: NotebookOp) {
        if let Some(w) = &self.watcher {
            w.notebook(op);
        }
    }

    pub fn set_page_standing(&mut self, id: i64, standing: Standing, open_page: bool) {
        if let Some(page) = self.notebook.pages.iter_mut().find(|page| page.id == id) {
            page.standing = standing;
        }
        self.notebook.rebuild_derived();
        self.notebook.open = open_page.then_some(id);
        self.notebook.sync_tree();
        self.notebook_send(NotebookOp::SetStanding(id, standing));
    }

    pub fn try_leave_editor(&mut self) -> bool {
        let Some(ed) = self.notebook.editor.as_mut() else {
            return true;
        };
        if !ed.is_dirty() || ed.discard_confirm {
            self.notebook.editor = None;
            true
        } else {
            ed.discard_confirm = true;
            ed.preview = false;
            false
        }
    }

    pub fn notebook_new_page(&mut self) {
        if !self.try_leave_editor() {
            return;
        }
        let default_topic = match &self.notebook.shelf {
            Shelf::Topic(t) => Some(t.as_str()),
            _ => None,
        };
        self.notebook.open = None;
        self.notebook.delete_confirm = None;
        self.notebook.action_menu_open = false;
        self.notebook.editor = Some(Editor::blank(default_topic));
    }

    pub fn notebook_edit(&mut self, id: i64) {
        if self.notebook.editor.as_ref().is_some_and(|e| e.id == Some(id)) {
            return;
        }
        if !self.try_leave_editor() {
            return;
        }
        if let Some(page) = self.notebook.page(id).cloned() {
            self.notebook.editor = Some(Editor::from_page(&page));
            self.notebook.delete_confirm = None;
            self.notebook.action_menu_open = false;
        }
    }

    pub fn notebook_open_page(&mut self, id: i64) {
        if !self.try_leave_editor() {
            return;
        }
        self.notebook.open = Some(id);
        self.notebook.editor = None;
        self.notebook.delete_confirm = None;
        self.notebook.action_menu_open = false;
        if let Some(page) = self.notebook.page(id).cloned()
            && !page.is_archived()
        {
            self.notebook.tree.expand_to(&format!("page:{id}"));
        }
        self.notebook.sync_tree_selection();
    }

    pub fn open_notebook_page_from_anywhere(&mut self, id: i64) {
        self.nav.open = None;
        self.nav.tab = crate::Tab::Notebook;
        self.notebook_open_page(id);
    }

    pub fn flag_update_for_notebook(&mut self, update_id: i64) {
        self.review_statuses.insert(update_id, feeder_core::FeedReviewStatus::Queued);
        self.notebook_send(NotebookOp::FlagUpdate(update_id));
        let project_id = self.feed.iter().chain(&self.timeline).chain(&self.search.hits).find(|u| u.id == update_id).map(|u| u.project_id);
        self.push_toast(
            "flagged-for-notebook",
            ToastItem {
                title: "Flagged for Library".into(),
                description: Some("Curator turns it into a note when you review.".into()),
                kind: ToastKind::Flagged { project_id },
            },
            Some(5.0),
        );
    }

    pub fn open_flag_review(&mut self, project_id: Option<i64>, tx: &mut Tx) {
        match project_id {
            Some(id) => self.start_project_curator(id, tx),
            None => self.open_curator(tx),
        }
    }

    pub fn open_flag_for_update(&self, update_id: i64) -> bool {
        self.notebook.gardener.open_flags.iter().any(|f| f.source_update_id == Some(update_id))
    }

    pub fn notebook_toggle_task(&mut self, page_id: i64, task_index: usize, checked: bool) {
        if let Some(page) = self.notebook.pages.iter_mut().find(|p| p.id == page_id)
            && let Some(updated) = toggle_markdown_task(&page.body, task_index, checked)
        {
            page.body = updated;
            page.updated_at = crate::now_ms();
        }
        self.notebook.rebuild_derived();
        self.notebook_send(NotebookOp::ToggleTask(page_id, task_index, checked));
    }

    fn notebook_select_tree_node(&mut self, id: &str) {
        if let Some(slug) = id.strip_prefix("topic:") {
            if !self.try_leave_editor() {
                return;
            }
            self.notebook.shelf = Shelf::Topic(slug.to_string());
            self.notebook.open = None;
            self.notebook.editor = None;
            self.notebook.delete_confirm = None;
            self.notebook.action_menu_open = false;
            self.notebook.sync_tree_selection();
        } else if let Some(pid) = id.strip_prefix("page:").and_then(|s| s.parse::<i64>().ok()) {
            self.notebook_open_page(pid);
        }
    }

    pub fn notebook_start_capture(&mut self, tx: &mut Tx) {
        self.nav.tab = crate::Tab::Notebook;
        self.nav.open = None;
        self.dismiss_menus();
        if self.notebook.capture.is_none() {
            self.notebook.capture = Some(CaptureEditor::default());
        }
        tx.focus_when_shown("nb-capture-text", false);
    }

    pub fn notebook_capture_save(&mut self) {
        let Some(capture) = self.notebook.capture.as_mut() else { return };
        let draft =
            match PageDraft::from_capture(&capture.url.text, Some(&capture.author.text), Some(&capture.title.text), &capture.text.text)
                .checked()
            {
                Ok(draft) => draft,
                Err(error) => {
                    capture.error = Some(crate::prose::capitalize_first(&error.to_string().replace('`', "")));
                    return;
                }
            };
        let title = draft.title.clone();
        self.notebook.capture = None;
        self.notebook.pending_open_created = true;
        self.notebook_send(NotebookOp::Create(draft));
        self.notebook.sync_tree_selection();
        self.push_toast(
            "notebook-captured",
            ToastItem {
                title: format!("Captured \"{title}\""),
                description: Some("In the Library · captured".into()),
                kind: ToastKind::Info,
            },
            Some(2.5),
        );
    }

    pub fn notebook_save(&mut self) {
        let Some(editor) = self.notebook.editor.as_mut() else { return };
        let draft = match editor.draft().checked() {
            Ok(d) => d,
            Err(e) => {
                editor.error = Some(crate::prose::capitalize_first(&e.to_string().replace('`', "")));
                return;
            }
        };
        let (title, id) = (draft.title.clone(), editor.id);
        match id {
            Some(id) => {
                if let Some(page) = self.notebook.pages.iter_mut().find(|p| p.id == id) {
                    page.title.clone_from(&draft.title);
                    page.body.clone_from(&draft.body);
                    page.kind = draft.kind;
                    page.tags.clone_from(&draft.tags);
                    if let Some(topic) = &draft.topic {
                        page.topic.clone_from(topic);
                    }
                    page.updated_at = crate::now_ms();
                }
                self.notebook.rebuild_derived();
                self.notebook_send(NotebookOp::Revise(id, draft));
                self.notebook.open = Some(id);
                self.notebook.sync_tree();
            }
            None => {
                if self.notebook.shelf == Shelf::Archived {
                    self.notebook.shelf = Shelf::All;
                }
                self.notebook.pending_open_created = true;
                self.notebook_send(NotebookOp::Create(draft));
                self.notebook.sync_tree_selection();
            }
        }
        self.notebook.editor = None;
        let verb = if id.is_some() { "Saved" } else { "Created" };
        self.push_toast(
            "notebook-saved",
            ToastItem { title: format!("{verb} \"{title}\""), description: None, kind: ToastKind::Info },
            Some(2.5),
        );
    }

    pub fn notebook_escape(&mut self) -> bool {
        if self.notebook.capture.take().is_some() {
            return true;
        }
        if self.notebook.action_menu_open {
            self.notebook.action_menu_open = false;
            return true;
        }
        if let Some(ed) = self.notebook.editor.as_mut()
            && ed.topic_open
        {
            ed.topic_open = false;
            return true;
        }
        if self.notebook.editor.is_some() {
            let _ = self.try_leave_editor();
            self.notebook.sync_tree_selection();
            return true;
        }
        let nb = &mut self.notebook;
        if nb.delete_confirm.take().is_some() || nb.open.take().is_some() {
            nb.sync_tree_selection();
            return true;
        }
        if !nb.query.text.is_empty() {
            nb.query = TextEdit::new("");
            nb.apply_tree_filter();
            return true;
        }
        false
    }

    pub(crate) fn notebook_shelf(&mut self, shelf: Shelf) {
        if !self.try_leave_editor() {
            return;
        }
        self.notebook.shelf = shelf;
        self.notebook.open = None;
        self.notebook.editor = None;
        self.notebook.delete_confirm = None;
        self.notebook.action_menu_open = false;
        self.curator.close_picker();
        self.notebook.sync_tree_selection();
    }
}

fn editor_field(s: &mut State, pick: fn(&mut Editor) -> &mut TextEdit) -> &mut TextEdit {
    match s.notebook.editor.as_mut() {
        Some(ed) => pick(ed),
        None => &mut s.scratch_edit,
    }
}

mod markdown;
mod patterns;

use markdown::{markdown_decorations, parse_ordered_prefix};
pub(crate) use markdown::{render_article_markdown, render_live_markdown};
use patterns::{pattern_banner, pattern_tile, topic_slot};

pub fn view(s: &State, p: &Palette, k: &Kit, inset: f32, reduced_motion: bool, layer: &mut Vec<El>) -> El {
    let nb = &s.notebook;
    let body = if let Some(editor) = &nb.editor {
        editor_view(nb, editor, p, k, layer)
    } else if let Some(page) = nb.open.and_then(|id| nb.page(id)) {
        page_view(s, page, p, k, layer)
    } else {
        index_view(s, p, k)
    };

    let scroll_key = match (&nb.editor, nb.open, &nb.shelf) {
        (Some(_), _, _) => "notebook-scroll-editor".to_string(),
        (None, Some(id), _) => format!("notebook-scroll-page-{id}"),
        (None, None, Shelf::All) => "notebook-scroll-all".to_string(),
        (None, None, Shelf::Topic(t)) => format!("notebook-scroll-topic-{t}"),
        (None, None, Shelf::Archived) => "notebook-scroll-archived".to_string(),
    };
    let viewport = col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(col().w_full().items_center().px(INDEX_PAD).pt(24.0).pb(80.0).child(body))
        .scroll(ScrollSpec { stick_bottom: false })
        .scroll_edge_fade(16.0);
    let scroll_area =
        scroll_bar(k, "notebook-scroll-area", &scroll_key, viewport).w_full().grow(1.0).min_h(0.0).transition(Transition::none());
    let reading = nb.open.is_some() || nb.editor.is_some();
    let main_area = col()
        .key("nb-main-area")
        .on_layout_tx(|s: &mut State, r, tx| {
            if r[2] > 0.0 && (r[2] - s.notebook.main_w).abs() > 0.5 {
                s.notebook.main_w = r[2];
            } else {
                tx.live_only();
            }
        })
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .instant_changes()
        .child(scroll_area);

    let toolbar = Toolbar::new().leading(toolbar_breadcrumb(s, p, k)).trailing(crate::widgets::curator_button(s, p, k));
    if s.notebook.capture.is_some() {
        capture_sheet(s, p, k, layer);
    }

    SplitView::new(main_area)
        .sidebar(&s.feed_pane, |s: &mut State| &mut s.feed_pane, sidebar_view(s, p, k))
        .toolbar(toolbar)
        .titlebar_inset(inset)
        .frame_inset(style::PANE_INSET)
        .sidebar_toggle(SidebarToggle::new().in_header().past_lights(10.0))
        .sidebar_peek(SidebarPeek::new())
        .reduced_motion(reduced_motion)
        .build(&if reading { style::pane_kit(k, p) } else { style::open_pane_kit(k, p) })
}

pub(crate) const CRUMB_PAD: f32 = 10.0;

fn toolbar_breadcrumb(s: &State, p: &Palette, k: &Kit) -> El {
    const COMPACT_BREADCRUMB_WIDTH: f32 = 880.0;
    let nb = &s.notebook;
    let sep = || text("/").font(style::META).color(p.text_3).px(2.0);
    let crumb_btn = |key: &str, label: &str, active: bool| {
        let btn = Button::new(label.to_string())
            .variant(if active { ButtonVariant::Ghost } else { ButtonVariant::GhostMuted })
            .control_size(ControlSize::Small);
        btn.build(k).key(key.to_string())
    };

    let mut row_el = row().key("nb-breadcrumb").gap(2.0).center_y().shrink().min_w(0.0).instant_changes();
    if s.window_size[0] < COMPACT_BREADCRUMB_WIDTH {
        let library = if nb.editor.is_none() && nb.open.is_none() && nb.shelf == Shelf::All {
            text("Library").key("nb-bc-root").font(k.ty.ui_compact).color(p.text).pl(CRUMB_PAD)
        } else {
            crumb_btn("nb-bc-root", "Library", false).on_press(|s: &mut State| s.notebook_shelf(Shelf::All))
        };
        return row_el.child(library);
    }
    if let Some(ed) = &nb.editor {
        let title_crumb = if ed.title.text.trim().is_empty() {
            if ed.id.is_some() { "Edit note".to_string() } else { "New note".to_string() }
        } else {
            ed.title.text.trim().to_string()
        };
        row_el = row_el
            .child(crumb_btn("nb-bc-root", "Library", false).on_press(|s: &mut State| s.notebook_shelf(Shelf::All)))
            .child(sep())
            .child(text(title_crumb).font(k.ty.ui_compact).color(p.text).truncate().max_w(260.0).pl(CRUMB_PAD));
        return row_el;
    }

    if let Some(page) = nb.open.and_then(|id| nb.page(id)) {
        let slug = page.topic.clone();
        let t_label = topic_label(&slug).to_string();
        let target_shelf = if page.is_archived() { Shelf::Archived } else { Shelf::Topic(slug.clone()) };
        let parent_name = if page.is_archived() { "Archived".to_string() } else { t_label };
        return row_el
            .child(crumb_btn("nb-bc-root", "Library", false).on_press(|s: &mut State| s.notebook_shelf(Shelf::All)))
            .child(sep())
            .child(crumb_btn("nb-bc-topic", &parent_name, false).on_press(move |s: &mut State| s.notebook_shelf(target_shelf.clone())))
            .child(sep())
            .child(text(page.title.clone()).font(k.ty.ui_compact).color(p.text).truncate().max_w(260.0).shrink().min_w(0.0).pl(CRUMB_PAD));
    }

    match &nb.shelf {
        Shelf::All => row_el.child(text("Library").key("nb-bc-root").font(k.ty.ui_compact).color(p.text).pl(CRUMB_PAD)),
        Shelf::Topic(slug) => row_el
            .child(crumb_btn("nb-bc-root", "Library", false).on_press(|s: &mut State| s.notebook_shelf(Shelf::All)))
            .child(sep())
            .child(text(topic_label(slug).to_string()).font(k.ty.ui_compact).color(p.text).truncate().pl(CRUMB_PAD)),
        Shelf::Archived => row_el
            .child(crumb_btn("nb-bc-root", "Library", false).on_press(|s: &mut State| s.notebook_shelf(Shelf::All)))
            .child(sep())
            .child(text("Archived").font(k.ty.ui_compact).color(p.text).pl(CRUMB_PAD)),
    }
}

fn sidebar_view(s: &State, p: &Palette, k: &Kit) -> El {
    let nb = &s.notebook;
    let current_count = nb.current().count();
    let topics = nb.topics();
    let archived_count = nb.pages.iter().filter(|pg| pg.is_archived()).count();
    let query = nb.query.text.trim().to_string();

    let mut search_input = TextInput::new(&nb.query)
        .placeholder("Search library")
        .label("Search the library")
        .leading_icon(k.glyph.search)
        .width(None)
        .on_edit(|s: &mut State| &mut s.notebook.query)
        .on_change(|s: &mut State, _| s.notebook.apply_tree_filter())
        .on_action(|s: &mut State, _| {
            s.notebook.query = TextEdit::new("");
            s.notebook.apply_tree_filter();
        })
        .on_key(|s: &mut State, e: &KeyEvent, _| matches!(e.key, Key::Escape) && s.notebook_escape());
    if !nb.query.text.is_empty() {
        search_input = search_input.clear_button();
    }
    let search = search_input.build(k).key("nb-search");

    let new_row = SidebarRow::new("New Note").icon(&PLUS_ICON).on_select(|s: &mut State, _| s.notebook_new_page()).build(k).key("nb-new");

    let all_selected = nb.editor.is_none() && nb.open.is_none() && nb.shelf == Shelf::All;
    let all_row = SidebarRow::new("All Notes")
        .icon(&NOTES_ICON)
        .badge(current_count.to_string())
        .selected(all_selected)
        .on_select(|s: &mut State, _| s.notebook_shelf(Shelf::All))
        .build(k)
        .key("nb-shelf-all");

    let header = col().key("nb-sidebar-header").w_full().px(10.0).pt(4.0).pb(8.0).gap(8.0).child(search).child(
        col()
            .w_full()
            .gap(2.0)
            .role("list")
            .label("Library")
            .child(
                SidebarRow::new("Capture")
                    .icon(&CAPTURE_ICON)
                    .on_select(|s: &mut State, tx: &mut Tx| s.notebook_start_capture(tx))
                    .build(k)
                    .key("nb-capture"),
            )
            .child(new_row)
            .child(all_row),
    );

    let mut topics_head = SidebarHeader::new("Categories");
    if !topics.is_empty() {
        topics_head = topics_head.count(topics.len());
    }

    let mut sb = col()
        .key("nb-sidebar")
        .w_full()
        .h_full()
        .min_h(0.0)
        .pb(crate::widgets::SETTINGS_CORNER_H)
        .instant_changes()
        .child(crate::widgets::app_nav(s, k))
        .child(header)
        .child(el().w_full().px(8.0).child(topics_head.build(&style::section_kit(k, p))));

    if nb.tree.is_empty() {
        sb = sb.child(
            col()
                .w_full()
                .grow(1.0)
                .px(16.0)
                .py(12.0)
                .child(text("Categories appear as you or agents add notes.").font(style::META).color(p.text_3).wrap()),
        );
    } else {
        let q = query.clone();
        let mut tree_style = TreeStyle::from_kit(k).chevron_only_folders(true).guides_on_hover(0.55);
        tree_style.row_height = 26.0;
        let tree_el = Tree::new(|s: &State| &s.notebook.tree, |s: &mut State| &mut s.notebook.tree, NavNode::label)
            .name("Library categories")
            .style(tree_style)
            .row(move |node, _row: &TreeRow| match node {
                NavNode::Topic { label, count, .. } => {
                    let mut item = TreeItem::new(label).badge(count.to_string());
                    if !q.is_empty() {
                        item = item.highlight(&q);
                    }
                    item
                }
                NavNode::Page { title, .. } => {
                    let mut item = TreeItem::new(title);
                    if !q.is_empty() {
                        item = item.highlight(&q);
                    }
                    item
                }
            })
            .on_select(|s: &mut State, id, _| s.notebook_select_tree_node(id))
            .on_open(|s: &mut State, id, _| s.notebook_select_tree_node(id))
            .build(s, k)
            .grow(1.0)
            .min_h(0.0)
            .px(6.0);
        sb = sb.child(tree_el);
    }

    if archived_count > 0 {
        let arch_selected = nb.editor.is_none() && nb.open.is_none() && nb.shelf == Shelf::Archived;
        let footer = col().key("nb-sidebar-footer").w_full().px(8.0).py(8.0).gap(6.0).child(Divider::horizontal().build(k)).child(
            SidebarRow::new("Archived")
                .badge(archived_count.to_string())
                .selected(arch_selected)
                .on_select(|s: &mut State, _| s.notebook_shelf(Shelf::Archived))
                .build(k)
                .key("nb-shelf-archived"),
        );
        sb = sb.child(footer);
    }
    sb
}

fn index_view(s: &State, p: &Palette, k: &Kit) -> El {
    let nb = &s.notebook;
    if nb.pages.is_empty() && s.loaded {
        return col().w_full().max_w(INDEX_MAX_W).child(empty_notebook(s, p, k));
    }

    let searching = !nb.query.text.trim().is_empty() && !matches!(nb.shelf, Shelf::Archived);
    let heading = if searching {
        "Search results".to_string()
    } else {
        match &nb.shelf {
            Shelf::All => "Library".to_string(),
            Shelf::Topic(slug) => topic_label(slug).to_string(),
            Shelf::Archived => "Archived".to_string(),
        }
    };

    let pages = nb.visible();

    let header = col().key("nb-header").w_full().pb(24.0).child(text(heading).font(style::DISPLAY).color(p.text));

    let mut list = col().key("nb-index").w_full();
    if pages.is_empty() {
        let question = nb.query.text.trim().to_string();
        let heading = if question.is_empty() { "No matching notes".to_string() } else { format!("No notes match “{question}”") };
        let mut empty = col().w_full().max_w(INDEX_MAX_W).py(32.0).gap(14.0).child(text(heading).font(style::NAME).color(p.text_2));
        if let (false, Some(agent)) = (question.is_empty(), crate::curator_settings::selected(s)) {
            empty = empty.child(ask_curator_card(s, &question, agent, p, k));
        }
        list = list.child(empty);
    } else if !searching && let Shelf::Topic(topic) = &nb.shelf {
        list = list.child(card_grid(s, &pages, topic_slot(topic), p));
    } else {
        let mut groups: Vec<(&str, Vec<&Page>)> = Vec::new();
        for page in pages {
            match groups.iter_mut().find(|(topic, _)| *topic == page.topic.as_str()) {
                Some((_, members)) => members.push(page),
                None => groups.push((page.topic.as_str(), vec![page])),
            }
        }
        for (i, (topic, members)) in groups.into_iter().enumerate() {
            let slug = topic.to_string();
            let heading = row()
                .key(format!("nb-group-head-{topic}"))
                .role("button")
                .label(format!("Open category {}", topic_label(topic)))
                .focusable(true)
                .center_y()
                .pb(12.0)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State| s.notebook_shelf(Shelf::Topic(slug.clone())))
                .child(text(topic_label(topic).to_string()).font(style::SECTION_TITLE).color(p.text));
            list = list.child(
                col().key(format!("nb-group-{topic}")).w_full().pt(if i == 0 { 0.0 } else { 32.0 }).child(heading).child(card_grid(
                    s,
                    &members,
                    topic_slot(topic),
                    p,
                )),
            );
        }
    }

    col().w_full().child(header).child(list)
}

fn card_grid(s: &State, pages: &[&Page], rank: usize, p: &Palette) -> El {
    let main_w = if s.notebook.main_w > 0.0 { s.notebook.main_w } else { (s.window_size[0] - 240.0).max(320.0) };
    let avail = (main_w - INDEX_PAD * 2.0).max(200.0);
    let cols = (((avail + CARD_GAP) / (style::CARD_MIN_W + CARD_GAP)).floor() as usize).max(1);
    let card_w = ((avail - CARD_GAP * (cols - 1) as f32) / cols as f32).floor();
    let mut grid = col().w_full().gap(CARD_GAP);
    for chunk in pages.chunks(cols) {
        let mut line = row().w_full().gap(CARD_GAP);
        for page in chunk {
            line = line.child(index_card(s, page, rank, p).w(card_w));
        }
        grid = grid.child(line);
    }
    grid
}

fn index_card(s: &State, page: &Page, rank: usize, p: &Palette) -> El {
    let id = page.id;
    let info = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .pt(1.0)
        .pr(8.0)
        .child(text(page.title.clone()).font(style::NAME).color(p.text).w_full().h(style::NAME.line_height * 2.0).wrap().max_lines(2))
        .child(text(page.preview(240)).font(style::META).color(p.text_2).w_full().h(style::META.line_height * 2.0).max_lines(2))
        .child(text(ago(page.updated_at, s.now)).font(style::META).color(p.text_3));
    row()
        .key(format!("nb-page-{id}"))
        .role("button")
        .label(page.title.clone())
        .focusable(true)
        .min_w(0.0)
        .h(CARD_H)
        .padding(CARD_PAD)
        .gap(14.0)
        .radius(14.0)
        .fill(p.card)
        .border(1.0, p.hairline)
        .hover(p.hover)
        .cursor(Cursor::Pointer)
        .press_scale(0.985)
        .on_press(move |s: &mut State| s.notebook_open_page(id))
        .child(pattern_tile(&page.topic, rank, p.dark))
        .child(info)
}

fn page_view(s: &State, page: &Page, p: &Palette, k: &Kit, layer: &mut Vec<El>) -> El {
    let id = page.id;
    let copied = s.is_copied(CopyTarget::NotebookPage(id));

    let copy_btn = Button::new(if copied { "Copied" } else { "Copy" })
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .help("Copy note as Markdown")
        .on_press_tx(move |s: &mut State, tx: &mut Tx| {
            let markdown = s.notebook.page(id).map(|page| {
                let project = page.project_id.and_then(|pid| s.summary(pid)).map(|sum| sum.project.name.clone());
                page.to_markdown(project.as_deref(), s.now)
            });
            if let Some(markdown) = markdown {
                tx.copy(markdown);
                s.mark_copied(CopyTarget::NotebookPage(id));
            }
        })
        .build(k)
        .key("nb-copy");

    let edit_btn = Button::new("Edit")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Regular)
        .on_press(move |s: &mut State| s.notebook_edit(id))
        .build(k)
        .key("nb-edit");

    let page_title = page.title.clone();
    let (archive_label, standing) =
        if page.is_archived() { ("Restore Note", Standing::Current) } else { ("Archive Note", Standing::Archived) };
    let more_trigger = row()
        .key("nb-more-btn")
        .role("button")
        .label("Note actions")
        .focusable(true)
        .size(28.0, 24.0)
        .center()
        .radius(6.0)
        .hover(k.c.hover)
        .fill(if s.notebook.action_menu_open { k.c.pressed } else { Color::TRANSPARENT })
        .cursor(Cursor::Pointer)
        .on_press(|s: &mut State| s.notebook.action_menu_open = !s.notebook.action_menu_open)
        .child(icon(&MORE_ICON, 15.0).color(k.c.icon_muted));

    let more_menu = Menu::new("nb-page-menu")
        .trigger(more_trigger)
        .open(s.notebook.action_menu_open)
        .placement(Placement::BottomEnd)
        .min_width(180.0)
        .on_close(|s: &mut State| s.notebook.action_menu_open = false)
        .item(MenuItem::new(archive_label).on_select(move |s: &mut State| {
            s.notebook.action_menu_open = false;
            s.set_page_standing(id, standing, false);
            if standing == Standing::Archived {
                s.push_toast(
                    "notebook-archived",
                    ToastItem {
                        title: format!("Archived \"{page_title}\""),
                        description: None,
                        kind: ToastKind::UndoNoteArchive { page_id: id, was_archived: false },
                    },
                    Some(5.0),
                );
            }
        }))
        .separator()
        .item(MenuItem::new("Delete Note…").danger(true).on_select(move |s: &mut State| {
            s.notebook.action_menu_open = false;
            s.notebook.delete_confirm = Some(id);
        }))
        .build(k, layer);

    let actions = row().gap(6.0).center_y().child(copy_btn).child(edit_btn).child(more_menu);

    let top_bar = row().w_full().pb(20.0).center_y().child(rune::spacer()).child(actions);

    let banner = pattern_banner(&page.topic, topic_slot(&page.topic), p.dark).mb(28.0);
    let mut doc = col().key(format!("nb-sheet-{id}")).w_full().max_w(DOC_MAX_W).transition(Transition::none()).child(top_bar).child(banner);

    if s.notebook.delete_confirm == Some(id) {
        let confirm = row()
            .key("nb-delete-confirm")
            .w_full()
            .mb(18.0)
            .px(14.0)
            .py(10.0)
            .gap(10.0)
            .center_y()
            .radius(8.0)
            .fill(k.c.layer_01)
            .border(1.0, k.c.danger.border)
            .child(text("Delete this note permanently?").font(style::BODY).color(p.text))
            .child(rune::spacer())
            .child(
                Button::new("Keep")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut State| s.notebook.delete_confirm = None)
                    .build(k),
            )
            .child(
                Button::new("Delete Note")
                    .variant(ButtonVariant::Danger)
                    .control_size(ControlSize::Regular)
                    .on_press(move |s: &mut State| {
                        s.notebook_send(NotebookOp::Delete(id));
                        s.notebook.pages.retain(|p| p.id != id);
                        s.notebook.rebuild_derived();
                        s.notebook.delete_confirm = None;
                        s.notebook.open = None;
                        s.notebook.sync_tree();
                    })
                    .build(k),
            );
        doc = doc.child(confirm);
    }

    let mut title_line = col().w_full().gap(8.0).child(text(page.title.clone()).font(style::TITLE).color(p.text).wrap());
    if page.is_archived() {
        title_line = title_line.child(row().child(Badge::new("Archived").variant(BadgeVariant::Neutral).standard().build(k)));
    }
    doc = doc.child(title_line);

    let topic_slug = page.topic.clone();
    let topic_pill = row()
        .key("nb-prop-topic")
        .role("button")
        .label(format!("Open category {}", topic_label(&topic_slug)))
        .h(22.0)
        .px(8.0)
        .center_y()
        .radius(6.0)
        .fill(k.c.layer_02)
        .hover(k.c.hover)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State| s.notebook_shelf(Shelf::Topic(topic_slug.clone())))
        .child(text(topic_label(&page.topic).to_string()).font(style::META).color(p.text));

    let revised = if page.revision > 1 {
        format!("rev {} · updated {}", page.revision, ago(page.updated_at, s.now))
    } else {
        ago(page.created_at, s.now)
    };

    let meta =
        row().key("nb-meta").w_full().mt(12.0).gap(8.0).center_y().child(topic_pill).child(text(revised).font(style::META).color(p.text_3));
    doc = doc.child(meta);

    doc = doc.child(
        memo(format!("nb-body-{id}"), (page.revision, page.updated_at, p.dark), || render_article_markdown(&page.body, Some(id), p, k))
            .mt(28.0),
    );

    let backlinks = s.notebook.backlinks(id);
    if !backlinks.is_empty() {
        doc = doc.child(Divider::horizontal().build(k).mt(36.0)).child(page_list("Linked from", "nb-backlink", &backlinks, p, k));
    }
    let related: Vec<&Page> = s.notebook.related(id).into_iter().filter(|r| !backlinks.iter().any(|b| b.id == r.id)).collect();
    if !related.is_empty() {
        if backlinks.is_empty() {
            doc = doc.child(Divider::horizontal().build(k).mt(36.0));
        }
        doc = doc.child(page_list("Related", "nb-related", &related, p, k));
    }

    doc
}

fn ask_curator_card(s: &State, question: &str, agent: feeder_core::gardener::Backend, p: &Palette, k: &Kit) -> El {
    let q = question.to_string();
    row()
        .key("nb-ask-curator")
        .role("button")
        .label(format!("Ask Curator: {question}"))
        .focusable(true)
        .focus_ring(2.0, 0.0, k.c.border_focus)
        .w_full()
        .gap(12.0)
        .px(14.0)
        .py(12.0)
        .center_y()
        .radius(10.0)
        .fill(p.card)
        .border(1.0, p.hairline)
        .hover(p.hover)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State| s.ask_curator(q.clone()))
        .child(agents::mark(agent.label(), p, 16.0, s.agent_icon(agent.label())))
        .child(col().grow(1.0).min_w(0.0).gap(2.0).child(text("Ask Curator").font(style::NAME).color(p.text)).child(
            text(format!("“{question}” · answers from your notes with {}", agent.label())).font(style::META).color(p.text_2).truncate(),
        ))
        .child(icon(&crate::curator_chat::SEND_ICON, 14.0).color(p.text_3).a11y_hidden())
}

fn page_list(title: &str, key: &str, pages: &[&Page], p: &Palette, k: &Kit) -> El {
    let mut list = col().w_full().mt(36.0).gap(4.0).child(text(title.to_string()).font(style::HEADING).color(p.text_2).mb(6.0));
    for r in pages {
        let rid = r.id;
        let mut row_item = row()
            .key(format!("{key}-{rid}"))
            .role("button")
            .label(r.title.clone())
            .w_full()
            .px(8.0)
            .py(8.0)
            .gap(10.0)
            .center_y()
            .radius(6.0)
            .hover(p.hover)
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State| s.notebook_open_page(rid));
        row_item = row_item
            .child(text(r.title.clone()).font(style::NAME).color(p.text).truncate().grow(1.0).min_w(0.0))
            .child(Badge::new(topic_label(&r.topic)).variant(BadgeVariant::Subtle).build(k));
        list = list.child(row_item);
    }
    list
}

fn link_index(pages: &[Page]) -> (HashMap<i64, Vec<i64>>, HashMap<i64, Vec<i64>>) {
    let current: Vec<usize> = pages.iter().enumerate().filter(|(_, p)| !p.is_archived()).map(|(i, _)| i).collect();
    let positions: HashMap<i64, usize> = pages.iter().enumerate().map(|(i, p)| (p.id, i)).collect();
    let mut outbound: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut inbound: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut by_topic: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut by_tag: HashMap<&str, Vec<usize>> = HashMap::new();
    for &i in &current {
        let page = &pages[i];
        by_topic.entry(page.topic.as_str()).or_default().push(i);
        for tag in &page.tags {
            by_tag.entry(tag.as_str()).or_default().push(i);
        }
    }
    for (i, page) in pages.iter().enumerate() {
        for id in linked_ids(&page.body) {
            let Some(&j) = positions.get(&id) else { continue };
            if j == i {
                continue;
            }
            push_once(outbound.entry(i).or_default(), j);
            if !page.is_archived() {
                push_once(inbound.entry(j).or_default(), i);
            }
        }
    }

    let mut backlinks: HashMap<i64, Vec<i64>> = HashMap::new();
    for (target, sources) in &inbound {
        let mut ordered = sources.clone();
        ordered.sort_by_key(|&i| std::cmp::Reverse(pages[i].updated_at));
        backlinks.insert(pages[*target].id, ordered.into_iter().map(|i| pages[i].id).collect());
    }

    let mut related: HashMap<i64, Vec<i64>> = HashMap::new();
    for (i, page) in pages.iter().enumerate() {
        let mut candidates: Vec<usize> = Vec::new();
        for j in by_topic.get(page.topic.as_str()).into_iter().flatten() {
            push_once(&mut candidates, *j);
        }
        for tag in &page.tags {
            for j in by_tag.get(tag.as_str()).into_iter().flatten() {
                push_once(&mut candidates, *j);
            }
        }
        for j in outbound.get(&i).into_iter().flatten().chain(inbound.get(&i).into_iter().flatten()) {
            if !pages[*j].is_archived() {
                push_once(&mut candidates, *j);
            }
        }
        let mut scored: Vec<(usize, usize)> = candidates
            .into_iter()
            .filter(|&j| j != i)
            .filter_map(|j| {
                let linked = usize::from(
                    outbound.get(&i).is_some_and(|ids| ids.contains(&j)) || inbound.get(&i).is_some_and(|ids| ids.contains(&j)),
                );
                let shared_tags = pages[j].tags.iter().filter(|t| page.tags.contains(t)).count();
                let same_topic = usize::from(pages[j].topic == page.topic);
                let score = linked * 10 + shared_tags * 3 + same_topic;
                (score > 0).then_some((score, j))
            })
            .collect();
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then(pages[b.1].helped.cmp(&pages[a.1].helped))
                .then(pages[b.1].updated_at.cmp(&pages[a.1].updated_at))
                .then(a.1.cmp(&b.1))
        });
        let ids: Vec<i64> = scored.into_iter().take(3).map(|(_, j)| pages[j].id).collect();
        if !ids.is_empty() {
            related.insert(page.id, ids);
        }
    }
    (backlinks, related)
}

fn push_once(items: &mut Vec<usize>, item: usize) {
    if !items.contains(&item) {
        items.push(item);
    }
}

fn linked_ids(body: &str) -> Vec<i64> {
    const PREFIX: &str = "feeder://";
    let mut ids = Vec::new();
    for (at, _) in body.match_indices(PREFIX) {
        let rest = &body[at + PREFIX.len()..];
        let Some(rest) = ["notebook/", "library/"].iter().find_map(|p| rest.strip_prefix(*p)) else { continue };
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0
            && let Ok(id) = rest[..digits].parse::<i64>()
        {
            ids.push(id);
        }
    }
    ids.sort_unstable();
    ids.dedup();
    ids
}

#[cfg(test)]
fn links_to(body: &str, id: i64) -> bool {
    linked_ids(body).contains(&id)
}

#[derive(Clone, Copy)]
enum MdAction {
    Heading(usize),
    Wrap(&'static str, &'static str, &'static str),
    Link,
    LinePrefix(&'static str),
    Callout,
    CodeBlock,
    Table,
    Rule,
}

fn capture_sheet(s: &State, p: &Palette, k: &Kit, layer: &mut Vec<El>) {
    let Some(capture) = s.notebook.capture.as_ref() else { return };
    let field = |label: &str, input: El| -> El {
        col().w_full().gap(5.0).child(text(label.to_string()).font(style::LABEL).color(p.text_3)).child(input)
    };
    let url = text_input(&capture.url, style::CONTROL)
        .key("nb-capture-url")
        .single_line()
        .w_full()
        .color(p.text)
        .placeholder("https://…", p.text_3)
        .caret(p.text, p.selection)
        .label("Source URL")
        .on_edit(|s: &mut State| s.notebook.capture.as_mut().map_or(&mut s.scratch_edit, |c| &mut c.url));
    let author = text_input(&capture.author, style::CONTROL)
        .key("nb-capture-author")
        .single_line()
        .w_full()
        .color(p.text)
        .placeholder("@handle or name", p.text_3)
        .caret(p.text, p.selection)
        .label("Author")
        .on_edit(|s: &mut State| s.notebook.capture.as_mut().map_or(&mut s.scratch_edit, |c| &mut c.author));
    let title = text_input(&capture.title, style::CONTROL)
        .key("nb-capture-title")
        .single_line()
        .w_full()
        .color(p.text)
        .placeholder("Optional title", p.text_3)
        .caret(p.text, p.selection)
        .label("Title")
        .on_edit(|s: &mut State| s.notebook.capture.as_mut().map_or(&mut s.scratch_edit, |c| &mut c.title));
    let text_el = auto_grow(
        text_input(&capture.text, style::BODY)
            .key("nb-capture-text")
            .w_full()
            .color(p.text)
            .placeholder("Paste the guide, post, or notes…", p.text_3)
            .caret(p.text, p.selection)
            .label("Captured text")
            .on_edit(|s: &mut State| s.notebook.capture.as_mut().map_or(&mut s.scratch_edit, |c| &mut c.text)),
        4,
        12,
    );
    let mut panel = col()
        .key("nb-capture-sheet")
        .role("dialog")
        .label("Capture")
        .w(560.0)
        .padding(22.0)
        .gap(14.0)
        .radius(14.0)
        .fill(p.card)
        .border(1.0, p.hairline)
        .shadow(18.0, 60.0, oklch(0.0, 0.0, 0.0).alpha(if p.dark { 0.5 } else { 0.18 }))
        .transition(Transition::scale(0.97).combined(Transition::opacity()))
        .modal(true, |s: &mut State| s.notebook.capture = None)
        .child(text("Capture").font(style::TITLE).color(p.text))
        .child(
            text("Keep the source with the idea. Save it now; refine it or turn it into a skill later.")
                .font(style::META)
                .color(p.text_3)
                .wrap(),
        )
        .child(field("Source URL", url))
        .child(
            row().w_full().gap(10.0).child(field("Author", author).grow(1.0).min_w(0.0)).child(field("Title", title).grow(1.0).min_w(0.0)),
        )
        .child(field("Text", text_el));
    if let Some(error) = &capture.error {
        panel = panel.child(text(error.clone()).font(style::META).color(k.c.danger.fg).wrap());
    }
    panel = panel.child(
        row()
            .w_full()
            .gap(8.0)
            .child(rune::spacer())
            .child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut State| s.notebook.capture = None)
                    .build(k)
                    .key("nb-capture-cancel"),
            )
            .child(
                Button::new("Save to Library")
                    .variant(ButtonVariant::Contrast)
                    .on_press(|s: &mut State| s.notebook_capture_save())
                    .build(k)
                    .key("nb-capture-save"),
            ),
    );
    layer.push(
        el().key("nb-capture-scrim")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .fill(p.scrim)
            .center()
            .transition(Transition::opacity())
            .child(panel),
    );
}

fn editor_view(nb: &Notebook, ed: &Editor, p: &Palette, k: &Kit, layer: &mut Vec<El>) -> El {
    let mode_toggle = SegmentedControl::new(&["Write", "Preview"], Some(usize::from(ed.preview)))
        .label("Editor mode")
        .fit()
        .on_pick(|s: &mut State, i: usize, _: &mut Tx| {
            if let Some(ed) = s.notebook.editor.as_mut() {
                ed.preview = i == 1;
            }
        })
        .build(k);

    let cancel = Button::new("Cancel")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .on_press(|s: &mut State| {
            let _ = s.try_leave_editor();
        })
        .build(k);

    let save = Button::new(if ed.id.is_some() { "Save" } else { "Save Note" })
        .variant(ButtonVariant::Contrast)
        .control_size(ControlSize::Regular)
        .on_press(|s: &mut State| s.notebook_save())
        .build(k);

    let mut topic_options: Vec<(String, TopicChoice)> = Vec::new();
    if ed.id.is_none() {
        let inferred = infer_topic(&ed.tags, &ed.title.text, &ed.body.text);
        topic_options.push((format!("Auto ({})", topic_label(&inferred)), TopicChoice::Auto));
    }
    for spec in CANONICAL_TOPICS {
        topic_options.push((spec.label.to_string(), TopicChoice::Selected(spec.slug.to_string())));
    }
    for ts in nb.topics() {
        if !CANONICAL_TOPICS.iter().any(|c| c.slug == ts.topic) {
            topic_options.push((ts.label.clone(), TopicChoice::Selected(ts.topic.clone())));
        }
    }
    if let TopicChoice::Selected(slug) = &ed.topic_choice
        && !topic_options.iter().any(|(_, c)| matches!(c, TopicChoice::Selected(s) if s == slug))
    {
        topic_options.push((topic_label(slug).to_string(), TopicChoice::Selected(slug.clone())));
    }
    topic_options.push(("New Category…".to_string(), TopicChoice::Custom));

    let option_labels: Vec<String> = topic_options.iter().map(|(l, _)| l.clone()).collect();
    let current_topic_label =
        topic_options.iter().find(|(_, choice)| *choice == ed.topic_choice).map_or_else(|| "New Category…".to_string(), |(l, _)| l.clone());

    let map_opts = topic_options.clone();
    let topic_select = Select::new("nb-ed-topic", &option_labels)
        .appearance(SelectAppearance::Inline)
        .width(190.0)
        .label("Category")
        .current(Some(&current_topic_label))
        .open(ed.topic_open)
        .placement(Placement::BottomStart)
        .on_toggle(|s: &mut State| {
            if let Some(ed) = s.notebook.editor.as_mut() {
                ed.topic_open = !ed.topic_open;
            }
        })
        .on_close(|s: &mut State| {
            if let Some(ed) = s.notebook.editor.as_mut() {
                ed.topic_open = false;
            }
        })
        .on_choose(move |s: &mut State, chosen: &str, _| {
            if let Some(ed) = s.notebook.editor.as_mut() {
                if let Some((_, choice)) = map_opts.iter().find(|(l, _)| l == chosen) {
                    ed.topic_choice = choice.clone();
                    if matches!(choice, TopicChoice::Custom) {
                        ed.topic_custom.focused = true;
                    }
                }
                ed.topic_open = false;
            }
        })
        .build(k, layer);

    let mut left_meta = row().gap(4.0).center_y().child(text("Category").font(style::META).color(p.text_3)).child(topic_select);
    if matches!(ed.topic_choice, TopicChoice::Custom) {
        left_meta = left_meta.child(
            text_input(&ed.topic_custom, style::META)
                .key("nb-f-topic-custom")
                .single_line()
                .w(150.0)
                .color(p.text)
                .placeholder("category name…", p.text_3)
                .caret(p.text, p.selection)
                .on_edit(|s: &mut State| editor_field(s, |ed| &mut ed.topic_custom))
                .on_submit(|s: &mut State, tx: &mut Tx| {
                    if let Some(ed) = s.notebook.editor.as_mut() {
                        ed.topic_custom.focused = false;
                        ed.title.focused = true;
                        tx.focus_when_shown("nb-f-title", false);
                    }
                })
                .on_input_key(|s: &mut State, e: &KeyEvent, _| editor_common_key(s, e)),
        );
    }

    let top_bar = row()
        .w_full()
        .pb(20.0)
        .gap(8.0)
        .center_y()
        .child(left_meta)
        .child(rune::spacer())
        .child(mode_toggle)
        .child(cancel.ml(4.0))
        .child(save);

    let title_el = if ed.preview {
        let heading = if ed.title.text.trim().is_empty() { "Untitled".to_string() } else { ed.title.text.trim().to_string() };
        text(heading).font(style::TITLE).color(p.text).wrap()
    } else {
        text_input(&ed.title, style::TITLE)
            .key("nb-f-title")
            .w_full()
            .color(p.text)
            .placeholder("Untitled", p.text_3)
            .caret(p.text, p.selection)
            .label("Note title")
            .on_edit(|s: &mut State| editor_field(s, |ed| &mut ed.title))
            .on_submit(|s: &mut State, tx: &mut Tx| {
                if let Some(ed) = s.notebook.editor.as_mut() {
                    ed.title.focused = false;
                    ed.body.focused = true;
                    tx.focus_when_shown("nb-f-body", false);
                }
            })
            .on_input_key(|s: &mut State, e: &KeyEvent, _| editor_common_key(s, e))
    };

    let mut page = col().key("nb-editor").w_full().max_w(DOC_MAX_W).transition(Transition::none()).child(top_bar);

    if ed.discard_confirm {
        page = page.child(
            row()
                .key("nb-discard-confirm")
                .w_full()
                .mb(16.0)
                .px(14.0)
                .py(10.0)
                .gap(10.0)
                .center_y()
                .radius(8.0)
                .fill(k.c.layer_01)
                .border(1.0, k.c.border_muted)
                .child(text("Discard unsaved changes?").font(style::BODY).color(p.text))
                .child(rune::spacer())
                .child(
                    Button::new("Keep Editing")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Regular)
                        .on_press(|s: &mut State| {
                            if let Some(ed) = s.notebook.editor.as_mut() {
                                ed.discard_confirm = false;
                            }
                        })
                        .build(k),
                )
                .child(
                    Button::new("Discard")
                        .variant(ButtonVariant::Danger)
                        .control_size(ControlSize::Regular)
                        .on_press(|s: &mut State| s.notebook.editor = None)
                        .build(k),
                ),
        );
    }

    page = page.child(title_el);

    if !ed.preview {
        page = page.child(format_toolbar(p, k).mt(14.0));
    }

    page = page.child(Divider::horizontal().build(k).mt(if ed.preview { 18.0 } else { 8.0 }));

    if let Some(err) = &ed.error {
        page = page.child(text(err.clone()).font(style::META).color(p.amber).wrap().mt(12.0));
    }

    let canvas = if ed.preview {
        if ed.body.text.trim().is_empty() {
            text("Nothing to preview yet.").font(style::PROSE).color(p.text_3).mt(24.0)
        } else {
            memo("nb-editor-preview", (&ed.body.text, p.dark), || render_article_markdown(&ed.body.text, None, p, k)).mt(22.0)
        }
    } else {
        let spans = ed.decorations(p, k);
        text_input(&ed.body, style::PROSE)
            .key("nb-f-body")
            .w_full()
            .min_h(420.0)
            .pt(18.0)
            .color(p.text)
            .placeholder("Start writing…", p.text_3)
            .caret(p.text, p.selection)
            .decorations(spans)
            .label("Note body")
            .on_edit(|s: &mut State| editor_field(s, |ed| &mut ed.body))
            .on_submit(|s: &mut State, _| smart_enter(s))
            .on_input_key(|s: &mut State, e: &KeyEvent, _| body_key(s, e))
    };

    let word_count = ed.body.text.split_whitespace().count();
    let footer = row()
        .w_full()
        .mt(24.0)
        .pt(12.0)
        .center_y()
        .child(text("⌘B bold · ⌘I italic · ⌘E code · ⌘K link · ⌘⇧P preview · ⌘S save").font(style::META).color(p.text_3))
        .child(rune::spacer())
        .child(text(if word_count == 1 { "1 word".to_string() } else { format!("{word_count} words") }).font(style::META).color(p.text_3));

    page.child(canvas).child(Divider::horizontal().build(k).mt(20.0)).child(footer)
}

fn format_toolbar(p: &Palette, k: &Kit) -> El {
    let tool = |key: &'static str, label: &'static str, help: &'static str, action: MdAction| {
        el().key(key)
            .role("button")
            .label(help)
            .focusable(false)
            .h(26.0)
            .px(7.0)
            .radius(5.0)
            .center()
            .hover(k.c.hover)
            .cursor(Cursor::Pointer)
            .on_press_tx(move |s: &mut State, tx: &mut Tx| {
                if let Some(ed) = s.notebook.editor.as_mut() {
                    ed.preview = false;
                    ed.title.focused = false;
                    ed.body.focused = true;
                    apply_md_action(&mut ed.body, action);
                    tx.focus_when_shown("nb-f-body", false);
                }
            })
            .child(text(label).font(style::META).color(p.text_2))
    };

    let sep = || el().w(1.0).h(14.0).mx(3.0).fill(p.hairline);

    row()
        .key("nb-md-toolbar")
        .w_full()
        .gap(2.0)
        .center_y()
        .flex_wrap()
        .child(tool("nb-fmt-h1", "H1", "Heading 1 (⌘1)", MdAction::Heading(1)))
        .child(tool("nb-fmt-h2", "H2", "Heading 2 (⌘2)", MdAction::Heading(2)))
        .child(tool("nb-fmt-h3", "H3", "Heading 3 (⌘3)", MdAction::Heading(3)))
        .child(sep())
        .child(tool("nb-fmt-b", "B", "Bold (⌘B)", MdAction::Wrap("**", "**", "bold")))
        .child(tool("nb-fmt-i", "I", "Italic (⌘I)", MdAction::Wrap("*", "*", "italic")))
        .child(tool("nb-fmt-code", "<>", "Inline code (⌘E)", MdAction::Wrap("`", "`", "code")))
        .child(tool("nb-fmt-link", "Link", "Insert link (⌘K)", MdAction::Link))
        .child(sep())
        .child(tool("nb-fmt-ul", "• List", "Bullet list", MdAction::LinePrefix("- ")))
        .child(tool("nb-fmt-ol", "1. List", "Numbered list", MdAction::LinePrefix("1. ")))
        .child(tool("nb-fmt-todo", "☐ Task", "Checklist item", MdAction::LinePrefix("- [ ] ")))
        .child(sep())
        .child(tool("nb-fmt-quote", "Quote", "Blockquote", MdAction::LinePrefix("> ")))
        .child(tool("nb-fmt-callout", "Callout", "Obsidian callout", MdAction::Callout))
        .child(tool("nb-fmt-fence", "Code", "Fenced code block", MdAction::CodeBlock))
        .child(tool("nb-fmt-table", "Table", "Markdown table", MdAction::Table))
        .child(tool("nb-fmt-rule", "—", "Horizontal divider", MdAction::Rule))
}

fn editor_common_key(s: &mut State, e: &KeyEvent) -> bool {
    if matches!(e.key, Key::Escape) {
        if let Some(ed) = s.notebook.editor.as_mut()
            && ed.topic_open
        {
            ed.topic_open = false;
        } else {
            let _ = s.try_leave_editor();
        }
        return true;
    }
    if (matches!(e.key, Key::Enter) && e.mods.cmd) || e.is_command('s') {
        s.notebook_save();
        return true;
    }
    false
}

fn body_key(s: &mut State, e: &KeyEvent) -> bool {
    if editor_common_key(s, e) {
        return true;
    }
    let Some(ed) = s.notebook.editor.as_mut() else {
        return false;
    };
    if e.is_command('b') {
        apply_md_action(&mut ed.body, MdAction::Wrap("**", "**", "bold"));
        return true;
    }
    if e.is_command('i') {
        apply_md_action(&mut ed.body, MdAction::Wrap("*", "*", "italic"));
        return true;
    }
    if e.is_command('e') {
        apply_md_action(&mut ed.body, MdAction::Wrap("`", "`", "code"));
        return true;
    }
    if e.is_command('k') {
        apply_md_action(&mut ed.body, MdAction::Link);
        return true;
    }
    if e.is_command('1') {
        apply_md_action(&mut ed.body, MdAction::Heading(1));
        return true;
    }
    if e.is_command('2') {
        apply_md_action(&mut ed.body, MdAction::Heading(2));
        return true;
    }
    if e.is_command('3') {
        apply_md_action(&mut ed.body, MdAction::Heading(3));
        return true;
    }
    if matches!(e.key, Key::Tab) && !e.mods.cmd && !e.mods.ctrl {
        indent_current_line(&mut ed.body, !e.mods.shift);
        return true;
    }
    false
}

fn smart_enter(s: &mut State) {
    let Some(ed) = s.notebook.editor.as_mut() else { return };
    smart_enter_edit(&mut ed.body);
}

fn smart_enter_edit(edit: &mut TextEdit) {
    let (start, end) = edit.range();
    if start != end {
        edit.insert("\n");
        return;
    }
    let line_idx = edit.line_of_byte(start);
    let line_range = edit.line_range(line_idx);
    let line = &edit.text[line_range.clone()];
    let before_caret = &edit.text[line_range.start..start];
    let indent_len = line.len() - line.trim_start_matches([' ', '\t']).len();
    let indent = &line[..indent_len];
    let rest = &line[indent_len..];

    let continuation = if rest.starts_with("- [ ] ") || rest.starts_with("- [x] ") || rest.starts_with("- [X] ") {
        Some((6usize, format!("{indent}- [ ] ")))
    } else if rest.starts_with("- ") {
        Some((2usize, format!("{indent}- ")))
    } else if rest.starts_with("* ") {
        Some((2usize, format!("{indent}* ")))
    } else if rest.starts_with("> ") {
        Some((2usize, format!("{indent}> ")))
    } else if let Some((prefix_len, next_num)) = parse_ordered_prefix(rest) {
        Some((prefix_len, format!("{indent}{next_num}. ")))
    } else {
        None
    };

    if let Some((marker_len, next_prefix)) = continuation {
        let marker_end = indent_len + marker_len;
        if before_caret.len() >= marker_end {
            if line[marker_end..].trim().is_empty() && start == line_range.end {
                let mut updated = edit.text.clone();
                updated.replace_range(line_range.start..line_range.end, "");
                edit.replace_text(updated);
                edit.set_caret(line_range.start);
                return;
            }
            edit.insert(&format!("\n{next_prefix}"));
            return;
        }
    }
    edit.insert("\n");
}

fn indent_current_line(edit: &mut TextEdit, indent: bool) {
    let (start, _) = edit.range();
    let line_idx = edit.line_of_byte(start);
    let line_range = edit.line_range(line_idx);
    let mut updated = edit.text.clone();
    if indent {
        updated.insert_str(line_range.start, "  ");
        edit.replace_text(updated);
        edit.set_caret(start + 2);
    } else if updated[line_range.clone()].starts_with("  ") {
        updated.replace_range(line_range.start..line_range.start + 2, "");
        edit.replace_text(updated);
        edit.set_caret(start.saturating_sub(2).max(line_range.start));
    } else if updated[line_range.clone()].starts_with('\t') {
        updated.replace_range(line_range.start..line_range.start + 1, "");
        edit.replace_text(updated);
        edit.set_caret(start.saturating_sub(1).max(line_range.start));
    }
}

fn apply_md_action(edit: &mut TextEdit, action: MdAction) {
    match action {
        MdAction::Wrap(before, after, placeholder) => {
            let (start, end) = edit.range();
            if start < end {
                let wrapped_around = edit.text.get(..start).is_some_and(|s| s.ends_with(before))
                    && edit.text.get(end..).is_some_and(|s| s.starts_with(after));
                if wrapped_around {
                    let inner = edit.text[start..end].to_string();
                    let mut updated = edit.text.clone();
                    updated.replace_range(start - before.len()..end + after.len(), &inner);
                    edit.replace_text(updated);
                    edit.set_selection(start - before.len(), start - before.len() + inner.len());
                    return;
                }
                let selected = edit.selected().to_string();
                let replacement = format!("{before}{selected}{after}");
                edit.insert(&replacement);
                edit.set_selection(start + before.len(), start + before.len() + selected.len());
            } else {
                let replacement = format!("{before}{placeholder}{after}");
                edit.insert(&replacement);
                edit.set_selection(start + before.len(), start + before.len() + placeholder.len());
            }
        }
        MdAction::Link => {
            let (start, end) = edit.range();
            if start < end {
                let selected = edit.selected().to_string();
                let replacement = format!("[{selected}](https://)");
                edit.insert(&replacement);
                let url_start = start + 1 + selected.len() + 2;
                edit.set_selection(url_start, url_start + "https://".len());
            } else {
                edit.insert("[link](https://)");
                edit.set_selection(start + 1, start + 5);
            }
        }
        MdAction::Heading(level) => {
            let (start, _) = edit.range();
            let line_idx = edit.line_of_byte(start);
            let line_range = edit.line_range(line_idx);
            let line = edit.text[line_range.clone()].to_string();
            let existing_hashes = line.bytes().take_while(|&b| b == b'#').count();
            let has_heading = existing_hashes > 0 && line[existing_hashes..].starts_with(' ');
            let target_prefix = format!("{} ", "#".repeat(level));
            let (new_line, delta): (String, isize) = if has_heading && existing_hashes == level {
                let stripped = &line[existing_hashes + 1..];
                (stripped.to_string(), -((existing_hashes + 1) as isize))
            } else if has_heading {
                let stripped = &line[existing_hashes + 1..];
                let old_len = existing_hashes + 1;
                (format!("{target_prefix}{stripped}"), target_prefix.len() as isize - old_len as isize)
            } else {
                (format!("{target_prefix}{line}"), target_prefix.len() as isize)
            };
            let mut updated = edit.text.clone();
            updated.replace_range(line_range.clone(), &new_line);
            edit.replace_text(updated);
            let next_caret = ((start as isize + delta).max(line_range.start as isize) as usize).min(edit.text.len());
            edit.set_caret(next_caret);
        }
        MdAction::LinePrefix(prefix) => {
            let (start, _) = edit.range();
            let line_idx = edit.line_of_byte(start);
            let line_range = edit.line_range(line_idx);
            let line = edit.text[line_range.clone()].to_string();
            let (new_line, delta): (String, isize) = if let Some(rest) = line.strip_prefix(prefix) {
                (rest.to_string(), -(prefix.len() as isize))
            } else {
                (format!("{prefix}{line}"), prefix.len() as isize)
            };
            let mut updated = edit.text.clone();
            updated.replace_range(line_range.clone(), &new_line);
            edit.replace_text(updated);
            let next_caret = ((start as isize + delta).max(line_range.start as isize) as usize).min(edit.text.len());
            edit.set_caret(next_caret);
        }
        MdAction::Callout => {
            let (start, _) = edit.range();
            let lead = if start == 0 || edit.text[..start].ends_with('\n') { "" } else { "\n\n" };
            let snippet = format!("{lead}> [!tip]\n> ");
            edit.insert(&snippet);
        }
        MdAction::CodeBlock => {
            let (start, end) = edit.range();
            let lead = if start == 0 || edit.text[..start].ends_with('\n') { "" } else { "\n" };
            if start < end {
                let selected = edit.selected().to_string();
                let snippet = format!("{lead}```\n{selected}\n```\n");
                edit.insert(&snippet);
            } else {
                let snippet = format!("{lead}```\n\n```\n");
                let caret = start + lead.len() + 4;
                edit.insert(&snippet);
                edit.set_caret(caret);
            }
        }
        MdAction::Table => {
            let (start, _) = edit.range();
            let lead = if start == 0 || edit.text[..start].ends_with('\n') { "" } else { "\n\n" };
            let snippet = format!("{lead}| Column A | Column B |\n| --- | --- |\n| Value | Value |\n");
            edit.insert(&snippet);
        }
        MdAction::Rule => {
            let (start, _) = edit.range();
            let lead = if start == 0 || edit.text[..start].ends_with('\n') { "" } else { "\n\n" };
            edit.insert(&format!("{lead}---\n\n"));
        }
    }
}

fn empty_notebook(s: &State, p: &Palette, k: &Kit) -> El {
    let primary = Button::new("Write a Note")
        .icon(&PLUS_ICON)
        .variant(ButtonVariant::Contrast)
        .control_size(ControlSize::Regular)
        .on_press(|s: &mut State| s.notebook_new_page())
        .build(k)
        .key("nb-empty-new");

    let secondary = if !s.tools_connected() {
        Button::new("Connect Your Tools")
            .variant(ButtonVariant::Outline)
            .control_size(ControlSize::Regular)
            .on_press_tx(crate::widgets::open_agent_setup)
            .build(k)
            .key("nb-empty-connect")
    } else if crate::curator_settings::selected(s).is_none() {
        Button::new("Set Up Curator")
            .variant(ButtonVariant::Outline)
            .control_size(ControlSize::Regular)
            .on_press(crate::curator_settings::open_settings)
            .build(k)
            .key("nb-empty-curator-setup")
    } else {
        Button::new("Open Curator")
            .variant(ButtonVariant::Outline)
            .control_size(ControlSize::Regular)
            .on_press_tx(|s: &mut State, tx: &mut Tx| s.open_curator(tx))
            .build(k)
            .key("nb-empty-curator")
    };

    col()
        .key("nb-empty")
        .w_full()
        .items_center()
        .pt(88.0)
        .gap(14.0)
        .child(text("Your Library is empty").font(style::DISPLAY).color(p.text))
        .child(
            text("Save decisions, fixes, and gotchas once so every coding agent reads them next time.")
                .font(style::BODY)
                .color(p.text_2)
                .wrap()
                .max_w(440.0)
                .align(rune::Align::Center),
        )
        .child(row().gap(8.0).mt(4.0).center_y().child(primary).child(secondary))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notebook::markdown::{ArticleChunk, CalloutKind, split_article_chunks};
    use crate::notebook::patterns::{PatternKind, PatternSurface, category_duotone, pattern_grid_dims, topic_slot};

    fn page(id: i64, kind: Kind, topic: &str, title: &str, tags: &[&str], standing: Standing) -> Page {
        Page {
            id,
            kind,
            topic: topic.into(),
            title: title.into(),
            tags: tags.iter().map(|t| t.to_string()).collect(),
            body: "## Context\n\nSomething happened while building.\n\n## Takeaway\n\nDo the careful thing next time.".into(),
            project_id: None,
            agent: "Codex".into(),
            created_at: id,
            updated_at: id,
            revision: 1,
            standing,
            helped: 0,
            human_edited: false,
        }
    }

    fn notebook() -> Notebook {
        let mut nb = Notebook::default();
        nb.set_pages(vec![
            page(3, Kind::Pitfall, "rust", "Scroll view collapses inside a grow column", &["rune", "layout"], Standing::Current),
            page(2, Kind::Fix, "sqlite", "SQLite reads stall during long writes", &["sqlite", "locks"], Standing::Current),
            page(4, Kind::Pattern, "nextjs", "Keep App Router metadata in server components", &["app-router"], Standing::Current),
            page(1, Kind::Pattern, "rust", "Old layout trick", &["layout"], Standing::Archived),
        ]);
        nb
    }

    #[test]
    fn note_links_match_whole_ids_only() {
        let body = "See [busy](feeder://notebook/12) and feeder://notebook/3.";
        assert!(links_to(body, 12));
        assert!(links_to(body, 3));
        assert!(!links_to(body, 1), "12 doesn't count as a link to 1");
        assert!(!links_to("no links here", 12));
    }

    #[test]
    fn visible_is_cached_and_invalidated_by_query_or_pages() {
        let mut nb = notebook();
        assert_eq!(nb.visible().iter().map(|p| p.id).collect::<Vec<_>>(), [3, 2, 4]);
        let revision = nb.derived.pages_revision;
        assert_eq!(nb.visible().iter().map(|p| p.id).collect::<Vec<_>>(), [3, 2, 4]);
        assert_eq!(nb.derived.pages_revision, revision, "reading visible does not rebuild the pages revision");

        nb.query = TextEdit::new("sqlite");
        assert_eq!(nb.visible().iter().map(|p| p.id).collect::<Vec<_>>(), [2]);
        nb.query = TextEdit::new("");
        nb.shelf = Shelf::Topic("rust".into());
        assert_eq!(nb.visible().iter().map(|p| p.id).collect::<Vec<_>>(), [3]);
        nb.shelf = Shelf::Archived;
        assert_eq!(nb.visible().iter().map(|p| p.id).collect::<Vec<_>>(), [1]);

        nb.shelf = Shelf::All;
        nb.pages.push(page(5, Kind::Note, "rust", "Rust async cancellation", &["rust"], Standing::Current));
        nb.set_pages(nb.pages.clone());
        assert!(nb.derived.pages_revision > revision);
        assert_eq!(nb.visible().iter().map(|p| p.id).collect::<Vec<_>>(), [3, 2, 4, 5]);
    }

    #[test]
    fn backlinks_and_related_are_built_once_per_pages_revision() {
        let mut nb = notebook();
        assert!(nb.backlinks(3).is_empty());
        assert!(nb.related(3).is_empty());

        nb.pages.iter_mut().find(|p| p.id == 2).unwrap().body = "The layout fix is feeder://library/3.".into();
        nb.set_pages(nb.pages.clone());
        assert_eq!(nb.backlinks(3).iter().map(|p| p.id).collect::<Vec<_>>(), [2]);
        assert_eq!(nb.related(3).iter().map(|p| p.id).collect::<Vec<_>>(), [2]);
        assert_eq!(nb.related(2).iter().map(|p| p.id).collect::<Vec<_>>(), [3]);
        assert_eq!(nb.related(2).iter().map(|p| p.id).collect::<Vec<_>>(), [3], "a second read matches the cached order");

        let before = nb.derived.pages_revision;
        assert_eq!(nb.related(3).iter().map(|p| p.id).collect::<Vec<_>>(), [2]);
        assert_eq!(nb.derived.pages_revision, before, "reading related does not rebuild the pages revision");

        nb.pages.iter_mut().find(|p| p.id == 2).unwrap().body = "The link is gone now.".into();
        nb.set_pages(nb.pages.clone());
        assert!(nb.backlinks(3).is_empty());
        assert!(nb.related(3).is_empty());
        assert!(nb.related(2).is_empty());
    }

    #[test]
    fn topics_kinds_and_search_narrow_the_index() {
        let mut nb = notebook();
        assert_eq!(nb.visible().iter().map(|p| p.id).collect::<Vec<_>>(), [3, 2, 4], "archived pages stay off All");
        nb.shelf = Shelf::Topic("rust".into());
        assert_eq!(nb.visible().iter().map(|p| p.id).collect::<Vec<_>>(), [3]);
        nb.query = TextEdit::new("rune");
        assert_eq!(nb.visible().iter().map(|p| p.id).collect::<Vec<_>>(), [3], "search matches tags");
        nb.query = TextEdit::new("");
        nb.shelf = Shelf::Archived;
        assert_eq!(nb.visible().iter().map(|p| p.id).collect::<Vec<_>>(), [1]);
        nb.shelf = Shelf::All;
        nb.query = TextEdit::new("sqlite stall");
        assert_eq!(nb.visible().iter().map(|p| p.id).collect::<Vec<_>>(), [2], "every word must match");
        nb.query = TextEdit::new("next.js");
        assert_eq!(nb.visible().iter().map(|p| p.id).collect::<Vec<_>>(), [4], "topic label matches search too");
    }

    fn search_notebook() -> Notebook {
        let mut nb = Notebook::default();
        let mut pages = vec![
            page(1, Kind::Pitfall, "rust", "Scroll view collapses", &["layout"], Standing::Current),
            page(2, Kind::Fix, "sqlite", "Reads stall on long writes", &["locks"], Standing::Current),
            page(3, Kind::Pattern, "nextjs", "Keep metadata in server components", &["app-router"], Standing::Current),
        ];
        pages[0].body = "The volcano erupted during the migration.".into();
        pages[1].body = "Writes pile up while readers wait.".into();
        pages[2].body = "Renders on the server before hydration.".into();
        nb.set_pages(pages);
        nb
    }

    fn visible_ids(nb: &Notebook) -> Vec<i64> {
        nb.visible().iter().map(|p| p.id).collect()
    }

    fn tree_page_ids(nb: &Notebook) -> Vec<String> {
        let mut ids: Vec<String> = (0..nb.tree.visible_len())
            .filter_map(|row| nb.tree.visible_id(row))
            .filter(|id| id.starts_with("page:"))
            .map(str::to_string)
            .collect();
        ids.sort();
        ids
    }

    #[test]
    fn search_matches_title_body_tag_and_combined_fields() {
        let mut nb = search_notebook();

        nb.query = TextEdit::new("scroll");
        nb.apply_tree_filter();
        assert_eq!(visible_ids(&nb), [1], "a title word matches");
        assert_eq!(tree_page_ids(&nb), ["page:1"]);

        nb.query = TextEdit::new("volcano");
        nb.apply_tree_filter();
        assert_eq!(visible_ids(&nb), [1], "a body-only word matches");
        assert_eq!(tree_page_ids(&nb), ["page:1"]);

        nb.query = TextEdit::new("app-router");
        nb.apply_tree_filter();
        assert_eq!(visible_ids(&nb), [3], "a tag-only word matches");
        assert_eq!(tree_page_ids(&nb), ["page:3"]);

        nb.query = TextEdit::new("scroll layout");
        nb.apply_tree_filter();
        assert_eq!(visible_ids(&nb), [1], "two words in different fields on one note match");
        assert_eq!(tree_page_ids(&nb), ["page:1"]);

        nb.query = TextEdit::new("metadata app-router");
        nb.apply_tree_filter();
        assert_eq!(visible_ids(&nb), [3], "title word and tag word combine");
        assert_eq!(tree_page_ids(&nb), ["page:3"]);

        nb.query = TextEdit::new("zebra");
        nb.apply_tree_filter();
        assert!(visible_ids(&nb).is_empty(), "a word in no field matches nothing");
        assert!(tree_page_ids(&nb).is_empty());
    }

    #[test]
    fn editor_decorations_compute_once_per_text_and_theme() {
        let p = style::palette(true);
        let k = style::kit(&p);
        let cache: DecorationCache = RefCell::new(None);
        let src = "# Heading\n\n**bold** and `code`\n";
        let mut calls = 0;

        let first = cached_decorations(&cache, src, true, || {
            calls += 1;
            markdown_decorations(src, &p, &k)
        });
        assert_eq!(calls, 1);
        assert!(!first.is_empty());

        let second = cached_decorations(&cache, src, true, || {
            calls += 1;
            markdown_decorations(src, &p, &k)
        });
        assert_eq!(calls, 1, "the same text and theme reuse the cached spans");
        assert_eq!(first, second);

        let third = cached_decorations(&cache, "# Other\n", true, || {
            calls += 1;
            markdown_decorations("# Other\n", &p, &k)
        });
        assert_eq!(calls, 2, "new text recomputes");
        assert_ne!(first, third);

        let fourth = cached_decorations(&cache, "# Other\n", false, || {
            calls += 1;
            markdown_decorations("# Other\n", &p, &k)
        });
        assert_eq!(calls, 3, "a theme change recomputes");
        assert_eq!(third, fourth);
    }

    #[test]
    fn category_duotones_spread_hues_and_stay_colored() {
        let mut hues = Vec::new();
        for (rank, topic) in ["agents-mcp", "rust", "tooling-git", "design-ui", "nextjs", "general"].iter().enumerate() {
            let seed = topic.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
            let d = category_duotone(seed, rank, false);
            for prev in &hues {
                let diff = (d.hue - prev).abs();
                let sep = diff.min(360.0 - diff);
                assert!(sep > 20.0, "categories {topic} collided in hue ({} vs {})", d.hue, prev);
            }
            assert!((d.ground.r - d.ground.g).abs() > 0.01 || (d.ground.g - d.ground.b).abs() > 0.01);
            hues.push(d.hue);
        }
    }

    #[test]
    fn tree_builds_topics_and_preserves_collapse_across_updates() {
        let mut nb = notebook();
        assert!(nb.tree.contains("topic:rust"));
        assert!(nb.tree.contains("page:3"));
        assert!(!nb.tree.contains("page:1"), "archived pages stay out of the topic tree");
        nb.tree.set_expanded("topic:rust", false);
        assert!(!nb.tree.is_expanded("topic:rust"));

        nb.set_pages(nb.pages.clone());
        assert!(!nb.tree.is_expanded("topic:rust"));

        nb.query = TextEdit::new("scroll");
        nb.apply_tree_filter();
        assert!(nb.tree.is_filtering());
        assert_eq!(nb.tree.visible_len(), 2);
        nb.query = TextEdit::new("");
        nb.apply_tree_filter();
        assert!(!nb.tree.is_expanded("topic:rust"));
    }

    #[test]
    fn escape_unwinds_menu_editor_page_then_search() {
        let mut s = State::new();
        s.notebook = notebook();
        s.notebook.query = TextEdit::new("sqlite");
        s.notebook.open = Some(2);
        s.notebook.editor = Some(Editor::blank(None));
        s.notebook.action_menu_open = true;

        assert!(s.notebook_escape());
        assert!(!s.notebook.action_menu_open);
        assert!(s.notebook_escape());
        assert!(s.notebook.editor.is_none());
        assert!(s.notebook_escape());
        assert!(s.notebook.open.is_none());
        assert!(s.notebook_escape());
        assert!(s.notebook.query.text.is_empty());
        assert!(!s.notebook_escape());
    }

    #[test]
    fn markdown_toolbar_actions_and_smart_enter_behave_like_obsidian() {
        let mut edit = TextEdit::new("hello world");
        edit.set_selection(6, 11);
        apply_md_action(&mut edit, MdAction::Wrap("**", "**", "bold"));
        assert_eq!(edit.text, "hello **world**");
        apply_md_action(&mut edit, MdAction::Wrap("**", "**", "bold"));
        assert_eq!(edit.text, "hello world");

        edit.set_caret(0);
        apply_md_action(&mut edit, MdAction::Heading(2));
        assert_eq!(edit.text, "## hello world");
        apply_md_action(&mut edit, MdAction::Heading(1));
        assert_eq!(edit.text, "# hello world");
        apply_md_action(&mut edit, MdAction::Heading(1));
        assert_eq!(edit.text, "hello world");

        let mut list = TextEdit::new("- [ ] Ship carousels");
        list.set_caret(list.text.len());
        smart_enter_edit(&mut list);
        assert_eq!(list.text, "- [ ] Ship carousels\n- [ ] ");
        smart_enter_edit(&mut list);
        assert_eq!(list.text, "- [ ] Ship carousels\n");
    }

    #[test]
    fn article_chunks_split_callouts_and_preserve_task_offsets() {
        let md = "- [ ] First task\n\n> [!tip] Keep it simple\n> - [ ] Inside callout\n\n- [x] After callout";
        let chunks = split_article_chunks(md);
        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks[0], ArticleChunk::Markdown { text: "- [ ] First task".into(), task_offset: 0 });
        assert_eq!(
            chunks[1],
            ArticleChunk::Callout {
                kind: CalloutKind::Tip,
                title: "Keep it simple".into(),
                body: "- [ ] Inside callout".into(),
                task_offset: 1,
            }
        );
        assert_eq!(chunks[2], ArticleChunk::Markdown { text: "- [x] After callout".into(), task_offset: 2 });
    }

    #[test]
    fn markdown_decorations_stay_on_valid_utf8_boundaries() {
        let p = style::palette(true);
        let k = style::kit(&p);
        let src = "# Heading — café\n\n**bold** and *italic* with `code` and [link](https://example.com)\n\n> [!warning]\n> Watch out\n\n- [ ] Todo item\n- [x] Done item\n\n```rust\nlet x = \"日本語\";\n```\n";
        let spans = markdown_decorations(src, &p, &k);
        assert!(!spans.is_empty());
        for sp in spans {
            let s = sp.start as usize;
            let e = sp.end as usize;
            assert!(s <= e && e <= src.len(), "out of bounds span {s}..{e}");
            assert!(src.is_char_boundary(s) && src.is_char_boundary(e), "non-char-boundary span {s}..{e}");
        }
    }

    #[test]
    fn set_page_standing_archives_restores_and_moves_the_open_page() {
        let mut s = State::new();
        s.notebook.set_pages(vec![
            page(1, Kind::Note, "rust", "One", &["rust"], Standing::Current),
            page(2, Kind::Note, "rust", "Two", &["rust"], Standing::Current),
        ]);
        s.notebook.open = Some(2);
        s.set_page_standing(1, Standing::Archived, false);
        assert_eq!(s.notebook.page(1).unwrap().standing, Standing::Archived);
        assert_eq!(s.notebook.open, None);
        s.set_page_standing(1, Standing::Current, true);
        assert_eq!(s.notebook.page(1).unwrap().standing, Standing::Current);
        assert_eq!(s.notebook.open, Some(1));
    }

    #[test]
    fn mixed_case_tags_match_search_and_curator_focus_blocks_shortcuts() {
        let mut nb = Notebook::default();
        nb.set_pages(vec![page(1, Kind::Note, "macos", "Window setup", &["macOS", "SQLite"], Standing::Current)]);
        nb.query = TextEdit::new("sqlite");
        assert_eq!(nb.visible().len(), 1);
        nb.query = TextEdit::new("macos");
        assert_eq!(nb.visible().len(), 1);

        nb.query = TextEdit::new("");
        assert!(!nb.is_typing());
        nb.chat.input.focused = true;
        assert!(nb.is_typing());
    }

    #[test]
    fn saving_new_note_from_archived_shelf_switches_to_all() {
        let mut s = State::new();
        s.notebook = notebook();
        s.notebook.shelf = Shelf::Archived;
        s.notebook_new_page();
        let ed = s.notebook.editor.as_mut().unwrap();
        ed.title = TextEdit::new("Fresh note");
        ed.body = TextEdit::new("Body content");
        s.notebook_save();
        assert!(s.notebook.editor.is_none());
        assert_eq!(s.notebook.shelf, Shelf::All);
        assert!(s.notebook.pending_open_created);
    }

    #[test]
    fn wrap_next_to_multibyte_utf8_and_dirty_discard_and_tilde_task_offsets() {
        let mut edit = TextEdit::new("café — word");
        let word_start = edit.text.find("word").unwrap();
        edit.set_selection(word_start, edit.text.len());
        apply_md_action(&mut edit, MdAction::Wrap("**", "**", "bold"));
        assert_eq!(edit.text, "café — **word**");

        let mut s = State::new();
        s.notebook = notebook();
        s.notebook_new_page();
        s.notebook.editor.as_mut().unwrap().title = TextEdit::new("Unsaved");
        assert!(s.notebook_escape());
        assert!(s.notebook.editor.as_ref().unwrap().discard_confirm);
        assert!(s.notebook_escape());
        assert!(s.notebook.editor.is_none());

        let md = "~~~\n- [ ] Not a task\n~~~\n\n- [ ] First real task\n\n> [!note]\n> - [x] Second task";
        let chunks = split_article_chunks(md);
        assert_eq!(chunks.len(), 2);
        assert_eq!(
            chunks[0],
            ArticleChunk::Markdown { text: "~~~\n- [ ] Not a task\n~~~\n\n- [ ] First real task".into(), task_offset: 0 }
        );
        assert_eq!(
            chunks[1],
            ArticleChunk::Callout { kind: CalloutKind::Note, title: "Note".into(), body: "- [x] Second task".into(), task_offset: 1 }
        );
    }

    #[test]
    fn pattern_tiles_fill_card_height_and_spread_canonical_kinds() {
        assert_eq!(TILE, CARD_H - 2.0 * CARD_PAD);
        assert_eq!(pattern_grid_dims(PatternSurface::Tile.size(), PatternSurface::Tile.pad()), (16, 16));
        assert_eq!(pattern_grid_dims(PatternSurface::Banner.size(), PatternSurface::Banner.pad()), (117, 19));
        assert_eq!(pattern_grid_dims([8.0, 8.0], 10.0), (2, 2));

        assert_eq!(PatternKind::for_topic("rust", topic_slot("rust")), PatternKind::Checker);
        assert_eq!(PatternKind::for_topic("nextjs", topic_slot("nextjs")), PatternKind::Rings);
        assert_eq!(PatternKind::for_topic("design", topic_slot("design")), PatternKind::Fade);
        assert_eq!(PatternKind::for_topic("general", topic_slot("general")), PatternKind::Bands);

        let first_six: HashSet<PatternKind> =
            CANONICAL_TOPICS[..6].iter().map(|t| PatternKind::for_topic(t.slug, topic_slot(t.slug))).collect();
        assert_eq!(first_six.len(), 6, "first six canonical topics should cover all pattern kinds");

        let rest: HashSet<PatternKind> = CANONICAL_TOPICS[6..].iter().map(|t| PatternKind::for_topic(t.slug, topic_slot(t.slug))).collect();
        assert_eq!(rest.len(), CANONICAL_TOPICS.len() - 6, "remaining canonical topics should not collide");
    }
}
