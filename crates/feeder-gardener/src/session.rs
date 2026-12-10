use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::GardenerStoreExt;
use crate::acp::{self, Action as AcpAction};
use crate::chat::Recorder;
use crate::parse::{StreamState, claude_line, codex_line, failure};
use crate::prefs::{self, RunConfig};
use crate::profile;
use crate::{ChatOpening, StoredEvent};
use feeder_core::gardener::{Backend, Event, Scope, SessionMode, ToolCall, clip};
use feeder_core::path::{bundled_feeder, feeder_binary};
use feeder_core::setup::toml_string;
use feeder_core::{Error, Result, Store, data_dir};

pub fn demo_events() -> Vec<Event> {
    let call = |id: &str, name: &str, input: Value| Event::ToolStarted(ToolCall { id: id.into(), name: name.into(), input });
    let done = |id: &str, output: &str| Event::ToolFinished { id: id.into(), output: output.into(), failed: false };
    vec![
        Event::Started,
        Event::Thinking("Two open flags. One has a suggestion I can use; the other has nothing to go on yet.".into()),
        call("t1", "list_flags", json!({})),
        call("t2", "read_traces", json!({ "limit": 20 })),
        done("t1", "- flag #1 missing: Nothing on checking the changelog before a release"),
        done("t2", "## update #5 · Orbit · Claude Code"),
        call("t3", "search_notebook", json!({ "query": "changelog" })),
        done("t3", "Nothing matches “changelog”."),
        Event::Text("Nothing on changelogs yet, so I'm adding a page from flag 1's suggestion.".into()),
        call("t4", "write_page", json!({ "title": "Check the changelog before a release", "flags": [1] })),
        done("t4", r#"{"change_id":1,"action":"created"}"#),
        call("t5", "search_notebook", json!({ "query": "appcast" })),
        done("t5", "Nothing matches “appcast”."),
        Event::Text("I added **Check the changelog before a release**, based on flag 1's suggestion: run `scripts/changelog.sh --check` after editing `release-notes/`.\n\nThe appcast flag stays open. Nothing in the notebook or the Feed says how signing works, so I left it for someone who knows.".into()),
        Event::TurnFinished,
    ]
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionEnv {
    pub feeder: PathBuf,
    pub data_dir: PathBuf,
    pub run: RunConfig,
}

impl SessionEnv {
    pub fn detect() -> SessionEnv {
        let feeder = std::env::current_exe().ok().and_then(|exe| curator_helper(&exe)).unwrap_or_else(feeder_binary);
        SessionEnv { feeder, data_dir: data_dir(), run: RunConfig::default() }
    }
}

fn curator_helper(executable: &Path) -> Option<PathBuf> {
    if let Some(helper) = bundled_feeder(executable) {
        return Some(helper);
    }
    let sibling = executable.parent()?.join("feeder");
    sibling.is_file().then_some(sibling)
}

const CODEX_DISABLED_FEATURES: &[&str] = &[
    "shell_tool",
    "unified_exec",
    "apps",
    "browser_use",
    "browser_use_external",
    "in_app_browser",
    "view_image",
    "hooks",
    "plugins",
    "remote_plugin",
    "multi_agent",
    "goals",
    "memories",
    "skill_mcp_dependency_install",
];

const STDERR_CHARS: usize = 400;
const ACP_FRAME_BYTES: u64 = 2 * 1024 * 1024;

type Sink = Box<dyn Fn(Event) + Send + Sync>;

pub struct Session {
    backend: Backend,
    inner: Arc<Inner>,
}

struct Inner {
    backend: Backend,
    mode: SessionMode,
    env: SessionEnv,
    sink: Sink,
    run_id: i64,
    scratch: Scratch,
    child: Mutex<Option<Child>>,
    stdin: Mutex<Option<ChildStdin>>,
    state: Mutex<StreamState>,
    acp: Mutex<acp::State>,
    recording: Mutex<Recorder>,
    send_lock: Mutex<()>,
    last_reply: Mutex<String>,
    claude_busy: AtomicBool,
    stopping: AtomicBool,
    ended: AtomicBool,
}

struct ChildPipes {
    stdin: Option<ChildStdin>,
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
}

type ProcessMonitor = JoinHandle<std::io::Result<Option<ExitStatus>>>;

struct Startup<'a> {
    inner: &'a Arc<Inner>,
    armed: bool,
}

impl Drop for Startup<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.inner.terminate();
            self.inner.end(Some("Curator couldn't start"));
        }
    }
}

