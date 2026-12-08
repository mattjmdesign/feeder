use std::collections::BTreeMap;

use feeder_core::{CalendarEvent, Task, TaskStatus, ago, day_key, local_day_start, local_time};
use rune::{Align, Color, Cursor, El, Icon, ScrollSpec, Transition, col, el, icon, oklch, row, text};
use rune_kit::shell::{SidebarPeek, SidebarToggle};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, SidebarHeader, SidebarRow, SplitView, Toolbar, scroll_bar};

use crate::style::{self, Palette};
use crate::watch::{WorkspaceData, WorkspaceOp};
use crate::{State, Tab};

const HOUR_H: f32 = 44.0;
const GUTTER_W: f32 = 52.0;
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

#[derive(Default)]
pub struct Planner {
    pub data: WorkspaceData,
    pub loaded: bool,
    pub source: Option<String>,
    pub show_done: bool,
    pub week_offset: i64,
}

impl Planner {
    pub fn set_data(&mut self, data: WorkspaceData) {
        self.data = data;
        self.loaded = true;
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
        self.data.events.iter().filter(|e| day_key(e.starts_at) <= day && day_key((e.ends_at - 1).max(e.starts_at)) >= day).count()
    }

    fn last_relay(&self) -> Option<i64> {
        let tasks = self.data.tasks.iter().filter(|t| t.source.is_some()).map(|t| t.updated_at);
        let events = self.data.events.iter().filter(|e| e.source.is_some()).map(|e| e.updated_at);
        tasks.chain(events).max()
    }

    fn sources(&self) -> BTreeMap<String, usize> {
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
        out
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
        true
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

    pub fn planner_escape(&mut self) -> bool {
        self.planner.source.take().is_some()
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

pub fn view(s: &State, p: &Palette, k: &Kit, inset: f32, reduced_motion: bool) -> El {
    let body = match s.nav.tab {
        Tab::Calendar => calendar_view(s, p, k),
        _ => tasks_view(s, p, k),
    };
    let scroll_key = format!("planner-scroll-{:?}", s.nav.tab);
    let max_w = f32::MAX;
    let pad = if s.nav.tab == Tab::Calendar { 20.0 } else { 0.0 };
    let inner = col().w_full().items_center().px(pad).pt(24.0).pb(80.0).child(col().w_full().max_w(max_w).child(body));
    let viewport = col().w_full().grow(1.0).min_h(0.0).child(inner).scroll(ScrollSpec { stick_bottom: false }).scroll_edge_fade(16.0);
    let scroll_area =
        scroll_bar(k, "planner-scroll-area", &scroll_key, viewport).w_full().grow(1.0).min_h(0.0).transition(Transition::none());
    let main_area = col().key("planner-main-area").w_full().grow(1.0).min_h(0.0).instant_changes().child(scroll_area);

    let mut crumb = row().key("planner-breadcrumb").center_y();
    if s.window_size[0] >= COMPACT_TITLE_W {
        crumb = crumb.child(text(s.nav.tab.label()).font(style::CONTROL).color(p.text).px(crate::notebook::CRUMB_PAD));
    }
    let toolbar = Toolbar::new().leading(crumb).trailing(crate::widgets::curator_button(s, p));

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
        sb = sb.child(SidebarHeader::new("Sources").count(sources.len()).build(k).key("planner-sources-head"));
        let mut list = col().w_full().px(10.0).gap(2.0).role("list").label("Sources");
        for (source, count) in sources {
            let selected = pl.source.as_deref() == Some(source.as_str());
            let (_, fg) = source_tint(&source, p);
            let dot = el().size(8.0, 8.0).radius(4.0).fill(fg);
            let pick = source.clone();
            list = list.child(
                SidebarRow::new(source_label(&source))
                    .avatar(el().size(16.0, 16.0).center().child(dot))
                    .badge(count.to_string())
                    .selected(selected)
                    .on_select(move |s: &mut State, _| {
                        s.planner.source = if s.planner.source.as_deref() == Some(pick.as_str()) { None } else { Some(pick.clone()) };
                    })
                    .build(k)
                    .key(format!("planner-source-{source}")),
            );
        }
        sb = sb.child(list);
    }
    sb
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
    let mut line = row().key("planner-freshness").gap(6.0).center_y().min_w(0.0);
    let Some(at) = pl.last_relay() else {
        return line.child(text("Not synced yet").font(style::META).color(p.text_3));
    };
    let stale = s.now - at > FRESH_MS;
    let sources: Vec<String> = pl.sources().into_keys().collect();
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
    line.child(text(label).font(style::META).color(if stale { p.text_2 } else { p.text_3 }).truncate().min_w(0.0))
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
                    .child(text(title).font(style::CONTROL).color(p.text))
                    .child(text(detail).font(style::META).color(p.text_3).wrap()),
            );
        if i > 0 {
            line = line.border_sides([1.0, 0.0, 0.0, 0.0], p.hairline);
        }
        card = card.child(line);
    }
    col().w_full().items_center().child(card)
}

