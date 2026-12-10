use std::rc::Rc;

use feeder_core::{AttentionKind, FeedUpdate, Orb, ProjectSummary, ago, day_key, day_label, parse_attention};
use rune::{
    Cursor, DragItem, El, GrowthSpec, Icon, Key, KeyEvent, Spring, SurfaceFit, Tx, auto_grow, col, el, icon, memo, oklch, row, text,
    text_input,
};
use rune_kit::search::Fold;
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, Markdown, MarkdownStyle, Menu, MenuItem, Placement};

use crate::style::{self, Palette};
use crate::widgets::{PillTone, pill};
use crate::{CopyTarget, State, agents, orb, prose};
use std::fmt::Write as _;

const ORB: f32 = 44.0;
const COLUMN: f32 = 720.0;
const SHOT_MAX_H: f32 = 520.0;
const AVATAR: f32 = 28.0;
const GUTTER: f32 = 12.0;

pub fn visible_feed(s: &State) -> Vec<&FeedUpdate> {
    let query = s.search.project.text.trim();
    let fold = Fold::default();
    s.feed
        .iter()
        .filter(|u| match &s.nav.branch_filter {
            Some(b) => u.branch.as_deref() == Some(b.as_str()),
            None => true,
        })
        .filter(|u| {
            query.is_empty()
                || fold.contains(&u.body, query)
                || fold.contains(&u.agent, query)
                || u.branch.as_deref().is_some_and(|b| fold.contains(b, query))
        })
        .collect()
}

fn copy_project_context(s: &mut State, id: i64, tx: &mut Tx) {
    if let Some(summary) = s.summary(id) {
        tx.copy(handoff_markdown(summary, &s.feed, s.now));
        s.mark_copied(CopyTarget::ProjectContext);
    }
}

pub(crate) fn rename_project(s: &mut State, tx: &mut Tx) {
    if s.editors.editing.is_some() {
        s.commit_rename();
    } else {
        s.start_rename(tx);
    }
}

fn project_head_row(s: &State, id: i64, summary: &ProjectSummary, p: &Palette, k: &Kit, reduced_motion: bool) -> El {
    let archived = summary.project.archived;
    let pinned = summary.project.pinned;
    let count = if summary.updates == 1 { "1 update".to_string() } else { format!("{} updates", summary.updates) };
    let mut meta = row().w_full().gap(6.0).center_y().child(text(count).font(style::META).color(p.text_3));
    if let (Some(at), Some(agent)) = (summary.last_at, &summary.last_agent) {
        meta = meta
            .child(text("·").font(style::META).color(p.text_3))
            .child(text(format!("last {}", ago(at, s.now))).font(style::META).color(p.text_3))
            .child(agents::post_mark(s, agent, summary.last_via.as_deref(), p, 13.0));
    }
    if let Some(path) = &summary.project.path {
        let display_path = style::home_relative(path);
        meta = meta.child(text("·").font(style::META).color(p.text_3)).child(
            text(display_path.clone())
                .key("project-path")
                .font(style::PATH)
                .color(p.text_3)
                .truncate()
                .shrink()
                .min_w(0.0)
                .help_when_truncated(&display_path),
        );
    }

    let mut has_badges = false;
    let mut badges = row().w_full().flex_wrap().gap(6.0).center_y();
    if summary.needs_you && !archived {
        badges = badges.child(attention_badge(p, None));
        has_badges = true;
    }
    if let Some(pulse) = &summary.active_pulse
        && !archived
    {
        badges = badges.child(
            row()
                .px(7.0)
                .py(1.5)
                .radius(6.0)
                .gap(5.0)
                .center_y()
                .fill(p.live.alpha(0.14))
                .child(el().size(5.0, 5.0).radius(2.5).fill(p.live))
                .child(text(pulse.status.clone()).font(style::META).color(p.live).truncate().max_w(460.0)),
        );
        has_badges = true;
    }
    if pinned {
        badges = badges.child(pill("Pinned", PillTone::Outline(p.text_2), p));
        has_badges = true;
    }
    if archived {
        badges = badges.child(pill("Archived", PillTone::Outline(p.text_3), p));
        has_badges = true;
    }

    let mut orb_el = orb::orb(&summary.project.orb, ORB);
    if archived {
        orb_el = orb_el.opacity(0.68);
    }
    let orb_el = orb_el.key(format!("orb-{id}")).matched(format!("orb-{id}")).motion(Spring::new(0.5, 0.18));
    let mut orb_box = el().size(ORB, ORB);
    if summary.active_pulse.is_some() && !archived {
        let phase = if reduced_motion { 0.65 } else { ((s.clock * 1.4).sin() as f32) * 0.5 + 0.5 };
        orb_box = orb_box.child(orb::pulse_halo(&summary.project.orb, ORB, phase));
    }
    orb_box = orb_box.child(orb_el);

    let mut actions = row().gap(6.0).center_y();
    if s.editors.editing.is_some() {
        actions = actions.child(
            Button::new("Done")
                .variant(ButtonVariant::Submit)
                .control_size(ControlSize::Small)
                .on_press_tx(rename_project)
                .build(k)
                .key("rename-button"),
        );
    } else {
        if !archived {
            actions = actions.child(
                Button::new("Update Notes")
                    .variant(ButtonVariant::Outline)
                    .control_size(ControlSize::Small)
                    .on_press_tx(move |s: &mut State, tx: &mut Tx| s.start_project_curator(id, tx))
                    .build(k)
                    .label("Run Curator for this project")
                    .key("project-curator-btn"),
            );
        }
        if s.nav.feed_for == Some(id) && !s.feed.is_empty() {
            let context_label = if s.is_copied(CopyTarget::ProjectContext) { "Copied" } else { "Copy Context" };
            actions = actions.child(
                Button::new(context_label)
                    .variant(ButtonVariant::Outline)
                    .control_size(ControlSize::Small)
                    .on_press_tx(move |s: &mut State, tx: &mut Tx| copy_project_context(s, id, tx))
                    .build(k)
                    .key("copy-context"),
            );
        }
    }

    let top =
        row().w_full().gap(10.0).center_y().child(row().grow(1.0).min_w(0.0).child(title(s, p, &summary.project.name))).child(actions);
    let mut info = col().grow(1.0).min_w(0.0).gap(5.0).child(top).child(meta);
    if has_badges {
        info = info.child(badges);
    }

    row().key("project-head-row").w_full().gap(14.0).items_start().child(el().pt(2.0).child(orb_box)).child(info)
}

