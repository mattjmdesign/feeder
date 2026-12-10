use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;

use feeder_core::{CalendarEvent, Task, TaskStatus, ago, day_key, local_day_start, local_time};
use rune::{
    Align, Color, Cursor, Drag, El, Icon, Key, KeyEvent, Phase, PointerPress, ScrollSpec, TextEdit, Transition, Tx, col, el, icon, oklch,
    row, text, text_input,
};
use rune_kit::shell::{SidebarPeek, SidebarToggle};
use rune_kit::{
    Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, Menu, MenuItem, Placement, SidebarHeader, SidebarRow,
    SplitView, Toolbar, context_menu, scroll_bar,
};

use crate::style::{self, Palette};
use crate::watch::{WorkspaceData, WorkspaceOp};
use crate::{State, Tab};

const HOUR_H: f32 = 48.0;
const GUTTER_W: f32 = 56.0;
const SHORT_EVENT_H: f32 = 38.0;
const ROOMY_CHROME_W: f32 = 356.0;
const ROOMY_COLUMN_W: f32 = 200.0;
const WIDE_WEEK_W: f32 = 900.0;
const NARROW_DAYS: usize = 3;
const COMPACT_TITLE_W: f32 = 780.0;
const FIRST_HOUR: u16 = 7;
const LAST_HOUR: u16 = 21;
const FRESH_MS: i64 = 26 * 3_600_000;

