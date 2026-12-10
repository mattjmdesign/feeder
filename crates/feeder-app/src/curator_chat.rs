use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use feeder_gardener::{Backend, Event, RunConfig, Scope, Session, SessionMode, StoredEvent, ToolCall};
use rune::{Icon, Latest, TextEdit, Waker};

use crate::State;

pub(crate) type SavedChat = (i64, Result<Vec<StoredEvent>, String>);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Idle,
    Working,
    Ready,
    Ended,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    You(String),
    Thinking { text: String, open: bool },
    Notice(String),
    Reply(String),
    Tool { call: ToolCall, result: Option<ToolResult>, open: bool },
    SignIn(Backend),
    Failed(String),
    Ended,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolResult {
    pub output: String,
    pub failed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum LastLaunch {
    Message(String),
    Job { title: &'static str, prompt: String },
}

pub struct Chat {
    pub items: Vec<Item>,
    pub input: TextEdit,
    pub phase: Phase,
    pub backend: Option<Backend>,
    pub(crate) run_config: RunConfig,
    pub scope: Scope,
    pub mode: SessionMode,
    pub viewing: Option<i64>,
    pub background: Option<Box<Chat>>,
    pub loading_saved: bool,
    pub delete_confirm: bool,
    pub(crate) last_launch: Option<LastLaunch>,
    pub(crate) saved: Latest<SavedChat>,
    pub expanded: Vec<usize>,
    pub expanded_diffs: HashSet<String>,
    pub in_flight_proposals: HashSet<i64>,
    pub in_flight_changes: HashSet<i64>,
    pub(crate) session: Arc<Mutex<Option<Session>>>,
    pub(crate) last_run: Arc<Mutex<Option<i64>>>,
    pub(crate) inbox: Arc<Mutex<Vec<Event>>>,
    pub(crate) stop_requested: Arc<AtomicBool>,
}

impl Default for Chat {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            input: TextEdit::default(),
            phase: Phase::default(),
            backend: None,
            run_config: RunConfig::default(),
            scope: Scope::Notebook,
            mode: SessionMode::Review,
            viewing: None,
            background: None,
            loading_saved: false,
            delete_confirm: false,
            last_launch: None,
            saved: Latest::default(),
            expanded: Vec::new(),
            expanded_diffs: HashSet::new(),
            in_flight_proposals: HashSet::new(),
            in_flight_changes: HashSet::new(),
            session: Arc::new(Mutex::new(None)),
            last_run: Arc::new(Mutex::new(None)),
            inbox: Arc::new(Mutex::new(Vec::new())),
            stop_requested: Arc::new(AtomicBool::new(false)),
        }
    }
}

pub(crate) fn drop_session_bg(session: Arc<Mutex<Option<Session>>>) {
    std::thread::spawn(move || drop(session.lock().unwrap_or_else(|e| e.into_inner()).take()));
}

impl Chat {
    pub(crate) fn draft(&self) -> Option<(SessionMode, &str)> {
        let text = self.input.text.trim();
        (!text.is_empty()).then_some((SessionMode::Review, text))
    }

    pub(crate) fn can_reuse_session(&self, backend: Backend, run_config: &RunConfig) -> bool {
        self.phase == Phase::Ready && self.backend == Some(backend) && self.run_config == *run_config
    }

    pub fn drain(&mut self) -> bool {
        let changed = self.drain_here();
        let background = self.background.as_mut().is_some_and(|chat| chat.drain());
        changed || background
    }

    fn drain_here(&mut self) -> bool {
        let saved = self.saved.take();
        let reopened = saved.is_some();
        if let Some((run_id, stored)) = saved
            && self.viewing == Some(run_id)
        {
            self.loading_saved = false;
            match stored {
                Ok(events) => show_saved(self, events),
                Err(error) => {
                    self.items.clear();
                    self.items.push(Item::Failed(format!("Couldn't load this chat: {error}")));
                    self.phase = Phase::Ended;
                }
            }
        }
        let events: Vec<Event> = std::mem::take(&mut *self.inbox.lock().unwrap_or_else(|e| e.into_inner()));
        let changed = reopened || !events.is_empty();
        for event in events {
            let ended = matches!(event, Event::Ended);
            apply(&mut self.items, &mut self.phase, self.backend, event);
            if ended {
                drop_session_bg(Arc::clone(&self.session));
            }
        }
        changed
    }