pub fn project_content(s: &State, id: i64, p: &Palette, k: &Kit, reduced_motion: bool, layer: &mut Vec<El>) -> El {
    let Some(summary) = s.summary(id) else {
        return col().key("feed").w_full().max_w(COLUMN);
    };
    let head = project_head_row(s, id, summary, p, k, reduced_motion);
    let intro = intro_extras(s, p, k, summary, col().key("intro").w_full().pb(20.0).child(head));

    let mut timeline = col().key("timeline").w_full();
    if s.nav.feed_for == Some(id) {
        let search_active = s.search.project_open || !s.search.project.text.is_empty();
        if s.nav.branch_filter.is_some() || search_active {
            timeline = timeline.child(project_toolbar(s, p));
        }

        let visible = visible_feed(s);
        let menu = s.nav.post_menu.filter(|mid| visible.iter().any(|u| u.id == *mid)).map(|mid| (mid, post_menu(mid, p, k, layer)));
        struct PostRow {
            src: usize,
            id: i64,
            key: String,
            starts_day: bool,
        }
        if !visible.is_empty() {
            let mut prev_day: Option<i64> = None;
            let mut cursor = 0_usize;
            let post_rows: Rc<[PostRow]> = visible
                .iter()
                .map(|u| {
                    let dk = day_key(u.created_at);
                    let starts_day = prev_day.replace(dk) != Some(dk);
                    let src = s.feed.iter().skip(cursor).position(|f| f.id == u.id).map_or(s.feed.len(), |at| cursor + at);
                    cursor = src.saturating_add(1);
                    PostRow { src, id: u.id, key: format!("u-{}", u.id), starts_day }
                })
                .collect();
            let keys = post_rows.clone();
            let (row_p, row_k) = (*p, k.clone());
            let row_md = markdown_style(&row_p, &row_k);
            let rows = col()
                .key("project-posts")
                .w_full()
                .growth(GrowthSpec::default())
                .virtual_rows(
                    post_rows.len(),
                    260.0,
                    move |_: &State, i| keys[i].key.clone().into(),
                    move |s: &State, i| {
                        let row_info = &post_rows[i];
                        let Some(u) = s.feed.get(row_info.src).filter(|u| u.id == row_info.id) else { return el() };
                        let Some(summary) = s.summary(id) else { return el() };
                        let menu_trigger = menu.as_ref().filter(|(mid, _)| *mid == row_info.id).map(|(_, trigger)| trigger.clone());
                        let mut row_el = col().w_full();
                        if row_info.starts_day {
                            row_el = row_el.child(day_divider(&day_label(u.created_at, s.now), &row_p, i > 0));
                        }
                        row_el.child(update_card(
                            s,
                            (&row_p, &row_k, &row_md),
                            u,
                            CardHeader::Project { orb: &summary.project.orb, latest: i == 0 },
                            menu_trigger,
                        ))
                    },
                )
                .on_visible_rows(|s: &mut State, range| {
                    if s.project_visible_rows.as_ref() != Some(&range) {
                        s.project_visible_rows = Some(range);
                        s.sync_media();
                    }
                    false
                });
            timeline = timeline.child(rows);
        } else {
            let empty_msg = if !s.search.project.text.trim().is_empty() {
                "No updates match this filter."
            } else if s.nav.branch_filter.is_some() {
                "No updates on this branch."
            } else {
                "No updates yet. Ask an agent in this project to post a Feeder update."
            };
            timeline = timeline.child(text(empty_msg).font(style::META).color(p.text_3).py(16.0));
        }
        if s.nav.branch_filter.is_none()
            && s.search.project.text.trim().is_empty()
            && s.feed.len() >= s.limit
            && (s.feed.len() as i64) < summary.updates
        {
            timeline = timeline.child(
                Button::new("Show Older")
                    .variant(ButtonVariant::Outline)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut State| s.show_more())
                    .build(k)
                    .key("older")
                    .mt(12.0),
            );
        }
    }

    col().key("column").w_full().max_w(COLUMN).child(intro).child(timeline)
}

fn intro_extras(s: &State, p: &Palette, k: &Kit, summary: &ProjectSummary, intro: El) -> El {
    let id = summary.project.id;
    let has_brief = s.editors.brief_editing == Some(id) || summary.project.brief.as_deref().map(str::trim).is_some_and(|b| !b.is_empty());
    if !has_brief {
        return intro.child(
            row().key("intro-actions").w_full().mt(10.0).center_y().child(
                crate::widgets::bar_button("add-brief", "+ Add Project Brief", p)
                    .border(1.0, p.hairline)
                    .on_press_tx(move |s: &mut State, tx: &mut Tx| s.start_brief_edit(id, tx)),
            ),
        );
    }

    intro.child(brief_card(s, p, k, summary))
}

