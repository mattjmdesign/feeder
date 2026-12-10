use feeder_core::ago;
use feeder_core::skills::{SkillEvent, SkillEventKind, SkillUse, ToolActivity, client_name};
use rune::{Color, Cursor, El, Icon, col, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit};

use super::INDEX_MAX_W;
use crate::State;
use crate::agents;
use crate::style::{self, Palette};
use crate::widgets::PillTone;

pub(super) static ACTIVITY_ICON: Icon = Icon {
    name: "skills-activity",
    view: 16.0,
    body: r#"<path d="M1.75 8.25h2.5l1.75-4.5 3.5 8.5 1.75-4h3" stroke="currentColor" stroke-width="1.3" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

const RECENT_SHOWN: usize = 60;
const TOP_SKILLS_SHOWN: usize = 6;
const HIDDEN_NAMES_SHOWN: usize = 3;
const COUNT_COLUMN_W: f32 = 64.0;
const WHEN_COLUMN_W: f32 = 84.0;
const TIME_COLUMN_W: f32 = 64.0;
const ROW_MARK: f32 = 18.0;
const SMALL_MARK: f32 = 14.0;

pub(super) fn activity_view(s: &State, p: &Palette, k: &Kit) -> El {
    let sk = &s.skills;
    let mut top = row().w_full().gap(12.0).center_y().child(text("Activity").font(style::DISPLAY).color(p.text));
    if !sk.activity.is_empty() {
        top = top.child(rune::spacer()).child(clear_log_control(sk.confirm_clear, k));
    }
    let page = col().key("skills-activity").w_full().max_w(INDEX_MAX_W).gap(32.0).child(top);
    if sk.activity.is_empty() {
        return page.child(
            text("When a connected tool searches for a skill or loads one through Feeder, it shows up here.")
                .font(style::BODY)
                .color(p.text_2)
                .wrap(),
        );
    }
    let mut page = page.child(figures(s, p)).child(tools_section(s, p, k));
    if !sk.activity_summary.skills.is_empty() {
        page = page.child(skills_section(s, p));
    }
    page.child(recent_section(s, p)).child(
        text("Last used counts searches and skill loads through Feeder, not just a connection. Feeder only sees calls that go through its MCP server.")
            .font(style::META)
            .color(p.text_3)
            .wrap(),
    )
}

fn clear_log_control(confirming: bool, k: &Kit) -> El {
    if !confirming {
        return Button::new("Clear Log")
            .variant(ButtonVariant::Outline)
            .control_size(ControlSize::Small)
            .on_press(|s: &mut State| s.skills.confirm_clear = true)
            .build(k)
            .key("skills-activity-clear");
    }
    row()
        .gap(8.0)
        .center_y()
        .child(
            Button::new("Clear Log for Good")
                .variant(ButtonVariant::Danger)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut State| {
                    s.skills.confirm_clear = false;
                    s.clear_skill_activity();
                })
                .build(k)
                .key("skills-activity-clear-confirm"),
        )
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut State| s.skills.confirm_clear = false)
                .build(k)
                .key("skills-activity-clear-cancel"),
        )
}

fn card() -> El {
    col().w_full().radius(12.0)
}

fn framed(body: El, p: &Palette) -> El {
    body.fill(p.card).border(1.0, p.hairline).clip_rounded(12.0)
}

fn divided(item: El, index: usize, p: &Palette) -> El {
    if index == 0 { item } else { item.border_sides([1.0, 0.0, 0.0, 0.0], p.hairline) }
}

fn figures(s: &State, p: &Palette) -> El {
    let summary = &s.skills.activity_summary;
    let useful = (summary.led_to_read * 100).checked_div(summary.searches).map_or_else(|| "–".to_string(), |percent| format!("{percent}%"));
    let cells =
        [("Skill loads", summary.reads.to_string()), ("Lookups", summary.searches.to_string()), ("Lookups that led to a load", useful)];
    let separated = s.skills.main_w >= 560.0;
    let mut strip = row().key("skills-activity-figures").w_full().flex_wrap();
    for (index, (label, value)) in cells.into_iter().enumerate() {
        let cell = col()
            .grow(1.0)
            .min_w(150.0)
            .px(20.0)
            .py(16.0)
            .gap(2.0)
            .child(text(value).font(style::DISPLAY).color(p.text))
            .child(text(label.to_string()).font(style::META).color(p.text_2).wrap());
        strip = strip.child(if index == 0 || !separated { cell } else { cell.border_sides([0.0, 0.0, 0.0, 1.0], p.hairline) });
    }
    framed(card().child(strip), p)
}

