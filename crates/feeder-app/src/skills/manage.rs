use feeder_core::ago;
use feeder_core::skills::{BlockKind, DisabledSkill, InstallKind, Moved, SkillBlock, SkillInstall, agents_reached, and_list};
use rune::{Cursor, El, Icon, col, el, row, text};
use rune_kit::{Badge, BadgeVariant, Button, ButtonVariant, Checkbox, ControlSize, Kit, Menu, MenuItem, Placement};

use super::{INDEX_MAX_W, ManageTarget, ReviewAction, SkillReview, SkillShelf};
use crate::State;
use crate::style::{self, Palette, home_relative};
use crate::watch::SkillOp;

pub(super) static DISABLED_ICON: Icon = Icon {
    name: "skills-disabled",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="5.5" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="M4.1 11.9l7.8-7.8" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

const TOOL_COLUMN_W: f32 = 132.0;
const CURATOR_PROMPT: &str = "Look over my skills and suggest which ones to disable: duplicates, old or scattered copies, and skills my agents never load. Ask me if you're unsure about a package.";
const FEEDER_REACH: &str = "Available through Feeder MCP";

impl State {
    pub fn skills_review_skill(&mut self, name: &str, action: ReviewAction) {
        self.skills.review_skill(name, action);
    }

    pub fn skills_review_package(&mut self, id: &str, action: ReviewAction) {
        self.skills.review_package(id, action);
    }

    pub fn skills_cancel_review(&mut self) {
        self.skills.review = None;
    }

    pub fn skills_apply_review(&mut self, review: &SkillReview) {
        let Some(watcher) = &self.watcher else { return };
        let names = review.names.clone();
        let op = match (review.action, &review.repo) {
            (ReviewAction::Disable, _) => SkillOp::Disable(names),
            (ReviewAction::Delete, Some(repo)) => SkillOp::DeletePackage { repo: repo.clone(), names },
            (ReviewAction::Delete, None) => SkillOp::Delete(names),
        };
        watcher.skills(op);
        let leaving_package = review.package.is_some() && matches!(self.skills.shelf, SkillShelf::Source(_));
        let next = if leaving_package { SkillShelf::All } else { self.skills.shelf.clone() };
        self.skills.set_shelf(next);
    }

    pub fn skills_ask_curator(&mut self) {
        self.ask_curator(CURATOR_PROMPT.to_string());
    }

    pub fn skills_apply_suggestion(&mut self) {
        let Some(id) = self.skills.suggestion.as_ref().map(|suggestion| suggestion.id) else { return };
        let names = self.skills.suggested_names();
        self.skills.suggestion = None;
        if let Some(watcher) = &self.watcher {
            watcher.skills(SkillOp::ApplySuggestion { id, names });
        }
    }

    pub fn skills_dismiss_suggestion(&mut self) {
        let Some(id) = self.skills.suggestion.take().map(|suggestion| suggestion.id) else { return };
        if let Some(watcher) = &self.watcher {
            watcher.skills(SkillOp::DismissSuggestion(id));
        }
    }

    pub fn skills_restore(&mut self, name: &str) {
        if let Some(watcher) = &self.watcher {
            watcher.skills(SkillOp::Restore(name.to_string()));
        }
    }

    pub fn skills_confirm_delete(&mut self, name: Option<&str>) {
        self.skills.confirm_delete = name.map(str::to_string);
    }

    pub fn skills_delete_disabled(&mut self, name: &str) {
        self.skills.confirm_delete = None;
        if let Some(watcher) = &self.watcher {
            watcher.skills(SkillOp::Delete(vec![name.to_string()]));
        }
    }

    pub fn skills_allow(&mut self, kind: BlockKind, value: &str) {
        self.skills.blocks.retain(|block| !(block.kind == kind && block.value == value));
        if let Some(watcher) = &self.watcher {
            watcher.skills(SkillOp::Allow(kind, value.to_string()));
        }
    }
}

pub(super) fn skill_manage_button(s: &State, name: &str, p: &Palette, k: &Kit, layer: &mut Vec<El>) -> El {
    let target = ManageTarget::Skill(name.to_string());
    let trigger = more_button("skill-detail-more".into(), format!("Actions for {name}"), target.clone(), p, k);
    if s.skills.manage_menu.as_ref() != Some(&target) {
        return trigger;
    }
    let (disable_name, delete_name) = (name.to_string(), name.to_string());
    Menu::new("skill-manage-menu")
        .trigger(trigger)
        .open(true)
        .placement(Placement::BottomEnd)
        .min_width(180.0)
        .item(MenuItem::new("Disable").on_select(move |s: &mut State| {
            s.skills.manage_menu = None;
            s.skills_review_skill(&disable_name, ReviewAction::Disable);
        }))
        .item(MenuItem::new("Delete").danger(true).on_select(move |s: &mut State| {
            s.skills.manage_menu = None;
            s.skills_review_skill(&delete_name, ReviewAction::Delete);
        }))
        .on_close(|s: &mut State| s.skills.manage_menu = None)
        .build(k, layer)
}

pub(super) fn package_manage_button(s: &State, source_id: &str, p: &Palette, k: &Kit, layer: &mut Vec<El>) -> El {
    let target = ManageTarget::Package(source_id.to_string());
    let trigger = more_button(format!("skills-package-more-{source_id}"), "Package actions".into(), target.clone(), p, k);
    if s.skills.manage_menu.as_ref() != Some(&target) {
        return trigger;
    }
    let (disable_id, delete_id) = (source_id.to_string(), source_id.to_string());
    Menu::new("skills-package-menu")
        .trigger(trigger)
        .open(true)
        .placement(Placement::BottomEnd)
        .min_width(200.0)
        .item(MenuItem::new("Disable Package").on_select(move |s: &mut State| {
            s.skills.manage_menu = None;
            s.skills_review_package(&disable_id, ReviewAction::Disable);
        }))
        .item(MenuItem::new("Delete Package").danger(true).on_select(move |s: &mut State| {
            s.skills.manage_menu = None;
            s.skills_review_package(&delete_id, ReviewAction::Delete);
        }))
        .on_close(|s: &mut State| s.skills.manage_menu = None)
        .build(k, layer)
}

fn action_word(action: ReviewAction) -> &'static str {
    match action {
        ReviewAction::Disable => "Disable",
        ReviewAction::Delete => "Delete",
    }
}