    pub(crate) fn stash_running(&mut self) {
        if self.phase != Phase::Working || self.background.is_some() {
            return;
        }
        let running = std::mem::take(self);
        self.background = Some(Box::new(running));
    }

    pub(crate) fn restore_background(&mut self) -> bool {
        let Some(running) = self.background.take() else { return false };
        *self = *running;
        true
    }

    pub(crate) fn background_run(&self) -> Option<i64> {
        self.background.as_deref().and_then(current_run)
    }

    pub(crate) fn background_working(&self) -> Option<i64> {
        self.background.as_deref().filter(|chat| chat.phase == Phase::Working).and_then(current_run)
    }

    pub(crate) fn stop(&self) {
        self.stop_requested.store(true, Ordering::Release);
        let session = Arc::clone(&self.session);
        std::thread::spawn(move || {
            if let Some(s) = session.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                s.stop();
            }
        });
    }

    pub(crate) fn session_send(&self, message: String, wake: Option<Waker>) {
        let session = Arc::clone(&self.session);
        let inbox = Arc::clone(&self.inbox);
        std::thread::spawn(move || {
            let sent = session.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|s| s.send(&message));
            let err = match sent {
                Some(Ok(())) => None,
                Some(Err(e)) => Some(e.to_string()),
                None => Some("This Curator session has ended. Send your message again to continue.".into()),
            };
            if let Some(why) = err {
                let mut pending = inbox.lock().unwrap_or_else(|e| e.into_inner());
                pending.push(Event::Failed(why));
                pending.push(Event::Ended);
                drop(pending);
                if let Some(wake) = wake {
                    wake();
                }
            }
        });
    }
}

pub(crate) fn show_saved(chat: &mut Chat, stored: Vec<StoredEvent>) {
    chat.items.clear();
    chat.expanded.clear();
    chat.phase = Phase::Working;
    for entry in stored {
        match entry {
            StoredEvent::You(text) => chat.items.push(Item::You(text)),
            StoredEvent::Event(Event::Ended) => {}
            StoredEvent::Event(event) => apply(&mut chat.items, &mut chat.phase, chat.backend, event),
        }
    }
    chat.phase = Phase::Ended;
}

pub(crate) fn apply(items: &mut Vec<Item>, phase: &mut Phase, backend: Option<Backend>, event: Event) {
    match event {
        Event::Started => *phase = Phase::Working,
        Event::Thinking(piece) => match items.last_mut() {
            Some(Item::Thinking { text, .. }) => text.push_str(&piece),
            _ => items.push(Item::Thinking { text: piece, open: false }),
        },
        Event::Notice(note) => items.push(Item::Notice(note)),
        Event::Text(piece) => match items.last_mut() {
            Some(Item::Reply(text)) => text.push_str(&piece),
            _ if piece.trim().is_empty() => {}
            _ => items.push(Item::Reply(piece)),
        },
        Event::ToolStarted(call) => items.push(Item::Tool { call, result: None, open: false }),
        Event::ToolFinished { id, output, failed } => {
            let pending = items.iter_mut().rev().find_map(|item| match item {
                Item::Tool { call, result, .. } if call.id == id && result.is_none() => Some(result),
                _ => None,
            });
            if let Some(result) = pending {
                *result = Some(ToolResult { output, failed });
            }
        }
        Event::TurnFinished => *phase = Phase::Ready,
        Event::NeedsSignIn => {
            if let Some(b) = backend {
                items.push(Item::SignIn(b));
            }
        }
        Event::Failed(why) => items.push(Item::Failed(why)),
        Event::Ended => {
            *phase = Phase::Ended;
            if !matches!(items.last(), Some(Item::SignIn(_) | Item::Failed(_))) {
                items.push(Item::Ended);
            }
        }
    }
}

