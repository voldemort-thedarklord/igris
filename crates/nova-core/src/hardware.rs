use serde::{Deserialize, Serialize};
use sysinfo::{Disks, System};
use ts_rs::TS;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub struct GpuInfo {
    pub name: String,
    #[ts(type = "number | null")]
    pub vram_mb: Option<u64>,
    pub vendor: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HardwareInfo {
    #[ts(type = "number")]
    pub total_ram_bytes: u64,
    #[ts(type = "number")]
    pub available_ram_bytes: u64,
    pub cpu_brand: String,
    pub cpu_cores: usize,
    #[ts(type = "number")]
    pub free_disk_bytes: u64,
    pub models_dir: String,
    pub gpu: Option<GpuInfo>,
}

/// Resolves the directory where Ollama stores downloaded models.
pub fn resolve_models_dir() -> std::path::PathBuf {
    if let Ok(custom) = std::env::var("OLLAMA_MODELS") {
        if !custom.trim().is_empty() {
            return std::path::PathBuf::from(custom);
        }
    }
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        return std::path::PathBuf::from(home).join(".ollama").join("models");
    }
    std::env::temp_dir()
}

/// Computes available disk space on the mount containing `path` (or its closest existing ancestor).
pub fn free_disk_bytes_for(path: &std::path::Path) -> u64 {
    let mut probe = path.to_path_buf();
    while !probe.exists() {
        if !probe.pop() {
            break;
        }
    }
    let disks = Disks::new_with_refreshed_list();
    let mut best_len = 0usize;
    let mut best_space = 0u64;
    for d in disks.list() {
        let mount = d.mount_point();
        if probe.starts_with(mount) {
            let len = mount.as_os_str().len();
            if len >= best_len {
                best_len = len;
                best_space = d.available_space();
            }
        }
    }
    if best_len > 0 {
        best_space
    } else {
        disks
            .list()
            .iter()
            .map(|d| d.available_space())
            .max()
            .unwrap_or(0)
    }
}

/// Parses output of `nvidia-smi --query-gpu=name,memory.total --format=csv,noheader,nounits`.
pub fn parse_nvidia_smi_output(output: &str) -> Option<GpuInfo> {
    let mut best: Option<GpuInfo> = None;
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.splitn(2, ',');
        let name = parts.next()?.trim();
        let vram_str = parts.next()?.trim();
        if name.is_empty() {
            continue;
        }
        let vram_mb = vram_str.parse::<u64>().ok();
        let candidate = GpuInfo {
            name: name.to_string(),
            vram_mb,
            vendor: "NVIDIA".to_string(),
        };
        let replace = match &best {
            None => true,
            Some(prev) => candidate.vram_mb.unwrap_or(0) > prev.vram_mb.unwrap_or(0),
        };
        if replace {
            best = Some(candidate);
        }
    }
    best
}

/// Parses JSON output from PowerShell `Get-CimInstance Win32_VideoController | Select-Object Name,AdapterRAM | ConvertTo-Json`.
/// Note: `AdapterRAM` in Win32_VideoController is a 32-bit unsigned integer capped at 4 GiB,
/// so we intentionally return `vram_mb: None` for tiering safety and rely on system RAM instead.
pub fn parse_windows_cim_gpu_json(json_str: &str) -> Option<GpuInfo> {
    let parsed: serde_json::Value = serde_json::from_str(json_str.trim()).ok()?;
    let pick_name = |obj: &serde_json::Value| -> Option<String> {
        obj.get("Name")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };

    let name = match parsed {
        serde_json::Value::Array(arr) => arr.iter().find_map(pick_name)?,
        serde_json::Value::Object(_) => pick_name(&parsed)?,
        _ => return None,
    };

    let upper = name.to_uppercase();
    let vendor = if upper.contains("NVIDIA") {
        "NVIDIA"
    } else if upper.contains("AMD") || upper.contains("RADEON") {
        "AMD"
    } else if upper.contains("INTEL") {
        "Intel"
    } else {
        "Unknown"
    };

    Some(GpuInfo {
        name,
        vram_mb: None,
        vendor: vendor.to_string(),
    })
}

fn detect_gpu() -> Option<GpuInfo> {
    let mut cmd = std::process::Command::new("nvidia-smi");
    cmd.args([
        "--query-gpu=name,memory.total",
        "--format=csv,noheader,nounits",
    ]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    if let Ok(out) = cmd.output() {
        if out.status.success() {
            let stdout = String::from_utf8_lossy(&out.stdout);
            if let Some(gpu) = parse_nvidia_smi_output(&stdout) {
                return Some(gpu);
            }
        }
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut ps = std::process::Command::new("powershell");
        ps.args([
            "-NoProfile",
            "-Command",
            "Get-CimInstance Win32_VideoController | Select-Object Name,AdapterRAM | ConvertTo-Json",
        ]);
        ps.creation_flags(0x08000000);
        if let Ok(out) = ps.output() {
            if out.status.success() {
                let stdout = String::from_utf8_lossy(&out.stdout);
                if let Some(gpu) = parse_windows_cim_gpu_json(&stdout) {
                    return Some(gpu);
                }
            }
        }
    }

    None
}

pub fn detect_hardware() -> HardwareInfo {
    let mut sys = System::new_all();
    sys.refresh_memory();
    sys.refresh_cpu_all();

    let total_ram_bytes = sys.total_memory();
    let available_ram_bytes = sys.available_memory();
    let cpu_cores = sys.cpus().len().max(1);
    let cpu_brand = sys
        .cpus()
        .first()
        .map(|c| c.brand().trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Unknown CPU".to_string());

    let models_dir = resolve_models_dir();
    let free_disk_bytes = free_disk_bytes_for(&models_dir);
    let gpu = detect_gpu();

    HardwareInfo {
        total_ram_bytes,
        available_ram_bytes,
        cpu_brand,
        cpu_cores,
        free_disk_bytes,
        models_dir: models_dir.to_string_lossy().to_string(),
        gpu,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nvidia_smi_single_and_multi_gpu() {
        let single = "NVIDIA GeForce RTX 4070, 12282\n";
        let g = parse_nvidia_smi_output(single).unwrap();
        assert_eq!(g.name, "NVIDIA GeForce RTX 4070");
        assert_eq!(g.vram_mb, Some(12282));
        assert_eq!(g.vendor, "NVIDIA");

        let multi = "NVIDIA GeForce GTX 1650, 4096\nNVIDIA GeForce RTX 3090, 24576\n";
        let best = parse_nvidia_smi_output(multi).unwrap();
        assert_eq!(best.name, "NVIDIA GeForce RTX 3090");
        assert_eq!(best.vram_mb, Some(24576));

        assert!(parse_nvidia_smi_output("").is_none());
    }

    #[test]
    fn parses_windows_cim_gpu_json_without_trusting_adapter_ram() {
        let json = r#"[{"Name": "AMD Radeon RX 7800 XT", "AdapterRAM": 4293918720}]"#;
        let g = parse_windows_cim_gpu_json(json).unwrap();
        assert_eq!(g.name, "AMD Radeon RX 7800 XT");
        assert_eq!(g.vendor, "AMD");
        assert_eq!(g.vram_mb, None);
    }
}
