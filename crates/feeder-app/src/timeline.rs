use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use feeder_core::{FeedUpdate, ProjectSummary, ago, day_key, day_label};
use rune::{Cursor, El, GrowthSpec, Icon, Key, KeyEvent, ScrollPos, ScrollSpec, Transition, Tx, col, el, memo, row, text};
use rune_kit::shell::{SidebarPeek, SidebarToggle};
use rune_kit::{
    Button, ButtonVariant, ControlSize, Divider, Kit, MarkdownStyle, MenuItem, SidebarHeader, SidebarRow, Spinner, SplitView, TextInput,
    Toolbar, context_menu, scroll_bar,
};

use crate::notebook::CRUMB_PAD;
use crate::style::{self, Palette};
use crate::watch::TIMELINE_PAGE;
use crate::{HomeFilter, State, agents, feed, home, orb};

const FEED_MAX_W: f32 = 720.0;
const FEED_PAD: f32 = 32.0;
const AVATAR: f32 = 28.0;
const GUTTER: f32 = 12.0;
const PRELOAD: f32 = 1200.0;

static ALL_ACTIVITY_ICON: Icon = Icon {
    name: "feed-all-activity",
    view: 16.0,
    body: r#"<path d="M2.5 4.25h11M2.5 8h11M2.5 11.75h7.25" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" fill="none"/>"#,
};

static NEEDS_YOU_ICON: Icon = Icon {
    name: "feed-needs-you",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="5.5" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="M8 5.1v3.3" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/><circle cx="8" cy="10.75" r="0.8" fill="currentColor"/>"#,
};

static WORKING_ICON: Icon = Icon {
    name: "feed-working",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="5.5" stroke="currentColor" stroke-width="1.3" fill="none" stroke-dasharray="6.5 3.5"/><circle cx="8" cy="8" r="1.75" fill="currentColor"/>"#,
};

pub fn shell_view(s: &State, p: &Palette, k: &Kit, inset: f32, reduced_motion: bool, layer: &mut Vec<El>) -> El {
    let reading_project = s.nav.open.is_some();
    let body = if let Some(id) = s.nav.open {
        feed::project_content(s, id, p, k, reduced_motion, layer)
    } else {
        all_activity_view(s, p, k, layer)
    };

    let scroll_key = match s.nav.open {
        Some(id) => format!("feed-scroll-project-{id}"),
        None => format!("feed-scroll-all-{:?}", s.nav.home_filter),
    };

    let inner = col().w_full().items_center().px(FEED_PAD).pt(24.0).pb(80.0).child(body);
    let mut viewport = col().w_full().grow(1.0).min_h(0.0).child(inner).scroll(ScrollSpec { stick_bottom: false }).scroll_edge_fade(20.0);

    if s.nav.open.is_none() {
        let total: i64 = s.projects.iter().filter(|sum| !sum.project.archived).map(|sum| sum.updates).sum();
        let visible = s.filtered_timeline();
        let query = s.search.feed.text.trim();
        let unfiltered = s.nav.branch_filter.is_none() && query.is_empty() && s.nav.home_filter == HomeFilter::All;
        let more = unfiltered && (visible.len() as i64) < total;
        let watcher = s.watcher.clone();
        let asked = s.timeline_asked.clone();
        let next = s.timeline.len().max(s.timeline_limit) + TIMELINE_PAGE;
        viewport = viewport.on_scroll_offset(move |at: ScrollPos| {
            if more && at.offset[1] + PRELOAD >= at.max[1] {
                request(&asked, next, watcher.as_ref());
            }
        });
    }

    let scroll_area = scroll_bar(k, "feed-scroll-area", &scroll_key, viewport).w_full().grow(1.0).min_h(0.0).transition(Transition::none());
    let main_area = col().key("feed-main-area").w_full().grow(1.0).min_h(0.0).instant_changes().child(scroll_area);
    let toolbar = Toolbar::new()
        .leading(toolbar_breadcrumb(s, p, k))
        .trailing(crate::widgets::tabs(s, k))
        .trailing(crate::widgets::curator_button(s, p));

    SplitView::new(main_area)
        .sidebar(&s.feed_pane, |s: &mut State| &mut s.feed_pane, sidebar_view(s, p, k, reduced_motion, layer))
        .toolbar(toolbar)
        .titlebar_inset(inset)
        .frame_inset(style::PANE_INSET)
        .sidebar_toggle(SidebarToggle::new().in_header().past_lights(10.0))
        .sidebar_peek(SidebarPeek::new())
        .reduced_motion(reduced_motion)
        .build(&if reading_project { style::pane_kit(k, p) } else { style::open_pane_kit(k, p) })
}

