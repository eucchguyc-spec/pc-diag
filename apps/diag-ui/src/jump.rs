//! User-initiated native navigation. Render only buttons on the GUI thread.
//! The desktop drains clicks in order, each on a short-lived worker.
use crate::{state::Lang, theme::BLUE};
use diag_core::native_jump::{JumpError, JumpOutcome, open_target};
use diag_model::NativeJumpTarget as Target;
use eframe::egui::{self, Context, Response, RichText, Ui};
use std::{collections::VecDeque, io, thread, time::Instant};

#[cfg(test)]
mod tests;

pub(crate) struct Notice {
    pub message: String,
    pub kind: NoticeKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoticeKind {
    Opened(Instant),
    Fallback,
    Failure,
}

impl Notice {
    pub fn failure(message: String) -> Self {
        Self {
            message: single_line(message),
            kind: NoticeKind::Failure,
        }
    }
}

fn single_line(message: String) -> String {
    message.replace(char::is_control, " ")
}

pub(crate) type Worker = thread::JoinHandle<Option<Notice>>;

pub(crate) fn start(target: Target, l: Lang) -> io::Result<Worker> {
    thread::Builder::new()
        .name("native-jump".into())
        .spawn(move || notice(l, &target, open_target(&target)))
}

fn notice(l: Lang, target: &Target, outcome: Result<JumpOutcome, JumpError>) -> Option<Notice> {
    match outcome {
        Ok(result) if result.fallback_used => {
            let message = match (l, target, result.record_id) {
                (Lang::Zh, Target::EventRecord { channel, .. }, Some(id)) => {
                    let reason = if result.record_missing {
                        "已不在記錄中"
                    } else {
                        "無法匯出"
                    };
                    format!("事件 #{id} {reason}，已開啟 {channel} 即時頻道")
                }
                _ => result.message,
            };
            Some(Notice {
                message: single_line(message),
                kind: NoticeKind::Fallback,
            })
        }
        Ok(_)
            if let Target::EventRecord {
                channel,
                record_id,
                context_radius,
            } = target =>
        {
            let scope = if *context_radius == 0 {
                l.t("只看這筆", "Exact event").to_owned()
            } else {
                format!("RecordID ±{context_radius}")
            };
            let opened = l.t("已開啟", "Opened");
            Some(Notice {
                message: single_line(format!("{opened} {channel} #{record_id}  ·  {scope}")),
                kind: NoticeKind::Opened(Instant::now()),
            })
        }
        Ok(_) => None,
        Err(error) => {
            let message = match (l, &error) {
                (Lang::Zh, JumpError::MissingFile) => "找不到原始檔案，可能已移動或清除".into(),
                (Lang::Zh, JumpError::InvalidFile) => "只支援本機 .dmp 或 Report.wer 路徑".into(),
                (Lang::Zh, JumpError::InvalidChannel) => "事件頻道名稱無效".into(),
                (Lang::Zh, JumpError::InvalidDevice) => "裝置執行個體識別碼無效".into(),
                _ => error.to_string(),
            };
            Some(Notice::failure(message))
        }
    }
}

fn ticket() -> egui::Id {
    egui::Id::new("native-jump.request")
}

pub(crate) fn request(ctx: &Context, target: Target) {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<VecDeque<Target>>(ticket())
            .push_back(target)
    });
    ctx.request_repaint();
}

pub(crate) fn take(ctx: &Context) -> Option<Target> {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<VecDeque<Target>>(ticket())
            .pop_front()
    })
}

fn button(ui: &mut Ui, label: &str) -> Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(12.5).color(BLUE))
            .small()
            .min_size(egui::vec2(0., 24.))
            .truncate(),
    )
}

pub(crate) fn event(ui: &mut Ui, l: Lang, channel: Option<&str>, record_id: Option<u64>) {
    if let (Some(channel), Some(id)) = (channel, record_id) {
        record_button(ui, l, channel, id, l.t("事件檢視器", "Event Viewer"));
    }
}

pub(crate) fn timeline_record(ui: &mut Ui, l: Lang, channel: &str, id: u64) -> bool {
    let label = format!("{} #{id}", l.t("開啟", "Open"));
    record_button(ui, l, channel, id, &label)
}

