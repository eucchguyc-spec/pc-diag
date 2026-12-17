//! The renderer is the only owner of GPU textures. The worker owns Win32
//! objects. A generation boundary separates refreshes even for a reused HWND.
use super::*;
use diag_core::window_preview::{PreviewUpdate, WindowPreviewWorker};
use diag_model::{RgbaThumbnail, WindowThumbnailPayload};
use egui::{Context, TextureHandle};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Artwork {
    pub icon: Option<TextureHandle>,
    pub thumbnail: Option<TextureHandle>,
    pub reason: Option<String>,
}

#[derive(Default)]
pub(crate) struct WindowGallery {
    pub visible: bool,
    pub(super) focus: usize,
    pub(super) refocus: bool,
    pub(super) scroll_to_focus: bool,
    pub(super) waiting: bool,
    pub(super) items: HashMap<usize, Artwork>,
    pub(super) selected_icon: Option<TextureHandle>,
    pub(super) loading: Option<Instant>,
    pub(super) error: Option<String>,
    worker: Option<WindowPreviewWorker>,
    generation: u64,
    icon_request: Option<usize>,
    #[cfg(any(debug_assertions, test))]
    pub(crate) fixture: Option<Vec<Candidate>>,
}

fn texture(
    ctx: &Context,
    raw: RgbaThumbnail,
    max: [u32; 2],
    name: String,
) -> Option<TextureHandle> {
    let RgbaThumbnail {
        width,
        height,
        rgba,
    } = raw;
    if width == 0
        || height == 0
        || width > max[0]
        || height > max[1]
        || rgba.len() != (width * height * 4) as usize
    {
        return None;
    }
    let image = egui::ColorImage::from_rgba_unmultiplied([width as usize, height as usize], &rgba);
    Some(ctx.load_texture(name, image, egui::TextureOptions::LINEAR))
}

impl WindowGallery {
    pub(crate) fn clear_selection(&mut self) {
        self.selected_icon = None;
        self.icon_request = None;
    }

    pub(crate) fn dismiss(&mut self) {
        if let Some(worker) = &self.worker {
            worker.cancel();
        }
        self.items.clear();
        self.visible = false;
        self.icon_request = None;
        self.waiting = false;
        self.loading = None;
        self.error = None;
        self.focus = 0;
    }

    pub(super) fn reload(&mut self, windows: &mut Vec<Candidate>) {
        self.dismiss();
        self.visible = true;
        self.refocus = true;
        self.scroll_to_focus = true;
        windows.clear();
        #[cfg(any(debug_assertions, test))]
        if let Some(fixture) = self.fixture.clone() {
            self.generation = self.generation.wrapping_add(1);
            self.set_list(windows, fixture);
            return;
        }
        if let Some(worker) = self.worker() {
            self.generation = worker.refresh();
            self.waiting = true;
            self.loading = Some(Instant::now());
        }
    }

    fn set_list(&mut self, windows: &mut Vec<Candidate>, list: Vec<Candidate>) {
        self.waiting = false;
        self.items.clear();
        *windows = list;
        for w in windows {
            self.items.insert(w.hwnd_raw, Artwork::default());
        }
    }

    fn worker(&mut self) -> Option<&WindowPreviewWorker> {
        if self.worker.is_none() {
            match WindowPreviewWorker::new() {
                Ok(worker) => self.worker = Some(worker),
                Err(err) => self.error = Some(err.to_string()),
            }
        }
        self.worker.as_ref()
    }

    pub(super) fn ensure_icon(&mut self, target: Option<(usize, u32)>) {
        if self.visible || self.selected_icon.is_some() || self.icon_request.is_some() {
            return;
        }
        #[cfg(any(debug_assertions, test))]
        if self.fixture.is_some() {
            return;
        }
        if let Some((hwnd, pid)) = target {
            self.icon_request = Some(hwnd);
            if let Some(worker) = self.worker() {
                self.generation = worker.request_icon(hwnd, pid);
                self.loading = Some(Instant::now());
            }
        }
    }

    fn pixels(&mut self, ctx: &Context, p: WindowThumbnailPayload) {
        if p.generation_id != self.generation {
            return;
        }
        let id = p.hwnd_raw;
        let icon = || format!("app-{}-{id}", self.generation);
        if !self.visible {
            if self.icon_request == Some(id)
                && let Some(r) = p.icon
            {
                self.selected_icon = texture(ctx, r, [48, 48], icon());
            }
            return;
        }
        let Some(item) = self.items.get_mut(&id) else {
            return;
        };
        if let Some(r) = p.icon {
            item.icon = texture(ctx, r, [48, 48], icon());
        }
        if let Some(r) = p.thumbnail {
            item.thumbnail = texture(
                ctx,
                r,
                [320, 180],
                format!("preview-{}-{id}", self.generation),
            );
            item.reason = item.thumbnail.is_none().then(|| "InvalidFrame".to_owned());
        }
        if let Some(reason) = p.preview_unavailable_reason {
            item.thumbnail = None;
            item.reason = Some(reason);
        }
    }