fn toolbar_breadcrumb(s: &State, p: &Palette, k: &Kit) -> El {
    let sep = || text("/").font(style::META).color(p.text_3).px(2.0);
    let crumb_btn = |key: &str, label: &str| {
        Button::new(label.to_string()).variant(ButtonVariant::GhostMuted).control_size(ControlSize::Small).build(k).key(key.to_string())
    };
    let row_el = row().key("feed-breadcrumb").gap(2.0).center_y().shrink().min_w(0.0).instant_changes();

    if let Some(id) = s.nav.open {
        let name = s.summary(id).map_or("Project", |sum| sum.project.name.as_str()).to_string();
        return row_el
            .child(crumb_btn("feed-crumb-root", "Feed").on_press(|s: &mut State| s.close_project()))
            .child(sep())
            .child(text(name).font(style::CONTROL).color(p.text).truncate().shrink().min_w(0.0).max_w(260.0).px(CRUMB_PAD));
    }

    match s.nav.home_filter {
        HomeFilter::All => row_el.child(text("Feed").font(style::CONTROL).color(p.text).px(CRUMB_PAD)),
        HomeFilter::NeedsYou => row_el
            .child(crumb_btn("feed-crumb-root", "Feed").on_press(|s: &mut State| s.nav.home_filter = HomeFilter::All))
            .child(sep())
            .child(text("Needs you").font(style::CONTROL).color(p.text).px(CRUMB_PAD)),
        HomeFilter::Working => row_el
            .child(crumb_btn("feed-crumb-root", "Feed").on_press(|s: &mut State| s.nav.home_filter = HomeFilter::All))
            .child(sep())
            .child(text("Working").font(style::CONTROL).color(p.text).px(CRUMB_PAD)),
    }
}

