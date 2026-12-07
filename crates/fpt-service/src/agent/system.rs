//! Host operating-system and hardware metadata reported by the Agent.

use crate::agent::spec::AgentSystemInfo;

pub fn collect() -> AgentSystemInfo {
    AgentSystemInfo {
        hostname: hostname(),
        os: std::env::consts::OS.to_string(),
        os_version: os_version(),
        arch: std::env::consts::ARCH.to_string(),
        cpu_model: cpu_model(),
        cpu_count: std::thread::available_parallelism()
            .map(|count| count.get() as u32)
            .unwrap_or(0),
        memory_bytes: memory_bytes(),
    }
}

fn hostname() -> String {
    #[cfg(target_os = "linux")]
    {
        if let Ok(value) = std::fs::read_to_string("/proc/sys/kernel/hostname") {
            let value = value.trim();
            if !value.is_empty() {
                return value.to_string();
            }
        }
    }
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_default()
}

fn os_version() -> String {
    #[cfg(target_os = "linux")]
    {
        if let Ok(value) = std::fs::read_to_string("/etc/os-release") {
            for line in value.lines() {
                if let Some(rest) = line.strip_prefix("PRETTY_NAME=") {
                    return rest.trim_matches('"').to_string();
                }
            }
        }
        if let Ok(value) = std::fs::read_to_string("/proc/sys/kernel/osrelease") {
            let value = value.trim();
            if !value.is_empty() {
                return value.to_string();
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        return std::env::var("MACOSX_DEPLOYMENT_TARGET").unwrap_or_default();
    }
    String::new()
}

fn cpu_model() -> String {
    #[cfg(target_os = "linux")]
    {
        if let Ok(value) = std::fs::read_to_string("/proc/cpuinfo") {
            for line in value.lines() {
                if let Some(rest) = line.strip_prefix("model name") {
                    if let Some((_, model)) = rest.split_once(':') {
                        let model = model.trim();
                        if !model.is_empty() {
                            return model.to_string();
                        }
                    }
                }
            }
        }
    }
    String::new()
}

fn memory_bytes() -> u64 {
    #[cfg(target_os = "linux")]
    {
        if let Ok(value) = std::fs::read_to_string("/proc/meminfo") {
            for line in value.lines() {
                if let Some(rest) = line.strip_prefix("MemTotal:") {
                    let kb = rest
                        .split_whitespace()
                        .next()
                        .and_then(|value| value.parse::<u64>().ok());
                    if let Some(kb) = kb {
                        return kb.saturating_mul(1024);
                    }
                }
            }
        }
    }
    0
}