fn brief_card(s: &State, p: &Palette, k: &Kit, summary: &ProjectSummary) -> El {
    let id = summary.project.id;
    if s.editors.brief_editing == Some(id) {
        let field = text_input(&s.editors.brief_draft, style::BODY)
            .key("brief-input")
            .label("Project brief")
            .grow(1.0)
            .min_w(0.0)
            .color(p.text)
            .caret(p.text, p.selection)
            .placeholder("Goal, current focus, and the commands that check work…", p.text_3)
            .on_edit(|s: &mut State| &mut s.editors.brief_draft)
            .on_input_key(|s: &mut State, e: &KeyEvent, _tx: &mut Tx| {
                if matches!(e.key, Key::Escape) {
                    s.editors.brief_editing = None;
                    return true;
                }
                if matches!(e.key, Key::Enter) && e.mods.cmd {
                    s.save_brief();
                    return true;
                }
                false
            });
        return col()
            .key("brief-editor")
            .w_full()
            .max_w(COLUMN)
            .mt(10.0)
            .padding(14.0)
            .gap(10.0)
            .radius(12.0)
            .fill(p.card)
            .border(1.0, p.hairline)
            .child(
                row()
                    .w_full()
                    .center_y()
                    .child(text("PINNED BRIEF").font(style::LABEL).color(p.text_3))
                    .child(rune::spacer())
                    .child(text("⌘Enter to save").font(style::META).color(p.text_3)),
            )
            .child(el().w_full().padding(10.0).radius(8.0).fill(p.bg).border(1.0, p.hairline).child(auto_grow(field, 2, 6).w_full()))
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .child(
                        Button::new("Clear")
                            .variant(ButtonVariant::Ghost)
                            .on_press(|s: &mut State| {
                                s.editors.brief_draft.text.clear();
                                s.save_brief();
                            })
                            .build(k),
                    )
                    .child(rune::spacer())
                    .child(
                        Button::new("Cancel")
                            .variant(ButtonVariant::Ghost)
                            .on_press(|s: &mut State| s.editors.brief_editing = None)
                            .build(k),
                    )
                    .child(Button::new("Save Brief").variant(ButtonVariant::Submit).on_press(|s: &mut State| s.save_brief()).build(k)),
            );
    }

    if let Some(brief) = summary.project.brief.as_deref().map(str::trim).filter(|b| !b.is_empty()) {
        col()
            .key("brief-bio")
            .w_full()
            .mt(12.0)
            .px(14.0)
            .py(10.0)
            .gap(6.0)
            .radius(10.0)
            .fill(p.card)
            .border(1.0, p.hairline)
            .child(text(brief.to_string()).font(style::BODY).color(p.text_2).wrap().selectable(true))
            .child(
                row().w_full().child(
                    row()
                        .key("edit-brief")
                        .role("button")
                        .label("Edit project brief")
                        .focusable(true)
                        .h(22.0)
                        .px(8.0)
                        .center_y()
                        .radius(6.0)
                        .hover(p.hover)
                        .cursor(Cursor::Pointer)
                        .on_press_tx(move |s: &mut State, tx: &mut Tx| s.start_brief_edit(id, tx))
                        .child(text("Edit Brief").font(style::META).color(p.text_3)),
                ),
            )
    } else {
        row().w_full().mt(10.0).child(
            crate::widgets::bar_button("add-brief", "+ Add Project Brief", p)
                .border(1.0, p.hairline)
                .on_press_tx(move |s: &mut State, tx: &mut Tx| s.start_brief_edit(id, tx)),
        )
    }
}

fn project_toolbar(s: &State, p: &Palette) -> El {
    let mut bar = row().key("project-toolbar").w_full().pb(14.0).gap(6.0).center_y().flex_wrap();
    if s.search.project_open || !s.search.project.text.is_empty() {
        let search = text_input(&s.search.project, style::META)
            .key("project-search")
            .label("Filter updates in this project")
            .single_line()
            .grow(1.0)
            .min_w(0.0)
            .color(p.text)
            .caret(p.text, p.selection)
            .placeholder("Filter updates in this project…  ⌘F", p.text_3)
            .on_edit(|s: &mut State| &mut s.search.project)
            .on_input_key(|s: &mut State, e: &KeyEvent, _tx: &mut Tx| {
                if matches!(e.key, Key::Escape) {
                    if !s.search.project.text.is_empty() {
                        s.search.project.text.clear();
                    } else {
                        s.search.project_open = false;
                        s.search.project.focused = false;
                    }
                    return true;
                }
                false
            });
        let clear = row()
            .key("clear-project-search")
            .role("button")
            .label("Close project search")
            .size(18.0, 18.0)
            .center()
            .radius(5.0)
            .hover(p.hover)
            .cursor(Cursor::Pointer)
            .on_press(|s: &mut State| {
                s.search.project.text.clear();
                s.search.project_open = false;
                s.search.project.focused = false;
            })
            .child(text("×").font(style::META).color(p.text_3));
        let search_box = row()
            .grow(1.0)
            .min_w(160.0)
            .h(26.0)
            .px(10.0)
            .gap(6.0)
            .center_y()
            .radius(8.0)
            .fill(p.card)
            .border(1.0, p.hairline)
            .child(search)
            .child(clear);
        bar = bar.child(search_box);
    }
    if let Some(branch) = &s.nav.branch_filter {
        bar = bar.child(
            row()
                .key("pv-branch-clear")
                .role("button")
                .label(format!("Clear branch filter: {branch}"))
                .focusable(true)
                .shrink()
                .h(26.0)
                .px(10.0)
                .gap(4.0)
                .center_y()
                .radius(8.0)
                .fill(p.hover)
                .border(1.0, p.text_3.alpha(0.45))
                .hover(p.hover)
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut State| {
                    s.nav.branch_filter = None;
                    s.lightbox.dirty = true;
                })
                .child(text("Branch:").font(style::META).color(p.text))
                .child(text(branch.clone()).font(style::META).color(p.text).truncate_middle().shrink().help_when_truncated(branch))
                .child(text("×").font(style::META).color(p.text)),
        );
    }
    bar
}

pub fn day_divider(label: &str, p: &Palette, spaced: bool) -> El {
    row()
        .w_full()
        .pt(if spaced { 10.0 } else { 0.0 })
        .pb(12.0)
        .center_y()
        .child(text(label.to_uppercase()).font(style::LABEL).color(p.text_3))
}

fn handoff_markdown(summary: &ProjectSummary, feed: &[FeedUpdate], now: i64) -> String {
    let mut out = format!("# {}\n", summary.project.name);
    if let Some(path) = &summary.project.path {
        let _ = writeln!(out, "\nProject folder: `{}`", path.display());
    }
    if let Some(brief) = summary.project.brief.as_deref().map(str::trim).filter(|brief| !brief.is_empty()) {
        let _ = write!(out, "\n## Project brief\n\n{brief}\n");
    }
    let _ = writeln!(out, "\nCopied {}.", handoff_stamp(now, now));
    for u in feed.iter().take(3) {
        let _ = write!(
            out,
            "\n## {} · {}{}\n",
            u.agent,
            handoff_stamp(u.created_at, now),
            u.branch.as_deref().map_or_default(|b| format!(" · `{b}`"))
        );
        let mut provenance = Vec::new();
        if let Some(sha) = u.commit_sha.as_deref().filter(|sha| !sha.is_empty()) {
            provenance.push(format!("commit `{sha}`"));
        }
        if let Some(diff) = u.diff_stat.as_deref().filter(|diff| !diff.is_empty()) {
            provenance.push(diff.to_string());
        }
        if !provenance.is_empty() {
            let _ = writeln!(out, "{}", provenance.join(" · "));
        }
        let _ = write!(out, "\n{}\n", u.body.trim());
    }
    out
}