fn sidebar_view(s: &State, p: &Palette, k: &Kit, reduced_motion: bool, layer: &mut Vec<El>) -> El {
    let mut search_input = TextInput::new(&s.search.feed)
        .placeholder("Search updates")
        .label("Search updates")
        .leading_icon(k.glyph.search)
        .width(None)
        .on_edit(|s: &mut State| &mut s.search.feed)
        .on_change(|s: &mut State, _| s.sync_search())
        .on_key(|s: &mut State, e: &KeyEvent, _| {
            if matches!(e.key, Key::Escape) {
                if !s.search.feed.text.is_empty() {
                    s.search.feed.text.clear();
                    s.sync_search();
                    return true;
                }
                if s.search.feed.focused {
                    s.search.feed.focused = false;
                    return true;
                }
            }
            false
        });
    if !s.search.feed.text.is_empty() {
        search_input = search_input.clear_button();
    }
    let search = search_input.build(k).key("feed-search");

    let unseen = s.unseen_count();
    let needs_count = s.projects.iter().filter(|sum| !sum.project.archived && sum.needs_you).count();
    let working_count = s.projects.iter().filter(|sum| !sum.project.archived && sum.active_pulse.is_some()).count();

    let mut all_row = SidebarRow::new("All Activity")
        .icon(&ALL_ACTIVITY_ICON)
        .selected(s.nav.open.is_none() && s.nav.home_filter == HomeFilter::All)
        .on_select(|s: &mut State, _| {
            s.close_project();
            s.nav.home_filter = HomeFilter::All;
        });
    if unseen > 0 {
        all_row = all_row.badge(unseen.to_string());
    }
    let mut shelves = col().w_full().gap(2.0).role("list").label("Activity filters").child(all_row.build(k).key("feed-shelf-all"));

    if needs_count > 0 || s.nav.home_filter == HomeFilter::NeedsYou {
        let mut needs_row = SidebarRow::new("Needs You")
            .icon(&NEEDS_YOU_ICON)
            .selected(s.nav.open.is_none() && s.nav.home_filter == HomeFilter::NeedsYou)
            .on_select(|s: &mut State, _| {
                s.close_project();
                s.nav.home_filter = HomeFilter::NeedsYou;
            });
        if needs_count > 0 {
            needs_row = needs_row.badge(needs_count.to_string());
        }
        shelves = shelves.child(needs_row.build(k).key("feed-shelf-needs"));
    }

    if working_count > 0 || s.nav.home_filter == HomeFilter::Working {
        let mut working_row = SidebarRow::new("Working")
            .icon(&WORKING_ICON)
            .selected(s.nav.open.is_none() && s.nav.home_filter == HomeFilter::Working)
            .on_select(|s: &mut State, _| {
                s.close_project();
                s.nav.home_filter = HomeFilter::Working;
            });
        if working_count > 0 {
            working_row = working_row.badge(working_count.to_string());
        }
        shelves = shelves.child(working_row.build(k).key("feed-shelf-working"));
    }

    let header = col().key("feed-sidebar-header").w_full().px(10.0).pt(4.0).pb(8.0).gap(8.0).child(search).child(shelves);

    let active = home::ordered_all_active(s);
    let archived: Vec<&ProjectSummary> = s.projects.iter().filter(|sum| sum.project.archived).collect();

    let mut sb = col().key("feed-sidebar").w_full().h_full().gap(4.0).child(header);
    let mut head = SidebarHeader::new("Projects");
    if !active.is_empty() {
        head = head.count(active.len());
    }
    sb = sb.child(head.build(k).key("feed-projects-head"));

    if active.is_empty() {
        sb = sb.child(
            col()
                .w_full()
                .grow(1.0)
                .px(16.0)
                .py(12.0)
                .child(text("Projects appear here once an agent posts an update.").font(style::META).color(p.text_3).wrap()),
        );
    } else {
        let mut list = col().w_full().px(8.0).gap(2.0).role("list").label("Projects");
        for sum in active {
            list = list.child(project_sidebar_row(s, sum, p, k, reduced_motion, layer));
        }
        let viewport = col().w_full().grow(1.0).min_h(0.0).child(list).scroll(ScrollSpec { stick_bottom: false }).scroll_edge_fade(12.0);
        sb = sb.child(scroll_bar(k, "feed-projects-scroll", "feed-projects-list", viewport).w_full().grow(1.0).min_h(0.0));
    }

    if !archived.is_empty() {
        let mut footer = col().key("feed-sidebar-footer").w_full().px(8.0).py(8.0).gap(4.0).child(Divider::horizontal().build(k)).child(
            SidebarRow::new("Archived")
                .badge(archived.len().to_string())
                .selected(s.nav.show_archived)
                .on_select(|s: &mut State, _| s.nav.show_archived = !s.nav.show_archived)
                .build(k)
                .key("feed-shelf-archived"),
        );
        if s.nav.show_archived {
            let mut arch_list = col().w_full().max_h(160.0).gap(2.0).scroll(ScrollSpec { stick_bottom: false }).scroll_edge_fade(8.0);
            for sum in archived {
                arch_list = arch_list.child(project_sidebar_row(s, sum, p, k, reduced_motion, layer));
            }
            footer = footer.child(arch_list);
        }
        sb = sb.child(footer);
    }

    sb
}