pub(crate) static PLANNER_ICON: Icon = Icon {
    name: "planner-home",
    view: 16.0,
    body: r#"<rect x="2.25" y="2.25" width="11.5" height="11.5" rx="3" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="m5.5 8.1 1.75 1.75 3.25-3.6" stroke="currentColor" stroke-width="1.35" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub(crate) static TASKS_ICON: Icon = Icon {
    name: "planner-tasks",
    view: 16.0,
    body: r#"<path d="m2.5 4.25 1.25 1.25 2-2.25M2.5 10.25l1.25 1.25 2-2.25" stroke="currentColor" stroke-width="1.3" fill="none" stroke-linecap="round" stroke-linejoin="round"/><path d="M8 4.5h5.5M8 10.5h5.5" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

pub(crate) static CALENDAR_ICON: Icon = Icon {
    name: "planner-calendar",
    view: 16.0,
    body: r#"<rect x="2.25" y="3.25" width="11.5" height="10.5" rx="2" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="M2.5 6.5h11M5.5 1.9v2.6M10.5 1.9v2.6" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

static CHECK_ICON: Icon = Icon {
    name: "planner-check",
    view: 16.0,
    body: r#"<path d="m4.5 8.25 2.25 2.25 4.75-5" stroke="currentColor" stroke-width="1.6" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static OPEN_LINK_ICON: Icon = Icon {
    name: "planner-open-link",
    view: 16.0,
    body: r#"<path d="M6.25 3.75h6v6M12.25 3.75 4.75 11.25" stroke="currentColor" stroke-width="1.4" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static MORE_ICON: Icon = Icon {
    name: "planner-more",
    view: 16.0,
    body: r#"<circle cx="4" cy="8" r="1" fill="currentColor"/><circle cx="8" cy="8" r="1" fill="currentColor"/><circle cx="12" cy="8" r="1" fill="currentColor"/>"#,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoveTarget {
    Task(i64),
    Event(i64),
}

#[derive(Default)]
pub struct Planner {
    pub data: WorkspaceData,
    pub loaded: bool,
    pub source: Option<String>,
    pub show_done: bool,
    pub week_offset: i64,
    pub composer: Option<TaskStatus>,
    pub draft: TextEdit,
    pub event_menu: Option<(i64, i64, PointerPress)>,
    pub task_menu: Option<(i64, Option<PointerPress>)>,
    pub confirm_remove: Option<RemoveTarget>,
    pub cal_view_h: f32,
    pub tasks_w: f32,
    pub columns: [Option<[f32; 4]>; 3],
    pub drag: Option<TaskDrag>,
    revision: u64,
    sources_cache: SourcesCache,
    categories_cache: CategoriesCache,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DataStamp {
    revision: u64,
    tasks: usize,
    events: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CategoryStamp {
    data: DataStamp,
    projects: usize,
    project_ids: i64,
}

type SourcesCache = Cell<Option<(DataStamp, Rc<BTreeMap<String, usize>>)>>;
type CategoriesCache = Cell<Option<(CategoryStamp, Rc<Categories>)>>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TaskDrag {
    pub id: i64,
    pub offset: [f32; 2],
    pub over: Option<TaskStatus>,
}

const BOARD_STATUSES: [TaskStatus; 3] = [TaskStatus::Todo, TaskStatus::Doing, TaskStatus::Done];
const DRAG_START: f32 = 4.0;

fn column_index(status: TaskStatus) -> usize {
    match status {
        TaskStatus::Todo => 0,
        TaskStatus::Doing => 1,
        TaskStatus::Done => 2,
    }
}

fn column_at(columns: &[Option<[f32; 4]>; 3], point: [f32; 2]) -> Option<TaskStatus> {
    let placed: Vec<(TaskStatus, [f32; 4])> =
        BOARD_STATUSES.iter().zip(columns).filter_map(|(status, rect)| rect.map(|r| (*status, r))).collect();
    let stacked = placed.windows(2).any(|pair| (pair[0].1[0] - pair[1].1[0]).abs() < 1.0);
    placed
        .into_iter()
        .find(|(_, r)| if stacked { point[1] >= r[1] && point[1] <= r[1] + r[3] } else { point[0] >= r[0] && point[0] <= r[0] + r[2] })
        .map(|(status, _)| status)
}

impl Planner {
    pub fn start_composer(&mut self, status: TaskStatus) {
        self.composer = Some(status);
        self.source = None;
        self.task_menu = None;
    }

    pub fn set_data(&mut self, data: WorkspaceData) {
        if self.data != data {
            self.data = data;
            self.revision += 1;
        }
        if self.task_menu.is_some_and(|(id, _)| !self.data.tasks.iter().any(|task| task.id == id)) {
            self.task_menu = None;
        }
        self.loaded = true;
        if self.confirm_remove.as_ref().is_some_and(|target| !self.has_remove_target(target)) {
            self.confirm_remove = None;
        }
        if let Some(active) = self.source.as_deref()
            && !self.sources().contains_key(active)
        {
            self.source = None;
        }
    }

    pub fn open_tasks(&self) -> usize {
        self.data.tasks.iter().filter(|t| t.status != TaskStatus::Done).count()
    }

    pub fn events_on(&self, day: i64) -> usize {
        self.data.events.iter().filter(|e| event_on_day(e, day)).count()
    }

    fn last_relay(&self) -> Option<i64> {
        let tasks = self.data.tasks.iter().filter(|t| t.source.is_some()).map(|t| t.updated_at);
        let events = self.data.events.iter().filter(|e| e.source.is_some()).map(|e| e.updated_at);
        tasks.chain(events).max()
    }

    fn data_stamp(&self) -> DataStamp {
        DataStamp { revision: self.revision, tasks: self.data.tasks.len(), events: self.data.events.len() }
    }

    fn sources(&self) -> Rc<BTreeMap<String, usize>> {
        let stamp = self.data_stamp();
        if let Some((cached, sources)) = self.sources_cache.take()
            && cached == stamp
        {
            let out = Rc::clone(&sources);
            self.sources_cache.set(Some((cached, sources)));
            return out;
        }
        let mut out = BTreeMap::new();
        for task in &self.data.tasks {
            if let Some(src) = task.source.as_deref() {
                let count = out.entry(src.to_string()).or_insert(0);
                if task.status != TaskStatus::Done {
                    *count += 1;
                }
            }
        }
        for src in self.data.events.iter().filter_map(|e| e.source.as_deref()) {
            *out.entry(src.to_string()).or_insert(0) += 1;
        }
        let out = Rc::new(out);
        self.sources_cache.set(Some((stamp, Rc::clone(&out))));
        out
    }

    fn categories(&self, projects: &[(i64, String)]) -> Rc<Categories> {
        let stamp =
            CategoryStamp { data: self.data_stamp(), projects: projects.len(), project_ids: projects.iter().map(|(id, _)| *id).sum() };
        if let Some((cached, categories)) = self.categories_cache.take()
            && cached == stamp
        {
            let out = Rc::clone(&categories);
            self.categories_cache.set(Some((cached, categories)));
            return out;
        }
        let categories = Rc::new(Categories::new(&self.data.events, projects));
        self.categories_cache.set(Some((stamp, Rc::clone(&categories))));
        categories
    }

    fn source_matches(&self, source: Option<&str>) -> bool {
        self.source.as_deref().is_none_or(|want| source == Some(want))
    }

    fn set_task_status(&mut self, id: i64, status: TaskStatus) -> bool {
        let Some(task) = self.data.tasks.iter_mut().find(|t| t.id == id) else { return false };
        if task.status == status {
            return false;
        }
        task.status = status;
        self.revision += 1;
        true
    }

    fn remove_task(&mut self, id: i64) -> bool {
        let before = self.data.tasks.len();
        self.data.tasks.retain(|task| task.id != id);
        let removed = self.data.tasks.len() != before;
        if removed {
            self.revision += 1;
        }
        removed
    }

    fn remove_event(&mut self, id: i64) -> bool {
        let before = self.data.events.len();
        self.data.events.retain(|event| event.id != id);
        let removed = self.data.events.len() != before;
        if removed {
            self.revision += 1;
        }
        removed
    }

    fn has_remove_target(&self, target: &RemoveTarget) -> bool {
        match target {
            RemoveTarget::Task(id) => self.data.tasks.iter().any(|task| task.id == *id),
            RemoveTarget::Event(id) => self.data.events.iter().any(|event| event.id == *id),
        }
    }

    pub fn request_remove(&mut self, target: RemoveTarget) {
        self.task_menu = None;
        self.event_menu = None;
        self.confirm_remove = Some(target);
    }
}

impl State {
    pub fn planner_task(&mut self, id: i64, status: TaskStatus) {
        if self.planner.set_task_status(id, status)
            && let Some(w) = &self.watcher
        {
            w.workspace(WorkspaceOp::Task(id, status));
        }
    }

    pub fn planner_drag_task(&mut self, id: i64, from: TaskStatus, d: &Drag) {
        match d.phase {
            Phase::Down => {}
            Phase::Move => {
                let active = self.planner.drag.is_some_and(|drag| drag.id == id);
                if !active && d.dx.hypot(d.dy) < DRAG_START {
                    return;
                }
                self.planner.task_menu = None;
                let over = column_at(&self.planner.columns, d.window_point());
                self.planner.drag = Some(TaskDrag { id, offset: [d.dx, d.dy], over });
            }
            Phase::Up => {
                let drag = self.planner.drag.take().filter(|drag| drag.id == id);
                if d.cancelled() {
                    return;
                }
                if let Some(TaskDrag { over: Some(status), .. }) = drag
                    && status != from
                {
                    self.planner_task(id, status);
                }
            }
        }
    }

    pub fn planner_escape(&mut self) -> bool {
        if self.planner.confirm_remove.take().is_some() {
            return true;
        }
        if self.planner.composer.take().is_some() {
            self.planner.draft = TextEdit::new("");
            return true;
        }
        if self.planner.event_menu.take().is_some() || self.planner.task_menu.take().is_some() {
            return true;
        }
        self.planner.source.take().is_some()
    }

    pub fn planner_confirm_remove(&mut self) {
        let Some(target) = self.planner.confirm_remove.take() else { return };
        match target {
            RemoveTarget::Task(id) => self.planner_delete_task(id),
            RemoveTarget::Event(id) => {
                if self.planner.remove_event(id)
                    && let Some(w) = &self.watcher
                {
                    w.workspace(WorkspaceOp::RemoveEvent(id));
                }
            }
        }
    }

    pub fn planner_delete_task(&mut self, id: i64) {
        if self.planner.remove_task(id)
            && let Some(w) = &self.watcher
        {
            w.workspace(WorkspaceOp::DeleteTask(id));
        }
    }

    pub fn planner_compose(&mut self, status: TaskStatus, tx: &mut Tx) {
        self.nav.tab = Tab::Tasks;
        self.planner.start_composer(status);
        tx.focus_when_shown("planner-task-draft", false);
    }

    pub fn planner_submit_task(&mut self, tx: &mut Tx) {
        let title = self.planner.draft.text.trim().to_string();
        let Some(status) = self.planner.composer else { return };
        if title.is_empty() {
            return;
        }
        if let Some(w) = &self.watcher {
            w.workspace(WorkspaceOp::AddTask(title, status));
        }
        self.planner.draft = TextEdit::new("");
        tx.focus_when_shown("planner-task-draft", false);
    }

    pub fn planner_toggle_weekends(&mut self) {
        self.settings.show_weekends = !self.settings.show_weekends;
        self.save_settings();
    }
}

pub fn is_planner(tab: Tab) -> bool {
    matches!(tab, Tab::Tasks | Tab::Calendar)
}

fn source_label(source: &str) -> String {
    match source.to_ascii_lowercase().as_str() {
        "gcal" | "google-calendar" | "google_calendar" | "calendar" => "Google Calendar".to_string(),
        "asana" => "Asana".to_string(),
        "linear" => "Linear".to_string(),
        "slack" => "Slack".to_string(),
        "gmail" | "email" | "mail" => "Mail".to_string(),
        "github" => "GitHub".to_string(),
        "jira" => "Jira".to_string(),
        "notion" => "Notion".to_string(),
        "agent" | "manual" => "Agent".to_string(),
        other => other
            .split(['-', '_', ' '])
            .filter(|w| !w.is_empty())
            .map(|w| {
                let mut chars = w.chars();
                chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}

fn source_hue(source: &str) -> f32 {
    match source.to_ascii_lowercase().as_str() {
        "asana" => return 15.0,
        "linear" => return 275.0,
        "slack" => return 330.0,
        "gcal" | "google-calendar" | "google_calendar" | "calendar" => return 235.0,
        "gmail" | "email" | "mail" => return 60.0,
        _ => {}
    }
    let mut h: u32 = 2_166_136_261;
    for b in source.to_ascii_lowercase().bytes() {
        h = h.wrapping_mul(16_777_619) ^ u32::from(b);
    }
    const HUES: [f32; 4] = [175.0, 145.0, 200.0, 300.0];
    HUES[(h as usize) % HUES.len()]
}

fn source_tint(source: &str, p: &Palette) -> (Color, Color) {
    let hue = source_hue(source);
    if p.dark { (oklch(0.28, 0.04, hue).alpha(0.6), oklch(0.80, 0.11, hue)) } else { (oklch(0.93, 0.035, hue), oklch(0.46, 0.12, hue)) }
}

fn source_chip(source: &str, p: &Palette) -> El {
    let (bg, fg) = source_tint(source, p);
    row().h(20.0).px(7.0).center_y().radius(6.0).fill(bg).child(text(source_label(source)).font(style::LABEL).color(fg))
}

fn clock_label(minute_of_day: u16) -> String {
    let (h, m) = (minute_of_day / 60, minute_of_day % 60);
    let suffix = if h < 12 { "am" } else { "pm" };
    let h12 = match h % 12 {
        0 => 12,
        other => other,
    };
    if m == 0 { format!("{h12} {suffix}") } else { format!("{h12}:{m:02} {suffix}") }
}

fn hour_label(hour: u16) -> String {
    if hour == 12 { "Noon".to_string() } else { clock_label(hour * 60) }
}

const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] =
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

fn due_label(due_at: i64, now: i64) -> (String, bool) {
    let diff = day_key(due_at) - day_key(now);
    let t = local_time(due_at);
    let month = &MONTHS[usize::from(t.month.saturating_sub(1)).min(11)][..3];
    match diff {
        i64::MIN..=-1 => (format!("Overdue · {month} {}", t.day), true),
        0 => ("Due today".to_string(), false),
        1 => ("Due tomorrow".to_string(), false),
        2..=6 => (format!("Due {}", WEEKDAYS[usize::from(t.weekday).min(6)]), false),
        _ => (format!("Due {month} {}", t.day), false),
    }
}

fn priority_label(priority: &str) -> Option<&'static str> {
    match priority.trim().to_ascii_lowercase().as_str() {
        "1" | "urgent" | "p0" => Some("Urgent"),
        "2" | "high" | "p1" => Some("High"),
        "3" | "medium" | "normal" | "p2" => Some("Medium"),
        "4" | "low" | "p3" => Some("Low"),
        _ => None,
    }
}

fn remove_confirm(s: &State, p: &Palette, k: &Kit) -> Option<El> {
    let target = s.planner.confirm_remove.clone()?;
    let (title, relayed) = match &target {
        RemoveTarget::Task(id) => {
            let task = s.planner.data.tasks.iter().find(|task| task.id == *id)?;
            (task.title.clone(), task.source.is_some())
        }
        RemoveTarget::Event(id) => {
            let event = s.planner.data.events.iter().find(|event| event.id == *id)?;
            (event.title.clone(), event.source.is_some())
        }
    };
    let detail = if relayed { "Agents that relay it again won't bring it back." } else { "This can't be undone." };
    let panel = col()
        .key("planner-remove-confirm")
        .role("dialog")
        .label(format!("Remove {title}"))
        .w(380.0)
        .padding(22.0)
        .gap(14.0)
        .radius(14.0)
        .fill(p.card)
        .border(1.0, p.hairline)
        .shadow(18.0, 60.0, oklch(0.0, 0.0, 0.0).alpha(if p.dark { 0.5 } else { 0.18 }))
        .transition(Transition::scale(0.96).combined(Transition::opacity()))
        .modal(true, |s: &mut State| s.planner.confirm_remove = None)
        .child(text(format!("Remove “{title}”?")).font(style::HEADING).color(p.text))
        .child(text(detail).font(style::META).color(p.text_3).wrap())
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(rune::spacer())
                .child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut State| s.planner.confirm_remove = None)
                        .build(k)
                        .key("planner-remove-cancel"),
                )
                .child(
                    Button::new("Remove")
                        .variant(ButtonVariant::Danger)
                        .on_press(|s: &mut State| s.planner_confirm_remove())
                        .build(k)
                        .key("planner-remove-confirm-button"),
                ),
        );
    Some(
        el().key("planner-remove-scrim")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .fill(p.scrim)
            .center()
            .transition(Transition::opacity())
            .child(panel),
    )
}

pub fn view(s: &State, p: &Palette, k: &Kit, inset: f32, reduced_motion: bool, layer: &mut Vec<El>) -> El {
    let body = match s.nav.tab {
        Tab::Calendar => calendar_view(s, p, k, layer),
        _ => tasks_view(s, p, k, layer),
    };
    if let Some(confirm) = remove_confirm(s, p, k) {
        layer.push(confirm);
    }
    let content = if s.nav.tab == Tab::Calendar {
        col().w_full().grow(1.0).min_h(0.0).px(style::PAGE_PAD).pt(24.0).pb(style::PAGE_PAD).child(body)
    } else {
        let scroll_key = format!("planner-scroll-{:?}", s.nav.tab);
        let viewport = col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(col().w_full().pt(24.0).pb(80.0).child(body))
            .scroll(ScrollSpec { stick_bottom: false })
            .scroll_edge_fade(16.0);
        scroll_bar(k, "planner-scroll-area", &scroll_key, viewport).w_full().grow(1.0).min_h(0.0)
    };
    let main_area =
        col().key("planner-main-area").w_full().grow(1.0).min_h(0.0).instant_changes().child(content.transition(Transition::none()));

    let mut crumb = row().key("planner-breadcrumb").center_y();
    if s.window_size[0] >= COMPACT_TITLE_W {
        crumb = crumb.child(text(s.nav.tab.label()).font(style::CONTROL).color(p.text).px(crate::notebook::CRUMB_PAD));
    }
    let toolbar = Toolbar::new().leading(crumb).trailing(crate::widgets::curator_button(s, p, k));

    SplitView::new(main_area)
        .sidebar(&s.feed_pane, |s: &mut State| &mut s.feed_pane, sidebar_view(s, p, k))
        .toolbar(toolbar)
        .titlebar_inset(inset)
        .frame_inset(style::PANE_INSET)
        .sidebar_toggle(SidebarToggle::new().in_header().past_lights(10.0))
        .sidebar_peek(SidebarPeek::new())
        .reduced_motion(reduced_motion)
        .build(&style::open_pane_kit(k, p))
}

fn sidebar_view(s: &State, p: &Palette, k: &Kit) -> El {
    let pl = &s.planner;
    let mut sb = col()
        .key("planner-sidebar")
        .w_full()
        .h_full()
        .min_h(0.0)
        .pb(crate::widgets::SETTINGS_CORNER_H)
        .gap(4.0)
        .child(crate::widgets::app_nav(s, k));

    let sources = pl.sources();
    if !sources.is_empty() {
        sb = sb.child(SidebarHeader::new("Sources").build(&style::section_kit(k, p)).key("planner-sources-head"));
        let mut list = col().w_full().px(10.0).gap(2.0).role("list").label("Sources");
        for (source, count) in sources.iter() {
            let selected = pl.source.as_deref() == Some(source.as_str());
            let (_, fg) = source_tint(source, p);
            let dot = el().size(8.0, 8.0).radius(4.0).fill(fg);
            let pick = source.clone();
            list = list.child(
                SidebarRow::new(source_label(source))
                    .avatar(el().size(16.0, 16.0).center().child(dot))
                    .badge(count.to_string())
                    .selected(selected)
                    .on_select(move |s: &mut State, _| {
                        s.planner.task_menu = None;
                        s.planner.source = if s.planner.source.as_deref() == Some(pick.as_str()) { None } else { Some(pick.clone()) };
                    })
                    .build(k)
                    .key(format!("planner-source-{source}")),
            );
        }
        sb = sb.child(list);
    }
    sb.child(el().w_full().mt(8.0).px(14.0).child(freshness(s, p)))
}

fn sync_names(sources: &[String]) -> String {
    let names: Vec<String> = sources.iter().map(|s| source_label(s)).collect();
    match names.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [first, second] => format!("{first} and {second}"),
        [first, rest @ ..] => format!("{first} and {} more", rest.len()),
    }
}

fn freshness(s: &State, p: &Palette) -> El {
    let pl = &s.planner;
    let mut line = row().key("planner-freshness").w_full().gap(6.0).center_y().min_w(0.0);
    let Some(at) = pl.last_relay() else {
        return line.child(text("Not synced yet").font(style::META).color(p.text_3));
    };
    let stale = s.now - at > FRESH_MS;
    let sources: Vec<String> = pl.sources().keys().cloned().collect();
    let label = if stale {
        format!("Last synced {} · may be out of date", ago(at, s.now))
    } else if sources.is_empty() {
        format!("Last synced {}", ago(at, s.now))
    } else {
        format!("Synced from {} · {}", sync_names(&sources), ago(at, s.now))
    };
    if stale {
        line = line.child(el().size(6.0, 6.0).radius(3.0).fill(p.amber));
    }
    line.child(text(label).font(style::META).color(if stale { p.text_2 } else { p.text_3 }).wrap().min_w(0.0))
}

fn heading(title: &str, p: &Palette) -> El {
    text(title.to_string()).font(style::DISPLAY).color(p.text)
}

fn empty_state(key: &str, title: &str, detail: &str, p: &Palette) -> El {
    col()
        .key(key.to_string())
        .w_full()
        .py(56.0)
        .gap(6.0)
        .items_center()
        .child(text(title.to_string()).font(style::NAME).color(p.text))
        .child(text(detail.to_string()).font(style::META).color(p.text_3).wrap().align(Align::Center).max_w(360.0))
}

fn setup_hint(p: &Palette) -> El {
    let steps = [
        ("Connect an agent that can see your work tools", "Settings › Agents"),
        ("Add one line to its daily routine", "Relay my open tasks and this week's calendar to Feeder"),
        ("Run it once", "Items land here and stay on this Mac"),
    ];
    let mut card = col().key("planner-setup").w_full().max_w(440.0).radius(12.0).border(1.0, p.hairline).fill(p.card);
    for (i, (title, detail)) in steps.into_iter().enumerate() {
        let mut line = row()
            .w_full()
            .px(14.0)
            .py(10.0)
            .gap(10.0)
            .center_y()
            .child(
                el().size(20.0, 20.0)
                    .radius(10.0)
                    .border(1.0, p.hairline)
                    .center()
                    .child(text((i + 1).to_string()).font(style::META).color(p.text_3)),
            )
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .child(text(title).font(style::CONTROL).color(p.text).wrap())
                    .child(text(detail).font(style::META).color(p.text_3).wrap()),
            );
        if i > 0 {
            line = line.border_sides([1.0, 0.0, 0.0, 0.0], p.hairline);
        }
        card = card.child(line);
    }
    col().w_full().items_center().child(card)
}