fn more_button(key: String, label: String, target: ManageTarget, p: &Palette, k: &Kit) -> El {
    el().key(key)
        .size(28.0, 28.0)
        .center()
        .radius(7.0)
        .role("button")
        .label(label)
        .focusable(true)
        .focus_ring(2.0, 0.0, k.c.border_focus)
        .cursor(Cursor::Pointer)
        .hover(p.hover)
        .press_scale(0.92)
        .on_press(move |s: &mut State| {
            s.skills.manage_menu = if s.skills.manage_menu.as_ref() == Some(&target) { None } else { Some(target.clone()) };
        })
        .child(row().gap(2.0).center_y().children((0..3).map(|_| crate::feed::action_dot(p))).a11y_hidden())
}

pub(super) fn curator_button(k: &Kit) -> El {
    Button::new("Review with Curator")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Small)
        .on_press(|s: &mut State| s.skills_ask_curator())
        .build(k)
        .key("skills-ask-curator")
}

pub(super) fn suggestion_card(s: &State, p: &Palette, k: &Kit) -> Option<El> {
    let sk = &s.skills;
    let suggestion = sk.suggestion.as_ref()?;
    let present: Vec<_> = suggestion.skills.iter().filter(|skill| sk.skill(&skill.name).is_some()).collect();
    if present.is_empty() {
        return None;
    }
    let mut list = card(p, true);
    for (index, skill) in present.iter().enumerate() {
        if index > 0 {
            list = list.child(divider(p));
        }
        let checked = !sk.suggestion_skipped.contains(&skill.name);
        let name = skill.name.clone();
        let installs = sk.installs_for(&skill.name);
        let mut places = vec!["Feeder"];
        places.extend(installs.iter().map(|install| install.tool));
        places.dedup();
        let body = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(text(skill.name.clone()).font(style::NAME).color(p.text).truncate())
            .child(text(skill.reason.clone()).font(style::META).color(p.text_2).wrap())
            .child(text(format!("In {}", and_list(&places))).font(style::META).color(p.text_3).wrap());
        list = list.child(
            row()
                .key(format!("skills-suggested-{}", skill.name))
                .w_full()
                .px(14.0)
                .py(10.0)
                .gap(12.0)
                .child(
                    Checkbox::new(checked)
                        .label(format!("Disable {}", skill.name))
                        .hide_label()
                        .on_toggle(move |s: &mut State| s.skills.toggle_suggested(&name))
                        .build(k),
                )
                .child(body),
        );
    }
    let selected = sk.suggested_names().len();
    let label = format!("Disable {selected} {}", plural(selected, "Skill", "Skills"));
    let mut section = col().key("skills-suggestion").w_full().gap(12.0).child(
        text(format!("Curator suggests disabling {} {}", present.len(), plural(present.len(), "skill", "skills")))
            .font(style::SECTION_TITLE)
            .color(p.text),
    );
    if !suggestion.summary.is_empty() {
        section = section.child(text(suggestion.summary.clone()).font(style::BODY).color(p.text_2).wrap());
    }
    Some(
        section
            .child(list)
            .child(
                text("Untick any you want to keep. Feeder saves the files, so you can restore them from Removed.")
                    .font(style::META)
                    .color(p.text_3)
                    .wrap(),
            )
            .child(
                row()
                    .gap(8.0)
                    .center_y()
                    .child(
                        Button::new(label)
                            .variant(ButtonVariant::Danger)
                            .control_size(ControlSize::Small)
                            .disabled(selected == 0)
                            .on_press(|s: &mut State| s.skills_apply_suggestion())
                            .build(k)
                            .key("skills-suggestion-apply"),
                    )
                    .child(
                        Button::new("Dismiss")
                            .variant(ButtonVariant::Outline)
                            .control_size(ControlSize::Small)
                            .on_press(|s: &mut State| s.skills_dismiss_suggestion())
                            .build(k)
                            .key("skills-suggestion-dismiss"),
                    ),
            ),
    )
}