const ROW_PX: f32 = 24.0;
const ROW_H: f32 = 40.0;
const GROUP_H: f32 = 36.0;
const MARK_W: f32 = 16.0;
const KEY_W: f32 = 72.0;
const DUE_W: f32 = 104.0;
const LINK_W: f32 = 24.0;

fn tasks_view(s: &State, p: &Palette, k: &Kit) -> El {
    let pl = &s.planner;
    let title = col().w_full().px(ROW_PX).gap(4.0).child(heading("Tasks", p)).child(freshness(s, p));
    let page = col().key("planner-tasks").w_full().gap(20.0).child(title);
    let visible: Vec<&Task> = pl.data.tasks.iter().filter(|t| pl.source_matches(t.source.as_deref())).collect();
    if visible.is_empty() {
        if !pl.loaded {
            return page;
        }
        if pl.data.tasks.is_empty() && pl.data.events.is_empty() {
            return page
                .child(empty_state(
                    "planner-tasks-first",
                    "No tasks yet",
                    "Tasks your agents relay from Asana, Linear or anywhere else land here.",
                    p,
                ))
                .child(setup_hint(p));
        }
        let detail = if pl.source.is_some() { "Nothing from this source right now." } else { "New tasks from your relays show up here." };
        return page.child(empty_state("planner-tasks-empty", "No tasks", detail, p));
    }

    let wide = s.window_size[0] >= WIDE_WEEK_W;
    let show_keys = wide && visible.iter().any(|t| issue_key(t).is_some());
    let show_links = visible.iter().any(|t| t.url.is_some());
    let mut list = col().w_full().border_sides([1.0, 0.0, 0.0, 0.0], p.hairline);
    let groups = [(TaskStatus::Doing, "In Progress"), (TaskStatus::Todo, "To Do"), (TaskStatus::Done, "Done")];
    for (status, label) in groups {
        let tasks: Vec<&&Task> = visible.iter().filter(|t| t.status == status).collect();
        if tasks.is_empty() {
            continue;
        }
        let mut head = row()
            .key(format!("planner-group-{}", status.as_str()))
            .w_full()
            .h(GROUP_H)
            .px(ROW_PX)
            .gap(10.0)
            .center_y()
            .fill(p.hover)
            .border_sides([0.0, 0.0, 1.0, 0.0], p.hairline)
            .child(el().w(MARK_W).center().child(status_icon(status, p, k)))
            .child(text(label).font(style::CONTROL).color(p.text))
            .child(text(tasks.len().to_string()).font(style::META).color(p.text_3));
        if status == TaskStatus::Done {
            let toggle = if pl.show_done { "Hide" } else { "Show" };
            head = head.child(rune::spacer()).child(
                Button::new(toggle)
                    .variant(ButtonVariant::GhostMuted)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut State| s.planner.show_done = !s.planner.show_done)
                    .build(k)
                    .key("planner-tasks-done-toggle"),
            );
        }
        list = list.child(head);
        if status != TaskStatus::Done || pl.show_done {
            let mut rows = col().key(format!("planner-tasks-{}", status.as_str())).w_full().role("list").label(label);
            for task in tasks {
                rows = rows.child(task_row(s, task, (show_keys, wide, show_links), p, k));
            }
            list = list.child(rows);
        }
    }
    page.child(list)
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

