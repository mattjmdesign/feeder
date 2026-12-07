use feeder_core::{ProjectSummary, extract_block};
use rune::{Color, Cursor, El, ScrollSpec, Transition, Tx, col, el, row, text};
use rune_kit::shell::TOOLBAR_HEIGHT;
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, Spinner, Switch, scroll_bar};

use crate::connect::{Link, ToolAction};
use crate::style::{self, Palette};
use crate::{CopyTarget, HomeFilter, OnboardingStep, State, agents, feed, orb};

pub fn onboarding_or_empty(s: &State, p: &Palette, k: &Kit) -> El {
    let body = if let Some(err) = &s.error {
        message(p, "Can't open the store", err)
    } else if !s.loaded {
        el().key("loading").grow(1.0)
    } else if let Some(step) = s.nav.onboarding_step {
        onboarding(s, step, p, k)
    } else {
        centered_scroll(s, k, "empty-scroll-area", "home-empty-skipped", 32.0, 64.0, skipped_empty(s, p, k))
    };

    col().key("home").w_full().grow(1.0).min_h(0.0).transition(Transition::none()).child(body)
}

pub fn ordered_active(s: &State) -> Vec<&ProjectSummary> {
    s.projects
        .iter()
        .filter(|p| !p.project.archived)
        .filter(|p| match s.nav.home_filter {
            HomeFilter::All => true,
            HomeFilter::NeedsYou => p.needs_you,
            HomeFilter::Working => p.active_pulse.is_some(),
        })
        .collect()
}

pub fn ordered_all_active(s: &State) -> Vec<&ProjectSummary> {
    s.projects.iter().filter(|p| !p.project.archived).collect()
}

fn centered_scroll(s: &State, k: &Kit, area_key: &str, scroll_key: &str, pt: f32, pb: f32, content: El) -> El {
    let min_h = (s.window_size[1] - TOOLBAR_HEIGHT).max(0.0);
    let inner = col().w_full().min_h(min_h).justify_center().items_center().px(32.0).pt(pt).pb(pb).child(content);
    let viewport = col().w_full().grow(1.0).min_h(0.0).child(inner).scroll(ScrollSpec { stick_bottom: false }).scroll_edge_fade(16.0);
    scroll_bar(k, area_key, scroll_key, viewport).w_full().grow(1.0).min_h(0.0)
}

pub fn needs_you_question(sum: &ProjectSummary) -> Option<String> {
    sum.pending
        .as_ref()
        .and_then(|pending| extract_block(&pending.body, &["decision needed", "decision", "blocked"]))
        .map(|t| feed::first_line(&t, 96))
        .filter(|q| !q.is_empty())
        .map(|q| crate::prose::capitalize_first(&q))
}

const WELCOME_ORB: feeder_core::Orb =
    feeder_core::Orb { seed: 3, hues: [220.0, 265.0, 195.0], chroma: 0.14, angle: 0.9, pattern: feeder_core::Pattern::Pearl };
const ONBOARDING_WIDTH: f32 = 440.0;

fn grouped_list(p: &Palette, rows: Vec<El>) -> El {
    let mut list = col().w_full().radius(12.0).fill(p.card).border(1.0, p.hairline).clip_rounded(12.0);
    let count = rows.len();
    for (i, item) in rows.into_iter().enumerate() {
        list = list.child(item);
        if i + 1 < count {
            list = list.child(el().w_full().h(1.0).fill(p.hairline));
        }
    }
    list
}

fn step_indicator(current: OnboardingStep, p: &Palette, k: &Kit) -> El {
    let cur = current.index();
    let mut bar = row().key("onboarding-steps").gap(8.0).center_y();
    for step in OnboardingStep::ALL {
        let idx = step.index();
        let active = idx == cur;
        let fill = if active {
            p.text
        } else if idx < cur {
            p.text_2.alpha(0.75)
        } else {
            p.text_3.alpha(0.32)
        };
        bar = bar.child(
            row()
                .key(format!("onboarding-step-tab-{}", step.key()))
                .role("tab")
                .checked(active)
                .focusable(true)
                .radius(4.0)
                .focus_ring(2.0, 1.0, k.c.border_focus)
                .h(24.0)
                .center()
                .cursor(Cursor::Pointer)
                .label(format!("Step {}: {}", idx + 1, step.label()))
                .on_press(move |s: &mut State| s.nav.onboarding_step = Some(step))
                .child(el().w(28.0).h(3.0).radius(1.5).fill(fill)),
        );
    }
    bar
}

fn step_header(orb_spec: &feeder_core::Orb, title: &str, subtitle: &str, p: &Palette) -> El {
    col()
        .items_center()
        .gap(8.0)
        .child(orb::orb(orb_spec, 48.0))
        .child(text(title.to_string()).font(style::DISPLAY).color(p.text).align(rune::Align::Center).mt(8.0))
        .child(text(subtitle.to_string()).font(style::BODY).color(p.text_2).wrap().max_w(ONBOARDING_WIDTH).align(rune::Align::Center))
}

