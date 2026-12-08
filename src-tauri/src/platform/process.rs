//! A plugin owns its process group. Windows continues to use its Job Object.
use std::{
    os::unix::process::CommandExt,
    process::{Child, Command},
    time::{Duration, Instant},
};

pub fn configure(command: &mut Command) {
    command.process_group(0).env_remove("BBAR_PARENT_HWND");
}

pub fn stop(child: &mut Child, grace: Duration) {
    let pid = child.id() as libc::pid_t;
    let deadline = Instant::now() + grace;
    // Observe without reaping: the leader's PID must remain reserved until the
    // group is killed, even when it exits before its descendants.
    loop {
        let mut status: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut status,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if result != 0 || unsafe { status.si_pid() } == pid || Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // Helpers may spawn ordinary children; they must not daemonize into a new session.
    unsafe {
        libc::kill(-pid, libc::SIGKILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        process::Stdio,
    };

    #[test]
    fn stopping_a_group_reaps_descendants_even_after_the_leader_exits() {
        // The fixture descendant holds stdout open. EOF proves that it exited,
        // without unreliable kill(pid, 0) assertions about an orphan's zombie state.
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", "sleep 30 & echo ready; exit 0"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        configure(&mut command);
        let mut child = command.spawn().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "ready");
        assert_ne!(unsafe { libc::getpgid(child.id() as i32) }, unsafe {
            libc::getpgrp()
        });
        stop(&mut child, Duration::from_secs(1));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(stdout.read_line(&mut String::new()).unwrap());
        });
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), 0);
        assert!(child.try_wait().unwrap().is_some());
    }
}
