use std::io::{self, BufRead, Read};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};

pub fn start_in_new_session(cmd: &mut Command) {
    unsafe {
        cmd.pre_exec(|| if libc::setsid() == -1 { Err(io::Error::last_os_error()) } else { Ok(()) });
    }
}

pub fn is_alive(pid: i64) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
    if pid <= 0 {
        return false;
    }
    let rc = unsafe { libc::kill(pid, 0) };
    rc == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

pub fn wait_for_exit(id: u32) -> io::Result<()> {
    wait_without_reaping(id, libc::WEXITED | libc::WNOWAIT).map(|_| ())
}

pub fn has_exited(id: u32) -> io::Result<bool> {
    match wait_without_reaping(id, libc::WEXITED | libc::WNOHANG | libc::WNOWAIT) {
        Err(error) if error.kind() == io::ErrorKind::Interrupted => Ok(false),
        result => result,
    }
}

fn wait_without_reaping(id: u32, flags: libc::c_int) -> io::Result<bool> {
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    if unsafe { libc::waitid(libc::P_PID, id, &mut info, flags) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { info.si_pid() } != 0)
}

pub fn terminate_group(child: &mut Child) -> io::Result<ExitStatus> {
    if let Ok(group) = libc::pid_t::try_from(child.id())
        && group > 0
    {
        unsafe { libc::kill(-group, libc::SIGKILL) };
    }
    let _ = child.kill();
    child.wait()
}

const CAPTURE_LIMIT: usize = 64 * 1024;

#[derive(Debug)]
pub struct Captured {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
}

pub fn capture_with_limit(cmd: &mut Command, timeout: Duration, limit: usize) -> io::Result<Captured> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    let (tx, rx) = std::sync::mpsc::channel();
    let drains =
        spawn_drain(child.stdout.take(), 0, limit, tx.clone()).and_then(|()| spawn_drain(child.stderr.take(), 1, limit, tx.clone()));
    if let Err(error) = drains {
        let _ = terminate_group(&mut child);
        return Err(error);
    }
    drop(tx);
    let started = Instant::now();
    loop {
        match has_exited(child.id()) {
            Ok(true) => break,
            Ok(false) if started.elapsed() < timeout => std::thread::sleep(Duration::from_millis(15)),
            Ok(false) => {
                let _ = terminate_group(&mut child);
                return Err(io::Error::new(io::ErrorKind::TimedOut, "the command did not finish in time"));
            }
            Err(error) => {
                let _ = terminate_group(&mut child);
                return Err(error);
            }
        }
    }
    let status = terminate_group(&mut child)?;
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let (mut stdout_truncated, mut stderr_truncated) = (false, false);
    for _ in 0..2 {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok((0, bytes, truncated)) => (stdout, stdout_truncated) = (bytes, truncated),
            Ok((_, bytes, truncated)) => (stderr, stderr_truncated) = (bytes, truncated),
            Err(_) => break,
        }
    }
    Ok(Captured { status, stdout, stderr, stdout_truncated, stderr_truncated })
}

pub fn output_with_timeout(cmd: &mut Command, timeout: Duration) -> io::Result<Output> {
    start_in_new_session(cmd);
    let captured = capture_with_limit(cmd, timeout, CAPTURE_LIMIT)?;
    Ok(Output { status: captured.status, stdout: captured.stdout, stderr: captured.stderr })
}

pub fn forward_lines<R, F>(pipe: R, max_line: u64, thread_name: &str, mut on_line: F) -> io::Result<()>
where
    R: Read + Send + 'static,
    F: FnMut(&[u8]) -> bool + Send + 'static,
{
    std::thread::Builder::new().name(thread_name.into()).spawn(move || {
        let mut reader = io::BufReader::new(pipe);
        let mut line = Vec::new();
        loop {
            line.clear();
            let Ok(bytes) = (&mut reader).take(max_line).read_until(b'\n', &mut line) else { break };
            if bytes == 0 || (!line.ends_with(b"\n") && bytes as u64 == max_line) {
                break;
            }
            if !on_line(&line) {
                break;
            }
        }
    })?;
    Ok(())
}