fn onboarding_tool_row(s: &State, p: &Palette, k: &Kit, tool: feeder_core::setup::Tool, link: &Link) -> El {
    let action = |label: &str, connect: bool| {
        Button::new(label.to_string())
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .on_press(move |s: &mut State| {
                let wake = s.wake.clone();
                if connect {
                    s.agents.connect(tool, wake.as_ref());
                } else {
                    s.agents.disconnect(tool, wake.as_ref());
                }
            })
            .build(k)
            .key(format!("home-agent-action-{}", tool.id()))
    };
    let busy = |label: &str| {
        row()
            .gap(6.0)
            .center_y()
            .child(Spinner::new().size(12.0).color(p.text_3).build(k))
            .child(text(label.to_string()).font(style::META).color(p.text_3))
    };
    let control = match link {
        Link::Connected | Link::Missing => {
            let connected = *link == Link::Connected;
            Switch::new(connected)
                .label(format!("Connect {}", tool.name()))
                .hide_label()
                .on_toggle(move |s: &mut State| {
                    let wake = s.wake.clone();
                    if connected {
                        s.agents.disconnect(tool, wake.as_ref());
                    } else {
                        s.agents.connect(tool, wake.as_ref());
                    }
                })
                .build(k)
                .key(format!("home-agent-toggle-{}", tool.id()))
        }
        Link::Outdated => action("Update", true),
        Link::Manual => text("Manual setup".to_string()).font(style::META).color(p.text_3),
        Link::Failed { action: failed_action, .. } => action("Try Again", *failed_action == ToolAction::Connect),
        Link::Connecting => busy("Connecting…"),
        Link::Disconnecting => busy("Disconnecting…"),
    };
    let detail = crate::chrome::tool_account_detail(s, tool);
    let mut words = col().grow(1.0).min_w(0.0).gap(2.0).child(text(s.agents.display_name(tool)).font(style::NAME).color(p.text).truncate());
    match link {
        Link::Outdated => {
            let line = match detail {
                Some(d) => format!("Set up for another copy of Feeder · {d}"),
                None => "Set up for another copy of Feeder".to_string(),
            };
            words = words.child(text(line).font(style::META).color(p.text_3).truncate());
        }
        Link::Failed { reason, .. } => {
            words = words
                .child(text(format!("Couldn’t connect: {reason}")).font(style::META).color(k.c.danger.fg).truncate().help(reason.clone()));
        }
        _ => {
            if let Some(d) = detail {
                words = words.child(text(d).font(style::META).color(p.text_3).truncate());
            }
        }
    }
    row()
        .key(format!("home-agent-{}", tool.id()))
        .w_full()
        .min_h(44.0)
        .px(16.0)
        .py(8.0)
        .gap(12.0)
        .center_y()
        .child(el().size(20.0, 20.0).center().child(agents::mark(tool.name(), p, 18.0, s.agent_icon(tool.name()))))
        .child(words)
        .child(control)
}

fn connect_step(s: &State, p: &Palette, k: &Kit) -> El {
    let rows = match &s.agents.rows {
        None => vec![
            row()
                .w_full()
                .px(16.0)
                .py(16.0)
                .gap(8.0)
                .center()
                .child(Spinner::new().size(13.0).color(p.text_3).build(k))
                .child(text("Looking for coding tools on this Mac…").font(style::META).color(p.text_3)),
        ],
        Some(found) if found.is_empty() => vec![
            text("No supported tools were detected on this Mac. Copy the MCP config below to connect any tool.")
                .font(style::META)
                .color(p.text_3)
                .wrap()
                .px(16.0)
                .py(16.0),
        ],
        Some(found) => found.iter().map(|(tool, link)| onboarding_tool_row(s, p, k, *tool, link)).collect(),
    };

    let mcp_label = if s.is_copied(CopyTarget::McpConfig) { "Copied" } else { "Copy MCP Config" };
    let scanning = s.agents.is_scanning();
    let utility = row()
        .w_full()
        .justify_center()
        .center_y()
        .gap(16.0)
        .child(
            Button::new(mcp_label)
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .on_press_tx(|s: &mut State, tx: &mut Tx| {
                    tx.copy(feeder_core::setup::mcp_json(&feeder_core::setup::feeder_binary()));
                    s.mark_copied(CopyTarget::McpConfig);
                })
                .build(k)
                .key("home-copy-mcp"),
        )
        .child(
            Button::new(if scanning { "Scanning…" } else { "Scan Again" })
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .disabled(scanning)
                .on_press(|s: &mut State| s.rescan_clis())
                .build(k)
                .key("home-rescan"),
        );

    col()
        .w_full()
        .items_center()
        .gap(24.0)
        .child(step_header(
            &WELCOME_ORB,
            "Connect your coding tools",
            "Connect adds Feeder to your tool’s settings and gives it access to your Feed and Library.",
            p,
        ))
        .child(col().w_full().gap(8.0).child(grouped_list(p, rows)).child(utility))
}

