mod activity;
mod manage;
pub mod model;

use std::path::Path;

use feeder_core::ago;
use feeder_core::skills::{SKILL_FILE, Skill, SkillFile, SkillState};
use rune::{Color, Cursor, El, Icon, Key, KeyEvent, ScrollSpec, TextEdit, Transition, Tx, col, el, icon, memo, oklch, row, text};
use rune_kit::shell::{SidebarPeek, SidebarToggle};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, ControlSize, Divider, Kit, Markdown, SidebarHeader, SidebarRow, SplitView, TextInput,
    Toolbar, Tree, TreeItem, TreeRow, TreeStyle, scroll_bar,
};

use crate::notebook::CRUMB_PAD;
use crate::style::{self, Palette};
use crate::widgets::reveal_path;
use crate::{CopyTarget, State, agents, feed};

pub use model::*;

const INDEX_MAX_W: f32 = 920.0;
const INDEX_PAD: f32 = 32.0;
const CARD_MIN_TWO_COL_W: f32 = 660.0;
const CARD_GAP: f32 = 12.0;
const DOC_MAX_W: f32 = 760.0;
const COMPACT_BREADCRUMB_W: f32 = 880.0;

static SKILLS_ICON: Icon = Icon {
    name: "skills-all",
    view: 16.0,
    body: r#"<path d="M2.5 5.2L8 2.5l5.5 2.7L8 7.9 2.5 5.2Z" stroke="currentColor" stroke-width="1.3" fill="none" stroke-linejoin="round"/><path d="M2.5 8.1L8 10.8l5.5-2.7M2.5 10.9L8 13.6l5.5-2.7" stroke="currentColor" stroke-width="1.3" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static SYNC_ICON: Icon = Icon {
    name: "skills-sync",
    view: 16.0,
    body: r#"<path d="M13 6.2A5.25 5.25 0 0 0 3.7 4.7M3 9.8a5.25 5.25 0 0 0 9.3 1.5" stroke="currentColor" stroke-width="1.3" fill="none" stroke-linecap="round"/><path d="M10.4 6.2H13V3.6M5.6 9.8H3v2.6" stroke="currentColor" stroke-width="1.3" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static TOOL_ICON: Icon = Icon {
    name: "skills-tool",
    view: 16.0,
    body: r#"<rect x="2.5" y="3" width="11" height="10" rx="2" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="M5.25 6.25L7.25 8l-2 1.75M8.25 9.75h2.5" stroke="currentColor" stroke-width="1.3" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static FOLDER_ICON: Icon = Icon {
    name: "skills-folder",
    view: 16.0,
    body: r#"<path d="M2.5 4.25A1.25 1.25 0 0 1 3.75 3h2.6l1.3 1.4h4.6a1.25 1.25 0 0 1 1.25 1.25v6.1A1.25 1.25 0 0 1 12.25 13h-8.5a1.25 1.25 0 0 1-1.25-1.25v-7.5Z" stroke="currentColor" stroke-width="1.3" fill="none" stroke-linejoin="round"/>"#,
};

static MANUAL_ICON: Icon = Icon {
    name: "skills-manual",
    view: 16.0,
    body: r#"<path d="M9.75 3.1l3.15 3.15-6.9 6.9H2.85v-3.15l6.9-6.9Z" stroke="currentColor" stroke-width="1.3" fill="none" stroke-linejoin="round"/>"#,
};

static SUITE_ICON: Icon = Icon {
    name: "skills-suite",
    view: 16.0,
    body: r#"<rect x="2.5" y="2.5" width="4.6" height="4.6" rx="1.2" stroke="currentColor" stroke-width="1.3" fill="none"/><rect x="8.9" y="2.5" width="4.6" height="4.6" rx="1.2" stroke="currentColor" stroke-width="1.3" fill="none"/><rect x="2.5" y="8.9" width="4.6" height="4.6" rx="1.2" stroke="currentColor" stroke-width="1.3" fill="none"/><rect x="8.9" y="8.9" width="4.6" height="4.6" rx="1.2" stroke="currentColor" stroke-width="1.3" fill="none"/>"#,
};

static DESIGN_ICON: Icon = Icon {
    name: "skills-design",
    view: 16.0,
    body: r#"<path d="M8 2.25l1.35 3.65 3.65 1.35-3.65 1.35L8 12.25 6.65 8.6 3 7.25l3.65-1.35L8 2.25Z" stroke="currentColor" stroke-width="1.3" fill="none" stroke-linejoin="round"/><circle cx="12.4" cy="12.2" r="1.15" stroke="currentColor" stroke-width="1.2" fill="none"/>"#,
};

