//! Data colours for the surface map, read/write bars, and FPS traces.
//! These mark actual series or grades, never container backgrounds.
use super::{BG_ACTIVE, BG_SURFACE, ERR, OK, TEXT_MUTED, TEXT_PRIMARY, WARN};
use eframe::egui::Color32;

pub const READ: Color32 = Color32::from_rgb(148, 167, 190);
pub const WRITE: Color32 = Color32::from_rgb(116, 166, 151);
pub const CPU: Color32 = Color32::from_rgb(125, 172, 180);
pub const VRAM: Color32 = Color32::from_rgb(174, 161, 191);

pub const UNSCANNED: Color32 = BG_ACTIVE;
pub const UNALLOCATED: Color32 = BG_SURFACE;
pub const UNALLOCATED_MARK: Color32 = TEXT_MUTED;
pub const EXCELLENT: Color32 = Color32::from_rgb(57, 115, 90);
pub const GOOD: Color32 = OK;
pub const NORMAL: Color32 = Color32::from_rgb(175, 159, 99);
pub const POOR: Color32 = WARN;
pub const SEVERE: Color32 = Color32::from_rgb(186, 102, 68);
pub const DAMAGED: Color32 = ERR;
pub const DAMAGED_EDGE: Color32 = Color32::from_rgb(239, 159, 154);
pub const SUSPECT: Color32 = VRAM;
pub const SCAN_HEAD: Color32 = TEXT_PRIMARY;

/// Preserve the actual colours of captured thumbnails and app icons.
pub const IMAGE_TINT: Color32 = Color32::WHITE;
pub const CAPTION_SCRIM: Color32 = Color32::from_black_alpha(190);