fn handoff_stamp(ms: i64, now: i64) -> String {
    let time = feeder_core::local_time(ms);
    format!("{} {:02}:{:02}", day_label(ms, now), time.minute_of_day / 60, time.minute_of_day % 60)
}

fn title(s: &State, p: &Palette, name: &str) -> El {
    let Some(edit) = &s.editors.editing else {
        return text(name.to_string())
            .key("title")
            .font(style::DISPLAY)
            .color(p.text)
            .truncate()
            .cursor(Cursor::Text)
            .on_double_press_tx(|s: &mut State, tx: &mut Tx| s.start_rename(tx));
    };
    let mut field = text_input(edit, style::DISPLAY)
        .key("rename")
        .label("Project name")
        .single_line()
        .max_w(380.0)
        .color(p.text)
        .caret(p.text, p.selection)
        .placeholder("Folder name", p.text_3)
        .on_edit(|s: &mut State| match s.editors.editing.as_mut() {
            Some(edit) => edit,
            None => &mut s.scratch_edit,
        })
        .on_submit(|s: &mut State, _tx: &mut Tx| s.commit_rename())
        .on_input_key(|s: &mut State, e: &KeyEvent, _tx: &mut Tx| {
            if matches!(e.key, Key::Escape) {
                s.cancel_rename();
                return true;
            }
            false
        });
    if edit.text.is_empty() {
        field = field.min_w(156.0);
    }
    row().px(12.0).py(2.0).radius(8.0).fill(p.card).border(1.0, p.hairline).center_y().child(field)
}

pub fn markdown_style(p: &Palette, k: &Kit) -> MarkdownStyle {
    MarkdownStyle::from_kit(k)
        .body_font(style::BODY)
        .text(p.text)
        .muted(p.text_2)
        .inline_code_bg(p.hover)
        .inline_code_font(0.9, 400.0)
        .strong_weight(style::MEDIUM)
        .heading_font(1, style::SECTION_TITLE)
        .heading_font(2, style::SECTION_TITLE)
        .heading_font(3, style::NAME)
        .heading_font(4, style::NAME)
        .list(18.0, 5.0)
        .rule(p.hairline)
}

pub fn first_line(body: &str, max_chars: usize) -> String {
    let raw = body.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").trim_start_matches("- ").trim_start_matches("* ");
    let clean: String = raw.replace("**", "").replace('`', "");
    if clean.chars().count() <= max_chars {
        return clean;
    }
    let truncated: String = clean.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{truncated}…")
}

pub fn branch_pill_clickable(s: &State, p: &Palette, branch: Option<&str>) -> Option<El> {
    let b = branch.map(str::trim).filter(|b| !b.is_empty())?;
    let active = s.nav.branch_filter.as_deref() == Some(b);
    let owned = b.to_string();
    Some(
        el().role("button")
            .label(format!("Filter by branch {b}"))
            .focusable(true)
            .px(6.0)
            .py(1.5)
            .radius(5.0)
            .fill(p.hover)
            .border(1.0, if active { p.text_3.alpha(0.6) } else { p.hairline.alpha(0.0) })
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State| s.toggle_branch_filter(&owned))
            .child(text(b.to_string()).font(style::PATH).color(if active { p.text } else { p.text_3 }).truncate().max_w(150.0)),
    )
}

pub fn diff_badge(p: &Palette, diff_stat: Option<&str>) -> Option<El> {
    let d = diff_stat.map(str::trim).filter(|d| !d.is_empty())?;
    Some(
        el().px(6.0)
            .py(1.5)
            .radius(5.0)
            .border(1.0, p.hairline)
            .child(text(d.to_string()).font(style::PATH).color(p.text_3).truncate().max_w(130.0)),
    )
}

pub fn attention_badge(p: &Palette, kind: Option<AttentionKind>) -> El {
    let label = match kind {
        Some(AttentionKind::Blocked) => "Blocked",
        Some(AttentionKind::DecisionNeeded) => "Decision needed",
        None => "Needs you",
    };
    row()
        .px(6.0)
        .py(1.5)
        .radius(5.0)
        .gap(5.0)
        .center_y()
        .fill(p.amber.alpha(0.14))
        .child(el().size(5.0, 5.0).radius(2.5).fill(p.amber))
        .child(text(label).font(style::META).color(p.text))
}

pub fn card_attention_tags(s: &State, p: &Palette, u: &FeedUpdate) -> Vec<El> {
    let Some(kind) = parse_attention(&u.body) else {
        return vec![];
    };
    if s.is_open_attention(u) {
        let uid = u.id;
        let dismiss = row()
            .key(format!("dismiss-u-{uid}"))
            .role("button")
            .label("Dismiss needs you")
            .focusable(true)
            .px(7.0)
            .py(1.5)
            .radius(5.0)
            .center_y()
            .border(1.0, p.hairline)
            .hover(p.hover)
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State| s.dismiss_attention(uid))
            .child(text("Dismiss").font(style::META).color(p.text_3));
        return vec![attention_badge(p, Some(kind)), dismiss];
    }
    if s.has_human_reply(u.id) {
        return vec![pill("Answered", PillTone::Outline(p.text_3), p)];
    }
    vec![]
}

pub fn post_action(p: &Palette, key: String, a11y: &str, content: El) -> El {
    row()
        .key(key)
        .role("button")
        .label(a11y.to_string())
        .focusable(true)
        .h(22.0)
        .px(7.0)
        .center_y()
        .radius(6.0)
        .hover(p.hover)
        .cursor(Cursor::Pointer)
        .child(content)
}

pub(crate) fn action_dot(p: &Palette) -> El {
    el().size(2.0, 2.0).radius(1.0).fill(p.text_3)
}

pub(crate) fn more_action(uid: i64, p: &Palette) -> El {
    let dots = row().gap(2.0).center_y().children((0..3).map(|_| action_dot(p))).a11y_hidden();
    post_action(p, format!("more-u-{uid}"), "More actions", dots)
        .on_press(move |s: &mut State| s.nav.post_menu = if s.nav.post_menu == Some(uid) { None } else { Some(uid) })
}

