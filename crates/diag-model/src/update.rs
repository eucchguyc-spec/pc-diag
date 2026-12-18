//! The release manifest is parsed only after verifying its original bytes.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

// Local builds use the designated personal account. The setup script checks
// that the authenticated GitHub account matches before touching the remote.
const RELEASE_OWNER: &str = "eucchguyc-spec";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateCheckTrigger {
    StartupAuto,
    Manual,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdatePromptDecision {
    ShowModal,
    BadgeOnly,
    Suppress,
}

#[derive(Default, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateManifest {
    pub schema_version: u32,
    pub version: String,
    pub published_at_utc: DateTime<Utc>,
    pub channel: String,
    pub asset_name: String,
    pub download_url: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub notes_markdown: String,
    pub min_supported_from: Option<String>,
}

#[derive(Default, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateState {
    #[default]
    Idle,
    Checking,
    UpToDate {
        checked_at_utc: DateTime<Utc>,
    },
    UpdateAvailable {
        manifest: UpdateManifest,
    },
    Downloading {
        version: String,
        downloaded_bytes: u64,
        total_bytes: u64,
    },
    Verifying {
        version: String,
    },
    ReadyToRestart {
        version: String,
    },
    ReadOnlyLocation {
        manifest: UpdateManifest,
        reason: String,
    },
    Skipped {
        version: String,
    },
    Failed {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateConfig {
    pub enabled: bool,
    pub check_on_startup: bool,
    pub repo_owner: String,
    pub repo_name: String,
    pub skipped_version: String,
    pub rules_enabled: bool,
    pub rules_auto_update: bool,
    #[serde(deserialize_with = "rules_interval")]
    pub rules_check_interval_mins: u64,
    pub rules_startup_delay_secs: u64,
    pub rules_manifest_url: String,
}

fn rules_interval<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    u64::deserialize(d).map(|mins| mins.max(30))
}

impl Default for UpdateConfig {
    fn default() -> Self {
        // Release builds receive the repository identity at compile time.
        Self {
            enabled: true,
            check_on_startup: true,
            repo_owner: option_env!("PC_DIAG_REPO_OWNER")
                .unwrap_or(RELEASE_OWNER)
                .to_owned(),
            repo_name: option_env!("PC_DIAG_REPO_NAME")
                .unwrap_or("pc-diag")
                .to_owned(),
            skipped_version: String::new(),
            rules_enabled: true,
            rules_auto_update: true,
            rules_check_interval_mins: 360,
            rules_startup_delay_secs: 4,
            rules_manifest_url:
                "https://eucchguyc-spec.github.io/pc-diag/rules/known-errors-manifest.json".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_updates_default_on_with_no_skip_for_old_settings() {
        let old: UpdateConfig =
            serde_json::from_str(r#"{"repo_owner":"owner","repo_name":"diag"}"#).unwrap();
        assert!(old.enabled && old.check_on_startup);
        assert!(old.skipped_version.is_empty());
        assert!(old.rules_auto_update);
    }
}
