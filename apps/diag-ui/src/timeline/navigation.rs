//! Screen-independent indexes. The merged list and each lane retain UTC order.
//! Only a snapshot or a filter change needs a linear pass over the records.
use super::*;
use std::ops::Range;

pub(super) const HOUR: i64 = 3_600_000;
pub(super) const DAY: i64 = 24 * HOUR;

#[derive(Copy, Clone, Default)]
pub(super) struct Window {
    min: i64,
    max: i64,
    pub start: i64,
    pub span: i64,
}

impl Window {
    pub fn new(report: &Report, capture: i64) -> Self {
        let end = report
            .entries
            .last()
            .map_or(capture, |e| ms(e).max(capture));
        let start = end - i64::from(report.lookback_days.max(1)) * DAY;
        let start = report.entries.first().map_or(start, |e| ms(e).min(start));
        Self {
            min: start,
            max: end,
            start,
            span: end - start,
        }
    }
    pub fn end(self) -> i64 {
        self.start + self.span
    }
    pub fn contains(self, t: i64) -> bool {
        (self.start..=self.end()).contains(&t)
    }
    pub fn place(&mut self, center: i64, span: i64) {
        self.span = span.clamp(1_000, self.max - self.min);
        self.start = (center - self.span / 2).clamp(self.min, self.max - self.span);
    }
    pub fn preset(&mut self, span: i64, anchor: Option<i64>) {
        let center = anchor.filter(|&v| self.contains(v)).unwrap_or_else(|| {
            if self.end() == self.max {
                self.max
            } else {
                self.start + self.span / 2
            }
        });
        self.place(center, span);
    }
    pub fn wheel(&mut self, fraction: f64, wheel: f32) {
        let ratio = (-f64::from(wheel) * 0.005).clamp(-1., 1.).exp();
        let span = ((self.span as f64 * ratio).round() as i64).clamp(1000, self.max - self.min);
        // Preserve the time under the pointer, except at the range boundaries.
        let start = self.start + ((self.span - span) as f64 * fraction).round() as i64;
        self.place(start + span / 2, span);
    }
    pub fn drag(&mut self, fraction: f64) {
        let offset = (fraction * self.span as f64).round() as i64;
        self.place(self.start + self.span / 2 - offset, self.span);
    }
    pub fn fraction(self, t: i64) -> f32 {
        ((t - self.start) as f64 / self.span as f64) as f32
    }
}

pub(super) struct Group {
    pub first: usize,
    pub last: usize,
}

// Precomputed nearest error and warning in this lane's suffix. Picking the
// strongest marker never scans an entire burst, even at the 30 day scale.
struct Point {
    ms: i64,
    row: usize,
    error: usize,
    warning: usize,
}

#[derive(Default)]
pub(super) struct LaneIndex {
    points: Vec<Point>,
}

impl LaneIndex {
    pub fn visit(&self, window: Window, slots: usize, mut draw: impl FnMut(usize, usize)) -> usize {
        let p = &self.points;
        let begin = p.partition_point(|v| v.ms < window.start);
        let end = p.partition_point(|v| v.ms <= window.end());
        let mut i = begin;
        // One representative per slot. Slots scale with plot width, independent
        // of monitor DPI. The table retains all source rows including collisions.
        while i < end {
            let first = &p[i];
            let right = first.ms + (window.span / slots.max(1) as i64).max(1);
            let j = i + 1 + p[i + 1..end].partition_point(|v| v.ms < right);
            let marker = if first.error < j {
                first.error
            } else if first.warning < j {
                first.warning
            } else {
                i
            };
            draw(p[marker].row, j - i);
            i = j;
        }
        end - begin
    }
}

#[derive(Default)]
pub(super) struct Index {
    pub rows: Vec<usize>,
    pub groups: Vec<Group>,
    pub lanes: [LaneIndex; N],
}

impl Index {
    pub fn rebuild(&mut self, report: &Report, hidden: &[bool; N], errors: bool) {
        self.rows.clear();
        self.groups.clear();
        for lane in &mut self.lanes {
            lane.points.clear();
        }
        let mut next = 0;
        for (row, e) in report.entries.iter().enumerate() {
            let lane = e.lane as usize;
            if hidden[lane] || (errors && e.kind == Kind::Activity) {
                continue;
            }
            self.rows.push(row);
            self.lanes[lane].points.push(Point {
                ms: ms(e),
                row,
                error: usize::MAX,
                warning: usize::MAX,
            });
            while report
                .clusters
                .get(next)
                .is_some_and(|c| c.end_utc < e.timestamp_utc)
            {
                next += 1;
            }
            if let Some(c) = report.clusters.get(next)
                && c.start_utc <= e.timestamp_utc
            {
                if let Some(prev) = self.groups.last_mut()
                    && report.entries[prev.last].timestamp_utc >= c.start_utc
                {
                    prev.last = row;
                } else {
                    self.groups.push(Group {
                        first: row,
                        last: row,
                    });
                }
            }
        }
        for lane in &mut self.lanes {
            let (mut error, mut warning) = (usize::MAX, usize::MAX);
            for (i, p) in lane.points.iter_mut().enumerate().rev() {
                match report.entries[p.row].kind {
                    Kind::Error => error = i,
                    Kind::Warning => warning = i,
                    Kind::Activity => {}
                }
                p.error = error;
                p.warning = warning;
            }
        }
    }
    pub fn visible(&self, rows: &[Entry], window: Window) -> Range<usize> {
        let from = self.rows.partition_point(|&i| ms(&rows[i]) < window.start);
        let to = self.rows.partition_point(|&i| ms(&rows[i]) <= window.end());
        from..to
    }
    pub fn group_at(&self, row: usize) -> usize {
        self.groups
            .partition_point(|g| g.last < row)
            .min(self.groups.len().saturating_sub(1))
    }
}

impl Timeline {
    pub(super) fn rebuild(&mut self, report: &Report) {
        self.index.rebuild(report, &self.hidden, self.errors);
        self.selected = self
            .selected
            .filter(|r| self.index.rows.binary_search(r).is_ok());
        self.cluster = self.index.group_at(self.selected.unwrap_or(usize::MAX));
        self.scroll = Some(self.selected.unwrap_or(usize::MAX));
    }
    pub(super) fn jump(&mut self, group: usize, rows: &[Entry]) {
        if let Some(g) = self.index.groups.get(group) {
            let start = ms(&rows[g.first]);
            let end = ms(&rows[g.last]);
            let span = end - start;
            self.window.place(
                start + span / 2,
                (span + span / 4).max(self.window.span.min(HOUR)),
            );
            self.scroll = Some(g.last);
            self.cluster = group;
            self.selected = None;
        }
    }
    pub(super) fn navigate(&mut self, rows: &[Entry]) {
        let visible = self.index.visible(rows, self.window);
        let middle = self.window.start + self.window.span / 2;
        let pos = self.index.rows.partition_point(|&i| ms(&rows[i]) < middle);
        let pos = if visible.is_empty() {
            pos
        } else {
            pos.clamp(visible.start, visible.end - 1)
        };
        let row = self.index.rows.get(pos).copied().unwrap_or(usize::MAX);
        self.cluster = self.index.group_at(row);
        self.scroll = Some(usize::MAX);
    }
    pub(super) fn pick(&mut self, row: usize, anchor: bool) {
        self.selected = Some(row);
        self.cluster = self.index.group_at(row);
        if anchor {
            self.anchor = Some(row);
            self.scroll = Some(row);
        }
    }
}