pub fn post_menu(uid: i64, p: &Palette, k: &Kit, layer: &mut Vec<El>) -> El {
    Menu::new(format!("post-menu-{uid}"))
        .trigger(more_action(uid, p))
        .open(true)
        .placement(Placement::BottomEnd)
        .min_width(160.0)
        .on_close(|s: &mut State| s.nav.post_menu = None)
        .item(MenuItem::new("Edit").on_select_tx(move |s: &mut State, tx: &mut Tx| {
            s.nav.post_menu = None;
            s.start_edit_update(uid, tx);
        }))
        .separator()
        .item(MenuItem::new("Delete…").danger(true).on_select(move |s: &mut State| {
            s.nav.post_menu = None;
            s.nav.delete_confirm = Some(uid);
        }))
        .build(k, layer)
}

pub fn update_actions(s: &State, p: &Palette, u: &FeedUpdate, open_on_reply: bool, menu_trigger: Option<El>) -> El {
    let uid = u.id;
    let project_id = u.project_id;
    let body = u.body.clone();
    let button =
        |key: String, label: &str, a11y: &str| post_action(p, key, a11y, text(label.to_string()).font(style::META).color(p.text_3));
    let copy_label = if s.is_copied(CopyTarget::Update(uid)) { "Copied" } else { "Copy" };
    let copy = button(format!("copy-u-{uid}"), copy_label, "Copy update").on_press_tx(move |s: &mut State, tx: &mut Tx| {
        tx.copy(body.clone());
        s.mark_copied(CopyTarget::Update(uid));
    });
    let reply = button(format!("reply-u-{uid}"), "Reply", "Reply to update").on_press_tx(move |s: &mut State, tx: &mut Tx| {
        if open_on_reply {
            s.open_project_at(project_id, Some(uid));
        }
        s.start_reply(uid, tx);
    });
    let mut actions = row().gap(2.0).center_y().child(copy).child(reply);
    if !s.update_is_flagged_or_reviewed(uid) {
        let save = button(format!("flag-u-{uid}"), "Save to Library", "Save update to Library")
            .on_press(move |s: &mut State| s.flag_update_for_notebook(uid));
        actions = actions.child(save);
    }
    actions.child(menu_trigger.unwrap_or_else(|| more_action(uid, p)))
}

pub fn flag_pill(s: &State, p: &Palette, u: &FeedUpdate) -> Option<El> {
    if !s.open_flag_for_update(u.id) && !matches!(s.review_statuses.get(&u.id), Some(feeder_core::FeedReviewStatus::Queued)) {
        return None;
    }
    let (uid, project_id) = (u.id, u.project_id);
    Some(
        row()
            .key(format!("flagged-u-{uid}"))
            .role("button")
            .label("Flagged for Library, review with Curator")
            .help("Review with Curator")
            .focusable(true)
            .px(7.0)
            .py(1.5)
            .radius(5.0)
            .center_y()
            .border(1.0, p.hairline)
            .hover(p.hover)
            .cursor(Cursor::Pointer)
            .on_press_tx(move |s: &mut State, tx: &mut Tx| s.open_flag_review(Some(project_id), tx))
            .child(text("Flagged · Review").font(style::META).color(p.text_2)),
    )
}

pub fn notebook_link(s: &State, p: &Palette, update_id: i64) -> Option<El> {
    let (page_id, title) =
        if let Some(change) = s.notebook.gardener.changes.iter().find(|c| !c.is_reverted() && c.source_updates.contains(&update_id)) {
            (change.page_id, change.page_title.clone())
        } else if let Some(feeder_core::FeedReviewStatus::Reviewed { note_id: Some(page_id) }) = s.review_statuses.get(&update_id)
            && let Some(page) = s.notebook.page(*page_id)
        {
            (page.id, page.title.clone())
        } else {
            return None;
        };
    Some(
        row()
            .key(format!("nb-link-{update_id}-{page_id}"))
            .role("button")
            .label(format!("Open Library note {title}"))
            .help(format!("Open \"{title}\""))
            .focusable(true)
            .center_y()
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State| s.open_notebook_page_from_anywhere(page_id))
            .child(text("Open in Library ›").font(style::META).color(p.text_2)),
    )
}

