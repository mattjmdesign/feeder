use std::fmt::Write as _;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

const HEX_NOT_INSTALLED: &str = "Hex isn’t installed. Get it from github.com/anomalyco/hex, then try again.";
const HEX_NOT_RUNNING: &str = "Open Hex and enable its local API, then try again.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Endpoint {
    port: u16,
    token: String,
    api_version: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Recording {
    id: u64,
    owner_token: String,
}

pub enum Capture {
    Finish,
    Cancel,
}

pub enum Outcome {
    Cancelled,
    Transcript(String),
}

fn config_hint(applications: &Path, home: &Path) -> &'static str {
    if applications.join("Hex.app").is_dir() || home.join("Applications/Hex.app").is_dir() { HEX_NOT_RUNNING } else { HEX_NOT_INSTALLED }
}

impl Endpoint {
    fn connect() -> Result<Self, String> {
        let home = std::env::home_dir().ok_or("Couldn’t locate your home folder.")?;
        let bytes = std::fs::read(home.join("Library/Application Support/hex/local-api.json"))
            .map_err(|_| config_hint(Path::new("/Applications"), &home))?;
        let endpoint: Self = serde_json::from_slice(&bytes).map_err(|_| "Hex returned an invalid local API configuration.")?;
        if endpoint.api_version != "2" || endpoint.port == 0 {
            return Err("Update Hex to a version that supports local recording.".into());
        }
        Ok(endpoint)
    }

    fn request(&self, method: &str, path: &str, owner: Option<&str>, body: Option<&str>, timeout: &str) -> Result<Value, String> {
        let mut config = format!("header = \"Authorization: Bearer {}\"\n", credential(&self.token)?);
        if let Some(owner) = owner {
            let _ = writeln!(config, "header = \"X-Hex-Dictation-Token: {}\"", credential(owner)?);
        }
        let mut command = Command::new("/usr/bin/curl");
        command.args([
            "-q",
            "--silent",
            "--show-error",
            "--noproxy",
            "*",
            "--max-time",
            timeout,
            "--config",
            "-",
            "--request",
            method,
            "--write-out",
            "\n%{http_code}",
        ]);
        if let Some(body) = body {
            command.args(["--header", "Content-Type: application/json", "--data", body]);
        }
        let mut child = command
            .arg(format!("http://127.0.0.1:{}{path}", self.port))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "Couldn’t start the local Hex request.")?;
        let written = child.stdin.take().ok_or("Couldn’t open the local Hex request.")?.write_all(config.as_bytes());
        let output = child.wait_with_output().map_err(|_| "Couldn’t complete the local Hex request.")?;
        if written.is_err() || !output.status.success() {
            return Err("Couldn’t reach Hex. Check that the local API is running.".into());
        }
        let raw = String::from_utf8(output.stdout).map_err(|_| "Hex returned an unreadable response.")?;
        let (body, status) = raw.rsplit_once('\n').ok_or("Hex returned an invalid response.")?;
        let value: Value = serde_json::from_str(body).unwrap_or(Value::Null);
        if !status.starts_with('2') {
            return Err(match value["code"].as_str().or_else(|| value["error"]["code"].as_str()) {
                Some("dictation-busy") => "Hex is already recording. Finish that dictation first.".into(),
                Some("microphone-lost") => "Hex lost access to the microphone.".into(),
                _ => format!("Hex couldn’t complete the request (HTTP {status}). Check the microphone and model in Hex."),
            });
        }
        Ok(value)
    }
}

fn credential(value: &str) -> Result<&str, String> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')) {
        return Err("Hex returned an invalid local credential.".into());
    }
    Ok(value)
}

pub fn record(commands: &Receiver<Capture>, started: impl FnOnce()) -> Result<Outcome, String> {
    let hex = Endpoint::connect()?;
    let capabilities = hex.request("GET", "/capabilities", None, None, "5")?;
    if capabilities["serviceCapture"] != true {
        return Err("This Hex build doesn’t expose microphone capture through its local API.".into());
    }
    let recording: Recording = serde_json::from_value(hex.request("POST", "/dictations", None, Some(r#"{"source":"feeder"}"#), "5")?)
        .map_err(|_| "Hex returned an invalid recording.")?;
    let path = format!("/dictations/{}", recording.id);
    let owner = Some(recording.owner_token.as_str());
    started();
    let result = loop {
        match commands.recv_timeout(Duration::from_secs(3)) {
            Ok(Capture::Finish) => {
                break hex.request("POST", &format!("{path}/finish"), owner, None, "45").and_then(|reply| {
                    reply["transcript"]
                        .as_str()
                        .filter(|text| !text.trim().is_empty())
                        .map(|text| Outcome::Transcript(text.to_owned()))
                        .ok_or_else(|| "Hex didn’t hear any speech. Try recording again.".into())
                });
            }
            Ok(Capture::Cancel) | Err(RecvTimeoutError::Disconnected) => break Ok(Outcome::Cancelled),
            Err(RecvTimeoutError::Timeout) => {
                if let Err(error) = hex.request("POST", &format!("{path}/heartbeat"), owner, None, "4") {
                    break Err(error);
                }
            }
        }
    };
    if !matches!(result, Ok(Outcome::Transcript(_))) {
        let _ = hex.request("POST", &format!("{path}/cancel"), owner, None, "5");
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_config_says_whether_hex_is_installed() {
        let root = std::env::temp_dir().join(format!("feeder-hex-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let applications = root.join("Applications");
        let home = root.join("home");
        std::fs::create_dir_all(&applications).unwrap();
        std::fs::create_dir_all(&home).unwrap();

        assert_eq!(config_hint(&applications, &home), HEX_NOT_INSTALLED);

        std::fs::create_dir_all(home.join("Applications/Hex.app")).unwrap();
        assert_eq!(config_hint(&applications, &home), HEX_NOT_RUNNING);

        std::fs::remove_dir_all(home.join("Applications")).unwrap();
        std::fs::create_dir_all(applications.join("Hex.app")).unwrap();
        assert_eq!(config_hint(&applications, &home), HEX_NOT_RUNNING);

        let _ = std::fs::remove_dir_all(&root);
    }
}