const MARK_W: f32 = 16.0;
const GROUP_H: f32 = 36.0;
const BOARD_GAP: f32 = 12.0;
const BOARD_COLUMN_MIN_W: f32 = 240.0;

fn board_stacked(pane_w: f32, window_w: f32) -> bool {
    if pane_w <= 0.0 {
        return window_w < WIDE_WEEK_W;
    }
    let column_w = (pane_w - style::PAGE_PAD * 2.0 - BOARD_GAP * 2.0) / 3.0;
    column_w < BOARD_COLUMN_MIN_W
}
const BOARD_COLUMN_MAX_W: f32 = 360.0;
const CARD_RADIUS: f32 = 8.0;

static PLUS_ICON: Icon = Icon {
    name: "planner-plus",
    view: 16.0,
    body: r#"<path d="M8 3.5v9M3.5 8h9" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#,
};

fn new_task_button(k: &Kit) -> El {
    Button::new("New Task")
        .icon(&PLUS_ICON)
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Small)
        .on_press_tx(|s: &mut State, tx: &mut Tx| s.planner_compose(TaskStatus::Todo, tx))
        .build(k)
        .key("planner-new-task")
}

fn group_add_button(status: TaskStatus, label: &str, k: &Kit) -> El {
    IconButton::new(&PLUS_ICON)
        .variant(IconButtonVariant::GhostMuted)
        .label(format!("Add task to {label}"))
        .on_press_tx(move |s: &mut State, tx: &mut Tx| s.planner_compose(status, tx))
        .build(k)
        .key(format!("planner-group-add-{}", status.as_str()))
}

