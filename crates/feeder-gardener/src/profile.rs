use std::io::{self, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use feeder_core::gardener::Backend;
use feeder_core::{Error, Result};

pub(super) fn command(backend: Backend, binary: &Path, data: &Path) -> Result<Command> {
    let profile = profile_dir(backend, data)?;
    let mut cmd = Command::new(binary);
    cmd.env_clear().current_dir(&profile);

    cmd.env("HOME", dirs::home_dir().unwrap_or_else(|| profile.clone()));
    cmd.env("PATH", feeder_core::path::search_path_env(binary.parent()));

    for var in [
        "LANG",
        "LC_ALL",
        "TERM",
        "USER",
        "LOGNAME",
        "TMPDIR",
        "HTTPS_PROXY",
        "HTTP_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
        "https_proxy",
        "http_proxy",
        "all_proxy",
        "no_proxy",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "NODE_EXTRA_CA_CERTS",
    ] {
        if let Some(value) = std::env::var_os(var) {
            cmd.env(var, value);
        }
    }
    Ok(cmd)
}

pub(super) fn gemini_dir(data: &Path) -> Result<PathBuf> {
    let dir = profile_dir(Backend::Antigravity, data)?.join(".gemini");
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    Ok(dir)
}

pub(super) fn add_antigravity_gemini_dir(cmd: &mut Command, data: &Path) -> Result<()> {
    cmd.arg("--gemini-dir").arg(gemini_dir(data)?);
    Ok(())
}

pub(super) fn profile_dir(backend: Backend, data: &Path) -> Result<PathBuf> {
    let path = std::path::absolute(data)?.join("curator-profiles").join(backend.as_str());
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&path)?;
    Ok(path)
}

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = feeder_core::process::terminate_group(&mut self.0);
    }
}