fn section_head(title: &str, action: Option<El>, p: &Palette) -> El {
    let head = row().w_full().gap(12.0).center_y().child(text(title.to_string()).font(style::SECTION_TITLE).color(p.text));
    match action {
        Some(action) => head.child(rune::spacer()).child(action),
        None => head,
    }
}

fn count_cell(value: String, color: Color) -> El {
    row().w(COUNT_COLUMN_W).justify_end().child(text(value).font(style::META).color(color))
}

fn tools_section(s: &State, p: &Palette, k: &Kit) -> El {
    let sk = &s.skills;
    let narrow = sk.main_w < 560.0;
    let hidden = &sk.activity_hidden;
    let action = (!hidden.is_empty()).then(|| {
        let label = if sk.show_other_clients { "Hide Other Clients" } else { "Show Other Clients" };
        Button::new(label)
            .variant(ButtonVariant::GhostMuted)
            .control_size(ControlSize::Small)
            .on_press(|s: &mut State| s.skills.toggle_other_clients())
            .build(k)
            .key("skills-activity-others")
    });
    let shown: Vec<&ToolActivity> =
        sk.activity_summary.tools.iter().filter(|tool| sk.show_other_clients || !hidden.contains(&tool.name)).collect();
    let mut section = col().w_full().gap(12.0).child(section_head("Tools", action, p));
    if shown.is_empty() {
        let mut note = col()
            .key("skills-tools-empty")
            .w_full()
            .gap(4.0)
            .child(text("No known tools have connected yet.").font(style::BODY).color(p.text_2).wrap());
        if !hidden.is_empty() && !sk.show_other_clients {
            note = note.child(text(hidden_note(hidden)).font(style::META).color(p.text_3).wrap());
        }
        return section.child(note);
    }
    let mut header = row()
        .w_full()
        .px(16.0)
        .py(8.0)
        .gap(12.0)
        .child(text("Tool").font(style::META).color(p.text_3).grow(1.0))
        .child(count_cell("Lookups".into(), p.text_3))
        .child(count_cell("Loads".into(), p.text_3));
    if !narrow {
        header = header.child(row().w(WHEN_COLUMN_W).justify_end().child(text("Last used").font(style::META).color(p.text_3)));
    }
    let mut list = card().child(header.border_sides([0.0, 0.0, 1.0, 0.0], p.hairline));
    for (index, tool) in shown.into_iter().enumerate() {
        list = list.child(divided(tool_row(s, tool, p), index, p));
    }
    section = section.child(framed(list, p));
    if !hidden.is_empty() && !sk.show_other_clients {
        section = section.child(text(hidden_note(hidden)).font(style::META).color(p.text_3).wrap());
    }
    section
}

fn tool_row(s: &State, tool: &ToolActivity, p: &Palette) -> El {
    let quiet = |value: usize| if value == 0 { p.text_3 } else { p.text };
    let narrow = s.skills.main_w < 560.0;
    let mut line = row()
        .key(format!("skills-tool-{}", tool.name))
        .w_full()
        .px(16.0)
        .py(12.0)
        .gap(12.0)
        .center_y()
        .child(row().w(ROW_MARK).center().child(agents::mark(&tool.name, p, ROW_MARK, s.agent_icon(&tool.name))))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text(tool.name.clone()).font(style::NAME).color(p.text).truncate())
                .child(text(tool_status(tool, s.now)).font(style::META).color(p.text_2).wrap()),
        )
        .child(count_cell(tool.searches.to_string(), quiet(tool.searches)))
        .child(count_cell(tool.loads.to_string(), quiet(tool.loads)));
    if !narrow {
        let when = tool.last_used.map_or_else(|| "Never".to_string(), |at| ago(at, s.now));
        line = line.child(row().w(WHEN_COLUMN_W).justify_end().child(text(when).font(style::META).color(p.text_3)));
    }
    line
}