#[derive(Clone, Copy)]
pub(crate) enum CardHeader<'a> {
    Project { orb: &'a Orb, latest: bool },
    Feed { summary: &'a ProjectSummary },
}

pub(crate) fn update_card(
    s: &State,
    (p, k, md): (&Palette, &Kit, &MarkdownStyle),
    u: &FeedUpdate,
    header: CardHeader<'_>,
    menu_trigger: Option<El>,
) -> El {
    let strong = match header {
        CardHeader::Project { latest, .. } => latest,
        CardHeader::Feed { .. } => true,
    };

    let mut tags = row().w_full().flex_wrap().gap(6.0).center_y();
    let mut has_tags = false;
    if let CardHeader::Project { .. } = header {
        if let Some(pill) = branch_pill_clickable(s, p, u.branch.as_deref()) {
            tags = tags.child(pill);
            has_tags = true;
        }
        if let Some(diff) = diff_badge(p, u.diff_stat.as_deref()) {
            tags = tags.child(diff);
            has_tags = true;
        }
    }
    for badge in card_attention_tags(s, p, u) {
        tags = tags.child(badge);
        has_tags = true;
    }
    if let Some(flag) = flag_pill(s, p, u) {
        tags = tags.child(flag);
        has_tags = true;
    }
    let body = edit_or_body(s, p, k, md, u, strong);

    match header {
        CardHeader::Project { orb, .. } => {
            let selected = s.nav.feed_selected == Some(u.id);
            let accent = orb::accent(orb);
            let who = row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(agents::post_mark(s, &u.agent, u.via.as_deref(), p, 16.0))
                .child(text(u.agent.clone()).font(style::AGENT).color(p.text).truncate().shrink().help_when_truncated(&u.agent))
                .child(text("·").font(style::META).color(p.text_3))
                .child(text(ago(u.created_at, s.now)).font(style::META).color(p.text_3))
                .child(rune::spacer())
                .child(update_actions(s, p, u, false, menu_trigger));
            let mut card = col()
                .w_full()
                .min_w(0.0)
                .gap(12.0)
                .padding(20.0)
                .radius(14.0)
                .fill(p.card)
                .border(if selected { 1.5 } else { 1.0 }, if selected { accent.alpha(0.75) } else { p.hairline })
                .child(who);
            if has_tags {
                card = card.child(tags);
            }
            card = card.child(rune::rule(1.0, p.hairline)).child(body);
            if let Some(media) = media_view(s, p, u, COLUMN - 40.0) {
                card = card.child(media);
            }
            if let Some(link) = notebook_link(s, p, u.id) {
                card = card.child(row().w_full().child(link));
            }
            if let Some(replies) = replies_section(s, p, k, u) {
                card = card.child(replies);
            }
            el().w_full().pb(12.0).child(card)
        }
        CardHeader::Feed { summary } => {
            let uid = u.id;
            let id = summary.project.id;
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

            let mut head = row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(open_project("project", text(summary.project.name.clone()).font(style::NAME).color(p.text).truncate()).shrink())
                .child(agents::post_mark(s, &u.agent, u.via.as_deref(), p, 14.0))
                .child(text(u.agent.clone()).font(style::META).color(p.text_2).truncate().shrink().help_when_truncated(&u.agent))
                .child(action_dot(p))
                .child(text(ago(u.created_at, s.now)).font(style::META).color(p.text_3));
            head = head.child(rune::spacer()).child(update_actions(s, p, u, true, menu_trigger));

            let mut words = col().grow(1.0).min_w(0.0).gap(8.0).child(head);
            if has_tags {
                words = words.child(tags);
            }
            words = words.child(body);
            if let Some(media) = media_view(s, p, u, COLUMN - 36.0 - AVATAR - GUTTER) {
                words = words.child(media);
            }
            if let Some(footer) = feed_footer(s, p, u) {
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
    }
}

fn feed_footer(s: &State, p: &Palette, u: &FeedUpdate) -> Option<El> {
    let diff = u.diff_stat.as_deref().map(str::trim).filter(|d| !d.is_empty());
    let link = notebook_link(s, p, u.id);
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
            r = r.child(action_dot(p));
        }
        r = r.child(text(diff.to_string()).font(style::META).color(p.text_3).truncate().max_w(220.0));
        has_item = true;
    }
    if let Some(link) = link {
        if has_item {
            r = r.child(action_dot(p));
        }
        r = r.child(link);
    }
    Some(r)
}

pub fn edit_or_body(s: &State, p: &Palette, k: &Kit, md: &MarkdownStyle, u: &FeedUpdate, strong: bool) -> El {
    let uid = u.id;
    if s.editors.editing_update == Some(uid) {
        let field = text_input(&s.editors.edit_update_body, style::BODY)
            .key(format!("edit-body-{uid}"))
            .label("Edit update")
            .grow(1.0)
            .min_w(0.0)
            .color(p.text)
            .caret(p.text, p.selection)
            .on_edit(|s: &mut State| &mut s.editors.edit_update_body)
            .on_input_key(|s: &mut State, e: &KeyEvent, _tx: &mut Tx| {
                if matches!(e.key, Key::Escape) {
                    s.editors.editing_update = None;
                    return true;
                }
                if matches!(e.key, Key::Enter) && e.mods.cmd {
                    s.save_update_edit();
                    return true;
                }
                false
            });
        return col()
            .w_full()
            .gap(10.0)
            .child(el().w_full().padding(10.0).radius(8.0).fill(p.bg).border(1.0, p.hairline).child(auto_grow(field, 3, 10).w_full()))
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .child(text("⌘Enter to save").font(style::META).color(p.text_3))
                    .child(rune::spacer())
                    .child(
                        Button::new("Cancel")
                            .variant(ButtonVariant::Ghost)
                            .on_press(|s: &mut State| s.editors.editing_update = None)
                            .build(k),
                    )
                    .child(
                        Button::new("Save")
                            .variant(ButtonVariant::Submit)
                            .disabled(s.editors.edit_update_body.text.trim().is_empty())
                            .on_press(|s: &mut State| s.save_update_edit())
                            .build(k),
                    ),
            );
    }
    memo(format!("f-body-{uid}"), (p.dark, strong, &u.body), || body(p, md, u, strong))
}

pub fn body(p: &Palette, md: &MarkdownStyle, u: &FeedUpdate, strong: bool) -> El {
    let mut body = col().w_full().gap(10.0);
    for (i, section) in prose::sections(&u.body).into_iter().enumerate() {
        let mut block = col().key(format!("s{i}")).w_full().gap(3.0);
        if let Some(label) = section.label
            && !(i == 0 && label.eq_ignore_ascii_case("done"))
        {
            block = block.child(text(prose::sentence_case(&label)).font(style::META).color(p.text_3));
        }
        let rendered = Markdown::new(section.markdown)
            .selectable(true)
            .on_link_tx(|s: &mut State, url: &str, tx: &mut Tx| {
                if !s.open_feeder_url(url) {
                    let _ = tx.open_url(url);
                }
            })
            .render(md);
        block = block.child(if strong { rendered } else { rendered.opacity(0.88) });
        body = body.child(block);
    }
    body
}