static ENGINEER_ICON: Icon = Icon {
    name: "skills-engineer",
    view: 16.0,
    body: r#"<path d="M5.5 4.75L2.5 8l3 3.25M10.5 4.75L13.5 8l-3 3.25M8.85 3.5l-1.7 9" stroke="currentColor" stroke-width="1.3" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static DOCS_ICON: Icon = Icon {
    name: "skills-docs",
    view: 16.0,
    body: r#"<rect x="3" y="2.25" width="10" height="11.5" rx="1.8" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="M5.5 5.5h5M5.5 8h5M5.5 10.5h3" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

static OPS_ICON: Icon = Icon {
    name: "skills-ops",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="2.25" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="M8 2.4v1.5M8 12.1v1.5M2.4 8h1.5M12.1 8h1.5M4.1 4.1l1.05 1.05M10.85 10.85l1.05 1.05M11.9 4.1l-1.05 1.05M5.15 10.85L4.1 11.9" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

static WORKFLOW_ICON: Icon = Icon {
    name: "skills-workflow",
    view: 16.0,
    body: r#"<circle cx="3.75" cy="8" r="1.5" stroke="currentColor" stroke-width="1.3" fill="none"/><circle cx="12.25" cy="4.25" r="1.5" stroke="currentColor" stroke-width="1.3" fill="none"/><circle cx="12.25" cy="11.75" r="1.5" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="M5.25 7.4l5.5-2.6M5.25 8.6l5.5 2.6" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

static FILE_MD_ICON: Icon = Icon {
    name: "skills-file-md",
    view: 16.0,
    body: r#"<path d="M3.75 2.25h5.5L12.5 5.5v8.25a1 1 0 0 1-1 1h-7.75a1 1 0 0 1-1-1V3.25a1 1 0 0 1 1-1Z" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linejoin="round"/><path d="M5.25 8.25h5.5M5.25 10.75h3.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round"/>"#,
};

static FILE_CODE_ICON: Icon = Icon {
    name: "skills-file-code",
    view: 16.0,
    body: r#"<path d="M3.75 2.25h5.5L12.5 5.5v8.25a1 1 0 0 1-1 1h-7.75a1 1 0 0 1-1-1V3.25a1 1 0 0 1 1-1Z" stroke="currentColor" stroke-width="1.25" fill="none" stroke-linejoin="round"/><path d="M6.25 8L4.9 9.5l1.35 1.5M9.75 8l1.35 1.5-1.35 1.5" stroke="currentColor" stroke-width="1.2" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

impl State {
    pub fn skills_open(&mut self, name: &str) {
        let wake = self.wake.clone();
        self.skills.open_skill(name, wake.as_ref());
    }

    pub fn skills_open_file(&mut self, rel: &str) {
        let wake = self.wake.clone();
        self.skills.open_file(rel, wake.as_ref());
    }

    pub fn skills_shelf(&mut self, shelf: SkillShelf) {
        self.skills.set_shelf(shelf);
    }

    pub fn skills_select_tree_node(&mut self, id: &str) {
        if let Some(source_id) = id.strip_prefix("pkg:") {
            self.skills.set_shelf(SkillShelf::Source(source_id.to_string()));
        } else if let Some(name) = id.strip_prefix("skill:") {
            self.skills_open(name);
        }
    }

    pub fn skills_escape(&mut self) -> bool {
        let wake = self.wake.clone();
        self.skills.escape(wake.as_ref())
    }
}

pub fn view(s: &State, p: &Palette, k: &Kit, inset: f32, reduced_motion: bool, _layer: &mut Vec<El>) -> El {
    let sk = &s.skills;
    let reading = sk.open.is_some();
    let body = if let Some(name) = &sk.open
        && let Some(skill) = sk.skill(name)
    {
        detail_view(s, skill, p, k)
    } else if sk.open.is_some() {
        missing_skill_view(s, p, k)
    } else if sk.shelf == SkillShelf::Activity {
        activity::activity_view(s, p, k)
    } else if sk.shelf == SkillShelf::Disabled {
        manage::removed_view(s, p, k)
    } else {
        index_view(s, p, k)
    };

    let scroll_key = match (&sk.open, &sk.shelf) {
        (Some(name), _) => format!("skills-scroll-detail-{name}-{}", sk.active_file),
        (None, SkillShelf::All) => "skills-scroll-all".to_string(),
        (None, SkillShelf::Installed) => "skills-scroll-installed".to_string(),
        (None, SkillShelf::Collection(id)) => format!("skills-scroll-col-{id}"),
        (None, SkillShelf::Source(id)) => format!("skills-scroll-src-{id}"),
        (None, SkillShelf::Activity) => "skills-scroll-activity".to_string(),
        (None, SkillShelf::Disabled) => "skills-scroll-disabled".to_string(),
    };
    let viewport = col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(col().w_full().items_center().px(INDEX_PAD).pt(24.0).pb(80.0).child(body))
        .scroll(ScrollSpec { stick_bottom: false })
        .scroll_edge_fade(16.0);
    let scroll_area =
        scroll_bar(k, "skills-scroll-area", &scroll_key, viewport).w_full().grow(1.0).min_h(0.0).transition(Transition::none());

    let main_area = col()
        .key("skills-main-area")
        .on_layout_tx(|s: &mut State, r, tx| {
            if r[2] > 0.0 && (r[2] - s.skills.main_w).abs() > 0.5 {
                s.skills.main_w = r[2];
            } else {
                tx.live_only();
            }
        })
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .instant_changes()
        .child(scroll_area);

    let toolbar = Toolbar::new()
        .leading(toolbar_breadcrumb(s, p, k))
        .trailing(crate::widgets::tabs(s, k))
        .trailing(crate::widgets::curator_button(s, p));

    SplitView::new(main_area)
        .sidebar(&sk.pane, |s: &mut State| &mut s.skills.pane, sidebar_view(s, p, k))
        .toolbar(toolbar)
        .titlebar_inset(inset)
        .frame_inset(style::PANE_INSET)
        .sidebar_toggle(SidebarToggle::new().in_header().past_lights(10.0))
        .sidebar_peek(SidebarPeek::new())
        .reduced_motion(reduced_motion)
        .build(&if reading { style::pane_kit(k, p) } else { style::open_pane_kit(k, p) })
}

fn toolbar_breadcrumb(s: &State, p: &Palette, k: &Kit) -> El {
    let sk = &s.skills;
    let sep = || text("/").font(style::META).color(p.text_3).px(2.0);
    let crumb_btn = |key: &str, label: &str, active: bool| {
        Button::new(label.to_string())
            .variant(if active { ButtonVariant::Ghost } else { ButtonVariant::GhostMuted })
            .control_size(ControlSize::Small)
            .build(k)
            .key(key.to_string())
    };
    let compact = s.window_size[0] < COMPACT_BREADCRUMB_W;
    let mut row_el = row().key("skills-breadcrumb").gap(2.0).center_y().shrink().min_w(0.0).instant_changes();

    if let Some(name) = &sk.open {
        let parent = match &sk.shelf {
            SkillShelf::Collection(col_id) => sk.collection_by_id(col_id).map(|c| (SkillShelf::Collection(c.id.clone()), c.label.clone())),
            _ => sk.source_for(name).map(|src| (SkillShelf::Source(src.id.clone()), src.label.clone())),
        };
        if compact {
            let (target_shelf, back_label) = parent.clone().unwrap_or_else(|| (SkillShelf::All, "Skills".to_string()));
            row_el = row_el
                .child(crumb_btn("skills-crumb-back", &back_label, false).on_press(move |s: &mut State| {
                    s.skills_shelf(target_shelf.clone());
                }))
                .child(sep())
                .child(text(name.clone()).font(style::CONTROL).color(p.text).truncate().shrink().min_w(0.0).max_w(220.0).px(CRUMB_PAD));
            return row_el;
        }
        row_el = row_el.child(crumb_btn("skills-crumb-root", "Skills", false).on_press(|s: &mut State| {
            s.skills_shelf(SkillShelf::All);
        }));
        if let Some((shelf, label)) = parent {
            row_el = row_el.child(sep()).child(crumb_btn("skills-crumb-parent", &label, false).on_press(move |s: &mut State| {
                s.skills_shelf(shelf.clone());
            }));
        }
        return row_el
            .child(sep())
            .child(text(name.clone()).font(style::CONTROL).color(p.text).truncate().shrink().min_w(0.0).max_w(260.0).px(CRUMB_PAD));
    }

    match &sk.shelf {
        SkillShelf::All => row_el.child(text("Shared skills").font(style::CONTROL).color(p.text).px(CRUMB_PAD)),
        SkillShelf::Installed => row_el.child(text("Installed on this Mac").font(style::CONTROL).color(p.text).px(CRUMB_PAD)),
        SkillShelf::Collection(col_id) => {
            let label = sk.collection_by_id(col_id).map_or("Collection", |c| c.label.as_str());
            row_el
                .child(crumb_btn("skills-crumb-root", "Skills", false).on_press(|s: &mut State| {
                    s.skills_shelf(SkillShelf::All);
                }))
                .child(sep())
                .child(text(label.to_string()).font(style::CONTROL).color(p.text).truncate().px(CRUMB_PAD))
        }
        SkillShelf::Activity | SkillShelf::Disabled => row_el
            .child(crumb_btn("skills-crumb-root", "Skills", false).on_press(|s: &mut State| {
                s.skills_shelf(SkillShelf::All);
            }))
            .child(sep())
            .child(
                text(if sk.shelf == SkillShelf::Activity { "Activity" } else { "Removed" })
                    .font(style::CONTROL)
                    .color(p.text)
                    .px(CRUMB_PAD),
            ),
        SkillShelf::Source(src_id) => {
            let label = sk.source_by_id(src_id).map_or("Source", |src| src.label.as_str());
            row_el
                .child(crumb_btn("skills-crumb-root", "Skills", false).on_press(|s: &mut State| {
                    s.skills_shelf(SkillShelf::All);
                }))
                .child(sep())
                .child(text(label.to_string()).font(style::CONTROL).color(p.text).truncate().px(CRUMB_PAD))
        }
    }
}

fn sidebar_view(s: &State, p: &Palette, k: &Kit) -> El {
    let sk = &s.skills;
    let query = sk.query.text.trim().to_string();

    let mut search_input = TextInput::new(&sk.query)
        .placeholder("Search skills")
        .label("Search skills")
        .leading_icon(k.glyph.search)
        .width(None)
        .on_edit(|s: &mut State| &mut s.skills.query)
        .on_change(|s: &mut State, _| {
            s.skills.apply_tree_filter();
        })
        .on_key(|s: &mut State, e: &KeyEvent, _| matches!(e.key, Key::Escape) && s.skills_escape());
    if !sk.query.text.is_empty() {
        search_input = search_input.clear_button();
    }
    let search = search_input.build(k).key("skills-search");

    let sync_label = if sk.syncing { "Syncing Skills..." } else { "Sync Skills" };
    let sync_row = SidebarRow::new(sync_label).icon(&SYNC_ICON).on_select(|s: &mut State, _| s.sync_skills()).build(k).key("skills-sync");

    let all_selected = sk.open.is_none() && sk.shelf == SkillShelf::All;
    let all_row = SidebarRow::new("Shared Skills")
        .icon(&SKILLS_ICON)
        .badge(sk.list.iter().filter(|skill| skill.is_shared()).count().to_string())
        .selected(all_selected)
        .on_select(|s: &mut State, _| s.skills_shelf(SkillShelf::All))
        .build(k)
        .key("skills-shelf-all");

    let installed_row = SidebarRow::new("Installed on This Mac")
        .icon(&TOOL_ICON)
        .badge(sk.list.len().to_string())
        .selected(sk.open.is_none() && sk.shelf == SkillShelf::Installed)
        .on_select(|s: &mut State, _| s.skills_shelf(SkillShelf::Installed))
        .build(k)
        .key("skills-shelf-installed");

    let activity_row = SidebarRow::new("Activity")
        .icon(&activity::ACTIVITY_ICON)
        .selected(sk.open.is_none() && sk.shelf == SkillShelf::Activity)
        .on_select(|s: &mut State, _| s.skills_shelf(SkillShelf::Activity))
        .build(k)
        .key("skills-shelf-activity");

    let removed = sk.disabled.len() + sk.blocks.len();
    let show_disabled = removed > 0 || sk.shelf == SkillShelf::Disabled;
    let disabled_row = show_disabled.then(|| {
        let mut row_el = SidebarRow::new("Removed")
            .icon(&manage::DISABLED_ICON)
            .selected(sk.open.is_none() && sk.shelf == SkillShelf::Disabled)
            .on_select(|s: &mut State, _| s.skills_shelf(SkillShelf::Disabled));
        if removed > 0 {
            row_el = row_el.badge(removed.to_string());
        }
        row_el.build(k).key("skills-shelf-disabled")
    });

    let header = col().key("skills-sidebar-header").w_full().px(10.0).pt(4.0).pb(8.0).gap(8.0).child(search).child(
        col()
            .w_full()
            .gap(2.0)
            .role("list")
            .label("Skills library")
            .child(sync_row)
            .child(all_row)
            .child(installed_row)
            .child(activity_row)
            .children(disabled_row),
    );

    let mut sb = col().key("skills-sidebar").w_full().h_full().gap(4.0).child(header);

    sb = sb.child(SidebarHeader::new("Packages").build(k).key("skills-packages-head"));

    if sk.sources.is_empty() {
        sb = sb.child(col().w_full().grow(1.0).px(16.0).py(12.0).child(
            text("Skills appear here after you sync a connected tool or import a folder.").font(style::META).color(p.text_3).wrap(),
        ));
    } else {
        let q = query;
        let mut tree_style = TreeStyle::from_kit(k).chevron_only_folders(true).guides_on_hover(0.55);
        tree_style.row_height = 26.0;
        let tree_el = Tree::new(|s: &State| &s.skills.tree, |s: &mut State| &mut s.skills.tree, SkillNavNode::label)
            .name("Skill packages")
            .style(tree_style)
            .row(move |node, _row: &TreeRow| match node {
                SkillNavNode::Package { label, kind, count, .. } => {
                    let mut item = TreeItem::new(label).icon(source_icon(kind)).badge(count.to_string());
                    if !q.is_empty() {
                        item = item.highlight(&q);
                    }
                    item
                }
                SkillNavNode::Skill { label, .. } => {
                    let mut item = TreeItem::new(label);
                    if !q.is_empty() {
                        item = item.highlight(&q);
                    }
                    item
                }
            })
            .on_select(|s: &mut State, id, _| s.skills_select_tree_node(id))
            .on_open(|s: &mut State, id, _| s.skills_select_tree_node(id))
            .build(s, k)
            .grow(1.0)
            .min_h(0.0)
            .px(6.0);
        sb = sb.child(tree_el);
    }

    sb
}

fn index_view(s: &State, p: &Palette, k: &Kit) -> El {
    let sk = &s.skills;
    let max_w = INDEX_MAX_W;
    let query_active = !sk.query.text.trim().is_empty();
    let heading_title = match &sk.shelf {
        SkillShelf::All | SkillShelf::Installed if query_active => "Search results".to_string(),
        SkillShelf::All => "Shared skills".to_string(),
        SkillShelf::Installed => "Installed on this Mac".to_string(),
        SkillShelf::Collection(id) => sk.collection_by_id(id).map_or("Collection", |c| c.label.as_str()).to_string(),
        SkillShelf::Source(id) => sk.source_by_id(id).map_or("Source", |src| src.label.as_str()).to_string(),
        SkillShelf::Activity => "Activity".to_string(),
        SkillShelf::Disabled => "Removed".to_string(),
    };

    let mut page = col().key("skills-index").w_full().max_w(max_w).gap(20.0);

    let mut top = row().w_full().gap(12.0).center_y().child(text(heading_title).font(style::DISPLAY).color(p.text));
    let status_strip = status_filter_strip(sk, p, k);
    let package_id = match &sk.shelf {
        SkillShelf::Source(id) if !query_active && sk.source_by_id(id).is_some_and(|src| src.kind != SkillSourceKind::Collection) => {
            Some(id.clone())
        }
        _ => None,
    };
    let on_home = sk.shelf == SkillShelf::All && !query_active && !sk.list.is_empty();
    if status_strip.is_some() || package_id.is_some() || on_home {
        top = top.child(rune::spacer());
    }
    if on_home {
        top = top.child(manage::curator_button(k));
    }
    if let Some(status_strip) = status_strip {
        top = top.child(status_strip);
    }
    if let Some(id) = &package_id
        && sk.review.is_none()
    {
        top = top.children(manage::package_buttons(id, k));
    }
    page = page.child(top);
    if let Some(review) = sk.review.as_ref().filter(|review| review.package.is_some() && package_id.is_some()) {
        page = page.child(manage::package_review(s, review, p, k));
    }
    if on_home && let Some(card) = manage::suggestion_card(s, p, k) {
        page = page.child(card);
    }

    if sk.list.is_empty() {
        return page.child(empty_library_view(sk.syncing, p, k));
    }
    if sk.shelf == SkillShelf::All && sk.sources.is_empty() {
        return page.child(
            col()
                .w_full()
                .py(48.0)
                .gap(12.0)
                .child(
                    text("No shared skills yet. Open an installed skill to share it with agents through Feeder.")
                        .font(style::BODY)
                        .color(p.text_2)
                        .wrap(),
                )
                .child(
                    row().child(
                        Button::new("View Installed Skills")
                            .variant(ButtonVariant::Outline)
                            .control_size(ControlSize::Small)
                            .on_press(|s: &mut State| s.skills_shelf(SkillShelf::Installed))
                            .build(k),
                    ),
                ),
        );
    }

    let show_grouped =
        matches!(sk.shelf, SkillShelf::All | SkillShelf::Installed) && !query_active && sk.status_filter == StatusFilter::All;
    if show_grouped {
        let mut sections = col().w_full().gap(28.0);
        for src in &sk.sources {
            let members: Vec<&Skill> = src.members.iter().filter_map(|m| sk.skill(m)).collect();
            if members.is_empty() {
                continue;
            }
            let sid = src.id.clone();
            let section_head = row()
                .key(format!("skills-package-{}", src.id))
                .role("button")
                .label(format!("Show {}", src.label))
                .focusable(true)
                .focus_ring(2.0, 0.0, k.c.border_focus)
                .gap(8.0)
                .center_y()
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State| s.skills_shelf(SkillShelf::Source(sid.clone())))
                .child(el().size(22.0, 22.0).radius(6.0).fill(k.c.layer_02).center().child(source_mark(s, src, p, 13.0)))
                .child(text(src.label.clone()).font(style::SECTION_TITLE).color(p.text));
            let section = col().w_full().gap(12.0).child(section_head).child(card_grid(s, &members, p, k));
            sections = sections.child(section);
        }
        return page.child(sections);
    }

    let visible = sk.filtered_skills();
    if visible.is_empty() {
        return page.child(empty_filter_view(query_active, sk.status_filter != StatusFilter::All, p, k));
    }

    page.child(card_grid(s, &visible, p, k))
}

fn status_filter_strip(sk: &Skills, p: &Palette, k: &Kit) -> Option<El> {
    let statuses = sk.available_statuses();
    if statuses.len() <= 2 {
        return None;
    }
    let mut strip = row().key("skills-status-filter").gap(4.0).center_y();
    for st in statuses {
        let active = sk.status_filter == st;
        let mut pill = row()
            .key(format!("skills-filter-{}", st.label()))
            .role("button")
            .label(format!("Filter by {}", st.label()))
            .focusable(true)
            .focus_ring(2.0, 0.0, k.c.border_focus)
            .h(26.0)
            .px(10.0)
            .center_y()
            .radius(7.0)
            .cursor(Cursor::Pointer)
            .press_scale(0.97)
            .on_press(move |s: &mut State| {
                s.skills.status_filter = st;
            })
            .child(text(st.label()).font(style::META).color(if active { p.text } else { p.text_2 }));
        if active {
            pill = pill.fill(p.card).border(1.0, p.hairline);
        } else {
            pill = pill.hover(p.hover);
        }
        strip = strip.child(pill);
    }
    Some(strip)
}

fn card_grid(s: &State, skills: &[&Skill], p: &Palette, k: &Kit) -> El {
    let cols = if s.skills.main_w >= CARD_MIN_TWO_COL_W { 2 } else { 1 };
    let mut grid = col().w_full().gap(CARD_GAP);
    for chunk in skills.chunks(cols) {
        let mut r = row().w_full().gap(CARD_GAP);
        for &skill in chunk {
            r = r.child(skill_card(s, skill, p, k));
        }
        for _ in chunk.len()..cols {
            r = r.child(el().grow(1.0).min_w(0.0));
        }
        grid = grid.child(r);
    }
    grid
}

fn skill_card(s: &State, skill: &Skill, p: &Palette, k: &Kit) -> El {
    let name = skill.name.clone();
    let press_name = name.clone();
    let col_info = s.skills.collection_for(&name);
    let col_kind = col_info.map_or(CollectionKind::Domain(DomainCategory::General), |c| c.kind);
    let col_id = col_info.map_or("general", |c| c.id.as_str());
    let (tint_bg, tint_fg) = collection_tint(col_kind, col_id, p);

    let mut top = row()
        .w_full()
        .gap(10.0)
        .center_y()
        .child(
            el().size(28.0, 28.0)
                .radius(8.0)
                .fill(tint_bg)
                .center()
                .child(icon(collection_icon(col_kind), 15.0).color(tint_fg).a11y_hidden()),
        )
        .child(text(name.clone()).font(style::NAME).color(p.text).truncate().grow(1.0).min_w(0.0));

    match skill.state() {
        SkillState::Synced => {}
        SkillState::Edited => {
            top = top.child(status_pill("Edited", p.amber, p));
        }
        SkillState::Manual => {
            top = top.child(Badge::new("Manual").variant(BadgeVariant::Subtle).build(k));
        }
    }

    let source_label = s.skills.source_for(&name).map_or("Manual", |src| src.label.as_str());
    let source_kind = s.skills.source_for(&name).map_or(&SkillSourceKind::Manual, |src| &src.kind);
    let mut footer = row().w_full().gap(6.0).center_y();
    if *source_kind == SkillSourceKind::Tool && agents::has_logo(source_label) {
        footer = footer.child(agents::mark(source_label, p, 12.0, s.agent_icon(source_label)));
    } else {
        footer = footer.child(icon(source_icon(source_kind), 12.0).color(p.text_3).a11y_hidden());
    }
    let meta = format!(
        "{source_label} · {} · {} · {}",
        format_files_count(skill.files),
        format_bytes(skill.bytes),
        ago(skill.synced_at.unwrap_or(skill.updated_at), s.now),
    );
    footer = footer.child(text(meta).font(style::META).color(p.text_3).truncate().shrink().min_w(0.0));

    col()
        .key(format!("skill-{name}"))
        .role("button")
        .label(format!("{name}, {}", skill.description))
        .focusable(true)
        .focus_ring(2.0, 0.0, k.c.border_focus)
        .grow(1.0)
        .min_w(0.0)
        .px(16.0)
        .py(14.0)
        .gap(10.0)
        .radius(12.0)
        .fill(p.card)
        .border(1.0, p.hairline)
        .hover(p.hover)
        .press_scale(0.985)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State| s.skills_open(&press_name))
        .child(top)
        .child(
            text(skill.description.clone()).font(style::META).color(p.text_2).w_full().h(style::META.line_height * 2.0).wrap().max_lines(2),
        )
        .child(footer)
}

fn detail_view(s: &State, skill: &Skill, p: &Palette, k: &Kit) -> El {
    let name = skill.name.clone();
    let sk = &s.skills;
    let detail = sk.detail.as_ref().filter(|d| d.name == name);
    let active_file = sk.active_file.clone();
    let copy_seq = sk.copy_seq;
    let copied = s.is_copied(CopyTarget::Skill(copy_seq));
    let copy_label = if copied {
        "Copied"
    } else if active_file == SKILL_FILE {
        "Copy"
    } else {
        "Copy File"
    };
    let copy_text = detail.and_then(|d| d.copy_source.clone());
    let has_copy = copy_text.is_some();
    let skill_dir = sk.skill_root().join(&name);

    let copy_btn = Button::new(copy_label)
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Small)
        .disabled(!has_copy)
        .on_press_tx(move |s: &mut State, tx: &mut Tx| {
            if let Some(txt) = &copy_text {
                tx.copy(txt.clone());
                s.mark_copied(CopyTarget::Skill(copy_seq));
            }
        })
        .build(k)
        .key("skill-detail-copy");

    let reveal_dir = skill_dir.clone();
    let reveal_btn = Button::new("Show in Finder")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Small)
        .on_press(move |_: &mut State| reveal_path(&reveal_dir))
        .build(k)
        .key("skill-detail-reveal");

    let header = row()
        .w_full()
        .gap(12.0)
        .center_y()
        .child(text(name.clone()).font(style::DISPLAY).color(p.text).wrap().grow(1.0).min_w(0.0))
        .child(row().gap(8.0).center_y().child(copy_btn).child(reveal_btn).children(manage::skill_buttons(&name, k)));

    let mut doc = col()
        .key(format!("skill-detail-{name}"))
        .w_full()
        .max_w(DOC_MAX_W)
        .child(header)
        .child(text(skill.description.clone()).font(style::PROSE).color(p.text_2).wrap().mt(8.0))
        .child(metadata_strip(s, skill, detail, p, k))
        .child(manage::installed_section(s, &name, p, k))
        .child(Divider::horizontal().build(k).mt(28.0));

    if let Some(d) = detail {
        if d.files.len() > 1 {
            doc = doc.child(supporting_files_strip(&d.files, &active_file, sk.loading_file.as_deref(), p, k));
        }
        if active_file != SKILL_FILE {
            let file_size = d.files.iter().find(|f| f.path == active_file).map(|f| format_bytes(f.size));
            doc = doc.child(active_file_banner(&active_file, file_size.as_deref(), p, k));
        }
        doc = doc.child(detail_body(&name, d, &skill_dir, p, k));
    } else {
        doc = doc.child(el().w_full().mt(24.0).child(text("Reading skill files…").font(style::META).color(p.text_3)));
    }

    let related = sk.related_skills(&name, 4);
    if !related.is_empty() {
        let col_label = sk.collection_for(&name).map_or("Collection", |c| c.label.as_str());
        doc = doc.child(Divider::horizontal().build(k).mt(36.0)).child(
            col()
                .w_full()
                .mt(24.0)
                .gap(12.0)
                .child(text(format!("More in {col_label}")).font(style::SECTION_TITLE).color(p.text))
                .child(related_grid(&related, p, k)),
        );
    }

    doc
}