fn tool_status(tool: &ToolActivity, now: i64) -> String {
    if tool.last_used.is_none() {
        return match tool.last_connected {
            Some(at) => format!("Connected {} · no skill lookups yet", ago(at, now)),
            None => "No skill lookups yet".to_string(),
        };
    }
    let doing = if tool.loads > 0 { "Loads skills from Feeder" } else { "Searches Feeder but hasn't loaded a skill" };
    match tool.own_skills {
        Some(1) => format!("{doing} · 1 also installed locally"),
        Some(own) if own > 1 => format!("{doing} · {own} also installed locally"),
        _ => doing.to_string(),
    }
}

fn hidden_note(hidden: &[String]) -> String {
    let named = hidden.iter().take(HIDDEN_NAMES_SHOWN).map(String::as_str).collect::<Vec<_>>().join(", ");
    let rest = hidden.len().saturating_sub(HIDDEN_NAMES_SHOWN);
    let names = if rest == 0 { named } else { format!("{named} and {rest} more") };
    if hidden.len() == 1 {
        format!("Hiding {names}. It isn't a tool Feeder knows, so it's left out of the counts.")
    } else {
        format!("Hiding {names}. They aren't tools Feeder knows, so they're left out of the counts.")
    }
}

fn skills_section(s: &State, p: &Palette) -> El {
    let mut list = card();
    for (index, used) in s.skills.activity_summary.skills.iter().take(TOP_SKILLS_SHOWN).enumerate() {
        list = list.child(divided(skill_row(s, used, p), index, p));
    }
    col().w_full().gap(12.0).child(section_head("Most loaded skills", None, p)).child(framed(list, p))
}