fn status_label(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Todo => "To do",
        TaskStatus::Doing => "In progress",
        TaskStatus::Done => "Done",
    }
}

fn status_control(task: &Task, p: &Palette, k: &Kit) -> El {
    let mark = status_icon(task.status, p, k).a11y_hidden();
    let slot = el().w(MARK_W).h(MARK_W).center();
    if task.source.is_some() {
        return slot.role("img").label(format!("Status: {}", status_label(task.status))).child(mark);
    }
    let (id, done) = (task.id, task.status == TaskStatus::Done);
    let next = if done { TaskStatus::Todo } else { TaskStatus::Done };
    slot.key(format!("planner-task-check-{id}"))
        .role("checkbox")
        .label(if done { format!("Mark {} not done", task.title) } else { format!("Mark {} done", task.title) })
        .focusable(true)
        .focus_ring(2.0, 0.0, k.c.border_focus)
        .radius(8.0)
        .cursor(Cursor::Pointer)
        .press_scale(0.92)
        .on_press(move |s: &mut State| s.planner_task(id, next))
        .child(mark)
}

fn open_link_button(id: i64, url: &str, source: Option<&str>, p: &Palette, k: &Kit) -> El {
    let label = match source {
        Some(src) => format!("Open in {}", source_label(src)),
        None => "Open link".to_string(),
    };
    let target = url.to_string();
    el().key(format!("planner-task-open-{id}"))
        .size(LINK_W, LINK_W)
        .center()
        .radius(6.0)
        .role("link")
        .label(label)
        .focusable(true)
        .focus_ring(2.0, 0.0, k.c.border_focus)
        .cursor(Cursor::Pointer)
        .hover(p.hover)
        .press_scale(0.92)
        .on_press_tx(move |_: &mut State, tx| {
            let _ = tx.open_url(&target);
        })
        .child(icon(&OPEN_LINK_ICON, 13.0).color(p.text_3).a11y_hidden())
}

fn task_row(s: &State, task: &Task, (show_keys, wide, show_links): (bool, bool, bool), p: &Palette, k: &Kit) -> El {
    let done = task.status == TaskStatus::Done;
    let mut r = row()
        .key(format!("planner-task-{}", task.id))
        .w_full()
        .h(ROW_H)
        .px(ROW_PX)
        .gap(10.0)
        .center_y()
        .hover(p.hover)
        .border_sides([0.0, 0.0, 1.0, 0.0], p.hairline)
        .child(priority_mark(task.priority.as_deref(), p));
    if show_keys {
        r = r.child(
            el().w(KEY_W)
                .min_w(KEY_W)
                .children(issue_key(task).map(|key| text(key.to_string()).font(style::META).color(p.text_3).truncate())),
        );
    }
    r = r
        .child(status_control(task, p, k))
        .child(text(task.title.clone()).font(style::CONTROL).color(if done { p.text_3 } else { p.text }).truncate().grow(1.0).min_w(0.0));
    if let Some(project) = task.project_id.and_then(|pid| s.summary(pid)).filter(|_| wide) {
        r = r.child(text(project.project.name.clone()).font(style::META).color(p.text_3).truncate().max_w(140.0));
    }
    if let Some(src) = task.source.as_deref().filter(|_| wide) {
        r = r.child(source_chip(src, p));
    }
    let due = task.due_at.filter(|_| !done).map(|at| {
        let (label, overdue) = due_label(at, s.now);
        text(label).font(style::META).color(if overdue { p.amber } else { p.text_3 }).truncate()
    });
    r = if wide { r.child(row().w(DUE_W).min_w(DUE_W).children(due)) } else { r.children(due) };
    if show_links {
        let link = task.url.as_deref().map(|url| open_link_button(task.id, url, task.source.as_deref(), p, k));
        r = r.child(el().w(LINK_W).min_w(LINK_W).center().children(link));
    }
    r
}

