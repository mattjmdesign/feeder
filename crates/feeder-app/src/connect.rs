use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use feeder_core::setup::{self, Outcome, Status, Tool, ToolPrefs, cap_nickname};
use rune::{TextEdit, Waker};

use crate::prefs_writer::PrefsWriter;

const NICKNAME_DEBOUNCE: Duration = Duration::from_millis(600);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolAction {
    Connect,
    Disconnect,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    Connected,
    Outdated,
    Missing,
    Manual,
    Connecting,
    Disconnecting,
    Failed { action: ToolAction, reason: String },
}

impl From<Status> for Link {
    fn from(s: Status) -> Link {
        match s {
            Status::Connected => Link::Connected,
            Status::Outdated => Link::Outdated,
            Status::Missing => Link::Missing,
            Status::Manual => Link::Manual,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CliStatus {
    #[default]
    Checking,
    Installed {
        path: PathBuf,
        on_path: bool,
    },
    NotInstalled,
    Installing,
    Failed(String),
}

enum Msg {
    Scanned(u64, Vec<(Tool, Link)>, Vec<(String, PathBuf)>, CliStatus),
    Linked(Tool, Link),
    Uninstalled(bool),
    Cli(CliStatus),
}

enum Job {
    Connect { tool: Tool, wake: Option<Waker> },
    Disconnect { tool: Tool, wake: Option<Waker> },
    DisconnectAll { wake: Option<Waker> },
    InstallCli { wake: Option<Waker> },
}

#[derive(Default)]
pub struct Agents {
    pub rows: Option<Vec<(Tool, Link)>>,
    pub prefs: ToolPrefs,
    data_dir: Option<PathBuf>,
    editing: Option<Tool>,
    editing_original: Option<String>,
    nickname_edits: HashMap<Tool, TextEdit>,
    nickname_due: HashMap<Tool, Instant>,
    writer: Option<PrefsWriter<ToolPrefs>>,
    fresh: bool,
    scanning: bool,
    scan_generation: u64,
    preview: bool,
    pub uninstalled: bool,
    pub cli: CliStatus,
    pub icons: Vec<(String, PathBuf)>,
    inbox: Arc<Mutex<Vec<Msg>>>,
    worker: Option<Sender<Job>>,
}

impl Agents {
    pub fn load() -> Self {
        Self::load_at(None)
    }

    pub fn load_at(data_dir: Option<PathBuf>) -> Self {
        let dir = data_dir.as_deref().map_or_else(feeder_core::data_dir, Path::to_path_buf);
        let mut agents = Self::default();
        agents.prefs = ToolPrefs::load(&dir);
        agents.data_dir = data_dir;
        agents
    }

    pub fn is_preview(&self) -> bool {
        self.preview
    }

    pub fn display_name(&self, tool: Tool) -> String {
        self.prefs.display_name(tool)
    }

    pub fn has_nickname(&self, tool: Tool) -> bool {
        self.prefs.nickname(tool).is_some()
    }

    pub fn editing_tool(&self) -> Option<Tool> {
        self.editing
    }

    pub fn is_editing_nickname(&self) -> bool {
        self.editing.is_some()
    }

    pub fn is_typing(&self) -> bool {
        self.editing.is_some_and(|tool| self.nickname_edits.get(&tool).is_some_and(|edit| edit.focused))
    }

    pub fn nickname_edit(&self, tool: Tool) -> Option<&TextEdit> {
        self.nickname_edits.get(&tool)
    }

    pub fn nickname_edit_mut(&mut self, tool: Tool) -> &mut TextEdit {
        self.nickname_edits.entry(tool).or_insert_with(|| TextEdit::new(self.prefs.nickname(tool).unwrap_or_default()))
    }

    pub fn start_nickname_edit(&mut self, tool: Tool) {
        if self.editing.is_some_and(|current| current != tool) {
            self.commit_nickname_edit();
        }
        let current = self.prefs.nickname(tool).unwrap_or_default().to_string();
        self.editing_original = (!current.is_empty()).then(|| current.clone());
        let mut edit = TextEdit::new(&current);
        edit.focused = true;
        edit.set_selection(0, edit.text.len());
        self.nickname_edits.insert(tool, edit);
        self.editing = Some(tool);
    }

    pub fn on_nickname_change(&mut self, tool: Tool) {
        let raw = self.nickname_edits.get(&tool).map_or_default(|edit| edit.text.clone());
        let cleaned = cap_nickname(&raw);
        if cleaned != raw
            && let Some(edit) = self.nickname_edits.get_mut(&tool)
        {
            let caret = cleaned.len();
            edit.replace_text(cleaned.clone());
            edit.set_caret(caret);
        }
        self.prefs.set_nickname(tool, &cleaned);
        self.nickname_due.insert(tool, Instant::now() + NICKNAME_DEBOUNCE);
    }

    pub fn clear_nickname_edit(&mut self, tool: Tool) {
        let mut edit = TextEdit::new("");
        edit.focused = true;
        self.nickname_edits.insert(tool, edit);
        self.prefs.clear_nickname(tool);
        self.nickname_due.insert(tool, Instant::now() + NICKNAME_DEBOUNCE);
    }

    pub fn commit_nickname_edit(&mut self) {
        if let Some(tool) = self.editing.take() {
            self.editing_original = None;
            let text = self.nickname_edits.get(&tool).map_or_default(|edit| edit.text.clone());
            self.prefs.set_nickname(tool, &text);
            if let Some(edit) = self.nickname_edits.get_mut(&tool) {
                edit.focused = false;
            }
        } else {
            self.editing_original = None;
        }
        self.flush_nicknames();
    }

    pub fn cancel_nickname_edit(&mut self) {
        let Some(tool) = self.editing.take() else { return };
        let original = self.editing_original.take().unwrap_or_default();
        let changed = self.prefs.nickname(tool) != (!original.is_empty()).then_some(original.as_str());
        self.prefs.set_nickname(tool, &original);
        self.nickname_edits.insert(tool, TextEdit::new(&original));
        let had_pending = self.nickname_due.remove(&tool).is_some();
        if changed || had_pending {
            self.save_prefs();
        }
    }

    pub fn next_nickname_due(&self) -> Option<Instant> {
        self.nickname_due.values().copied().min()
    }

    pub fn poll(&mut self) -> bool {
        let now = Instant::now();
        let mut flushed = false;
        self.nickname_due.retain(|_, due| {
            if now >= *due {
                flushed = true;
                false
            } else {
                true
            }
        });
        if flushed {
            self.save_prefs();
        }
        flushed
    }

    fn flush_nicknames(&mut self) {
        if !self.nickname_due.is_empty() {
            self.nickname_due.clear();
            self.save_prefs();
        }
    }

    fn save_prefs(&mut self) {
        if self.preview {
            return;
        }
        if self.writer.is_none() {
            let dir = self.data_dir.as_deref().map_or_else(feeder_core::data_dir, Path::to_path_buf);
            self.writer = Some(PrefsWriter::spawn("feeder-tool-prefs", move |prefs: ToolPrefs| {
                prefs.save(&dir).map_err(|error| format!("feeder: couldn't save tool nicknames: {error}"))
            }));
        }
        if let Some(writer) = &self.writer {
            writer.send(self.prefs.clone());
        }
    }

    pub fn demo(&mut self, editing: Option<Tool>) {
        self.preview = true;
        self.fresh = true;
        self.scanning = false;
        self.editing = None;
        self.editing_original = None;
        self.nickname_edits.clear();
        self.nickname_due.clear();
        self.rows = Some(vec![
            (Tool::ClaudeCode, Link::Connected),
            (Tool::Codex, Link::Connected),
            (Tool::Cursor, Link::Connected),
            (Tool::OpenCode, Link::Connected),
            (Tool::T3Code, Link::Connected),
            (Tool::Antigravity, Link::Missing),
        ]);
        let mut prefs = ToolPrefs::new();
        prefs.set_nickname(Tool::ClaudeCode, "Work Claude");
        prefs.set_nickname(Tool::Codex, "Personal Codex");
        prefs.set_nickname(Tool::Cursor, "Work Cursor");
        self.prefs = prefs;
        self.cli = CliStatus::Installed { path: PathBuf::from("/Users/alex/.local/bin/feeder"), on_path: true };
        if let Some(tool) = editing {
            self.start_nickname_edit(tool);
        }
    }

    fn send(&mut self, job: Job) -> Result<(), String> {
        if self.worker.is_none() {
            let (tx, rx) = mpsc::channel::<Job>();
            let inbox = self.inbox.clone();
            std::thread::Builder::new()
                .name("feeder-connect".to_string())
                .spawn(move || run(&rx, &inbox))
                .map_err(|error| format!("The connect worker could not start: {error}"))?;
            self.worker = Some(tx);
        }
        let Some(worker) = self.worker.as_ref() else {
            return Err("The connect worker stopped unexpectedly.".to_string());
        };
        worker.send(job).map_err(|_| "The connect worker stopped unexpectedly.".to_string())
    }

    pub fn is_scanning(&self) -> bool {
        self.scanning
    }

    pub fn has_connected(&self) -> bool {
        self.rows.as_ref().is_some_and(|rows| rows.iter().any(|(_, link)| matches!(link, Link::Connected | Link::Outdated)))
    }

    pub fn follow_scan(&mut self, active: bool, wake: Option<&Waker>) {
        if self.preview {
            return;
        }
        if !active {
            self.fresh = false;
            return;
        }
        if self.fresh || self.scanning {
            return;
        }
        self.fresh = true;
        self.spawn_scan(wake);
    }

    pub fn rescan(&mut self, wake: Option<&Waker>) {
        if self.preview || self.scanning {
            return;
        }
        self.fresh = true;
        self.spawn_scan(wake);
    }

    fn spawn_scan(&mut self, wake: Option<&Waker>) {
        self.scan_generation += 1;
        let generation = self.scan_generation;
        self.scanning = true;
        let (inbox, wake) = (self.inbox.clone(), wake.cloned());
        if std::thread::Builder::new()
            .name("feeder-tool-scan".into())
            .spawn(move || {
                let bin = setup::feeder_binary();
                let found: Vec<Tool> = Tool::ALL.into_iter().filter(|t| setup::detected(*t)).collect();
                let icons = found
                    .iter()
                    .filter(|t| !crate::agents::has_logo(t.name()))
                    .filter_map(|t| Some((t.name().to_string(), setup::app_path(*t)?)))
                    .collect();
                let rows = found.into_iter().map(|t| (t, setup::status(t, &bin).into())).collect();
                let cli = match setup::cli_on_path(&bin) {
                    Some((path, on_path)) => CliStatus::Installed { path, on_path },
                    None => CliStatus::NotInstalled,
                };
                send(&inbox, wake.as_ref(), Msg::Scanned(generation, rows, icons, cli));
            })
            .is_err()
        {
            self.scanning = false;
        }
    }

    pub fn connect(&mut self, tool: Tool, wake: Option<&Waker>) {
        self.set(tool, Link::Connecting);
        if let Err(reason) = self.send(Job::Connect { tool, wake: wake.cloned() }) {
            self.set(tool, Link::Failed { action: ToolAction::Connect, reason });
        }
    }

    pub fn disconnect(&mut self, tool: Tool, wake: Option<&Waker>) {
        self.set(tool, Link::Disconnecting);
        if let Err(reason) = self.send(Job::Disconnect { tool, wake: wake.cloned() }) {
            self.set(tool, Link::Failed { action: ToolAction::Disconnect, reason });
        }
    }

    pub fn install_cli(&mut self, wake: Option<&Waker>) {
        self.cli = CliStatus::Installing;
        if let Err(reason) = self.send(Job::InstallCli { wake: wake.cloned() }) {
            self.cli = CliStatus::Failed(reason);
        }
    }

    pub fn disconnect_all(&mut self, wake: Option<&Waker>) {
        for (_, link) in self.rows.iter_mut().flatten() {
            if matches!(link, Link::Connected | Link::Outdated) {
                *link = Link::Disconnecting;
            }
        }
        if let Err(reason) = self.send(Job::DisconnectAll { wake: wake.cloned() }) {
            for (_, link) in self.rows.iter_mut().flatten() {
                if *link == Link::Disconnecting {
                    *link = Link::Failed { action: ToolAction::Disconnect, reason: reason.clone() };
                }
            }
        }
    }

    pub fn take(&mut self) -> bool {
        let msgs = match self.inbox.lock() {
            Ok(mut inbox) => std::mem::take(&mut *inbox),
            Err(_) => return false,
        };
        let mut changed = false;
        for msg in msgs {
            match msg {
                Msg::Scanned(generation, mut rows, icons, cli) => {
                    if generation != self.scan_generation {
                        continue;
                    }
                    self.scanning = false;
                    self.icons = icons;
                    for (tool, link) in &mut rows {
                        if let Some(busy @ (Link::Connecting | Link::Disconnecting)) = self.link(*tool) {
                            *link = busy.clone();
                        }
                    }
                    self.rows = Some(rows);
                    if self.cli != CliStatus::Installing {
                        self.cli = cli;
                    }
                    changed = true;
                }
                Msg::Linked(tool, link) => {
                    if link != Link::Missing {
                        self.uninstalled = false;
                    }
                    self.set(tool, link);
                    changed = true;
                }
                Msg::Uninstalled(done) => {
                    self.uninstalled = done;
                    changed = true;
                }
                Msg::Cli(status) => {
                    self.cli = status;
                    changed = true;
                }
            }
        }
        changed
    }

    fn link(&self, tool: Tool) -> Option<&Link> {
        self.rows.as_ref()?.iter().find(|(t, _)| *t == tool).map(|(_, l)| l)
    }

    fn set(&mut self, tool: Tool, link: Link) {
        if let Some(row) = self.rows.as_mut().and_then(|rows| rows.iter_mut().find(|(t, _)| *t == tool)) {
            row.1 = link;
        }
    }
}

fn run(rx: &mpsc::Receiver<Job>, inbox: &Mutex<Vec<Msg>>) {
    while let Ok(job) = rx.recv() {
        match job {
            Job::Connect { tool, wake } => {
                let bin = setup::feeder_binary();
                let skipped: Vec<String> = setup::connect(tool, &bin)
                    .into_iter()
                    .filter_map(|(_, outcome)| match outcome {
                        Outcome::Skipped(why) => Some(why),
                        _ => None,
                    })
                    .collect();
                setup::install_skills();
                let link = match (setup::status(tool, &bin), skipped.into_iter().next()) {
                    (Status::Connected, _) => Link::Connected,
                    (_, Some(why)) => Link::Failed { action: ToolAction::Connect, reason: why },
                    (status, None) => status.into(),
                };
                send(inbox, wake.as_ref(), Msg::Linked(tool, link));
            }
            Job::Disconnect { tool, wake } => {
                let link = unlink(tool, &setup::feeder_binary());
                send(inbox, wake.as_ref(), Msg::Linked(tool, link));
            }
            Job::DisconnectAll { wake } => {
                let bin = setup::feeder_binary();
                let mut all_disconnected = true;
                for tool in Tool::ALL {
                    if setup::status(tool, &bin) != Status::Missing {
                        let link = unlink(tool, &bin);
                        if link != Link::Missing {
                            all_disconnected = false;
                        }
                        send(inbox, wake.as_ref(), Msg::Linked(tool, link));
                    }
                }
                if all_disconnected {
                    setup::remove_skills();
                    match setup::remove_cli_links() {
                        Ok(()) => {
                            let status = setup::cli_on_path(&bin)
                                .map_or(CliStatus::NotInstalled, |(path, on_path)| CliStatus::Installed { path, on_path });
                            send(inbox, wake.as_ref(), Msg::Cli(status));
                        }
                        Err(error) => {
                            all_disconnected = false;
                            send(inbox, wake.as_ref(), Msg::Cli(CliStatus::Failed(error.to_string())));
                        }
                    }
                }
                send(inbox, wake.as_ref(), Msg::Uninstalled(all_disconnected));
            }
            Job::InstallCli { wake } => {
                let bin = setup::feeder_binary();
                let status = match setup::install_cli_link(&bin) {
                    Ok((path, on_path)) => CliStatus::Installed { path, on_path },
                    Err(err) => CliStatus::Failed(err.to_string()),
                };
                send(inbox, wake.as_ref(), Msg::Cli(status));
            }
        }
    }
}

impl Drop for Agents {
    fn drop(&mut self) {
        drop(self.writer.take());
        if self.nickname_due.is_empty() || self.preview {
            return;
        }
        let dir = self.data_dir.as_deref().map_or_else(feeder_core::data_dir, Path::to_path_buf);
        if let Err(error) = self.prefs.save(&dir) {
            eprintln!("feeder: couldn't save tool nicknames: {error}");
        }
    }
}

fn unlink(tool: Tool, bin: &Path) -> Link {
    let skipped = setup::disconnect(tool).into_iter().find_map(|(_, outcome)| match outcome {
        Outcome::Skipped(why) => Some(why),
        _ => None,
    });
    match (setup::status(tool, bin), skipped) {
        (Status::Manual, _) => Link::Manual,
        (Status::Missing, _) => Link::Missing,
        (_, Some(why)) => Link::Failed { action: ToolAction::Disconnect, reason: why },
        (status, None) => status.into(),
    }
}

fn send(inbox: &Mutex<Vec<Msg>>, wake: Option<&Waker>, msg: Msg) {
    if let Ok(mut inbox) = inbox.lock() {
        inbox.push(msg);
    }
    if let Some(wake) = wake {
        wake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("feeder-connect-{tag}-{}-{n}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn stopped_worker() -> Agents {
        let (tx, rx) = mpsc::channel();
        drop(rx);
        let mut agents = Agents::default();
        agents.rows = Some(vec![(Tool::ClaudeCode, Link::Missing)]);
        agents.worker = Some(tx);
        agents
    }

    #[test]
    fn a_stopped_worker_reports_connect_failure_instead_of_staying_busy() {
        let mut agents = stopped_worker();
        agents.connect(Tool::ClaudeCode, None);
        match agents.link(Tool::ClaudeCode) {
            Some(Link::Failed { action: ToolAction::Connect, reason }) => assert!(!reason.is_empty()),
            other => panic!("expected a failed connect, got {other:?}"),
        }
    }

    #[test]
    fn a_stopped_worker_reports_cli_failure_instead_of_connecting_forever() {
        let mut agents = stopped_worker();
        agents.install_cli(None);
        assert!(matches!(agents.cli, CliStatus::Failed(_)));
    }

    #[test]
    fn quitting_with_a_pending_nickname_still_saves_it() {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("feeder-nickname-drop-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        {
            let mut agents = Agents::load_at(Some(dir.clone()));
            agents.start_nickname_edit(Tool::ClaudeCode);
            agents.nickname_edit_mut(Tool::ClaudeCode).replace_text("Work Claude".to_string());
            agents.on_nickname_change(Tool::ClaudeCode);
            assert!(agents.next_nickname_due().is_some(), "the save is still debounced");
        }
        assert_eq!(ToolPrefs::load(&dir).nickname(Tool::ClaudeCode), Some("Work Claude"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn nickname_edit_commits_cancels_and_reloads_cleanly() {
        let dir = TempDir::new("nick-commit");
        let mut agents = Agents::load_at(Some(dir.0.clone()));

        agents.start_nickname_edit(Tool::ClaudeCode);
        assert!(agents.is_typing());
        agents.nickname_edit_mut(Tool::ClaudeCode).replace_text("Work Claude");
        agents.on_nickname_change(Tool::ClaudeCode);
        assert_eq!(agents.display_name(Tool::ClaudeCode), "Work Claude");
        agents.commit_nickname_edit();
        assert!(!agents.is_editing_nickname());
        assert!(!agents.is_typing());
        drop(agents);

        let mut reloaded = Agents::load_at(Some(dir.0.clone()));
        assert_eq!(reloaded.display_name(Tool::ClaudeCode), "Work Claude");

        reloaded.start_nickname_edit(Tool::ClaudeCode);
        reloaded.nickname_edit_mut(Tool::ClaudeCode).replace_text("Temporary Name");
        reloaded.on_nickname_change(Tool::ClaudeCode);
        assert_eq!(reloaded.display_name(Tool::ClaudeCode), "Temporary Name");
        reloaded.cancel_nickname_edit();
        assert_eq!(reloaded.display_name(Tool::ClaudeCode), "Work Claude");
        drop(reloaded);
        let after_cancel = Agents::load_at(Some(dir.0.clone()));
        assert_eq!(after_cancel.display_name(Tool::ClaudeCode), "Work Claude");
    }

    #[test]
    fn rapid_edits_across_two_tools_flush_both_together() {
        let dir = TempDir::new("nick-multi");
        let mut agents = Agents::load_at(Some(dir.0.clone()));

        agents.start_nickname_edit(Tool::ClaudeCode);
        agents.nickname_edit_mut(Tool::ClaudeCode).replace_text("Work");
        agents.on_nickname_change(Tool::ClaudeCode);

        agents.start_nickname_edit(Tool::Codex);
        agents.nickname_edit_mut(Tool::Codex).replace_text("Personal");
        agents.on_nickname_change(Tool::Codex);

        let expired = Instant::now() - Duration::from_secs(1);
        agents.nickname_due.insert(Tool::Codex, expired);
        assert!(agents.poll());
        assert!(agents.nickname_due.is_empty());
        drop(agents);

        let reloaded = Agents::load_at(Some(dir.0.clone()));
        assert_eq!(reloaded.display_name(Tool::ClaudeCode), "Work");
        assert_eq!(reloaded.display_name(Tool::Codex), "Personal");
    }

    #[test]
    fn stale_scan_generation_does_not_overwrite_newer_link() {
        let mut agents = Agents::default();
        agents.scan_generation = 2;
        agents.rows = Some(vec![(Tool::ClaudeCode, Link::Connected)]);
        send(&agents.inbox, None, Msg::Scanned(1, vec![(Tool::ClaudeCode, Link::Missing)], Vec::new(), CliStatus::NotInstalled));
        assert!(!agents.take());
        assert_eq!(agents.link(Tool::ClaudeCode), Some(&Link::Connected));
    }
}
