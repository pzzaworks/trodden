//! Runs git with an eye on the clock: an agent waits for the answer.

use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Instant;

pub fn command(repo: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    // Without this, git writes `é` in a path as `\303\251`.
    command.arg("-C").arg(repo).args(["-c", "core.quotePath=false"]).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    command
}

/// What git prints, or as much of it as came before `end`.
pub fn output(repo: &Path, args: &[&str], end: Instant) -> std::io::Result<Vec<u8>> {
    collect(&mut command(repo, args).spawn()?, end)
}

/// Reads a child until it ends or its time is up, and stops it then.
pub fn collect(child: &mut Child, end: Instant) -> std::io::Result<Vec<u8>> {
    let mut output = child.stdout.take().expect("a piped output");
    let (send, receive) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut part = vec![0; 1 << 16];
        while let Ok(count @ 1..) = output.read(&mut part) {
            if send.send(part[..count].to_vec()).is_err() {
                break;
            }
        }
    });
    let mut text = Vec::new();
    while let Ok(part) = receive.recv_timeout(end.saturating_duration_since(Instant::now())) {
        text.extend(part);
    }
    // It has ended by now, or has had its time. An error here only says that
    // it was already gone.
    child.kill().ok();
    child.wait()?;
    drop(receive);
    reader.join().ok();
    Ok(text)
}
