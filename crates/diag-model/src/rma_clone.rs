//! RMA contracts are descriptions only. An inventory row must be re-probed before use.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RmaVolumeInfo {
    pub drive_letter: Option<char>,
    pub label: String,
    pub file_system: String,
    pub size_bytes: u64,
    pub free_bytes: u64,
    pub used_bytes: u64,
    pub is_windows: bool,
    pub accessible: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RmaDiskInfo {
    pub disk_number: u32,
    pub model: String,
    pub serial: String,
    pub bus_type: String,
    pub unique_id: String,
    pub size_bytes: u64,
    pub is_system_disk: bool,
    pub is_boot_disk: bool,
    pub is_program_disk: bool,
    pub has_pagefile: bool,
    pub has_crashdump: bool,
    pub protection_unknown: bool,
    #[serde(default)]
    pub protection_notes: Vec<String>,
    pub is_read_only: bool,
    pub is_offline: bool,
    pub volumes: Vec<RmaVolumeInfo>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RmaCloneSource {
    #[default]
    LiveSystemC,
    OfflinePartition {
        drive_letter: char,
        disk_number: u32,
    },
    WimFile {
        path: PathBuf,
        image_index: u32,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RmaTargetMode {
    #[default]
    ExternalUsb,
    InternalMigration,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RmaCloneOptions {
    pub keep_wim_path: Option<PathBuf>,
    pub scratch_dir: PathBuf,
    pub offline_internal_san_policy: bool,
    pub restore_internal_san_policy: bool,
    pub sync_pc_diag_tools: bool,
    pub volume_label: String,
    pub allow_internal_target: bool,
}
impl Default for RmaCloneOptions {
    fn default() -> Self {
        Self {
            keep_wim_path: None,
            scratch_dir: PathBuf::new(),
            offline_internal_san_policy: true,
            restore_internal_san_policy: false,
            sync_pc_diag_tools: false,
            volume_label: "RMA-WIN".into(),
            allow_internal_target: false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RmaCloneRequest {
    pub source: RmaCloneSource,
    pub target_mode: RmaTargetMode,
    /// None is capture-only, which requires a new output file.
    pub target: Option<RmaDiskInfo>,
    pub options: RmaCloneOptions,
    /// Never store or restore destructive consent in a saved request.
    #[serde(skip)]
    pub confirmation: String,
    pub dry_run: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RmaPathKind {
    SourceWim,
    ScratchDir,
    SaveWim,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RmaRegistryPatch {
    pub key: String,
    pub name: String,
    pub value: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RmaCloneProgress {
    pub stage: u8,
    pub stage_name: String,
    pub percent: f32,
    pub elapsed_secs: u64,
    pub log_line: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RmaCloneReport {
    pub success: bool,
    pub cancelled: bool,
    pub dry_run: bool,
    pub message: String,
    pub target_disk_number: Option<u32>,
    pub target_mode: RmaTargetMode,
    pub source_disk_number: Option<u32>,
    pub wim_path: Option<PathBuf>,
    pub source_used_bytes: Option<u64>,
    pub target_required_bytes: Option<u64>,
    pub scratch_free_bytes: Option<u64>,
    pub scratch_required_bytes: Option<u64>,
    pub temporary_letters: Vec<char>,
    pub registry_plan: Vec<RmaRegistryPatch>,
    pub blockers: Vec<String>,
    pub completed_stages: Vec<u8>,
    pub elapsed_secs: u64,
    pub target_modified: bool,
    pub kernel_verified: bool,
    pub bcd_verified: bool,
    pub hive_unloaded: bool,
    pub vss_released: bool,
    pub efi_unmounted: bool,
}

#[cfg(test)]
#[test]
fn old_options_and_consent_are_safe() {
    let options: RmaCloneOptions = serde_json::from_str("{}").unwrap();
    assert!(
        options.offline_internal_san_policy
            && !options.allow_internal_target
            && !options.sync_pc_diag_tools
    );
    let input = RmaCloneRequest {
        confirmation: "WIPE DISK 2".into(),
        ..Default::default()
    };
    let json = serde_json::to_string(&input).unwrap();
    assert!(!json.contains("WIPE"));
    assert!(
        serde_json::from_str::<RmaCloneRequest>(&json)
            .unwrap()
            .confirmation
            .is_empty()
    );
}