fn metadata_strip(s: &State, skill: &Skill, detail: Option<&SkillDetail>, p: &Palette, k: &Kit) -> El {
    let mut strip = row().key("skill-meta-strip").w_full().mt(14.0).gap(8.0).center_y().flex_wrap();

    if let Some(col_group) = s.skills.collection_for(&skill.name) {
        let cid = col_group.id.clone();
        let (tint_bg, tint_fg) = collection_tint(col_group.kind, &col_group.id, p);
        strip = strip.child(
            row()
                .key("skill-meta-collection")
                .role("button")
                .label(format!("Filter by {}", col_group.label))
                .focusable(true)
                .focus_ring(2.0, 0.0, k.c.border_focus)
                .h(24.0)
                .px(8.0)
                .gap(5.0)
                .center_y()
                .radius(6.0)
                .fill(tint_bg)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State| s.skills_shelf(SkillShelf::Collection(cid.clone())))
                .child(icon(collection_icon(col_group.kind), 12.0).color(tint_fg).a11y_hidden())
                .child(text(col_group.label.clone()).font(style::META).color(tint_fg)),
        );
    }

    if let Some(src) = s.skills.source_for(&skill.name) {
        let sid = src.id.clone();
        let mut src_pill = row()
            .key("skill-meta-source")
            .role("button")
            .label(format!("Filter by {}", src.label))
            .focusable(true)
            .focus_ring(2.0, 0.0, k.c.border_focus)
            .h(24.0)
            .px(8.0)
            .gap(5.0)
            .center_y()
            .radius(6.0)
            .fill(k.c.layer_02)
            .hover(p.hover)
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State| s.skills_shelf(SkillShelf::Source(sid.clone())));
        src_pill = src_pill.child(source_mark(s, src, p, 12.0));
        strip = strip.child(src_pill.child(text(src.label.clone()).font(style::META).color(p.text_2)));
    }

    if let Some(repo) = skill.source_repo.as_deref()
        && s.skills.source_for(&skill.name).is_some_and(|src| src.label != repo)
    {
        strip = strip.child(text(repo.to_string()).font(style::META).color(p.text_3));
    }

    let state_badge = match skill.state() {
        SkillState::Synced => Badge::new("Synced").variant(BadgeVariant::Subtle).build(k),
        SkillState::Edited => status_pill("Edited locally", p.amber, p),
        SkillState::Manual => Badge::new("Manual").variant(BadgeVariant::Subtle).build(k),
    };
    strip = strip.child(state_badge);

    if let Some(d) = detail {
        for pair in d.frontmatter.iter().take(6) {
            strip = strip.child(
                row()
                    .h(24.0)
                    .px(8.0)
                    .center_y()
                    .radius(6.0)
                    .border(1.0, p.hairline)
                    .gap(4.0)
                    .child(text(format!("{}:", pair.key)).font(style::META).color(p.text_3))
                    .child(text(pair.value.clone()).font(style::META).color(p.text_2).truncate().max_w(200.0)),
            );
        }
    }

    let stats = format!(
        "{} · {} · {}",
        format_files_count(skill.files),
        format_bytes(skill.bytes),
        ago(skill.synced_at.unwrap_or(skill.updated_at), s.now),
    );
    strip.child(text(stats).font(style::META).color(p.text_3))
}

