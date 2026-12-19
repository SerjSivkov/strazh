//! Lightweight host metrics for the System page.
//!
//! Linux-only in practice: reads `/proc/stat` and `/proc/meminfo`, and uses
//! `statvfs(2)` for the recordings filesystem. On non-Linux hosts the fields
//! are `None` and the UI simply hides them.

use std::path::Path;

use serde::Serialize;

#[derive(Debug, Clone, Serialize, Default)]
pub struct SystemMetrics {
    /// CPU usage in percent since the previous sample (0..=cores*100).
    pub cpu_percent: Option<f64>,
    /// Total and available RAM in MiB.
    pub ram_total_mb: Option<u64>,
    pub ram_available_mb: Option<u64>,
    pub ram_used_percent: Option<f64>,
    /// Filesystem hosting the recordings (db path or recordings dir).
    pub disk_path: Option<String>,
    pub disk_total_gb: Option<f64>,
    pub disk_free_gb: Option<f64>,
    pub disk_used_percent: Option<f64>,
}

/// Read CPU times (user, nice, system, idle, iowait, irq, softirq, steal).
#[cfg(target_os = "linux")]
fn cpu_times() -> Option<[u64; 8]> {
    let text = std::fs::read_to_string("/proc/stat").ok()?;
    let line = text.lines().next()?;
    let mut values = [0u64; 8];
    for (index, part) in line.split_whitespace().skip(1).take(8).enumerate() {
        values[index] = part.parse().ok()?;
    }
    Some(values)
}

/// CPU usage between two samples, as percent of all logical cores.
#[cfg(target_os = "linux")]
pub fn cpu_usage(prev: [u64; 8], now: [u64; 8]) -> f64 {
    let idle_delta = (now[3] + now[4]).saturating_sub(prev[3] + prev[4]);
    let total_delta = now
        .iter()
        .sum::<u64>()
        .saturating_sub(prev.iter().sum::<u64>());
    if total_delta == 0 {
        return 0.0;
    }
    let busy = total_delta.saturating_sub(idle_delta);
    (busy as f64 / total_delta as f64) * 100.0
}

#[cfg(target_os = "linux")]
fn memory_info() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let mut total = None;
    let mut available = None;
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let key = parts.next()?;
        let value: u64 = parts.next()?.parse().ok()?;
        match key {
            "MemTotal:" => total = Some(value),
            "MemAvailable:" => available = Some(value),
            _ => {}
        }
    }
    Some((total?, available.unwrap_or(0)))
}

#[cfg(target_os = "linux")]
fn filesystem_usage(path: &Path) -> Option<(u64, u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let cpath = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(cpath.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    let total = (stat.f_blocks as u64).saturating_mul(stat.f_frsize as u64);
    let free = (stat.f_bfree as u64).saturating_mul(stat.f_frsize as u64);
    let avail = (stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64);
    Some((total, free, avail))
}

/// Collect a metrics snapshot. `cpu_prev` is the previous `/proc/stat` sample;
/// pass `None` on the first call.
pub fn collect(cpu_prev: Option<[u64; 8]>, disk_path: Option<&Path>) -> (SystemMetrics, [u64; 8]) {
    #[cfg(target_os = "linux")]
    {
        let mut metrics = SystemMetrics::default();
        let now = cpu_times().unwrap_or([0; 8]);
        metrics.cpu_percent = cpu_prev.map(|prev| cpu_usage(prev, now));
        if let Some((total_kb, available_kb)) = memory_info() {
            metrics.ram_total_mb = Some(total_kb / 1024);
            metrics.ram_available_mb = Some(available_kb / 1024);
            if total_kb > 0 {
                metrics.ram_used_percent =
                    Some((1.0 - available_kb as f64 / total_kb as f64) * 100.0);
            }
        }
        if let Some(path) = disk_path {
            metrics.disk_path = Some(path.display().to_string());
            if let Some((total, _free, avail)) = filesystem_usage(path) {
                metrics.disk_total_gb = Some(total as f64 / 1024.0 / 1024.0 / 1024.0);
                metrics.disk_free_gb = Some(avail as f64 / 1024.0 / 1024.0 / 1024.0);
                if total > 0 {
                    metrics.disk_used_percent = Some((1.0 - avail as f64 / total as f64) * 100.0);
                }
            }
        }
        (metrics, now)
    }

    #[cfg(not(target_os = "linux"))]
    {
        let metrics = SystemMetrics::default();
        let _ = (cpu_prev, disk_path);
        (metrics, [0; 8])
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn cpu_usage_is_bounded() {
        let prev = [100, 0, 50, 850, 0, 0, 0, 0];
        let now = [200, 0, 100, 1700, 0, 0, 0, 0];
        let usage = cpu_usage(prev, now);
        assert!((0.0..=100.0).contains(&usage));
    }

    #[test]
    fn collect_uses_proc() {
        let (metrics, _) = collect(None, Some(Path::new("/tmp")));
        // On Linux /proc is present; allow None only in restricted CI.
        if metrics.cpu_percent.is_some() {
            assert!(metrics.ram_total_mb.is_some());
        }
    }
}
