use std::ffi::OsString;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

pub(crate) fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

pub(crate) fn t3_config_dirs() -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(home()) else { return vec![] };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(".claude-") && n.ends_with("-t3")))
        .collect();
    dirs.sort();
    dirs
}

const PATH_PROBE_START: &str = "__FEEDER_PATH_START__";
const PATH_PROBE_END: &str = "__FEEDER_PATH_END__";
const PATH_PROBE_BYTES: usize = 64 * 1024;

static SEARCH_PATH_GENERATION: AtomicU64 = AtomicU64::new(0);
static SHELL_PATH_CACHE: Mutex<Option<(u64, Vec<PathBuf>)>> = Mutex::new(None);

pub fn refresh_search_paths() {
    SEARCH_PATH_GENERATION.fetch_add(1, Ordering::Relaxed);
}

fn probed_shell_paths() -> Vec<PathBuf> {
    let generation = SEARCH_PATH_GENERATION.load(Ordering::Relaxed);
    {
        let cache = SHELL_PATH_CACHE.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((cached, paths)) = cache.as_ref()
            && *cached == generation
        {
            return paths.clone();
        }
    }
    let paths = probe_login_shell_path();
    *SHELL_PATH_CACHE.lock().unwrap_or_else(PoisonError::into_inner) = Some((generation, paths.clone()));
    paths
}

fn is_executable_file(path: &Path) -> bool {
    path.metadata().is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

fn login_shell() -> Option<PathBuf> {
    if let Some(shell) = std::env::var_os("SHELL").map(PathBuf::from).filter(|p| is_executable_file(p)) {
        return Some(shell);
    }
    [Path::new("/bin/zsh"), Path::new("/bin/sh")].into_iter().map(Path::to_path_buf).find(|p| is_executable_file(p))
}

fn probe_login_shell_path() -> Vec<PathBuf> {
    let Some(shell) = login_shell() else {
        return Vec::new();
    };
    let is_fish = shell.file_name().and_then(|n| n.to_str()) == Some("fish");
    let script = if is_fish {
        format!("printf '{PATH_PROBE_START}%s{PATH_PROBE_END}' (string join : $PATH)")
    } else {
        format!("printf '{PATH_PROBE_START}%s{PATH_PROBE_END}' \"$PATH\"")
    };
    run_path_probe(&shell, &["-l", "-i", "-c", &script], Duration::from_millis(1500))
        .or_else(|| run_path_probe(&shell, &["-l", "-c", &script], Duration::from_millis(1000)))
        .unwrap_or_default()
}

fn run_path_probe(shell: &Path, args: &[&str], timeout: Duration) -> Option<Vec<PathBuf>> {
    let mut cmd = Command::new(shell);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env("TERM", "dumb")
        .env("NO_COLOR", "1")
        .env("ZSH_TMUX_AUTOSTART", "false");
    crate::process::start_in_new_session(&mut cmd);
    let mut child = cmd.spawn().ok()?;
    let stdout = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    if std::thread::Builder::new()
        .name("feeder-path-probe".into())
        .spawn(move || {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let mut reader = stdout;
            while buf.len() < PATH_PROBE_BYTES {
                let limit = (PATH_PROBE_BYTES - buf.len()).min(chunk.len());
                let Ok(n) = reader.read(&mut chunk[..limit]) else {
                    break;
                };
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                if String::from_utf8_lossy(&buf).contains(PATH_PROBE_END) {
                    break;
                }
            }
            let _ = tx.send(buf);
        })
        .is_err()
    {
        let _ = crate::process::terminate_group(&mut child);
        return None;
    }

    let start = Instant::now();
    loop {
        match crate::process::has_exited(child.id()) {
            Ok(true) => break,
            Ok(false) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(15)),
            Ok(false) | Err(_) => {
                let _ = crate::process::terminate_group(&mut child);
                return None;
            }
        }
    }
    let output = rx.recv_timeout(Duration::from_millis(100));
    let status = crate::process::terminate_group(&mut child).ok()?;
    if !status.success() {
        return None;
    }
    parse_path_probe(&String::from_utf8_lossy(&output.ok()?))
}