fn project_sidebar_row(s: &State, summary: &ProjectSummary, p: &Palette, k: &Kit, reduced_motion: bool, layer: &mut Vec<El>) -> El {
    let id = summary.project.id;
    let archived = summary.project.archived;
    let pinned = summary.project.pinned;
    let unseen = summary.unseen();
    let selected = s.nav.open == Some(id);

    let mut orb_el = orb::orb(&summary.project.orb, 18.0);
    if archived {
        orb_el = orb_el.opacity(0.62);
    }
    let mut orb_box = el().size(18.0, 18.0);
    if summary.active_pulse.is_some() && !archived {
        let phase = if reduced_motion { 0.65 } else { ((s.clock * 1.4).sin() as f32) * 0.5 + 0.5 };
        orb_box = orb_box.child(orb::pulse_halo(&summary.project.orb, 18.0, phase));
    }
    orb_box = orb_box.child(orb_el);

    let mut words = col().grow(1.0).min_w(0.0).gap(1.0).child(
        text(summary.project.name.clone()).font(style::CONTROL).color(if selected || unseen { p.text } else { p.text_2 }).truncate(),
    );
    if s.settings.show_folders
        && summary.project.renamed()
        && let Some(folder) = summary.project.folder()
    {
        words = words.child(text(folder).font(style::META).color(p.text_3).truncate());
    }

    let mut row_el = row()
        .key(format!("feed-proj-{id}"))
        .role("button")
        .label(summary.project.name.clone())
        .focusable(true)
        .focus_ring(2.0, 0.0, k.c.border_focus)
        .w_full()
        .min_h(32.0)
        .px(8.0)
        .py(4.0)
        .gap(8.0)
        .center_y()
        .radius(7.0)
        .fill(if selected { k.c.layer_02 } else { rune::Color::TRANSPARENT })
        .hover(p.hover)
        .press_scale(0.985)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State| s.open_project(id))
        .on_secondary_press(move |s: &mut State, ptr, _| s.nav.orb_menu = Some((id, ptr)))
        .child(orb_box)
        .child(words);

    if pinned && !archived {
        row_el = row_el.child(text("★").font(style::META).color(p.text_3));
    }
    if summary.needs_you && !archived {
        row_el = row_el.child(el().size(6.0, 6.0).radius(3.0).fill(p.amber));
    } else if summary.active_pulse.is_some() && !archived {
        row_el = row_el.child(el().size(6.0, 6.0).radius(3.0).fill(p.live));
    } else if unseen && !archived {
        row_el = row_el.child(el().size(6.0, 6.0).radius(3.0).fill(p.text_3.alpha(0.6)));
    }

    let point = s.nav.orb_menu.and_then(|(mid, ptr)| (mid == id).then_some(ptr));
    let mut ctx =
        context_menu(format!("orb-ctx-{id}"), row_el, point).item(MenuItem::new("Open").on_select(move |s: &mut State| s.open_project(id)));
    if unseen {
        ctx = ctx.item(MenuItem::new("Mark as Read").on_select(move |s: &mut State| s.mark_seen(id)));
    }
    ctx = ctx.item(MenuItem::new(if pinned { "Unpin" } else { "Pin to Front" }).on_select(move |s: &mut State| s.set_pinned(id, !pinned)));
    if let Some(path) = summary.project.path.clone() {
        ctx = ctx.item(MenuItem::new("Show in Finder").on_select(move |s: &mut State| {
            s.nav.orb_menu = None;
            crate::widgets::reveal_path(&path);
        }));
    }
    ctx.separator()
        .item(MenuItem::new(if archived { "Unarchive" } else { "Archive" }).on_select(move |s: &mut State| s.set_archived(id, !archived)))
        .on_close(|s: &mut State| s.nav.orb_menu = None)
        .build(k, layer)
}