pub(super) fn installed_section(s: &State, name: &str, p: &Palette, k: &Kit) -> El {
    let sk = &s.skills;
    let installs = sk.installs_for(name);
    let review = sk.review.as_ref().filter(|_| sk.reviewing_skill(name));
    let shared = sk.skill(name).is_some_and(feeder_core::skills::Skill::is_shared);
    let reach = if shared { FEEDER_REACH } else { "Installed only" };
    let mut section = col().key("skill-installed").w_full().mt(if review.is_some() { 28.0 } else { 16.0 }).gap(12.0);
    match review {
        Some(review) => {
            let mut list = card(p, true).child(install_row(
                "Feeder",
                reach.to_string(),
                None,
                Some(match review.action {
                    ReviewAction::Disable => "Feeder stops serving it and keeps a saved copy.",
                    ReviewAction::Delete => "Removed from Feeder.",
                }),
                p,
            ));
            for install in installs {
                list = list.child(divider(p)).child(install_row(
                    install.tool,
                    home_relative(&install.path),
                    install_note(install),
                    Some(match review.action {
                        ReviewAction::Disable => install.effect(installs),
                        ReviewAction::Delete => install.delete_effect(installs),
                    }),
                    p,
                ));
            }
            let tools = agents_reached(installs);
            let verb = action_word(review.action);
            section = section
                .child(text(format!("{verb} {name}?")).font(style::SECTION_TITLE).color(p.text))
                .child(text(review_summary(review, &tools, 1)).font(style::BODY).color(p.text_2).wrap())
                .child(list)
                .child(review_actions(review, format!("{verb} Skill"), k));
        }
        None => {
            let name = name.to_string();
            let share = Button::new(if shared { "Stop Sharing" } else { "Share with Agents" })
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut State| {
                    if let Some(watcher) = &s.watcher {
                        watcher.skills(SkillOp::SetShared { name: name.clone(), shared: !shared });
                    }
                })
                .build(k)
                .key("skills-toggle-sharing");
            let mut tools = row().key("skill-installed-tools").gap(4.0).center_y().role("list").label("Installed in");
            let mut seen: Vec<&str> = Vec::new();
            for install in installs {
                if seen.contains(&install.tool) {
                    continue;
                }
                seen.push(install.tool);
                let path = install.path.clone();
                let reader = if install.read_by.is_empty() {
                    install.tool.to_string()
                } else {
                    format!("{} ({})", install.tool, and_list(&install.read_by))
                };
                let where_ = format!("{reader} · {}", home_relative(&install.path));
                tools = tools.child(
                    el().key(format!("skill-installed-{}", install.tool))
                        .role("button")
                        .focusable(true)
                        .size(28.0, 28.0)
                        .radius(7.0)
                        .center()
                        .hover(p.hover)
                        .cursor(Cursor::Pointer)
                        .on_press(move |_: &mut State| crate::widgets::reveal_path(&path))
                        .child(crate::agents::glyph(install.tool, p, 16.0, s.agent_icon(install.tool)).a11y_hidden())
                        .label(where_.clone())
                        .help(where_),
                );
            }
            let lead = if installs.is_empty() { "Only through Feeder" } else { "Installed in" };
            section = section.child(
                row()
                    .w_full()
                    .center_y()
                    .gap(8.0)
                    .child(text(lead).font(style::META).color(p.text_3))
                    .child(tools)
                    .child(rune::spacer())
                    .child(share),
            );
        }
    }
    section
}

