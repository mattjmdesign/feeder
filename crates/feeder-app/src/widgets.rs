use std::path::Path;

use rune::{Cursor, El, Tx, el, oklch, row, text};
use rune_kit::{Kit, SegmentedControl};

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

pub fn curator_button(s: &State, p: &Palette) -> El {
    let flags = s.notebook.gardener.open_flag_count;
    let active = curator_here(s);
    let mut orb_box = el().size(16.0, 16.0);
    if crate::curator_chat::is_busy(s) {
        orb_box = orb_box.child(orb::pulse_halo(&CURATOR_ORB, 16.0, 0.65));
    }
    orb_box = orb_box.child(orb::orb(&CURATOR_ORB, 16.0));
    let mut b = row()
        .key("curator-button")
        .role("button")
        .label(curator_label(flags))
        .help("Curator (⌘4)")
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
    let labels: Vec<&str> = Tab::PRIMARY.iter().map(|t| t.label()).collect();
    SegmentedControl::new(&labels, Tab::PRIMARY.iter().position(|t| *t == s.nav.tab))
        .label("View")
        .fit()
        .on_pick(|s: &mut State, i: usize, tx: &mut Tx| s.select_tab(Tab::PRIMARY.get(i).copied().unwrap_or_default(), tx))
        .build(k)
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