pub fn replies_section(s: &State, p: &Palette, k: &Kit, u: &FeedUpdate) -> Option<El> {
    let uid = u.id;
    let replies = s.replies.get(&uid).map_or(&[][..], Vec::as_slice);
    let replying = s.editors.replying_to == Some(uid);
    if replies.is_empty() && !replying {
        return None;
    }

    let mut box_el = col().w_full().gap(8.0).pt(6.0).child(rune::rule(1.0, p.hairline));
    for r in replies {
        let rid = r.id;
        let reply_body = r.body.clone();
        let mut meta = row().w_full().gap(6.0).center_y().child(
            text(r.author.clone())
                .font(style::AGENT)
                .color(if r.from_human { p.text } else { p.text_2 })
                .truncate()
                .shrink()
                .help_when_truncated(&r.author),
        );
        if r.from_human && r.read_at.is_none() {
            meta = meta.child(
                el().px(5.0).py(1.0).radius(4.0).fill(p.amber.alpha(0.14)).child(text("Waiting on agent").font(style::META).color(p.amber)),
            );
        }
        meta = meta.child(rune::spacer());
        if r.from_human {
            let copy_label = if s.is_copied(CopyTarget::Reply(rid)) { "Copied" } else { "Copy" };
            meta = meta.child(
                row()
                    .key(format!("copy-r-{rid}"))
                    .role("button")
                    .label("Copy reply")
                    .focusable(true)
                    .h(20.0)
                    .px(6.0)
                    .center_y()
                    .radius(5.0)
                    .hover(p.bg)
                    .cursor(Cursor::Pointer)
                    .on_press_tx(move |s: &mut State, tx: &mut Tx| {
                        tx.copy(reply_body.clone());
                        s.mark_copied(CopyTarget::Reply(rid));
                    })
                    .child(text(copy_label).font(style::META).color(p.text_3)),
            );
        }
        meta = meta.child(text(ago(r.created_at, s.now)).font(style::META).color(p.text_3));
        box_el = box_el.child(
            col()
                .w_full()
                .gap(3.0)
                .px(10.0)
                .py(8.0)
                .radius(8.0)
                .fill(p.hover)
                .child(meta)
                .child(text(r.body.clone()).font(style::META).color(p.text).wrap().selectable(true)),
        );
    }

    if replying {
        let input = text_input(&s.editors.reply_draft, style::META)
            .key(format!("reply-input-{uid}"))
            .label("Write a reply")
            .single_line()
            .grow(1.0)
            .min_w(0.0)
            .color(p.text)
            .caret(p.text, p.selection)
            .placeholder("Reply or decide for the agent…", p.text_3)
            .on_edit(|s: &mut State| &mut s.editors.reply_draft)
            .on_submit(move |s: &mut State, _tx: &mut Tx| s.submit_reply(uid))
            .on_input_key(|s: &mut State, e: &KeyEvent, _tx: &mut Tx| {
                if matches!(e.key, Key::Escape) {
                    s.stash_reply_draft();
                    return true;
                }
                false
            });
        box_el = box_el.child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(row().grow(1.0).min_w(0.0).h(30.0).px(10.0).center_y().radius(8.0).fill(p.bg).border(1.0, p.hairline).child(input))
                .child(
                    Button::new("Send")
                        .variant(ButtonVariant::Submit)
                        .disabled(s.editors.reply_draft.text.trim().is_empty())
                        .on_press(move |s: &mut State| s.submit_reply(uid))
                        .build(k),
                )
                .child(Button::new("Cancel").variant(ButtonVariant::Ghost).on_press(|s: &mut State| s.discard_reply()).build(k)),
        );
    }

    Some(box_el)
}

pub fn media_view(s: &State, p: &Palette, u: &FeedUpdate, width: f32) -> Option<El> {
    let slides = crate::media_slides(u);
    if slides.is_empty() {
        return None;
    }
    let uid = u.id;
    let total = slides.len();
    let idx = s.card_slide_index(uid, total);
    let slide = &slides[idx];
    if total == 1 {
        return render_slide(s, p, slide, width, None).map(|(el, _)| el);
    }
    let frame_h = (width * CAROUSEL_RATIO).min(SHOT_MAX_H);
    let (slide_el, _) = render_slide(s, p, slide, width, Some(frame_h))?;

    let arrow_btn = |key: String, glyph: &'static Icon, label: &'static str, delta: isize| {
        el().key(key)
            .role("button")
            .label(label)
            .focusable(true)
            .size(30.0, 30.0)
            .radius(15.0)
            .fill(oklch(0.12, 0.0, 0.0).alpha(0.72))
            .hover(oklch(0.12, 0.0, 0.0).alpha(0.90))
            .border(1.0, oklch(1.0, 0.0, 0.0).alpha(0.20))
            .center()
            .cursor(Cursor::Pointer)
            .press_scale(0.93)
            .on_press(move |s: &mut State| s.step_card_slide(uid, delta, total))
            .child(icon(glyph, 14.0).color(oklch(0.98, 0.0, 0.0)))
    };

    let counter = el()
        .key(format!("car-count-{uid}"))
        .pin(None, Some(10.0), Some(10.0), None)
        .px(8.0)
        .py(3.0)
        .radius(99.0)
        .fill(oklch(0.10, 0.0, 0.0).alpha(0.72))
        .border(1.0, oklch(1.0, 0.0, 0.0).alpha(0.18))
        .child(text(format!("{} / {total}", idx + 1)).font(style::META).color(oklch(0.96, 0.0, 0.0)));

    let frame = slide_el
        .child(counter)
        .child(col().pin(Some(10.0), Some(0.0), None, Some(0.0)).justify_center().child(arrow_btn(
            format!("car-prev-{uid}"),
            &CHEVRON_LEFT,
            "Previous slide",
            -1,
        )))
        .child(col().pin(None, Some(0.0), Some(10.0), Some(0.0)).justify_center().child(arrow_btn(
            format!("car-next-{uid}"),
            &CHEVRON_RIGHT,
            "Next slide",
            1,
        )));

    let mut dots = row().key(format!("car-dots-{uid}")).w_full().center().pt(2.0);
    for i in 0..total {
        let active = i == idx;
        dots = dots.child(
            el().key(format!("car-dot-{uid}-{i}"))
                .role("button")
                .label(format!("Show slide {}", i + 1))
                .focusable(true)
                .h(24.0)
                .min_w(24.0)
                .px(4.0)
                .center()
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State| s.set_card_slide(uid, i))
                .child(
                    el().w(if active { 14.0 } else { 5.0 })
                        .h(5.0)
                        .radius(2.5)
                        .fill(if active { p.text_2 } else { p.hairline })
                        .hover(p.text_3),
                ),
        );
    }

    Some(col().key(format!("car-{uid}")).w_full().child(frame).child(dots))
}

const CAROUSEL_RATIO: f32 = 10.0 / 16.0;