pub(super) fn package_review(s: &State, review: &SkillReview, p: &Palette, k: &Kit) -> El {
    let sk = &s.skills;
    let installs: Vec<&SkillInstall> = review.names.iter().flat_map(|name| sk.installs_for(name)).collect();
    let count = review.names.len();
    let package = review.package.clone().unwrap_or_default();
    let mut list = card(p, true).child(install_row(
        "Feeder",
        format!("{count} {}", plural(count, "skill", "skills")),
        Some(FEEDER_REACH.to_string()),
        Some(match review.action {
            ReviewAction::Disable => "Feeder stops serving them and keeps saved copies.",
            ReviewAction::Delete => "Removed from Feeder.",
        }),
        p,
    ));
    let owned: Vec<SkillInstall> = installs.iter().map(|install| (*install).clone()).collect();
    let mut tools: Vec<&'static str> = Vec::new();
    for install in &installs {
        if !tools.contains(&install.tool) {
            tools.push(install.tool);
        }
    }
    for tool in tools {
        let of_tool: Vec<&&SkillInstall> = installs.iter().filter(|install| install.tool == tool).collect();
        let links = of_tool.iter().filter(|install| install.is_link()).count();
        let folders = of_tool.len() - links;
        let mut counts = Vec::new();
        if folders > 0 {
            counts.push(format!("{folders} {}", plural(folders, "folder", "folders")));
        }
        if links > 0 {
            counts.push(format!("{links} {}", plural(links, "link", "links")));
        }
        let targets_stay = of_tool.iter().any(|install| install.is_link() && !install.points_into(&owned));
        let folders_effect = match review.action {
            ReviewAction::Disable => "Folders move to Feeder's saved copies.",
            ReviewAction::Delete => "Folders are deleted.",
        };
        let effect = match (folders, links, targets_stay) {
            (_, 0, _) => folders_effect.to_string(),
            (0, _, true) => "Links are removed. The folders they point to stay.".to_string(),
            (0, _, false) => "Links are removed.".to_string(),
            _ => format!("{folders_effect} Links are removed."),
        };
        let note = of_tool.first().and_then(|install| install.also_read_by());
        list = list.child(divider(p)).child(install_row(tool, counts.join(", "), note, Some(&effect), p));
    }
    let tools = agents_reached(installs.iter().copied());
    let verb = action_word(review.action);
    let label = format!("{verb} {count} {}", plural(count, "Skill", "Skills"));
    col()
        .key("skills-package-review")
        .w_full()
        .gap(12.0)
        .child(text(format!("{verb} everything in {package}?")).font(style::SECTION_TITLE).color(p.text))
        .child(text(review_summary(review, &tools, count)).font(style::BODY).color(p.text_2).wrap())
        .child(list)
        .child(text(review.names.join(", ")).font(style::META).color(p.text_3).wrap())
        .child(review_actions(review, label, k))
}

fn review_summary(review: &SkillReview, tools: &[&str], count: usize) -> String {
    let what = if count == 1 { "this skill" } else { "these skills" };
    let them = if count == 1 { "it" } else { "them" };
    let who = if tools.is_empty() {
        "Agents connected to Feeder".to_string()
    } else {
        format!("Agents connected to Feeder and new sessions in {}", and_list(tools))
    };
    match (review.action, &review.repo) {
        (ReviewAction::Disable, _) => format!("{who} won't get {what}. Feeder keeps the files, so you can restore {them} from Removed."),
        (ReviewAction::Delete, Some(repo)) => format!(
            "{who} won't get {what}. They're deleted from every place below, and Feeder won't import anything from {repo} again. This can't be undone."
        ),
        (ReviewAction::Delete, None) => format!(
            "{who} won't get {what}. {} deleted from every place below, and Feeder won't import {them} again. This can't be undone.",
            if count == 1 { "It's" } else { "They're" }
        ),
    }
}

