use std::path::PathBuf;

use rune::tok::TextStyle;
use rune::{Color, El, Icon, Image, el, icon, oklch, text};

use crate::logos;
use crate::style::Palette;

static SHARED_FOLDER: Icon = Icon {
    name: "agents-shared-folder",
    view: 16.0,
    body: r#"<path d="M2 4.6c0-.6.5-1.1 1.1-1.1h3l1.4 1.5h5.4c.6 0 1.1.5 1.1 1.1v6.2c0 .6-.5 1.1-1.1 1.1H3.1c-.6 0-1.1-.5-1.1-1.1V4.6Z" stroke="currentColor" stroke-width="1.3" fill="none" stroke-linejoin="round"/><circle cx="6.4" cy="9.4" r="1" fill="currentColor"/><circle cx="9.6" cy="9.4" r="1" fill="currentColor"/>"#,
};

#[derive(Clone, Copy)]
enum Tint {
    Ink,
    Muted,
    Fixed(Color),
}

impl Tint {
    fn color(self, p: &Palette) -> Color {
        match self {
            Tint::Ink => p.text,
            Tint::Muted => p.text_2,
            Tint::Fixed(color) => color,
        }
    }
}

fn logo(agent: &str) -> Option<(&'static Icon, Tint)> {
    let a = agent.to_ascii_lowercase();
    let mark = if a == "shared agents" {
        (&SHARED_FOLDER, Tint::Muted)
    } else if a.contains("claude") {
        (&logos::CLAUDE, Tint::Fixed(oklch(0.68, 0.13, 42.0)))
    } else if a.contains("codex") || a.contains("openai") || a.contains("chatgpt") {
        (&logos::OPENAI, Tint::Ink)
    } else if a.contains("opencode") {
        (&logos::OPENCODE, Tint::Ink)
    } else if a.contains("cursor") {
        (&logos::CURSOR, Tint::Ink)
    } else if a.contains("gemini") {
        (&logos::GEMINI, Tint::Fixed(oklch(0.66, 0.14, 285.0)))
    } else if a.contains("copilot") {
        (&logos::COPILOT, Tint::Ink)
    } else if a.contains("windsurf") {
        (&logos::WINDSURF, Tint::Ink)
    } else if a.contains("antigravity") || a == "agy" {
        (&logos::ANTIGRAVITY, Tint::Ink)
    } else if a.contains("zed") {
        (&logos::ZED, Tint::Ink)
    } else {
        return None;
    };
    Some(mark)
}

pub fn app_candidates(agent: &str) -> Vec<PathBuf> {
    let name = agent.trim();
    if name.is_empty() || name.contains(['/', '.']) {
        return Vec::new();
    }
    let generic = format!("{name}.app");
    let names: Vec<&str> = match feeder_core::setup::Tool::parse(name) {
        Some(tool) if !tool.app_names().is_empty() => tool.app_names().to_vec(),
        _ => vec![generic.as_str()],
    };
    let home = std::env::var_os("HOME").map_or_default(PathBuf::from);
    names.iter().flat_map(|n| [PathBuf::from("/Applications").join(n), home.join("Applications").join(n)]).collect()
}

