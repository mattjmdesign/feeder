use std::path::Path;

use rune::tok::TextStyle;
use rune::{Align, Color, Cursor, El, Tx, col, el, oklch, row, text};
use rune_kit::{Divider, Kit, SegmentedControl, SidebarRow, Spinner};

use crate::style::{self, Palette};
use crate::{State, Tab, orb};

pub(crate) const SETTINGS_CORNER_H: f32 = 44.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsPage {
    #[default]
    General,
    Agents,
    Curator,
    Storage,
}

impl SettingsPage {
    pub(crate) const ALL: [SettingsPage; 4] = [Self::General, Self::Agents, Self::Curator, Self::Storage];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Agents => "Connected Tools",
            Self::Curator => "Curator",
            Self::Storage => "Storage",
        }
    }
}

pub(crate) const CURATOR_ORB: feeder_core::Orb =
    feeder_core::Orb { seed: 7, hues: [285.0, 220.0, 330.0], chroma: 0.16, angle: 0.8, pattern: feeder_core::Pattern::Pearl };

fn curator_label(flags: usize) -> String {
    match flags {
        0 => "Open Curator".to_string(),
        1 => "Open Curator, 1 flagged update to review".to_string(),
        n => format!("Open Curator, {n} flagged updates to review"),
    }
}

fn curator_here(s: &State) -> bool {
    s.nav.open.is_none() && s.nav.tab == Tab::Curator
}

pub fn curator_button(s: &State, p: &Palette, k: &Kit) -> El {
    let flags = s.notebook.gardener.open_flag_count;
    let active = curator_here(s);
    let orb_box = el().size(16.0, 16.0).child(orb::orb(&CURATOR_ORB, 16.0));
    let mut b = row()
        .key("curator-button")
        .role("button")
        .label(curator_label(flags))
        .help(format!("Curator ({})", Tab::Curator.shortcut_label().unwrap_or_default()))
        .focusable(true)
        .h(28.0)
        .px(10.0)
        .ml(8.0)
        .gap(6.0)
        .radius(8.0)
        .center_y()
        .cursor(Cursor::Pointer)
        .press_scale(0.96)
        .on_press_tx(|s: &mut State, tx: &mut Tx| s.open_curator(tx))
        .child(orb_box)
        .child(text("Curator").font(style::CONTROL).color(if active { p.text } else { p.text_2 }));
    if crate::curator_chat::is_busy(s) {
        b = b.child(el().size(12.0, 12.0).center().child(Spinner::new().size(12.0).color(p.text_3).build(k)));
    }
    b = if active { b.fill(p.card).border(1.0, p.text_3.alpha(0.45)) } else { b.border(1.0, p.hairline).hover(p.hover) };
    if flags > 0 {
        b = b.child(
            row()
                .h(16.0)
                .min_w(16.0)
                .px(5.0)
                .center()
                .radius(8.0)
                .fill(p.amber)
                .child(text(flags.to_string()).font(style::META).color(oklch(0.2, 0.02, 70.0))),
        );
    }
    b
}

pub fn open_agent_setup(s: &mut State, _tx: &mut Tx) {
    s.nav.settings_page = SettingsPage::Agents;
    s.nav.settings_open = true;
}

pub fn tabs(s: &State, k: &Kit) -> El {
    let labels: Vec<&str> = Tab::PRIMARY.iter().map(|t| if *t == Tab::Tasks { "Planner" } else { t.label() }).collect();
    let current = if crate::planner::is_planner(s.nav.tab) { Tab::Tasks } else { s.nav.tab };
    SegmentedControl::new(&labels, Tab::PRIMARY.iter().position(|t| *t == current))
        .label("View")
        .fit()
        .on_pick(|s: &mut State, i: usize, tx: &mut Tx| s.select_tab(Tab::PRIMARY.get(i).copied().unwrap_or_default(), tx))
        .build(k)
}

