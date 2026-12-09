//! A compiled program that serves a stream hub, and the clients that drive
//! its socket (GH #1417, R5).
//!
//! A test builds a program (`build_source`), starts it with [`Server`] and
//! talks to it. The program is driven by files, not clocks: it reads the
//! command file `CTL/cmd`, runs the command it finds (and removes the
//! file), and ends when the command is `stop`, so a test says when each
//! step happens and holds the program's own teardown to account (a program
//! that does not exit within the wait is a hang, and fails the test). The
//! program writes what a test may wait for (`CTL/stats`) after every step.

#![allow(dead_code)]

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::harness;

#[path = "child.rs"]
mod child;

/// What the program printed and how it ended.
pub struct Finished {
    pub status: std::process::ExitStatus,
    pub stdout: String,
    pub stderr: String,
}

/// A running program: the port its hub listens on and the directory its
/// commands and statistics live in.
pub struct Server {
    child: Option<Child>,
    pub dir: PathBuf,
    pub port: u16,
}

impl Server {
    /// Run `bin` with `BIND` (`127.0.0.1:0`, the address its hub listens
    /// on) and `CTL` (the directory of its command file) in its
    /// environment, plus `env`, and read back the port the kernel gave the
    /// hub once it listens. (A port drawn here and handed over is free,
    /// not reserved: another test of a parallel run could bind it first,
    /// and a test that then connected would be talking to that one.)
    pub fn start(bin: &Path, env: &[(&str, &str)]) -> Server {
        Server::start_with_bind(bin, env, "127.0.0.1:0")
    }