pub fn post_mark(s: &crate::State, agent: &str, via: Option<&str>, p: &Palette, size: f32) -> El {
    let own = has_logo(agent) || s.agent_icon(agent).is_some_and(|i| i.size().is_some());
    match via.filter(|_| !own) {
        Some(host) => {
            let who = format!("{agent} via {host}");
            mark(host, p, size, s.agent_icon(host)).label(who.clone()).help(who)
        }
        None => mark(agent, p, size, s.agent_icon(agent)),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ModelService<'a> {
    Branded(&'static str),
    Unbranded(&'a str),
}

fn model_service(model: &str) -> Option<ModelService<'_>> {
    use ModelService::{Branded, Unbranded};

    if let Some((provider, name)) = model.split_once('/') {
        if provider.is_empty() || name.is_empty() {
            return None;
        }
        return Some(match provider.to_ascii_lowercase().as_str() {
            "openai" => Branded("openai"),
            "anthropic" => Branded("claude"),
            "google" | "gemini" | "vertex" | "google-vertex" => Branded("gemini"),
            "github-copilot" | "copilot" => Branded("copilot"),
            "opencode" | "opencode-go" | "opencode-zen" => Branded("opencode"),
            _ => Unbranded(provider),
        });
    }

    let family = model.split('-').next()?.to_ascii_lowercase();
    let brand = match family.as_str() {
        "claude" | "opus" | "sonnet" | "haiku" | "fable" => "claude",
        "gpt" | "codex" | "o1" | "o3" | "o4" => "openai",
        "gemini" => "gemini",
        _ => return None,
    };
    Some(Branded(brand))
}

pub fn model_mark(model: &str, subscription: &str, p: &Palette, size: f32, app: Option<&Image>) -> El {
    match model_service(model) {
        Some(ModelService::Branded(service)) => mark(service, p, size, None),
        Some(ModelService::Unbranded(provider)) => monogram(provider, p, size),
        None => mark(subscription, p, size, app),
    }
}

pub fn has_logo(agent: &str) -> bool {
    logo(agent).is_some()
}

pub fn mark(agent: &str, p: &Palette, size: f32, app: Option<&Image>) -> El {
    glyph(agent, p, size, app).label(agent.to_string()).help(agent.to_string())
}

pub fn glyph(agent: &str, p: &Palette, size: f32, app: Option<&Image>) -> El {
    if let Some((sign, tint)) = logo(agent) {
        return icon(sign, size).color(tint.color(p));
    }
    if let Some(img) = app.filter(|i| i.size().is_some()) {
        let s = size * 1.2;
        return el().size(s, s).pixels(img.pixels());
    }
    initial_mark(agent, p, size)
}

fn monogram(name: &str, p: &Palette, size: f32) -> El {
    initial_mark(name, p, size).label(name.to_string()).help(name.to_string())
}

fn initial_mark(name: &str, p: &Palette, size: f32) -> El {
    let initial = name.chars().find(|c| c.is_alphanumeric()).map_or_else(|| "?".into(), |c| c.to_uppercase().to_string());
    el().size(size, size)
        .radius(size / 2.0)
        .border(1.0, p.text_3)
        .center()
        .child(text(initial).font(TextStyle::new(size * 0.55, crate::style::MEDIUM)).color(p.text_2))
}

#[cfg(test)]
mod tests {
    use super::ModelService::{Branded, Unbranded};
    use super::{has_logo, model_service};

    #[test]
    fn models_map_to_the_service_they_come_from() {
        assert_eq!(model_service("openai/gpt-5.6-luna"), Some(Branded("openai")));
        assert_eq!(model_service("OpenCode-Go/deepseek-v4.1-flash"), Some(Branded("opencode")));
        assert_eq!(model_service("anthropic/claude-opus-5"), Some(Branded("claude")));
        assert_eq!(model_service("google/gemini-3-pro"), Some(Branded("gemini")));
        assert_eq!(model_service("sonnet"), Some(Branded("claude")));
        assert_eq!(model_service("gpt-6-sol"), Some(Branded("openai")));
        assert_eq!(model_service("o3-mini"), Some(Branded("openai")));
    }

    #[test]
    fn agent_names_resolve_to_a_mark_without_building_a_palette() {
        assert!(has_logo("Claude Code"));
        assert!(has_logo("Codex"));
        assert!(has_logo("openai/gpt-5"));
        assert!(has_logo("agy"));
        assert!(!has_logo("Opaque Tool"));
    }

    #[test]
    fn explicit_unknown_services_do_not_borrow_a_model_makers_mark() {
        assert_eq!(model_service("openrouter/anthropic/claude-opus-5"), Some(Unbranded("openrouter")));
        assert_eq!(model_service("azure/gpt-6-sol"), Some(Unbranded("azure")));
        assert_eq!(model_service("opencode-compatible/gpt-6-sol"), Some(Unbranded("opencode-compatible")));
        assert_eq!(model_service("opaque-model"), None);
        assert_eq!(model_service("openai/"), None);
    }
}