fn all_activity_view(s: &State, p: &Palette, k: &Kit, layer: &mut Vec<El>) -> El {
    let total: i64 = s.projects.iter().filter(|sum| !sum.project.archived).map(|sum| sum.updates).sum();
    let visible = s.filtered_timeline();
    let query = s.search.feed.text.trim();
    let unfiltered = s.nav.branch_filter.is_none() && query.is_empty() && s.nav.home_filter == HomeFilter::All;
    let more = unfiltered && (visible.len() as i64) < total;
    let anyone_working = s.projects.iter().any(|sum| !sum.project.archived && sum.active_pulse.is_some());

    if s.loaded && total == 0 && unfiltered && !anyone_working {
        let tools_action = if s.tools_connected() {
            Button::new("Connected Tools…")
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .on_press_tx(crate::widgets::open_agent_setup)
                .build(k)
                .key("timeline-empty-tools")
        } else {
            Button::new("Connect Your Tools")
                .variant(ButtonVariant::Contrast)
                .control_size(ControlSize::Regular)
                .on_press_tx(crate::widgets::open_agent_setup)
                .build(k)
                .key("timeline-empty-connect")
        };
        return col()
            .key("timeline-empty")
            .w_full()
            .max_w(480.0)
            .py(48.0)
            .items_center()
            .gap(14.0)
            .child(text("No updates yet").font(style::SECTION_TITLE).color(p.text))
            .child(
                text("Updates from your coding agents across all projects stream in here.")
                    .font(style::BODY)
                    .color(p.text_2)
                    .wrap()
                    .align(rune::Align::Center),
            )
            .child(home::starter_prompt(s, p, k, p.card, "timeline-empty-copy"))
            .child(tools_action.mt(4.0));
    }

    let heading_text = if !query.is_empty() {
        "Search results"
    } else {
        match s.nav.home_filter {
            HomeFilter::All => "Feed",
            HomeFilter::NeedsYou => "Needs you",
            HomeFilter::Working => "Working",
        }
    };
    let mut top = row().key("feed-header").w_full().gap(10.0).center_y().child(text(heading_text).font(style::DISPLAY).color(p.text));
    top = top.child(rune::spacer());
    if let Some(branch) = &s.nav.branch_filter {
        top = top.child(
            Button::new(format!("Branch: {branch} ×"))
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut State| s.nav.branch_filter = None)
                .build(k)
                .key("f-branch"),
        );
    }
    if s.unseen_count() > 0 {
        top = top.child(
            Button::new("Mark All Read")
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut State| s.mark_all_seen())
                .build(k)
                .key("timeline-mark-read"),
        );
    }

    let mut page = col().key("timeline").w_full().max_w(FEED_MAX_W).gap(20.0).child(top);

    if query.is_empty() && s.nav.branch_filter.is_none() {
        if matches!(s.nav.home_filter, HomeFilter::All | HomeFilter::NeedsYou)
            && let Some(waiting) = needs_you_now(s, p, k)
        {
            page = page.child(waiting);
        }
        if matches!(s.nav.home_filter, HomeFilter::All | HomeFilter::Working)
            && let Some(live) = working_now(s, p, k)
        {
            page = page.child(live);
        }
    }

    if !visible.is_empty() {
        page = page.child(posts(s, p, k, &visible, layer));
    }

    let footer = if !s.loaded {
        el()
    } else if visible.is_empty() {
        col().items_center().gap(10.0).py(24.0).child(text("No updates match these filters.").font(style::META).color(p.text_3)).child(
            Button::new("Clear Filters")
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut State| {
                    s.search.feed.text.clear();
                    s.nav.branch_filter = None;
                    s.nav.home_filter = HomeFilter::All;
                    s.sync_search();
                })
                .build(k)
                .key("timeline-clear-filters"),
        )
    } else if !query.is_empty() && s.search.snapshot_query == query {
        let n = visible.len();
        text(format!("{n} match{} across full history", if n == 1 { "" } else { "es" })).font(style::META).color(p.text_3)
    } else if more {
        let asked = s.timeline_asked.clone();
        let next = s.timeline.len().max(s.timeline_limit) + TIMELINE_PAGE;
        Button::new("Load Earlier Updates")
            .variant(ButtonVariant::Outline)
            .control_size(ControlSize::Small)
            .on_press(move |s: &mut State| request(&asked, next, s.watcher.as_ref()))
            .build(k)
            .key("timeline-load-more")
    } else {
        text("All caught up").font(style::META).color(p.text_3)
    };

    page.child(row().w_full().justify_center().pt(8.0).child(footer))
}