static CHEVRON_LEFT: Icon = Icon {
    name: "car-prev",
    view: 16.0,
    body: r#"<path d="M10 3.5L5.5 8L10 12.5" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

static CHEVRON_RIGHT: Icon = Icon {
    name: "car-next",
    view: 16.0,
    body: r#"<path d="M6 3.5L10.5 8L6 12.5" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

fn render_slide(s: &State, p: &Palette, slide: &crate::MediaSlide, width: f32, frame: Option<f32>) -> Option<(El, f32)> {
    let mid = slide.id;
    if let Some(player) = s.lightbox.videos.get(&mid) {
        let (vw, vh) = player.natural_size().unwrap_or((16, 9));
        let ratio = vw.max(1) as f32 / vh.max(1) as f32;
        let natural_h = frame.unwrap_or_else(|| (width / ratio).clamp(180.0, SHOT_MAX_H));
        let playing = player.is_playing();
        let node = el()
            .key(format!("vid-{mid}"))
            .w_full()
            .aspect_ratio(width / natural_h)
            .max_h(natural_h)
            .radius(10.0)
            .border(1.0, p.hairline)
            .fill(p.bg.alpha(0.5))
            .video(player, SurfaceFit::Fit)
            .child(
                row()
                    .pin(Some(10.0), Some(10.0), None, None)
                    .gap(6.0)
                    .child(
                        crate::widgets::bar_button(&format!("vid-toggle-{mid}"), if playing { "Pause" } else { "Play" }, p)
                            .fill(p.card.alpha(0.92))
                            .border(1.0, p.hairline)
                            .on_press(move |s: &mut State| s.toggle_video(mid)),
                    )
                    .child(
                        crate::widgets::bar_button(&format!("vid-expand-{mid}"), "Expand", p)
                            .fill(p.card.alpha(0.92))
                            .border(1.0, p.hairline)
                            .on_press_tx(move |s: &mut State, tx: &mut Tx| s.open_lightbox(mid, tx)),
                    ),
            );
        return Some((node, natural_h));
    }

    let path = slide.path.clone();
    let drag_path = path.clone();
    let button = el()
        .key(format!("shot-{mid}"))
        .role("button")
        .label("Expand screenshot")
        .focusable(true)
        .w_full()
        .radius(10.0)
        .border(1.0, p.hairline)
        .cursor(Cursor::Pointer)
        .press_scale(0.99)
        .on_press_tx(move |s: &mut State, tx: &mut Tx| s.open_lightbox(mid, tx));
    let button = button.drag_out(move |_: &State| Some(DragItem::new().file(&drag_path)));

    if let Some(img) = s.lightbox.shots.get(&mid) {
        if let Some([w, h]) = img.size() {
            let ratio = w.max(1) as f32 / h.max(1) as f32;
            let box_h = frame.unwrap_or_else(|| (width / ratio).min(SHOT_MAX_H));
            return Some((
                button.aspect_ratio(width / box_h).max_h(box_h).fill(p.bg.alpha(0.5)).pixels_fit(img.pixels(), SurfaceFit::Fit),
                box_h,
            ));
        } else if let Some(err) = img.error() {
            let box_h = frame.unwrap_or_else(|| {
                if let (Some(w), Some(h)) = (slide.width, slide.height)
                    && w > 0
                    && h > 0
                {
                    (width / (w as f32 / h as f32)).clamp(96.0, SHOT_MAX_H)
                } else {
                    112.0
                }
            });
            let card = el()
                .key(format!("shot-err-{mid}"))
                .w_full()
                .h(box_h)
                .radius(10.0)
                .border(1.0, p.hairline)
                .fill(p.hover)
                .center()
                .px(16.0)
                .child(
                    col()
                        .gap(8.0)
                        .items_center()
                        .child(
                            text(format!("Couldn’t load image: {err}")).font(style::META).color(p.text_3).align(rune::Align::Center).wrap(),
                        )
                        .child(
                            crate::widgets::bar_button(&format!("shot-reveal-{mid}"), "Show in Finder", p)
                                .border(1.0, p.hairline)
                                .on_press(move |_: &mut State| crate::widgets::reveal_path(&path)),
                        ),
                );
            return Some((card, box_h));
        }
    }
    if slide.is_image()
        && let (Some(w), Some(h)) = (slide.width, slide.height)
        && w > 0
        && h > 0
    {
        let ratio = w as f32 / h as f32;
        let box_h = frame.unwrap_or_else(|| (width / ratio).min(SHOT_MAX_H));
        Some((button.h(box_h).fill(p.hover).center().child(text("Loading…").font(style::META).color(p.text_3)), box_h))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use feeder_core::{Pattern, Project};

    #[test]
    fn handoff_carries_the_brief_absolute_time_and_commit_evidence() {
        let now = 1_796_700_000_000;
        let summary = ProjectSummary {
            project: Project {
                id: 1,
                slug: "feeder".into(),
                name: "Feeder".into(),
                path: Some(std::path::PathBuf::from("/tmp/feeder")),
                orb: Orb { seed: 1, hues: [20.0, 40.0, 60.0], chroma: 0.1, angle: 0.2, pattern: Pattern::Pearl },
                created_at: now,
                archived: false,
                seen_at: None,
                pinned: false,
                brief: Some("Keep the Mac app dependable.".into()),
            },
            updates: 1,
            last_update_id: Some(9),
            last_at: Some(now),
            last_agent: Some("Codex".into()),
            last_via: None,
            last_body: Some("Done.".into()),
            pending: None,
            needs_you: false,
            unread_replies: 0,
            open_todos: 0,
            active_pulse: None,
        };
        let update = FeedUpdate {
            id: 9,
            project_id: 1,
            agent: "Codex".into(),
            body: "Done: fixed the handoff.".into(),
            screenshot: None,
            media_w: None,
            media_h: None,
            media: Vec::new(),
            branch: Some("main".into()),
            created_at: now,
            diff_stat: Some("+3/-1".into()),
            commit_sha: Some("abc1234".into()),
            attention_dismissed_at: None,
            via: None,
        };
        let text = handoff_markdown(&summary, &[update], now);
        assert!(text.contains("Project folder: `/tmp/feeder`"), "{text}");
        assert!(text.contains("## Project brief\n\nKeep the Mac app dependable."), "{text}");
        assert!(text.contains("Copied Today"), "{text}");
        assert!(text.contains("## Codex · Today"), "{text}");
        assert!(text.contains("commit `abc1234` · +3/-1"), "{text}");
        assert!(text.contains("Done: fixed the handoff."), "{text}");
        assert!(!text.contains("ago"), "handoff uses absolute times, not relative ones: {text}");
    }
}
