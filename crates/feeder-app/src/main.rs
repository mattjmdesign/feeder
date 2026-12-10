mod agents;
mod chrome;
mod connect;
mod curator_chat;
mod curator_settings;
mod curator_sign_in;
mod feed;
mod gardener;
mod hex;
mod home;
mod icon;
mod keys;
mod logos;
mod media;
mod notebook;
#[cfg(target_os = "macos")]
mod notify;
mod orb;
mod planner;
mod prefs_writer;
mod prose;
mod scenes;
mod skills;
mod standup;
mod style;
mod timeline;
#[cfg(feeder_sparkle)]
mod updater;
mod watch;
mod widgets;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use feeder_core::{FeedReviewStatus, FeedUpdate, ProjectSummary, Reply, Settings, Theme, now_ms, parse_attention};
use rune::{
    AppSpec, ClipboardContent, ClipboardImage, Cx, El, Image, ImageCache, Player, PointerPress, Taskbar, TextEdit, Tx, Waker, WindowHandle,
    col, el,
};
use rune_kit::search::Fold;
use rune_kit::shell::TOOLBAR_HEIGHT;
use rune_kit::{ImageZoom, PaneState, ToastEvent, ToastStack};

pub use media::{MediaSlide, media_slides};
use watch::{Snapshot, Want, Watcher};

const PAGE: usize = 25;
pub const STARTER_PROMPT: &str = "Post a short Feeder update for this project.";

static WINDOW_HANDLE: OnceLock<Mutex<Option<WindowHandle>>> = OnceLock::new();

static REDUCED_MOTION: AtomicBool = AtomicBool::new(false);

fn window_slot() -> &'static Mutex<Option<WindowHandle>> {
    WINDOW_HANDLE.get_or_init(|| Mutex::new(None))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Feed,
    Notebook,
    Curator,
    Skills,
    Tasks,
    Calendar,
    Progress,
}

impl Tab {
    pub const PRIMARY: [Tab; 5] = [Tab::Feed, Tab::Tasks, Tab::Progress, Tab::Notebook, Tab::Skills];
    pub const ALL: [Tab; 6] = [Tab::Feed, Tab::Tasks, Tab::Notebook, Tab::Skills, Tab::Curator, Tab::Progress];

