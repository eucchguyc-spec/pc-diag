use crate::{AppConfig, DiagController, DiagEvent, PortablePaths, TaskHandle};
use serde::{Deserialize, Serialize};
#[cfg(test)]
use std::fs;
use std::io;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiPreferences {
    pub language: String,
    pub local_time: bool,
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
    pub x: Option<f32>,
    pub y: Option<f32>,
}
impl Default for UiPreferences {
    fn default() -> Self {
        Self {
            language: "zh-Hant".into(),
            local_time: true,
            width: 1320.,
            height: 860.,
            maximized: false,
            x: None,
            y: None,
        }
    }
}
fn invalid(e: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e.to_string())
}
pub(crate) static SETTINGS_GUARD: std::sync::Mutex<()> = std::sync::Mutex::new(());
pub(crate) fn read(paths: &PortablePaths) -> io::Result<toml::Table> {
    match crate::config::read_config(paths.config()) {
        Ok(text) => toml::from_str(text.trim_start_matches('\u{feff}')).map_err(invalid),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            toml::Table::try_from(AppConfig::default()).map_err(invalid)
        }
        Err(e) => Err(e),
    }
}
impl UiPreferences {
    fn valid(&self) -> bool {
        matches!(self.language.as_str(), "zh-Hant" | "en")
            && (960.0..=16384.).contains(&self.width)
            && (560.0..=16384.).contains(&self.height)
            && [self.x, self.y]
                .iter()
                .flatten()
                .all(|p| p.is_finite() && p.abs() < 65536.)
    }
    pub fn load(paths: &PortablePaths) -> io::Result<Self> {
        Self::from_document(&read(paths)?)
    }
    fn from_document(document: &toml::Table) -> io::Result<Self> {
        let Some(item) = document.get("ui") else {
            return Ok(Self::default());
        };
        let pref: Self = item.clone().try_into().map_err(invalid)?;
        if !pref.valid() {
            return Err(invalid("ui"));
        }
        Ok(pref)
    }
    fn save(self, paths: &PortablePaths) -> io::Result<()> {
        let _writer = SETTINGS_GUARD.lock().unwrap_or_else(|e| e.into_inner());
        if !self.valid() {
            return Err(invalid("ui"));
        }
        // Reread so that edits to unrelated sections made during a recording
        // survive shutdown. Invalid configuration must never be overwritten.
        let mut document = read(paths)?;
        // Validate the same bytes that will be merged. Separate reads can
        // see different versions if an editor saves between checks.
        let current: AppConfig = document.clone().try_into().map_err(invalid)?;
        current.validate()?;
        Self::from_document(&document)?;
        let section = document
            .entry("ui")
            .or_insert_with(|| toml::Value::Table(Default::default()))
            .as_table_mut()
            .ok_or_else(|| invalid("ui"))?;
        section.remove("x");
        section.remove("y");
        section.extend(toml::Table::try_from(self).map_err(invalid)?);
        let output = toml::to_string_pretty(&document).map_err(invalid)?;
        if output.len() as u64 > crate::config::CONFIG_LIMIT {
            return Err(invalid("ConfigTooLarge"));
        }
        paths.save_settings(&output)
    }
}

impl DiagController {
    pub fn save_preferences(&self, prefs: UiPreferences) -> io::Result<TaskHandle> {
        let paths = self.paths.clone();
        TaskHandle::start("diag-settings", move |_, _| {
            prefs.save(&paths)?;
            Ok(DiagEvent::Done)
        })
    }
}

#[test]
fn preferences_keep_legacy_custom_settings_and_never_overwrite_bad_toml() {
    let dir = std::env::current_exe()
        .unwrap()
        .with_file_name(format!("ui-config-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let paths = PortablePaths::new(&dir);
    fs::write(
        paths.config(),
        "days=17\n[custom]\nkeep=3\n[ui]\nwidth=1280\n",
    )
    .unwrap();
    assert!(UiPreferences::load(&paths).unwrap().local_time);
    let prefs = UiPreferences {
        language: "en".into(),
        local_time: false,
        x: Some(-80.),
        ..Default::default()
    };
    prefs.clone().save(&paths).unwrap();
    assert_eq!(prefs, UiPreferences::load(&paths).unwrap());
    assert_eq!(
        read(&paths).unwrap()["custom"]["keep"].as_integer(),
        Some(3)
    );
    assert_eq!(
        AppConfig::load(&paths, false).unwrap().events.lookback_days,
        17
    );
    fs::write(paths.config(), "[broken").unwrap();
    assert!(prefs.clone().save(&paths).is_err());
    assert_eq!(fs::read_to_string(paths.config()).unwrap(), "[broken");
    for text in [
        "[ui]\nlocal_time='yes'",
        "[kernel_sensors]\nblock_on_anticheat=false",
    ] {
        fs::write(paths.config(), text).unwrap();
        assert!(prefs.clone().save(&paths).is_err());
        assert_eq!(fs::read_to_string(paths.config()).unwrap(), text);
    }
    fs::remove_file(paths.config()).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[test]
fn oversized_config_is_rejected_by_both_loaders_without_rewriting() {
    let dir = std::env::current_exe()
        .unwrap()
        .with_file_name(format!("oversize-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let paths = PortablePaths::new(&dir);
    fs::write(paths.config(), vec![b' '; (1 << 20) + 1]).unwrap();
    assert!(UiPreferences::load(&paths).is_err());
    assert!(AppConfig::load(&paths, true).is_err());
    assert!(UiPreferences::default().save(&paths).is_err());
    assert_eq!(fs::metadata(paths.config()).unwrap().len(), (1 << 20) + 1);
    // Adding a UI section to a valid near-limit document must not generate
    // settings the next startup would reject as too large.
    let near_limit = format!("custom = '{}'\n", "z".repeat((1 << 20) - 40));
    fs::write(paths.config(), &near_limit).unwrap();
    AppConfig::load(&paths, false).unwrap();
    assert_eq!(
        UiPreferences::default()
            .save(&paths)
            .unwrap_err()
            .to_string(),
        "ConfigTooLarge"
    );
    assert_eq!(fs::read_to_string(paths.config()).unwrap(), near_limit);
    fs::remove_file(paths.config()).unwrap();
    fs::remove_dir(dir).unwrap();
}
