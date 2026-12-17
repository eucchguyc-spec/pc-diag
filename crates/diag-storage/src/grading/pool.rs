use diag_model::CellGrade;

/// Inclusive source range. The worst grade and longest measured delay are
/// independent: a failed read can be worse than the slowest successful read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceBucket {
    pub start_cell: usize,
    pub end_cell: usize,
    pub worst_cell: usize,
    pub grade: CellGrade,
    pub worst_ms: Option<f64>,
    pub abnormal_count: usize,
}

// The discriminants are part of the checkpoint ABI, not a severity scale.
fn severity(grade: CellGrade) -> u8 {
    use CellGrade::*;
    match grade {
        Unscanned => 0,
        SkippedUnallocated => 1,
        Excellent => 2,
        Good => 3,
        Normal => 4,
        Poor => 5,
        Suspect => 6,
        Severe => 7,
        Damaged => 8,
    }
}

/// Reduce arbitrary scan cells into adjacent, nonempty buckets of almost
/// equal width. The projection allows use with a live map without copying it.
pub fn worst_case_pool<T>(
    cells: &[T],
    buckets: usize,
    mut sample: impl FnMut(&T) -> (CellGrade, Option<f64>),
) -> Vec<SurfaceBucket> {
    let count = buckets.min(cells.len());
    if count == 0 {
        return Vec::new();
    }
    let boundary = |n: usize| ((n as u128 * cells.len() as u128) / count as u128) as usize;
    let mut output = Vec::with_capacity(count);
    let mut start = 0;
    for n in 1..=count {
        let end = boundary(n);
        let mut bucket = SurfaceBucket {
            start_cell: start,
            end_cell: end - 1,
            worst_cell: start,
            grade: CellGrade::Unscanned,
            worst_ms: None,
            abnormal_count: 0,
        };
        let mut worst_delay = None;
        for (i, cell) in cells[start..end].iter().enumerate() {
            let (grade, ms) = sample(cell);
            let delay = ms.filter(|v| v.is_finite() && *v >= 0.);
            if severity(grade) > severity(bucket.grade)
                || (grade == bucket.grade && delay > worst_delay)
            {
                bucket.grade = grade;
                bucket.worst_cell = start + i;
                worst_delay = delay;
            }
            if matches!(
                grade,
                CellGrade::Poor | CellGrade::Severe | CellGrade::Damaged
            ) {
                bucket.abnormal_count += 1;
            }
            if delay > bucket.worst_ms {
                bucket.worst_ms = delay;
            }
        }
        output.push(bucket);
        start = end;
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use CellGrade::*;

    #[test]
    fn isolated_failure_survives_fit_and_minimap_at_both_edges_and_interior() {
        let mut cells = vec![Excellent; 119_233];
        for n in [2_400, 503] {
            for (index, grade) in [(0, Severe), (57_117, Damaged), (119_232, Damaged)] {
                cells[index] = grade;
                let bins = worst_case_pool(&cells, n, |&g| (g, None));
                assert_eq!(bins.len(), n);
                assert_eq!(bins[0].start_cell, 0);
                assert_eq!(bins[n - 1].end_cell, cells.len() - 1);
                assert!(
                    bins.windows(2)
                        .all(|pair| pair[0].end_cell + 1 == pair[1].start_cell)
                );
                let hit = bins.iter().find(|b| b.end_cell >= index).unwrap();
                assert_eq!(
                    (hit.grade, hit.abnormal_count, hit.worst_cell),
                    (grade, 1, index)
                );
                assert_eq!(bins.iter().map(|b| b.abnormal_count).sum::<usize>(), 1);
                cells[index] = Excellent;
            }
        }
    }

    #[test]
    fn severity_preserves_evidence_and_rejects_invalid_times() {
        let grades = [
            Unscanned,
            SkippedUnallocated,
            Excellent,
            Good,
            Normal,
            Poor,
            Suspect,
            Severe,
            Damaged,
        ];
        for n in 1..=grades.len() {
            assert_eq!(
                worst_case_pool(&grades[..n], 1, |&g| (g, None))[0].grade,
                grades[n - 1]
            );
        }
        let input = [
            (Damaged, None),
            (SkippedUnallocated, Some(f64::NAN)),
            (Poor, Some(74.)),
            (Severe, Some(190.)),
        ];
        let out = worst_case_pool(&input, 1, |&v| v);
        assert_eq!(
            (out[0].grade, out[0].worst_ms, out[0].abnormal_count),
            (Damaged, Some(190.), 3)
        );
        assert_eq!(worst_case_pool(&input, 10, |&v| v).len(), input.len());
        assert!(worst_case_pool(&input, 0, |&v| v).is_empty());
        assert!(worst_case_pool(&input[..0], 8, |&v| v).is_empty());
    }
}