fn request_exact(ctx: &Context, channel: &str, id: u64) {
    request(
        ctx,
        Target::EventRecord {
            channel: channel.into(),
            record_id: id,
            context_radius: 0,
        },
    );
}

pub(crate) fn exact_button(ui: &mut Ui, l: Lang, channel: &str, id: u64) {
    if button(ui, l.t("只看這筆", "Exact event"))
        .on_hover_text(format!("{channel} · RecordID {id}"))
        .clicked()
    {
        request_exact(ui.ctx(), channel, id);
    }
}

pub(crate) fn record_button(ui: &mut Ui, l: Lang, channel: &str, id: u64, label: &str) -> bool {
    // Include the record identity in the popup id. A virtualized row can
    // change events after filtering or scrolling while its menu is open.
    ui.push_id(("jump", channel, id), |ui| {
        let response = button(ui, label).on_hover_ui(|ui| {
            ui.label(format!(
                "{channel} · #{id}  ±{}",
                Target::DEFAULT_CONTEXT_RADIUS
            ));
            ui.label(l.t(
                "按記錄編號顯示前後事件。右鍵可只看這筆或開啟即時頻道。",
                "Neighbours are by RecordID. Right-click for just this event or the live channel.",
            ));
        });
        let mut sent = response.clicked();
        if sent {
            request(ui.ctx(), Target::event_record(channel, id));
        }
        response.context_menu(|ui| {
            let exact = match l {
                Lang::Zh => format!("只開啟這筆事件（#{id}）"),
                Lang::En => format!("Open Exact Event Only (#{id})"),
            };
            if ui.button(exact).clicked() {
                request_exact(ui.ctx(), channel, id);
                sent = true;
                ui.close();
            }
            let live = match l {
                Lang::Zh => format!("開啟即時頻道（/c:{channel}）"),
                Lang::En => format!("Open Live Channel (/c:{channel})"),
            };
            if ui
                .button(live)
                .on_hover_text(l.t("同時複製 EventRecordID", "Also copy EventRecordID"))
                .clicked()
            {
                ui.ctx().copy_text(id.to_string());
                request(
                    ui.ctx(),
                    Target::EventChannel {
                        channel: channel.into(),
                    },
                );
                sent = true;
                ui.close();
            }
        });
        sent
    })
    .inner
}

pub(crate) fn lookup_record(ui: &mut Ui, l: Lang, channel: &str, id: u64) -> bool {
    record_button(
        ui,
        l,
        channel,
        id,
        l.t("在事件檢視器開啟", "Open in Event Viewer"),
    )
}

pub(crate) fn lookup_channel(ui: &mut Ui, l: Lang, channel: &str) -> bool {
    let short = channel
        .strip_prefix("Microsoft-Windows-")
        .unwrap_or(channel);
    let title = match l {
        Lang::Zh => format!("開啟 {short} 記錄"),
        Lang::En => format!("Open {short} Log"),
    };
    let sent = button(ui, &title).on_hover_text(channel).clicked();
    if sent {
        request(
            ui.ctx(),
            Target::EventChannel {
                channel: channel.into(),
            },
        );
    }
    sent
}

pub(crate) fn file(ui: &mut Ui, l: Lang, path: &str) {
    if !path.is_empty()
        && button(ui, l.t("顯示檔案", "Show file"))
            .on_hover_text(path)
            .clicked()
    {
        request(ui.ctx(), Target::FileInExplorer { path: path.into() });
    }
}

pub(crate) fn device(ui: &mut Ui, l: Lang, instance_id: &str) {
    if !instance_id.is_empty()
        && button(ui, l.t("裝置內容", "Properties"))
            .on_hover_text(instance_id)
            .clicked()
    {
        request(
            ui.ctx(),
            Target::DeviceProperties {
                instance_id: instance_id.into(),
            },
        );
    }
}

pub(crate) fn services(ui: &mut Ui, l: Lang) {
    if button(ui, l.t("服務", "Services"))
        .on_hover_text("services.msc")
        .clicked()
    {
        request(ui.ctx(), Target::ServicesConsole);
    }
}