pub(super) fn codex_rpc(bin: &Path, data_dir: &Path, method: &str, timeout: Duration, max_line: u64, thread_name: &str) -> Result<Value> {
    let mut cmd = command(Backend::Codex, bin, data_dir)?;
    cmd.args(["app-server", "--listen", "stdio://"]);
    let mut guard = ChildGuard(cmd.process_group(0).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?);
    let mut input = guard.0.stdin.take().ok_or_else(|| Error::Invalid("Missing Codex input".into()))?;
    let output = guard.0.stdout.take().ok_or_else(|| Error::Invalid("Missing Codex output".into()))?;
    let (tx, rx) = mpsc::sync_channel(16);
    feeder_core::process::forward_lines(output, max_line, thread_name, move |line| match serde_json::from_slice::<Value>(line) {
        Ok(message) => tx.send(message).is_ok(),
        Err(_) => true,
    })?;

    let deadline = Instant::now() + timeout;
    writeln!(
        input,
        "{}",
        json!({
            "id": 1,
            "method": "initialize",
            "params": { "clientInfo": { "name": "feeder", "title": "Feeder", "version": env!("CARGO_PKG_VERSION") } }
        })
    )?;
    input.flush()?;

    let mut initialized = false;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(Error::Io(io::Error::new(io::ErrorKind::TimedOut, "Codex request timed out")));
        }
        let message = match rx.recv_timeout(remaining.min(Duration::from_millis(80))) {
            Ok(message) => message,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return Err(Error::Invalid("Codex closed the connection".into())),
        };
        match message["id"].as_u64() {
            Some(1) if !initialized && message.get("result").is_some() => {
                initialized = true;
                writeln!(input, "{}", json!({ "method": "initialized" }))?;
                writeln!(input, "{}", json!({ "id": 2, "method": method, "params": {} }))?;
                input.flush()?;
            }
            Some(2) if message.get("result").is_some() => return Ok(message["result"].clone()),
            Some(1 | 2) => return Err(Error::Invalid("Codex rejected the request".into())),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use serde_json::json;

    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("feeder-gardener-profile-{tag}-{}-{}", std::process::id(), fastrand::u32(..)));
            std::fs::create_dir_all(&dir).expect("temp dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn fake_server(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write fake server");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("make the fake server executable");
        path
    }

    fn request(server: &Path, data: &Path, method: &str, timeout: Duration, max_line: u64) -> Result<Value> {
        codex_rpc(server, data, method, timeout, max_line, "feeder-test-codex")
    }

    #[test]
    fn codex_rpc_sends_initialize_then_the_request_and_returns_its_result() {
        let t = TempDir::new("framing");
        let log = t.path().join("requests.log");
        let body = r#"
read -r initialize
printf '%s\n' "$initialize" >> 'LOG_PATH'
printf '%s\n' '{"id":1,"result":{"stage":"initialized"}}'
read -r notified
printf '%s\n' "$notified" >> 'LOG_PATH'
read -r requested
printf '%s\n' "$requested" >> 'LOG_PATH'
printf '%s\n' '{"id":2,"result":{"stage":"answered","items":[{"id":"glm"}]}}'
sleep 30
"#
        .replace("LOG_PATH", &log.display().to_string());
        let server = fake_server(t.path(), "codex", &body);
        let result = request(&server, t.path(), "account/read", Duration::from_secs(5), 128 * 1024).expect("round trip");
        assert_eq!(result, json!({ "stage": "answered", "items": [{ "id": "glm" }] }));
        let sent: Vec<Value> = std::fs::read_to_string(&log)
            .expect("read the requests")
            .lines()
            .map(|line| serde_json::from_str(line).expect("request is JSON"))
            .collect();
        assert_eq!(sent.len(), 3);
        assert_eq!(
            sent[0],
            json!({
                "id": 1,
                "method": "initialize",
                "params": { "clientInfo": { "name": "feeder", "title": "Feeder", "version": env!("CARGO_PKG_VERSION") } }
            })
        );
        assert_eq!(sent[1], json!({ "method": "initialized" }));
        assert_eq!(sent[2], json!({ "id": 2, "method": "account/read", "params": {} }));
    }

    #[test]
    fn codex_rpc_ignores_non_json_lines_and_responses_for_other_ids() {
        let t = TempDir::new("noise");
        let body = r#"
printf '%s\n' 'starting the app server'
printf '%s\n' '{"id":7,"result":{"ignored":true}}'
printf '%s\n' '{"id":1,"result":{"stage":"initialized"}}'
printf '%s\n' '{"id":2,"result":{"stage":"answered"}}'
sleep 30
"#;
        let server = fake_server(t.path(), "noisy", body);
        let result = request(&server, t.path(), "model/list", Duration::from_secs(5), 128 * 1024).expect("ignores noise");
        assert_eq!(result, json!({ "stage": "answered" }));
    }

    #[test]
    fn codex_rpc_reports_a_rejected_initialize_or_request() {
        let t = TempDir::new("reject");
        let rejecting_initialize = fake_server(
            t.path(),
            "reject-initialize",
            r#"
printf '%s\n' '{"id":1,"error":{"message":"unauthorized"}}'
sleep 30
"#,
        );
        let error =
            request(&rejecting_initialize, t.path(), "account/read", Duration::from_secs(5), 128 * 1024).expect_err("initialize rejected");
        assert!(matches!(&error, Error::Invalid(reason) if reason == "Codex rejected the request"));

        let rejecting_request = fake_server(
            t.path(),
            "reject-request",
            r#"
read -r initialize
printf '%s\n' '{"id":1,"result":{"stage":"initialized"}}'
read -r notified
read -r requested
printf '%s\n' '{"id":2,"error":{"message":"unknown method"}}'
sleep 30
"#,
        );
        let error = request(&rejecting_request, t.path(), "model/list", Duration::from_secs(5), 128 * 1024).expect_err("request rejected");
        assert!(matches!(&error, Error::Invalid(reason) if reason == "Codex rejected the request"));
    }

    #[test]
    fn codex_rpc_reports_a_server_that_closes_without_answering() {
        let t = TempDir::new("closed");
        let server = fake_server(t.path(), "closes", "read -r initialize\nexit 0");
        let error = request(&server, t.path(), "account/read", Duration::from_secs(5), 128 * 1024).expect_err("no answer");
        assert!(matches!(&error, Error::Invalid(reason) if reason == "Codex closed the connection"));
    }

    #[test]
    fn codex_rpc_stops_reading_a_line_longer_than_its_cap() {
        let t = TempDir::new("line-cap");
        let long_line = format!(r#"{{"id":1,"padding":"{}"}}"#, "a".repeat(200));
        let body = format!("printf '%s\\n' '{long_line}'\nsleep 30");
        let server = fake_server(t.path(), "long-line", &body);
        let error = request(&server, t.path(), "account/read", Duration::from_secs(5), 64).expect_err("line cap closes the channel");
        assert!(matches!(&error, Error::Invalid(reason) if reason == "Codex closed the connection"));
    }

    #[test]
    fn codex_rpc_times_out_when_the_server_stays_silent() {
        let t = TempDir::new("timeout");
        let server = fake_server(t.path(), "silent", "sleep 30");
        let started = Instant::now();
        let error = request(&server, t.path(), "account/read", Duration::from_millis(200), 128 * 1024).expect_err("silent server");
        assert!(matches!(&error, Error::Io(e) if e.kind() == io::ErrorKind::TimedOut));
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn each_backend_gets_a_private_profile_directory() {
        let t = TempDir::new("dirs");
        let codex = profile_dir(Backend::Codex, t.path()).expect("codex profile");
        let claude = profile_dir(Backend::ClaudeCode, t.path()).expect("claude profile");
        assert_eq!(codex.file_name().and_then(|name| name.to_str()), Some("codex"));
        assert_eq!(claude.file_name().and_then(|name| name.to_str()), Some("claude"));
        assert_ne!(codex, claude);
        for dir in [&codex, &claude] {
            assert!(dir.is_dir());
            assert_eq!(std::fs::metadata(dir).expect("metadata").permissions().mode() & 0o777, 0o700);
        }
        let gemini = gemini_dir(t.path()).expect("gemini profile");
        assert_eq!(gemini.file_name().and_then(|name| name.to_str()), Some(".gemini"));
        assert_eq!(std::fs::metadata(&gemini).expect("metadata").permissions().mode() & 0o777, 0o700);
    }
}
