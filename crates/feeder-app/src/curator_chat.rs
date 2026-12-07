use std::collections::HashSet;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use feeder_gardener::{Backend, Event, RunConfig, Scope, Session, SessionMode, StoredEvent, ToolCall};
use rune::{Icon, TextEdit, Waker};

use crate::State;

type SavedChat = (i64, Result<Vec<StoredEvent>, String>);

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
    pub loading_saved: bool,
    pub delete_confirm: bool,
    pub(crate) last_launch: Option<LastLaunch>,
    pub(crate) saved: Arc<Mutex<Option<SavedChat>>>,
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
            loading_saved: false,
            delete_confirm: false,
            last_launch: None,
            saved: Arc::new(Mutex::new(None)),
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
        let saved = self.saved.lock().unwrap_or_else(|e| e.into_inner()).take();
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
    let chat = &s.notebook.chat;
    chat.phase == Phase::Working || s.notebook.gardener.running.as_ref().is_some_and(|run| Some(run.id) != current_run(chat))
}

pub(crate) fn current_run(chat: &Chat) -> Option<i64> {
    chat.viewing.or_else(|| chat.last_run.lock().ok().and_then(|g| *g))
}