fn composer_card(s: &State, status: TaskStatus, p: &Palette, k: &Kit) -> El {
    let input = text_input(&s.planner.draft, style::CONTROL)
        .key("planner-task-draft")
        .label("New task title")
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .color(p.text)
        .caret(p.text, p.selection)
        .placeholder("Task title", p.text_3)
        .on_edit(|s: &mut State| &mut s.planner.draft)
        .on_submit(|s: &mut State, tx: &mut Tx| s.planner_submit_task(tx))
        .on_input_key(|s: &mut State, e: &KeyEvent, _tx: &mut Tx| {
            if matches!(e.key, Key::Escape) {
                s.planner_escape();
                return true;
            }
            false
        });
    let actions = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(rune::spacer())
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut State| {
                    s.planner_escape();
                })
                .build(k)
                .key("planner-composer-cancel"),
        )
        .child(
            Button::new("Add")
                .variant(ButtonVariant::Submit)
                .control_size(ControlSize::Small)
                .disabled(s.planner.draft.text.trim().is_empty())
                .on_press_tx(|s: &mut State, tx: &mut Tx| s.planner_submit_task(tx))
                .build(k)
                .key("planner-composer-add"),
        );
    col()
        .key("planner-composer")
        .w_full()
        .px(12.0)
        .py(10.0)
        .gap(10.0)
        .radius(CARD_RADIUS)
        .border(1.0, k.c.border_focus)
        .fill(p.card)
        .child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .child(el().w(MARK_W).h(MARK_W).center().child(status_icon(status, p, k).a11y_hidden()))
                .child(input),
        )
        .child(actions)
}

fn tasks_view(s: &State, p: &Palette, k: &Kit, layer: &mut Vec<El>) -> El {
    let pl = &s.planner;
    let title = row().w_full().gap(12.0).center_y().child(heading("Tasks", p)).child(rune::spacer()).child(new_task_button(k));
    let page = col()
        .key("planner-tasks")
        .on_layout_tx(|s: &mut State, r, tx| {
            if r[2] > 0.0 && (r[2] - s.planner.tasks_w).abs() > 0.5 {
                s.planner.tasks_w = r[2];
            } else {
                tx.live_only();
            }
        })
        .w_full()
        .px(style::PAGE_PAD)
        .gap(20.0)
        .child(title);
    let visible: Vec<&Task> = pl.data.tasks.iter().filter(|t| pl.source_matches(t.source.as_deref())).collect();
    if visible.is_empty() && pl.composer.is_none() {
        if !pl.loaded {
            return page;
        }
        if pl.data.tasks.is_empty() && pl.data.events.is_empty() {
            return page
                .child(empty_state(
                    "planner-tasks-first",
                    "No tasks yet",
                    "Add one yourself, or let your agents relay tasks from Asana, Linear or anywhere else.",
                    p,
                ))
                .child(setup_hint(p));
        }
        let detail = if pl.source.is_some() { "Nothing from this source right now." } else { "Add a task, or wait for your next relay." };
        return page.child(empty_state("planner-tasks-empty", "No tasks", detail, p));
    }

    let stacked = board_stacked(pl.tasks_w, s.window_size[0]);
    let mut board = if stacked {
        col().key("planner-board").w_full().gap(24.0)
    } else {
        row().key("planner-board").w_full().gap(BOARD_GAP).items_start()
    };
    let groups = [(TaskStatus::Todo, "To Do"), (TaskStatus::Doing, "In Progress"), (TaskStatus::Done, "Done")];
    for (status, label) in groups {
        let tasks: Vec<&&Task> = visible.iter().filter(|t| t.status == status).collect();
        let composing = pl.composer == Some(status);
        if stacked && status == TaskStatus::Done && tasks.is_empty() && !composing {
            continue;
        }
        let mut head = row()
            .key(format!("planner-group-{}", status.as_str()))
            .w_full()
            .h(GROUP_H)
            .px(4.0)
            .gap(8.0)
            .center_y()
            .child(el().w(MARK_W).center().child(status_icon(status, p, k)))
            .child(text(label).font(style::CONTROL).color(p.text))
            .child(text(tasks.len().to_string()).font(style::META).color(p.text_3))
            .child(rune::spacer());
        if status == TaskStatus::Done {
            if !tasks.is_empty() {
                let toggle = if pl.show_done { "Hide" } else { "Show" };
                head = head.child(
                    Button::new(toggle)
                        .variant(ButtonVariant::GhostMuted)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut State| {
                            s.planner.show_done = !s.planner.show_done;
                            s.planner.task_menu = None;
                        })
                        .build(k)
                        .key("planner-tasks-done-toggle"),
                );
            }
        } else {
            head = head.child(group_add_button(status, label, k));
        }
        let mut cards = col().key(format!("planner-tasks-{}", status.as_str())).w_full().gap(8.0).role("list").label(label);
        if composing {
            cards = cards.child(composer_card(s, status, p, k));
        }
        if status != TaskStatus::Done || pl.show_done {
            for task in tasks {
                cards = cards.child(task_card(s, task, p, k, layer));
            }
        }
        let index = column_index(status);
        let mut column = col()
            .key(format!("planner-column-{}", status.as_str()))
            .on_layout_tx(move |s: &mut State, r, tx| {
                if s.planner.columns[index] == Some(r) {
                    tx.live_only();
                } else {
                    s.planner.columns[index] = Some(r);
                }
            })
            .gap(4.0)
            .radius(CARD_RADIUS)
            .pb(8.0)
            .child(head)
            .child(cards);
        if pl.drag.is_some_and(|drag| drag.over == Some(status) && pl.data.tasks.iter().any(|t| t.id == drag.id && t.status != status)) {
            column = column.fill(p.hover);
        }
        board = board.child(if stacked { column.w_full() } else { column.grow(1.0).w(0.0).min_w(0.0).max_w(BOARD_COLUMN_MAX_W) });
    }
    page.child(board)
}

fn issue_key(task: &Task) -> Option<&str> {
    let raw = task.external_id.as_deref()?;
    let key = raw.rsplit_once(':').map_or(raw, |(_, tail)| tail);
    let (team, num) = key.split_once('-')?;
    let team_ok = (1..=6).contains(&team.len()) && team.chars().all(|c| c.is_ascii_alphabetic());
    let num_ok = !num.is_empty() && num.len() <= 6 && num.chars().all(|c| c.is_ascii_digit());
    (team_ok && num_ok).then_some(key)
}

fn priority_mark(priority: Option<&str>, p: &Palette) -> El {
    let label = priority.and_then(priority_label);
    let a11y = format!("Priority: {}", label.unwrap_or("None"));
    let slot = el().w(MARK_W).h(MARK_W).center().role("img").label(a11y);
    let lit = match label {
        Some("Urgent") => {
            let badge =
                el().size(14.0, 14.0).radius(3.0).fill(p.amber).center().child(text("!").font(style::LABEL).color(oklch(0.2, 0.02, 70.0)));
            return slot.child(badge.a11y_hidden());
        }
        Some("High") => 3,
        Some("Medium") => 2,
        Some("Low") => 1,
        _ => 0,
    };
    if lit == 0 {
        let dash = || el().size(3.0, 1.5).radius(1.0).fill(p.text_3.alpha(0.6));
        return slot.child(row().gap(1.5).center_y().child(dash()).child(dash()).child(dash()).a11y_hidden());
    }
    let mut bars = row().h(10.0).gap(1.5).items_end();
    for (i, h) in [4.0, 7.0, 10.0].into_iter().enumerate() {
        bars = bars.child(el().size(3.0, h).radius(1.0).fill(if i < lit { p.text_2 } else { p.text_3.alpha(0.35) }));
    }
    slot.child(bars.a11y_hidden())
}

fn status_icon(status: TaskStatus, p: &Palette, k: &Kit) -> El {
    let ring = |c: Color| el().size(14.0, 14.0).radius(7.0).border(1.5, c).center();
    match status {
        TaskStatus::Todo => ring(p.text_3),
        TaskStatus::Doing => ring(p.live).child(el().size(6.0, 6.0).radius(3.0).fill(p.live)),
        TaskStatus::Done => el().size(14.0, 14.0).radius(7.0).fill(k.c.icon_accent).center().child(icon(&CHECK_ICON, 11.0).color(p.card)),
    }
}

fn status_control(task: &Task, p: &Palette, k: &Kit) -> El {
    let mark = status_icon(task.status, p, k).a11y_hidden();
    let slot = el().w(MARK_W).h(MARK_W).center();
    let (id, done) = (task.id, task.status == TaskStatus::Done);
    let next = if done { TaskStatus::Todo } else { TaskStatus::Done };
    slot.key(format!("planner-task-check-{id}"))
        .role("checkbox")
        .label(if done { format!("Mark {} not done", task.title) } else { format!("Mark {} done", task.title) })
        .focusable(true)
        .focus_ring(2.0, 0.0, k.c.border_focus)
        .radius(8.0)
        .cursor(Cursor::Pointer)
        .hover(p.hover)
        .press_scale(0.92)
        .on_press(move |s: &mut State| s.planner_task(id, next))
        .child(mark)
}

fn open_link_button(id: i64, url: &str, source: Option<&str>, k: &Kit) -> El {
    let label = match source {
        Some(src) => format!("Open in {}", source_label(src)),
        None => "Open Link".to_string(),
    };
    let target = url.to_string();
    IconButton::new(&OPEN_LINK_ICON)
        .variant(IconButtonVariant::GhostMuted)
        .label(label)
        .on_press_tx(move |_: &mut State, tx| {
            let _ = tx.open_url(&target);
        })
        .build(k)
        .key(format!("planner-task-open-{id}"))
        .role("link")
}