fn supporting_files_strip(files: &[SkillFile], active_file: &str, loading_file: Option<&str>, p: &Palette, k: &Kit) -> El {
    let mut sorted: Vec<&SkillFile> = files.iter().collect();
    sorted.sort_by(|a, b| (a.path != SKILL_FILE).cmp(&(b.path != SKILL_FILE)).then_with(|| a.path.cmp(&b.path)));

    let mut pills = row().key("skill-files-strip").w_full().mt(18.0).gap(6.0).center_y().flex_wrap();
    for file in sorted {
        let path = file.path.clone();
        let active = path == active_file;
        let is_loading = loading_file == Some(path.as_str());
        let is_md = path.to_ascii_lowercase().ends_with(".md");
        let file_icon = if is_md { &FILE_MD_ICON } else { &FILE_CODE_ICON };
        let click_path = path.clone();
        let label = if is_loading { format!("{path}…") } else { path.clone() };
        let mut pill = row()
            .key(format!("skill-file-{path}"))
            .role("button")
            .label(format!("Open {path}"))
            .focusable(true)
            .focus_ring(2.0, 0.0, k.c.border_focus)
            .h(28.0)
            .px(10.0)
            .gap(6.0)
            .center_y()
            .radius(8.0)
            .cursor(Cursor::Pointer)
            .press_scale(0.985)
            .on_press(move |s: &mut State| s.skills_open_file(&click_path))
            .child(icon(file_icon, 13.0).color(if active { p.text } else { p.text_3 }).a11y_hidden())
            .child(text(label).font(style::META).color(if active { p.text } else { p.text_2 }));
        if active {
            pill = pill.fill(k.c.layer_02).border(1.0, p.hairline);
        } else {
            pill = pill.border(1.0, p.hairline).hover(p.hover);
        }
        pills = pills.child(pill);
    }
    pills
}