pub fn app_nav(s: &State, k: &Kit) -> El {
    let tab = s.nav.tab;
    let on_feed = tab == Tab::Feed && s.nav.open.is_none() && s.nav.home_filter == crate::HomeFilter::All;
    let in_planner = crate::planner::is_planner(tab);

    let mut feed = SidebarRow::new("Feed")
        .icon(&crate::timeline::ALL_ACTIVITY_ICON)
        .selected(on_feed)
        .on_select(|s: &mut State, tx: &mut Tx| s.select_tab(Tab::Feed, tx));
    let unseen = s.unseen_count();
    if unseen > 0 {
        feed = feed.badge(unseen.to_string());
    }

    let mut planner =
        SidebarRow::new("Planner").icon(&crate::planner::PLANNER_ICON).on_select(|s: &mut State, tx: &mut Tx| s.select_tab(Tab::Tasks, tx));
    let open_tasks = s.planner.open_tasks();
    if !in_planner && open_tasks > 0 {
        planner = planner.badge(open_tasks.to_string());
    }

    let mut list = col()
        .key("app-nav")
        .w_full()
        .gap(2.0)
        .role("list")
        .label("Go to")
        .child(feed.build(k).key("nav-feed"))
        .child(planner.build(k).key("nav-planner"));
    if in_planner {
        let mut tasks = SidebarRow::new("Tasks")
            .icon(&crate::planner::TASKS_ICON)
            .depth(1)
            .selected(tab == Tab::Tasks)
            .on_select(|s: &mut State, tx: &mut Tx| s.select_tab(Tab::Tasks, tx));
        if open_tasks > 0 {
            tasks = tasks.badge(open_tasks.to_string());
        }
        let mut calendar = SidebarRow::new("Calendar")
            .icon(&crate::planner::CALENDAR_ICON)
            .depth(1)
            .selected(tab == Tab::Calendar)
            .on_select(|s: &mut State, tx: &mut Tx| s.select_tab(Tab::Calendar, tx));
        let today = s.planner.events_on(feeder_core::day_key(s.now));
        if today > 0 {
            calendar = calendar.badge(today.to_string());
        }
        list = list.child(tasks.build(k).key("nav-tasks")).child(calendar.build(k).key("nav-calendar"));
    }
    list = list
        .child(
            SidebarRow::new("Progress")
                .icon(&crate::standup::PROGRESS_ICON)
                .selected(tab == Tab::Progress)
                .on_select(|s: &mut State, tx: &mut Tx| s.select_tab(Tab::Progress, tx))
                .build(k)
                .key("nav-progress"),
        )
        .child(
            SidebarRow::new("Library")
                .icon(&crate::notebook::NOTES_ICON)
                .selected(tab == Tab::Notebook)
                .on_select(|s: &mut State, tx: &mut Tx| s.select_tab(Tab::Notebook, tx))
                .build(k)
                .key("nav-library"),
        )
        .child(
            SidebarRow::new("Skills")
                .icon(&crate::skills::SKILLS_ICON)
                .selected(tab == Tab::Skills)
                .on_select(|s: &mut State, tx: &mut Tx| s.select_tab(Tab::Skills, tx))
                .build(k)
                .key("nav-skills"),
        );

    col().key("app-nav-block").w_full().px(10.0).pt(4.0).gap(8.0).child(list).child(Divider::horizontal().build(k))
}

pub fn bar_button(key: &str, label: &str, p: &Palette) -> El {
    row()
        .key(key.to_string())
        .role("button")
        .label(label.to_string())
        .focusable(true)
        .h(28.0)
        .px(10.0)
        .center_y()
        .radius(8.0)
        .hover(p.hover)
        .cursor(Cursor::Pointer)
        .child(text(label.to_string()).font(style::META).color(p.text_2))
}

#[derive(Clone, Copy)]
pub enum PillTone {
    Outline(Color),
    Tint { fill: Color, text: Color, font: TextStyle },
}

pub fn pill(label: impl Into<String>, tone: PillTone, p: &Palette) -> El {
    let (chip, color, font) = match tone {
        PillTone::Outline(color) => (row().radius(6.0).border(1.0, p.hairline), color, style::META),
        PillTone::Tint { fill, text, font } => (row().radius(6.0).fill(fill), text, font),
    };
    chip.h(20.0).px(7.0).center_y().child(text(label).font(font).color(color))
}

pub struct Empty<'a> {
    pub key: &'a str,
    pub title: &'a str,
    pub detail: &'a str,
    pub action: Option<El>,
    pub centered: bool,
}

impl<'a> Empty<'a> {
    pub fn new(key: &'a str, title: &'a str, detail: &'a str) -> Self {
        Self { key, title, detail, action: None, centered: false }
    }

    pub fn action(self, action: El) -> Self {
        Self { action: Some(action), ..self }
    }

    pub fn centered(self) -> Self {
        Self { centered: true, ..self }
    }
}

pub fn empty_state(e: Empty, p: &Palette) -> El {
    let detail = text(e.detail).font(style::BODY).color(p.text_2).wrap().max_w(480.0);
    let detail = if e.centered { detail.align(Align::Center) } else { detail };
    let mut body = col().key(e.key.to_string()).w_full().py(48.0).gap(8.0);
    body = if e.centered { body.items_center() } else { body };
    if !e.title.is_empty() {
        body = body.child(text(e.title).font(style::SECTION_TITLE).color(p.text));
    }
    let body = body.child(detail);
    match e.action {
        Some(action) => body.child(row().pt(4.0).child(action)),
        None => body,
    }
}

pub fn reveal_path(path: &Path) {
    let is_plain_dir = std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
        && !matches!(
            path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref(),
            Some("app" | "bundle" | "pkg" | "mpkg" | "prefpane" | "appex" | "plugin" | "workflow" | "action")
        );
    let mut cmd = std::process::Command::new("/usr/bin/open");
    if is_plain_dir {
        cmd.args(["-a", "Finder", "--"]).arg(path);
    } else {
        cmd.args(["-R", "--"]).arg(path);
    }
    let _ = cmd.spawn();
}