fn review_actions(review: &SkillReview, label: String, k: &Kit) -> El {
    let review = review.clone();
    row()
        .gap(8.0)
        .center_y()
        .child(
            Button::new(label)
                .variant(ButtonVariant::Danger)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut State| s.skills_apply_review(&review))
                .build(k)
                .key("skills-review-confirm"),
        )
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut State| s.skills_cancel_review())
                .build(k)
                .key("skills-review-cancel"),
        )
}

fn install_note(install: &SkillInstall) -> Option<String> {
    let link = match &install.kind {
        InstallKind::Link(target) => Some(format!("Link to {}", home_relative(target))),
        InstallKind::Folder => None,
    };
    let parts: Vec<String> = link.into_iter().chain(install.also_read_by()).collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn card(p: &Palette, reviewing: bool) -> El {
    let border = if reviewing { p.amber.alpha(0.55) } else { p.hairline };
    col().w_full().radius(12.0).fill(p.card).border(1.0, border)
}

fn divider(p: &Palette) -> El {
    el().w_full().h(1.0).fill(p.hairline)
}

fn install_row(tool: &str, detail: String, note: Option<String>, effect: Option<&str>, p: &Palette) -> El {
    let mut body = col().grow(1.0).min_w(0.0).gap(2.0).child(text(detail).font(style::PATH).color(p.text_2).truncate());
    if let Some(note) = note {
        body = body.child(text(note).font(style::META).color(p.text_3).wrap());
    }
    if let Some(effect) = effect {
        body = body.child(text(effect.to_string()).font(style::META).color(p.text).wrap());
    }
    row()
        .w_full()
        .px(14.0)
        .py(10.0)
        .gap(12.0)
        .child(col().w(TOOL_COLUMN_W).child(text(tool.to_string()).font(style::CONTROL).color(p.text)))
        .child(body)
}

pub(super) fn removed_view(s: &State, p: &Palette, k: &Kit) -> El {
    let sk = &s.skills;
    let mut page =
        col().key("skills-removed").w_full().max_w(INDEX_MAX_W).gap(20.0).child(text("Removed").font(style::DISPLAY).color(p.text));
    if sk.disabled.is_empty() && sk.blocks.is_empty() {
        return page.child(
            text("Skills you disable or delete land here. Disabled ones can be restored where they were.")
                .font(style::BODY)
                .color(p.text_2)
                .wrap(),
        );
    }
    if !sk.disabled.is_empty() {
        let mut list = col().w_full().radius(12.0).fill(p.card).border(1.0, p.hairline);
        for (index, skill) in sk.disabled.iter().enumerate() {
            if index > 0 {
                list = list.child(divider(p));
            }
            list = list.child(disabled_row(s, skill, p, k));
        }
        page = page.child(col().w_full().gap(12.0).child(text("Disabled").font(style::SECTION_TITLE).color(p.text)).child(list));
    }
    if !sk.blocks.is_empty() {
        let mut list = col().w_full().radius(12.0).fill(p.card).border(1.0, p.hairline);
        for (index, block) in sk.blocks.iter().enumerate() {
            if index > 0 {
                list = list.child(divider(p));
            }
            list = list.child(blocked_row(s, block, p, k));
        }
        page = page.child(col().w_full().gap(12.0).child(text("Deleted").font(style::SECTION_TITLE).color(p.text)).child(list));
    }
    page
}

fn blocked_row(s: &State, block: &SkillBlock, p: &Palette, k: &Kit) -> El {
    let what = match block.kind {
        BlockKind::Skill => "Skill, kept out of imports",
        BlockKind::Package => "Package, every skill from it kept out of imports",
    };
    let kind = block.kind;
    let value = block.value.clone();
    row()
        .key(format!("skills-blocked-{}-{}", kind_key(block.kind), block.value))
        .w_full()
        .px(16.0)
        .py(12.0)
        .gap(16.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(text(block.value.clone()).font(style::NAME).color(p.text).truncate())
                .child(text(format!("{what} · deleted {}", ago(block.created_at, s.now))).font(style::META).color(p.text_3)),
        )
        .child(
            Button::new("Allow Again")
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut State| s.skills_allow(kind, &value))
                .build(k)
                .key(format!("skills-allow-{}", block.value)),
        )
}