fn task_menu_items(mut m: Menu, task: &Task) -> Menu {
    let id = task.id;
    let moves = [(TaskStatus::Todo, "Move to To Do"), (TaskStatus::Doing, "Move to In Progress"), (TaskStatus::Done, "Move to Done")];
    for (status, label) in moves {
        if status != task.status {
            m = m.item(MenuItem::new(label).on_select(move |s: &mut State| {
                s.planner.task_menu = None;
                s.planner_task(id, status);
            }));
        }
    }
    if let Some(url) = task.url.clone() {
        let label = match task.source.as_deref() {
            Some(src) => format!("Open in {}", source_label(src)),
            None => "Open Link".to_string(),
        };
        m = m.item(MenuItem::new(label).on_select_tx(move |s: &mut State, tx: &mut Tx| {
            s.planner.task_menu = None;
            let _ = tx.open_url(&url);
        }));
    }
    let remove = if task.source.is_none() { "Delete Task" } else { "Remove from Feeder" };
    m = m.separator().item(MenuItem::new(remove).danger(true).on_select(move |s: &mut State| {
        s.planner.request_remove(RemoveTarget::Task(id));
    }));
    m.on_close(|s: &mut State| s.planner.task_menu = None)
}

fn task_more_button(task: &Task, expanded: bool, k: &Kit) -> El {
    let id = task.id;
    IconButton::new(&MORE_ICON)
        .variant(IconButtonVariant::GhostMuted)
        .expanded(expanded)
        .label(format!("Actions for {}", task.title))
        .on_press(move |s: &mut State| {
            s.planner.task_menu = if matches!(s.planner.task_menu, Some((m, None)) if m == id) { None } else { Some((id, None)) };
        })
        .build(k)
        .key(format!("planner-task-more-{id}"))
}

fn task_card(s: &State, task: &Task, p: &Palette, k: &Kit, layer: &mut Vec<El>) -> El {
    let id = task.id;
    let done = task.status == TaskStatus::Done;
    let open = s.planner.task_menu.filter(|(m, _)| *m == id).map(|(_, at)| at);
    let mut top = row()
        .w_full()
        .gap(10.0)
        .items_start()
        .child(el().pt(1.0).child(status_control(task, p, k)))
        .child(text(task.title.clone()).font(style::CONTROL).color(if done { p.text_3 } else { p.text }).wrap().grow(1.0).min_w(0.0));
    let more = task_more_button(task, open.is_some(), k);
    let more = if open == Some(None) {
        task_menu_items(
            Menu::new(format!("planner-task-menu-{id}")).trigger(more).open(true).placement(Placement::BottomEnd).min_width(180.0),
            task,
        )
        .build(k, layer)
    } else {
        more
    };
    top = top.child(el().mt(-3.0).child(more));

    let mut meta = row().w_full().gap(8.0).center_y().flex_wrap().min_w(0.0).pl(MARK_W + 10.0);
    let mut trail = row().gap(8.0).center_y();
    let mut any_meta = false;
    if task.priority.as_deref().and_then(priority_label).is_some() {
        meta = meta.child(priority_mark(task.priority.as_deref(), p));
        any_meta = true;
    }
    if let Some(key) = issue_key(task) {
        meta = meta.child(text(key.to_string()).font(style::META).color(p.text_3));
        any_meta = true;
    }
    if let Some(project) = task.project_id.and_then(|pid| s.summary(pid)) {
        meta = meta.child(text(project.project.name.clone()).font(style::META).color(p.text_3).truncate().min_w(0.0));
        any_meta = true;
    }
    if let Some(src) = task.source.as_deref() {
        meta = meta.child(source_chip(src, p));
        any_meta = true;
    }
    if let Some(at) = task.due_at.filter(|_| !done) {
        let (label, overdue) = due_label(at, s.now);
        trail = trail.child(text(label).font(style::META).color(if overdue { p.amber } else { p.text_3 }));
        any_meta = true;
    }
    if let Some(url) = task.url.as_deref() {
        trail = trail.child(open_link_button(id, url, task.source.as_deref(), k));
        any_meta = true;
    }

    let meta = meta.child(rune::spacer()).child(trail);

    let status = task.status;
    let dragging = s.planner.drag.filter(|drag| drag.id == id);
    let mut card = col()
        .key(format!("planner-task-{id}"))
        .on_drag(move |s: &mut State, d: &mut Drag, _| s.planner_drag_task(id, status, d))
        .cursor(if dragging.is_some() { Cursor::Grabbing } else { Cursor::Default })
        .w_full()
        .px(12.0)
        .py(10.0)
        .gap(8.0)
        .radius(CARD_RADIUS)
        .border(1.0, p.hairline)
        .fill(p.card)
        .child(top);
    if any_meta {
        card = card.child(meta);
    }
    if let Some(drag) = dragging {
        card = card.offset(drag.offset[0], drag.offset[1]).raise().opacity(0.92).border(1.0, p.text_3);
    }
    let card = card.on_secondary_press(move |s: &mut State, ptr, _| s.planner.task_menu = Some((id, Some(ptr))));
    let point = open.flatten();
    task_menu_items(context_menu(format!("planner-task-ctx-{id}"), card, point), task).build(k, layer)
}

fn week_start(now: i64, offset_weeks: i64) -> i64 {
    let today = day_key(now);
    let weekday = i64::from(local_time(now).weekday);
    let monday = today - (weekday + 6) % 7;
    monday + offset_weeks * 7
}

fn is_weekend(day: i64) -> bool {
    matches!(local_time(local_day_start(day)).weekday, 0 | 6)
}

fn next_weekday(mut day: i64) -> i64 {
    while is_weekend(day) {
        day += 1;
    }
    day
}

fn add_weekdays(day: i64, n: i64) -> i64 {
    let mut d = next_weekday(day);
    let step = n.signum();
    for _ in 0..n.unsigned_abs() {
        d += step;
        while is_weekend(d) {
            d += step;
        }
    }
    d
}

fn visible_days(now: i64, offset: i64, wide: bool, weekends: bool) -> Vec<i64> {
    let today = day_key(now);
    if wide {
        let monday = week_start(now, offset);
        return (0..if weekends { 7 } else { 5 }).map(|d| monday + d).collect();
    }
    if weekends {
        let first = today + offset * NARROW_DAYS as i64;
        return (0..NARROW_DAYS as i64).map(|d| first + d).collect();
    }
    let first = add_weekdays(today, offset * NARROW_DAYS as i64);
    (0..NARROW_DAYS as i64).map(|d| add_weekdays(first, d)).collect()
}

const CATEGORY_HUES: [f32; 10] = [250.0, 40.0, 150.0, 330.0, 295.0, 95.0, 195.0, 15.0, 125.0, 270.0];
const GENERIC_NAME_WORDS: [&str; 7] = ["design", "com", "website", "site", "app", "cli", "project"];

#[derive(Clone, Copy)]
struct Tint {
    fill: Color,
    accent: Color,
    title: Color,
    meta: Color,
}

fn category_tint(index: usize, p: &Palette) -> Tint {
    hue_tint(CATEGORY_HUES[index % CATEGORY_HUES.len()], p)
}

fn hex_hue(raw: &str) -> Option<f32> {
    let [_, a, b, _] = rune::color::hex(raw.trim())?.to_oklab();
    (a.hypot(b) > 0.02).then(|| b.atan2(a).to_degrees().rem_euclid(360.0))
}

fn hue_tint(h: f32, p: &Palette) -> Tint {
    if p.dark {
        Tint { fill: oklch(0.27, 0.04, h), accent: oklch(0.72, 0.13, h), title: oklch(0.93, 0.03, h), meta: oklch(0.78, 0.04, h) }
    } else {
        Tint { fill: oklch(0.955, 0.03, h), accent: oklch(0.64, 0.14, h), title: oklch(0.30, 0.06, h), meta: oklch(0.45, 0.06, h) }
    }
}

fn title_words(s: &str) -> Vec<String> {
    s.replace(['\'', '\u{2019}'], "")
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(String::from)
        .collect()
}

fn project_match_key(name: &str) -> String {
    let mut words = title_words(name);
    while words.len() > 1 && words.last().is_some_and(|w| GENERIC_NAME_WORDS.contains(&w.as_str())) {
        words.pop();
    }
    words.concat()
}

fn event_category(e: &CalendarEvent, projects: &[(i64, String)]) -> (String, String) {
    if let Some((id, name)) = e.project_id.and_then(|pid| projects.iter().find(|(id, _)| *id == pid)) {
        return (format!("p:{id:010}"), name.clone());
    }
    let compact = title_words(&e.title).concat();
    let matched = projects
        .iter()
        .filter_map(|(id, name)| {
            let key = project_match_key(name);
            if key.chars().count() < 4 {
                return None;
            }
            compact.find(&key).map(|pos| (pos, std::cmp::Reverse(key.len()), *id, name))
        })
        .min();
    if let Some((_, _, id, name)) = matched {
        return (format!("p:{id:010}"), name.clone());
    }
    let title = e.title.trim();
    let lead = title.strip_prefix('[').map_or(title, |rest| rest.split(']').next().unwrap_or(rest));
    let word =
        lead.split(|c: char| c.is_whitespace() || matches!(c, ':' | '-' | '\u{2013}' | '(' | '|' | ',' | '/')).find(|w| !w.is_empty());
    match word.map(|w| (title_words(w).concat(), w)) {
        Some((key, w)) if !key.is_empty() => (format!("t:{key}"), w.to_string()),
        _ => ("t:~other".to_string(), "Other".to_string()),
    }
}