fn parse_path_probe(output: &str) -> Option<Vec<PathBuf>> {
    let (_, rest) = output.split_once(PATH_PROBE_START)?;
    let (raw, _) = rest.split_once(PATH_PROBE_END)?;
    let dirs: Vec<PathBuf> = std::env::split_paths(raw).filter(|p| !p.as_os_str().is_empty()).collect();
    (!dirs.is_empty()).then_some(dirs)
}

fn parse_etc_paths(text: &str) -> Vec<PathBuf> {
    text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')).map(PathBuf::from).collect()
}

fn etc_paths_dirs() -> Vec<PathBuf> {
    let mut dirs = std::fs::read_to_string("/etc/paths").map_or_default(|t| parse_etc_paths(&t));
    if let Ok(entries) = std::fs::read_dir("/etc/paths.d") {
        let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
        files.sort();
        for file in files {
            if let Ok(text) = std::fs::read_to_string(file) {
                dirs.extend(parse_etc_paths(&text));
            }
        }
    }
    dirs
}

fn parse_semver_dir(name: &str) -> Option<(u64, u64, u64)> {
    let trimmed = name.strip_prefix('v').unwrap_or(name);
    let mut parts = trimmed.split(['.', '-', '+']);
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    Some((major, minor, patch))
}

fn versioned_node_bins(home: &Path) -> Vec<PathBuf> {
    let roots = [
        (home.join(".nvm/versions/node"), Path::new("bin")),
        (home.join("Library/Application Support/fnm/node-versions"), Path::new("installation/bin")),
        (home.join(".local/share/fnm/node-versions"), Path::new("installation/bin")),
        (home.join(".fnm/node-versions"), Path::new("installation/bin")),
        (home.join(".local/share/mise/installs/node"), Path::new("bin")),
        (PathBuf::from("/usr/local/n/versions/node"), Path::new("bin")),
    ];
    let mut bins = Vec::new();
    for (root, suffix) in roots {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        let mut versions: Vec<((u64, u64, u64), PathBuf)> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name();
                let ver = parse_semver_dir(name.to_str()?)?;
                let bin_dir = entry.path().join(suffix);
                bin_dir.is_dir().then_some((ver, bin_dir))
            })
            .collect();
        versions.sort_by_key(|a| std::cmp::Reverse(a.0));
        bins.extend(versions.into_iter().map(|(_, p)| p));
    }
    bins
}

fn fallback_dirs(home: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![
        home.join(".local/bin"),
        home.join(".opencode/bin"),
        home.join(".claude/local"),
        home.join(".claude/local/node_modules/.bin"),
        home.join(".antigravity/antigravity/bin"),
        home.join(".codex/bin"),
        home.join(".codex/packages/standalone/current/bin"),
        home.join(".bun/bin"),
        home.join(".volta/bin"),
        home.join(".local/share/mise/shims"),
        home.join(".mise/shims"),
        home.join(".asdf/shims"),
        home.join(".nodenv/shims"),
        home.join("Library/pnpm"),
        home.join(".local/share/pnpm"),
        home.join(".npm-global/bin"),
        home.join(".npm/bin"),
        home.join(".yarn/bin"),
        home.join(".config/yarn/global/node_modules/.bin"),
        home.join(".cargo/bin"),
        home.join("bin"),
        home.join(".n/bin"),
    ];
    dirs.extend(versioned_node_bins(home));
    dirs.extend([
        PathBuf::from("/Applications/Antigravity.app/Contents/Resources/app/bin"),
        home.join("Applications/Antigravity.app/Contents/Resources/app/bin"),
        PathBuf::from("/Applications/Cursor.app/Contents/Resources/app/bin"),
        home.join("Applications/Cursor.app/Contents/Resources/app/bin"),
        PathBuf::from("/Applications/Codex.app/Contents/Resources"),
        home.join("Applications/Codex.app/Contents/Resources"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/opt/homebrew/sbin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/usr/local/sbin"),
    ]);
    dirs
}

fn push_unique_dirs(out: &mut Vec<PathBuf>, dirs: impl IntoIterator<Item = PathBuf>) {
    for dir in dirs {
        if !dir.as_os_str().is_empty() && !out.contains(&dir) {
            out.push(dir);
        }
    }
}

fn env_path_dirs() -> Vec<PathBuf> {
    std::env::var_os("PATH").map_or_default(|p| std::env::split_paths(&p).collect())
}

pub(crate) fn search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    push_unique_dirs(&mut dirs, env_path_dirs());
    push_unique_dirs(&mut dirs, probed_shell_paths());
    push_unique_dirs(&mut dirs, fallback_dirs(&home()));
    push_unique_dirs(&mut dirs, etc_paths_dirs());
    dirs
}