fn spawn_drain<R: Read + Send + 'static>(
    pipe: Option<R>,
    tag: u8,
    limit: usize,
    tx: std::sync::mpsc::Sender<(u8, Vec<u8>, bool)>,
) -> io::Result<()> {
    std::thread::Builder::new().name("feeder-command-output".into()).spawn(move || {
        let mut buf = Vec::new();
        let mut truncated = false;
        if let Some(mut pipe) = pipe {
            let _ = (&mut pipe).take(limit as u64).read_to_end(&mut buf);
            let mut extra = [0u8; 1];
            if matches!(pipe.read(&mut extra), Ok(1..)) {
                truncated = true;
            }
            let _ = io::copy(&mut pipe, &mut io::sink());
        }
        let _ = tx.send((tag, buf, truncated));
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Read};
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn terminating_the_group_closes_pipes_held_by_its_children() {
        let mut child = Command::new("/bin/sh")
            .args(["-c", "/bin/sleep 5 & printf 'provider finished\\n'"])
            .process_group(0)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let started = Instant::now();
        while !has_exited(child.id()).unwrap() && started.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(terminate_group(&mut child).unwrap().success());
        let mut output = String::new();
        child.stdout.take().unwrap().read_to_string(&mut output).unwrap();
        assert_eq!(output, "provider finished\n");
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn capturing_caps_output_and_reports_truncation() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "printf abcdefgh"]).process_group(0);
        let captured = capture_with_limit(&mut cmd, Duration::from_secs(2), 4).unwrap();
        assert!(captured.status.success());
        assert_eq!(captured.stdout, b"abcd");
        assert!(captured.stdout_truncated);
        assert!(!captured.stderr_truncated);
    }

    #[test]
    fn capturing_kills_a_command_that_outlives_its_timeout() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "sleep 5"]).process_group(0);
        let started = Instant::now();
        let error = capture_with_limit(&mut cmd, Duration::from_millis(150), 1024).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn forwarding_lines_stops_at_the_caller_and_the_line_cap() {
        let (tx, rx) = std::sync::mpsc::channel();
        forward_lines(Cursor::new(b"one\ntwo\nthree\n".to_vec()), 64, "test-lines", move |line| {
            tx.send(String::from_utf8_lossy(line).trim_end().to_string()).unwrap();
            !line.starts_with(b"two")
        })
        .unwrap();
        assert_eq!(rx.iter().collect::<Vec<_>>(), ["one", "two"]);

        let (tx, rx) = std::sync::mpsc::channel();
        forward_lines(Cursor::new(b"ok\n0123456789\n".to_vec()), 5, "test-cap", move |line| {
            tx.send(line.len()).unwrap();
            true
        })
        .unwrap();
        assert_eq!(rx.iter().collect::<Vec<_>>(), [3]);
    }

    #[test]
    fn a_new_session_makes_the_child_its_own_group_leader() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "ps -o pgid= -p $$"]).stdout(Stdio::piped());
        start_in_new_session(&mut cmd);
        let child = cmd.spawn().unwrap();
        let id = child.id();
        let output = child.wait_with_output().unwrap();
        let group: u32 = String::from_utf8_lossy(&output.stdout).trim().parse().unwrap();
        assert_eq!(group, id, "the child should lead its own process group");
    }

    #[test]
    fn liveness_tracks_a_real_process() {
        let mut child = Command::new("/bin/sleep").arg("5").spawn().unwrap();
        let pid = i64::from(child.id());
        assert!(is_alive(pid));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(!is_alive(pid), "pid {pid} was reaped but still reports alive");
        assert!(!is_alive(1_i64 << 40), "a pid outside pid_t's range is never alive");
        assert!(!is_alive(0), "pid 0 means the caller's process group, not a process");
        assert!(!is_alive(-1), "pid -1 means every process, not one process");
    }
}
