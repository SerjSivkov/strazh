//! Self-restart via the Docker Engine API over a Unix socket (opt-in).
//!
//! Enabled only when `STRAZH_RESTART_SOCK` is set (e.g.
//! `/var/run/docker.sock`) and the socket is mounted into the container.
//! The target container name is read from `STRAZH_CONTAINER_NAME` (default
//! `strazh`). No shell commands are executed.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

/// Attempt to restart the current container via Docker Engine API.
/// Returns `Ok(())` when Docker accepted the restart request, or an error
/// message suitable for the API response.
pub fn restart_self() -> Result<(), String> {
    // M18.3: explicit kill switch for deployments that mount docker.sock for
    // other reasons but do not want UI-triggered restarts.
    let enabled = std::env::var("STRAZH_RESTART_ENABLED").unwrap_or_else(|_| "1".into());
    if enabled != "1" && !enabled.eq_ignore_ascii_case("true") {
        return Err("restart is disabled by STRAZH_RESTART_ENABLED".to_string());
    }
    let sock = std::env::var("STRAZH_RESTART_SOCK").map_err(|_| {
        "restart is disabled (set STRAZH_RESTART_SOCK and mount docker.sock)".to_string()
    })?;
    let name = std::env::var("STRAZH_CONTAINER_NAME").unwrap_or_else(|_| "strazh".to_string());
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err("invalid container name".to_string());
    }

    let mut stream =
        UnixStream::connect(&sock).map_err(|error| format!("docker socket connect: {error}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .map_err(|error| error.to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_secs(10)))
        .map_err(|error| error.to_string())?;

    let request = format!(
        "POST /v1.41/containers/{name}/restart HTTP/1.1\r\n\
         Host: docker\r\n\
         Connection: close\r\n\
         Content-Length: 0\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("docker request failed: {error}"))?;

    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .map_err(|error| format!("docker response read failed: {error}"))?;
    let status = response
        .lines()
        .next()
        .unwrap_or("")
        .split_whitespace()
        .nth(1)
        .unwrap_or("");
    match status {
        "204" | "200" => Ok(()),
        other => Err(format!("docker restart returned {other}")),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn container_name_validation() {
        assert!("strazh-1"
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        assert!(!"../other"
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    }
}