fn search_path_env_from(extra_front: Option<&Path>, dirs: Vec<PathBuf>) -> OsString {
    let mut combined = Vec::new();
    if let Some(front) = extra_front {
        push_unique_dirs(&mut combined, [front.to_path_buf()]);
    }
    push_unique_dirs(&mut combined, dirs);
    std::env::join_paths(combined).unwrap_or_else(|_| std::env::var_os("PATH").unwrap_or_default())
}

pub fn search_path_env(extra_front: Option<&Path>) -> OsString {
    search_path_env_from(extra_front, search_dirs())
}

pub fn which(cmd: &str) -> Option<PathBuf> {
    find_executable(cmd, env_path_dirs())
        .or_else(|| find_executable(cmd, probed_shell_paths()))
        .or_else(|| find_executable(cmd, fallback_dirs(&home())))
        .or_else(|| find_executable(cmd, etc_paths_dirs()))
}

fn find_executable(cmd: &str, dirs: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    dirs.into_iter().find_map(|dir| {
        let candidate = dir.join(cmd);
        if !is_executable_file(&candidate) {
            return None;
        }
        std::path::absolute(candidate).ok()
    })
}

pub fn feeder_binary() -> PathBuf {
    let installed = home().join(".cargo/bin/feeder");
    let exe = std::env::current_exe().and_then(|p| p.canonicalize());
    let bundled = exe.as_deref().ok().and_then(bundled_feeder).filter(|cli| cli.is_file());
    match (bundled, exe) {
        (Some(cli), _) => cli,
        (None, Ok(exe)) if !exe.components().any(|c| c.as_os_str() == "target") => exe,
        _ if installed.exists() => installed,
        (None, Ok(exe)) => exe,
        (None, Err(_)) => installed,
    }
}

pub fn bundled_feeder(executable: &Path) -> Option<PathBuf> {
    let macos = executable.parent().filter(|dir| dir.ends_with("Contents/MacOS"))?;
    Some(macos.parent()?.join("Helpers/feeder"))
}

pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

pub fn cli_on_path(bin: &Path) -> Option<(PathBuf, bool)> {
    let found = which("feeder")?;
    Some((found.clone(), same_file(&found, bin)))
}

fn dir_in_paths(paths: &[PathBuf], target: &Path) -> bool {
    paths.iter().any(|dir| same_file(dir, target))
}

pub fn install_cli_link(bin: &Path) -> std::io::Result<(PathBuf, bool)> {
    let mut path_dirs: Vec<PathBuf> = Vec::new();
    push_unique_dirs(&mut path_dirs, env_path_dirs());
    push_unique_dirs(&mut path_dirs, probed_shell_paths());
    push_unique_dirs(&mut path_dirs, etc_paths_dirs());
    let target_dir = cli_link_dirs()
        .iter()
        .find(|dir| dir_in_paths(&path_dirs, dir) && dir_writable(dir))
        .cloned()
        .unwrap_or_else(|| home().join(".local/bin"));
    let link = install_cli_link_in(&target_dir, bin)?;
    Ok((link, dir_in_paths(&path_dirs, &target_dir)))
}

