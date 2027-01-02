#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]
#[path = "../brand.rs"]
mod brand;

use diag_core::{AppConfig, PortablePaths, UiPreferences, security};
use eframe::egui::{self, FontData, FontDefinitions, FontFamily};
use std::{
    env, fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

fn fonts() -> FontDefinitions {
    let root = PathBuf::from(env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()))
        .join("Fonts");
    let mut fonts = FontDefinitions::default();
    for (id, names, families) in [
        (
            "segoe",
            &["segoeui.ttf"][..],
            &[FontFamily::Proportional][..],
        ),
        (
            "consolas",
            &["consola.ttf"][..],
            &[FontFamily::Monospace][..],
        ),
        (
            "cjk",
            &["msjh.ttc", "msyh.ttc", "mingliu.ttc"][..],
            &[FontFamily::Proportional, FontFamily::Monospace][..],
        ),
    ] {
        if let Some(bytes) = names
            .iter()
            .find_map(|name| fs::read(root.join(name)).ok())
            .filter(|b| b.len() > 1024)
        {
            fonts
                .font_data
                .insert(id.into(), FontData::from_owned(bytes).into());
            for family in families {
                let list = fonts.families.entry(family.clone()).or_default();
                if id == "cjk" {
                    list.push(id.into());
                } else {
                    list.insert(0, id.into());
                }
            }
        }
    }
    fonts
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    diag_core::worker_entry();
    let admin = security::is_elevated();
    let limited =
        cfg!(feature = "standard-user") || env::args_os().any(|a| a == "--allow-unelevated");
    let post_update = env::args_os().any(|a| a == "--post-update-cleanup");
    if !admin && !limited && !security::automated() && !cfg!(test) {
        let mut args = vec!["--allow-unelevated".into()];
        if post_update {
            args.push("--post-update-cleanup".into());
        }
        security::relaunch_elevated(&args)?;
        return Ok(());
    }
    let paths = PortablePaths::current()?;
    // Capture the original path now. Once installed, this process may be
    // running from an image the updater has moved aside to a .old file.
    let launch_path = env::current_exe()?;
    diag_updater::startup(paths.base());
    if post_update {
        // Windows may hold the previous image until its last thread exits.
        let dir = paths.base().to_owned();
        let _ = std::thread::Builder::new()
            .name("update-cleanup".into())
            .spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(1));
                diag_updater::cleanup_old_artifacts(&dir);
            });
    }
    let config = AppConfig::load(&paths, false);
    let prefs = UiPreferences::load(&paths);
    let error = config
        .as_ref()
        .err()
        .or_else(|| prefs.as_ref().err())
        .map(|err| {
            format!(
                "config.toml • InvalidConfig{}",
                diag_core::config_error_detail(err)
            )
        });
    let prefs = prefs.unwrap_or_default();
    let fonts = fonts();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("pc-diag")
        .with_inner_size([prefs.width, prefs.height])
        .with_min_inner_size([960., 560.])
        .with_maximized(prefs.maximized)
        .with_icon(egui::IconData {
            rgba: brand::rgba(64),
            width: 64,
            height: 64,
        });
    if let (Some(x), Some(y)) = (prefs.x, prefs.y) {
        viewport = viewport.with_position([x, y]);
    }
    let options = eframe::NativeOptions {
        viewport,
        persist_window: false,
        ..Default::default()
    };
    let restart = Arc::new(AtomicBool::new(false));
    let on_close = restart.clone();
    let result = eframe::run_native(
        "pc-diag",
        options,
        Box::new(move |cc| {
            cc.egui_ctx.set_fonts(fonts);
            diag_ui::install(&cc.egui_ctx);
            #[cfg(debug_assertions)]
            if env::args_os().any(|a| a == "--verify-map") {
                return Ok(diag_ui::map_benchmark());
            }
            #[cfg(debug_assertions)]
            if env::args_os().any(|a| a == "--verify-timeline") {
                return Ok(diag_ui::timeline_benchmark());
            }
            Ok(Box::new(
                diag_ui::Desktop::new(paths, config.unwrap_or_default(), admin, prefs, error)
                    .with_restart_signal(on_close),
            ))
        }),
    );
    if let Err(e) = result {
        diag_core::report_startup_error(&e.to_string());
        return Err(e.into());
    }
    if restart.load(Ordering::Acquire) {
        // The controller, native UI and all diagnostic jobs have shut down.
        if let Err(e) = diag_updater::spawn_updated_exe(&launch_path) {
            diag_core::report_startup_error(&format!("Update:RestartFailed {e}"));
            return Err(e.into());
        }
    }
    Ok(())
}