pub fn starter_prompt(s: &State, p: &Palette, k: &Kit, fill: Color, key: &'static str) -> El {
    let prompt_label = if s.is_copied(CopyTarget::StarterPrompt) { "Copied" } else { "Copy Prompt" };

    row()
        .w_full()
        .px(16.0)
        .py(12.0)
        .gap(12.0)
        .center_y()
        .radius(12.0)
        .fill(fill)
        .border(1.0, p.hairline)
        .child(text(crate::STARTER_PROMPT).font(style::BODY).color(p.text).selectable(true).grow(1.0).min_w(0.0))
        .child(
            Button::new(prompt_label)
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .on_press_tx(|s: &mut State, tx: &mut Tx| {
                    tx.copy(crate::STARTER_PROMPT.to_string());
                    s.mark_copied(CopyTarget::StarterPrompt);
                })
                .build(k)
                .key(key),
        )
}

fn first_update_step(s: &State, p: &Palette, k: &Kit) -> El {
    if s.projects.iter().any(|project| project.updates > 0) {
        return step_header(&WELCOME_ORB, "First update received", "Your project is ready in Feed.", p);
    }

    let waiting = text("Waiting for an update…").role("status").font(style::META).color(p.text_3);

    col()
        .w_full()
        .items_center()
        .gap(24.0)
        .child(step_header(&WELCOME_ORB, "Ask for your first update", "Restart connected tools, then send this prompt in any project.", p))
        .child(col().w_full().items_center().gap(12.0).child(starter_prompt(s, p, k, p.card, "home-copy-prompt")).child(waiting))
}

fn curator_step(s: &State, p: &Palette, k: &Kit) -> El {
    let backends = &s.notebook.gardener.backends;
    let rows: Vec<El> = if backends.is_empty() {
        vec![
            text("No supported CLIs detected yet. Install Claude Code, Codex, OpenCode, or Antigravity, then scan again.")
                .font(style::META)
                .color(p.text_3)
                .wrap()
                .px(16.0)
                .py(16.0),
        ]
    } else {
        backends
            .iter()
            .map(|&backend| {
                let on = s.curator.prefs.is_enabled(backend);
                let usable = s.curator_sign_in.usable(backend);
                let (status, action) = crate::curator_sign_in::cells(s, backend, p, k);
                let toggle = Switch::new(on)
                    .label(if !on && !usable {
                        format!("Use {} for Curator, sign in first", s.curator.prefs.name(backend))
                    } else {
                        format!("Use {} for Curator", s.curator.prefs.name(backend))
                    })
                    .hide_label()
                    .disabled(!on && !usable)
                    .on_toggle(move |s: &mut State| {
                        let next = !s.curator.prefs.is_enabled(backend);
                        let wake = s.wake.clone();
                        s.curator.set_enabled(backend, next, wake.as_ref());
                    })
                    .build(k)
                    .key(format!("home-curator-toggle-{}", backend.as_str()));
                let words = col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(2.0)
                    .child(text(s.curator.prefs.name(backend)).font(style::NAME).color(p.text).truncate())
                    .child(status);
                row()
                    .key(format!("home-curator-{}", backend.as_str()))
                    .w_full()
                    .min_h(52.0)
                    .px(16.0)
                    .py(12.0)
                    .gap(12.0)
                    .center_y()
                    .child(el().size(20.0, 20.0).center().child(agents::mark(backend.label(), p, 18.0, s.agent_icon(backend.label()))))
                    .child(words)
                    .child(row().gap(8.0).center_y().child(action).child(toggle))
            })
            .collect()
    };

    let scanning = s.curator_sign_in.is_scanning();
    let utility = row()
        .w_full()
        .justify_center()
        .center_y()
        .gap(16.0)
        .child(
            Button::new("Curator Settings…")
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .on_press(crate::curator_settings::open_settings)
                .build(k)
                .key("home-curator-setup"),
        )
        .child(
            Button::new(if scanning { "Scanning…" } else { "Scan Again" })
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .disabled(scanning)
                .on_press(|s: &mut State| s.rescan_clis())
                .build(k)
                .key("home-curator-rescan"),
        );

    col()
        .w_full()
        .items_center()
        .gap(24.0)
        .child(step_header(
            &crate::widgets::CURATOR_ORB,
            "Turn on Curator",
            "Optional. Curator turns flagged updates into Library notes using a subscription you already have.",
            p,
        ))
        .child(col().w_full().gap(8.0).child(grouped_list(p, rows)).child(utility))
}