    pub fn label(self) -> &'static str {
        match self {
            Tab::Feed => "Feed",
            Tab::Notebook => "Library",
            Tab::Curator => "Curator",
            Tab::Skills => "Skills",
            Tab::Tasks => "Tasks",
            Tab::Calendar => "Calendar",
            Tab::Progress => "Progress",
        }
    }

    pub fn shortcut_digit(self) -> Option<char> {
        let index = Self::ALL.iter().position(|tab| *tab == self)?;
        char::from_digit(index as u32 + 1, 10)
    }

    pub fn from_shortcut_digit(digit: char) -> Option<Tab> {
        Self::ALL.iter().copied().find(|tab| tab.shortcut_digit() == Some(digit))
    }

    pub fn shortcut_label(self) -> Option<String> {
        self.shortcut_digit().map(|digit| format!("⌘{digit}"))
    }

    pub fn palette_subtitle(self) -> &'static str {
        match self {
            Tab::Feed => "Projects and active updates",
            Tab::Notebook => "Lessons learned across projects",
            Tab::Curator => "Ask questions or review flags",
            Tab::Skills => "Shared skills across your agent tools",
            Tab::Tasks => "Planner tasks across your sources",
            Tab::Calendar => "This week's schedule in Planner",
            Tab::Progress => "Weekly updates and standup drafts",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum HomeFilter {
    #[default]
    All,
    NeedsYou,
    Working,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnboardingStep {
    Connect,
    FirstUpdate,
    Curator,
}

impl OnboardingStep {
    pub const ALL: [OnboardingStep; 3] = [OnboardingStep::Connect, OnboardingStep::FirstUpdate, OnboardingStep::Curator];

    pub fn index(self) -> usize {
        match self {
            OnboardingStep::Connect => 0,
            OnboardingStep::FirstUpdate => 1,
            OnboardingStep::Curator => 2,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            OnboardingStep::Connect => "connect",
            OnboardingStep::FirstUpdate => "first-update",
            OnboardingStep::Curator => "curator",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            OnboardingStep::Connect => "Connect tools",
            OnboardingStep::FirstUpdate => "First update",
            OnboardingStep::Curator => "Curator",
        }
    }

    pub fn next(self) -> Option<OnboardingStep> {
        match self {
            OnboardingStep::Connect => Some(OnboardingStep::FirstUpdate),
            OnboardingStep::FirstUpdate => Some(OnboardingStep::Curator),
            OnboardingStep::Curator => None,
        }
    }

    pub fn prev(self) -> Option<OnboardingStep> {
        match self {
            OnboardingStep::Connect => None,
            OnboardingStep::FirstUpdate => Some(OnboardingStep::Connect),
            OnboardingStep::Curator => Some(OnboardingStep::FirstUpdate),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ToastKind {
    Info,
    UndoArchive { project_id: i64, was_archived: bool },
    UndoNoteArchive { page_id: i64, was_archived: bool },
    UndoDismiss { update_id: i64 },
    Flagged { project_id: Option<i64> },
    Error,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToastItem {
    pub title: String,
    pub description: Option<String>,
    pub kind: ToastKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyTarget {
    McpConfig,
    StarterPrompt,
    ProjectContext,
    LightboxImage,
    Update(i64),
    Reply(i64),
    NotebookPage(i64),
    Skill(u64),
}

#[derive(Default)]
pub struct Editors {
    pub editing: Option<TextEdit>,
    pub brief_editing: Option<i64>,
    pub brief_draft: TextEdit,
    pub editing_update: Option<i64>,
    pub edit_update_body: TextEdit,
    pub replying_to: Option<i64>,
    pub reply_draft: TextEdit,
    pub reply_drafts: HashMap<i64, String>,
}

impl Editors {
    fn stash_reply(&mut self) {
        if let Some(uid) = self.replying_to.take() {
            if self.reply_draft.text.trim().is_empty() {
                self.reply_drafts.remove(&uid);
            } else {
                self.reply_drafts.insert(uid, self.reply_draft.text.clone());
            }
        }
        self.reply_draft = TextEdit::new("");
    }

    fn discard_reply(&mut self) {
        if let Some(uid) = self.replying_to.take() {
            self.reply_drafts.remove(&uid);
        }
        self.reply_draft = TextEdit::new("");
    }

    fn close(&mut self) {
        self.stash_reply();
        self.editing = None;
        self.brief_editing = None;
        self.brief_draft = TextEdit::new("");
        self.editing_update = None;
        self.edit_update_body = TextEdit::new("");
    }

    fn is_open(&self) -> bool {
        self.editing.is_some() || self.brief_editing.is_some() || self.editing_update.is_some() || self.replying_to.is_some()
    }
}

#[derive(Clone, Copy)]
enum EditorTarget {
    Rename,
    Brief(i64),
    Update(i64),
    Reply(i64),
}

#[derive(Default)]
pub struct Search {
    pub palette_open: bool,
    pub palette_query: TextEdit,
    pub palette_index: usize,
    palette_pages: std::cell::RefCell<Option<(String, usize, Vec<i64>)>>,
    pub project_open: bool,
    pub project: TextEdit,
    pub feed: TextEdit,
    pub curator: TextEdit,
    pub query: String,
    pub snapshot_query: String,
    pub hits: Vec<FeedUpdate>,
}

pub struct Lightbox {
    pub open: Option<i64>,
    pub zoom: ImageZoom,
    pub compare: Option<i64>,
    pub split: f32,
    pub card_slide: HashMap<i64, usize>,
    pub shots: HashMap<i64, Image>,
    pub videos: HashMap<i64, Player>,
    pub shots_ready: usize,
    pub dirty: bool,
}

impl Default for Lightbox {
    fn default() -> Self {
        Self {
            open: None,
            zoom: ImageZoom::new(),
            compare: None,
            split: 0.5,
            card_slide: HashMap::new(),
            shots: HashMap::new(),
            videos: HashMap::new(),
            shots_ready: 0,
            dirty: false,
        }
    }
}

#[derive(Default)]
pub struct Navigation {
    pub tab: Tab,
    pub open: Option<i64>,
    pub feed_for: Option<i64>,
    pub auto_open_first_project: bool,
    pub home_filter: HomeFilter,
    pub onboarding_step: Option<OnboardingStep>,
    pub feed_selected: Option<i64>,
    pub timeline_selected: Option<i64>,
    pub branch_filter: Option<String>,
    pub show_archived: bool,
    pub menu_open: bool,
    pub orb_menu: Option<(i64, PointerPress)>,
    pub settings_open: bool,
    pub settings_page: widgets::SettingsPage,
    pub post_menu: Option<i64>,
    pub delete_confirm: Option<i64>,
}

pub struct State {
    pub nav: Navigation,
    pub search: Search,
    pub lightbox: Lightbox,
    pub feed_pane: PaneState,
    pub notebook: notebook::Notebook,
    pub skills: skills::Skills,
    pub planner: planner::Planner,
    standup: standup::Standup,
    curator_sign_in: curator_sign_in::SignIn,
    pub curator: curator_settings::Curator,
    window_visible: bool,
    pub projects: Vec<ProjectSummary>,
    pub timeline: Vec<FeedUpdate>,
    pub timeline_limit: usize,
    pub replies: HashMap<i64, Vec<Reply>>,
    pub review_statuses: HashMap<i64, FeedReviewStatus>,
    timeline_asked: Arc<AtomicUsize>,
    pub loaded: bool,
    pub feed: Vec<FeedUpdate>,
    pub limit: usize,
    pub now: i64,
    pub clock: f64,
    pub window_size: [f32; 2],
    pub error: Option<String>,
    pub refresh_error: Option<String>,
    pub editors: Editors,
    pub scratch_edit: TextEdit,
    pub icon: bool,
    pub settings: Settings,
    pub agents: connect::Agents,
    #[cfg(feeder_sparkle)]
    pub updates: updater::Updates,
    pub copy_feedback: Option<(CopyTarget, i64)>,
    pub toasts: ToastStack<ToastItem>,
    pub pending_url: Option<String>,
    pending_scroll: Option<i64>,
    last_badge: Option<usize>,
    watcher: Option<Watcher>,
    pub(crate) wake: Option<Waker>,
    pub(crate) images: Option<ImageCache>,
    pub feed_visible_rows: Option<std::ops::Range<usize>>,
    pub project_visible_rows: Option<std::ops::Range<usize>>,
    pub agent_icons: HashMap<String, Image>,
    seen_max_update_id: i64,
    last_pulse_tick: f64,
    last_video_tick: f64,
    pub(crate) clipboard_image_rx: Option<Receiver<Result<ClipboardImage, String>>>,
    pending_failed: Vec<(watch::FailedWrite, Option<String>)>,
}

fn failed_load_keeps_content(error: bool, was_loaded: bool) -> bool {
    error && was_loaded
}

impl State {
    pub(crate) fn new() -> State {
        State {
            nav: Navigation::default(),
            search: Search::default(),
            lightbox: Lightbox::default(),
            feed_pane: PaneState::new(252.0).range(200.0, 360.0),
            notebook: notebook::Notebook::default(),
            skills: skills::Skills::default(),
            planner: planner::Planner::default(),
            standup: standup::Standup::default(),
            curator_sign_in: curator_sign_in::SignIn::default(),
            curator: curator_settings::Curator::load(),
            window_visible: true,
            projects: vec![],
            timeline: vec![],
            timeline_limit: watch::TIMELINE_PAGE,
            replies: HashMap::new(),
            review_statuses: HashMap::new(),
            timeline_asked: Arc::new(AtomicUsize::new(watch::TIMELINE_PAGE)),
            loaded: false,
            feed: vec![],
            limit: PAGE,
            now: now_ms(),
            clock: 0.0,
            window_size: [1180.0, 760.0],
            error: None,
            refresh_error: None,
            editors: Editors::default(),
            scratch_edit: TextEdit::new(""),
            icon: false,
            settings: Settings::load(&feeder_core::data_dir()),
            agents: connect::Agents::load(),
            #[cfg(feeder_sparkle)]
            updates: updater::Updates::default(),
            copy_feedback: None,
            toasts: ToastStack::default(),
            pending_url: None,
            pending_scroll: None,
            last_badge: None,
            watcher: None,
            wake: None,
            images: None,
            feed_visible_rows: None,
            project_visible_rows: None,
            agent_icons: HashMap::new(),
            seen_max_update_id: 0,
            last_pulse_tick: 0.0,
            last_video_tick: 0.0,
            clipboard_image_rx: None,
            pending_failed: Vec::new(),
        }
    }

    pub fn is_typing(&self) -> bool {
        self.editors.is_open()
            || self.search.palette_open
            || self.search.feed.focused
            || self.search.project.focused
            || self.notebook.is_typing()
            || self.curator.is_typing()
            || self.standup.is_typing()
            || self.skills.is_typing()
            || self.agents.is_typing()
            || self.search.curator.focused
    }

    pub fn close_settings(&mut self) {
        self.nav.settings_open = false;
        self.curator.close_select();
        self.agents.commit_nickname_edit();
    }

    pub fn rescan_clis(&mut self) {
        feeder_core::setup::refresh_search_paths();
        let wake = self.wake.clone();
        self.agents.rescan(wake.as_ref());
        self.curator_sign_in.rescan(wake.as_ref());
        for b in feeder_core::gardener::Backend::ALL {
            self.curator.clear_model_failure(b);
        }
    }

    pub fn sync_skills(&mut self) {
        if self.skills.syncing {
            return;
        }
        self.skills.syncing = true;
        self.skills.sync_check = None;
        if let Some(w) = &self.watcher {
            w.sync_skills();
        }
    }

    pub fn clear_skill_activity(&mut self) {
        self.skills.set_activity(Vec::new());
        if let Some(w) = &self.watcher {
            w.clear_skill_activity();
        }
    }

    pub fn tools_connected(&self) -> bool {
        !self.projects.is_empty() || self.agents.has_connected()
    }

    pub fn dismiss_menus(&mut self) {
        self.nav.menu_open = false;
        self.nav.orb_menu = None;
        self.nav.post_menu = None;
        self.notebook.action_menu_open = false;
        self.skills.close_file_browser();
        self.skills.manage_menu = None;
        self.curator.close_picker();
        self.planner.event_menu = None;
        self.planner.task_menu = None;
    }

    pub fn has_active_pulse(&self) -> bool {
        self.projects.iter().any(|p| !p.project.archived && p.active_pulse.is_some())
    }

    pub fn open_project(&mut self, id: i64) {
        self.open_project_at(id, None);
    }

    pub fn open_project_at(&mut self, id: i64, update_id: Option<i64>) {
        self.nav.tab = Tab::Feed;
        self.nav.open = Some(id);
        self.dismiss_menus();
        self.close_settings();
        self.close_lightbox();
        self.search.palette_open = false;
        self.nav.delete_confirm = None;
        self.editors.close();
        self.nav.branch_filter = None;
        self.search.project_open = false;
        self.search.project = TextEdit::new("");
        self.nav.feed_selected = update_id;
        self.pending_scroll = update_id;
        self.project_visible_rows = None;
        self.lightbox.dirty = true;
        self.limit = PAGE;
        let seeded: Vec<FeedUpdate> = self.timeline.iter().filter(|u| u.project_id == id).cloned().collect();
        if !seeded.is_empty() || self.summary(id).is_some_and(|sum| sum.updates == 0) {
            self.feed = seeded;
            self.nav.feed_for = Some(id);
        } else if self.nav.feed_for != Some(id) {
            self.feed.clear();
            self.nav.feed_for = None;
        }
        if let Some(p) = self.projects.iter_mut().find(|p| p.project.id == id) {
            let seen = now_ms().max(p.last_at.unwrap_or(0));
            p.project.seen_at = Some(seen);
        }
        if let Some(w) = &self.watcher {
            w.mark_seen(id);
        }
        self.ask();
    }

    pub fn close_project(&mut self) {
        self.nav.open = None;
        self.dismiss_menus();
        self.editors.close();
        self.nav.branch_filter = None;
        self.search.project_open = false;
        self.search.project = TextEdit::new("");
        self.nav.feed_selected = None;
        self.pending_scroll = None;
        self.project_visible_rows = None;
        self.lightbox.dirty = true;
        self.close_lightbox();
        self.nav.delete_confirm = None;
        self.ask();
    }

    pub fn card_slide_index(&self, update_id: i64, len: usize) -> usize {
        if len == 0 {
            return 0;
        }
        self.lightbox.card_slide.get(&update_id).copied().unwrap_or(0).min(len - 1)
    }

    pub fn step_card_slide(&mut self, update_id: i64, delta: isize, len: usize) {
        if len <= 1 {
            return;
        }
        let cur = self.card_slide_index(update_id, len);
        let next = (cur as isize + delta).rem_euclid(len as isize) as usize;
        self.set_card_slide(update_id, next);
    }

    pub fn sync_media(&mut self) {
        media::sync(self);
        self.lightbox.dirty = false;
    }

    pub fn update_is_flagged_or_reviewed(&self, update_id: i64) -> bool {
        self.open_flag_for_update(update_id)
            || matches!(self.review_statuses.get(&update_id), Some(FeedReviewStatus::Queued | FeedReviewStatus::Reviewed { .. }))
    }

    fn pause_active_video(&self, except: Option<i64>) {
        if let Some(prev) = self.lightbox.open
            && except != Some(prev)
            && let Some(player) = self.lightbox.videos.get(&prev)
        {
            player.pause();
        }
    }

    pub fn lightbox_compare_pair(&self, current: i64, compare: i64) -> Option<(i64, i64)> {
        if current == compare {
            return None;
        }
        let Some((ua, pos_a, _)) = self.find_media(current) else {
            return Some((compare, current));
        };
        let Some((ub, pos_b, _)) = self.find_media(compare) else {
            return Some((compare, current));
        };
        let ord = if ua.id != ub.id { ua.created_at.cmp(&ub.created_at).then(ua.id.cmp(&ub.id)) } else { pos_a.cmp(&pos_b) };
        if ord == std::cmp::Ordering::Less { Some((current, compare)) } else { Some((compare, current)) }
    }

    pub fn set_card_slide(&mut self, update_id: i64, idx: usize) {
        self.lightbox.card_slide.insert(update_id, idx);
        self.sync_media();
    }

    pub fn open_lightbox(&mut self, media_id: i64, tx: &mut Tx) {
        self.pause_active_video(Some(media_id));
        self.lightbox.open = Some(media_id);
        self.lightbox.zoom.reset();
        self.lightbox.compare = None;
        self.lightbox.split = 0.5;
        self.clear_copied(CopyTarget::LightboxImage);
        self.sync_media();
        tx.focus_when_shown(rune_kit::image_zoom::KEY, false);
    }

    pub fn select_lightbox(&mut self, media_id: i64) {
        self.pause_active_video(Some(media_id));
        self.lightbox.open = Some(media_id);
        self.lightbox.zoom.reset();
        self.lightbox.compare = None;
        self.clear_copied(CopyTarget::LightboxImage);
        if let Some((u, slide_idx, _)) = self.find_media(media_id) {
            let uid = u.id;
            self.lightbox.card_slide.insert(uid, slide_idx);
        }
        self.sync_media();
    }

    pub fn close_lightbox(&mut self) {
        self.pause_active_video(None);
        self.lightbox.open = None;
        self.lightbox.zoom.reset();
        self.lightbox.compare = None;
        self.clear_copied(CopyTarget::LightboxImage);
        self.sync_media();
    }

    pub fn toggle_lightbox_compare(&mut self) {
        if self.lightbox.compare.is_some() {
            self.lightbox.compare = None;
            self.sync_media();
            return;
        }
        let Some(id) = self.lightbox.open else { return };
        let same_update_other =
            self.find_media(id).and_then(|(_, _, slides)| slides.into_iter().find(|s| s.id != id && s.is_image()).map(|s| s.id));
        let other = same_update_other.or_else(|| {
            self.lightbox_ids().into_iter().find(|&x| {
                x != id && self.find_media(x).and_then(|(_, i, slides)| slides.get(i).map(MediaSlide::is_image)).unwrap_or(false)
            })
        });
        if let Some(other) = other {
            self.lightbox.compare = Some(other);
            self.lightbox.split = 0.5;
            self.sync_media();
        }
    }

    pub fn toggle_video(&mut self, media_id: i64) {
        if let Some(player) = self.lightbox.videos.get(&media_id) {
            if player.is_playing() {
                player.pause();
            } else {
                player.play();
            }
        }
    }

    fn open_editor(&mut self, target: EditorTarget, edit: TextEdit) {
        self.editors.close();
        match target {
            EditorTarget::Rename => self.editors.editing = Some(edit),
            EditorTarget::Brief(id) => {
                self.editors.brief_editing = Some(id);
                self.editors.brief_draft = edit;
            }
            EditorTarget::Update(id) => {
                self.editors.editing_update = Some(id);
                self.editors.edit_update_body = edit;
            }
            EditorTarget::Reply(id) => {
                self.editors.replying_to = Some(id);
                self.editors.reply_draft = edit;
            }
        }
    }

    pub fn start_brief_edit(&mut self, id: i64, tx: &mut Tx) {
        let current = self.summary(id).and_then(|s| s.project.brief.clone()).unwrap_or_default();
        let mut edit = TextEdit::new(&current);
        edit.focused = true;
        self.open_editor(EditorTarget::Brief(id), edit);
        tx.focus_when_shown("brief-input", false);
    }

    pub fn save_brief(&mut self) {
        let Some(id) = self.editors.brief_editing.take() else { return };
        let trimmed = self.editors.brief_draft.text.trim().to_string();
        let brief = (!trimmed.is_empty()).then_some(trimmed);
        if let Some(sum) = self.projects.iter_mut().find(|p| p.project.id == id) {
            sum.project.brief = brief.clone();
        }
        if let Some(w) = &self.watcher {
            w.set_brief(id, brief);
        }
    }

    pub fn start_edit_update(&mut self, uid: i64, tx: &mut Tx) {
        let Some(u) = self.find_update(uid) else { return };
        let mut edit = TextEdit::new(&u.body);
        edit.focused = true;
        self.open_editor(EditorTarget::Update(uid), edit);
        tx.focus_when_shown(format!("edit-body-{uid}"), false);
    }

    pub fn save_update_edit(&mut self) {
        let Some(uid) = self.editors.editing_update else { return };
        let body = self.editors.edit_update_body.text.trim().to_string();
        if body.is_empty() {
            return;
        }
        self.editors.editing_update = None;
        if let Some(u) = self.feed.iter_mut().find(|u| u.id == uid) {
            u.body = body.clone();
        }
        if let Some(u) = self.timeline.iter_mut().find(|u| u.id == uid) {
            u.body = body.clone();
        }
        if let Some(w) = &self.watcher {
            w.edit_update(uid, body);
        }
    }

    pub fn stash_reply_draft(&mut self) {
        self.editors.stash_reply();
    }

    pub fn discard_reply(&mut self) {
        self.editors.discard_reply();
    }

    pub fn start_reply(&mut self, uid: i64, tx: &mut Tx) {
        if self.editors.replying_to == Some(uid) {
            self.editors.editing = None;
            self.editors.brief_editing = None;
            self.editors.editing_update = None;
            self.editors.reply_draft.focused = true;
            tx.focus_when_shown(format!("reply-input-{uid}"), false);
            return;
        }
        self.editors.stash_reply();
        let saved = self.editors.reply_drafts.get(&uid).map_or("", String::as_str);
        let mut edit = TextEdit::new(saved);
        edit.focused = true;
        self.open_editor(EditorTarget::Reply(uid), edit);
        tx.focus_when_shown(format!("reply-input-{uid}"), false);
    }

    pub fn submit_reply(&mut self, uid: i64) {
        let text = self.editors.reply_draft.text.trim().to_string();
        if text.is_empty() {
            return;
        }
        self.editors.replying_to = None;
        self.editors.reply_draft = TextEdit::new("");
        self.editors.reply_drafts.remove(&uid);
        let project_id = self.find_update(uid).map_or(0, |u| u.project_id);
        let entry = self.replies.entry(uid).or_default();
        let temp_id = entry.iter().map(|r| r.id).min().unwrap_or(0).min(0) - 1;
        entry.push(Reply {
            id: temp_id,
            update_id: uid,
            project_id,
            author: "You".into(),
            from_human: true,
            body: text.clone(),
            created_at: now_ms(),
            read_at: None,
        });
        if let Some(sum) = self.projects.iter_mut().find(|p| p.project.id == project_id && p.last_update_id == Some(uid)) {
            sum.needs_you = false;
        }
        if let Some(w) = &self.watcher {
            w.add_reply(uid, text);
        }
        self.reconcile_home_filter();
    }

    pub fn dismiss_attention(&mut self, uid: i64) {
        let now = now_ms();
        for u in self.feed.iter_mut().chain(&mut self.timeline).chain(&mut self.search.hits) {
            if u.id == uid {
                u.attention_dismissed_at = Some(now);
            }
        }
        for sum in &mut self.projects {
            if sum.pending.as_ref().is_some_and(|pending| pending.update_id == uid) {
                sum.pending = None;
                sum.needs_you = false;
            }
        }
        if let Some(w) = &self.watcher {
            w.dismiss_attention(uid);
        }
        self.reconcile_home_filter();
        self.push_toast(
            format!("dismiss-{uid}"),
            ToastItem { title: "Dismissed Needs you".into(), description: None, kind: ToastKind::UndoDismiss { update_id: uid } },
            Some(5.0),
        );
    }

    pub fn undismiss_attention(&mut self, uid: i64) {
        let mut has_attention = false;
        for u in self.feed.iter_mut().chain(&mut self.timeline).chain(&mut self.search.hits) {
            if u.id == uid {
                u.attention_dismissed_at = None;
                if parse_attention(&u.body).is_some() {
                    has_attention = true;
                }
            }
        }
        let answered = self.has_human_reply(uid);
        let body = self.feed.iter().chain(&self.timeline).chain(&self.search.hits).find(|u| u.id == uid).map(|u| u.body.clone());
        if !answered && has_attention {
            for sum in &mut self.projects {
                let current = sum.pending.as_ref().map(|pending| pending.update_id);
                if current.is_none_or(|id| id == uid)
                    && let Some(body) = body.clone()
                {
                    sum.pending = Some(feeder_core::PendingAttention { update_id: uid, body });
                    sum.needs_you = true;
                }
            }
        }
        if let Some(w) = &self.watcher {
            w.undismiss_attention(uid);
        }
    }

    pub fn has_human_reply(&self, uid: i64) -> bool {
        self.replies.get(&uid).is_some_and(|rs| rs.iter().any(|r| r.from_human))
    }

    pub fn is_open_attention(&self, u: &FeedUpdate) -> bool {
        u.attention_dismissed_at.is_none()
            && parse_attention(&u.body).is_some()
            && !self.has_human_reply(u.id)
            && self.summary(u.project_id).is_some_and(|sum| sum.needs_you && sum.last_update_id == Some(u.id))
    }

    pub fn toggle_branch_filter(&mut self, branch: &str) {
        if self.nav.branch_filter.as_deref() == Some(branch) {
            self.nav.branch_filter = None;
        } else {
            self.nav.branch_filter = Some(branch.to_string());
        }
        self.lightbox.dirty = true;
    }

    pub fn set_archived(&mut self, id: i64, archived: bool) {
        self.set_archived_inner(id, archived, true);
    }

    pub fn set_archived_inner(&mut self, id: i64, archived: bool, notify: bool) {
        self.nav.orb_menu = None;
        let name = self.summary(id).map_or_else(|| "Project".into(), |s| s.project.name.clone());
        if let Some(p) = self.projects.iter_mut().find(|p| p.project.id == id) {
            p.project.archived = archived;
        }
        if !archived && !self.projects.iter().any(|p| p.project.archived) {
            self.nav.show_archived = false;
        }
        if let Some(w) = &self.watcher {
            w.set_archived(id, archived);
        }
        if archived && self.nav.open == Some(id) {
            self.close_project();
        }
        self.reconcile_home_filter();
        if notify {
            let title = if archived { format!("Archived {name}") } else { format!("Restored {name}") };
            self.push_toast(
                format!("archive-{id}"),
                ToastItem { title, description: None, kind: ToastKind::UndoArchive { project_id: id, was_archived: !archived } },
                Some(5.0),
            );
        }
    }

    pub fn set_pinned(&mut self, id: i64, pinned: bool) {
        self.nav.orb_menu = None;
        if let Some(p) = self.projects.iter_mut().find(|p| p.project.id == id) {
            p.project.pinned = pinned;
        }
        self.projects.sort_by(|a, b| {
            b.project
                .pinned
                .cmp(&a.project.pinned)
                .then_with(|| b.last_at.unwrap_or(b.project.created_at).cmp(&a.last_at.unwrap_or(a.project.created_at)))
        });
        if let Some(w) = &self.watcher {
            w.set_pinned(id, pinned);
        }
    }

    pub fn mark_seen(&mut self, id: i64) {
        self.nav.orb_menu = None;
        if let Some(p) = self.projects.iter_mut().find(|p| p.project.id == id) {
            let seen = now_ms().max(p.last_at.unwrap_or(0));
            p.project.seen_at = Some(seen);
        }
        if let Some(w) = &self.watcher {
            w.mark_seen(id);
        }
    }

    pub fn mark_all_seen(&mut self) {
        let now = now_ms();
        for p in &mut self.projects {
            if !p.project.archived {
                p.project.seen_at = Some(now.max(p.last_at.unwrap_or(0)));
            }
        }
        if let Some(w) = &self.watcher {
            w.mark_all_seen();
        }
    }

    pub fn delete_update(&mut self, id: i64) {
        self.nav.delete_confirm = None;
        let media_ids: Vec<i64> = self.find_update(id).map_or_default(|u| media_slides(u).into_iter().map(|m| m.id).collect());
        if self.lightbox.open.is_some_and(|lid| lid == id || media_ids.contains(&lid)) {
            self.close_lightbox();
        }
        self.feed.retain(|u| u.id != id);
        self.timeline.retain(|u| u.id != id);
        self.search.hits.retain(|u| u.id != id);
        self.lightbox.card_slide.remove(&id);
        for mid in media_ids {
            self.lightbox.shots.remove(&mid);
            self.lightbox.videos.remove(&mid);
        }
        if let Some(w) = &self.watcher {
            w.delete_update(id);
        }
    }

    pub fn open_palette(&mut self, tx: &mut Tx) {
        self.dismiss_menus();
        self.close_lightbox();
        self.close_settings();
        self.nav.delete_confirm = None;
        self.search.palette_open = true;
        self.search.palette_index = 0;
        self.search.palette_pages.borrow_mut().take();
        let mut edit = TextEdit::new("");
        edit.focused = true;
        self.search.palette_query = edit;
        tx.focus_when_shown("palette-input", false);
        self.sync_search();
    }

    pub fn close_palette(&mut self) {
        self.search.palette_open = false;
        self.search.palette_query.focused = false;
        self.sync_search();
    }

    pub fn show_more(&mut self) {
        self.limit += PAGE;
        self.ask();
    }

    pub fn start_rename(&mut self, tx: &mut Tx) {
        let Some(p) = self.nav.open.and_then(|id| self.summary(id)) else { return };
        let mut edit = TextEdit::new(&p.project.name);
        edit.focused = true;
        edit.set_selection(0, edit.text.len());
        self.open_editor(EditorTarget::Rename, edit);
        tx.focus_when_shown("rename", false);
    }

    pub fn commit_rename(&mut self) {
        let (Some(id), Some(edit)) = (self.nav.open, self.editors.editing.take()) else { return };
        let typed = edit.text.trim().to_string();
        if let Some(p) = self.projects.iter_mut().find(|p| p.project.id == id) {
            let name = if typed.is_empty() { p.project.folder().unwrap_or_else(|| p.project.slug.clone()) } else { typed.clone() };
            if name == p.project.name {
                return;
            }
            p.project.name = name;
        }
        if let Some(w) = &self.watcher {
            w.rename(id, typed);
        }
    }

    pub fn cancel_rename(&mut self) {
        self.editors.editing = None;
    }

    pub fn save_settings(&self) {
        if let Some(w) = &self.watcher {
            w.save_settings(self.settings);
        }
    }

    pub fn start_onboarding(&mut self) {
        self.settings.onboarding_skipped = false;
        self.nav.onboarding_step = Some(OnboardingStep::Connect);
        self.save_settings();
    }

    pub fn finish_onboarding(&mut self) {
        self.settings.onboarding_skipped = true;
        self.nav.onboarding_step = None;
        self.save_settings();
    }

    pub fn push_toast(&mut self, key: impl Into<String>, item: ToastItem, secs: Option<f64>) {
        self.toasts.step(ToastEvent::Shown { key: key.into(), options: item, secs, now: self.clock });
    }

    pub fn dismiss_toast(&mut self, id: u64) {
        self.toasts.step(ToastEvent::Dismissed { id: Some(id), now: self.clock });
    }

    pub fn mark_copied(&mut self, target: CopyTarget) {
        self.copy_feedback = Some((target, now_ms()));
    }

    pub fn is_copied(&self, target: CopyTarget) -> bool {
        self.copy_feedback.is_some_and(|(t, at)| t == target && now_ms() - at < 2_000)
    }

    pub fn clear_copied(&mut self, target: CopyTarget) {
        if self.copy_feedback.is_some_and(|(t, _)| t == target) {
            self.copy_feedback = None;
        }
    }

    pub fn unseen_count(&self) -> usize {
        self.projects.iter().filter(|p| p.unseen()).count()
    }

    fn needs_failed_retry(&self, failed: &watch::FailedWrite) -> bool {
        if self.editors.is_open() || self.notebook.editor.is_some() {
            return true;
        }
        match failed {
            watch::FailedWrite::Task { .. } => self.planner.composer.is_some(),
            watch::FailedWrite::Rename { project_id, .. } => self.nav.open != Some(*project_id),
            watch::FailedWrite::Brief { project_id, .. } => self.nav.open != Some(*project_id),
            _ => false,
        }
    }

    fn restore_draft(&mut self, failed: watch::FailedWrite, error: Option<String>) -> Option<String> {
        match failed {
            watch::FailedWrite::Reply { update_id, body } => {
                let mut edit = TextEdit::new(&body);
                edit.focused = true;
                self.editors.reply_draft = edit;
                self.editors.replying_to = Some(update_id);
                Some(format!("reply-input-{update_id}"))
            }
            watch::FailedWrite::EditUpdate { update_id, body } => {
                let mut edit = TextEdit::new(&body);
                edit.focused = true;
                self.editors.edit_update_body = edit;
                self.editors.editing_update = Some(update_id);
                Some(format!("edit-body-{update_id}"))
            }
            watch::FailedWrite::Brief { project_id, body } => {
                let mut edit = TextEdit::new(body.as_deref().unwrap_or(""));
                edit.focused = true;
                self.editors.brief_draft = edit;
                self.editors.brief_editing = Some(project_id);
                Some("brief-input".to_string())
            }
            watch::FailedWrite::Rename { name, .. } => {
                let mut edit = TextEdit::new(&name);
                edit.focused = true;
                self.editors.editing = Some(edit);
                Some("rename".to_string())
            }
            watch::FailedWrite::Task { title, status } => {
                self.planner.composer = Some(status);
                self.planner.draft = TextEdit::new(&title);
                self.planner.source = None;
                self.planner.task_menu = None;
                self.nav.tab = Tab::Tasks;
                Some("planner-task-draft".to_string())
            }
            watch::FailedWrite::CreatePage(draft) => {
                self.notebook.pending_open_created = false;
                self.notebook.editor = Some(notebook::Editor::from_failed_draft(None, draft, error));
                self.notebook.open = None;
                self.nav.tab = Tab::Notebook;
                Some("nb-f-title".to_string())
            }
            watch::FailedWrite::RevisePage { id, draft } => {
                self.notebook.editor = Some(notebook::Editor::from_failed_draft(Some(id), draft, error));
                self.notebook.open = None;
                self.nav.tab = Tab::Notebook;
                Some("nb-f-title".to_string())
            }
        }
    }

    fn restore_failed(&mut self, failed: watch::FailedWrite, error: Option<String>, tx: &mut Tx) {
        if self.needs_failed_retry(&failed) {
            self.pending_failed.push((failed, error));
            return;
        }
        if let Some(key) = self.restore_draft(failed, error) {
            tx.focus_when_shown(key, false);
        }
    }

    pub fn select_tab(&mut self, tab: Tab, tx: &mut Tx) {
        if self.select_tab_state(tab) {
            tx.instant();
        }
    }

    fn select_tab_state(&mut self, tab: Tab) -> bool {
        let leaving_notebook_subview = tab == Tab::Notebook
            && (self.notebook.open.is_some() || self.notebook.editor.is_some() || self.notebook.shelf != notebook::Shelf::All);
        let instant = self.nav.tab != tab || self.nav.open.is_some() || leaving_notebook_subview;
        if self.nav.open.is_some() {
            self.close_project();
        } else {
            self.dismiss_menus();
            self.editors.editing_update = None;
            self.editors.stash_reply();
            self.nav.delete_confirm = None;
            self.close_lightbox();
        }
        self.nav.tab = tab;
        self.lightbox.dirty = true;
        match tab {
            Tab::Feed => {
                self.nav.home_filter = HomeFilter::All;
                self.nav.branch_filter = None;
                self.nav.timeline_selected = None;
            }
            Tab::Notebook => {
                self.notebook_shelf(notebook::Shelf::All);
            }
            Tab::Curator => {
                self.curator.close_picker();
            }
            Tab::Skills => {
                self.skills.reset_to_all();
            }
            Tab::Tasks | Tab::Calendar | Tab::Progress => {}
        }
        self.sync_search();
        instant
    }

    pub fn sync_search(&mut self) {
        let active = if self.search.palette_open {
            self.search.palette_query.text.trim()
        } else if self.nav.tab == Tab::Feed && self.nav.open.is_none() {
            self.search.feed.text.trim()
        } else {
            ""
        };
        if active != self.search.query {
            self.search.query = active.to_string();
            if self.search.query.is_empty() {
                self.search.snapshot_query.clear();
                self.search.hits.clear();
                self.lightbox.dirty = true;
            }
            if let Some(w) = &self.watcher {
                w.search(self.search.query.clone());
            }
        }
    }

    pub fn open_feeder_url(&mut self, url: &str) -> bool {
        let Some(rest) = url.strip_prefix("feeder://") else {
            return false;
        };
        let rest = rest.split(['?', '#']).next().unwrap_or("").trim_matches('/');
        if rest == "home" || rest == "feed" {
            self.close_project();
            self.close_settings();
            self.nav.home_filter = HomeFilter::All;
            self.nav.tab = Tab::Feed;
            return true;
        }
        if rest == "settings" {
            self.dismiss_menus();
            self.search.palette_open = false;
            self.close_lightbox();
            self.nav.settings_open = true;
            return true;
        }
        if rest == "curator" || rest == "gardener" {
            self.close_project();
            self.close_settings();
            self.nav.tab = Tab::Curator;
            return true;
        }
        if rest == "skills" {
            self.close_project();
            self.close_settings();
            self.nav.tab = Tab::Skills;
            return true;
        }
        if let Some(page) = rest.strip_prefix("notebook").or_else(|| rest.strip_prefix("library")) {
            self.close_project();
            self.close_settings();
            self.nav.tab = Tab::Notebook;
            if let Ok(id) = page.trim_start_matches('/').parse() {
                self.notebook_open_page(id);
            } else {
                self.notebook_shelf(notebook::Shelf::All);
            }
            return true;
        }
        if let Some(after) = rest.strip_prefix("project/") {
            let mut segs = after.split('/').filter(|s| !s.is_empty());
            let slug = segs.next().unwrap_or("");
            let update_id = match (segs.next(), segs.next()) {
                (Some("update"), Some(id)) => id.parse::<i64>().ok(),
                _ => None,
            };
            if !self.loaded {
                self.pending_url = Some(url.to_string());
                return true;
            }
            if let Some(sum) =
                self.projects.iter().find(|p| p.project.slug.eq_ignore_ascii_case(slug) || p.project.name.eq_ignore_ascii_case(slug))
            {
                let id = sum.project.id;
                self.open_project_at(id, update_id);
            } else {
                self.push_toast(
                    "missing-project-url",
                    ToastItem { title: format!("Project \"{slug}\" not found"), description: None, kind: ToastKind::Error },
                    Some(4.0),
                );
            }
            return true;
        }
        true
    }

    fn timeline_source(&self) -> (bool, &[FeedUpdate]) {
        let query = self.search.feed.text.trim();
        let using_db = !query.is_empty() && self.search.snapshot_query == query;
        (using_db, if using_db { &self.search.hits } else { &self.timeline })
    }

    pub fn filtered_timeline(&self) -> Vec<(&FeedUpdate, &ProjectSummary)> {
        let fold = Fold::default();
        let query = self.search.feed.text.trim();
        let (using_db, source) = self.timeline_source();
        source
            .iter()
            .filter_map(|u| {
                let sum = self.summary(u.project_id).filter(|sum| !sum.project.archived)?;
                let matches_scope = match self.nav.home_filter {
                    HomeFilter::All => true,
                    HomeFilter::NeedsYou => sum.needs_you,
                    HomeFilter::Working => sum.active_pulse.is_some(),
                };
                if !matches_scope {
                    return None;
                }
                if let Some(branch) = &self.nav.branch_filter
                    && u.branch.as_deref() != Some(branch.as_str())
                {
                    return None;
                }
                if !using_db
                    && !query.is_empty()
                    && !fold.contains(&u.body, query)
                    && !fold.contains(&sum.project.name, query)
                    && !fold.contains(&u.agent, query)
                    && !u.branch.as_deref().is_some_and(|b| fold.contains(b, query))
                {
                    return None;
                }
                Some((u, sum))
            })
            .collect()
    }

    pub fn find_update(&self, id: i64) -> Option<&FeedUpdate> {
        self.feed.iter().chain(&self.timeline).chain(&self.search.hits).find(|u| u.id == id)
    }

    pub fn find_media(&self, media_id: i64) -> Option<(&FeedUpdate, usize, Vec<MediaSlide>)> {
        for u in self.feed.iter().chain(&self.timeline).chain(&self.search.hits) {
            let slides = media_slides(u);
            if let Some(pos) = slides.iter().position(|m| m.id == media_id) {
                return Some((u, pos, slides));
            }
        }
        None
    }

    pub fn lightbox_ids(&self) -> Vec<i64> {
        let collect_update = |u: &FeedUpdate| media_slides(u).into_iter().map(|m| m.id).collect::<Vec<_>>();
        if let Some(open) = self.nav.open {
            if self.nav.feed_for == Some(open) { feed::visible_feed(self).into_iter().flat_map(collect_update).collect() } else { vec![] }
        } else {
            self.filtered_timeline().into_iter().flat_map(|(u, _)| collect_update(u)).collect()
        }
    }

    pub fn step_lightbox(&mut self, delta: isize) {
        let Some(current) = self.lightbox.open else { return };
        let ids = self.lightbox_ids();
        let Some(pos) = ids.iter().position(|&id| id == current) else { return };
        if ids.len() <= 1 {
            return;
        }
        let next = (pos as isize + delta).rem_euclid(ids.len() as isize) as usize;
        self.select_lightbox(ids[next]);
    }

    pub fn dark(&self, system_dark: bool) -> bool {
        match self.settings.theme {
            Theme::System => system_dark,
            Theme::Light => false,
            Theme::Dark => true,
        }
    }

    pub fn agent_icon(&self, agent: &str) -> Option<&Image> {
        self.agent_icons.get(agent)
    }

    pub fn summary(&self, id: i64) -> Option<&ProjectSummary> {
        self.projects.iter().find(|p| p.project.id == id)
    }

    fn reconcile_home_filter(&mut self) {
        if self.loaded && self.nav.home_filter != HomeFilter::All && home::ordered_active(self).is_empty() {
            self.nav.home_filter = HomeFilter::All;
        }
    }

    fn ask(&self) {
        if let Some(w) = &self.watcher {
            w.want(Want { project: self.nav.open, limit: self.limit, through_update: self.pending_scroll, visible: self.window_visible });
        }
    }

    fn pulse_halo_visible(&self) -> bool {
        if !self.window_visible {
            return false;
        }
        match self.nav.open {
            Some(id) => self.summary(id).is_some_and(|sum| !sum.project.archived && sum.active_pulse.is_some()),
            None => self.nav.tab == Tab::Feed && self.has_active_pulse(),
        }
    }

    fn poll_clipboard(&mut self, tx: &mut Tx) -> bool {
        let Some(rx) = &self.clipboard_image_rx else { return false };
        match rx.try_recv() {
            Ok(Ok(img)) => {
                tx.copy_rich(ClipboardContent::new("").with_image(img));
                self.mark_copied(CopyTarget::LightboxImage);
                self.push_toast(
                    "copy-image",
                    ToastItem { title: "Copied screenshot to clipboard".into(), description: None, kind: ToastKind::Info },
                    Some(2.5),
                );
                self.clipboard_image_rx = None;
                true
            }
            Ok(Err(err)) => {
                self.push_toast(
                    "copy-image-err",
                    ToastItem { title: "Couldn't copy image".into(), description: Some(err), kind: ToastKind::Error },
                    Some(4.0),
                );
                self.clipboard_image_rx = None;
                true
            }
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Disconnected) => {
                self.clipboard_image_rx = None;
                false
            }
        }
    }

    fn poll_agents(&mut self) -> bool {
        let need_tools = self.nav.settings_open || (self.loaded && self.projects.is_empty());
        self.agents.follow_scan(need_tools, self.wake.as_ref());
        let mut changed = self.agents.take();
        changed |= self.agents.poll();
        if let Some(cache) = &self.images {
            for (name, app) in self.agents.icons.drain(..) {
                self.agent_icons.entry(name).or_insert_with(|| {
                    let img = cache.app_icon(&app, 20.0);
                    if rune::tooling::headless_run().is_some() {
                        let _ = img.wait();
                    }
                    img
                });
            }
        }
        changed
    }

    fn apply_snapshot(&mut self, tx: &mut Tx) -> bool {
        let Some(snap) = self.watcher.as_ref().and_then(Watcher::take) else { return false };
        self.apply_loaded_snapshot(snap, tx)
    }

    fn apply_loaded_snapshot(&mut self, snap: Snapshot, tx: &mut Tx) -> bool {
        let was_loaded = self.loaded;
        if !self.loaded {
            tx.instant();
        }
        let max_id = snap.timeline.iter().map(|u| u.id).max().unwrap_or(0);
        if was_loaded && max_id > self.seen_max_update_id {
            if self.settings.notify_updates
                && rune::tooling::headless_run().is_none()
                && let Some(newest) = snap.timeline.iter().filter(|u| u.id > self.seen_max_update_id).max_by_key(|u| u.id)
            {
                let viewing_project = self.window_visible && self.nav.open == Some(newest.project_id);
                let viewing_feed = self.window_visible && self.nav.open.is_none() && self.nav.tab == Tab::Feed;
                #[cfg(target_os = "macos")]
                let active_here = notify::app_is_active() && (viewing_project || viewing_feed);
                #[cfg(not(target_os = "macos"))]
                let active_here = false;
                if !active_here {
                    let project = snap.projects.iter().find(|p| p.project.id == newest.project_id).map(|p| &p.project);
                    let name = project.map_or("Feeder", |p| p.name.as_str());
                    let link = project
                        .map_or_else(|| "feeder://feed".to_string(), |p| format!("feeder://project/{}/update/{}", p.slug, newest.id));
                    #[cfg(target_os = "macos")]
                    notify::post(&format!("{name} · {}", newest.agent), &newest.body, &link);
                }
            }
            self.seen_max_update_id = max_id;
        } else if !was_loaded {
            self.seen_max_update_id = max_id;
        }
        if snap.error.is_none() && snap.projects.is_empty() && !self.settings.onboarding_skipped && self.nav.onboarding_step.is_none() {
            self.nav.onboarding_step = Some(OnboardingStep::Connect);
        }
        let load_failed = failed_load_keeps_content(snap.error.is_some(), was_loaded);
        if !load_failed {
            self.projects = snap.projects;
            self.timeline = snap.timeline;
        }
        self.timeline_limit = snap.timeline_limit;
        if let Some(skills) = snap.skills {
            let wake = self.wake.clone();
            self.skills.set_skills(skills, wake.as_ref());
        }
        if let Some(events) = snap.skill_activity
            && !self.skills.scene_activity
        {
            self.skills.set_activity(events);
        }
        if let Some(installs) = snap.skill_installs {
            self.skills.installs = installs;
        }
        if let Some(disabled) = snap.disabled_skills {
            self.skills.disabled = disabled;
        }
        if let Some(blocks) = snap.skill_blocks {
            self.skills.blocks = blocks;
        }
        if let Some(suggestion) = snap.skill_suggestion {
            self.skills.set_suggestion(suggestion);
        }
        if let Some(workspace) = snap.workspace {
            self.planner.set_data(workspace);
        }
        if let Some(pages) = snap.pages {
            self.notebook.set_pages(pages);
            if self.notebook.open.is_some_and(|id| self.notebook.page(id).is_none()) {
                self.notebook.open = None;
            }
        }
        if let Some(id) = snap.created_page
            && self.notebook.pending_open_created
        {
            self.notebook.pending_open_created = false;
            if self.nav.tab == Tab::Notebook && self.notebook.editor.is_none() {
                self.notebook_open_page(id);
            }
        }
        let mutation_err = snap.mutation_error;
        if let Some(mut g) = snap.gardener {
            if let Some(chats) = &self.notebook.preview_chats {
                g.chats.clone_from(chats);
            }
            if let Some(changes) = &self.notebook.preview_changes {
                g.changes.clone_from(changes);
            }
            if let Some(backends) = &self.notebook.preview_backends {
                g.backends.clone_from(backends);
            }
            self.notebook
                .chat
                .in_flight_proposals
                .retain(|pid| g.proposals.iter().find(|p| p.id == *pid).is_some_and(|p| p.status == feeder_core::ProposalStatus::Pending));
            self.notebook.chat.in_flight_changes.retain(|cid| g.changes.iter().find(|c| c.id == *cid).is_some_and(|c| !c.is_reverted()));
            self.notebook.gardener = g;
        }
        if !load_failed {
            self.replies = snap.replies;
            self.review_statuses = snap.review_statuses;
            self.search.snapshot_query = snap.search_query;
            self.search.hits = snap.search_hits;
        }
        if load_failed {
            let message = snap.error.unwrap_or_default();
            if self.refresh_error.as_deref() != Some(message.as_str()) {
                self.push_toast(
                    "store-refresh-error",
                    ToastItem { title: "Couldn't refresh".into(), description: Some(message.clone()), kind: ToastKind::Error },
                    Some(6.0),
                );
            }
            self.refresh_error = Some(message);
        } else {
            self.refresh_error = None;
            self.error = snap.error;
        }
        self.loaded = true;
        self.reconcile_home_filter();
        if self.nav.auto_open_first_project && self.nav.open.is_none() && !self.projects.is_empty() {
            self.nav.auto_open_first_project = false;
            if let Some(first) = self.projects.iter().find(|p| !p.project.archived).or_else(|| self.projects.first()) {
                let id = first.project.id;
                self.open_project(id);
            }
        }
        if let Some(err) = &mutation_err {
            self.notebook.chat.in_flight_proposals.clear();
            self.notebook.chat.in_flight_changes.clear();
            self.skills.syncing = false;
            self.push_toast(
                "watcher-error",
                ToastItem { title: "Action failed".into(), description: Some(err.clone()), kind: ToastKind::Error },
                Some(5.0),
            );
        }
        if let Some(notice) = snap.skills_notice {
            self.push_toast(
                "skills-manage",
                ToastItem { title: notice.title, description: Some(notice.description), kind: ToastKind::Info },
                Some(4.0),
            );
        }
        if let Some(preview) = snap.skill_sync_preview
            && self.skills.sync_check == Some(skills::model::SyncCheck::Checking)
        {
            self.skills.sync_check = Some(match preview {
                Ok(preview) => skills::model::SyncCheck::Ready(preview),
                Err(error) => skills::model::SyncCheck::Failed(error),
            });
        }
        if let Some(msg) = snap.skills_sync_message {
            self.skills.syncing = false;
            self.push_toast(
                "skills-sync",
                ToastItem { title: "Skills synced".into(), description: Some(msg), kind: ToastKind::Info },
                Some(3.5),
            );
        }
        for failed in snap.failed_writes {
            self.restore_failed(failed, mutation_err.clone(), tx);
        }
        if let Some(url) = self.pending_url.take() {
            self.open_feeder_url(&url);
        }
        if !load_failed && snap.want.project == self.nav.open && snap.want.project.is_some() {
            self.feed = snap.feed;
            self.nav.feed_for = snap.want.project;
            if self.error.is_none()
                && let Some(target) = self.pending_scroll
                && snap.want.through_update == Some(target)
            {
                self.pending_scroll = None;
                if self.feed.iter().any(|update| update.id == target) {
                    self.limit = self.limit.max(self.feed.len());
                    tx.scroll_into_view(format!("u-{target}"));
                } else {
                    if self.nav.feed_selected == Some(target) {
                        self.nav.feed_selected = None;
                    }
                    self.editors.reply_drafts.remove(&target);
                    if self.editors.replying_to == Some(target) {
                        self.editors.replying_to = None;
                        self.editors.reply_draft = TextEdit::new("");
                    }
                    self.push_toast(
                        "missing-update-url",
                        ToastItem { title: "Update not found".into(), description: None, kind: ToastKind::Error },
                        Some(4.0),
                    );
                }
                self.ask();
            }
        }
        if let Some(id) = self.nav.open
            && self.loaded
            && self.error.is_none()
            && self.summary(id).is_none()
        {
            self.nav.open = None;
        }
        self.lightbox.dirty = true;
        if let Some(id) = self.lightbox.open
            && self.find_media(id).is_none()
        {
            self.close_lightbox();
        }
        if let Some(cache) = &self.images {
            for (agent, app) in snap.agent_apps {
                self.agent_icons.entry(agent).or_insert_with(|| {
                    let img = cache.app_icon(&app, 20.0);
                    if rune::tooling::headless_run().is_some() {
                        let _ = img.wait();
                    }
                    img
                });
            }
        }
        true
    }
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    if s.icon {
        return icon::view();
    }
    let inset = cx.titlebar_inset();
    let reduced_motion = cx.is_reduced_motion();
    REDUCED_MOTION.store(reduced_motion, Ordering::Relaxed);
    let p = style::palette(s.dark(cx.system_dark()));
    cx.foreground(p.text);
    let k = style::kit(&p);
    let mut layer = Vec::new();
    let show_onboarding =
        s.nav.open.is_none() && (s.nav.onboarding_step.is_some() || s.error.is_some() || !s.loaded || s.projects.is_empty());
    let shell = if s.nav.open.is_none() && s.nav.tab == Tab::Notebook {
        notebook::view(s, &p, &k, inset, reduced_motion, &mut layer)
    } else if s.nav.open.is_none() && s.nav.tab == Tab::Curator {
        gardener::shell_view(s, &p, &k, inset, reduced_motion, &mut layer)
    } else if s.nav.open.is_none() && s.nav.tab == Tab::Skills {
        skills::view(s, &p, &k, inset, reduced_motion, &mut layer)
    } else if s.nav.open.is_none() && s.nav.tab == Tab::Progress {
        standup::shell(s, &p, &k, inset, reduced_motion, &mut layer)
    } else if s.nav.open.is_none() && planner::is_planner(s.nav.tab) {
        planner::view(s, &p, &k, inset, reduced_motion, &mut layer)
    } else if show_onboarding {
        let header = chrome::bar(s, &p, &k, inset, el(), Some(widgets::tabs(s, &k)));
        let page = home::onboarding_or_empty(s, &p, &k);
        col().key("shell").w_full().h_full().child(header).child(page)
    } else {
        timeline::shell_view(s, &p, &k, inset, reduced_motion, &mut layer)
    };
    #[cfg(feeder_sparkle)]
    updater::view(s, &p, &k, &mut layer);
    layer.extend(chrome::palette(s, &p, &k));
    layer.extend(chrome::lightbox(s, inset, &p, &k, reduced_motion));
    layer.extend(chrome::delete_confirm(s, &p, &k));
    chrome::settings(s, &p, &k, &mut layer);
    standup::view(s, &p, &k, &mut layer);
    layer.extend(chrome::toasts(s, &p, &k));
    let feed_footer_gear =
        s.nav.tab == Tab::Feed && !show_onboarding && s.feed_pane.is_open() && s.projects.iter().any(|summary| summary.project.archived);
    let mut base = el()
        .key("root")
        .w_full()
        .h_full()
        .fill(p.bg)
        .on_layout_tx(|s: &mut State, r, tx| {
            if r[2] > 0.0 && r[3] > 0.0 && ((r[2] - s.window_size[0]).abs() > 0.5 || (r[3] - s.window_size[1]).abs() > 0.5) {
                s.window_size = [r[2], r[3]];
            } else {
                tx.live_only();
            }
        })
        .child(shell);
    if !feed_footer_gear {
        base = base.child(chrome::settings_corner(s, &p, &k, &mut layer));
    }
    rune_kit::root(base, layer.into_iter().map(El::raise))
}

fn setup(s: &mut State, wake: Waker) {
    #[cfg(feeder_sparkle)]
    updater::bind(wake.clone());
    if rune::tooling::headless_run().is_none()
        && let Err(error) = std::thread::Builder::new().name("feeder-skills-sync".into()).spawn(|| {
            feeder_core::setup::sync_installed_skills();
        })
    {
        s.error = Some(format!("Couldn't start the skills sync: {error}"));
    }
    s.wake = Some(wake.clone());
    s.images = Some(ImageCache::new(wake.clone()));
    match Watcher::start(wake) {
        Ok(watcher) => s.watcher = Some(watcher),
        Err(error) => s.error = Some(format!("Couldn't start the background watcher: {error}")),
    }
    s.ask();
}

fn poll(s: &mut State, clock: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    let pending = std::mem::take(&mut s.pending_failed);
    for (failed, error) in pending {
        s.restore_failed(failed, error, tx);
    }
    s.clock = clock;
    #[cfg(feeder_sparkle)]
    {
        changed |= updater::poll(s);
    }
    s.sync_search();
    changed |= s.notebook.chat.drain();
    changed |= s.skills.poll();
    let onboarding_curator =
        s.loaded && s.nav.open.is_none() && s.nav.tab == Tab::Feed && s.nav.onboarding_step == Some(OnboardingStep::Curator);
    let onboarding_connect =
        s.loaded && s.nav.open.is_none() && s.nav.tab == Tab::Feed && s.nav.onboarding_step == Some(OnboardingStep::Connect);
    let need_accounts = (s.nav.settings_open
        && matches!(s.nav.settings_page, widgets::SettingsPage::Curator | widgets::SettingsPage::Agents))
        || onboarding_curator
        || onboarding_connect;
    s.curator_sign_in.follow_accounts(need_accounts && s.notebook.preview_backends.is_none() && !s.agents.is_preview(), s.wake.as_ref());
    changed |= s.curator_sign_in.poll();
    if let Some(installed) = s.curator_sign_in.take_installed() {
        if s.notebook.preview_backends.is_none() {
            s.notebook.gardener.backends = installed.clone();
        }
        if let Some(w) = &s.watcher {
            w.set_backends(installed);
        }
        changed = true;
    }
    if let Some(backend) = s.curator_sign_in.take_connected() {
        s.curator.clear_model_failure(backend);
        changed = true;
    }
    changed |= s.curator.poll();
    changed |= s.poll_clipboard(tx);
    changed |= standup::poll(s, tx);
    if s.nav.settings_open && s.nav.settings_page == widgets::SettingsPage::Curator {
        let wake = s.wake.clone();
        for b in s.curator.prefs.enabled() {
            if s.notebook.gardener.backends.contains(&b) {
                s.curator.want_models(b, wake.as_ref());
            }
        }
    } else if s.nav.open.is_none()
        && s.nav.tab == Tab::Curator
        && let Some(b) = curator_settings::selected(s)
        && s.notebook.gardener.backends.contains(&b)
    {
        let wake = s.wake.clone();
        s.curator.want_models(b, wake.as_ref());
    }
    changed |= s.poll_agents();
    if let Some(due) = s.agents.next_nickname_due() {
        let wait = due.saturating_duration_since(std::time::Instant::now()).max(Duration::from_millis(50));
        tx.wake_after(wait);
    }
    if s.lightbox.open.is_some() && s.lightbox.zoom.gliding() && s.lightbox.zoom.poll(clock, tx) {
        changed = true;
    }

    if rune::tooling::headless_run().is_none()
        && let Some(id) = s.lightbox.open
        && s.lightbox.videos.get(&id).is_some_and(Player::is_playing)
    {
        if clock - s.last_video_tick >= 0.1 {
            s.last_video_tick = clock;
            changed = true;
        }
        tx.wake_after(Duration::from_millis(100));
    }

    if let Some(due) = s.toasts.next_due() {
        if clock + 1e-3 >= due {
            s.toasts.step(ToastEvent::Tick { now: clock });
            changed = true;
        }
        if let Some(next_due) = s.toasts.next_due() {
            tx.wake_after(Duration::from_secs_f64((next_due - clock).max(0.01)));
        }
    }

    changed |= s.apply_snapshot(tx);

    let unseen = s.unseen_count();
    if s.loaded
        && s.last_badge != Some(unseen)
        && rune::tooling::headless_run().is_none()
        && let Ok(slot) = window_slot().lock()
        && let Some(handle) = slot.as_ref()
    {
        let desc = if unseen == 1 { "1 unseen project".to_string() } else { format!("{unseen} unseen projects") };
        handle.set_taskbar(Taskbar::new().badge(u32::try_from(unseen).unwrap_or(u32::MAX), desc));
        s.last_badge = Some(unseen);
    }

    if s.lightbox.dirty {
        s.sync_media();
    }

    if rune::tooling::headless_run().is_none() && !REDUCED_MOTION.load(Ordering::Relaxed) && s.pulse_halo_visible() {
        if clock - s.last_pulse_tick >= 0.065 {
            s.last_pulse_tick = clock;
            changed = true;
        }
        tx.wake_after(Duration::from_millis(70));
    }

    let ready = s.lightbox.shots.values().chain(s.agent_icons.values()).filter(|i| i.is_ready()).count();
    if ready != s.lightbox.shots_ready {
        s.lightbox.shots_ready = ready;
        changed = true;
    }
    let now = now_ms();
    if let Some((_, copied_at)) = s.copy_feedback {
        let elapsed = now.saturating_sub(copied_at);
        if elapsed >= 2_000 {
            s.copy_feedback = None;
            changed = true;
        } else {
            let remaining = u64::try_from((2_000 - elapsed).max(50)).unwrap_or(2_000);
            tx.wake_after(Duration::from_millis(remaining + 50));
        }
    }
    if now - s.now >= 30_000 {
        s.now = now;
        changed = true;
    }
    tx.wake_after(Duration::from_secs(30));
    changed
}

fn is_app_icon_scene() -> bool {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--scene=app-icon" {
            return true;
        }
        if arg == "--scene" && args.next().as_deref() == Some("app-icon") {
            return true;
        }
    }
    false
}

#[cfg(target_os = "macos")]
fn system_font_faces() -> &'static [&'static [u8]] {
    let Ok(regular) = std::fs::read("/System/Library/Fonts/SFNS.ttf") else { return &[] };
    let Ok(italic) = std::fs::read("/System/Library/Fonts/SFNSItalic.ttf") else { return &[] };
    let faces: [&'static [u8]; 2] = [regular.leak(), italic.leak()];
    Box::leak(Box::new(faces))
}

fn main() {
    let mut app = rune::App::new(AppSpec::<State> {
        min_size: Some((640.0, 480.0)),
        scenes: scenes::scenes(),
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(keys::on_key),
        families: style::FONT_FAMILIES,
        #[cfg(target_os = "macos")]
        fonts: system_font_faces(),
        ..AppSpec::new("Feeder", (1180.0, 760.0), State::new, view)
    })
    .titlebar(rune::Titlebar::new(TOOLBAR_HEIGHT).traffic_lights(18.0, (TOOLBAR_HEIGHT - 14.0) / 2.0))
    .on_visibility(|s, visible, _| {
        s.window_visible = visible;
        s.ask();
    })
    .keep_running()
    .standard_menus()
    .on_window(|handle| {
        #[cfg(target_os = "macos")]
        notify::start();
        #[cfg(feeder_sparkle)]
        updater::start();
        if let Ok(mut slot) = window_slot().lock() {
            *slot = Some(handle.clone());
        }
    })
    .on_reopen(|_s, _visible, _tx| false)
    .on_open_url(|s, url, _tx| {
        if s.open_feeder_url(url)
            && let Ok(slot) = window_slot().lock()
            && let Some(handle) = slot.as_ref()
        {
            handle.open();
            handle.focus();
        }
    });
    if is_app_icon_scene() {
        app = app.window_options(rune::WindowOptions { transparent: true, ..Default::default() });
    }
    app.run();
}

#[cfg(test)]
mod tests {
    use super::*;
    use feeder_core::{Orb, Project, TaskStatus};

    fn sample_summary(id: i64, slug: &str, name: &str) -> ProjectSummary {
        ProjectSummary {
            project: Project {
                id,
                slug: slug.into(),
                name: name.into(),
                path: None,
                orb: Orb::generate(&[]),
                created_at: 1_000,
                archived: false,
                seen_at: None,
                pinned: false,
                brief: None,
            },
            updates: 1,
            last_update_id: Some(99),
            last_at: Some(2_000),
            last_agent: Some("Codex".into()),
            last_via: None,
            last_body: Some("Changed: hello".into()),
            pending: None,
            needs_you: false,
            unread_replies: 0,
            open_todos: 0,
            active_pulse: None,
        }
    }

    fn sample_update(id: i64, project_id: i64, body: &str) -> FeedUpdate {
        FeedUpdate {
            id,
            project_id,
            agent: "Claude Code".into(),
            body: body.into(),
            screenshot: None,
            media: Vec::new(),
            media_w: None,
            media_h: None,
            branch: Some("feat/search".into()),
            diff_stat: Some("1 file changed, +4 -1".into()),
            commit_sha: Some("abc1234".into()),
            created_at: 1_500,
            attention_dismissed_at: None,
            via: None,
        }
    }

    #[test]
    fn a_second_failed_draft_waits_instead_of_overwriting_the_first() {
        let mut s = State::new();
        let first = watch::FailedWrite::Reply { update_id: 10, body: "first draft".into() };
        let second = watch::FailedWrite::Reply { update_id: 11, body: "second draft".into() };

        assert!(!s.needs_failed_retry(&first));
        assert_eq!(s.restore_draft(first, None).as_deref(), Some("reply-input-10"));
        assert_eq!(s.editors.reply_draft.text, "first draft");

        assert!(s.needs_failed_retry(&second), "the editor slot already holds another draft");
        s.pending_failed.push((second, None));
        assert_eq!(s.editors.reply_draft.text, "first draft", "the visible draft is untouched");

        s.editors.close();
        let queued = std::mem::take(&mut s.pending_failed);
        assert_eq!(queued.len(), 1);
        let (failed, error) = queued.into_iter().next().expect("the second draft is queued");
        assert!(!s.needs_failed_retry(&failed));
        assert_eq!(s.restore_draft(failed, error).as_deref(), Some("reply-input-11"));
        assert_eq!(s.editors.reply_draft.text, "second draft");
    }

    #[test]
    fn a_failed_task_title_comes_back_into_the_composer() {
        let mut s = State::new();
        let failed = watch::FailedWrite::Task { title: "Ship the fix".into(), status: TaskStatus::Doing };
        assert!(!s.needs_failed_retry(&failed));
        assert_eq!(s.restore_draft(failed, None).as_deref(), Some("planner-task-draft"));
        assert_eq!(s.planner.composer, Some(TaskStatus::Doing));
        assert_eq!(s.planner.draft.text, "Ship the fix");
        assert_eq!(s.nav.tab, Tab::Tasks);
    }

    #[test]
    fn a_failed_task_waits_while_another_task_draft_is_open() {
        let mut s = State::new();
        s.planner.composer = Some(TaskStatus::Todo);
        s.planner.draft = TextEdit::new("still typing this one");
        let failed = watch::FailedWrite::Task { title: "older attempt".into(), status: TaskStatus::Doing };
        assert!(s.needs_failed_retry(&failed));
        assert_eq!(s.planner.draft.text, "still typing this one");
        assert_eq!(s.planner.composer, Some(TaskStatus::Todo));
    }

    #[test]
    fn a_failed_rename_keeps_the_typed_name_on_screen() {
        let mut s = State::new();
        s.projects.push(sample_summary(2, "beta", "Beta"));
        s.nav.open = Some(2);

        let failed = watch::FailedWrite::Rename { project_id: 2, name: "Beta Two".into() };
        assert!(!s.needs_failed_retry(&failed));
        assert_eq!(s.restore_draft(failed, None).as_deref(), Some("rename"));
        assert_eq!(s.editors.editing.as_ref().map(|edit| edit.text.as_str()), Some("Beta Two"));

        s.editors.close();
        let elsewhere = watch::FailedWrite::Rename { project_id: 7, name: "Gamma".into() };
        assert!(s.needs_failed_retry(&elsewhere), "a rename waits until its own project is back on screen");
    }

    #[test]
    fn a_failed_load_keeps_the_projects_already_on_screen() {
        assert!(failed_load_keeps_content(true, true));
        assert!(!failed_load_keeps_content(true, false));
        assert!(!failed_load_keeps_content(false, true));
    }

    fn loaded_state_with_one_project() -> (State, Tx) {
        let mut s = State::new();
        let mut tx = Tx::default();
        let mut snap = Snapshot::default();
        snap.projects.push(sample_summary(1, "alpha", "Alpha"));
        s.apply_loaded_snapshot(snap, &mut tx);
        assert_eq!(s.projects.len(), 1);
        (s, tx)
    }

    fn failed_refresh(message: &str) -> Snapshot {
        Snapshot { error: Some(message.into()), ..Snapshot::default() }
    }

    #[test]
    fn a_toast_holds_its_time_while_the_pointer_is_over_the_stack() {
        let mut s = State::new();
        s.push_toast("archive", ToastItem { title: "Archived".into(), description: None, kind: ToastKind::Info }, Some(4.0));

        s.toasts.step(ToastEvent::PointerOver { now: 1.0 });
        s.toasts.step(ToastEvent::Tick { now: 10.0 });
        assert_eq!(s.toasts.entries().len(), 1, "the pointer pauses the countdown");

        s.toasts.step(ToastEvent::PointerLeft { now: 10.0 });
        let due = s.toasts.next_due().expect("the countdown resumes once the pointer leaves");
        assert!(due > 10.0);
    }

    #[test]
    fn refresh_error_keeps_the_loaded_projects_and_toasts_once() {
        let (mut s, mut tx) = loaded_state_with_one_project();

        s.apply_loaded_snapshot(failed_refresh("busy"), &mut tx);

        assert!(s.error.is_none(), "the Feed must not fall back to the store error page");
        assert_eq!(s.projects.len(), 1);
        assert_eq!(s.refresh_error.as_deref(), Some("busy"));
        assert_eq!(s.toasts.entries().len(), 1);
        assert_eq!(s.toasts.entries()[0].key, "store-refresh-error");
    }

    #[test]
    fn refresh_error_repeated_does_not_stack_toasts() {
        let (mut s, mut tx) = loaded_state_with_one_project();

        s.apply_loaded_snapshot(failed_refresh("busy"), &mut tx);
        s.apply_loaded_snapshot(failed_refresh("busy"), &mut tx);

        assert_eq!(s.toasts.entries().len(), 1);
        assert_eq!(s.refresh_error.as_deref(), Some("busy"));
    }

    #[test]
    fn refresh_error_clears_on_the_next_good_snapshot() {
        let (mut s, mut tx) = loaded_state_with_one_project();

        s.apply_loaded_snapshot(failed_refresh("busy"), &mut tx);
        assert!(s.refresh_error.is_some());

        s.apply_loaded_snapshot(Snapshot::default(), &mut tx);

        assert!(s.refresh_error.is_none());
        assert!(s.error.is_none());
    }

    #[test]
    fn refresh_error_before_the_first_load_stays_a_store_error() {
        let mut s = State::new();
        let mut tx = Tx::default();

        s.apply_loaded_snapshot(failed_refresh("no such table"), &mut tx);

        assert_eq!(s.error.as_deref(), Some("no such table"));
        assert!(s.refresh_error.is_none());
        assert!(s.toasts.entries().is_empty());
    }

    #[test]
    fn state_groups_start_closed_with_lightbox_defaults() {
        let s = State::new();
        assert_eq!(s.nav.tab, Tab::Feed);
        assert!(s.nav.open.is_none());
        assert!(!s.nav.settings_open);
        assert!(!s.search.palette_open);
        assert!(s.search.hits.is_empty());
        assert!(s.lightbox.open.is_none());
        assert_eq!(s.lightbox.split, 0.5);
    }

    #[test]
    fn opening_an_editor_closes_the_previous_one() {
        let mut s = State::new();
        assert!(!s.editors.is_open());
        s.open_editor(EditorTarget::Brief(7), TextEdit::new("brief"));
        assert_eq!(s.editors.brief_editing, Some(7));
        s.open_editor(EditorTarget::Update(9), TextEdit::new("update"));
        assert_eq!(s.editors.brief_editing, None);
        assert!(s.editors.brief_draft.text.is_empty());
        assert_eq!(s.editors.editing_update, Some(9));
        s.open_editor(EditorTarget::Reply(11), TextEdit::new("reply"));
        assert_eq!(s.editors.editing_update, None);
        assert_eq!(s.editors.reply_draft.text, "reply");
        s.open_editor(EditorTarget::Rename, TextEdit::new("rename"));
        assert_eq!(s.editors.replying_to, None);
        assert_eq!(s.editors.editing.as_ref().map(|edit| edit.text.as_str()), Some("rename"));
        assert!(s.editors.is_open());
    }

    #[test]
    fn feeder_urls_route_cleanly() {
        let mut s = State::new();
        s.loaded = true;
        s.projects.push(sample_summary(7, "alpha", "Alpha"));

        assert!(!s.open_feeder_url("https://example.com"));
        assert!(s.open_feeder_url("feeder://feed"));
        assert_eq!(s.nav.tab, Tab::Feed);
        assert_eq!(s.nav.open, None);

        assert!(s.open_feeder_url("feeder://settings"));
        assert!(s.nav.settings_open);

        assert!(s.open_feeder_url("feeder://curator"));
        assert_eq!(s.nav.tab, Tab::Curator);
        assert_eq!(s.nav.open, None);
        assert_eq!(Tab::PRIMARY.iter().position(|t| *t == s.nav.tab), None);

        assert!(s.open_feeder_url("feeder://notebook/3"));
        assert_eq!(s.nav.tab, Tab::Notebook);
        assert_eq!(s.notebook.open, Some(3));

        assert!(s.open_feeder_url("feeder://skills"));
        assert_eq!(s.nav.tab, Tab::Skills);
        assert_eq!(s.nav.open, None);

        assert!(s.open_feeder_url("feeder://library/4"));
        assert_eq!(s.nav.tab, Tab::Notebook);
        assert_eq!(s.notebook.open, Some(4));

        assert!(s.open_feeder_url("feeder://library"));
        assert_eq!(s.nav.tab, Tab::Notebook);
        assert_eq!(s.notebook.open, None);
        assert_eq!(s.notebook.shelf, notebook::Shelf::All);

        assert!(s.open_feeder_url("feeder://project/alpha/update/42"));
        assert_eq!(s.nav.open, Some(7));
        assert_eq!(s.nav.tab, Tab::Feed);
        assert_eq!(s.nav.feed_selected, Some(42));
        assert_eq!(s.pending_scroll, Some(42));

        assert!(s.open_feeder_url("feeder://home"));
        assert_eq!(s.nav.tab, Tab::Feed);
        assert_eq!(s.nav.open, None);

        assert!(s.open_feeder_url("feeder://project/missing"));
        assert_eq!(s.toasts.entries().len(), 1);
    }

    #[test]
    fn top_level_tabs_always_reset_to_feed_and_keep_curator_independent() {
        let mut s = State::new();
        s.projects.push(sample_summary(1, "alpha", "Alpha"));

        s.select_tab_state(Tab::Curator);
        assert_eq!(s.nav.tab, Tab::Curator);
        assert_eq!(Tab::PRIMARY.iter().position(|t| *t == s.nav.tab), None);

        s.select_tab_state(Tab::Notebook);
        assert_eq!(s.nav.tab, Tab::Notebook);
        assert_eq!(s.notebook.shelf, notebook::Shelf::All);
        assert_eq!(s.notebook.open, None);
        assert!(s.notebook.editor.is_none());

        s.notebook.shelf = notebook::Shelf::Topic("rust".into());
        s.notebook.open = Some(42);
        assert!(s.select_tab_state(Tab::Notebook));
        assert_eq!(s.notebook.shelf, notebook::Shelf::All);
        assert_eq!(s.notebook.open, None);

        s.skills.open = Some("rust-best-practices".into());
        s.skills.shelf = skills::SkillShelf::Collection("domain:engineering".into());
        s.skills.status_filter = skills::StatusFilter::Edited;
        s.skills.detail = Some(skills::SkillDetail {
            name: "rust-best-practices".into(),
            active_file: feeder_core::skills::SKILL_FILE.into(),
            content_hash: "h".into(),
            files: Vec::new(),
            frontmatter: Vec::new(),
            copy_source: None,
            body: None,
            error: None,
        });
        assert!(s.select_tab_state(Tab::Skills));
        assert_eq!(s.nav.tab, Tab::Skills);
        assert!(s.skills.open.is_none() && s.skills.detail.is_none());
        assert_eq!(s.skills.shelf, skills::SkillShelf::All);
        assert_eq!(s.skills.status_filter, skills::StatusFilter::All);

        s.open_project(1);
        s.nav.home_filter = HomeFilter::Working;
        s.nav.branch_filter = Some("feat/x".into());
        assert!(s.select_tab_state(Tab::Feed));
        assert_eq!(s.nav.tab, Tab::Feed);
        assert_eq!(s.nav.open, None);
        assert_eq!(s.nav.home_filter, HomeFilter::All);
        assert_eq!(s.nav.branch_filter, None);
    }

    #[test]
    fn open_project_preseeds_feed_from_timeline() {
        let mut s = State::new();
        s.projects.push(sample_summary(1, "alpha", "Alpha"));
        s.projects.push(sample_summary(2, "beta", "Beta"));
        s.timeline.push(sample_update(10, 1, "Done: alpha update."));
        s.timeline.push(sample_update(11, 2, "Done: beta update."));
        s.timeline.push(sample_update(12, 1, "Done: second alpha."));

        s.open_project(1);
        assert_eq!(s.nav.open, Some(1));
        assert_eq!(s.nav.feed_for, Some(1));
        assert_eq!(s.feed.iter().map(|u| u.id).collect::<Vec<_>>(), vec![10, 12]);
    }

    #[test]
    fn archiving_pushes_undo_toast() {
        let mut s = State::new();
        s.projects.push(sample_summary(3, "beta", "Beta"));
        s.set_archived(3, true);
        assert!(s.projects[0].project.archived);
        let front = s.toasts.front().unwrap();
        assert_eq!(front.options.kind, ToastKind::UndoArchive { project_id: 3, was_archived: false });
    }

    #[test]
    fn filtered_timeline_uses_db_search_hits_and_branch_and_needs_you() {
        let mut s = State::new();
        let mut sum = sample_summary(1, "alpha", "Alpha");
        sum.needs_you = true;
        sum.last_update_id = Some(99);
        sum.pending =
            Some(feeder_core::PendingAttention { update_id: 99, body: "Done: fixed search.\n\nDecision needed: keep legacy?".into() });
        s.projects.push(sum);
        s.search.feed = TextEdit::new("fts5");
        s.search.snapshot_query = "fts5".into();
        s.search.hits.push(sample_update(99, 1, "Done: fixed search.\n\nDecision needed: keep legacy?"));
        s.search.hits.push(sample_update(50, 1, "Done: earlier.\n\nDecision needed: old question?"));
        let visible = s.filtered_timeline();
        assert_eq!(visible.len(), 2);
        let open: Vec<i64> = visible.iter().filter(|(u, _)| s.is_open_attention(u)).map(|(u, _)| u.id).collect();
        assert_eq!(open, vec![99]);

        s.toggle_branch_filter("feat/other");
        assert!(s.filtered_timeline().is_empty());
        s.toggle_branch_filter("feat/other");

        s.dismiss_attention(99);
        assert!(!s.projects[0].needs_you);
        assert!(!s.is_open_attention(&s.search.hits[0]));
        assert_eq!(s.toasts.front().unwrap().options.kind, ToastKind::UndoDismiss { update_id: 99 });

        s.undismiss_attention(99);
        assert!(s.projects[0].needs_you);
        assert!(s.is_open_attention(&s.search.hits[0]));
    }

    #[test]
    fn pulse_halo_only_animates_when_actually_visible() {
        let mut s = State::new();
        let mut pulsing = sample_summary(1, "alpha", "Alpha");
        pulsing.active_pulse = Some(feeder_core::Pulse {
            project_id: 1,
            agent: "Claude Code".into(),
            branch: None,
            status: "Working".into(),
            updated_at: 100,
            expires_at: 200,
        });
        let quiet = sample_summary(2, "beta", "Beta");
        s.projects = vec![pulsing, quiet];

        s.nav.tab = Tab::Feed;
        assert!(s.pulse_halo_visible());
        s.nav.tab = Tab::Notebook;
        assert!(!s.pulse_halo_visible());

        s.nav.open = Some(2);
        assert!(!s.pulse_halo_visible(), "a quiet open project does not tick for another project's pulse");
        s.nav.open = Some(1);
        assert!(s.pulse_halo_visible());
        s.window_visible = false;
        assert!(!s.pulse_halo_visible());
    }

    #[test]
    fn empty_edits_stay_open_and_rapid_replies_get_distinct_temp_ids() {
        let mut s = State::new();
        s.projects.push(sample_summary(1, "alpha", "Alpha"));
        s.feed.push(sample_update(10, 1, "Initial body"));

        s.editors.editing_update = Some(10);
        s.editors.edit_update_body = TextEdit::new("   ");
        s.save_update_edit();
        assert_eq!(s.editors.editing_update, Some(10), "blank edit must stay open instead of discarding silently");

        s.editors.replying_to = Some(10);
        s.editors.reply_draft = TextEdit::new("   ");
        s.submit_reply(10);
        assert_eq!(s.editors.replying_to, Some(10), "blank reply must stay open");

        s.editors.reply_draft = TextEdit::new("First reply");
        s.submit_reply(10);
        s.editors.replying_to = Some(10);
        s.editors.reply_draft = TextEdit::new("Second reply");
        s.submit_reply(10);
        let ids: Vec<i64> = s.replies[&10].iter().map(|r| r.id).collect();
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1]);
    }

    fn sample_flag(id: i64, project_id: Option<i64>, source_update_id: Option<i64>) -> feeder_core::Flag {
        feeder_core::Flag {
            id,
            kind: feeder_core::FlagKind::Missing,
            page_id: None,
            project_id,
            agent: "you".into(),
            note: "Remember this".into(),
            suggestion: None,
            status: feeder_core::FlagStatus::Open,
            resolution: None,
            resolved_by: None,
            change_id: None,
            created_at: 0,
            resolved_at: None,
            source_update_id,
        }
    }

    #[test]
    fn flagged_update_stays_marked_until_its_flag_closes() {
        let mut s = State::new();
        s.notebook.gardener.open_flags.push(sample_flag(1, Some(1), Some(10)));
        assert!(s.open_flag_for_update(10));
        assert!(!s.open_flag_for_update(11));
        s.notebook.gardener.open_flags.clear();
        assert!(!s.open_flag_for_update(10));
    }

    #[test]
    fn review_card_counts_only_flags_in_the_chat_scope() {
        let mut s = State::new();
        s.notebook.gardener.open_flags.push(sample_flag(1, Some(1), Some(10)));
        s.notebook.gardener.open_flags.push(sample_flag(2, Some(2), Some(20)));
        assert_eq!(gardener::scoped_flags(&s).len(), 2);
        s.notebook.chat.scope = feeder_core::gardener::Scope::Project(1);
        let ids: Vec<i64> = gardener::scoped_flags(&s).iter().map(|f| f.id).collect();
        assert_eq!(ids, vec![1]);
    }

    #[test]
    fn home_shows_the_question_behind_needs_you() {
        let mut sum = sample_summary(1, "alpha", "Alpha");
        sum.needs_you = true;
        sum.pending = Some(feeder_core::PendingAttention {
            update_id: 99,
            body: "Done: drafted pricing.\n\nDecision needed: should EU prices include tax?".into(),
        });
        assert_eq!(home::needs_you_question(&sum).as_deref(), Some("Should EU prices include tax?"));
        sum.pending = None;
        assert_eq!(home::needs_you_question(&sum), None);
    }

    #[test]
    fn lightbox_compare_orders_before_and_after_chronologically() {
        let mut s = State::new();
        let mut older = sample_update(10, 1, "Older");
        older.created_at = 1_000;
        older.screenshot = Some("/tmp/older.png".into());
        let mut newer = sample_update(11, 1, "Newer");
        newer.created_at = 2_000;
        newer.media = vec![
            feeder_core::MediaAttachment {
                id: 201,
                update_id: 11,
                position: 0,
                path: "/tmp/a.png".into(),
                width: None,
                height: None,
                caption: None,
            },
            feeder_core::MediaAttachment {
                id: 202,
                update_id: 11,
                position: 1,
                path: "/tmp/b.png".into(),
                width: None,
                height: None,
                caption: None,
            },
        ];
        s.feed = vec![newer, older];

        assert_eq!(s.lightbox_compare_pair(-10, 201), Some((-10, 201)));
        assert_eq!(s.lightbox_compare_pair(201, -10), Some((-10, 201)));
        assert_eq!(s.lightbox_compare_pair(202, 201), Some((201, 202)));
    }

    #[test]
    fn review_status_hides_flag_action_and_home_filter_resets_when_empty() {
        let mut s = State::new();
        s.loaded = true;
        let mut sum = sample_summary(1, "alpha", "Alpha");
        sum.needs_you = false;
        s.projects.push(sum);
        s.nav.home_filter = HomeFilter::NeedsYou;
        s.reconcile_home_filter();
        assert_eq!(s.nav.home_filter, HomeFilter::All);

        assert!(!s.update_is_flagged_or_reviewed(10));
        s.review_statuses.insert(10, FeedReviewStatus::Dismissed);
        assert!(!s.update_is_flagged_or_reviewed(10));
        s.review_statuses.insert(10, FeedReviewStatus::Queued);
        assert!(s.update_is_flagged_or_reviewed(10));
        s.review_statuses.insert(10, FeedReviewStatus::Reviewed { note_id: Some(7) });
        assert!(s.update_is_flagged_or_reviewed(10));
    }

    #[test]
    fn shortcut_digits_follow_the_tab_table() {
        let expected = [
            (0, '1', Tab::Feed),
            (1, '2', Tab::Tasks),
            (2, '3', Tab::Notebook),
            (3, '4', Tab::Skills),
            (4, '5', Tab::Curator),
            (5, '6', Tab::Progress),
        ];
        for (index, digit, tab) in expected {
            assert_eq!(Tab::ALL[index], tab);
            assert_eq!(tab.shortcut_digit(), Some(digit));
            assert_eq!(Tab::from_shortcut_digit(digit), Some(tab));
            assert_eq!(char::from_digit(index as u32 + 1, 10), Some(digit));
        }
        assert!(!Tab::ALL.contains(&Tab::Calendar), "Calendar has no digit");
        assert_eq!(Tab::Calendar.shortcut_digit(), None);
        assert_eq!(Tab::from_shortcut_digit('7'), None);
        assert_eq!(Tab::Curator.shortcut_label().as_deref(), Some("⌘5"));
    }

    #[test]
    fn onboarding_steps_advance_retreat_and_reset_on_reopen() {
        assert_eq!(OnboardingStep::Connect.index(), 0);
        assert_eq!(OnboardingStep::Connect.prev(), None);
        assert_eq!(OnboardingStep::Connect.next(), Some(OnboardingStep::FirstUpdate));
        assert_eq!(OnboardingStep::FirstUpdate.index(), 1);
        assert_eq!(OnboardingStep::FirstUpdate.prev(), Some(OnboardingStep::Connect));
        assert_eq!(OnboardingStep::FirstUpdate.next(), Some(OnboardingStep::Curator));
        assert_eq!(OnboardingStep::Curator.index(), 2);
        assert_eq!(OnboardingStep::Curator.prev(), Some(OnboardingStep::FirstUpdate));
        assert_eq!(OnboardingStep::Curator.next(), None);

        let mut s = State::new();
        s.nav.onboarding_step = Some(OnboardingStep::Curator);
        s.finish_onboarding();
        assert!(s.settings.onboarding_skipped);
        assert_eq!(s.nav.onboarding_step, None);

        s.start_onboarding();
        assert!(!s.settings.onboarding_skipped);
        assert_eq!(s.nav.onboarding_step, Some(OnboardingStep::Connect));
    }

    #[test]
    fn reply_drafts_persist_across_updates_and_navigation() {
        let mut s = State::new();
        let mut tx = Tx::default();

        s.start_reply(10, &mut tx);
        s.editors.reply_draft = TextEdit::new("Ship 0.5.31 after testing");
        s.start_reply(10, &mut tx);
        assert_eq!(s.editors.reply_draft.text, "Ship 0.5.31 after testing");

        s.start_reply(20, &mut tx);
        assert_eq!(s.editors.replying_to, Some(20));
        assert_eq!(s.editors.reply_draft.text, "");
        s.editors.reply_draft = TextEdit::new("Hold off on the migration");

        s.close_project();
        assert_eq!(s.editors.replying_to, None);
        assert_eq!(s.editors.reply_draft.text, "");

        s.start_reply(10, &mut tx);
        assert_eq!(s.editors.reply_draft.text, "Ship 0.5.31 after testing");

        s.submit_reply(10);
        assert_eq!(s.editors.replying_to, None);
        s.start_reply(10, &mut tx);
        assert_eq!(s.editors.reply_draft.text, "");

        s.start_reply(20, &mut tx);
        assert_eq!(s.editors.reply_draft.text, "Hold off on the migration");
        s.discard_reply();
        s.start_reply(20, &mut tx);
        assert_eq!(s.editors.reply_draft.text, "");
    }
}
