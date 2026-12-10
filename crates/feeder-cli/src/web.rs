use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use feeder_core::{FeedUpdate, Project, ProjectSummary, Store, ago, data_dir, now_ms, parse_attention};
use serde_json::{Value, json};

use crate::todo_json;
use std::fmt::Write as _;

const MAX_CONNECTIONS: usize = 64;
const MAX_LINE_BYTES: usize = 8 * 1024;
const MAX_HEADERS: usize = 64;
const MAX_BODY_BYTES: usize = 1024 * 1024;
const MIN_REMOTE_TOKEN_CHARS: usize = 16;
const HTML_CSP: &str = "default-src 'self'; img-src 'self' data:; media-src 'self'; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'";

pub fn serve(bind: &str, token: Option<&str>) -> Result<(), String> {
    if let Some(tok) = token {
        validate_token(tok)?;
    }
    let listener = TcpListener::bind(bind).map_err(|e| format!("failed to bind {bind}: {e}"))?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    let loopback = addr.ip().is_loopback();
    require_remote_auth(addr.ip(), token)?;
    eprintln!("Feeder companion listening on http://{addr}");
    if token.is_some() {
        eprintln!("Auth: Bearer token required (or open /?token=...)");
    }
    let token = token.map(str::to_string);
    let active = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let current = active.fetch_add(1, Ordering::AcqRel);
        if current >= MAX_CONNECTIONS {
            active.fetch_sub(1, Ordering::AcqRel);
            let _ = write_response(&mut stream, "503 Service Unavailable", "text/plain; charset=utf-8", b"Too many connections", &[]);
            continue;
        }
        let tok = token.clone();
        let counter = Arc::clone(&active);
        std::thread::spawn(move || {
            let _guard = ConnGuard(counter);
            let _ = handle_connection(stream, tok.as_deref(), loopback);
        });
    }
    Ok(())
}

fn require_remote_auth(ip: std::net::IpAddr, token: Option<&str>) -> Result<(), String> {
    if ip.is_loopback() {
        return Ok(());
    }
    match token {
        None => Err("A non-loopback address requires --token. Use localhost behind an HTTPS proxy for remote access.".into()),
        Some(tok) if tok.chars().count() < MIN_REMOTE_TOKEN_CHARS => {
            Err(format!("A non-loopback address needs a --token of at least {MIN_REMOTE_TOKEN_CHARS} characters."))
        }
        Some(_) => Ok(()),
    }
}

struct ConnGuard(Arc<AtomicUsize>);

impl Drop for ConnGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn validate_token(tok: &str) -> Result<(), String> {
    if tok.is_empty() {
        return Err("token cannot be empty".into());
    }
    if tok.bytes().any(|b| b <= 0x1f || b == 0x7f || b == b';' || b == b',') {
        return Err("token must not contain control characters, semicolons, or commas".into());
    }
    Ok(())
}

fn ct_eq(a: &str, b: &str) -> bool {
    let a = a.as_bytes();
    let b = b.as_bytes();
    let max_len = a.len().max(b.len());
    let mut diff = a.len() ^ b.len();
    for i in 0..max_len {
        let ab = *a.get(i).unwrap_or(&0);
        let bb = *b.get(i).unwrap_or(&0);
        diff |= usize::from(ab ^ bb);
    }
    diff == 0
}

struct HttpRequest {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

#[derive(Debug)]
enum ReadError {
    BadRequest(String),
    HeadersTooLarge,
    PayloadTooLarge,
}

fn handle_connection(mut stream: TcpStream, token: Option<&str>, loopback: bool) -> std::io::Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));

    let req = match read_request(&mut stream) {
        Ok(Some(r)) => r,
        Ok(None) => return Ok(()),
        Err(ReadError::PayloadTooLarge) => {
            return write_response(&mut stream, "413 Payload Too Large", "text/plain; charset=utf-8", b"Request body too large", &[]);
        }
        Err(ReadError::HeadersTooLarge) => {
            return write_response(
                &mut stream,
                "431 Request Header Fields Too Large",
                "text/plain; charset=utf-8",
                b"Request headers too large",
                &[],
            );
        }
        Err(ReadError::BadRequest(msg)) => {
            return write_response(&mut stream, "400 Bad Request", "text/plain; charset=utf-8", msg.as_bytes(), &[]);
        }
    };

    if loopback && !valid_loopback_host(req.headers.get("host").map(String::as_str)) {
        return write_response(&mut stream, "403 Forbidden", "text/plain; charset=utf-8", b"Forbidden: invalid Host header", &[]);
    }

    if let Some(expected) = token
        && !authorized(&req, expected)
    {
        return write_response(
            &mut stream,
            "401 Unauthorized",
            "text/plain; charset=utf-8",
            b"Unauthorized: supply Authorization: Bearer <token> or ?token=<token>",
            &[],
        );
    }

    if req.method == "POST"
        && let Err(msg) = check_csrf(&req)
    {
        return write_json(&mut stream, "403 Forbidden", &json!({ "error": msg }));
    }

    let set_cookie = token.and_then(|expected| {
        req.query.get("token").filter(|t| ct_eq(t, expected)).map(|t| {
            let mut cookie = format!("feeder_token={t}; HttpOnly; SameSite=Strict; Path=/");
            if forwarded_over_https(&req) {
                cookie.push_str("; Secure");
            }
            cookie
        })
    });

    let open_store = || match Store::open_default() {
        Ok(s) => Ok(s),
        Err(e) => Err(e.to_string()),
    };

    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/") => {
            let mut extra = vec![("Content-Security-Policy", HTML_CSP)];
            if let Some(cookie) = set_cookie.as_deref() {
                extra.push(("Set-Cookie", cookie));
            }
            write_response(&mut stream, "200 OK", "text/html; charset=utf-8", INDEX_HTML.as_bytes(), &extra)
        }
        ("GET", p) if p.starts_with("/media/") => {
            let name = p.trim_start_matches("/media/");
            serve_media(&mut stream, &data_dir(), req.headers.get("range").map(String::as_str), name)
        }
        ("GET", "/api/state") => match open_store().and_then(|s| build_state_json(&s, req.query.get("project").map(String::as_str))) {
            Ok(v) => write_json(&mut stream, "200 OK", &v),
            Err(e) => write_json(&mut stream, "500 Internal Server Error", &json!({ "error": e })),
        },
        ("GET", "/api/events") => match open_store() {
            Ok(store) => serve_events(&mut stream, &store, set_cookie.as_deref()),
            Err(e) => write_json(&mut stream, "500 Internal Server Error", &json!({ "error": e })),
        },
        ("POST", "/api/reply") => {
            let store = match open_store() {
                Ok(s) => s,
                Err(e) => return write_json(&mut stream, "500 Internal Server Error", &json!({ "error": e })),
            };
            let Ok(v) = serde_json::from_slice::<Value>(&req.body) else {
                return write_json(&mut stream, "400 Bad Request", &json!({ "error": "invalid JSON" }));
            };
            let Some(update_id) = v.get("update_id").and_then(Value::as_i64) else {
                return write_json(&mut stream, "400 Bad Request", &json!({ "error": "update_id required" }));
            };
            let body = v.get("body").and_then(Value::as_str).unwrap_or("");
            let author = v.get("author").and_then(Value::as_str).unwrap_or("You");
            match store.add_reply(update_id, author, true, body) {
                Ok(reply) => write_json(
                    &mut stream,
                    "200 OK",
                    &json!({ "reply": crate::render::reply_json(&reply, crate::render::ReplyShape::Web { now: now_ms() }) }),
                ),
                Err(e) => write_json(&mut stream, "400 Bad Request", &json!({ "error": e.to_string() })),
            }
        }
        ("POST", "/api/dismiss") => {
            let store = match open_store() {
                Ok(s) => s,
                Err(e) => return write_json(&mut stream, "500 Internal Server Error", &json!({ "error": e })),
            };
            let Ok(v) = serde_json::from_slice::<Value>(&req.body) else {
                return write_json(&mut stream, "400 Bad Request", &json!({ "error": "invalid JSON" }));
            };
            let res = if let Some(uid) = v.get("update_id").and_then(Value::as_i64) {
                store.dismiss_attention(uid).map(|()| true)
            } else if let Some(pid) = v.get("project_id").and_then(Value::as_i64) {
                store.dismiss_project_attention(pid)
            } else {
                return write_json(&mut stream, "400 Bad Request", &json!({ "error": "update_id or project_id required" }));
            };
            match res {
                Ok(dismissed) => write_json(&mut stream, "200 OK", &json!({ "ok": true, "dismissed": dismissed })),
                Err(e) => write_json(&mut stream, "400 Bad Request", &json!({ "error": e.to_string() })),
            }
        }
        ("POST", "/api/brief") => {
            let store = match open_store() {
                Ok(s) => s,
                Err(e) => return write_json(&mut stream, "500 Internal Server Error", &json!({ "error": e })),
            };
            let Ok(v) = serde_json::from_slice::<Value>(&req.body) else {
                return write_json(&mut stream, "400 Bad Request", &json!({ "error": "invalid JSON" }));
            };
            let Some(project_id) = v.get("project_id").and_then(Value::as_i64) else {
                return write_json(&mut stream, "400 Bad Request", &json!({ "error": "project_id required" }));
            };
            let brief = v.get("brief").and_then(Value::as_str);
            match store.set_project_brief(project_id, brief) {
                Ok(()) => write_json(&mut stream, "200 OK", &json!({ "ok": true })),
                Err(e) => write_json(&mut stream, "400 Bad Request", &json!({ "error": e.to_string() })),
            }
        }
        ("POST", "/api/todo") => {
            let store = match open_store() {
                Ok(s) => s,
                Err(e) => return write_json(&mut stream, "500 Internal Server Error", &json!({ "error": e })),
            };
            let Ok(v) = serde_json::from_slice::<Value>(&req.body) else {
                return write_json(&mut stream, "400 Bad Request", &json!({ "error": "invalid JSON" }));
            };
            match handle_todo_post(&store, &v) {
                Ok(out) => write_json(&mut stream, "200 OK", &out),
                Err(e) => write_json(&mut stream, "400 Bad Request", &json!({ "error": e })),
            }
        }
        ("POST", "/api/seen") => {
            let store = match open_store() {
                Ok(s) => s,
                Err(e) => return write_json(&mut stream, "500 Internal Server Error", &json!({ "error": e })),
            };
            let v = serde_json::from_slice::<Value>(&req.body).unwrap_or(json!({}));
            let res = if v.get("all").and_then(Value::as_bool) == Some(true) {
                store.mark_all_seen()
            } else if let Some(pid) = v.get("project_id").and_then(Value::as_i64) {
                store.mark_seen(pid)
            } else {
                return write_json(&mut stream, "400 Bad Request", &json!({ "error": "project_id or all=true required" }));
            };
            match res {
                Ok(()) => write_json(&mut stream, "200 OK", &json!({ "ok": true })),
                Err(e) => write_json(&mut stream, "500 Internal Server Error", &json!({ "error": e.to_string() })),
            }
        }
        _ => write_response(&mut stream, "404 Not Found", "text/plain; charset=utf-8", b"Not Found", &[]),
    }
}

