//! The release manifest is parsed only after verifying its original bytes.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

// Local builds use the designated personal account. The setup script checks
// that the authenticated GitHub account matches before touching the remote.
const RELEASE_OWNER: &str = "eucchguyc-spec";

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
        }
    }
}