struct Categories {
    by_event: BTreeMap<i64, String>,
    index: BTreeMap<String, (usize, String)>,
    hues: BTreeMap<String, f32>,
}

impl Categories {
    fn new(events: &[CalendarEvent], projects: &[(i64, String)]) -> Categories {
        let mut by_event = BTreeMap::new();
        let mut labels: BTreeMap<String, String> = BTreeMap::new();
        let mut hues = BTreeMap::new();
        for e in events {
            let (key, label) = event_category(e, projects);
            labels.entry(key.clone()).or_insert(label);
            if let Some(hue) = e.color.as_deref().and_then(hex_hue) {
                hues.entry(key.clone()).or_insert(hue);
            }
            by_event.insert(e.id, key);
        }
        let index = labels.into_iter().enumerate().map(|(i, (key, label))| (key, (i, label))).collect();
        Categories { by_event, index, hues }
    }

    fn key(&self, e: &CalendarEvent) -> &str {
        self.by_event.get(&e.id).map_or("", String::as_str)
    }

    fn tint_for(&self, key: &str, p: &Palette) -> Tint {
        match self.hues.get(key) {
            Some(hue) => hue_tint(*hue, p),
            None => category_tint(self.index.get(key).map_or(0, |(i, _)| *i), p),
        }
    }

    fn tint(&self, e: &CalendarEvent, p: &Palette) -> Tint {
        self.tint_for(self.key(e), p)
    }
}

fn calendar_view(s: &State, p: &Palette, k: &Kit, layer: &mut Vec<El>) -> El {
    let pl = &s.planner;
    let wide = s.window_size[0] >= WIDE_WEEK_W;
    let today = day_key(s.now);
    let days = visible_days(s.now, pl.week_offset, wide, s.settings.show_weekends);
    let first_t = local_time(local_day_start(days[0]));
    let last_t = local_time(local_day_start(days[days.len() - 1]));
    let month = MONTHS[usize::from(first_t.month.saturating_sub(1)).min(11)];
    let title = if first_t.month == last_t.month {
        format!("{month} {}", first_t.year)
    } else {
        let end = MONTHS[usize::from(last_t.month.saturating_sub(1)).min(11)];
        format!("{} – {} {}", &month[..3], &end[..3], last_t.year)
    };

    let step_label = if wide { "week" } else { "days" };
    let weekends = rune_kit::Switch::new(s.settings.show_weekends)
        .label("Weekends")
        .on_toggle(|s: &mut State| s.planner_toggle_weekends())
        .build(k)
        .key("planner-cal-weekends");
    let nav = row()
        .gap(4.0)
        .center_y()
        .child(weekends)
        .child(el().w(8.0))
        .child(
            Button::new("‹")
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut State| s.planner.week_offset -= 1)
                .build(k)
                .label(format!("Previous {step_label}"))
                .key("planner-cal-prev"),
        )
        .child(
            Button::new("Today")
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut State| s.planner.week_offset = 0)
                .build(k)
                .key("planner-cal-today"),
        )
        .child(
            Button::new("›")
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut State| s.planner.week_offset += 1)
                .build(k)
                .label(format!("Next {step_label}"))
                .key("planner-cal-next"),
        );
    let top = row().w_full().gap(12.0).center_y().child(col().min_w(0.0).child(heading(&title, p))).child(rune::spacer()).child(nav);

    let projects: Vec<(i64, String)> = s.projects.iter().map(|sum| (sum.project.id, sum.project.name.clone())).collect();
    let cats = pl.categories(&projects);
    let events: Vec<&CalendarEvent> = pl.data.events.iter().filter(|e| pl.source_matches(e.source.as_deref())).collect();
    let in_view: Vec<&&CalendarEvent> = events.iter().filter(|e| days.iter().any(|d| event_on_day(e, *d))).collect();
    let timed: Vec<&&CalendarEvent> = in_view.iter().copied().filter(|e| !e.all_day).collect();
    let (first_hour, last_hour) = calendar_hour_bounds(&timed, &days);
    let hours = last_hour.saturating_sub(first_hour).max(1);
    let hour_h = if pl.cal_view_h > 0.0 { (pl.cal_view_h / f32::from(hours)).max(HOUR_H) } else { HOUR_H };
    let grid_h = f32::from(hours) * hour_h;
    let roomy = (s.window_size[0] - ROOMY_CHROME_W) / days.len() as f32 >= ROOMY_COLUMN_W;

    let mut header = row().w_full().h(44.0).center_y().child(el().w(GUTTER_W));
    for day in &days {
        let t = local_time(local_day_start(*day));
        let is_today = *day == today;
        let num = if is_today {
            el().h(22.0)
                .min_w(22.0)
                .px(6.0)
                .radius(11.0)
                .fill(p.live)
                .center()
                .child(text(t.day.to_string()).font(style::LABEL).color(p.card))
        } else {
            text(t.day.to_string()).font(style::CONTROL).color(if *day < today { p.text_3 } else { p.text })
        };
        header = header.child(
            row()
                .grow(1.0)
                .w(0.0)
                .min_w(0.0)
                .center()
                .gap(6.0)
                .child(text(WEEKDAYS[usize::from(t.weekday).min(6)]).font(style::META).color(if is_today { p.text } else { p.text_3 }))
                .child(num),
        );
    }

    let mut all_day = row()
        .w_full()
        .border_sides([1.0, 0.0, 0.0, 0.0], p.hairline)
        .child(el().w(GUTTER_W).pr(8.0).py(6.0).items_end().child(text("All day").font(style::META).color(p.text_3)));
    let mut any_all_day = false;
    for day in &days {
        let mut cell = col().grow(1.0).w(0.0).min_w(0.0).py(4.0).px(3.0).gap(2.0).border_sides([0.0, 0.0, 0.0, 1.0], p.hairline);
        for e in events.iter().filter(|e| e.all_day && event_on_day(e, *day)) {
            any_all_day = true;
            let card = el().key(format!("planner-allday-{}-{day}", e.id)).w_full().child(event_card(e, cats.tint(e, p), None, false));
            let card = focus_event(card, e, format!("{}, all day", e.title), k);
            cell = cell.child(event_menu(s, e.id, *day, card, k, layer).w_full());
        }
        all_day = all_day.child(cell.min_h(28.0));
    }

    let mut grid = row().key("planner-cal-grid").w_full().h(grid_h).border_sides([1.0, 0.0, 0.0, 0.0], p.hairline);
    let mut gutter = el().w(GUTTER_W).h(grid_h);
    for h in first_hour..last_hour {
        let y = f32::from(h - first_hour) * hour_h;
        if h > first_hour {
            gutter = gutter.child(
                row()
                    .pin(Some(0.0), Some(y - 8.0), Some(8.0), None)
                    .h(16.0)
                    .center_y()
                    .child(rune::spacer())
                    .child(text(hour_label(h)).font(style::META).color(p.text_3)),
            );
        }
    }
    grid = grid.child(gutter);
    for day in &days {
        let mut column = el().grow(1.0).w(0.0).min_w(0.0).h(grid_h).border_sides([0.0, 0.0, 0.0, 1.0], p.hairline);
        if *day < today {
            column = column.fill(p.bg);
        }
        for h in (first_hour + 1)..last_hour {
            let y = f32::from(h - first_hour) * hour_h;
            column = column.child(el().pin(Some(0.0), Some(y), Some(0.0), None).h(1.0).fill(p.hairline));
        }
        let mut todays: Vec<&&CalendarEvent> = timed.iter().copied().filter(|e| event_on_day(e, *day)).collect();
        todays.sort_by_key(|e| (e.starts_at, std::cmp::Reverse(e.ends_at)));
        let lanes = assign_lanes(&todays);
        for (e, (lane, lane_count)) in todays.iter().zip(&lanes) {
            let (start_min, end_min) = day_slice_minutes(e, *day);
            let top = ((start_min - i64::from(first_hour) * 60).max(0) as f32 / 60.0) * hour_h;
            let bottom = ((end_min - i64::from(first_hour) * 60).max(0) as f32 / 60.0 * hour_h).min(grid_h);
            let height = (bottom - top).max(20.0);
            let block = event_block(e, *day, cats.tint(e, p), (*lane, *lane_count), roomy, height, k);
            let block = event_menu(s, e.id, *day, block, k, layer);
            column = column.child(lane_row(block, top, height, *lane, *lane_count));
        }
        if *day == today {
            let now_min = f32::from(local_time(s.now).minute_of_day);
            let y = (now_min - f32::from(first_hour) * 60.0) / 60.0 * hour_h;
            if (0.0..=grid_h).contains(&y) {
                column = column.child(
                    el().key("planner-cal-now")
                        .pin(Some(0.0), Some(y - 1.0), Some(0.0), None)
                        .h(2.0)
                        .fill(p.live)
                        .child(el().absolute(-4.0, -3.0).size(8.0, 8.0).radius(4.0).fill(p.live)),
                );
            }
        }
        grid = grid.child(column);
    }

    let mut frame = col()
        .key("planner-cal")
        .w_full()
        .grow(1.0)
        .min_h(160.0)
        .radius(12.0)
        .border(1.0, p.hairline)
        .fill(p.card)
        .clip_rounded(12.0)
        .child(header);
    if any_all_day {
        frame = frame.child(all_day);
    }
    let grid_viewport = col()
        .key("planner-cal-viewport")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .on_layout_tx(|s: &mut State, [_, _, _, h], tx| {
            if h > 0.0 && (h - s.planner.cal_view_h).abs() > 0.5 {
                s.planner.cal_view_h = h;
            } else {
                tx.live_only();
            }
        })
        .child(grid)
        .scroll(ScrollSpec { stick_bottom: false })
        .scroll_edge_fade(12.0);
    let grid_key = format!("planner-cal-scroll-{}", if wide { "week" } else { "days" });
    frame = frame.child(scroll_bar(k, "planner-cal-scroll-area", &grid_key, grid_viewport).w_full().grow(1.0).min_h(0.0));

    let mut page = col().w_full().grow(1.0).min_h(0.0).gap(16.0).child(top);
    if pl.loaded && pl.data.events.is_empty() {
        page = page.child(
            text("Your schedule appears here once an agent relays it. Events stay on this Mac.").font(style::META).color(p.text_3).wrap(),
        );
    }
    page.child(frame)
}