fn valid_loopback_host(host: Option<&str>) -> bool {
    let Some(host) = host.map(str::trim).filter(|h| !h.is_empty()) else {
        return false;
    };
    let name =
        if let Some(rest) = host.strip_prefix('[') { rest.split(']').next().unwrap_or("") } else { host.split(':').next().unwrap_or("") };
    name.eq_ignore_ascii_case("localhost") || name == "127.0.0.1" || name == "::1"
}

fn forwarded_over_https(req: &HttpRequest) -> bool {
    req.headers
        .get("x-forwarded-proto")
        .and_then(|proto| proto.split(',').next())
        .is_some_and(|proto| proto.trim().eq_ignore_ascii_case("https"))
}

fn check_csrf(req: &HttpRequest) -> Result<(), &'static str> {
    let ct = req.headers.get("content-type").map_or("", String::as_str);
    let media_type = ct.split(';').next().unwrap_or("").trim();
    if !media_type.eq_ignore_ascii_case("application/json") {
        return Err("Content-Type must be application/json");
    }
    if let Some(site) = req.headers.get("sec-fetch-site")
        && !matches!(site.to_ascii_lowercase().as_str(), "same-origin" | "none")
    {
        return Err("cross-origin request blocked");
    }
    if let Some(origin) = req.headers.get("origin") {
        let Some(host) = req.headers.get("host").map(String::as_str) else {
            return Err("missing Host header");
        };
        let origin_host = origin
            .strip_prefix("http://")
            .or_else(|| origin.strip_prefix("https://"))
            .map_or("", |rest| rest.split('/').next().unwrap_or(""));
        if !origin_host.eq_ignore_ascii_case(host.trim()) {
            return Err("cross-origin request blocked");
        }
    }
    Ok(())
}

fn serve_events(stream: &mut TcpStream, store: &Store, set_cookie: Option<&str>) -> std::io::Result<()> {
    let mut head = String::from(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nCache-Control: no-cache\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nConnection: keep-alive\r\n",
    );
    if let Some(cookie) = set_cookie {
        let _ = write!(head, "Set-Cookie: {cookie}\r\n");
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(b": connected\n\n")?;
    stream.flush()?;

    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let mut last_version = store.data_version().ok();
    let mut ticks = 0u32;
    let mut probe = [0u8; 1];
    loop {
        match stream.read(&mut probe) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(_) => break,
        }
        let version = store.data_version().ok();
        if version != last_version {
            last_version = version;
            let payload = format!("event: update\ndata: {{\"version\":{}}}\n\n", version.unwrap_or(0));
            if stream.write_all(payload.as_bytes()).is_err() || stream.flush().is_err() {
                break;
            }
            ticks = 0;
        } else {
            ticks += 1;
            if ticks >= 30 {
                ticks = 0;
                if stream.write_all(b": keepalive\n\n").is_err() || stream.flush().is_err() {
                    break;
                }
            }
        }
    }
    Ok(())
}

fn handle_todo_post(store: &Store, v: &Value) -> Result<Value, String> {
    let action = v.get("action").and_then(Value::as_str).ok_or("action required")?;
    match action {
        "add" => {
            let project_id = v.get("project_id").and_then(Value::as_i64).ok_or("project_id required")?;
            let title = v.get("title").and_then(Value::as_str).ok_or("title required")?;
            let item = store.add_todo(project_id, title).map_err(|e| e.to_string())?;
            Ok(json!({ "todo": todo_json(&item) }))
        }
        "toggle" => {
            let id = v.get("id").and_then(Value::as_i64).ok_or("id required")?;
            let done = match v.get("done").and_then(Value::as_bool) {
                Some(explicit) => explicit,
                None => {
                    let current = store.todo(id).map_err(|e| e.to_string())?.ok_or_else(|| format!("no to-do {id}"))?;
                    !current.done
                }
            };
            let item = store.set_todo_done(id, done).map_err(|e| e.to_string())?;
            Ok(json!({ "todo": todo_json(&item) }))
        }
        "rename" => {
            let id = v.get("id").and_then(Value::as_i64).ok_or("id required")?;
            let title = v.get("title").and_then(Value::as_str).ok_or("title required")?;
            let item = store.rename_todo(id, title).map_err(|e| e.to_string())?;
            Ok(json!({ "todo": todo_json(&item) }))
        }
        "delete" => {
            let id = v.get("id").and_then(Value::as_i64).ok_or("id required")?;
            store.delete_todo(id).map_err(|e| e.to_string())?;
            Ok(json!({ "ok": true }))
        }
        "clear_done" => {
            let project_id = v.get("project_id").and_then(Value::as_i64).ok_or("project_id required")?;
            let removed = store.clear_completed_todos(project_id).map_err(|e| e.to_string())?;
            Ok(json!({ "removed": removed }))
        }
        "clear_all" => {
            let project_id = v.get("project_id").and_then(Value::as_i64).ok_or("project_id required")?;
            let removed = store.clear_project_todos(project_id).map_err(|e| e.to_string())?;
            Ok(json!({ "removed": removed }))
        }
        other => Err(format!("unknown action: {other}")),
    }
}