    pub(super) fn poll(&mut self, ctx: &Context, windows: &mut Vec<Candidate>) {
        let Some(start) = self.loading else { return };
        // Limit uploads per frame even if many tiny windows complete at once.
        for _ in 0..8 {
            let Some(update) = self
                .worker
                .as_ref()
                .and_then(|w| w.updates().try_recv().ok())
            else {
                break;
            };
            match update {
                PreviewUpdate::Candidates {
                    generation_id,
                    windows: list,
                } if self.visible && generation_id == self.generation => {
                    self.loading = Some(Instant::now());
                    self.set_list(windows, list)
                }
                PreviewUpdate::Pixels(p) if p.generation_id == self.generation => {
                    self.loading = Some(Instant::now());
                    self.pixels(ctx, p);
                }
                PreviewUpdate::Finished { generation_id } if generation_id == self.generation => {
                    self.loading = None;
                    self.waiting = false;
                    break;
                }
                _ => {}
            }
        }
        // PrintWindow has no hard timeout. Stop scheduling repaints after a
        // stall without joining the native thread or discarding usable cards.
        if self
            .loading
            .is_some_and(|last| last.elapsed() >= Duration::from_secs(4))
        {
            if let Some(worker) = &self.worker {
                worker.cancel();
            }
            if self.waiting {
                self.error = Some("Window list timeout".into());
            }
            self.loading = None;
            self.waiting = false;
            ctx.request_repaint();
        } else if self.loading.is_some() {
            ctx.request_repaint_after(Duration::from_millis(
                if start.elapsed() < Duration::from_secs(2) {
                    15
                } else {
                    250
                },
            ));
        }
    }

    #[cfg(debug_assertions)]
    pub(crate) fn preview_fixture(
        &mut self,
        ctx: &Context,
        windows: &[Candidate],
        payloads: Vec<WindowThumbnailPayload>,
        visible: bool,
    ) {
        self.dismiss();
        self.clear_selection();
        self.fixture = Some(windows.to_vec());
        self.generation = 1;
        self.visible = true;
        self.refocus = true;
        for w in windows {
            self.items.insert(w.hwnd_raw, Artwork::default());
        }
        for p in payloads {
            self.pixels(ctx, p);
        }
        if !visible {
            self.selected_icon = windows
                .first()
                .and_then(|w| self.items.remove(&w.hwnd_raw))
                .and_then(|v| v.icon);
            self.dismiss();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pixels(gen_id: u64, id: usize) -> WindowThumbnailPayload {
        let make = || {
            Some(RgbaThumbnail {
                width: 2,
                height: 2,
                rgba: vec![200; 16],
            })
        };
        WindowThumbnailPayload {
            generation_id: gen_id,
            hwnd_raw: id,
            thumbnail: make(),
            icon: make(),
            ..Default::default()
        }
    }
    #[test]
    fn stalled_capture_stops_redrawing_and_cancel_releases_icon_request() {
        let ctx = Context::default();
        let mut grid = WindowGallery {
            icon_request: Some(55),
            loading: Some(Instant::now() - Duration::from_secs(8)),
            ..Default::default()
        };
        grid.poll(&ctx, &mut vec![]);
        assert!(grid.loading.is_none());
        grid.dismiss();
        assert!(grid.icon_request.is_none());
    }

    #[test]
    fn refresh_rejects_stale_generation_and_closing_releases_textures() {
        let ctx = Context::default();
        let mut list = vec![];
        let mut grid = WindowGallery {
            fixture: Some(vec![Candidate {
                hwnd_raw: 7,
                ..Default::default()
            }]),
            ..Default::default()
        };
        grid.reload(&mut list);
        let prior = grid.generation;
        grid.pixels(&ctx, pixels(prior, 7));
        assert!(grid.items[&7].thumbnail.is_some());
        grid.reload(&mut list);
        grid.pixels(&ctx, pixels(prior, 7));
        grid.pixels(&ctx, pixels(grid.generation, 8));
        assert!(grid.items[&7].thumbnail.is_none());
        assert_eq!(grid.items.len(), 1);
        grid.pixels(&ctx, pixels(grid.generation, 7));
        let active = grid.items[&7].thumbnail.as_ref().unwrap().id();
        grid.pixels(&ctx, pixels(prior, 7));
        assert_eq!(grid.items[&7].thumbnail.as_ref().unwrap().id(), active);
        grid.dismiss();
        grid.pixels(&ctx, pixels(grid.generation, 7));
        assert!(grid.items.is_empty() && grid.selected_icon.is_none());
        let frame = ctx.run(Default::default(), |_| {});
        assert!(frame.textures_delta.free.contains(&active));
    }
}