fn active_file_banner(active_file: &str, size: Option<&str>, p: &Palette, k: &Kit) -> El {
    let summary = match size {
        Some(sz) => format!("{active_file} · {sz}"),
        None => active_file.to_string(),
    };
    let back_btn = Button::new(format!("Back to {SKILL_FILE}"))
        .variant(ButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .on_press(|s: &mut State| s.skills_open_file(SKILL_FILE))
        .build(k)
        .key("skill-back-main");

    row()
        .key("skill-active-file-banner")
        .w_full()
        .mt(12.0)
        .gap(8.0)
        .center_y()
        .child(text(summary).font(style::PATH).color(p.text_3).truncate().grow(1.0).min_w(0.0))
        .child(back_btn)
}

fn detail_body(name: &str, detail: &SkillDetail, skill_dir: &Path, p: &Palette, k: &Kit) -> El {
    if let Some(err) = &detail.error {
        return col()
            .w_full()
            .mt(24.0)
            .px(16.0)
            .py(16.0)
            .gap(10.0)
            .radius(12.0)
            .border(1.0, p.hairline)
            .child(text(err.clone()).font(style::META).color(p.amber).wrap());
    }
    let Some(body) = detail.body.clone() else {
        return el().w_full().mt(24.0);
    };
    if let FileBody::Binary { mime_type, bytes } = body {
        let dir = skill_dir.to_path_buf();
        return col()
            .w_full()
            .mt(22.0)
            .px(18.0)
            .py(18.0)
            .gap(10.0)
            .radius(12.0)
            .fill(p.card)
            .border(1.0, p.hairline)
            .child(text(format!("{} cannot be previewed inline.", detail.active_file)).font(style::BODY).color(p.text))
            .child(text(format!("{mime_type} · {}", format_bytes(bytes))).font(style::META).color(p.text_3))
            .child(
                row().child(
                    Button::new("Show in Finder")
                        .variant(ButtonVariant::Outline)
                        .control_size(ControlSize::Small)
                        .on_press(move |_: &mut State| reveal_path(&dir))
                        .build(k),
                ),
            );
    }

    let src = match body {
        FileBody::Markdown(md) => md,
        FileBody::Text { text, lang } => {
            let ticks = longest_backtick_run(&text).max(2) + 1;
            let fence = "`".repeat(ticks);
            format!("{fence}{lang}\n{text}\n{fence}")
        }
        FileBody::Binary { .. } => unreachable!(),
    };
    let files = detail.files.clone();
    let cache_key = (detail.active_file.clone(), detail.content_hash.clone(), p.dark);
    memo(format!("skill-body-{name}"), cache_key, || {
        let md_style = feed::markdown_style(p, k).body_font(style::PROSE);
        Markdown::new(src)
            .selectable(true)
            .tasks_read_only()
            .on_link_tx(move |s: &mut State, url: &str, tx: &mut Tx| {
                if let Some(target) = relative_skill_target(url, &files) {
                    s.skills_open_file(&target);
                } else if !s.open_feeder_url(url) && is_safe_external_url(url) {
                    let _ = tx.open_url(url);
                }
            })
            .render(&md_style)
    })
    .mt(22.0)
}

fn related_grid(related: &[&Skill], p: &Palette, k: &Kit) -> El {
    let mut grid = col().w_full().gap(10.0);
    for pair in related.chunks(2) {
        let mut r = row().w_full().gap(10.0);
        for &skill in pair {
            let name = skill.name.clone();
            let press_name = name.clone();
            r = r.child(
                col()
                    .key(format!("skill-rel-{name}"))
                    .role("button")
                    .label(format!("Open skill {name}"))
                    .focusable(true)
                    .focus_ring(2.0, 0.0, k.c.border_focus)
                    .grow(1.0)
                    .min_w(0.0)
                    .px(14.0)
                    .py(12.0)
                    .gap(4.0)
                    .radius(10.0)
                    .fill(p.card)
                    .border(1.0, p.hairline)
                    .hover(p.hover)
                    .press_scale(0.985)
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut State| s.skills_open(&press_name))
                    .child(text(name).font(style::NAME).color(p.text).truncate())
                    .child(text(skill.description.clone()).font(style::META).color(p.text_2).wrap().max_lines(2)),
            );
        }
        if pair.len() == 1 {
            r = r.child(el().grow(1.0).min_w(0.0));
        }
        grid = grid.child(r);
    }
    grid
}