fn build_state_json(store: &Store, project_slug: Option<&str>) -> Result<Value, String> {
    let now = now_ms();
    let projects = store.projects().map_err(|e| e.to_string())?;
    let active: Vec<&ProjectSummary> = projects.iter().filter(|p| !p.project.archived).collect();
    let selected = project_slug
        .and_then(|q| active.iter().find(|p| p.project.slug.eq_ignore_ascii_case(q) || p.project.name.eq_ignore_ascii_case(q)).copied());
    let updates: Vec<FeedUpdate> = match selected {
        Some(p) => store.feed(p.project.id, 60, None).map_err(|e| e.to_string())?,
        None => store.timeline(60).map_err(|e| e.to_string())?,
    };
    let todos_json: Vec<Value> = match selected {
        Some(p) => store.todos(p.project.id).map_err(|e| e.to_string())?.iter().map(todo_json).collect(),
        None => Vec::new(),
    };
    let ids: Vec<i64> = updates.iter().map(|u| u.id).collect();
    let replies = store.replies_for_updates(&ids).map_err(|e| e.to_string())?;
    let mut reply_map: HashMap<i64, Vec<Value>> = HashMap::new();
    let mut human_replied: HashMap<i64, bool> = HashMap::new();
    for r in &replies {
        reply_map.entry(r.update_id).or_default().push(crate::render::reply_json(r, crate::render::ReplyShape::Web { now }));
        if r.from_human {
            human_replied.insert(r.update_id, true);
        }
    }
    let proj_lookup: HashMap<i64, &ProjectSummary> = active.iter().map(|s| (s.project.id, *s)).collect();
    let updates_json: Vec<Value> = updates
        .iter()
        .map(|u| {
            let summary = proj_lookup.get(&u.project_id).copied();
            let proj: Option<&Project> = summary.map(|s| &s.project);
            let media_items: Vec<Value> = u
                .media
                .iter()
                .filter_map(|m| {
                    let name = m.path.file_name()?.to_string_lossy().into_owned();
                    let kind = m.kind().map(|k| match k {
                        feeder_core::MediaKind::Image => "image",
                        feeder_core::MediaKind::Video => "video",
                    });
                    Some(json!({
                        "id": m.id,
                        "url": format!("/media/{name}"),
                        "kind": kind,
                        "w": m.width,
                        "h": m.height,
                    }))
                })
                .collect();
            let media = u.screenshot.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
            let media_kind = u.media_kind().map(|k| match k {
                feeder_core::MediaKind::Image => "image",
                feeder_core::MediaKind::Video => "video",
            });
            let open_attention = summary.is_some_and(|s| s.last_update_id == Some(u.id))
                && u.attention_dismissed_at.is_none()
                && !human_replied.contains_key(&u.id)
                && parse_attention(&u.body).is_some();
            json!({
                "id": u.id,
                "project_id": u.project_id,
                "project_name": proj.map_or("Project", |p| p.name.as_str()),
                "project_slug": proj.map_or("", |p| p.slug.as_str()),
                "agent": u.agent,
                "body": u.body,
                "branch": u.branch,
                "diff_stat": u.diff_stat,
                "commit_sha": u.commit_sha,
                "media_url": media.map(|m| format!("/media/{m}")),
                "media_kind": media_kind,
                "media_w": u.media_w,
                "media_h": u.media_h,
                "media": media_items,
                "ago": ago(u.created_at, now),
                "created_at": u.created_at,
                "needs_you": open_attention,
                "replies": reply_map.get(&u.id).cloned().unwrap_or_default(),
            })
        })
        .collect();

    let projects_json: Vec<Value> = active
        .iter()
        .map(|s| {
            json!({
                "id": s.project.id,
                "slug": s.project.slug,
                "name": s.project.name,
                "brief": s.project.brief,
                "pinned": s.project.pinned,
                "unseen": s.unseen(),
                "needs_you": s.needs_you,
                "unread_replies": s.unread_replies,
                "open_todos": s.open_todos,
                "updates": s.updates,
                "last_ago": s.last_at.map(|at| ago(at, now)),
                "last_agent": s.last_agent,
                "pulse": s.active_pulse.as_ref().map(|p| json!({
                    "agent": p.agent,
                    "branch": p.branch,
                    "status": p.status,
                })),
            })
        })
        .collect();

    Ok(json!({
        "projects": projects_json,
        "todos": todos_json,
        "updates": updates_json,
        "selected": selected.map(|s| s.project.slug.as_str()),
    }))
}

fn serve_media(stream: &mut TcpStream, data_dir: &Path, range: Option<&str>, raw_name: &str) -> std::io::Result<()> {
    let Some(name) = percent_decode_path(raw_name) else {
        return write_response(stream, "400 Bad Request", "text/plain; charset=utf-8", b"Invalid media name", &[]);
    };
    if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\', '\0']) {
        return write_response(stream, "400 Bad Request", "text/plain; charset=utf-8", b"Invalid media name", &[]);
    }
    let media_dir = data_dir.join("media");
    let path = media_dir.join(&name);
    let Ok(sym_meta) = std::fs::symlink_metadata(&path) else {
        return write_response(stream, "404 Not Found", "text/plain; charset=utf-8", b"Media not found", &[]);
    };
    if sym_meta.file_type().is_symlink() || !sym_meta.is_file() {
        return write_response(stream, "404 Not Found", "text/plain; charset=utf-8", b"Media not found", &[]);
    }
    let (Ok(canon_dir), Ok(canon_file)) = (std::fs::canonicalize(&media_dir), std::fs::canonicalize(&path)) else {
        return write_response(stream, "404 Not Found", "text/plain; charset=utf-8", b"Media not found", &[]);
    };
    if !canon_file.starts_with(&canon_dir) {
        return write_response(stream, "404 Not Found", "text/plain; charset=utf-8", b"Media not found", &[]);
    }
    let Ok(mut file) = File::open(&canon_file) else {
        return write_response(stream, "404 Not Found", "text/plain; charset=utf-8", b"Media not found", &[]);
    };
    let len = sym_meta.len();
    let mime = mime_for(&canon_file);
    if let Some(raw_range) = range {
        match parse_byte_range(raw_range, len) {
            Ok((start, end)) => {
                if file.seek(SeekFrom::Start(start)).is_err() {
                    return write_response(stream, "500 Internal Server Error", "text/plain; charset=utf-8", b"Seek failed", &[]);
                }
                let count = end - start + 1;
                let head = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Type: {mime}\r\nContent-Length: {count}\r\nContent-Range: bytes {start}-{end}/{len}\r\nAccept-Ranges: bytes\r\nCache-Control: private, max-age=31536000, immutable\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nX-Frame-Options: DENY\r\nConnection: close\r\n\r\n"
                );
                stream.write_all(head.as_bytes())?;
                let _ = std::io::copy(&mut file.take(count), stream)?;
                return stream.flush();
            }
            Err(()) => {
                let head = format!(
                    "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{len}\r\nAccept-Ranges: bytes\r\nContent-Length: 0\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nX-Frame-Options: DENY\r\nConnection: close\r\n\r\n"
                );
                stream.write_all(head.as_bytes())?;
                return stream.flush();
            }
        }
    }
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {len}\r\nAccept-Ranges: bytes\r\nCache-Control: private, max-age=31536000, immutable\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nX-Frame-Options: DENY\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(head.as_bytes())?;
    let _ = std::io::copy(&mut file, stream)?;
    stream.flush()
}