fn week_start(now: i64, offset_weeks: i64) -> i64 {
    let today = day_key(now);
    let weekday = i64::from(local_time(now).weekday);
    let monday = today - (weekday + 6) % 7;
    monday + offset_weeks * 7
}

fn calendar_view(s: &State, p: &Palette, k: &Kit) -> El {
    let pl = &s.planner;
    let wide = s.window_size[0] >= WIDE_WEEK_W;
    let today = day_key(s.now);
    let first_day = if wide { week_start(s.now, pl.week_offset) } else { today + pl.week_offset * NARROW_DAYS as i64 };
    let days: Vec<i64> = (0..if wide { 7 } else { NARROW_DAYS } as i64).map(|d| first_day + d).collect();
    let first_ms = local_day_start(days[0]);
    let first_t = local_time(first_ms);
    let month = MONTHS[usize::from(first_t.month.saturating_sub(1)).min(11)];

    let step_label = if wide { "week" } else { "days" };
    let nav = row()
        .gap(4.0)
        .center_y()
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
    let top = row()
        .w_full()
        .gap(12.0)
        .center_y()
        .child(col().gap(4.0).min_w(0.0).child(heading(&format!("{month} {}", first_t.year), p)).child(freshness(s, p)))
        .child(rune::spacer())
        .child(nav);

    let events: Vec<&CalendarEvent> = pl.data.events.iter().filter(|e| pl.source_matches(e.source.as_deref())).collect();
    let timed: Vec<&&CalendarEvent> = events.iter().filter(|e| !e.all_day && days.iter().any(|d| event_on_day(e, *d))).collect();
    let (first_hour, last_hour) = calendar_hour_bounds(&timed, &days);
    let hours = last_hour.saturating_sub(first_hour).max(1);
    let grid_h = f32::from(hours) * HOUR_H;

    let mut header = row().w_full().h(40.0).center_y().child(el().w(GUTTER_W));
    for day in &days {
        let t = local_time(local_day_start(*day));
        let is_today = *day == today;
        let num = if is_today {
            el().h(20.0).px(6.0).radius(6.0).fill(p.live).center().child(text(t.day.to_string()).font(style::LABEL).color(p.card))
        } else {
            text(t.day.to_string()).font(style::CONTROL).color(p.text_2)
        };
        header = header.child(
            row()
                .grow(1.0)
                .w(0.0)
                .min_w(0.0)
                .center()
                .gap(6.0)
                .child(text(WEEKDAYS[usize::from(t.weekday).min(6)]).font(style::CONTROL).color(if is_today { p.text } else { p.text_2 }))
                .child(num),
        );
    }

    let mut all_day = row()
        .w_full()
        .border_sides([1.0, 0.0, 0.0, 0.0], p.hairline)
        .child(el().w(GUTTER_W).py(6.0).child(text("All day").font(style::META).color(p.text_3)));
    let mut any_all_day = false;
    for day in &days {
        let mut cell = col().grow(1.0).w(0.0).min_w(0.0).py(4.0).px(2.0).gap(2.0).border_sides([0.0, 0.0, 0.0, 1.0], p.hairline);
        for e in events.iter().filter(|e| e.all_day && event_on_day(e, *day)) {
            any_all_day = true;
            cell = cell.child(event_chip(e, p, None));
        }
        all_day = all_day.child(cell.min_h(28.0));
    }

    let mut grid = row().key("planner-cal-grid").w_full().h(grid_h).border_sides([1.0, 0.0, 0.0, 0.0], p.hairline);
    let mut gutter = el().w(GUTTER_W).h(grid_h);
    for h in first_hour..last_hour {
        let y = f32::from(h - first_hour) * HOUR_H;
        if h > first_hour {
            gutter = gutter.child(el().absolute(0.0, y - 8.0).child(text(hour_label(h)).font(style::META).color(p.text_3)));
        }
    }
    grid = grid.child(gutter);
    for day in &days {
        let mut column = el().grow(1.0).w(0.0).min_w(0.0).h(grid_h).border_sides([0.0, 0.0, 0.0, 1.0], p.hairline);
        for h in (first_hour + 1)..last_hour {
            let y = f32::from(h - first_hour) * HOUR_H;
            column = column.child(el().pin(Some(0.0), Some(y), Some(0.0), None).h(1.0).fill(p.hairline));
        }
        let mut todays: Vec<&&CalendarEvent> = timed.iter().copied().filter(|e| event_on_day(e, *day)).collect();
        todays.sort_by_key(|e| (e.starts_at, std::cmp::Reverse(e.ends_at)));
        let lanes = assign_lanes(&todays);
        for (e, (lane, lane_count)) in todays.iter().zip(&lanes) {
            let (start_min, end_min) = day_slice_minutes(e, *day);
            let top = ((start_min - i64::from(first_hour) * 60).max(0) as f32 / 60.0) * HOUR_H;
            let bottom = ((end_min - i64::from(first_hour) * 60).max(0) as f32 / 60.0 * HOUR_H).min(grid_h);
            let height = (bottom - top).max(20.0);
            column = column.child(event_block(e, *day, p, top, height, *lane, *lane_count));
        }
        if *day == today {
            let now_min = f32::from(local_time(s.now).minute_of_day);
            let y = (now_min - f32::from(first_hour) * 60.0) / 60.0 * HOUR_H;
            if (0.0..=grid_h).contains(&y) {
                column = column.child(el().key("planner-cal-now").pin(Some(0.0), Some(y - 1.0), Some(0.0), None).h(2.0).fill(p.live));
            }
        }
        grid = grid.child(column);
    }

    let mut frame = col().key("planner-cal").w_full().radius(12.0).border(1.0, p.hairline).fill(p.card).clip_rounded(12.0).child(header);
    if any_all_day {
        frame = frame.child(all_day);
    }
    frame = frame.child(grid);

    let mut page = col().w_full().gap(16.0).child(top);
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

fn event_chip(e: &CalendarEvent, p: &Palette, time: Option<String>) -> El {
    let (bg, fg) = source_tint(e.source.as_deref().unwrap_or("agent"), p);
    let mut c =
        col().w_full().px(6.0).py(3.0).radius(6.0).fill(bg).child(text(e.title.clone()).font(style::LABEL).color(fg).truncate().min_w(0.0));
    if let Some(t) = time {
        c = c.child(text(t).font(style::META).color(fg.alpha(0.8)).truncate().min_w(0.0));
    }
    c
}

fn event_block(e: &CalendarEvent, day: i64, p: &Palette, top: f32, height: f32, lane: usize, lanes: usize) -> El {
    let start = local_time(e.starts_at).minute_of_day;
    let end = local_time(e.ends_at).minute_of_day;
    let time = (height >= 36.0).then(|| format!("{} – {}", clock_label(start), clock_label(end)));
    let mut label = format!("{}, {} to {}", e.title, clock_label(start), clock_label(end));
    if let Some(loc) = e.location.as_deref() {
        label = format!("{label}, {loc}");
    }
    let frac = 1.0 / lanes as f32;
    let mut block = el()
        .key(format!("planner-event-{}-{day}", e.id))
        .role(if e.url.is_some() { "link" } else { "group" })
        .label(label)
        .w_frac(frac)
        .h_full()
        .px(2.0)
        .child(event_chip(e, p, time).h_full());
    if let Some(url) = e.url.clone() {
        block = block.cursor(Cursor::Pointer).on_press_tx(move |_: &mut State, tx| {
            let _ = tx.open_url(&url);
        });
    }
    let mut lane_row = row().pin(Some(0.0), Some(top + 1.0), Some(0.0), None).h(height - 2.0);
    if lane > 0 {
        lane_row = lane_row.child(el().w_frac(frac * lane as f32).h_full());
    }
    lane_row.child(block)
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
        }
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
            }],
            events: Vec::new(),
        });
        assert_eq!(planner.sources().get("asana"), Some(&0));
        assert_eq!(planner.source, None);
    }
}