struct PostRow {
    id: i64,
    key: String,
    starts_day: bool,
}

fn posts(s: &State, p: &Palette, k: &Kit, visible: &[(&FeedUpdate, &ProjectSummary)], layer: &mut Vec<El>) -> El {
    let mut previous_day = None;
    let rows: Rc<[PostRow]> = visible
        .iter()
        .map(|(update, _)| {
            let day = day_key(update.created_at);
            PostRow { id: update.id, key: format!("t-{}", update.id), starts_day: previous_day.replace(day) != Some(day) }
        })
        .collect();
    let keys = rows.clone();
    let menu = s.nav.post_menu.filter(|id| rows.iter().any(|r| r.id == *id)).map(|id| (id, feed::post_menu(id, p, k, layer)));
    let (p, k) = (*p, k.clone());
    let md = feed::markdown_style(&p, &k);
    col()
        .key("posts")
        .w_full()
        .gap(10.0)
        .growth(GrowthSpec::default())
        .virtual_rows(
            rows.len(),
            240.0,
            move |_: &State, i| keys[i].key.clone().into(),
            move |s: &State, i| {
                let PostRow { id, starts_day, .. } = rows[i];
                let (_, source) = s.timeline_source();
                let Some(u) = source.iter().find(|u| u.id == id) else { return el() };
                let Some(summary) = s.summary(u.project_id) else { return el() };
                let menu_trigger = menu.as_ref().filter(|(menu_id, _)| *menu_id == id).map(|(_, trigger)| trigger.clone());
                let mut item = col().w_full().gap(10.0);
                if starts_day {
                    item = item.child(feed::day_divider(&day_label(u.created_at, s.now), &p, i > 0));
                }
                item.child(post(s, (&p, &k, &md), u, summary, menu_trigger))
            },
        )
        .on_visible_rows(|s: &mut State, range| {
            if s.feed_visible_rows.as_ref() != Some(&range) {
                s.feed_visible_rows = Some(range);
                s.sync_media();
            }
            false
        })
}

fn request(asked: &Arc<AtomicUsize>, n: usize, watcher: Option<&crate::watch::Watcher>) {
    if asked.fetch_max(n, Ordering::Relaxed) < n
        && let Some(w) = watcher
    {
        w.timeline(n);
    }
}

fn strip_label(label: &str, p: &Palette) -> El {
    text(label.to_uppercase()).font(style::LABEL).color(p.text_3).pb(2.0)
}