fn abandon_run(data_dir: &Path, run_id: i64, error: &Error) {
    let Ok(store) = Store::open(data_dir) else { return };
    let _ = store.finish_gardener_run(run_id, None, Some(error.to_string().as_str()));
}

impl Session {
    pub fn start_curator_chat(
        backend: Backend,
        mut env: SessionEnv,
        scope: Scope,
        mode: SessionMode,
        opening: ChatOpening<'_>,
        sink: impl Fn(Event) + Send + Sync + 'static,
    ) -> Result<Session> {
        env.run.effort = env.run.effort.map(|e| e.trim().to_ascii_lowercase()).filter(|e| !e.is_empty());
        env.run.validate()?;
        if !env.feeder.is_file() {
            return Err(Error::NotFound("Curator couldn't find the Feeder CLI. Reinstall Feeder and try again.".into()));
        }
        let bin = backend.binary().ok_or_else(|| Error::NotFound(format!("{} isn't installed", backend.label())))?;
        let scratch = Scratch::new()?;
        let store = Store::open(&env.data_dir)?;
        let prompt = match opening {
            ChatOpening::Continue { from, message } => crate::chat::continuation_prompt(&store.curator_chat_events(from)?, message),
            _ => opening.prompt().to_string(),
        };
        let run_id = store.claim_curator_run(backend, scope, mode, Some(opening))?;
        let recording = match Recorder::new(store, run_id) {
            Ok(recording) => recording,
            Err(error) => {
                abandon_run(&env.data_dir, run_id, &error);
                return Err(error);
            }
        };
        let inner = Arc::new(Inner {
            backend,
            mode,
            env,
            sink: Box::new(sink),
            run_id,
            scratch,
            child: Mutex::new(None),
            stdin: Mutex::new(None),
            state: Mutex::new(StreamState::default()),
            acp: Mutex::new(acp::State::default()),
            recording: Mutex::new(recording),
            send_lock: Mutex::new(()),
            last_reply: Mutex::new(String::new()),
            claude_busy: AtomicBool::new(backend == Backend::ClaudeCode),
            stopping: AtomicBool::new(false),
            ended: AtomicBool::new(false),
        });
        let worker = Arc::clone(&inner);
        if let Err(e) = std::thread::Builder::new().name("feeder-curator-start".into()).spawn(move || {
            let mut startup = Startup { inner: &worker, armed: true };
            let started = match backend {
                Backend::ClaudeCode => worker.start_claude(&bin).and_then(|()| worker.send_claude(&prompt)),
                Backend::Codex => worker.codex_turn(&bin, &format!("{}\n\n{prompt}", mode.instructions())),
                Backend::OpenCode | Backend::Antigravity => worker.start_acp(&bin, &prompt),
            };
            if let Err(e) = started {
                worker.terminate();
                if !worker.stopping.load(Ordering::Acquire) && !worker.ended.load(Ordering::Acquire) {
                    worker.forward(failure(e.to_string()));
                    worker.end(Some(&e.to_string()));
                }
            }
            startup.armed = false;
        }) {
            inner.end(Some(&e.to_string()));
            return Err(e.into());
        }
        Ok(Session { backend, inner })
    }

    pub fn backend(&self) -> Backend {
        self.backend
    }

    pub fn send(&self, text: &str) -> Result<()> {
        let _send = lock(&self.inner.send_lock);
        if self.inner.stopping.load(Ordering::Acquire) || self.inner.ended.load(Ordering::SeqCst) {
            return Err(Error::Invalid("this Curator session has ended; start a new one".into()));
        }
        let sent = match self.backend {
            Backend::ClaudeCode => {
                if self.inner.claude_busy.swap(true, Ordering::AcqRel) {
                    return Err(Error::Invalid("Curator is still answering".into()));
                }
                if let Err(e) = self.inner.record_user(text) {
                    self.inner.claude_busy.store(false, Ordering::Release);
                    return Err(e);
                }
                let res = self.inner.send_claude(text);
                if res.is_err() {
                    self.inner.claude_busy.store(false, Ordering::Release);
                }
                res
            }
            Backend::Codex => {
                if lock(&self.inner.child).is_some() {
                    return Err(Error::Invalid("Curator is still answering".into()));
                }
                let bin = self.backend.binary().ok_or_else(|| Error::NotFound(format!("{} isn't installed", self.backend.label())))?;
                self.inner.record_user(text)?;
                self.inner.codex_turn(&bin, text)
            }
            Backend::OpenCode | Backend::Antigravity => {
                if !lock(&self.inner.acp).ready() {
                    return Err(Error::Invalid("Curator is still connecting or answering".into()));
                }
                self.inner.record_user(text)?;
                let prompt = lock(&self.inner.acp).prompt(text)?;
                self.inner.send_acp(&prompt)
            }
        };
        if let Err(e) = &sent {
            self.inner.record_event(&Event::Failed(e.to_string()));
        }
        sent
    }