    /// Run `bin` with its hub bound to `bind`, an address on the IPv4
    /// loopback or one with no host (`:0`, which the hub reads as the
    /// loopback, GH #2227), and read back the port the kernel gave it.
    pub fn start_with_bind(bin: &Path, env: &[(&str, &str)], bind: &str) -> Server {
        let mut s = Server::spawn(bin, env, bind, harness::unique_dir("wshub"), 0);
        let pid = s.child.as_ref().expect("running").id();
        // the hub binds in the program's birth: it is listening, or it has failed
        let start = Instant::now();
        loop {
            let on: Vec<std::net::SocketAddrV4> = child::listening_addrs(pid).into_iter().filter(|a| a.ip().is_loopback()).collect();
            assert!(on.len() <= 1, "one listener on the loopback: {on:?}");
            if let Some(a) = on.first() {
                s.port = a.port();
                return s;
            }
            if s.exited() {
                let done = s.wait(Duration::from_secs(5));
                panic!("the program never listened: {:?}\n{}{}", done.status, done.stdout, done.stderr);
            }
            assert!(start.elapsed() < Duration::from_secs(60), "the program never listened within 60 s");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Run `bin` with its hub bound to the IPv6 loopback, `[::1]:0`, and
    /// read back the port the kernel gave it (GH #2227: the hub reads the
    /// bind at its last colon, so the host is `::1`, not `[`).
    pub fn start_v6_loopback(bin: &Path, env: &[(&str, &str)]) -> Server {
        let mut s = Server::spawn(bin, env, "[::1]:0", harness::unique_dir("wshub6"), 0);
        let pid = s.child.as_ref().expect("running").id();
        let start = Instant::now();
        loop {
            let on: Vec<std::net::SocketAddrV6> = child::listening_addrs6(pid).into_iter().filter(|a| a.ip().is_loopback()).collect();
            assert!(on.len() <= 1, "one listener on the IPv6 loopback: {on:?}");
            if let Some(a) = on.first() {
                s.port = a.port();
                return s;
            }
            if s.exited() {
                let done = s.wait(Duration::from_secs(5));
                panic!("the program never listened on [::1]: {:?}\n{}{}", done.status, done.stdout, done.stderr);
            }
            assert!(start.elapsed() < Duration::from_secs(60), "the program never listened on [::1] within 60 s");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Run `bin` on exactly `port`, in `dir`.
    pub fn start_on(bin: &Path, env: &[(&str, &str)], port: u16, dir: PathBuf) -> Server {
        Server::spawn(bin, env, &format!("127.0.0.1:{port}"), dir, port)
    }

    fn spawn(bin: &Path, env: &[(&str, &str)], bind: &str, dir: PathBuf, port: u16) -> Server {
        let mut cmd = Command::new(bin);
        cmd.env("BIND", bind).env("CTL", &dir).stdout(Stdio::piped()).stderr(Stdio::piped());
        for (k, v) in env {
            cmd.env(k, v);
        }
        let child = cmd.spawn().expect("start the program");
        Server { child: Some(child), dir, port }
    }

    /// Tell the program to run `command`, and wait for it to have taken it.
    pub fn command(&self, command: &str) {
        let tmp = self.dir.join("cmd.tmp");
        std::fs::write(&tmp, command).expect("write the command");
        std::fs::rename(&tmp, self.dir.join("cmd")).expect("publish the command");
        let start = Instant::now();
        while self.dir.join("cmd").exists() {
            assert!(start.elapsed() < Duration::from_secs(20), "the program never took `{command}`");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The program's statistics (`key=value` lines), as last written.
    pub fn stats(&self) -> Vec<(String, i64)> {
        let text = std::fs::read_to_string(self.dir.join("stats")).unwrap_or_default();
        text.lines()
            .filter_map(|l| l.split_once('='))
            .filter_map(|(k, v)| v.trim().parse().ok().map(|v| (k.to_string(), v)))
            .collect()
    }

    pub fn stat(&self, key: &str) -> Option<i64> {
        self.stats().into_iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// Wait until the statistic `key` reads `want`.
    pub fn await_stat(&self, key: &str, want: i64) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(20) {
            if self.stat(key) == Some(want) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("`{key}` never read {want}; it reads {:?} in {:?}", self.stat(key), self.stats());
    }

    /// Wait until the statistic `key` reads `want`, for as long as it keeps
    /// moving: a step that is CPU work (a burst of large events) takes
    /// what the machine gives it, so the bound is on progress, not on the
    /// whole step. Fails when the value has not changed for 20 seconds.
    pub fn await_stat_progressing(&self, key: &str, want: i64) {
        let mut last = self.stat(key);
        let mut moved = Instant::now();
        while moved.elapsed() < Duration::from_secs(20) {
            let now = self.stat(key);
            if now == Some(want) {
                return;
            }
            if now != last {
                last = now;
                moved = Instant::now();
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("`{key}` never read {want}: it stopped at {last:?} in {:?}", self.stats());
    }

    /// Whether the program has exited.
    pub fn exited(&mut self) -> bool {
        match self.child.as_mut() {
            Some(c) => matches!(c.try_wait(), Ok(Some(_))),
            None => true,
        }
    }

    /// Ask the program to stop (its hub's `stop()` runs), wait for it to end,
    /// and hand back what it printed.
    pub fn finish(mut self) -> Finished {
        self.command("stop");
        self.wait(Duration::from_secs(30))
    }

    /// Wait for the program to end on its own.
    pub fn wait(&mut self, limit: Duration) -> Finished {
        let mut child = self.child.take().expect("running");
        let start = Instant::now();
        loop {
            if let Some(status) = child.try_wait().expect("wait") {
                let mut stdout = String::new();
                let mut stderr = String::new();
                if let Some(mut o) = child.stdout.take() {
                    let _ = o.read_to_string(&mut stdout);
                }
                if let Some(mut e) = child.stderr.take() {
                    let _ = e.read_to_string(&mut stderr);
                }
                return Finished { status, stdout, stderr };
            }
            if start.elapsed() > limit {
                let _ = child.kill();
                let _ = child.wait();
                panic!("the program did not exit within {limit:?} of being asked to stop");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