fn disabled_row(s: &State, skill: &DisabledSkill, p: &Palette, k: &Kit) -> El {
    let name = skill.name.clone();
    let confirming = s.skills.confirm_delete.as_deref() == Some(skill.name.as_str());
    let mut places: Vec<&str> = Vec::new();
    if skill.was_in_hub() {
        places.push("Feeder");
    }
    places.extend(skill.tools());
    let mut meta = format!("Was in {} · disabled {}", and_list(&places), ago(skill.disabled_at, s.now));
    if let Some(repo) = &skill.source_repo {
        meta = format!("{repo} · {meta}");
    }
    let mut info = col().grow(1.0).min_w(0.0).gap(3.0).child(text(skill.name.clone()).font(style::NAME).color(p.text).truncate());
    if !skill.description.is_empty() {
        info = info.child(text(skill.description.clone()).font(style::META).color(p.text_2).wrap().max_lines(2));
    }
    info = info.child(text(meta).font(style::META).color(p.text_3).wrap());
    let actions = if confirming {
        let delete_name = name.clone();
        row()
            .gap(8.0)
            .center_y()
            .child(
                Button::new("Delete for Good")
                    .variant(ButtonVariant::Danger)
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut State| s.skills_delete_disabled(&delete_name))
                    .build(k)
                    .key(format!("skills-disabled-delete-confirm-{name}")),
            )
            .child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Outline)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut State| s.skills_confirm_delete(None))
                    .build(k)
                    .key(format!("skills-disabled-delete-cancel-{name}")),
            )
    } else {
        let restore_name = name.clone();
        let delete_name = name.clone();
        let mut buttons = row().gap(8.0).center_y();
        if has_links_only(skill) {
            buttons = buttons.child(Badge::new("Links only").variant(BadgeVariant::Subtle).build(k));
        }
        buttons
            .child(
                Button::new("Restore")
                    .variant(ButtonVariant::Outline)
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut State| s.skills_restore(&restore_name))
                    .build(k)
                    .key(format!("skills-disabled-restore-{name}")),
            )
            .child(
                Button::new("Delete")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut State| s.skills_confirm_delete(Some(&delete_name)))
                    .build(k)
                    .key(format!("skills-disabled-delete-{name}")),
            )
    };
    row().key(format!("skills-disabled-row-{}", skill.name)).w_full().px(16.0).py(12.0).gap(16.0).center_y().child(info).child(actions)
}

fn kind_key(kind: BlockKind) -> &'static str {
    match kind {
        BlockKind::Skill => "skill",
        BlockKind::Package => "package",
    }
}

fn has_links_only(skill: &DisabledSkill) -> bool {
    !skill.moved.is_empty() && skill.moved.iter().all(|item| matches!(item, Moved::Link { .. }))
}

fn plural<'a>(count: usize, one: &'a str, many: &'a str) -> &'a str {
    if count == 1 { one } else { many }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn install(tool: &'static str, read_by: Vec<&'static str>, link: bool) -> SkillInstall {
        let kind = if link { InstallKind::Link(PathBuf::from("/u/.agents/skills/x")) } else { InstallKind::Folder };
        SkillInstall { tool, read_by, path: PathBuf::from("/u/x"), kind }
    }

    #[test]
    fn reach_names_each_agent_once_and_skips_the_shared_folder_label() {
        let installs = [install("Shared agents", vec!["Codex", "OpenCode"], false), install("Claude Code", vec!["OpenCode"], true)];
        assert_eq!(agents_reached(&installs), ["Codex", "OpenCode", "Claude Code"]);
    }

    #[test]
    fn review_summary_says_who_loses_the_skill_and_whether_it_comes_back() {
        let review = |action, repo: Option<&str>| SkillReview { action, names: vec![], package: None, repo: repo.map(str::to_string) };
        assert_eq!(
            review_summary(&review(ReviewAction::Disable, None), &["Claude Code", "Codex"], 1),
            "Agents connected to Feeder and new sessions in Claude Code and Codex won't get this skill. Feeder keeps the files, so you can restore it from Removed."
        );
        assert!(
            review_summary(&review(ReviewAction::Disable, None), &[], 3).starts_with("Agents connected to Feeder won't get these skills.")
        );
        let delete = review_summary(&review(ReviewAction::Delete, None), &[], 1);
        assert!(delete.contains("It's deleted from every place below") && delete.ends_with("This can't be undone."), "{delete}");
        let package = review_summary(&review(ReviewAction::Delete, Some("anthropics/skills")), &[], 2);
        assert!(package.contains("won't import anything from anthropics/skills again"), "{package}");
    }
}