pub(crate) static SEND_ICON: Icon = Icon {
    name: "curator-send",
    view: 16.0,
    body: r#"<path d="M8 12.75V3.5M3.75 7.5L8 3.25L12.25 7.5" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub(crate) fn is_busy(s: &State) -> bool {
    !matches!(busy(s), CuratorBusy::Free)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CuratorBusy {
    Free,
    Visible,
    Background,
    OtherRun(i64),
}

pub(crate) fn busy(s: &State) -> CuratorBusy {
    let chat = &s.notebook.chat;
    if chat.phase == Phase::Working {
        return CuratorBusy::Visible;
    }
    if chat.background_working().is_some() {
        return CuratorBusy::Background;
    }
    match &s.notebook.gardener.running {
        Some(run) if Some(run.id) != current_run(chat) => CuratorBusy::OtherRun(run.id),
        _ => CuratorBusy::Free,
    }
}

pub(crate) fn current_run(chat: &Chat) -> Option<i64> {
    chat.viewing.or_else(|| chat.last_run.lock().ok().and_then(|g| *g))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn working_chat(run_id: i64) -> Chat {
        let mut chat = Chat { phase: Phase::Working, ..Chat::default() };
        chat.items.push(Item::You("hello".into()));
        *chat.last_run.lock().unwrap() = Some(run_id);
        chat
    }

    fn other_run(id: i64) -> feeder_gardener::Run {
        feeder_gardener::Run {
            id,
            backend: "codex".into(),
            status: feeder_gardener::RunStatus::Running,
            started_at: 0,
            finished_at: None,
            summary: None,
            edits: 0,
            error: None,
            scope: Scope::Notebook,
            mode: SessionMode::Ask,
        }
    }

    #[test]
    fn busy_names_which_chat_curator_is_working_on() {
        let mut s = State::new();
        assert_eq!(busy(&s), CuratorBusy::Free);
        assert!(!is_busy(&s));

        s.notebook.chat.phase = Phase::Working;
        assert_eq!(busy(&s), CuratorBusy::Visible);
        assert!(is_busy(&s));

        s.notebook.chat.phase = Phase::Ready;
        s.notebook.chat.background = Some(Box::new(working_chat(7)));
        assert_eq!(busy(&s), CuratorBusy::Background);

        s.notebook.chat.background = None;
        s.notebook.gardener.running = Some(other_run(9));
        assert_eq!(busy(&s), CuratorBusy::OtherRun(9));

        *s.notebook.chat.last_run.lock().unwrap() = Some(9);
        assert_eq!(busy(&s), CuratorBusy::Free, "the running chat is the one in view");
    }

    #[test]
    fn a_finished_background_chat_leaves_only_another_runs_busy_state() {
        let mut s = State::new();
        let mut finished = working_chat(7);
        finished.phase = Phase::Ended;
        s.notebook.chat.background = Some(Box::new(finished));
        assert_eq!(busy(&s), CuratorBusy::Free);
        s.notebook.gardener.running = Some(other_run(9));
        assert_eq!(busy(&s), CuratorBusy::OtherRun(9));
    }

    #[test]
    fn stashing_keeps_the_running_chat_out_of_view() {
        let mut chat = working_chat(7);
        chat.stash_running();
        assert_eq!(chat.phase, Phase::Idle);
        assert!(chat.items.is_empty());
        assert_eq!(chat.background_run(), Some(7));
        let background = chat.background.as_ref().unwrap();
        assert_eq!(background.items, [Item::You("hello".into())]);
        assert_eq!(background.phase, Phase::Working);
    }

    #[test]
    fn draining_reaches_the_background_chat() {
        let mut chat = working_chat(7);
        chat.stash_running();
        let background = chat.background.as_mut().unwrap();
        background.inbox.lock().unwrap().extend([Event::Text("still ".into()), Event::Text("running".into())]);
        assert!(chat.drain());
        assert_eq!(chat.background.as_ref().unwrap().items.last(), Some(&Item::Reply("still running".into())));
    }

    #[test]
    fn a_finished_background_chat_stops_showing_as_working() {
        let mut chat = working_chat(7);
        chat.stash_running();
        chat.background.as_mut().unwrap().inbox.lock().unwrap().push(Event::Ended);
        assert!(chat.drain());
        assert_eq!(chat.background_run(), Some(7));
        assert_eq!(chat.background_working(), None);
    }

    #[test]
    fn restoring_brings_the_running_chat_back() {
        let mut chat = working_chat(7);
        chat.items.push(Item::Reply("partial".into()));
        chat.stash_running();
        assert!(chat.restore_background());
        assert_eq!(chat.phase, Phase::Working);
        assert_eq!(chat.background_run(), None);
        assert_eq!(chat.items, [Item::You("hello".into()), Item::Reply("partial".into())]);
        assert!(!chat.restore_background());
    }
}
