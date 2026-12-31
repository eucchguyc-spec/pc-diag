//! A timeline's local display time, event code and row ordinal are not event identities.
use crate::{
    jump::{Notice, NoticeKind},
    state::{Page, State},
};
use diag_model::{TimelineEntry, WirelessEventRecord as Event};
use eframe::egui::{Context, Id};
use std::time::Instant;

fn key() -> Id {
    Id::new("wireless.timeline-request")
}

pub(super) fn request(ctx: &Context, record: Event) {
    ctx.data_mut(|d| d.insert_temp(key(), record));
    ctx.request_repaint();
}

#[derive(Debug, PartialEq, Eq)]
enum Match {
    Exact(usize),
    Nearby(usize, i64),
}

fn locate(record: &Event, entries: &[TimelineEntry]) -> Option<Match> {
    let mut nearest: Option<(usize, i64)> = None;
    for (i, row) in entries.iter().enumerate() {
        if row.timestamp_utc == record.timestamp_utc
            && record.event_record_id.is_some_and(|id| id != 0)
            && record.event_record_id == row.event_record_id
            && !record.channel.is_empty()
            && row
                .channel
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case(&record.channel))
        {
            return Some(Match::Exact(i));
        }
        // A reused RecordID after log rotation is at most temporal context.
        let Some(ns) = (row.timestamp_utc - record.timestamp_utc).num_nanoseconds() else {
            continue;
        };
        let distance = ns.unsigned_abs();
        if distance <= 30_000_000_000
            && nearest.is_none_or(|(_, prev)| distance < prev.unsigned_abs())
        {
            nearest = Some((i, ns));
        }
    }
    nearest.map(|(i, ns)| Match::Nearby(i, ns))
}

pub(super) fn take(ctx: &Context, s: &mut State) {
    let Some(record) = ctx.data_mut(|d| d.remove_temp::<Event>(key())) else {
        return;
    };
    let lang = s.lang;
    let found = s
        .snapshot
        .as_ref()
        .and_then(|snap| snap.timeline.as_ref())
        .and_then(|t| locate(&record, &t.entries));
    let (target, kind, message) = match found {
        Some(Match::Exact(i)) => (
            Some(i),
            NoticeKind::Opened(Instant::now()),
            format!(
                "{} · {} #{}",
                lang.t("已定位時間軸原始紀錄", "Exact timeline record"),
                record.channel,
                record.event_record_id.unwrap_or_default()
            ),
        ),
        Some(Match::Nearby(i, ns)) => (
            Some(i),
            NoticeKind::Fallback,
            format!(
                "{} · Δ {:+.3} s",
                lang.t(
                    "未找到原紀錄，只定位鄰近時間軸項目",
                    "Original record absent. Showing nearby timeline context only"
                ),
                ns as f64 / 1_000_000_000.
            ),
        ),
        None => (
            None,
            NoticeKind::Fallback,
            lang.t(
                "此快照在前後 30 秒內沒有時間軸紀錄，可先更新快照。",
                "No timeline entries within ±30 seconds. Refresh the snapshot.",
            )
            .into(),
        ),
    };
    s.jump_notice = Some(Notice {
        kind,
        message: message.replace(char::is_control, " "),
    });
    if let Some(index) = target {
        s.reveal(Page::Timeline, index);
    }
    ctx.request_repaint();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Action, Lang};
    use diag_model::{SystemSnapshot, UnifiedTimelineReport};
    use std::time::Duration;

    fn event() -> Event {
        Event {
            channel: "System".into(),
            event_record_id: Some(17),
            timestamp_local: "2000-01-01 00:00:01".into(),
            ..Default::default()
        }
    }
    fn row(channel: &str, id: u64) -> TimelineEntry {
        TimelineEntry {
            channel: Some(channel.into()),
            event_record_id: Some(id),
            ..Default::default()
        }
    }

    #[test]
    fn exact_requires_channel_record_id_and_utc_including_subseconds() {
        let mut stale = row("System", 17);
        stale.timestamp_utc += Duration::from_nanos(1);
        let rows = [
            row("Application", 17),
            row("System", 18),
            stale,
            row("SYSTEM", 17),
        ];
        assert_eq!(locate(&event(), &rows), Some(Match::Exact(3)));
        assert_eq!(locate(&event(), &rows[..2]), Some(Match::Nearby(0, 0)));
        assert_eq!(locate(&event(), &rows[2..3]), Some(Match::Nearby(0, 1)));
        let missing = Event {
            event_record_id: None,
            ..event()
        };
        assert_eq!(
            locate(&missing, &[TimelineEntry::default()]),
            Some(Match::Nearby(0, 0))
        );
    }

    #[test]
    fn nearest_has_a_strict_inclusive_thirty_second_limit() {
        let mut a = row("System", 1);
        let mut b = row("System", 2);
        a.timestamp_utc -= Duration::from_secs(30);
        b.timestamp_utc += Duration::from_millis(200);
        assert_eq!(
            locate(&event(), std::slice::from_ref(&a)),
            Some(Match::Nearby(0, -30_000_000_000))
        );
        assert_eq!(
            locate(&event(), &[a.clone(), b]),
            Some(Match::Nearby(1, 200_000_000))
        );
        a.timestamp_utc -= Duration::from_nanos(1);
        assert_eq!(locate(&event(), &[a]), None);
    }

    #[test]
    fn missing_snapshot_stays_on_wireless_and_nearby_is_explicitly_labeled() {
        let ctx = Context::default();
        let mut state = State {
            page: Page::Wireless,
            ..Default::default()
        };
        request(&ctx, event());
        take(&ctx, &mut state);
        assert_eq!(state.page, Page::Wireless);
        assert!(state.actions.is_empty() && state.linked_row.is_none());
        assert!(state.jump_notice.as_ref().unwrap().message.contains("30"));
        let mut snap = SystemSnapshot::new(event().timestamp_utc, 14, None);
        snap.timeline = Some(UnifiedTimelineReport {
            entries: vec![row("System", 18)],
            ..Default::default()
        });
        state.snapshot = Some(snap.into());
        request(&ctx, event());
        take(&ctx, &mut state);
        take(&ctx, &mut state);
        assert!(matches!(
            state.actions.as_slice(),
            [Action::Go(Page::Timeline, None)]
        ));
        assert_eq!(state.take_link(Page::Timeline), Some(0));
        assert!(state.jump_notice.as_ref().unwrap().message.contains("鄰近"));
    }

    #[test]
    fn clicking_timestamp_routes_to_timeline_without_opening_native_viewer() {
        let ctx = Context::default();
        crate::theme::install(&ctx);
        let mut state = State {
            page: Page::Wireless,
            ..Default::default()
        };
        let mut snap = SystemSnapshot::new(event().timestamp_utc, 14, None);
        snap.timeline = Some(UnifiedTimelineReport {
            entries: vec![row("System", 11), row("System", 17)],
            ..Default::default()
        });
        state.snapshot = Some(snap.into());
        crate::views::native::click(&ctx, eframe::egui::pos2(42., 16.), |ui| {
            super::super::inspection::events(ui, Lang::En, &[event()])
        });
        take(&ctx, &mut state);
        assert!(crate::jump::take(&ctx).is_none());
        assert_eq!(state.take_link(Page::Timeline), Some(1));
        assert!(matches!(
            state.jump_notice.unwrap().kind,
            NoticeKind::Opened(_)
        ));
    }
}
