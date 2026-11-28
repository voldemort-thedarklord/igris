use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::hardware::HardwareInfo;

const GIB: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub enum ModelTier {
    Small,
    Mid,
    Strong,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CatalogModel {
    pub tag: String,
    pub label: String,
    pub tier: ModelTier,
    #[ts(type = "number")]
    pub approx_size_bytes: u64,
    pub supports_tools: bool,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ModelRecommendation {
    pub tier: ModelTier,
    pub model: CatalogModel,
    pub alternatives: Vec<CatalogModel>,
    pub reason: String,
}

pub fn model_catalog() -> Vec<CatalogModel> {
    vec![
        CatalogModel {
            tag: "qwen2.5:1.5b".to_string(),
            label: "Qwen 2.5 (1.5B)".to_string(),
            tier: ModelTier::Small,
            approx_size_bytes: 1_000_000_000,
            supports_tools: true,
            description: "Ultra-lightweight model for low-RAM machines (~1.0 GB).".to_string(),
        },
        CatalogModel {
            tag: "qwen2.5:3b".to_string(),
            label: "Qwen 2.5 (3B)".to_string(),
            tier: ModelTier::Small,
            approx_size_bytes: 1_900_000_000,
            supports_tools: true,
            description: "Fast small model with reliable tool calling (~1.9 GB).".to_string(),
        },
        CatalogModel {
            tag: "llama3.2:3b".to_string(),
            label: "Llama 3.2 (3B)".to_string(),
            tier: ModelTier::Small,
            approx_size_bytes: 2_000_000_000,
            supports_tools: true,
            description: "Compact Meta Llama 3.2 with tool support (~2.0 GB).".to_string(),
        },
        CatalogModel {
            tag: "qwen2.5:7b".to_string(),
            label: "Qwen 2.5 (7B)".to_string(),
            tier: ModelTier::Mid,
            approx_size_bytes: 4_700_000_000,
            supports_tools: true,
            description: "Balanced 7B assistant with strong reasoning & tool calling (~4.7 GB)."
                .to_string(),
        },
        CatalogModel {
            tag: "llama3.1:8b".to_string(),
            label: "Llama 3.1 (8B)".to_string(),
            tier: ModelTier::Mid,
            approx_size_bytes: 4_900_000_000,
            supports_tools: true,
            description: "General-purpose 8B model with tool support (~4.9 GB).".to_string(),
        },
        CatalogModel {
            tag: "qwen2.5:14b".to_string(),
            label: "Qwen 2.5 (14B)".to_string(),
            tier: ModelTier::Strong,
            approx_size_bytes: 9_000_000_000,
            supports_tools: true,
            description: "High-capability 14B model for workstations (~9.0 GB).".to_string(),
        },
        CatalogModel {
            tag: "qwen2.5:32b".to_string(),
            label: "Qwen 2.5 (32B)".to_string(),
            tier: ModelTier::Strong,
            approx_size_bytes: 20_000_000_000,
            supports_tools: true,
            description: "Flagship 32B local model for high-VRAM / 64 GB+ systems (~20 GB)."
                .to_string(),
        },
    ]
}

fn find_model(catalog: &[CatalogModel], tag: &str) -> CatalogModel {
    catalog
        .iter()
        .find(|m| m.tag == tag)
        .cloned()
        .expect("catalog tag must exist")
}

/// Selects a recommended tool-capable model based on detected VRAM and system RAM.
pub fn pick_tier(hw: &HardwareInfo) -> ModelRecommendation {
    let catalog = model_catalog();
    let vram_gb = hw
        .gpu
        .as_ref()
        .and_then(|g| g.vram_mb)
        .map(|mb| mb as f64 / 1024.0);
    let ram_gb = hw.total_ram_bytes as f64 / GIB as f64;

    if vram_gb.is_some_and(|v| v >= 23.5) || ram_gb >= 63.0 {
        return ModelRecommendation {
            tier: ModelTier::Strong,
            model: find_model(&catalog, "qwen2.5:32b"),
            alternatives: vec![find_model(&catalog, "qwen2.5:14b")],
            reason: format!(
                "High-capacity hardware detected ({:.1} GB RAM{}).",
                ram_gb,
                vram_gb
                    .map(|v| format!(", {:.1} GB VRAM", v))
                    .unwrap_or_default()
            ),
        };
    }

    if vram_gb.is_some_and(|v| v >= 11.5) || ram_gb >= 31.0 {
        return ModelRecommendation {
            tier: ModelTier::Strong,
            model: find_model(&catalog, "qwen2.5:14b"),
            alternatives: vec![
                find_model(&catalog, "qwen2.5:7b"),
                find_model(&catalog, "llama3.1:8b"),
            ],
            reason: format!(
                "Strong hardware detected ({:.1} GB RAM{}).",
                ram_gb,
                vram_gb
                    .map(|v| format!(", {:.1} GB VRAM", v))
                    .unwrap_or_default()
            ),
        };
    }

    if vram_gb.is_some_and(|v| v >= 5.8) || ram_gb >= 11.5 {
        return ModelRecommendation {
            tier: ModelTier::Mid,
            model: find_model(&catalog, "qwen2.5:7b"),
            alternatives: vec![
                find_model(&catalog, "llama3.1:8b"),
                find_model(&catalog, "qwen2.5:3b"),
            ],
            reason: format!(
                "Mid-tier hardware detected ({:.1} GB RAM{}).",
                ram_gb,
                vram_gb
                    .map(|v| format!(", {:.1} GB VRAM", v))
                    .unwrap_or_default()
            ),
        };
    }

    if ram_gb >= 5.8 {
        return ModelRecommendation {
            tier: ModelTier::Small,
            model: find_model(&catalog, "qwen2.5:3b"),
            alternatives: vec![
                find_model(&catalog, "llama3.2:3b"),
                find_model(&catalog, "qwen2.5:1.5b"),
            ],
            reason: format!("Compact memory footprint ({:.1} GB RAM).", ram_gb),
        };
    }

    ModelRecommendation {
        tier: ModelTier::Small,
        model: find_model(&catalog, "qwen2.5:1.5b"),
        alternatives: vec![find_model(&catalog, "qwen2.5:3b")],
        reason: format!("Low-RAM system ({:.1} GB RAM) — using 1.5B model.", ram_gb),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiskCheckResult {
    pub ok: bool,
    #[ts(type = "number")]
    pub free_bytes: u64,
    #[ts(type = "number")]
    pub required_bytes: u64,
}

/// Checks if free disk space covers `model_size_bytes * 1.2 + 1 GiB`.
pub fn disk_ok(free_bytes: u64, model_size_bytes: u64) -> bool {
    let required = ((model_size_bytes as f64) * 1.2) as u64 + GIB;
    free_bytes >= required
}

pub fn check_disk_for_tag(free_bytes: u64, tag: &str) -> DiskCheckResult {
    let est = estimated_size_for_tag(tag);
    let required = ((est as f64) * 1.2) as u64 + GIB;
    DiskCheckResult {
        ok: disk_ok(free_bytes, est),
        free_bytes,
        required_bytes: required,
    }
}

pub fn estimated_size_for_tag(tag: &str) -> u64 {
    model_catalog()
        .into_iter()
        .find(|m| m.tag == tag)
        .map(|m| m.approx_size_bytes)
        .unwrap_or(4_000_000_000)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::GpuInfo;

    fn make_hw(ram_gb: u64, vram_mb: Option<u64>) -> HardwareInfo {
        HardwareInfo {
            total_ram_bytes: ram_gb * GIB,
            available_ram_bytes: (ram_gb * GIB) / 2,
            cpu_brand: "Test CPU".into(),
            cpu_cores: 8,
            free_disk_bytes: 50 * GIB,
            models_dir: "/tmp".into(),
            gpu: vram_mb.map(|mb| GpuInfo {
                name: "Test GPU".into(),
                vram_mb: Some(mb),
                vendor: "NVIDIA".into(),
            }),
        }
    }

    #[test]
    fn tier_picker_boundaries() {
        assert_eq!(pick_tier(&make_hw(4, None)).model.tag, "qwen2.5:1.5b");
        assert_eq!(pick_tier(&make_hw(8, None)).model.tag, "qwen2.5:3b");
        assert_eq!(pick_tier(&make_hw(16, None)).model.tag, "qwen2.5:7b");
        assert_eq!(pick_tier(&make_hw(32, None)).model.tag, "qwen2.5:14b");
        assert_eq!(pick_tier(&make_hw(64, None)).model.tag, "qwen2.5:32b");

        // GPU VRAM promotes tier even on lower RAM
        assert_eq!(pick_tier(&make_hw(8, Some(8192))).model.tag, "qwen2.5:7b");
        assert_eq!(
            pick_tier(&make_hw(16, Some(12288))).model.tag,
            "qwen2.5:14b"
        );
        assert_eq!(
            pick_tier(&make_hw(16, Some(24576))).model.tag,
            "qwen2.5:32b"
        );
    }

    #[test]
    fn disk_check_enforces_headroom() {
        let model_size = 5_000_000_000; // 5 GB -> needs 6 GB + 1 GiB (~7.07 GB)
        assert!(!disk_ok(6 * GIB, model_size));
        assert!(disk_ok(8 * GIB, model_size));
    }
}