    pub fn run_id(&self) -> i64 {
        self.inner.run_id
    }

    pub fn stop(&self) {
        self.inner.stopping.store(true, Ordering::Release);
        self.inner.terminate();
        self.inner.end(None);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Inner {
    fn start_acp(self: &Arc<Self>, bin: &Path, opening: &str) -> Result<()> {
        let helper = std::fs::canonicalize(&self.env.feeder)?;
        let data_dir = std::fs::canonicalize(&self.env.data_dir)?;
        let server = json!({
            "name": "feeder", "command": helper, "args": ["mcp", "--gardener", "--gardener-run", self.run_id.to_string()],
            "env": [{ "name": "FEEDER_HOME", "value": data_dir }],
        });
        let mut probe = profile::command(self.backend, bin, &self.env.data_dir)?;
        probe.arg("--version");
        let (pipes, monitor) = self.spawn_provider(probe, false, Some(Duration::from_secs(5)))?;
        drop(pipes.stdin);
        let probe_err = pipes.stderr.map(|mut stderr| {
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut stderr, &mut std::io::sink());
            })
        });
        let mut version = String::new();
        pipes.stdout.ok_or_else(|| Error::Invalid("The provider has no version output".into()))?.take(512).read_to_string(&mut version)?;
        let status = process_status(monitor)?;
        if let Some(t) = probe_err {
            let _ = t.join();
        }
        acp::check_version(self.backend, status, &version)?;
        let cmd = acp::command(self.backend, bin, &self.env.data_dir, self.scratch.path(), self.mode, &server, &self.env.run)?;
        match self.backend {
            Backend::Antigravity => {
                let mut acp = lock(&self.acp);
                acp.model = prefs::antigravity_model(&self.env.run);
                if acp.model.is_none() {
                    acp.effort = self.env.run.effort.clone();
                }
            }
            Backend::OpenCode => {
                let mut acp = lock(&self.acp);
                acp.model = self.env.run.model.clone();
                acp.effort = self.env.run.effort.clone();
            }
            _ => {}
        }
        let servers = json!([]);
        let (pipes, monitor) = self.spawn_provider(cmd, true, None)?;
        let stdout = pipes.stdout.ok_or_else(|| Error::Invalid("The provider has no ACP output".into()))?;
        let opening = opening.to_string();
        let inner = Arc::clone(self);
        let worker = std::thread::Builder::new().name("feeder-curator-acp".into()).spawn(move || {
            let errors = pipes.stderr.map(|stderr| std::thread::spawn(move || stderr_tail(stderr)));
            let outcome = inner.read_acp(BufReader::new(stdout), &servers, &opening);
            inner.terminate();
            let _ = process_status(monitor);
            let stderr = errors.and_then(|t| t.join().ok()).unwrap_or_default();
            if let Err(e) = outcome
                && !inner.stopping.load(Ordering::Acquire)
            {
                let error = acp_error_message(&e, &stderr);
                inner.forward(failure(error.clone()));
                inner.end(Some(&error));
            }
        });
        if let Err(error) = worker {
            self.terminate();
            return Err(error.into());
        }
        self.send_acp(&acp::State::initialize())
    }

    fn send_acp(&self, message: &Value) -> Result<()> {
        let mut stdin = lock(&self.stdin);
        let pipe = stdin.as_mut().ok_or_else(|| Error::Invalid("The provider has exited".into()))?;
        writeln!(pipe, "{message}")?;
        pipe.flush()?;
        Ok(())
    }

    fn read_acp(&self, mut stdout: impl BufRead, servers: &Value, opening: &str) -> Result<()> {
        let mut line = String::new();
        while !self.ended.load(Ordering::Acquire) {
            line.clear();
            let len = (&mut stdout).take(ACP_FRAME_BYTES + 1).read_line(&mut line)?;
            if len == 0 {
                return Err(Error::Invalid(format!("{} closed the Curator session", self.backend.label())));
            }
            if u64::try_from(len).unwrap_or(u64::MAX) > ACP_FRAME_BYTES {
                return Err(Error::Invalid("An ACP message exceeded the Curator size limit".into()));
            }
            if line.trim().is_empty() {
                continue;
            }
            let message = serde_json::from_str(&line).map_err(|_| Error::Invalid("The provider returned an invalid ACP message".into()))?;
            let actions = lock(&self.acp).receive(&message, self.mode, self.scratch.path(), servers, opening)?;
            for action in actions {
                match action {
                    AcpAction::Send(message) => self.send_acp(&message)?,
                    AcpAction::Emit(event) => self.forward(event),
                }
            }
        }
        Ok(())
    }

    fn record_user(&self, text: &str) -> Result<()> {
        let mut recording = lock(&self.recording);
        if self.stopping.load(Ordering::Acquire) || self.ended.load(Ordering::SeqCst) {
            return Err(Error::Invalid("this Curator session has ended".into()));
        }
        recording.record(StoredEvent::You(text.to_string()))?;
        lock(&self.last_reply).clear();
        Ok(())
    }

    fn start_claude(self: &Arc<Self>, bin: &Path) -> Result<()> {
        let helper = resolve_path(&self.env.feeder)?;
        let data_dir = resolve_path(&self.env.data_dir)?;
        let config = json!({ "mcpServers": { "feeder": {
            "command": helper,
            "args": ["mcp", "--gardener", "--gardener-run", &self.run_id.to_string()],
            "env": { "FEEDER_HOME": data_dir },
        } } });
        let config_path = self.scratch.path().join("mcp.json");
        std::fs::write(&config_path, config.to_string())?;
        let mut cmd = profile::command(self.backend, bin, &self.env.data_dir)?;
        cmd.current_dir(self.scratch.path())
            .args(["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--include-partial-messages"])
            .args(["--restricted", "--tools", "", "--strict-mcp-config", "--allowedTools", "mcp__feeder", "--setting-sources", ""])
            .args(["--settings", r#"{"disableAllHooks":true}"#])
            .args(["--no-session-persistence", "--append-system-prompt", self.mode.instructions()])
            .arg("--mcp-config")
            .arg(&config_path);
        if let Some(model) = &self.env.run.model {
            cmd.args(["--model", model]);
        }
        if let Some(effort) = &self.env.run.effort {
            cmd.args(["--effort", effort]);
        }
        let (pipes, monitor) = self.spawn_provider(cmd, true, None)?;
        self.watch(pipes, monitor, claude_line)
    }

    fn send_claude(&self, text: &str) -> Result<()> {
        let line = json!({ "type": "user", "message": { "role": "user", "content": text } });
        let mut stdin = lock(&self.stdin);
        let pipe = stdin.as_mut().ok_or_else(|| Error::Invalid("Claude Code has exited".into()))?;
        writeln!(pipe, "{line}")?;
        pipe.flush()?;
        Ok(())
    }

    fn codex_turn(self: &Arc<Self>, bin: &Path, text: &str) -> Result<()> {
        let helper = resolve_path(&self.env.feeder)?;
        let data_dir = resolve_path(&self.env.data_dir)?;
        let thread = lock(&self.state).thread_id.clone();
        let mut cmd = profile::command(self.backend, bin, &self.env.data_dir)?;
        cmd.current_dir(self.scratch.path()).arg("exec");
        if let Some(thread) = &thread {
            cmd.args(["resume", thread]);
        }
        cmd.args(["--json", "--skip-git-repo-check", "--ignore-user-config"]);
        for &feature in CODEX_DISABLED_FEATURES {
            cmd.args(["--disable", feature]);
        }
        let server = format!(
            "mcp_servers={{feeder={{command={},args=[\"mcp\",\"--gardener\",\"--gardener-run\",\"{}\"],env={{FEEDER_HOME={}}},default_tools_approval_mode=\"approve\"}}}}",
            toml_string(&helper.to_string_lossy()),
            self.run_id,
            toml_string(&data_dir.to_string_lossy()),
        );
        cmd.args([
            "-c",
            &server,
            "-c",
            "web_search=\"disabled\"",
            "-c",
            "sandbox_mode=\"read-only\"",
            "-c",
            "approval_policy=\"never\"",
            "-c",
            "model_reasoning_summary=\"auto\"",
        ]);
        if let Some(model) = &self.env.run.model {
            cmd.args(["-m", model]);
        }
        if let Some(effort) = &self.env.run.effort {
            cmd.args(["-c", &format!("model_reasoning_effort={}", toml_string(effort))]);
        }
        cmd.arg("-");
        let (mut pipes, monitor) = self.spawn_provider(cmd, false, None)?;
        let mut stdin = pipes.stdin.take().ok_or_else(|| Error::Invalid("Codex has no input".into()))?;
        self.watch(pipes, monitor, codex_line)?;
        stdin.write_all(text.as_bytes())?;
        Ok(())
    }

    fn watch(self: &Arc<Self>, pipes: ChildPipes, monitor: ProcessMonitor, parse: fn(&str, &mut StreamState) -> Vec<Event>) -> Result<()> {
        let inner = Arc::clone(self);
        let spawned = std::thread::Builder::new().name("feeder-gardener-stream".into()).spawn(move || {
            let errors = pipes.stderr.map(|e| std::thread::spawn(move || stderr_tail(e)));
            let mut turn_done = false;
            let mut stream_error: Option<String> = None;
            let mut needs_sign_in = false;
            if let Some(out) = pipes.stdout {
                let mut reader = BufReader::new(out);
                let mut buf = Vec::new();
                loop {
                    buf.clear();
                    let Ok(n) = (&mut reader).take(ACP_FRAME_BYTES + 1).read_until(b'\n', &mut buf) else { break };
                    if n == 0 {
                        break;
                    }
                    if u64::try_from(n).unwrap_or(u64::MAX) > ACP_FRAME_BYTES {
                        let msg = "A provider message exceeded the Curator size limit".to_string();
                        stream_error = Some(msg.clone());
                        inner.claude_busy.store(false, Ordering::Release);
                        inner.forward(Event::Failed(msg));
                        break;
                    }
                    while matches!(buf.last(), Some(b'\n' | b'\r')) {
                        buf.pop();
                    }
                    let line = String::from_utf8_lossy(&buf);
                    let events = parse(&line, &mut lock(&inner.state));
                    for event in events {
                        match &event {
                            Event::TurnFinished => {
                                turn_done = true;
                                inner.claude_busy.store(false, Ordering::Release);
                                if inner.backend == Backend::Codex {
                                    continue;
                                }
                            }
                            Event::Failed(why) => {
                                stream_error = Some(why.clone());
                                inner.claude_busy.store(false, Ordering::Release);
                            }
                            Event::NeedsSignIn => {
                                needs_sign_in = true;
                                inner.claude_busy.store(false, Ordering::Release);
                            }
                            _ => {}
                        }
                        inner.forward(event);
                    }
                }
            }
            let status = process_status(monitor);
            let stderr = errors.and_then(|t| t.join().ok()).unwrap_or_default();
            if inner.stopping.load(Ordering::Acquire) || inner.ended.load(Ordering::SeqCst) {
                return;
            }
            let crashed = !status.is_ok_and(|status| status.is_some_and(|s| s.success()));
            let already_reported = needs_sign_in || stream_error.is_some();
            let error = stream_end_error(inner.backend, crashed, turn_done, needs_sign_in, stream_error, &stderr);
            match inner.backend {
                Backend::ClaudeCode => {
                    if !already_reported && let Some(why) = &error {
                        inner.forward(failure(why.clone()));
                    }
                    inner.end(error.as_deref());
                }
                Backend::Codex => match &error {
                    Some(why) => {
                        if !already_reported {
                            inner.forward(failure(why.clone()));
                        }
                        inner.end(Some(why.as_str()));
                    }
                    None => inner.forward(Event::TurnFinished),
                },
                Backend::OpenCode | Backend::Antigravity => unreachable!("ACP has its own transport"),
            }
        });
        if let Err(e) = spawned {
            self.terminate();
            return Err(e.into());
        }
        Ok(())
    }

    fn forward(&self, event: Event) {
        if self.record_event(&event) {
            (self.sink)(event);
        }
    }

    fn record_event(&self, event: &Event) -> bool {
        let mut recording = lock(&self.recording);
        if self.stopping.load(Ordering::Acquire) || self.ended.load(Ordering::SeqCst) {
            return false;
        }
        match event {
            Event::Text(piece) => lock(&self.last_reply).push_str(piece),
            Event::ToolStarted(_) => lock(&self.last_reply).clear(),
            _ => {}
        }
        if recording.record(StoredEvent::Event(event.clone())).is_err() && !recording.warned() {
            recording.mark_warned();
            drop(recording);
            (self.sink)(Event::Failed("couldn't save the full Curator chat".into()));
        }
        true
    }

    fn spawn_provider(
        self: &Arc<Self>,
        mut cmd: Command,
        keep_stdin: bool,
        timeout: Option<Duration>,
    ) -> Result<(ChildPipes, ProcessMonitor)> {
        let mut slot = lock(&self.child);
        if self.stopping.load(Ordering::Acquire) || self.ended.load(Ordering::Acquire) || slot.is_some() {
            return Err(Error::Invalid("Curator cannot start another provider process".into()));
        }
        let mut child = cmd.process_group(0).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        let mut pipes = ChildPipes { stdin: child.stdin.take(), stdout: child.stdout.take(), stderr: child.stderr.take() };
        if keep_stdin {
            *lock(&self.stdin) = pipes.stdin.take();
        }
        let id = child.id();
        *slot = Some(child);
        let inner = Arc::clone(self);
        let monitor = std::thread::Builder::new().name("feeder-curator-process".into()).spawn(move || inner.monitor(id, timeout));
        match monitor {
            Ok(monitor) => Ok((pipes, monitor)),
            Err(error) => {
                drop(slot);
                self.terminate();
                Err(error.into())
            }
        }
    }

    fn monitor(&self, id: u32, timeout: Option<Duration>) -> std::io::Result<Option<ExitStatus>> {
        let Some(limit) = timeout else {
            loop {
                match feeder_core::process::wait_for_exit(id) {
                    Ok(()) => break,
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {
                        if self.stopping.load(Ordering::Acquire) {
                            return Ok(None);
                        }
                    }
                    Err(error) if error.raw_os_error() == Some(libc::ECHILD) => return Ok(None),
                    Err(error) => return Err(error),
                }
            }
            let mut slot = lock(&self.child);
            let Some(child) = slot.as_mut().filter(|child| child.id() == id) else { return Ok(None) };
            let status = feeder_core::process::terminate_group(child);
            *slot = None;
            return status.map(Some);
        };
        let started = Instant::now();
        loop {
            {
                let mut slot = lock(&self.child);
                let Some(child) = slot.as_mut().filter(|child| child.id() == id) else { return Ok(None) };
                if started.elapsed() >= limit {
                    let _ = feeder_core::process::terminate_group(child);
                    *slot = None;
                    return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "provider startup timed out"));
                }
                if feeder_core::process::has_exited(id)? {
                    let status = feeder_core::process::terminate_group(child);
                    *slot = None;
                    return status.map(Some);
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn terminate(&self) {
        {
            let mut slot = lock(&self.child);
            if let Some(child) = slot.as_mut() {
                let _ = feeder_core::process::terminate_group(child);
                *slot = None;
            }
        }
        *lock(&self.stdin) = None;
    }

    fn end(&self, error: Option<&str>) {
        if self.ended.swap(true, Ordering::SeqCst) {
            return;
        }
        let _ = std::fs::remove_dir_all(self.scratch.path());
        let failed = {
            let mut recording = lock(&self.recording);
            let summary = lock(&self.last_reply);
            recording.finish((self.mode == SessionMode::Review).then_some(summary.as_str()), error).is_err()
        };
        if failed {
            (self.sink)(Event::Failed("couldn't finish saving the Curator chat".into()));
        }
        (self.sink)(Event::Ended);
    }
}

fn process_status(monitor: ProcessMonitor) -> std::io::Result<Option<ExitStatus>> {
    monitor.join().map_err(|_| std::io::Error::other("provider monitor stopped unexpectedly"))?
}

fn stderr_tail(mut reader: impl Read) -> String {
    let mut tail = Vec::new();
    let mut chunk = [0; 1024];
    while let Ok(count) = reader.read(&mut chunk) {
        if count == 0 {
            break;
        }
        tail.extend_from_slice(&chunk[..count]);
        tail.drain(..tail.len().saturating_sub(STDERR_CHARS * 4));
    }
    String::from_utf8_lossy(&tail).into_owned()
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().expect("gardener session lock poisoned")
}

fn resolve_path(path: &Path) -> std::io::Result<PathBuf> {
    std::fs::canonicalize(path).or_else(|_| std::path::absolute(path))
}

fn acp_error_message(err: &Error, stderr: &str) -> String {
    let message = err.to_string();
    let generic = message == "The provider returned an invalid ACP message" || message.ends_with(" closed the Curator session");
    if generic && let Some(detail) = non_empty_last_lines(stderr) {
        return detail;
    }
    message
}

fn non_empty_last_lines(stderr: &str) -> Option<String> {
    let tail: Vec<&str> = stderr.lines().filter(|l| !l.trim().is_empty()).rev().take(3).collect();
    let text = tail.into_iter().rev().collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then(|| clip(&text, STDERR_CHARS))
}

fn last_lines(stderr: &str) -> String {
    non_empty_last_lines(stderr).unwrap_or_else(|| "the CLI stopped unexpectedly".into())
}

fn stream_end_error(
    backend: Backend,
    crashed: bool,
    turn_done: bool,
    needs_sign_in: bool,
    stream_error: Option<String>,
    stderr: &str,
) -> Option<String> {
    if needs_sign_in {
        return Some(format!("{} isn't signed in", backend.label()));
    }
    if let Some(why) = stream_error {
        return Some(why);
    }
    if crashed {
        return Some(last_lines(stderr));
    }
    (!turn_done).then(|| format!("{} exited before finishing its answer", backend.label()))
}

struct Scratch(PathBuf);

const SCRATCH_PREFIX: &str = "feeder-gardener-";

impl Scratch {
    fn new() -> Result<Scratch> {
        sweep_orphans();
        let dir = std::env::temp_dir().join(format!("{SCRATCH_PREFIX}{}-{}", std::process::id(), fastrand::u32(..)));
        std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
        Ok(Scratch(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

fn sweep_orphans() {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let owner = name.to_str().and_then(|n| n.strip_prefix(SCRATCH_PREFIX)).and_then(|rest| rest.split('-').next()?.parse::<i64>().ok());
        if owner.is_some_and(|pid| !feeder_core::process::is_alive(pid)) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Session>();
};

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use feeder_core::gardener::RunStatus;

    use super::*;

    fn claimed_run(tag: &str) -> (Scratch, Store, i64) {
        let scratch = Scratch::new().unwrap();
        let store = Store::open(scratch.path()).unwrap();
        crate::migrate(&store).unwrap();
        let run_id =
            store.claim_curator_run(Backend::ClaudeCode, Scope::Notebook, SessionMode::Ask, Some(ChatOpening::Message(tag))).unwrap();
        (scratch, store, run_id)
    }

    fn inner_for(scratch: &Scratch, run_id: i64, ended: Arc<AtomicUsize>) -> Arc<Inner> {
        let store = Store::open(scratch.path()).unwrap();
        Arc::new(Inner {
            backend: Backend::ClaudeCode,
            mode: SessionMode::Ask,
            env: SessionEnv { feeder: PathBuf::from("/usr/bin/true"), data_dir: scratch.path().to_path_buf(), run: RunConfig::default() },
            sink: Box::new(move |event| {
                if matches!(event, Event::Ended) {
                    ended.fetch_add(1, Ordering::SeqCst);
                }
            }),
            run_id,
            scratch: Scratch::new().unwrap(),
            child: Mutex::new(None),
            stdin: Mutex::new(None),
            state: Mutex::new(StreamState::default()),
            acp: Mutex::new(acp::State::default()),
            recording: Mutex::new(Recorder::new(store, run_id).unwrap()),
            send_lock: Mutex::new(()),
            last_reply: Mutex::new(String::new()),
            claude_busy: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
            ended: AtomicBool::new(false),
        })
    }

    fn claim(store: &Store) -> Result<i64> {
        store.claim_curator_run(Backend::ClaudeCode, Scope::Notebook, SessionMode::Ask, None)
    }

    #[test]
    fn curator_uses_the_bundled_cli_even_when_the_app_matches_the_sibling_name() {
        let scratch = Scratch::new().unwrap();
        let contents = scratch.path().join("Feeder.app/Contents");
        let macos = contents.join("MacOS");
        let helpers = contents.join("Helpers");
        std::fs::create_dir_all(&macos).unwrap();
        std::fs::create_dir(&helpers).unwrap();
        let app = macos.join("Feeder");
        let cli = helpers.join("feeder");
        std::fs::write(&app, b"App").unwrap();
        if !macos.join("feeder").exists() {
            std::os::unix::fs::symlink(&app, macos.join("feeder")).unwrap();
        }
        std::fs::write(&cli, b"CLI").unwrap();
        assert_eq!(curator_helper(&app), Some(cli.clone()));
        std::fs::remove_file(&cli).unwrap();
        assert_eq!(curator_helper(&app), Some(cli));
    }

    #[test]
    fn curator_uses_the_debug_cli_beside_an_unbundled_app() {
        let scratch = Scratch::new().unwrap();
        let app = scratch.path().join("feeder-app");
        let cli = scratch.path().join("feeder");
        std::fs::write(&cli, b"CLI").unwrap();
        assert_eq!(curator_helper(&app), Some(cli));
    }

    #[test]
    fn toml_paths_quote_without_leaking_control_characters() {
        assert_eq!(toml_string(r#"/Users/a "b"\c"#), r#"'/Users/a "b"\c'"#);
        assert_eq!(toml_string("a'b"), r#""a'b""#);
        let newline = toml_string("a\nb");
        assert_eq!(newline, r#""a\nb""#);
        assert!(!newline.contains('\n'));
    }

    #[test]
    fn stderr_tails_are_short_and_never_empty() {
        assert_eq!(last_lines(""), "the CLI stopped unexpectedly");
        assert_eq!(last_lines("one\n\ntwo\nthree\nfour\n"), "two three four");
        let output = format!("{}\nlast diagnostic", "x".repeat(16_384));
        let tail = stderr_tail(output.as_bytes());
        assert!(tail.len() <= STDERR_CHARS * 4);
        assert!(tail.ends_with("last diagnostic"));
    }

    #[test]
    fn a_clean_exit_before_the_turn_ends_fails_the_run_for_both_backends() {
        let cases = [
            (Backend::ClaudeCode, false, true, false, None, "", None),
            (Backend::Codex, false, true, false, None, "", None),
            (Backend::ClaudeCode, false, false, false, None, "", Some("Claude Code exited before finishing its answer")),
            (Backend::Codex, false, false, false, None, "", Some("Codex exited before finishing its answer")),
            (Backend::ClaudeCode, true, false, false, None, "boom\nlast line", Some("boom last line")),
            (Backend::Codex, true, false, false, None, "", Some("the CLI stopped unexpectedly")),
            (Backend::Codex, false, false, true, None, "", Some("Codex isn't signed in")),
            (Backend::ClaudeCode, true, false, false, Some("The provider stopped".into()), "boom", Some("The provider stopped")),
            (Backend::ClaudeCode, false, false, true, Some("The provider stopped".into()), "", Some("Claude Code isn't signed in")),
        ];
        for (backend, crashed, turn_done, needs_sign_in, stream_error, stderr, expected) in cases {
            assert_eq!(
                stream_end_error(backend, crashed, turn_done, needs_sign_in, stream_error, stderr).as_deref(),
                expected,
                "{backend:?} crashed={crashed} turn_done={turn_done} needs_sign_in={needs_sign_in}"
            );
        }
    }

    #[test]
    fn a_startup_guard_closes_a_run_that_never_started() {
        let (scratch, store, run_id) = claimed_run("guard");
        let ended = Arc::new(AtomicUsize::new(0));
        let inner = inner_for(&scratch, run_id, Arc::clone(&ended));
        drop(Startup { inner: &inner, armed: true });
        assert_eq!(ended.load(Ordering::SeqCst), 1);
        assert_eq!(store.gardener_run(run_id).unwrap().unwrap().status, RunStatus::Failed);
        assert_eq!(claim(&store).unwrap(), run_id + 1);
    }

    #[test]
    fn a_disarmed_startup_guard_leaves_the_run_running() {
        let (scratch, store, run_id) = claimed_run("disarmed");
        let ended = Arc::new(AtomicUsize::new(0));
        let inner = inner_for(&scratch, run_id, Arc::clone(&ended));
        drop(Startup { inner: &inner, armed: false });
        assert_eq!(ended.load(Ordering::SeqCst), 0);
        assert_eq!(store.gardener_run(run_id).unwrap().unwrap().status, RunStatus::Running);
        assert!(claim(&store).is_err());
    }

    #[test]
    fn a_run_abandoned_before_it_starts_can_be_claimed_again() {
        let (scratch, store, run_id) = claimed_run("abandon");
        assert!(claim(&store).is_err());
        abandon_run(scratch.path(), run_id, &Error::Invalid("the chat recorder couldn't open".into()));
        let run = store.gardener_run(run_id).unwrap().unwrap();
        assert_eq!(run.status, RunStatus::Failed);
        assert!(run.error.is_some_and(|error| error.contains("recorder")));
        assert_eq!(claim(&store).unwrap(), run_id + 1);
    }

    #[test]
    fn acp_error_surfaces_stderr_for_generic_transport_failures() {
        let invalid = Error::Invalid("The provider returned an invalid ACP message".into());
        assert_eq!(acp_error_message(&invalid, "ERROR\nUnrecognized flag: --standalone\n"), "ERROR Unrecognized flag: --standalone");
        assert_eq!(acp_error_message(&invalid, "   \n"), "The provider returned an invalid ACP message");
        let closed = Error::Invalid("OpenCode closed the Curator session".into());
        assert_eq!(acp_error_message(&closed, "401 Unauthorized\n"), "401 Unauthorized");
        let specific = Error::Invalid("Unknown model ID: bad".into());
        assert_eq!(acp_error_message(&specific, "noisy debug log\n"), "Unknown model ID: bad");
    }
}