fn missing_skill_view(s: &State, p: &Palette, k: &Kit) -> El {
    let name = s.skills.open.as_deref().unwrap_or("Skill");
    col()
        .w_full()
        .max_w(DOC_MAX_W)
        .py(48.0)
        .gap(12.0)
        .child(text(format!("{name} isn't installed in your Feeder library.")).font(style::SECTION_TITLE).color(p.text))
        .child(text("Run Sync Skills to import skills from connected tools.").font(style::META).color(p.text_3))
        .child(
            row().gap(8.0).child(
                Button::new("Back to All Skills")
                    .variant(ButtonVariant::Outline)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut State| s.skills.close())
                    .build(k),
            ),
        )
}

fn empty_library_view(syncing: bool, p: &Palette, k: &Kit) -> El {
    let action = Button::new(if syncing { "Syncing Skills..." } else { "Sync Skills" })
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Regular)
        .disabled(syncing)
        .on_press(|s: &mut State| s.sync_skills())
        .build(k)
        .key("skills-empty-sync");
    col()
        .w_full()
        .py(56.0)
        .gap(12.0)
        .child(text("No skills gathered yet.").font(style::SECTION_TITLE).color(p.text))
        .child(
            text("Feeder collects agent skills across Claude Code, Codex, Antigravity, OpenCode, T3 Code, and Cursor into one searchable library.")
                .font(style::BODY)
                .color(p.text_2)
                .wrap()
                .max_w(520.0),
        )
        .child(row().pt(4.0).child(action))
}