fn skill_row(s: &State, used: &SkillUse, p: &Palette) -> El {
    let mut marks = row().gap(6.0).center_y();
    for tool in &used.tools {
        marks = marks.child(agents::mark(tool, p, SMALL_MARK, s.agent_icon(tool)));
    }
    let open = used.skill.clone();
    let loads = if used.loads == 1 { "1 load".to_string() } else { format!("{} loads", used.loads) };
    row()
        .key(format!("skills-used-{}", used.skill))
        .role("button")
        .label(format!("Open {}", used.skill))
        .focusable(true)
        .hover(p.hover)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State| s.skills_open(&open))
        .w_full()
        .px(16.0)
        .py(10.0)
        .gap(12.0)
        .center_y()
        .child(text(used.skill.clone()).font(style::NAME).color(p.text).truncate().grow(1.0).min_w(0.0))
        .child(marks)
        .child(row().w(WHEN_COLUMN_W).justify_end().child(text(loads).font(style::META).color(p.text_2)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EmptyRecent {
    HiddenEvents,
    OnlyHiddenConnections,
    OnlyConnections,
}

fn empty_recent_state(sk: &crate::skills::Skills) -> EmptyRecent {
    if sk.activity.iter().any(|event| event.kind != SkillEventKind::Connect && !sk.activity_shown(event)) {
        return EmptyRecent::HiddenEvents;
    }
    let has_shown_tools = sk.activity_summary.tools.iter().any(|tool| sk.show_other_clients || !sk.activity_hidden.contains(&tool.name));
    if !sk.show_other_clients && !sk.activity_hidden.is_empty() && !has_shown_tools {
        EmptyRecent::OnlyHiddenConnections
    } else {
        EmptyRecent::OnlyConnections
    }
}

fn empty_recent_note(kind: EmptyRecent) -> &'static str {
    match kind {
        EmptyRecent::HiddenEvents => "No searches or skill loads from known tools yet. Activity from other clients is hidden.",
        EmptyRecent::OnlyHiddenConnections => "No searches or skill loads from known tools yet. Only hidden clients have connected.",
        EmptyRecent::OnlyConnections => "No skill searches or loads yet. Your tools connected, but none has asked Feeder for a skill.",
    }
}

fn recent_section(s: &State, p: &Palette) -> El {
    let sk = &s.skills;
    let events = sk.activity.iter().filter(|event| event.kind != SkillEventKind::Connect && sk.activity_shown(event)).take(RECENT_SHOWN);
    let mut list = card();
    let mut count = 0;
    for (index, event) in events.enumerate() {
        list = list.child(divided(event_row(s, event, p), index, p));
        count += 1;
    }
    let body =
        if count == 0 { text(empty_recent_note(empty_recent_state(sk))).font(style::BODY).color(p.text_2).wrap() } else { framed(list, p) };
    col().w_full().gap(12.0).child(section_head("Recent", None, p)).child(body)
}

fn event_row(s: &State, event: &SkillEvent, p: &Palette) -> El {
    let tool = s.skills.activity_summary.tool_for(client_name(event)).to_string();
    row()
        .key(format!("skills-event-{}", event.id))
        .w_full()
        .px(16.0)
        .py(10.0)
        .gap(12.0)
        .child(text(ago(event.at, s.now)).font(style::META).color(p.text_3).w(TIME_COLUMN_W))
        .child(row().w(SMALL_MARK).h(20.0).center().child(agents::mark(&tool, p, SMALL_MARK, s.agent_icon(&tool))))
        .child(event_body(s, event, p).grow(1.0).min_w(0.0))
}

fn event_body(s: &State, event: &SkillEvent, p: &Palette) -> El {
    let quoted = event.query.as_deref().map_or_default(|query| format!("“{query}”"));
    match event.kind {
        SkillEventKind::Search | SkillEventKind::Suggest => {
            let lead = if event.kind == SkillEventKind::Search { "Searched" } else { "Suggested for" };
            col().gap(6.0).child(phrase(&[(lead, p.text_2), (&quoted, p.text)])).child(results_row(s, event, p))
        }
        SkillEventKind::Overview => plain("Browsed the skill packages", p),
        SkillEventKind::Package => {
            let package = event.query.clone().unwrap_or_default();
            col().gap(6.0).child(phrase(&[("Opened package", p.text_2), (&package, p.text)])).child(results_row(s, event, p))
        }
        SkillEventKind::Read => skill_line("Loaded", event.skill.as_deref().unwrap_or_default(), None, p),
        SkillEventKind::ReadFile => skill_line("Opened a file in", event.skill.as_deref().unwrap_or_default(), event.detail.as_deref(), p),
        SkillEventKind::Listing => plain("Listed skills through the Skills extension", p),
        SkillEventKind::Connect => plain("Connected", p),
    }
}

fn phrase(parts: &[(&str, Color)]) -> El {
    let mut line = row().gap(4.0).flex_wrap();
    for (words, color) in parts.iter().filter(|(words, _)| !words.is_empty()) {
        line = line.child(text((*words).to_string()).font(style::BODY).color(*color).wrap());
    }
    line
}

fn plain(line: &str, p: &Palette) -> El {
    col().child(text(line.to_string()).font(style::BODY).color(p.text_2).wrap())
}

fn skill_line(lead: &str, skill: &str, file: Option<&str>, p: &Palette) -> El {
    let name = skill.to_string();
    let file = file.map_or_default(|file| format!("· {file}"));
    col()
        .role("button")
        .label(format!("Open {skill}"))
        .focusable(true)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State| s.skills_open(&name))
        .child(phrase(&[(lead, p.text_2), (skill, p.text), (&file, p.text_3)]))
}

fn chip(label: String, fill: Color, color: Color, p: &Palette) -> El {
    crate::widgets::pill(label, PillTone::Tint { fill, text: color, font: style::META }, p)
}

