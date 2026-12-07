mod acp;
mod auth;
mod browser_login;
mod chat;
mod parse;
mod prefs;
mod profile;
mod session;
mod store;

pub use auth::{AccountStatus, ConnectionStatus, account_status};
pub use browser_login::connect_in_browser;
pub use chat::{Recorder, continuation_prompt};
pub use feeder_core::gardener::{
    Backend, ChatOpening, ChatSummary, Event, Run, RunStatus, Scope, SessionMode, StoredEvent, ToolCall, clip,
};
pub use feeder_core::{Error, Result, Store, data_dir, setup};
pub use prefs::{ModelInfo, NICKNAME_CHARS, Prefs as CuratorPrefs, Provider as CuratorProvider, RunConfig, effort_label, models};
pub use session::{Session, SessionEnv, demo_events};
pub use store::{GardenerStore, GardenerStoreExt, migrate};

pub fn connect(backend: Backend, state_dir: &std::path::Path) -> Result<()> {
    let bin = backend.binary().ok_or_else(|| Error::NotFound(format!("{} isn't installed", backend.label())))?;
    let mut cmd = profile::command(backend, &bin, state_dir)?;
    if backend == Backend::Antigravity {
        cmd.args(["acp", "--include-default-customizations=false", "--gemini-dir"]).arg(profile::gemini_dir(state_dir)?);
    }
    cmd.args(match backend {
        Backend::OpenCode => &["auth", "login", "--standalone"][..],
        Backend::Antigravity => &["--login"],
        Backend::ClaudeCode => &["auth", "login"],
        Backend::Codex => &["login"],
    });
    if cmd.status()?.success() { Ok(()) } else { Err(Error::Invalid(format!("{} sign-in did not finish", backend.label()))) }
}