fn needs_you_now(s: &State, p: &Palette, k: &Kit) -> Option<El> {
    let waiting: Vec<&ProjectSummary> = s.projects.iter().filter(|sum| !sum.project.archived && sum.needs_you).collect();
    if waiting.is_empty() {
        return None;
    }
    let mut rows = col().key("needs-you-now").w_full().gap(6.0).child(strip_label("Needs you", p));
    for summary in waiting {
        let id = summary.project.id;
        let name = summary.project.name.clone();
        let question = home::needs_you_question(summary).unwrap_or_else(|| "Waiting for your reply".into());
        let mut actions = row().gap(4.0).center_y();
        let update_id = summary.pending.as_ref().map(|pending| pending.update_id);
        if let Some(uid) = update_id {
            actions = actions
                .child(
                    Button::new("Reply")
                        .variant(ButtonVariant::Contrast)
                        .control_size(ControlSize::Small)
                        .on_press_tx(move |s: &mut State, tx: &mut Tx| {
                            s.open_project_at(id, Some(uid));
                            s.start_reply(uid, tx);
                        })
                        .build(k)
                        .label(format!("Reply to {name}"))
                        .key(format!("needs-reply-{id}")),
                )
                .child(
                    Button::new("Dismiss")
                        .variant(ButtonVariant::GhostMuted)
                        .control_size(ControlSize::Small)
                        .on_press(move |s: &mut State| s.dismiss_attention(uid))
                        .build(k)
                        .label(format!("Dismiss Needs You for {name}"))
                        .key(format!("needs-dismiss-{id}")),
                );
        }
        actions = actions.child(
            Button::new("Open")
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut State| s.open_project_at(id, update_id))
                .build(k)
                .label(format!("Open the update in {name}"))
                .key(format!("needs-open-{id}")),
        );
        rows = rows.child(
            row()
                .key(format!("needs-{id}"))
                .w_full()
                .gap(10.0)
                .center_y()
                .px(14.0)
                .py(10.0)
                .radius(10.0)
                .fill(p.amber.alpha(0.08))
                .border(1.0, p.amber.alpha(0.35))
                .child(orb::orb(&summary.project.orb, 20.0))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(text(name.clone()).font(style::AGENT).color(p.text).truncate())
                        .child(text(question).font(style::META).color(p.text_2).max_lines(2)),
                )
                .child(actions),
        );
    }
    Some(rows)
}

fn working_now(s: &State, p: &Palette, k: &Kit) -> Option<El> {
    let live: Vec<&ProjectSummary> = s.projects.iter().filter(|sum| !sum.project.archived && sum.active_pulse.is_some()).collect();
    if live.is_empty() {
        return None;
    }
    let mut rows = col().key("working-now").w_full().gap(6.0).child(strip_label("Working now", p));
    for summary in live {
        let Some(pulse) = &summary.active_pulse else { continue };
        let id = summary.project.id;
        rows = rows.child(
            row()
                .key(format!("working-{id}"))
                .w_full()
                .gap(8.0)
                .center_y()
                .px(14.0)
                .py(9.0)
                .radius(10.0)
                .fill(p.card)
                .border(1.0, p.hairline)
                .role("button")
                .label(format!("Open {}", summary.project.name))
                .focusable(true)
                .hover(p.hover)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State| s.open_project(id))
                .child(Spinner::new().size(13.0).color(p.live).build(k))
                .child(orb::orb(&summary.project.orb, 16.0))
                .child(text(format!("{} · {}", pulse.agent, summary.project.name)).font(style::AGENT).color(p.text).truncate())
                .child(text(pulse.status.clone()).font(style::META).color(p.text_2).truncate().shrink().min_w(0.0)),
        );
    }
    Some(rows)
}