fn event_on_day(e: &CalendarEvent, day: i64) -> bool {
    day_key(e.starts_at) <= day && day_key((e.ends_at - 1).max(e.starts_at)) >= day
}

fn day_slice_minutes(e: &CalendarEvent, day: i64) -> (i64, i64) {
    let day_start = local_day_start(day);
    let day_end = local_day_start(day + 1);
    let start = e.starts_at.max(day_start);
    let end = e.ends_at.min(day_end);
    let start_min = if start <= day_start { 0 } else { i64::from(local_time(start).minute_of_day) };
    let end_min = if end >= day_end { 24 * 60 } else { i64::from(local_time(end).minute_of_day) };
    (start_min, end_min)
}

fn calendar_hour_bounds(timed: &[&&CalendarEvent], days: &[i64]) -> (u16, u16) {
    let mut first = FIRST_HOUR;
    let mut last = LAST_HOUR;
    for day in days {
        for e in timed.iter().copied().filter(|e| event_on_day(e, *day)) {
            let (start_min, end_min) = day_slice_minutes(e, *day);
            first = first.min((start_min / 60) as u16);
            let end_hour = ((end_min.max(start_min + 1) + 59) / 60) as u16;
            last = last.max(end_hour).min(24);
        }
    }
    (first, last.max(first + 1).min(24))
}

fn assign_lanes(events: &[&&CalendarEvent]) -> Vec<(usize, usize)> {
    let mut out = vec![(0usize, 1usize); events.len()];
    let mut cluster_start = 0;
    let mut cluster_end = i64::MIN;
    let mut lane_ends: Vec<i64> = Vec::new();
    for (i, e) in events.iter().enumerate() {
        if e.starts_at >= cluster_end && i > 0 {
            let n = lane_ends.len().max(1);
            for slot in &mut out[cluster_start..i] {
                slot.1 = n;
            }
            cluster_start = i;
            lane_ends.clear();
        }
        let lane = match lane_ends.iter().position(|end| *end <= e.starts_at) {
            Some(free) => free,
            None => {
                lane_ends.push(i64::MIN);
                lane_ends.len() - 1
            }
        };
        lane_ends[lane] = e.ends_at;
        out[i].0 = lane;
        cluster_end = cluster_end.max(e.ends_at);
    }
    let n = lane_ends.len().max(1);
    for slot in &mut out[cluster_start..] {
        slot.1 = n;
    }
    out
}

fn compact_range(start: u16, end: u16) -> String {
    let same_half = (start < 12 * 60) == (end < 12 * 60);
    let short = |m: u16| {
        let label = clock_label(m);
        label.trim_end_matches(" am").trim_end_matches(" pm").to_string()
    };
    if same_half { format!("{}–{}", short(start), clock_label(end)) } else { format!("{}–{}", clock_label(start), clock_label(end)) }
}

fn event_card(e: &CalendarEvent, tint: Tint, time: Option<String>, inline: bool) -> El {
    let title = text(e.title.clone()).font(style::LABEL).color(tint.title).truncate().min_w(0.0);
    let mut body = if inline { row().w_full().gap(6.0).center_y().min_w(0.0) } else { col().w_full().gap(1.0).min_w(0.0) };
    body = body.child(if inline { title.grow(1.0) } else { title });
    if let Some(t) = time {
        let meta = text(t).font(style::META).color(tint.meta).truncate();
        body = body.child(if inline { meta.min_w(0.0).max_w(90.0) } else { meta.min_w(0.0) });
    }
    row()
        .w_full()
        .radius(5.0)
        .fill(tint.fill)
        .clip_rounded(5.0)
        .child(el().w(3.0).h_full().fill(tint.accent))
        .child(col().grow(1.0).min_w(0.0).pl(6.0).pr(5.0).py(if inline { 2.0 } else { 4.0 }).child(body))
}

fn event_block(e: &CalendarEvent, day: i64, tint: Tint, (_, lanes): (usize, usize), roomy: bool, height: f32, k: &Kit) -> El {
    let start = local_time(e.starts_at).minute_of_day;
    let end = local_time(e.ends_at).minute_of_day;
    let short = height < SHORT_EVENT_H;
    let time = if short { (lanes == 1 && roomy).then(|| clock_label(start)) } else { Some(compact_range(start, end)) };
    let mut label = format!("{}, {} to {}", e.title, clock_label(start), clock_label(end));
    if let Some(loc) = e.location.as_deref() {
        label = format!("{label}, {loc}");
    }
    let block =
        el().key(format!("planner-event-{}-{day}", e.id)).w_full().h_full().px(2.0).child(event_card(e, tint, time, short).h_full());
    focus_event(block, e, label, k)
}

fn focus_event(block: El, e: &CalendarEvent, label: String, k: &Kit) -> El {
    let opens = e.url.is_some() || e.meeting_url.is_some();
    let block = block.role(if opens { "link" } else { "group" }).label(label).focusable(true).focus_ring(2.0, 0.0, k.c.border_focus);
    match e.url.clone().or_else(|| e.meeting_url.clone()) {
        Some(url) => block.cursor(Cursor::Pointer).on_press_tx(move |_: &mut State, tx| {
            let _ = tx.open_url(&url);
        }),
        None => block,
    }
}

fn event_menu(s: &State, id: i64, day: i64, target: El, k: &Kit, layer: &mut Vec<El>) -> El {
    let target = target.on_secondary_press(move |s: &mut State, ptr, _| s.planner.event_menu = Some((id, day, ptr)));
    let point = s.planner.event_menu.and_then(|(mid, mday, ptr)| ((mid, mday) == (id, day)).then_some(ptr));
    context_menu(format!("planner-event-ctx-{id}-{day}"), target, point)
        .item(MenuItem::new("Remove from Feeder").on_select(move |s: &mut State| {
            s.planner.request_remove(RemoveTarget::Event(id));
        }))
        .on_close(|s: &mut State| s.planner.event_menu = None)
        .build(k, layer)
}