fn empty_filter_view(query_active: bool, status_active: bool, p: &Palette, k: &Kit) -> El {
    let clear = Button::new("Clear Filters")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Small)
        .on_press(|s: &mut State| {
            s.skills.query = TextEdit::new("");
            s.skills.status_filter = StatusFilter::All;
            s.skills.apply_tree_filter();
        })
        .build(k)
        .key("skills-clear-filters");
    let msg = if query_active && status_active {
        "No skills match the search query and status filter."
    } else if query_active {
        "No skills match that search."
    } else {
        "No skills in this status filter."
    };
    col().w_full().py(48.0).gap(12.0).child(text(msg).font(style::BODY).color(p.text_2)).child(row().child(clear))
}

fn status_pill(label: &str, color: Color, _p: &Palette) -> El {
    row().h(20.0).px(7.0).center_y().radius(6.0).fill(color.alpha(0.14)).child(text(label.to_string()).font(style::META).color(color))
}

fn source_mark(s: &State, src: &SkillSource, p: &Palette, size: f32) -> El {
    if src.kind == SkillSourceKind::Tool && agents::has_logo(&src.label) {
        agents::mark(&src.label, p, size, s.agent_icon(&src.label))
    } else {
        icon(source_icon(&src.kind), size).color(p.text_2).a11y_hidden()
    }
}