fn post(s: &State, (p, k, md): (&Palette, &Kit, &MarkdownStyle), u: &FeedUpdate, summary: &ProjectSummary, menu_trigger: Option<El>) -> El {
    let id = summary.project.id;
    let uid = u.id;
    let selected = s.nav.timeline_selected == Some(uid);
    let accent = orb::accent(&summary.project.orb);
    let open_project = |key: &str, child: El| {
        row()
            .key(key.to_string())
            .role("button")
            .label(format!("Open {}", summary.project.name))
            .focusable(true)
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State| s.open_project(id))
            .child(child)
    };
    let avatar = open_project("avatar", memo(format!("t-orb-{uid}"), id, || orb::orb(&summary.project.orb, AVATAR)))
        .size(AVATAR, AVATAR)
        .press_scale(0.96);

    let mut header = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(open_project("project", text(summary.project.name.clone()).font(style::NAME).color(p.text).truncate()).shrink())
        .child(agents::post_mark(s, &u.agent, u.via.as_deref(), p, 14.0))
        .child(text(u.agent.clone()).font(style::META).color(p.text_2).truncate().shrink())
        .child(feed::action_dot(p))
        .child(text(ago(u.created_at, s.now)).font(style::META).color(p.text_3));
    header = header.child(rune::spacer()).child(feed::update_actions(s, p, u, true, menu_trigger));

    let mut words = col().grow(1.0).min_w(0.0).gap(8.0).child(header);
    let mut attention = feed::card_attention_tags(s, p, u);
    attention.extend(feed::flag_pill(s, p, u));
    if !attention.is_empty() {
        let mut tags = row().gap(6.0).center_y();
        for tag in attention {
            tags = tags.child(tag);
        }
        words = words.child(tags);
    }
    words = words.child(if s.editors.editing_update == Some(uid) {
        feed::edit_or_body(s, p, k, md, u, true)
    } else {
        memo(format!("t-body-{uid}"), (p.dark, &u.body), || post_body(p, md, u))
    });
    if let Some(media) = feed::media_view(s, p, u, FEED_MAX_W - 36.0 - AVATAR - GUTTER) {
        words = words.child(media);
    }
    if let Some(footer) = post_footer(s, p, u) {
        words = words.child(footer);
    }

    row()
        .w_full()
        .gap(GUTTER)
        .items_start()
        .px(18.0)
        .py(16.0)
        .radius(12.0)
        .fill(p.card)
        .border(if selected { 1.5 } else { 1.0 }, if selected { accent.alpha(0.75) } else { p.hairline })
        .hover(p.hover)
        .child(avatar)
        .child(words)
}

fn post_body(p: &Palette, md: &MarkdownStyle, u: &FeedUpdate) -> El {
    let mut body = col().w_full().gap(10.0);
    for (i, section) in crate::prose::sections(&u.body).into_iter().enumerate() {
        let rendered = rune_kit::Markdown::new(section.markdown)
            .selectable(true)
            .on_link_tx(|s: &mut State, url: &str, tx: &mut Tx| {
                if !s.open_feeder_url(url) {
                    let _ = tx.open_url(url);
                }
            })
            .render(md);
        let mut block = col().key(format!("s{i}")).w_full().gap(3.0);
        if let Some(label) = section.label
            && !(i == 0 && label.eq_ignore_ascii_case("done"))
        {
            block = block.child(text(crate::prose::sentence_case(&label)).font(style::META).color(p.text_3));
        }
        body = body.child(block.child(rendered));
    }
    body
}

fn post_footer(s: &State, p: &Palette, u: &FeedUpdate) -> Option<El> {
    let diff = u.diff_stat.as_deref().map(str::trim).filter(|d| !d.is_empty());
    let link = feed::notebook_link(s, p, u.id);
    let reply_count = s.replies.get(&u.id).map_or(0, Vec::len);
    let reply_link = (reply_count > 0).then(|| {
        let label = if reply_count == 1 { "1 reply".to_string() } else { format!("{reply_count} replies") };
        let (uid, pid) = (u.id, u.project_id);
        row()
            .key(format!("t-replies-{uid}"))
            .role("button")
            .label(format!("{label}, open thread"))
            .focusable(true)
            .center_y()
            .cursor(Cursor::Pointer)
            .on_press_tx(move |s: &mut State, tx: &mut Tx| {
                s.open_project_at(pid, Some(uid));
                s.start_reply(uid, tx);
            })
            .child(text(label).font(style::META).color(p.text_2))
    });
    if reply_link.is_none() && diff.is_none() && link.is_none() {
        return None;
    }
    let mut r = row().w_full().gap(8.0).center_y();
    let mut has_item = false;
    if let Some(reply_link) = reply_link {
        r = r.child(reply_link);
        has_item = true;
    }
    if let Some(diff) = diff {
        if has_item {
            r = r.child(feed::action_dot(p));
        }
        r = r.child(text(diff.to_string()).font(style::META).color(p.text_3).truncate().max_w(220.0));
        has_item = true;
    }
    if let Some(link) = link {
        if has_item {
            r = r.child(feed::action_dot(p));
        }
        r = r.child(link);
    }
    Some(r)
}
