use feeder_core::ago;
use feeder_core::skills::{SkillEvent, SkillEventKind, SkillHost};
use rune::{Color, Cursor, El, Icon, col, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit};

use super::INDEX_MAX_W;
use crate::State;
use crate::style::{self, Palette};

pub(super) static ACTIVITY_ICON: Icon = Icon {
    name: "skills-activity",
    view: 16.0,
    body: r#"<path d="M1.75 8.25h2.5l1.75-4.5 3.5 8.5 1.75-4h3" stroke="currentColor" stroke-width="1.3" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

const RECENT_SHOWN: usize = 120;
const TIME_COLUMN_W: f32 = 64.0;
const HOST_COLUMN_W: f32 = 112.0;

pub(super) fn activity_view(s: &State, p: &Palette, k: &Kit) -> El {
    let sk = &s.skills;
    let mut top = row().w_full().gap(12.0).center_y().child(text("Activity").font(style::DISPLAY).color(p.text));
    if !sk.activity.is_empty() {
        top = top.child(rune::spacer()).child(
            Button::new("Clear Log")
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut State| s.clear_skill_activity())
                .build(k)
                .key("skills-activity-clear"),
        );
    }
    let page = col().key("skills-activity").w_full().max_w(INDEX_MAX_W).gap(28.0).child(top);
    if sk.activity.is_empty() {
        return page.child(
            text("When a connected tool searches for a skill or loads one through Feeder, it shows up here.")
                .font(style::BODY)
                .color(p.text_2)
                .wrap(),
        );
    }
    page.child(stats_row(s, p)).child(hosts_section(s, p)).child(recent_section(s, p))
}

fn stats_row(s: &State, p: &Palette) -> El {
    let summary = &s.skills.activity_summary;
    let share = |part: usize| (part * 100).checked_div(summary.searches).map_or_else(|| "–".to_string(), |percent| format!("{percent}%"));
    let typical = summary.median_micros.map_or_else(|| "–".to_string(), format_duration);
    row()
        .key("skills-activity-stats")
        .w_full()
        .gap(12.0)
        .flex_wrap()
        .child(stat_tile("Searches", summary.searches.to_string(), p))
        .child(stat_tile("Returned skills", share(summary.found), p))
        .child(stat_tile("Followed by a skill load", share(summary.led_to_read), p))
        .child(stat_tile("Typical lookup time", typical, p))
}

fn stat_tile(label: &str, value: String, p: &Palette) -> El {
    col()
        .grow(1.0)
        .min_w(150.0)
        .px(16.0)
        .py(14.0)
        .gap(4.0)
        .radius(12.0)
        .fill(p.card)
        .border(1.0, p.hairline)
        .child(text(label.to_string()).font(style::META).color(p.text_3))
        .child(text(value).font(style::DISPLAY).color(p.text))
}

fn section(title: &str, body: El, p: &Palette) -> El {
    col().w_full().gap(12.0).child(text(title.to_string()).font(style::SECTION_TITLE).color(p.text)).child(body)
}

fn hosts_section(s: &State, p: &Palette) -> El {
    let mut list = col().w_full().radius(12.0).fill(p.card).border(1.0, p.hairline);
    for (index, host) in s.skills.activity_summary.hosts.iter().filter(|host| host.connections > 0).enumerate() {
        let mut item = row().key(format!("skills-host-{}", host.client)).w_full().px(16.0).py(12.0).gap(12.0).center_y();
        if index > 0 {
            item = item.border_sides([1.0, 0.0, 0.0, 0.0], p.hairline);
        }
        list = list.child(
            item.child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(2.0)
                    .child(text(host.client.clone()).font(style::NAME).color(p.text))
                    .child(text(host_line(host)).font(style::META).color(p.text_2).wrap()),
            )
            .child(text(format!("Last seen {}", ago(host.last_seen, s.now))).font(style::META).color(p.text_3)),
        );
    }
    section("Connected tools", list, p)
}

fn host_line(host: &SkillHost) -> String {
    let visits = if host.connections == 1 { "1 connection".to_string() } else { format!("{} connections", host.connections) };
    match &host.loads_own {
        Some(tool) => {
            let skills = if host.left_out == 1 { "1 skill".to_string() } else { format!("{} skills", host.left_out) };
            format!("Recognised as {tool}. Leaves out {skills} it already loads · {visits}")
        }
        None => format!("Unrecognized tool · sees the shared catalog · {visits}"),
    }
}

fn recent_section(s: &State, p: &Palette) -> El {
    let mut list = col().w_full().radius(12.0).fill(p.card).border(1.0, p.hairline);
    for (index, event) in s.skills.activity.iter().take(RECENT_SHOWN).enumerate() {
        let mut item = row().key(format!("skills-event-{}", event.id)).w_full().px(16.0).py(10.0).gap(12.0);
        if index > 0 {
            item = item.border_sides([1.0, 0.0, 0.0, 0.0], p.hairline);
        }
        let host = event.client.clone().unwrap_or_else(|| "Unknown".to_string());
        list = list.child(
            item.child(text(ago(event.at, s.now)).font(style::META).color(p.text_3).w(TIME_COLUMN_W))
                .child(text(host).font(style::META).color(p.text_3).truncate().w(HOST_COLUMN_W))
                .child(event_body(s, event, p).grow(1.0).min_w(0.0))
                .child(text(format_duration(event.micros)).font(style::META).color(p.text_3)),
        );
    }
    section("Recent", list, p)
}

