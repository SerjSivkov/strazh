//! P1.6: bounded execution for short-lived ffmpeg subprocesses used by the
//! API (frame extraction, clip remux). A stuck ffmpeg must not pin a
//! `spawn_blocking` thread forever.

use std::io;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// Default deadline for one-shot ffmpeg jobs.
pub const FFMPEG_TIMEOUT: Duration = Duration::from_secs(60);

/// Run a command and collect its output, killing it if it exceeds `timeout`.
/// stderr is captured; stdin is closed.
pub fn output_with_timeout(command: &mut Command, timeout: Duration) -> io::Result<Output> {
    let child = command
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;

    let pid = child.id();
    let child = std::sync::Arc::new(std::sync::Mutex::new(Some(child)));
    let child_for_thread = std::sync::Arc::clone(&child);
    let (tx, rx) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        let output = child_for_thread
            .lock()
            .ok()
            .and_then(|mut guard| guard.take())
            .and_then(|child| child.wait_with_output().ok());
        let _ = tx.send(output);
    });

    match rx.recv_timeout(timeout) {
        Ok(Some(result)) => {
            let _ = handle.join();
            Ok(result)
        }
        Ok(None) => {
            let _ = handle.join();
            Err(io::Error::other("ffmpeg output failed"))
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            // The worker thread holds the mutex while blocked in
            // wait_with_output(), so signal the process by PID instead.
            #[cfg(unix)]
            unsafe {
                libc::kill(pid as i32, libc::SIGKILL);
            }
            #[cfg(not(unix))]
            let _ = pid;
            let _ = handle.join();
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("ffmpeg exceeded {timeout:?}"),
            ))
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(io::Error::other("ffmpeg thread died")),
    }
}
