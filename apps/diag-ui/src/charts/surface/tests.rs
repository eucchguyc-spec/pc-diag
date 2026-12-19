use super::*;
use CellGrade::*;
use std::sync::Arc;

fn map() -> SurfaceMap {
    Arc::unwrap_or_clone(super::super::tests::fixture().surface.unwrap())
}

#[test]
fn legacy_display_corrects_only_successful_read_timings() {
    let mut c = SurfaceCell {
        first_lba: 0,
        last_lba: 1023,
        grade: Normal,
        max_read_ms: Some(0.69),
        reverified: false,
    };
    assert_eq!(display_grade(&c, 5.), Good);
    assert_eq!(c.grade, Normal);
    for delay in [None, Some(f64::NAN), Some(5.), Some(18.)] {
        c.max_read_ms = delay;
        assert_eq!(display_grade(&c, 5.), Normal);
    }
    c.max_read_ms = Some(0.02);
    for g in [
        Poor,
        Severe,
        Damaged,
        Suspect,
        SkippedUnallocated,
        Unscanned,
    ] {
        c.grade = g;
        assert_eq!(display_grade(&c, 5.), g);
    }
}

#[test]
fn revision_cache_and_abnormality_cap_do_not_hide_late_damage() {
    let mut map = map();
    let cells = Arc::make_mut(&mut map.cells);
    for c in &mut cells[..650] {
        c.grade = Poor;
    }
    cells[119_999].grade = Damaged;
    let mut index = Index::default();
    index.sync(&map, 2430, 500);
    assert_eq!(index.abnormal_count(), 651);
    assert_eq!(index.abnormal.len(), 500);
    assert_eq!(index.abnormal[0], 119_999);
    assert_eq!(&index.abnormal[1..4], &[0, 1, 2]);
    assert_eq!(index.fit.last().unwrap().grade, Damaged);
    assert_eq!(index.overview.last().unwrap().grade, Damaged);
    let ptr = index.fit.as_ptr();
    index.sync(&map, 2430, 500);
    assert_eq!(ptr, index.fit.as_ptr());
    map.map_version += 1;
    Arc::make_mut(&mut map.cells)[119_999].grade = Normal;
    index.sync(&map, 0, 500);
    assert!(index.fit.is_empty());
    assert_eq!(index.abnormal_count(), 650);
    assert_eq!(index.overview.last().unwrap().grade, Good);
    index.sync(&map, 2000, 400);
    assert_eq!(index.fit.last().unwrap().grade, Good);
    assert_eq!(index.overview.len(), 400);
}

#[test]
fn capped_jump_list_orders_by_grade_then_address_on_each_revision() {
    let mut map = map();
    let cells = Arc::make_mut(&mut map.cells);
    for c in &mut cells[..501] {
        c.grade = Poor;
    }
    cells[23].grade = Severe;
    cells[90_000].grade = Severe;
    cells[4000].grade = Damaged;
    cells[119_999].grade = Damaged;
    let mut index = Index::default();
    index.sync(&map, 0, 500);
    assert_eq!(index.abnormal_count(), 504);
    assert_eq!(index.abnormal.len(), LIST_LIMIT);
    assert_eq!(&index.abnormal[..6], &[4000, 119_999, 23, 90_000, 0, 1]);
    map.map_version += 1;
    Arc::make_mut(&mut map.cells)[4000].grade = Normal;
    index.sync(&map, 0, 500);
    assert_eq!(&index.abnormal[..4], &[119_999, 23, 90_000, 0]);
}

#[test]
fn head_tracks_covered_cells_and_then_verification_queue() {
    let mut map = map();
    let mut index = Index::default();
    map.bytes_processed = 0;
    assert_eq!(index.head(&map), None);
    map.bytes_processed = 1 << 24;
    assert_eq!(index.head(&map), Some(0));
    map.bytes_processed += 1;
    assert_eq!(index.head(&map), Some(1));
    map.status = ScanStatus::Verifying;
    Arc::make_mut(&mut map.cells)[500].grade = Suspect;
    index.sync(&map, 2500, 480);
    assert_eq!(index.head(&map), Some(500));
}