fn event_body(s: &State, event: &SkillEvent, p: &Palette) -> El {
    let quoted = event.query.as_deref().map_or_default(|query| format!("“{query}”"));
    match event.kind {
        SkillEventKind::Search | SkillEventKind::Suggest => {
            let lead = if event.kind == SkillEventKind::Search { "Searched" } else { "Suggested for" };
            col().gap(6.0).child(phrase(&[(lead, p.text_2), (&quoted, p.text)])).child(results_row(s, event, p))
        }
        SkillEventKind::Overview => plain("Browsed the package overview", p),
        SkillEventKind::Package => {
            let package = event.query.clone().unwrap_or_default();
            col().gap(6.0).child(phrase(&[("Opened package", p.text_2), (&package, p.text)])).child(results_row(s, event, p))
        }
        SkillEventKind::Read => skill_line("Loaded", event.skill.as_deref().unwrap_or_default(), None, p),
        SkillEventKind::ReadFile => skill_line("Opened a file in", event.skill.as_deref().unwrap_or_default(), event.detail.as_deref(), p),
        SkillEventKind::Listing => {
            plain(&format!("Listed skills through the Skills extension · {}", event.detail.clone().unwrap_or_default()), p)
        }
        SkillEventKind::Connect => plain(
            &match &event.detail {
                Some(tool) => format!("Connected as {tool} · left out {} it already loads", event.left_out),
                None => "Connected · unrecognized tool · sees the shared catalog".to_string(),
            },
            p,
        ),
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
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State| s.skills_open(&name))
        .child(phrase(&[(lead, p.text_2), (skill, p.text), (&file, p.text_3)]))
}

fn results_row(s: &State, event: &SkillEvent, p: &Palette) -> El {
    if matches!(event.kind, SkillEventKind::Search | SkillEventKind::Suggest)
        && let Some(name) = &event.detail
    {
        return plain(&format!("Already available locally · {name}"), p);
    }
    if event.results.is_empty() {
        return row().child(
            row().h(20.0).px(7.0).center_y().radius(6.0).fill(p.amber.alpha(0.14)).child(text("No match").font(style::META).color(p.amber)),
        );
    }
    let loaded = s.skills.activity_summary.read_after.get(&event.id);
    let mut chips = row().gap(6.0).flex_wrap();
    for name in &event.results {
        let was_loaded = loaded.is_some_and(|names| names.contains(name));
        let (fill, color) = if was_loaded { (p.live.alpha(0.16), p.live) } else { (p.hover, p.text_2) };
        let label = if was_loaded { format!("{name} · loaded") } else { name.clone() };
        let open = name.clone();
        chips = chips.child(
            row()
                .key(format!("skills-event-{}-{name}", event.id))
                .role("button")
                .label(format!("Open {name}"))
                .h(20.0)
                .px(7.0)
                .center_y()
                .radius(6.0)
                .fill(fill)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State| s.skills_open(&open))
                .child(text(label).font(style::META).color(color)),
        );
    }
    if event.left_out > 0 {
        chips = chips.child(text(format!("{} left out", event.left_out)).font(style::META).color(p.text_3));
    }
    chips
}

pub(super) fn format_duration(micros: u64) -> String {
    if micros < 1_000 {
        format!("{micros} µs")
    } else if micros < 1_000_000 {
        format!("{:.1} ms", micros as f64 / 1_000.0)
    } else {
        format!("{:.1} s", micros as f64 / 1_000_000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_read_in_the_right_unit() {
        assert_eq!(format_duration(420), "420 µs");
        assert_eq!(format_duration(1_500), "1.5 ms");
        assert_eq!(format_duration(2_300_000), "2.3 s");
    }

    #[test]
    fn duration_units_change_at_their_boundaries() {
        assert_eq!(format_duration(0), "0 µs");
        assert_eq!(format_duration(999), "999 µs");
        assert_eq!(format_duration(1_000), "1.0 ms");
        assert_eq!(format_duration(1_000_000), "1.0 s");
        assert_eq!(format_duration(12_345), "12.3 ms");
        assert_eq!(format_duration(1_500_000), "1.5 s");
    }

    #[test]
    fn host_lines_say_whether_the_tool_was_recognised() {
        let known = SkillHost { client: "codex".into(), loads_own: Some("Codex".into()), left_out: 3, connections: 2, last_seen: 0 };
        assert_eq!(host_line(&known), "Recognised as Codex. Leaves out 3 skills it already loads · 2 connections");
        let unknown = SkillHost { client: "x".into(), connections: 1, ..SkillHost::default() };
        assert_eq!(host_line(&unknown), "Unrecognized tool · sees the shared catalog · 1 connection");
    }

    #[test]
    fn host_lines_use_singular_skill_and_plural_connection_counts() {
        let one = SkillHost { client: "codex".into(), loads_own: Some("Codex".into()), left_out: 1, connections: 4, last_seen: 0 };
        assert_eq!(host_line(&one), "Recognised as Codex. Leaves out 1 skill it already loads · 4 connections");

        let none_seen = SkillHost { client: "cursor".into(), connections: 0, ..SkillHost::default() };
        assert_eq!(host_line(&none_seen), "Unrecognized tool · sees the shared catalog · 0 connections");
    }
}