fn parse_byte_range(header: &str, len: u64) -> Result<(u64, u64), ()> {
    if len == 0 {
        return Err(());
    }
    let spec = header.trim().strip_prefix("bytes=").ok_or(())?;
    if spec.contains(',') {
        return Err(());
    }
    let (raw_start, raw_end) = spec.split_once('-').ok_or(())?;
    let raw_start = raw_start.trim();
    let raw_end = raw_end.trim();
    if raw_start.is_empty() {
        let suffix: u64 = raw_end.parse().map_err(|_| ())?;
        if suffix == 0 {
            return Err(());
        }
        let start = len.saturating_sub(suffix);
        return Ok((start, len - 1));
    }
    let start: u64 = raw_start.parse().map_err(|_| ())?;
    if start >= len {
        return Err(());
    }
    let end = if raw_end.is_empty() {
        len - 1
    } else {
        let parsed: u64 = raw_end.parse().map_err(|_| ())?;
        if parsed < start {
            return Err(());
        }
        parsed.min(len - 1)
    };
    Ok((start, end))
}

fn mime_for(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}

fn authorized(req: &HttpRequest, expected: &str) -> bool {
    if let Some(auth) = req.headers.get("authorization")
        && let Some(bearer) = auth.strip_prefix("Bearer ")
        && ct_eq(bearer.trim(), expected)
    {
        return true;
    }
    if req.query.get("token").is_some_and(|t| ct_eq(t, expected)) {
        return true;
    }
    if let Some(cookie) = req.headers.get("cookie") {
        for part in cookie.split(';') {
            if let Some((k, v)) = part.trim().split_once('=')
                && k.trim() == "feeder_token"
                && ct_eq(v.trim(), expected)
            {
                return true;
            }
        }
    }
    false
}

fn read_line_limited<R: BufRead>(reader: &mut R, out: &mut Vec<u8>, max: usize) -> Result<usize, ReadError> {
    out.clear();
    let mut total = 0usize;
    loop {
        let avail = reader.fill_buf().map_err(|e| ReadError::BadRequest(e.to_string()))?;
        if avail.is_empty() {
            return Ok(total);
        }
        let (consume, done) = match avail.iter().position(|&b| b == b'\n') {
            Some(pos) => (pos + 1, true),
            None => (avail.len(), false),
        };
        if out.len() + consume > max {
            return Err(ReadError::HeadersTooLarge);
        }
        out.extend_from_slice(&avail[..consume]);
        reader.consume(consume);
        total += consume;
        if done {
            return Ok(total);
        }
    }
}

fn read_request(stream: &mut TcpStream) -> Result<Option<HttpRequest>, ReadError> {
    let mut reader = BufReader::new(stream.try_clone().map_err(|e| ReadError::BadRequest(e.to_string()))?);
    let mut raw = Vec::new();
    let n = read_line_limited(&mut reader, &mut raw, MAX_LINE_BYTES)?;
    if n == 0 {
        return Ok(None);
    }
    let line = String::from_utf8_lossy(&raw);
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() < 2 {
        return Err(ReadError::BadRequest("malformed request line".into()));
    }
    let method = parts[0].to_string();
    let target = parts[1];
    let (path, raw_query) = target.split_once('?').unwrap_or((target, ""));
    let path = path.to_string();
    let query = parse_query(raw_query).ok_or_else(|| ReadError::BadRequest("invalid percent escape in the query".into()))?;

    let mut headers = HashMap::new();
    loop {
        if read_line_limited(&mut reader, &mut raw, MAX_LINE_BYTES)? == 0 {
            break;
        }
        let line = String::from_utf8_lossy(&raw);
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if headers.len() >= MAX_HEADERS {
            return Err(ReadError::HeadersTooLarge);
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            let sep = if key == "cookie" { "; " } else { ", " };
            headers
                .entry(key)
                .and_modify(|cur: &mut String| {
                    if cur.len() + sep.len() + val.len() <= MAX_LINE_BYTES {
                        cur.push_str(sep);
                        cur.push_str(val);
                    }
                })
                .or_insert_with(|| val.to_string());
        }
    }
    let len = request_length(&headers)?;
    let mut body = vec![0u8; len];
    if len > 0 {
        reader.read_exact(&mut body).map_err(|e| ReadError::BadRequest(e.to_string()))?;
    }
    Ok(Some(HttpRequest { method, path, query, headers, body }))
}

fn request_length(headers: &HashMap<String, String>) -> Result<usize, ReadError> {
    if headers.contains_key("transfer-encoding") {
        return Err(ReadError::BadRequest("Transfer-Encoding is not supported".into()));
    }
    let Some(raw_len) = headers.get("content-length") else { return Ok(0) };
    let parsed = raw_len.parse::<usize>().map_err(|_| ReadError::BadRequest("invalid Content-Length".into()))?;
    if parsed > MAX_BODY_BYTES {
        return Err(ReadError::PayloadTooLarge);
    }
    Ok(parsed)
}

fn parse_query(raw: &str) -> Option<HashMap<String, String>> {
    let mut out = HashMap::new();
    for pair in raw.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        out.insert(percent_decode(k)?, percent_decode(v)?);
    }
    Some(out)
}

fn percent_decode(s: &str) -> Option<String> {
    percent_decode_bytes(s, true)
}

fn percent_decode_path(s: &str) -> Option<String> {
    percent_decode_bytes(s, false)
}

fn percent_decode_bytes(s: &str, plus_as_space: bool) -> Option<String> {
    let mut out = Vec::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let h = bytes.get(i + 1).copied().and_then(hex);
            let l = bytes.get(i + 2).copied().and_then(hex);
            let (Some(h), Some(l)) = (h, l) else { return None };
            out.push((h << 4) | l);
            i += 3;
            continue;
        }
        if plus_as_space && bytes[i] == b'+' {
            out.push(b' ');
        } else {
            out.push(bytes[i]);
        }
        i += 1;
    }
    if plus_as_space { Some(String::from_utf8_lossy(&out).into_owned()) } else { String::from_utf8(out).ok() }
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn write_json(stream: &mut TcpStream, status: &str, value: &Value) -> std::io::Result<()> {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    write_response(stream, status, "application/json; charset=utf-8", &body, &[])
}