fn lane_row(block: El, top: f32, height: f32, lane: usize, lanes: usize) -> El {
    let frac = 1.0 / lanes as f32;
    let mut out = row().pin(Some(0.0), Some(top + 1.0), Some(0.0), None).h(height - 2.0);
    if lane > 0 {
        out = out.child(el().w_frac(frac * lane as f32).h_full());
    }
    out.child(block.w_frac(frac).h_full())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(id: i64, start: i64, end: i64) -> CalendarEvent {
        CalendarEvent {
            id,
            title: format!("e{id}"),
            notes: None,
            location: None,
            starts_at: start,
            ends_at: end,
            all_day: false,
            project_id: None,
            task_id: None,
            url: None,
            source: Some("gcal".into()),
            external_id: None,
            created_at: 0,
            updated_at: 0,
            meeting_url: None,
            color: None,
        }
    }

    fn task(id: i64, title: &str, source: Option<&str>) -> Task {
        Task {
            id,
            title: title.into(),
            notes: None,
            status: TaskStatus::Todo,
            priority: None,
            due_at: None,
            project_id: None,
            url: None,
            source: source.map(String::from),
            external_id: None,
            created_at: 0,
            updated_at: 0,
            completed_at: None,
            removed_at: None,
        }
    }

    #[test]
    fn removing_a_relayed_item_asks_first_and_keeps_it() {
        let mut planner = Planner { task_menu: Some((4, None)), ..Planner::default() };
        planner.set_data(WorkspaceData {
            tasks: vec![Task {
                id: 4,
                title: "Ship the fix".into(),
                notes: None,
                status: TaskStatus::Todo,
                priority: None,
                due_at: None,
                project_id: None,
                url: None,
                source: Some("linear".into()),
                external_id: Some("lin-4".into()),
                created_at: 10,
                updated_at: 20,
                completed_at: None,
                removed_at: None,
            }],
            events: vec![event(7, 0, 60)],
        });

        planner.request_remove(RemoveTarget::Task(4));
        assert_eq!(planner.confirm_remove, Some(RemoveTarget::Task(4)));
        assert!(planner.task_menu.is_none(), "the menu closes behind the confirmation");
        assert_eq!(planner.data.tasks.len(), 1, "nothing is removed until the confirmation");

        planner.request_remove(RemoveTarget::Event(7));
        assert_eq!(planner.confirm_remove, Some(RemoveTarget::Event(7)));
        assert_eq!(planner.data.events.len(), 1, "events wait for the confirmation too");
    }

    #[test]
    fn derivations_compute_once_until_the_data_changes() {
        let mut planner = Planner::default();
        planner.set_data(WorkspaceData { tasks: vec![task(1, "Ship the fix", Some("linear"))], events: vec![event(2, 0, 60)] });

        let sources = planner.sources();
        assert!(Rc::ptr_eq(&sources, &planner.sources()), "a second call in the same frame reuses the cache");

        planner.set_data(WorkspaceData { tasks: vec![task(1, "Ship the fix", Some("linear"))], events: vec![event(2, 0, 60)] });
        assert!(Rc::ptr_eq(&sources, &planner.sources()), "relaying the same data again reuses the cache");

        planner.set_task_status(1, TaskStatus::Done);
        let done = planner.sources();
        assert!(!Rc::ptr_eq(&sources, &done), "a status change recomputes the counts");
        assert_eq!(done.get("linear"), Some(&0));

        planner.set_data(WorkspaceData { tasks: vec![task(1, "Ship the fix", Some("asana"))], events: Vec::new() });
        let relayed = planner.sources();
        assert!(!Rc::ptr_eq(&done, &relayed), "new data recomputes the counts");
        assert_eq!(relayed.get("asana"), Some(&1));

        let projects = vec![(4, "Blue Harbor".to_string())];
        let categories = planner.categories(&projects);
        assert!(Rc::ptr_eq(&categories, &planner.categories(&projects)), "categories reuse the cache");
        let widened = planner.categories(&[(4, "Blue Harbor".to_string()), (5, "Northwind".to_string())]);
        assert!(!Rc::ptr_eq(&categories, &widened), "another project list recomputes the categories");
    }

    #[test]
    fn a_drop_lands_in_the_column_under_the_pointer() {
        let side_by_side = [Some([0.0, 100.0, 300.0, 80.0]), Some([320.0, 100.0, 300.0, 40.0]), Some([640.0, 100.0, 300.0, 40.0])];
        assert_eq!(column_at(&side_by_side, [400.0, 600.0]), Some(TaskStatus::Doing));
        assert_eq!(column_at(&side_by_side, [700.0, 120.0]), Some(TaskStatus::Done));
        assert_eq!(column_at(&side_by_side, [310.0, 120.0]), None);

        let stacked = [Some([0.0, 100.0, 600.0, 200.0]), Some([0.0, 324.0, 600.0, 120.0]), None];
        assert_eq!(column_at(&stacked, [50.0, 400.0]), Some(TaskStatus::Doing));
        assert_eq!(column_at(&stacked, [50.0, 150.0]), Some(TaskStatus::Todo));
    }

    #[test]
    fn board_stacks_when_columns_would_be_too_narrow() {
        assert!(!board_stacked(0.0, 1440.0));
        assert!(board_stacked(0.0, 800.0));
        assert!(!board_stacked(1100.0, 1440.0));
        assert!(board_stacked(780.0, 1100.0));
    }

    #[test]
    fn composer_and_filters_close_the_task_menu() {
        let mut pl = Planner { task_menu: Some((7, None)), ..Default::default() };
        pl.start_composer(TaskStatus::Todo);
        assert!(pl.task_menu.is_none());
    }

    #[test]
    fn overlapping_events_split_into_lanes_and_separate_clusters_reset() {
        let a = event(1, 0, 60);
        let b = event(2, 30, 90);
        let c = event(3, 120, 150);
        let (ra, rb, rc) = (&a, &b, &c);
        let refs = vec![&ra, &rb, &rc];
        assert_eq!(assign_lanes(&refs), vec![(0, 2), (1, 2), (0, 1)]);
    }

    #[test]
    fn events_take_their_project_colour_then_a_title_tag() {
        let projects = vec![(4, "Blue Harbor".to_string()), (5, "Oak's Design".to_string()), (10, "northwind-com".to_string())];
        let titled = |title: &str| CalendarEvent { title: title.into(), ..event(1, 0, 60) };
        let key = |title: &str| event_category(&titled(title), &projects).0;
        assert_eq!(key("Oak's daily"), "p:0000000005");
        assert_eq!(key("OAKS: Internal Weekly Status"), "p:0000000005");
        assert_eq!(key("Oaks x Northwind - Design Sync"), "p:0000000005");
        assert_eq!(key("BlueHarbor - PMs & Northwind feedback loop"), "p:0000000004");
        assert_eq!(key("Northwind Website: Weekly Design Session"), "p:0000000010");
        assert_eq!(event_category(&titled("ACME Portal: stepper fix"), &projects), ("t:acme".into(), "ACME".into()));
        assert_eq!(key("ACME: final double-check"), "t:acme");
        assert_eq!(event_category(&titled("[Internal] Phase 2 Project Plan Review"), &projects).1, "Internal");
        let tagged = CalendarEvent { project_id: Some(4), ..titled("Oak's daily") };
        assert_eq!(event_category(&tagged, &projects).0, "p:0000000004");
    }

    #[test]
    fn composing_a_task_clears_the_source_filter_so_it_stays_visible() {
        let mut planner = Planner { source: Some("Work Claude".into()), ..Planner::default() };
        planner.start_composer(TaskStatus::Doing);
        assert_eq!(planner.composer, Some(TaskStatus::Doing));
        assert!(planner.source.is_none());
        assert!(planner.source_matches(None));
    }

    #[test]
    fn agent_colours_set_the_category_hue() {
        let blue = hex_hue("#4285f4").unwrap();
        assert!((240.0..275.0).contains(&blue), "{blue}");
        assert!(hex_hue("#808080").is_none());
        assert!(hex_hue("nope").is_none());
    }

    #[test]
    fn hiding_weekends_keeps_only_weekdays() {
        let now = local_day_start(20_000) + 12 * 3_600_000;
        let week = visible_days(now, 0, true, false);
        assert_eq!(week.len(), 5);
        assert!(week.iter().all(|d| !is_weekend(*d)));
        assert_eq!(visible_days(now, 0, true, true).len(), 7);
        for offset in -3..=3 {
            let narrow = visible_days(now, offset, false, false);
            assert_eq!(narrow.len(), NARROW_DAYS);
            assert!(narrow.iter().all(|d| !is_weekend(*d)));
            assert!(narrow.windows(2).all(|w| w[0] < w[1]));
        }
    }

    #[test]
    fn source_labels_read_like_product_names() {
        assert_eq!(source_label("gcal"), "Google Calendar");
        assert_eq!(source_label("linear"), "Linear");
        assert_eq!(source_label("figma"), "Figma");
        assert_eq!(source_label("work-claude"), "Work Claude");
    }

    #[test]
    fn clock_labels_use_twelve_hour_time() {
        assert_eq!(clock_label(0), "12 am");
        assert_eq!(clock_label(12 * 60), "12 pm");
        assert_eq!(clock_label(17 * 60 + 5), "5:05 pm");
        assert_eq!(hour_label(12), "Noon");
    }

    #[test]
    fn cross_midnight_events_expand_hour_bounds_and_slice_each_day() {
        let day_one = 20_000;
        let day_two = day_one + 1;
        let start = local_day_start(day_one) + 22 * 3_600_000;
        let end = local_day_start(day_two) + 2 * 3_600_000;
        let overnight = event(1, start, end);
        let r = &overnight;
        assert_eq!(day_slice_minutes(&overnight, day_one), (22 * 60, 24 * 60));
        assert_eq!(day_slice_minutes(&overnight, day_two), (0, 2 * 60));
        assert_eq!(calendar_hour_bounds(&[&r], &[day_one, day_two]), (0, 24));
        assert_eq!(calendar_hour_bounds(&[&r], &[day_two]), (0, LAST_HOUR));
        assert_eq!(calendar_hour_bounds(&[&r], &[day_one]), (FIRST_HOUR, 24));
    }

    #[test]
    fn all_done_relayed_tasks_keep_source_and_clear_stale_filter() {
        let mut planner = Planner { source: Some("linear".into()), ..Planner::default() };
        planner.set_data(WorkspaceData {
            tasks: vec![Task {
                id: 1,
                title: "Shipped".into(),
                notes: None,
                status: TaskStatus::Done,
                priority: None,
                due_at: None,
                project_id: None,
                url: None,
                source: Some("asana".into()),
                external_id: Some("a-1".into()),
                created_at: 100,
                updated_at: 200,
                completed_at: None,
                removed_at: None,
            }],
            events: Vec::new(),
        });
        assert_eq!(planner.sources().get("asana"), Some(&0));
        assert_eq!(planner.source, None);
    }
}