fn skipped_empty(s: &State, p: &Palette, k: &Kit) -> El {
    let prompt_label = if s.is_copied(CopyTarget::StarterPrompt) { "Copied" } else { "Copy Prompt" };
    let copy_btn = |variant| {
        Button::new(prompt_label)
            .variant(variant)
            .control_size(ControlSize::Small)
            .on_press_tx(|s: &mut State, tx: &mut Tx| {
                tx.copy(crate::STARTER_PROMPT.to_string());
                s.mark_copied(CopyTarget::StarterPrompt);
            })
            .build(k)
            .key("home-skipped-copy-prompt")
    };
    let setup_btn = |variant| {
        Button::new("Set Up Tools")
            .variant(variant)
            .control_size(ControlSize::Small)
            .on_press(State::start_onboarding)
            .build(k)
            .key("home-skipped-setup")
    };
    let actions = if s.agents.has_connected() {
        row().gap(8.0).pt(8.0).center_y().child(copy_btn(ButtonVariant::Neutral)).child(setup_btn(ButtonVariant::GhostMuted))
    } else {
        row().gap(8.0).pt(8.0).center_y().child(setup_btn(ButtonVariant::Contrast)).child(copy_btn(ButtonVariant::GhostMuted))
    };
    col()
        .key("empty-skipped")
        .w_full()
        .max_w(400.0)
        .items_center()
        .gap(12.0)
        .child(orb::orb(&WELCOME_ORB, 56.0).opacity(0.88))
        .child(text("No projects yet").font(style::SECTION_TITLE).color(p.text))
        .child(
            text("Ask a connected coding agent to post a Feeder update. Projects appear here automatically.")
                .font(style::BODY)
                .color(p.text_2)
                .wrap()
                .align(rune::Align::Center),
        )
        .child(actions)
}

fn onboarding(s: &State, step: OnboardingStep, p: &Palette, k: &Kit) -> El {
    let stage =
        col().key(format!("onboarding-{}", step.key())).w_full().items_center().gap(16.0).pb(8.0).child(step_indicator(step, p, k)).child(
            match step {
                OnboardingStep::Connect => connect_step(s, p, k),
                OnboardingStep::FirstUpdate => first_update_step(s, p, k),
                OnboardingStep::Curator => curator_step(s, p, k),
            },
        );
    let viewport = col().shrink().min_h(0.0).w_full().child(stage).scroll(ScrollSpec { stick_bottom: false }).scroll_edge_fade(16.0);
    let body = scroll_bar(k, "onboarding-scroll-area", step.key(), viewport).w_full().shrink().min_h(0.0);

    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .center()
        .px(48.0)
        .pt(16.0)
        .pb(36.0)
        .child(col().w_full().max_w(ONBOARDING_WIDTH).shrink().min_h(0.0).gap(12.0).child(body).child(onboarding_footer(s, step, k)))
}

fn onboarding_footer(s: &State, step: OnboardingStep, k: &Kit) -> El {
    let mut footer = row().key("onboarding-footer").w_full().gap(8.0).center_y();
    if let Some(prev) = step.prev() {
        footer = footer.child(
            Button::new("Back")
                .variant(ButtonVariant::GhostMuted)
                .on_press(move |s: &mut State| s.nav.onboarding_step = Some(prev))
                .build(k)
                .key("home-onboarding-back"),
        );
    }
    let finish_label = match step {
        OnboardingStep::Connect => "Skip",
        OnboardingStep::Curator if crate::curator_settings::selected(s).is_none() => "Skip for Now",
        _ => "Finish Setup",
    };
    let next = step.next();
    if step != OnboardingStep::Connect {
        footer = footer.child(rune::spacer());
    }
    footer = footer.child(
        Button::new(finish_label)
            .variant(if next.is_some() { ButtonVariant::GhostMuted } else { ButtonVariant::Contrast })
            .on_press(State::finish_onboarding)
            .build(k)
            .key("home-onboarding-finish"),
    );
    if step == OnboardingStep::Connect {
        footer = footer.child(rune::spacer());
    }
    if let Some(next) = next {
        let label = if next == OnboardingStep::Curator { "Set Up Curator" } else { "Continue" };
        footer = footer.child(
            Button::new(label)
                .variant(ButtonVariant::Contrast)
                .on_press(move |s: &mut State| s.nav.onboarding_step = Some(next))
                .build(k)
                .key("home-onboarding-next"),
        );
    }
    footer
}

fn message(p: &Palette, title: &str, detail: &str) -> El {
    col()
        .key("message")
        .grow(1.0)
        .w_full()
        .center()
        .gap(8.0)
        .child(text(title.to_string()).font(style::NAME).color(p.text))
        .child(text(detail.to_string()).font(style::META).color(p.text_3).wrap().max_w(420.0))
}