fn write_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
    extra_headers: &[(&str, &str)],
) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nX-Frame-Options: DENY\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in extra_headers {
        let _ = write!(head, "{k}: {v}\r\n");
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

const INDEX_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Feeder Companion</title>
<style>
:root{color-scheme:light dark;--bg:#f6f6f7;--card:#fff;--fg:#18191c;--muted:#676b75;--line:rgba(0,0,0,.09);--hover:rgba(0,0,0,.045);--accent:#3b82f6;--warn:#d97706;--live:#10b981;}
@media(prefers-color-scheme:dark){:root{--bg:#121316;--card:#1b1c20;--fg:#f2f3f5;--muted:#9096a3;--line:rgba(255,255,255,.09);--hover:rgba(255,255,255,.06);}}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--fg);font:14px/1.5 -apple-system,BlinkMacSystemFont,"Segoe UI",sans-serif;}
header{position:sticky;top:0;background:var(--bg);border-bottom:1px solid var(--line);padding:12px 16px;display:flex;gap:10px;align-items:center;flex-wrap:wrap;z-index:10;}
.brand{font-weight:650;font-size:15px;margin-right:auto;}
.tabs,.projects{display:flex;gap:6px;flex-wrap:wrap;}
button,input,textarea{font:inherit;color:inherit;}
.btn{border:1px solid var(--line);background:var(--card);border-radius:8px;padding:5px 10px;cursor:pointer;}
.btn:hover{background:var(--hover);}
.btn.active{border-color:var(--accent);color:var(--accent);}
main{max-width:740px;margin:0 auto;padding:16px;}
.card{background:var(--card);border:1px solid var(--line);border-radius:12px;padding:16px;margin-bottom:14px;}
.meta{color:var(--muted);font-size:12px;display:flex;gap:8px;align-items:center;flex-wrap:wrap;}
.pill{padding:2px 7px;border-radius:6px;background:var(--hover);font-family:ui-monospace,monospace;font-size:11px;}
.dot{width:7px;height:7px;border-radius:99px;display:inline-block;}
.dot.unseen{background:var(--accent);}.dot.needs{background:var(--warn);}.dot.live{background:var(--live);}
.body{white-space:pre-wrap;margin-top:10px;}
.media{margin-top:10px;max-width:100%;border-radius:8px;border:1px solid var(--line);display:block;}
.carousel{position:relative;margin-top:10px;}
.carousel .media{margin-top:0;width:100%;}
.car-btn{position:absolute;top:50%;transform:translateY(-50%);width:30px;height:30px;border-radius:99px;border:1px solid rgba(255,255,255,.22);background:rgba(16,17,20,.68);color:#fff;cursor:pointer;display:flex;align-items:center;justify-content:center;font-size:16px;line-height:1;}
.car-btn:hover{background:rgba(16,17,20,.88);}
.car-prev{left:8px;}.car-next{right:8px;}
.car-count{position:absolute;top:8px;right:8px;padding:2px 8px;border-radius:99px;background:rgba(16,17,20,.72);color:#fff;font-size:11px;font-variant-numeric:tabular-nums;}
.car-dots{display:flex;justify-content:center;gap:6px;margin-top:8px;}
.car-dot{width:7px;height:7px;border-radius:99px;border:0;padding:0;background:var(--line);cursor:pointer;}
.car-dot.on{background:var(--accent);}
.replies{margin-top:12px;border-top:1px solid var(--line);padding-top:10px;display:flex;flex-direction:column;gap:6px;}
.reply{font-size:13px;background:var(--hover);padding:7px 10px;border-radius:8px;}
.reply-form{display:flex;gap:8px;margin-top:8px;}
.reply-form input{flex:1;padding:6px 10px;border-radius:8px;border:1px solid var(--line);background:transparent;}
.reply-error{margin:0;color:var(--warn);font-size:13px;}
.reply-error:empty{position:absolute;}
.brief{white-space:pre-wrap;font-size:13px;color:var(--muted);}
.todo-head{display:flex;align-items:center;gap:8px;margin-bottom:8px;}
.todo-head strong{margin-right:auto;font-size:13px;}
.todo-list{display:flex;flex-direction:column;gap:6px;margin-bottom:8px;}
.todo-row{display:flex;align-items:center;gap:8px;padding:4px 0;}
.todo-row input[type=checkbox]{width:15px;height:15px;cursor:pointer;accent-color:var(--accent);}
.todo-row span{flex:1;min-width:0;word-break:break-word;}
.todo-row.done span{text-decoration:line-through;color:var(--muted);}
.btn-del{border:0;background:transparent;color:var(--muted);cursor:pointer;padding:2px 6px;border-radius:6px;}
.btn-del:hover{background:var(--hover);color:var(--fg);}
</style>
</head>
<body>
<header>
  <span class="brand">Feeder</span>
  <div class="tabs">
    <button class="btn" id="tab-feed" onclick="setMode('feed')">Feed</button>
    <button class="btn" onclick="markAllRead()">Mark all read</button>
  </div>
</header>
<main>
  <div class="projects" id="projects" style="margin-bottom:14px"></div>
  <div id="content">Loading…</div>
</main>
<script>
let state = null, selected = null, mode = 'feed', pendingRender = false, todoOpen = false, todoClearConfirm = false, slideIdx = {};
const replyDrafts = new Map();
const briefDrafts = new Map();
const todoErrors = new Map();
let globalError = '';
if (new URLSearchParams(location.search).has('token')) {
  const clean = new URL(location.href);
  clean.searchParams.delete('token');
  history.replaceState(null, '', clean.pathname + clean.search + clean.hash);
}
function isTyping(){
  const a = document.activeElement;
  return a && (a.tagName === 'INPUT' || a.tagName === 'TEXTAREA');
}
function isPlayingVideo(){
  return Array.from(document.querySelectorAll('video')).some(v => !v.paused && !v.ended);
}
function shouldDeferRender(){
  return isTyping() || isPlayingVideo();
}
function flushPendingRender(){
  setTimeout(() => { if(pendingRender && !shouldDeferRender()){ pendingRender = false; render(); } }, 80);
}
async function load(background) {
  const q = selected ? '?project=' + encodeURIComponent(selected) : '';
  const r = await fetch('/api/state' + q, { credentials: 'same-origin' });
  if(!r.ok) throw Error('Couldn’t refresh the feed.');
  state = await r.json();
  if(background && shouldDeferRender()){ pendingRender = true; return; }
  pendingRender = false;
  render();
}
document.addEventListener('focusout', flushPendingRender);
document.addEventListener('pause', flushPendingRender, true);
document.addEventListener('ended', flushPendingRender, true);
document.getElementById('projects').addEventListener('click', (e) => {
  const btn = e.target.closest('button[data-slug]');
  if(btn) pickProject(btn.dataset.slug);
});
function setMode(m){ mode = m; render(); }
function pickProject(slug){ selected = selected === slug ? null : slug; mode = 'feed'; todoOpen = false; todoClearConfirm = false; load(false); }
function openTodos(){ todoOpen = true; todoClearConfirm = false; render(); const el = document.getElementById('todo-input'); if(el) el.focus(); }
function closeEmptyTodos(){ todoOpen = false; todoClearConfirm = false; render(); }
function stepSlide(uid, delta, total){ slideIdx[uid] = (((slideIdx[uid] || 0) + delta) % total + total) % total; render(); }
function setSlide(uid, idx){ slideIdx[uid] = idx; render(); }
async function markAllRead(){
  try {
    const r = await fetch('/api/seen', {method:'POST',credentials:'same-origin',headers:{'Content-Type':'application/json'},body:JSON.stringify({all:true})});
    if(!r.ok) throw Error('Couldn’t mark updates read.');
    globalError = '';
    await load(false);
  } catch (e) {
    globalError = e?.message || 'Couldn’t mark updates read.';
    render();
  }
}
function replyDraft(uid){
  if(!replyDrafts.has(uid)) replyDrafts.set(uid, {text:'', error:'', sending:false});
  return replyDrafts.get(uid);
}
function syncReplyForm(uid, draft){
  const form = document.getElementById('reply-form-' + uid);
  if(!form) return;
  const input = form.querySelector('input');
  const button = form.querySelector('button');
  if(input.value !== draft.text) input.value = draft.text;
  input.readOnly = draft.sending;
  button.disabled = draft.sending;
  button.textContent = draft.sending ? 'Sending…' : 'Send';
  document.getElementById('reply-error-' + uid).textContent = draft.error;
}
function editReply(uid, input){
  const draft = replyDraft(uid);
  draft.text = input.value;
  if(draft.error){
    draft.error = '';
    syncReplyForm(uid, draft);
  }
}
async function sendReply(uid, input){
  const draft = replyDraft(uid);
  const body = input.value.trim();
  if(!body || draft.sending) return;
  draft.text = input.value;
  draft.error = '';
  draft.sending = true;
  syncReplyForm(uid, draft);
  try {
    const response = await fetch('/api/reply',{method:'POST',credentials:'same-origin',headers:{'Content-Type':'application/json'},body:JSON.stringify({update_id:uid,body})});
    if(response.ok){
      draft.text = '';
    }else{
      const detail = await response.json().catch(()=>null);
      draft.error = typeof detail?.error === 'string' ? detail.error : 'Couldn’t send your reply. Try again.';
    }
  }catch{
    draft.error = 'Couldn’t confirm your reply was sent. Refresh before trying again.';
  }
  draft.sending = false;
  syncReplyForm(uid, draft);
  if(!draft.error){
    replyDrafts.delete(uid);
    load(false).catch(()=>{
      if(replyDrafts.has(uid)) return;
      draft.error = 'Reply sent. Refresh to see it.';
      replyDrafts.set(uid, draft);
      syncReplyForm(uid, draft);
    });
  }
}
function editBrief(pid, el){
  const serverVal = el.dataset.server || '';
  briefDrafts.set(pid, { text: el.value, dirty: el.value !== serverVal, error: '' });
}
async function dismissAttention(uid){
  try {
    const r = await fetch('/api/dismiss',{method:'POST',credentials:'same-origin',headers:{'Content-Type':'application/json'},body:JSON.stringify({update_id:uid})});
    if(!r.ok){
      const detail = await r.json().catch(()=>null);
      throw Error(typeof detail?.error === 'string' ? detail.error : 'Couldn’t dismiss update.');
    }
    globalError = '';
    await load(false);
  } catch (e) {
    globalError = e?.message || 'Couldn’t dismiss update.';
    render();
  }
}
async function saveBrief(pid){
  const el = document.getElementById('brief-input');
  if(!el) return;
  const text = el.value;
  try {
    const r = await fetch('/api/brief',{method:'POST',credentials:'same-origin',headers:{'Content-Type':'application/json'},body:JSON.stringify({project_id:pid,brief:text})});
    if(!r.ok){
      const detail = await r.json().catch(()=>null);
      const msg = typeof detail?.error === 'string' ? detail.error : 'Couldn’t save the brief.';
      briefDrafts.set(pid, { text, dirty: true, error: msg });
      render();
      return;
    }
    briefDrafts.delete(pid);
    globalError = '';
    await load(false);
  } catch {
    briefDrafts.set(pid, { text, dirty: true, error: 'Couldn’t save the brief. Try again.' });
    render();
  }
}
async function postTodo(payload){
  const pid = payload.project_id ?? state?.projects?.find(p => p.slug === selected)?.id;
  try {
    const r = await fetch('/api/todo',{method:'POST',credentials:'same-origin',headers:{'Content-Type':'application/json'},body:JSON.stringify(payload)});
    if(!r.ok){
      const detail = await r.json().catch(()=>null);
      const msg = typeof detail?.error === 'string' ? detail.error : 'Couldn’t update to-do.';
      if(pid != null) todoErrors.set(pid, msg); else globalError = msg;
      render();
      return false;
    }
    if(pid != null) todoErrors.delete(pid);
    globalError = '';
    await load(false);
    return true;
  } catch {
    const msg = 'Couldn’t update to-do. Try again.';
    if(pid != null) todoErrors.set(pid, msg); else globalError = msg;
    render();
    return false;
  }
}
async function addTodo(pid, el){
  const title = el.value.trim(); if(!title) return;
  todoOpen = true; todoClearConfirm = false;
  if(await postTodo({action:'add', project_id:pid, title})){
    const fresh = document.getElementById('todo-input');
    if(fresh) fresh.value = '';
    else el.value = '';
  }
}
async function toggleTodo(id, done){ todoClearConfirm = false; await postTodo({action:'toggle', id, done}); }
async function deleteTodo(id){ todoClearConfirm = false; await postTodo({action:'delete', id}); }
async function clearDoneTodos(pid){ todoClearConfirm = false; await postTodo({action:'clear_done', project_id:pid}); }
async function clearAllTodos(pid){
  if(!todoClearConfirm){ todoClearConfirm = true; render(); return; }
  todoClearConfirm = false; todoOpen = false;
  await postTodo({action:'clear_all', project_id:pid});
}
function cancelClearTodos(){ todoClearConfirm = false; render(); }
function esc(s){return (s||'').replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));}
function renderMedia(u){
  const list = (u.media && u.media.length) ? u.media : (u.media_url ? [{url:u.media_url, kind:u.media_kind, w:u.media_w, h:u.media_h}] : []);
  if(!list.length) return '';
  const idx = Math.min(slideIdx[u.id] || 0, list.length - 1);
  const m = list[idx];
  const dims = (m.w && m.h) ? ` width="${m.w}" height="${m.h}" style="height:auto"` : '';
  const item = m.kind === 'video'
    ? `<video class="media" controls playsinline src="${esc(m.url)}"></video>`
    : `<img class="media"${dims} src="${esc(m.url)}" alt="">`;
  if(list.length === 1) return item;
  const dots = list.map((_, i) => `<button class="car-dot ${i===idx?'on':''}" aria-label="Slide ${i+1}" onclick="setSlide(${u.id},${i})"></button>`).join('');
  return `<div class="carousel">${item}<span class="car-count">${idx+1} / ${list.length}</span><button class="car-btn car-prev" aria-label="Previous" onclick="stepSlide(${u.id},-1,${list.length})">‹</button><button class="car-btn car-next" aria-label="Next" onclick="stepSlide(${u.id},1,${list.length})">›</button></div><div class="car-dots">${dots}</div>`;
}
function render(){
  if(!state) return;
  document.getElementById('tab-feed').classList.toggle('active', mode==='feed');
  const pEl = document.getElementById('projects');
  pEl.innerHTML = state.projects.map(p => {
    const active = selected === p.slug ? 'active' : '';
    const dot = p.pulse ? '<span class="dot live" title="Active"></span>' : (p.needs_you ? '<span class="dot needs" title="Needs you"></span>' : (p.unseen ? '<span class="dot unseen"></span>' : ''));
    return `<button class="btn ${active}" data-slug="${esc(p.slug)}">${dot} ${esc(p.name)}</button>`;
  }).join('');
  const cEl = document.getElementById('content');
  let html = globalError ? `<div class="card reply-error" role="status">${esc(globalError)}</div>` : '';
  if(selected){
    const proj = state.projects.find(p => p.slug === selected);
    if(proj){
      const todos = state.todos || [];
      const showTodoCard = todoOpen || todos.length > 0;
      const bDraft = briefDrafts.get(proj.id);
      const briefVal = bDraft?.dirty ? bDraft.text : (proj.brief || '');
      const briefErr = bDraft?.error || '';
      const todoErr = todoErrors.get(proj.id) || '';
      html += `<div class="card"><div class="meta"><strong>${esc(proj.name)}</strong>${proj.pulse?`<span class="pill">${esc(proj.pulse.agent)}: ${esc(proj.pulse.status)}</span>`:''}</div>`;
      html += `<div style="margin-top:8px"><textarea id="brief-input" rows="2" style="width:100%;padding:8px;border-radius:8px;border:1px solid var(--line);background:transparent" placeholder="Pinned project brief (Goal / Focus / Commands)…" data-server="${esc(proj.brief||'')}" oninput="editBrief(${proj.id},this)">${esc(briefVal)}</textarea><div style="margin-top:6px;display:flex;gap:8px;align-items:center"><button class="btn" onclick="saveBrief(${proj.id})">Save brief</button>${showTodoCard?'':`<button class="btn" onclick="openTodos()">+ To-do</button>`}<p class="reply-error" role="status">${esc(briefErr)}</p></div></div></div>`;
      if(showTodoCard){
        const openCount = todos.filter(t => !t.done).length;
        const doneCount = todos.length - openCount;
        html += `<div class="card"><div class="todo-head"><strong>${openCount ? `To-do · ${openCount}` : 'To-do'}</strong>`;
        if(doneCount > 0){ html += `<button class="btn" onclick="clearDoneTodos(${proj.id})">Clear done</button>`; }
        if(todos.length > 0){
          html += todoClearConfirm
            ? `<button class="btn" onclick="clearAllTodos(${proj.id})">Confirm clear all</button><button class="btn" onclick="cancelClearTodos()">Cancel</button>`
            : `<button class="btn" onclick="clearAllTodos(${proj.id})">Clear all</button>`;
        } else {
          html += `<button class="btn" onclick="closeEmptyTodos()">Close</button>`;
        }
        html += `</div>`;
        if(todos.length > 0){
          html += `<div class="todo-list">`;
          for(const t of todos){
            html += `<div class="todo-row ${t.done?'done':''}"><input type="checkbox" ${t.done?'checked':''} onchange="toggleTodo(${t.id},this.checked)"><span>${esc(t.title)}</span><button class="btn-del" title="Delete to-do" onclick="deleteTodo(${t.id})">×</button></div>`;
          }
          html += `</div>`;
        }
        html += `<form class="reply-form" onsubmit="event.preventDefault();addTodo(${proj.id},this.querySelector('input'))"><input id="todo-input" placeholder="Add a to-do…"><button class="btn" type="submit">Add</button></form><p class="reply-error" role="status">${esc(todoErr)}</p></div>`;
      }
    }
  }
  if(!state.updates.length){ html += '<div class="card meta">No updates yet.</div>'; }
  for(const u of state.updates){
    const dismissBtn = u.needs_you ? `<button class="btn" style="padding:2px 8px;font-size:11px;margin-left:auto" onclick="dismissAttention(${u.id})">Dismiss</button>` : '';
    html += `<div class="card"><div class="meta"><strong>${esc(u.project_name)}</strong><span>·</span><span>${esc(u.agent)}</span>${u.branch?`<span class="pill">${esc(u.branch)}</span>`:''}${u.diff_stat?`<span class="pill">${esc(u.diff_stat)}</span>`:''}<span>·</span><span>${esc(u.ago)}</span>${dismissBtn}</div>`;
    html += `<div class="body">${esc(u.body)}</div>`;
    html += renderMedia(u);
    html += `<div class="replies">`;
    for(const r of u.replies){
      html += `<div class="reply"><strong>${esc(r.author)}</strong> <span class="meta" style="display:inline">${esc(r.ago)}</span>: ${esc(r.body)}</div>`;
    }
    const draft = replyDrafts.get(u.id);
    html += `<form class="reply-form" id="reply-form-${u.id}" onsubmit="event.preventDefault();sendReply(${u.id},this.querySelector('input'))">
      <input placeholder="Reply or answer decision…" aria-describedby="reply-error-${u.id}" value="${esc(draft?.text)}" oninput="editReply(${u.id},this)" ${draft?.sending?'readonly':''}>
      <button class="btn" type="submit" ${draft?.sending?'disabled':''}>${draft?.sending?'Sending…':'Send'}</button>
      </form><p class="reply-error" id="reply-error-${u.id}" role="status">${esc(draft?.error)}</p></div></div>`;
  }
  cEl.innerHTML = html;
}
load(false);
if(window.EventSource){
  const es = new EventSource('/api/events');
  es.addEventListener('update', () => load(true));
}
setInterval(() => load(true), 30000);
</script>
</body>
</html>
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_percent_escapes_are_rejected_not_passed_through() {
        assert_eq!(parse_query("a=1&b=two").unwrap()["b"], "two");
        assert_eq!(parse_query("q=a+b%20c").unwrap()["q"], "a b c");
        assert!(parse_query("q=%zz").is_none());
        assert!(parse_query("q=%2").is_none());
        assert!(parse_query("q=ok&bad=%").is_none());
    }

    #[test]
    fn transfer_encoded_bodies_are_refused() {
        let mut headers = HashMap::new();
        headers.insert("content-length".to_string(), "4".to_string());
        assert_eq!(request_length(&headers).unwrap(), 4);
        headers.insert("transfer-encoding".to_string(), "chunked".to_string());
        assert!(matches!(request_length(&headers), Err(ReadError::BadRequest(_))));
        let mut huge = HashMap::new();
        huge.insert("content-length".to_string(), (MAX_BODY_BYTES + 1).to_string());
        assert!(matches!(request_length(&huge), Err(ReadError::PayloadTooLarge)));
        let mut bad = HashMap::new();
        bad.insert("content-length".to_string(), "4x".to_string());
        assert!(matches!(request_length(&bad), Err(ReadError::BadRequest(_))));
    }

    #[test]
    fn companion_requires_auth_when_listening_beyond_loopback() {
        for ip in ["127.0.0.1", "::1"] {
            assert!(require_remote_auth(ip.parse().unwrap(), None).is_ok());
        }
        for ip in ["0.0.0.0", "::", "192.0.2.5"] {
            let ip = ip.parse().unwrap();
            assert!(require_remote_auth(ip, None).is_err());
            assert!(require_remote_auth(ip, Some("sixteen-chars-ok")).is_ok());
        }
        let remote: std::net::IpAddr = "100.64.0.1".parse().unwrap();
        let fifteen = "a".repeat(MIN_REMOTE_TOKEN_CHARS - 1);
        let sixteen = "b".repeat(MIN_REMOTE_TOKEN_CHARS);
        assert!(require_remote_auth(remote, Some(&fifteen)).is_err());
        assert!(require_remote_auth(remote, Some(&sixteen)).is_ok());
    }

    #[test]
    fn a_forwarded_https_request_marks_the_token_cookie_secure() {
        let response_for = |extra: &str| -> String {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let extra = extra.to_string();
            let server = std::thread::spawn(move || {
                let (sock, _) = listener.accept().unwrap();
                let _ = handle_connection(sock, Some("sixteen-chars-ok"), true);
            });
            let mut client = TcpStream::connect(addr).unwrap();
            let request = format!("GET /?token=sixteen-chars-ok HTTP/1.1\r\nHost: localhost\r\n{extra}\r\n");
            client.write_all(request.as_bytes()).unwrap();
            let mut resp = Vec::new();
            client.read_to_end(&mut resp).unwrap();
            let _ = server.join();
            String::from_utf8_lossy(&resp).to_string()
        };
        let cookie_line =
            |response: &str| -> String { response.lines().find(|line| line.starts_with("Set-Cookie:")).unwrap_or_default().to_string() };

        let plain = response_for("");
        assert_eq!(cookie_line(&plain), "Set-Cookie: feeder_token=sixteen-chars-ok; HttpOnly; SameSite=Strict; Path=/", "{plain}");
        let secure = response_for("X-Forwarded-Proto: HTTPS\r\n");
        assert_eq!(
            cookie_line(&secure),
            "Set-Cookie: feeder_token=sixteen-chars-ok; HttpOnly; SameSite=Strict; Path=/; Secure",
            "{secure}"
        );
    }

    #[test]
    fn brief_editor_keeps_data_out_of_inline_handlers() {
        assert!(INDEX_HTML.contains(r#"data-server="${esc(proj.brief||'')}" oninput="editBrief(${proj.id},this)""#));
        assert!(!INDEX_HTML.contains("JSON.stringify(proj.brief"));
    }

    #[test]
    fn percent_decoding_and_auth_check_work() {
        let q = parse_query("project=my+app&token=sec%20123").unwrap();
        assert_eq!(q.get("project").map(String::as_str), Some("my app"));
        assert_eq!(q.get("token").map(String::as_str), Some("sec 123"));

        let req = HttpRequest {
            method: "GET".into(),
            path: "/".into(),
            query: HashMap::new(),
            headers: HashMap::from([("authorization".into(), "Bearer secret-xyz".into())]),
            body: Vec::new(),
        };
        assert!(authorized(&req, "secret-xyz"));
        assert!(!authorized(&req, "wrong"));
    }

    #[test]
    fn security_guards_block_rebinding_csrf_and_bad_tokens() {
        assert!(validate_token("good-token_123").is_ok());
        assert!(validate_token("").is_err());
        assert!(validate_token("bad\r\nSet-Cookie: x=1").is_err());
        assert!(validate_token("bad;Path=/").is_err());

        assert!(valid_loopback_host(Some("127.0.0.1:7331")));
        assert!(valid_loopback_host(Some("localhost:7331")));
        assert!(valid_loopback_host(Some("[::1]:7331")));
        assert!(!valid_loopback_host(Some("evil.example:7331")));
        assert!(!valid_loopback_host(None));

        let ok_post = HttpRequest {
            method: "POST".into(),
            path: "/api/reply".into(),
            query: HashMap::new(),
            headers: HashMap::from([
                ("host".into(), "127.0.0.1:7331".into()),
                ("content-type".into(), "application/json; charset=utf-8".into()),
                ("origin".into(), "http://127.0.0.1:7331".into()),
                ("sec-fetch-site".into(), "same-origin".into()),
            ]),
            body: Vec::new(),
        };
        assert!(check_csrf(&ok_post).is_ok());

        let mut text_plain = ok_post.clone_for_test();
        text_plain.headers.insert("content-type".into(), "text/plain".into());
        assert!(check_csrf(&text_plain).is_err());

        let mut cross_origin = ok_post.clone_for_test();
        cross_origin.headers.insert("origin".into(), "https://attacker.example".into());
        assert!(check_csrf(&cross_origin).is_err());

        let mut cross_site = ok_post.clone_for_test();
        cross_site.headers.insert("sec-fetch-site".into(), "cross-site".into());
        assert!(check_csrf(&cross_site).is_err());
    }

    impl HttpRequest {
        fn clone_for_test(&self) -> Self {
            Self {
                method: self.method.clone(),
                path: self.path.clone(),
                query: self.query.clone(),
                headers: self.headers.clone(),
                body: self.body.clone(),
            }
        }
    }

    #[test]
    fn oversized_post_returns_413_instead_of_truncating() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (sock, _) = listener.accept().unwrap();
            let _ = handle_connection(sock, None, true);
        });
        let mut client = TcpStream::connect(addr).unwrap();
        let req = format!(
            "POST /api/reply HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            addr.port(),
            MAX_BODY_BYTES + 1
        );
        client.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        let _ = client.read_to_string(&mut resp);
        assert!(resp.starts_with("HTTP/1.1 413 Payload Too Large"), "got: {resp}");
        let _ = server.join();
    }

    #[test]
    fn media_mime_handles_images_and_video() {
        assert_eq!(mime_for(Path::new("shot.png")), "image/png");
        assert_eq!(mime_for(Path::new("clip.mp4")), "video/mp4");
        assert_eq!(mime_for(Path::new("clip.mov")), "video/quicktime");
    }

    #[test]
    fn todo_api_and_state_json_roundtrip() {
        let dir = std::env::temp_dir().join(format!("feeder-web-todo-{}-{}", std::process::id(), now_ms()));
        let store = Store::open(&dir).unwrap();
        let p = store.project_named("Delta", None).unwrap();

        let added = handle_todo_post(&store, &json!({ "action": "add", "project_id": p.id, "title": "First task" })).unwrap();
        let tid = added.pointer("/todo/id").and_then(Value::as_i64).unwrap();
        assert_eq!(added.pointer("/todo/done"), Some(&json!(false)));

        let renamed = handle_todo_post(&store, &json!({ "action": "rename", "id": tid, "title": "Updated task" })).unwrap();
        assert_eq!(renamed.pointer("/todo/title"), Some(&json!("Updated task")));

        let state_open = build_state_json(&store, Some("delta")).unwrap();
        assert_eq!(state_open.pointer("/projects/0/open_todos"), Some(&json!(1)));
        assert_eq!(state_open.pointer("/todos/0/title"), Some(&json!("Updated task")));

        let toggled = handle_todo_post(&store, &json!({ "action": "toggle", "id": tid })).unwrap();
        assert_eq!(toggled.pointer("/todo/done"), Some(&json!(true)));

        let cleared = handle_todo_post(&store, &json!({ "action": "clear_done", "project_id": p.id })).unwrap();
        assert_eq!(cleared.pointer("/removed"), Some(&json!(1)));

        let _ = handle_todo_post(&store, &json!({ "action": "add", "project_id": p.id, "title": "Temp task" })).unwrap();
        let cleared_all = handle_todo_post(&store, &json!({ "action": "clear_all", "project_id": p.id })).unwrap();
        assert_eq!(cleared_all.pointer("/removed"), Some(&json!(1)));

        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn companion_state_works_without_curator_tables() {
        let dir = std::env::temp_dir().join(format!("feeder-web-state-{}-{}", std::process::id(), now_ms()));
        let store = Store::open(&dir).unwrap();
        store.project_named("Companion", None).unwrap();
        let curator_tables: i64 = store
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master
                 WHERE type = 'table' AND name IN ('gardener_runs', 'curator_chats', 'curator_flag_dismissals')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(curator_tables, 0, "the companion never creates Curator tables");
        assert!(build_state_json(&store, None).is_ok());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn sse_events_stream_emits_update_on_store_commit() {
        let dir = std::env::temp_dir().join(format!("feeder-web-sse-{}-{}", std::process::id(), now_ms()));
        let reader_store = Store::open(&dir).unwrap();
        let writer_store = Store::open(&dir).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let _ = serve_events(&mut sock, &reader_store, None);
        });

        let mut client = TcpStream::connect(addr).unwrap();
        client.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut buf = [0u8; 512];
        let mut received = String::new();
        while !received.contains(": connected") {
            let n = client.read(&mut buf).unwrap();
            assert!(n > 0, "EOF before SSE connected comment; got: {received}");
            received.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
        assert!(received.contains("text/event-stream"), "got: {received}");

        let p = writer_store.project_named("Live", None).unwrap();
        writer_store.post(p.id, feeder_core::NewUpdate { agent: "Codex".into(), body: "SSE ping".into(), ..Default::default() }).unwrap();

        while !received.contains("event: update") {
            let n2 = client.read(&mut buf).unwrap();
            assert!(n2 > 0, "EOF before SSE update event; got: {received}");
            received.push_str(&String::from_utf8_lossy(&buf[..n2]));
        }
        assert!(received.contains("event: update"), "got: {received}");

        drop(client);
        let _ = server.join();
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn media_percent_decode_ranges_and_cookie_headers_work() {
        assert_eq!(percent_decode_path("hello%20world+1.png").as_deref(), Some("hello world+1.png"));
        assert!(parse_byte_range("bytes=0-3", 10) == Ok((0, 3)));
        assert!(parse_byte_range("bytes=4-", 10) == Ok((4, 9)));
        assert!(parse_byte_range("bytes=-3", 10) == Ok((7, 9)));
        assert!(parse_byte_range("bytes=20-", 10).is_err());

        let dir = std::env::temp_dir().join(format!("feeder-web-media-{}-{}", std::process::id(), now_ms()));
        let media = dir.join("media");
        std::fs::create_dir_all(&media).unwrap();
        std::fs::write(media.join("clip test.mp4"), b"0123456789").unwrap();

        let run_media = |raw_name: &str, range: Option<&str>| -> Vec<u8> {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let dir_c = dir.clone();
            let raw_owned = raw_name.to_string();
            let range_owned = range.map(str::to_string);
            let t = std::thread::spawn(move || {
                let (mut s, _) = listener.accept().unwrap();
                serve_media(&mut s, &dir_c, range_owned.as_deref(), &raw_owned).unwrap();
            });
            let mut client = TcpStream::connect(addr).unwrap();
            let mut buf = Vec::new();
            client.read_to_end(&mut buf).unwrap();
            t.join().unwrap();
            buf
        };

        let full = run_media("clip%20test.mp4", None);
        let full_text = String::from_utf8_lossy(&full);
        assert!(full_text.starts_with("HTTP/1.1 200 OK"), "{full_text}");
        assert!(full_text.contains("Accept-Ranges: bytes"), "{full_text}");
        assert!(full_text.ends_with("0123456789"), "{full_text}");

        let partial = run_media("clip%20test.mp4", Some("bytes=2-5"));
        let partial_text = String::from_utf8_lossy(&partial);
        assert!(partial_text.starts_with("HTTP/1.1 206 Partial Content"), "{partial_text}");
        assert!(partial_text.contains("Content-Range: bytes 2-5/10"), "{partial_text}");
        assert!(partial_text.ends_with("2345"), "{partial_text}");

        let bad_range = run_media("clip%20test.mp4", Some("bytes=99-"));
        let bad_text = String::from_utf8_lossy(&bad_range);
        assert!(bad_text.starts_with("HTTP/1.1 416 Range Not Satisfiable"), "{bad_text}");

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let t = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            read_request(&mut s).unwrap().unwrap()
        });
        let mut client = TcpStream::connect(addr).unwrap();
        client.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nCookie: a=1\r\nCookie: feeder_token=xyz\r\n\r\n").unwrap();
        drop(client);
        let req = t.join().unwrap();
        assert_eq!(req.headers.get("cookie").map(String::as_str), Some("a=1; feeder_token=xyz"));

        std::fs::remove_dir_all(dir).ok();
    }
}