fn cli_link_dirs() -> [PathBuf; 4] {
    [home().join(".local/bin"), home().join(".cargo/bin"), PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin")]
}

fn install_cli_link_in(dir: &Path, bin: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let link = dir.join("feeder");
    let bin = std::path::absolute(bin)?;
    match std::os::unix::fs::symlink(&bin, &link) {
        Ok(()) => {
            let receipt = dir.join(".feeder-cli-link");
            let expected = bin.as_os_str().as_encoded_bytes();
            if let Err(error) = crate::atomic::create_private(&receipt, expected)
                && !read_regular_file(&receipt).is_some_and(|previous| previous == expected)
            {
                if std::fs::read_link(&link).is_ok_and(|target| target == bin) {
                    let _ = std::fs::remove_file(&link);
                }
                return Err(error);
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            if !std::fs::read_link(&link).is_ok_and(|target| target == bin) {
                return Err(std::io::Error::new(e.kind(), format!("A command already exists at {}.", link.display())));
            }
        }
        Err(e) => return Err(e),
    }
    Ok(link)
}

pub fn remove_cli_links() -> std::io::Result<()> {
    for dir in cli_link_dirs() {
        remove_cli_link_in(&dir)?;
    }
    Ok(())
}

fn remove_cli_link_in(dir: &Path) -> std::io::Result<()> {
    let receipt = dir.join(".feeder-cli-link");
    let Some(installed) = read_regular_file(&receipt) else { return Ok(()) };
    let link = dir.join("feeder");
    if std::fs::read_link(&link).is_ok_and(|target| target.as_os_str().as_encoded_bytes() == installed) {
        std::fs::remove_file(&link)?;
    }
    std::fs::remove_file(receipt)
}

fn dir_writable(dir: &Path) -> bool {
    let Ok(meta) = dir.metadata() else { return false };
    if !meta.is_dir() {
        return false;
    }
    let probe = dir.join(format!(".feeder-probe-{}-{:08x}", std::process::id(), fastrand::u32(..)));
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

pub(crate) fn read_regular_file(path: &Path) -> Option<Vec<u8>> {
    std::fs::symlink_metadata(path).ok()?.is_file().then(|| std::fs::read(path).ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::SetupScratch;

    #[test]
    fn cli_link_preserves_existing_commands_and_removes_only_managed_links() {
        let dir = SetupScratch::new();
        let target = dir.path().join("Feeder.app/Contents/Helpers/feeder");
        let command = dir.path().join("feeder");
        std::fs::write(&command, "existing command").unwrap();
        assert_eq!(install_cli_link_in(dir.path(), &target).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(&command).unwrap(), "existing command");

        std::fs::remove_file(&command).unwrap();
        std::os::unix::fs::symlink(&target, &command).unwrap();
        install_cli_link_in(dir.path(), &target).unwrap();
        remove_cli_link_in(dir.path()).unwrap();
        assert_eq!(std::fs::read_link(&command).unwrap(), target);

        std::fs::remove_file(&command).unwrap();
        install_cli_link_in(dir.path(), &target).unwrap();
        install_cli_link_in(dir.path(), &target).unwrap();
        remove_cli_link_in(dir.path()).unwrap();
        assert!(std::fs::symlink_metadata(&command).is_err());
    }

    #[test]
    fn cli_lookup_skips_non_executable_files() {
        let dir = std::env::temp_dir().join(format!("feeder-cli-lookup-{}-{:08x}", std::process::id(), fastrand::u32(..)));
        let shadow = dir.join("shadow");
        std::fs::create_dir_all(&shadow).expect("create fixture directories");
        let blocked = shadow.join("opencode");
        let runnable = dir.join("opencode");
        std::fs::write(&blocked, "").expect("create non-executable candidate");
        std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o644)).expect("clear execute bits");
        std::fs::write(&runnable, "#!/bin/sh\n").expect("create runnable candidate");
        std::fs::set_permissions(&runnable, std::fs::Permissions::from_mode(0o755)).expect("set execute bits");
        let found = find_executable("opencode", [shadow, dir.clone()]);
        std::fs::remove_dir_all(&dir).expect("remove fixtures");
        assert_eq!(found, Some(runnable));
    }

    #[test]
    fn parse_path_probe_ignores_shell_noise_and_extracts_dirs() {
        let output =
            format!("Last login: Mon Nov 23\nmotd\n{PATH_PROBE_START}/Users/a/.local/bin:/opt/homebrew/bin:{PATH_PROBE_END}\nbye\n");
        assert_eq!(parse_path_probe(&output), Some(vec![PathBuf::from("/Users/a/.local/bin"), PathBuf::from("/opt/homebrew/bin")]));
        assert_eq!(parse_path_probe("no markers here"), None);
        assert_eq!(parse_path_probe(&format!("{PATH_PROBE_START}{PATH_PROBE_END}")), None);
    }

    #[test]
    fn versioned_node_bins_prefers_newest_semver() {
        let base = std::env::temp_dir().join(format!("feeder-nvm-{}-{:08x}", std::process::id(), fastrand::u32(..)));
        let node = base.join(".nvm/versions/node");
        for ver in ["v18.19.0", "v22.2.1", "v20.11.0", "system"] {
            std::fs::create_dir_all(node.join(ver).join("bin")).unwrap();
        }
        let found = versioned_node_bins(&base);
        std::fs::remove_dir_all(&base).ok();
        assert_eq!(found, vec![node.join("v22.2.1/bin"), node.join("v20.11.0/bin"), node.join("v18.19.0/bin")]);
    }

    #[test]
    fn path_probe_reads_the_printed_path() {
        let script = format!("printf '{PATH_PROBE_START}/probe/a:/probe/b{PATH_PROBE_END}'");
        let dirs = run_path_probe(Path::new("/bin/sh"), &["-c", &script], Duration::from_secs(5));
        assert_eq!(dirs, Some(vec![PathBuf::from("/probe/a"), PathBuf::from("/probe/b")]));
    }

    #[test]
    fn path_probe_timeout_kills_the_shell_and_its_children() {
        let dir = std::env::temp_dir().join(format!("feeder-probe-{}-{:08x}", std::process::id(), fastrand::u32(..)));
        std::fs::create_dir_all(&dir).unwrap();
        let pid_file = dir.join("child.pid");
        let script = format!("sleep 30 & echo $! > '{}'; wait", pid_file.display());
        let started = Instant::now();
        let dirs = run_path_probe(Path::new("/bin/sh"), &["-c", &script], Duration::from_millis(300));
        assert_eq!(dirs, None);
        assert!(started.elapsed() < Duration::from_secs(5));
        let pid = std::fs::read_to_string(&pid_file).unwrap().trim().to_string();
        let child_alive = || Command::new("/bin/kill").args(["-0", &pid]).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
        let deadline = Instant::now() + Duration::from_secs(2);
        while child_alive() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let survived = child_alive();
        std::fs::remove_dir_all(&dir).ok();
        assert!(!survived, "the probe's background child {pid} outlived the timeout");
    }

    #[test]
    fn path_probe_success_still_stops_children_the_shell_left_behind() {
        let dir = std::env::temp_dir().join(format!("feeder-probe-ok-{}-{:08x}", std::process::id(), fastrand::u32(..)));
        std::fs::create_dir_all(&dir).unwrap();
        let pid_file = dir.join("child.pid");
        let script =
            format!("sleep 30 >/dev/null 2>&1 & echo $! > '{}'; printf '{PATH_PROBE_START}/probe/c{PATH_PROBE_END}'", pid_file.display());
        let dirs = run_path_probe(Path::new("/bin/sh"), &["-c", &script], Duration::from_secs(5));
        let pid = std::fs::read_to_string(&pid_file).unwrap().trim().to_string();
        let child_alive = || Command::new("/bin/kill").args(["-0", &pid]).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
        let deadline = Instant::now() + Duration::from_secs(2);
        while child_alive() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let survived = child_alive();
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(dirs, Some(vec![PathBuf::from("/probe/c")]));
        assert!(!survived, "the probe left background child {pid} running");
    }

    #[test]
    fn parse_etc_paths_skips_blank_lines() {
        assert_eq!(
            parse_etc_paths("\n  /usr/local/bin  \n# comment\n\n/usr/bin\n"),
            vec![PathBuf::from("/usr/local/bin"), PathBuf::from("/usr/bin")]
        );
    }

    #[test]
    fn search_path_env_prepends_extra_without_duplicates() {
        let joined = search_path_env_from(
            Some(Path::new("/extra/bin")),
            vec![PathBuf::from("/first/bin"), PathBuf::from("/extra/bin"), PathBuf::from("/second/bin")],
        );
        let parsed: Vec<PathBuf> = std::env::split_paths(&joined).collect();
        assert_eq!(parsed, vec![PathBuf::from("/extra/bin"), PathBuf::from("/first/bin"), PathBuf::from("/second/bin")]);
    }

    #[test]
    fn fallback_dirs_include_opencode_and_claude_local() {
        let h = Path::new("/tmp/feeder-home");
        let dirs = fallback_dirs(h);
        assert!(dirs.contains(&h.join(".opencode/bin")));
        assert!(dirs.contains(&h.join(".claude/local")));
        assert!(dirs.contains(&h.join(".local/bin")));
    }
}
