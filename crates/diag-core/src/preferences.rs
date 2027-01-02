use crate::{AppConfig, DiagController, DiagEvent, PortablePaths, TaskHandle};
use serde::{Deserialize, Serialize};
#[cfg(test)]
use std::fs;
use std::io;
use toml_edit::{DocumentMut, Item, Table, TableLike, Value};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiPreferences {
    pub language: String,
    pub local_time: bool,
    pub test_complete_popup: bool,
    pub test_complete_flash_taskbar: bool,
    pub test_complete_sound: bool,
    pub fps_hud: bool,
    pub fps_hud_corner: u8,
    pub fps_hud_graph_secs: u8,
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
            test_complete_popup: true,
            test_complete_flash_taskbar: true,
            test_complete_sound: false,
            fps_hud: true,
            fps_hud_corner: 0,
            fps_hud_graph_secs: 10,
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
static SETTINGS_GUARD: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Hold across both the atomic publish and corresponding in-memory changes.
/// UI preferences, app updates and rules use the same read/modify/write gate.
pub(crate) fn writer() -> std::sync::MutexGuard<'static, ()> {
    SETTINGS_GUARD.lock().unwrap_or_else(|e| e.into_inner())
}

fn assign(table: &mut dyn TableLike, key: &str, new: impl Into<Value>) {
    let mut new = new.into();
    if let Some(old) = table.get_mut(key).and_then(Item::as_value_mut) {
        // Replacing the entire item would discard the value's trailing comment.
        *new.decor_mut() = old.decor().clone();
        *old = new;
    } else {
        table.insert(key, Item::Value(new));
    }
}

fn edit(
    _guard: &std::sync::MutexGuard<'_, ()>,
    paths: &PortablePaths,
    section: &str,
    change: impl FnOnce(&mut dyn TableLike),
) -> io::Result<()> {
    let raw = match crate::config::read_config(paths.config()) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            toml::to_string_pretty(&AppConfig::default()).map_err(invalid)?
        }
        Err(err) => return Err(err),
    };
    // Validate the exact bytes being edited. Never overwrite broken settings.
    let text = raw.trim_start_matches('\u{feff}');
    let current: AppConfig = toml::from_str(text).map_err(invalid)?;
    current.validate()?;
    if section == "ui" {
        UiPreferences::from_document(&toml::from_str(text).map_err(invalid)?)?;
    }
    let mut document: DocumentMut = text.parse().map_err(invalid)?;
    let table = document
        .entry(section)
        .or_insert_with(|| Item::Table(Table::new()))
        .as_table_like_mut()
        .ok_or_else(|| invalid(section))?;
    change(table);
    let mut output = document.to_string();
    if raw.starts_with('\u{feff}') {
        output.insert(0, '\u{feff}');
    }
    if output.len() as u64 > crate::config::CONFIG_LIMIT {
        return Err(invalid("ConfigTooLarge"));
    }
    paths.save_settings(&output)
}

pub(crate) fn save_update_field(
    guard: &std::sync::MutexGuard<'_, ()>,
    paths: &PortablePaths,
    key: &str,
    value: impl Into<Value>,
) -> io::Result<()> {
    edit(guard, paths, "update", |section| {
        assign(section, key, value)
    })
}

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
            && self.fps_hud_corner < 4
            && matches!(self.fps_hud_graph_secs, 0 | 5 | 10 | 30)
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
        if !self.valid() {
            return Err(invalid("ui"));
        }
        edit(&writer(), paths, "ui", |ui| {
            assign(ui, "language", self.language);
            assign(ui, "local_time", self.local_time);
            assign(ui, "test_complete_popup", self.test_complete_popup);
            assign(
                ui,
                "test_complete_flash_taskbar",
                self.test_complete_flash_taskbar,
            );
            assign(ui, "test_complete_sound", self.test_complete_sound);
            assign(ui, "fps_hud", self.fps_hud);
            assign(ui, "fps_hud_corner", i64::from(self.fps_hud_corner));
            assign(ui, "fps_hud_graph_secs", i64::from(self.fps_hud_graph_secs));
            assign(ui, "width", f64::from(self.width));
            assign(ui, "height", f64::from(self.height));
            assign(ui, "maximized", self.maximized);
            for (key, position) in [("x", self.x), ("y", self.y)] {
                if let Some(position) = position {
                    assign(ui, key, f64::from(position));
                } else {
                    ui.remove(key);
                }
            }
        })
    }
}

