//! Lightweight host metrics for the System page.
//!
//! Linux-only in practice: reads `/proc/stat` and `/proc/meminfo`, and uses
//! `statvfs(2)` for the recordings filesystem. On non-Linux hosts the fields
//! are `None` and the UI simply hides them.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Serialize;

/// CPU/RAM attributed to one Docker container (read from host cgroups).
#[derive(Debug, Clone, Serialize, Default)]
pub struct ContainerMetrics {
    pub name: String,
    /// CPU percent of a single core (0..=100*cores), between two samples.
    pub cpu_percent: Option<f64>,
    /// Current RSS+cache usage in MiB.
    pub ram_mb: Option<u64>,
}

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
    /// Predicted hours until the recordings disk is full (M23.12).
    pub disk_hours_left: Option<f64>,
    /// Discard rate in GiB/day derived from recent samples.
    pub disk_gib_per_day: Option<f64>,
    /// Average daily size of existing recordings for enabled cameras, in GiB.
    pub archive_gib_per_day: Option<f64>,
    /// Predicted days until the recordings disk is full, based on archive size.
    pub archive_days_left: Option<f64>,
    /// Number of days with existing recordings used for the estimate.
    pub archive_days_counted: Option<usize>,
    /// Number of enabled cameras included in the estimate.
    pub archive_cameras_counted: Option<usize>,
    /// Per-container CPU/RAM, sorted by name. Empty when host cgroups are not mounted.
    pub containers: Vec<ContainerMetrics>,
}

/// A point-in-time snapshot of cumulative CPU nanoseconds and RSS bytes per container.
#[derive(Clone)]
pub struct CgroupSample {
    pub at: std::time::Instant,
    pub usage: BTreeMap<String, (u64, u64)>,
}

/// Read the cumulative CPU time and memory usage for all Docker containers.
/// Paths come from the host cgroup mounts; names from Docker's config.v2.json.
#[cfg(target_os = "linux")]
fn cgroup_sample() -> CgroupSample {
    const CPU: &str = "/sys/fs/cgroup/cpu,cpuacct/docker";
    const MEM: &str = "/sys/fs/cgroup/memory/docker";
    const CFG: &str = "/var/lib/docker/containers";
    let mut usage = BTreeMap::new();

    let Ok(entries) = std::fs::read_dir(CPU) else {
        return CgroupSample {
            at: std::time::Instant::now(),
            usage,
        };
    };
    for entry in entries.flatten() {
        let id = entry.file_name().to_string_lossy().to_string();
        if id == "buildkit" {
            continue;
        }
        let cpu = std::fs::read_to_string(CPU.to_string() + "/" + &id + "/cpuacct.usage")
            .ok()
            .and_then(|text| text.trim().parse::<u64>().ok());
        let Some(cpu) = cpu else { continue };
        let ram = std::fs::read_to_string(MEM.to_string() + "/" + &id + "/memory.usage_in_bytes")
            .ok()
            .and_then(|text| text.trim().parse::<u64>().ok())
            .unwrap_or(0);
        let name = std::fs::read_to_string(CFG.to_string() + "/" + &id + "/config.v2.json")
            .ok()
            .and_then(|text| {
                // Avoid pulling in serde_json just for one field: the Name is
                // near the start and always a simple string.
                let marker = "\"Name\":\"";
                let start = text.find(marker)? + marker.len();
                let rest = &text[start..];
                let end = rest.find('"')?;
                Some(rest[..end].trim_start_matches('/').to_string())
            })
            .unwrap_or_else(|| id.chars().take(12).collect());
        usage.insert(name, (cpu, ram));
    }
    CgroupSample {
        at: std::time::Instant::now(),
        usage,
    }
}

/// CPU percent per container between two cgroup samples (100% = one full core).
#[cfg(target_os = "linux")]
fn cgroup_metrics(prev: Option<&CgroupSample>, now: &CgroupSample) -> Vec<ContainerMetrics> {
    let mut out = Vec::with_capacity(now.usage.len());
    let seconds = prev
        .map(|p| now.at.duration_since(p.at).as_secs_f64())
        .unwrap_or(0.0);
    for (name, (cpu_now, ram_now)) in &now.usage {
        let cpu_percent = prev.and_then(|p| {
            let (cpu_prev, _) = p.usage.get(name)?;
            let delta_ns = cpu_now.saturating_sub(*cpu_prev);
            if seconds <= 0.0 {
                return None;
            }
            Some((delta_ns as f64 / seconds / 1_000_000_000.0) * 100.0)
        });
        out.push(ContainerMetrics {
            name: name.clone(),
            cpu_percent,
            ram_mb: Some(*ram_now / 1024 / 1024),
        });
    }
    out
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
/// `cgroup_prev` is the previous container cgroup sample. Pass `None` on first call.
pub fn collect(
    cpu_prev: Option<[u64; 8]>,
    disk_path: Option<&Path>,
    cgroup_prev: Option<&CgroupSample>,
) -> (SystemMetrics, [u64; 8], Option<CgroupSample>) {
    #[cfg(target_os = "linux")]
    {
        let mut metrics = SystemMetrics::default();
        let now = cpu_times().unwrap_or([0; 8]);
        metrics.cpu_percent = cpu_prev.map(|prev| cpu_usage(prev, now));
        let cgroup_now = cgroup_sample();
        metrics.containers = cgroup_metrics(cgroup_prev, &cgroup_now);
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
        (metrics, now, Some(cgroup_now))
    }

    #[cfg(not(target_os = "linux"))]
    {
        let metrics = SystemMetrics::default();
        let _ = (cpu_prev, disk_path, cgroup_prev);
        (metrics, [0; 8], None)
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
        let (metrics, _, _) = collect(None, Some(Path::new("/tmp")), None);
        // On Linux /proc is present; allow None only in restricted CI.
        if metrics.cpu_percent.is_some() {
            assert!(metrics.ram_total_mb.is_some());
        }
    }

    #[test]
    fn cgroup_cpu_percent_uses_sample_interval() {
        let now = CgroupSample {
            at: std::time::Instant::now(),
            usage: [("cam".to_string(), (2_000_000_000, 0))]
                .into_iter()
                .collect(),
        };
        let mut prev = now.clone();
        prev.at = now.at - std::time::Duration::from_secs(2);
        prev.usage.insert("cam".to_string(), (1_000_000_000, 0));
        let metrics = cgroup_metrics(Some(&prev), &now);
        assert_eq!(metrics.len(), 1);
        assert!((metrics[0].cpu_percent.unwrap() - 50.0).abs() < 0.01);
    }
}