fn results_row(s: &State, event: &SkillEvent, p: &Palette) -> El {
    if event.kind.finds_skills()
        && let Some(name) = &event.detail
    {
        return plain(&format!("Already available locally · {name}"), p);
    }
    if event.results.is_empty() {
        return row().child(chip("No match".into(), p.amber.alpha(0.14), p.amber, p));
    }
    let loaded = s.skills.activity_summary.read_after.get(&event.id);
    let mut chips = row().gap(6.0).flex_wrap();
    for name in &event.results {
        let was_loaded = loaded.is_some_and(|names| names.contains(name));
        let item = if was_loaded {
            chip(format!("{name} · loaded"), p.accent.alpha(0.14), p.accent, p)
        } else {
            chip(name.clone(), p.hover, p.text_2, p)
        };
        let open = name.clone();
        chips = chips.child(
            item.key(format!("skills-event-{}-{name}", event.id))
                .role("button")
                .label(format!("Open {name}"))
                .focusable(true)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State| s.skills_open(&open)),
        );
    }
    if event.left_out > 0 {
        chips = chips.child(text(format!("{} left out", event.left_out)).font(style::META).color(p.text_3));
    }
    chips
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(searches: usize, loads: usize, own_skills: Option<usize>) -> ToolActivity {
        ToolActivity {
            name: "Codex".into(),
            clients: vec!["codex".into()],
            own_skills,
            searches,
            matched: 0,
            loads,
            last_used: (searches + loads > 0).then_some(1),
            last_connected: None,
        }
    }

    #[test]
    fn tool_status_says_whether_skills_come_from_feeder() {
        assert_eq!(tool_status(&tool(3, 2, None), 0), "Loads skills from Feeder");
        assert_eq!(tool_status(&tool(3, 0, None), 0), "Searches Feeder but hasn't loaded a skill");
    }

    #[test]
    fn a_tool_that_only_connected_says_so_without_calling_it_use() {
        let mut connected = tool(0, 0, None);
        connected.last_connected = Some(4 * 60_000);
        assert_eq!(tool_status(&connected, 5 * 60_000), "Connected 1m ago · no skill lookups yet");
    }

    #[test]
    fn tool_status_mentions_the_tools_own_skills() {
        let now = 60_000;
        assert_eq!(tool_status(&tool(0, 1, Some(22)), now), "Loads skills from Feeder · 22 also installed locally");
        assert_eq!(tool_status(&tool(0, 1, Some(1)), now), "Loads skills from Feeder · 1 also installed locally");
        assert_eq!(tool_status(&tool(0, 1, Some(0)), now), "Loads skills from Feeder");
    }

    #[test]
    fn hidden_note_names_a_few_clients_then_counts_the_rest() {
        let names = |list: &[&str]| list.iter().map(|name| (*name).to_string()).collect::<Vec<_>>();
        assert_eq!(hidden_note(&names(&["probe"])), "Hiding probe. It isn't a tool Feeder knows, so it's left out of the counts.");
        assert_eq!(hidden_note(&names(&["a", "b"])), "Hiding a, b. They aren't tools Feeder knows, so they're left out of the counts.");
        assert_eq!(
            hidden_note(&names(&["a", "b", "c", "d", "e"])),
            "Hiding a, b, c and 2 more. They aren't tools Feeder knows, so they're left out of the counts."
        );
    }

    #[test]
    fn empty_recent_state_distinguishes_hidden_activity_from_connections() {
        let event = |id: i64, client: &str, kind: SkillEventKind, skill: Option<&str>| SkillEvent {
            id,
            at: id * 1_000,
            client: Some(client.to_string()),
            kind,
            query: (kind == SkillEventKind::Search).then(|| "motion".to_string()),
            skill: skill.map(str::to_string),
            detail: None,
            results: Vec::new(),
            left_out: 0,
            micros: 0,
        };
        let mut skills = crate::skills::Skills::default();
        skills.set_activity(vec![event(1, "probe", SkillEventKind::Search, None), event(2, "probe", SkillEventKind::Read, Some("a"))]);
        assert_eq!(empty_recent_state(&skills), EmptyRecent::HiddenEvents);

        skills.set_activity(vec![event(1, "probe", SkillEventKind::Connect, None)]);
        assert_eq!(empty_recent_state(&skills), EmptyRecent::OnlyHiddenConnections);

        skills.set_activity(vec![event(1, "codex", SkillEventKind::Connect, None), event(2, "probe", SkillEventKind::Search, None)]);
        assert_eq!(empty_recent_state(&skills), EmptyRecent::HiddenEvents);

        skills.set_activity(vec![event(1, "codex", SkillEventKind::Connect, None)]);
        assert_eq!(empty_recent_state(&skills), EmptyRecent::OnlyConnections);

        skills.set_activity(vec![event(1, "probe", SkillEventKind::Connect, None)]);
        skills.toggle_other_clients();
        assert_eq!(empty_recent_state(&skills), EmptyRecent::OnlyConnections);
    }
}