impl DiagController {
    pub fn save_ping(&self, cfg: &diag_model::PingTestConfig) -> io::Result<TaskHandle> {
        cfg.validate()?;
        let cfg = cfg.clone();
        let paths = self.paths.clone();
        TaskHandle::start("diag-ping-settings", move |_, _| {
            edit(&writer(), &paths, "ping_test", |table| {
                assign(table, "interval_ms", i64::from(cfg.interval_ms));
                assign(table, "spike_delta_ms", cfg.spike_delta_ms);
                assign(table, "max_ring_samples", cfg.max_ring_samples as i64);
                assign(table, "public_target", cfg.public_target);
                for (key, value) in [
                    ("gateway_override", cfg.gateway_override),
                    ("custom_game_target", cfg.custom_game_target),
                ] {
                    if let Some(v) = value {
                        assign(table, key, v);
                    } else {
                        table.remove(key);
                    }
                }
            })?;
            Ok(DiagEvent::Done)
        })
    }
    pub fn save_ai_gpu(&self, cfg: &diag_model::AiGpuConfig) -> io::Result<TaskHandle> {
        cfg.validate()?;
        let paths = self.paths.clone();
        let mut config = cfg.clone();
        config.fp16_ratio_pct = config.fp16_ratio_pct.min(100);
        TaskHandle::start("diag-ai-gpu-settings", move |_, _| {
            let fields = toml::to_string(&config)
                .map_err(invalid)?
                .parse::<DocumentMut>()
                .map_err(invalid)?;
            edit(&writer(), &paths, "ai_gpu_test", |table| {
                for (key, item) in fields.iter() {
                    if let Some(value) = item.as_value() {
                        assign(table, key, value.clone());
                    }
                }
            })?;
            Ok(DiagEvent::Done)
        })
    }
    /// Called off the UI thread. Migrate the old key in the same atomic edit
    /// so a saved switch can never be shadowed by an earlier preference.
    pub fn save_pawnio_auto_enable(&self, enabled: bool) -> io::Result<()> {
        edit(&writer(), &self.paths, "kernel_sensors", |table| {
            table.remove("enable_on_startup");
            table.remove("block_on_anticheat");
            assign(table, "auto_enable", enabled);
        })
    }

    pub fn save_preferences(&self, prefs: UiPreferences) -> io::Result<TaskHandle> {
        let paths = self.paths.clone();
        TaskHandle::start("diag-settings", move |_, _| {
            prefs.save(&paths)?;
            Ok(DiagEvent::Done)
        })
    }
}

#[test]
#[cfg(windows)]
fn pawnio_switch_migrates_old_settings_and_preserves_other_sections() {
    let dir = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
    let paths = PortablePaths::new(dir.path());
    let fresh = AppConfig::default().kernel_sensors;
    assert!(
        fresh.auto_enable && fresh.auto_prompt_bundled_installer && !fresh.strict_module_hash_only
    );
    fs::write(paths.config(),"[kernel_sensors]\nenable_on_startup=false\nblock_on_anticheat=true\nstrict_module_hash_only=true\n[other]\nsetting=7 # leave this\n").unwrap();
    let config = AppConfig::load(&paths, false).unwrap();
    assert!(!config.kernel_sensors.auto_enable);
    let ctrl = DiagController::new(config, paths.clone());
    for enabled in [true, false] {
        ctrl.save_pawnio_auto_enable(enabled).unwrap();
        let raw = fs::read_to_string(paths.config()).unwrap();
        assert!(raw.contains("setting=7 # leave this"));
        assert!(!raw.contains("enable_on_startup") && !raw.contains("block_on_anticheat"));
        let config = AppConfig::load(&paths, false).unwrap().kernel_sensors;
        assert_eq!(config.auto_enable, enabled);
        assert!(config.strict_module_hash_only);
    }
}

#[test]
fn completion_preferences_default_for_legacy_configs_and_preserve_other_sections() {
    let dir = std::env::current_exe()
        .unwrap()
        .with_file_name(format!("ui-completion-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let paths = PortablePaths::new(&dir);
    let other_sections = concat!(
        "[update]\ncheck_on_startup = false # manual only\n\n",
        "[kernel_sensors]\nauto_enable = false\n",
    );
    for (old_ui, flash) in [("", false), ("[ui]\nlocal_time = false\n", true)] {
        fs::write(paths.config(), format!("{other_sections}{old_ui}")).unwrap();
        let mut prefs = UiPreferences::load(&paths).unwrap();
        assert!(prefs.test_complete_popup);
        assert!(prefs.test_complete_flash_taskbar);
        assert!(!prefs.test_complete_sound);
        prefs.test_complete_popup = false;
        prefs.test_complete_flash_taskbar = flash;
        prefs.test_complete_sound = true;
        prefs.clone().save(&paths).unwrap();
        assert_eq!(UiPreferences::load(&paths).unwrap(), prefs);
        assert!(
            fs::read_to_string(paths.config())
                .unwrap()
                .starts_with(other_sections)
        );
    }
    fs::remove_file(paths.config()).unwrap();
    fs::remove_dir(dir).unwrap();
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
    assert_eq!(UiPreferences::load(&paths).unwrap().fps_hud_graph_secs, 10);
    let prefs = UiPreferences {
        language: "en".into(),
        local_time: false,
        fps_hud: false,
        fps_hud_corner: 3,
        fps_hud_graph_secs: 30,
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
        "[ui]\ntest_complete_sound='yes'",
        "[kernel_sensors]\nauto_enable='yes'",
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