fn source_icon(kind: &SkillSourceKind) -> &'static Icon {
    match kind {
        SkillSourceKind::Collection => &FOLDER_ICON,
        SkillSourceKind::Repo => &crate::logos::GITHUB,
        SkillSourceKind::Tool => &TOOL_ICON,
        SkillSourceKind::Local => &FOLDER_ICON,
        SkillSourceKind::Manual => &MANUAL_ICON,
    }
}

fn collection_icon(kind: CollectionKind) -> &'static Icon {
    match kind {
        CollectionKind::Suite => &SUITE_ICON,
        CollectionKind::Domain(DomainCategory::DesignMotion) => &DESIGN_ICON,
        CollectionKind::Domain(DomainCategory::Engineering) => &ENGINEER_ICON,
        CollectionKind::Domain(DomainCategory::WritingDocs) => &DOCS_ICON,
        CollectionKind::Domain(DomainCategory::ToolingOps) => &OPS_ICON,
        CollectionKind::Domain(DomainCategory::Workflow) => &WORKFLOW_ICON,
        CollectionKind::Domain(DomainCategory::General) => &SKILLS_ICON,
    }
}

fn collection_tint(kind: CollectionKind, id: &str, p: &Palette) -> (Color, Color) {
    let hue = match kind {
        CollectionKind::Domain(DomainCategory::DesignMotion) => 332.0,
        CollectionKind::Domain(DomainCategory::Engineering) => 226.0,
        CollectionKind::Domain(DomainCategory::WritingDocs) => 162.0,
        CollectionKind::Domain(DomainCategory::ToolingOps) => 48.0,
        CollectionKind::Domain(DomainCategory::Workflow) => 274.0,
        CollectionKind::Domain(DomainCategory::General) => 250.0,
        CollectionKind::Suite => {
            let mut h: u32 = 2166136261;
            for b in id.bytes() {
                h = h.wrapping_mul(16777619) ^ u32::from(b);
            }
            const HUES: [f32; 6] = [215.0, 265.0, 315.0, 175.0, 38.0, 240.0];
            HUES[(h as usize) % HUES.len()]
        }
    };
    if p.dark { (oklch(0.28, 0.04, hue).alpha(0.6), oklch(0.80, 0.11, hue)) } else { (oklch(0.93, 0.035, hue), oklch(0.46, 0.12, hue)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_tints_follow_the_domain_not_the_id() {
        let light = style::palette(false);
        let engineering = CollectionKind::Domain(DomainCategory::Engineering);
        let design = CollectionKind::Domain(DomainCategory::DesignMotion);

        assert_eq!(collection_tint(engineering, "one", &light), collection_tint(engineering, "two", &light));
        assert_ne!(collection_tint(engineering, "one", &light), collection_tint(design, "one", &light));
    }

    #[test]
    fn suite_tints_stay_stable_per_package_and_spread_across_packages() {
        let light = style::palette(false);
        let dark = style::palette(true);
        let ids = ["alpha", "beta", "gamma", "delta", "epsilon", "zeta"];
        let tints: Vec<_> = ids.iter().map(|id| collection_tint(CollectionKind::Suite, id, &light)).collect();

        assert_eq!(tints[0], collection_tint(CollectionKind::Suite, ids[0], &light));
        assert!(tints.windows(2).any(|pair| pair[0] != pair[1]));
        assert_ne!(collection_tint(CollectionKind::Suite, ids[0], &dark), tints[0]);
    }
}
