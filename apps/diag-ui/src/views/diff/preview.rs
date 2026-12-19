//! Keep A and B aligned on the same changed fields. Avoid serializing a
//! large object or retaining unchanged SMART attributes in the row cache.
use super::{Change, HardwareChange, NA};

const LIMIT: usize = 3;

fn compact(value: &str) -> String {
    let mut chars = value.chars();
    let mut label: String = chars
        .by_ref()
        .take(64)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if chars.next().is_some() {
        label.push('…');
    }
    if label.is_empty() {
        "\"\"".into()
    } else {
        label
    }
}

pub(super) fn row(module: &str, h: &HardwareChange) -> Change {
    let mut todo = vec![(String::new(), Some(&h.old), Some(&h.new))];
    let mut fields = Vec::new();
    let mut sides = [Vec::new(), Vec::new()];
    let mut more = false;
    while let Some((path, a, b)) = todo.pop() {
        if fields.len() == LIMIT {
            more = true;
            break;
        }
        let start = todo.len();
        // Walk paired objects and arrays iteratively. Skip equal subtrees
        // and bound the pending siblings at each level even for long arrays.
        if let (Some(left), Some(right)) =
            (a.and_then(|v| v.as_object()), b.and_then(|v| v.as_object()))
        {
            let keys = left
                .keys()
                .chain(right.keys().filter(|k| !left.contains_key(*k)));
            for k in keys {
                let pair = (left.get(k), right.get(k));
                if pair.0 == pair.1 {
                    continue;
                }
                if todo.len() - start == LIMIT {
                    more = true;
                    break;
                }
                todo.push((format!("{path}.{}", compact(k)), pair.0, pair.1));
            }
        } else if let (Some(left), Some(right)) =
            (a.and_then(|v| v.as_array()), b.and_then(|v| v.as_array()))
        {
            for i in 0..left.len().max(right.len()) {
                let pair = (left.get(i), right.get(i));
                if pair.0 == pair.1 {
                    continue;
                }
                if todo.len() - start == LIMIT {
                    more = true;
                    break;
                }
                todo.push((format!("{path}[{i}]"), pair.0, pair.1));
            }
        }
        if todo.len() > start {
            todo[start..].reverse();
            continue;
        }
        for (list, value) in sides.iter_mut().zip([a, b]) {
            list.push(match value {
                None => NA.to_owned(),
                Some(v) if v.is_null() && path.is_empty() => NA.to_owned(),
                Some(v) => {
                    if let Some(m) = v.as_object() {
                        format!("{{…}} ×{}", m.len())
                    } else if let Some(a) = v.as_array() {
                        format!("[…] ×{}", a.len())
                    } else if let Some(s) = v.as_str() {
                        compact(s)
                    } else {
                        v.to_string()
                    }
                }
            });
        }
        fields.push(path);
    }
    let [left, right] = sides;
    let mut field = h.field.clone();
    field.push_str(&fields.join(" / "));
    if more {
        field.push_str(" / …");
    }
    Change {
        category: module.into(),
        target: h.target.clone(),
        field,
        old: (!h.old.is_null()).then(|| left.join(" / ")),
        new: (!h.new.is_null()).then(|| right.join(" / ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find::Tokens;

    fn change() -> HardwareChange {
        HardwareChange {
            target: "SSD".into(),
            field: "ssd_health".into(),
            old: Default::default(),
            new: Default::default(),
        }
    }

    #[test]
    fn nested_health_is_visible_searchable_and_raw_values_preserved() {
        let mut h = change();
        h.old["grade"] = "Good".into();
        h.old["health"] = 98.into();
        h.old["unchanged"] = "x".repeat(2048).into();
        h.new = h.old.clone();
        h.new["health"] = 97.into();
        let preview = row("Storage", &h);
        assert_eq!(preview.field, "ssd_health.health");
        assert_eq!(preview.old.as_deref(), Some("98"));
        assert_eq!(preview.new.as_deref(), Some("97"));
        assert!(
            Tokens::parse("Storage SSD ssd_health.health").matches(None, || format!(
                "{} {} {}",
                preview.category, preview.target, preview.field
            ))
        );
        let selected = super::super::hardware("Storage", &h);
        assert_eq!(selected.old, Some(h.old.to_string()));
        assert_eq!(selected.new, Some(h.new.to_string()));
        assert_eq!(selected.field, "ssd_health");
    }

    #[test]
    fn pairs_align_added_removed_null_and_nested_fields() {
        let mut h = change();
        h.old["attrs"]["a"] = true.into();
        h.old["attrs"]["b"] = 5.into();
        h.new["attrs"]["b"] = Default::default();
        h.new["attrs"]["c"] = 0.into();
        let preview = row("Storage", &h);
        assert_eq!(preview.field, "ssd_health.attrs.a / .attrs.b / .attrs.c");
        assert_eq!(preview.old.as_deref(), Some("true / 5 / —"));
        assert_eq!(preview.new.as_deref(), Some("— / null / 0"));
    }

    #[test]
    fn arrays_truncate_only_preview_and_primitive_fields_remain_plain() {
        let mut h = change();
        h.old = vec![100, 101, 102, 103, 104].into();
        h.new = vec![100, 99, 98, 97, 96].into();
        let diff = row("Storage", &h);
        assert_eq!(diff.field, "ssd_health[1] / [2] / [3] / …");
        assert_eq!(diff.old.as_deref(), Some("101 / 102 / 103"));
        assert_eq!(diff.new.as_deref(), Some("99 / 98 / 97"));
        h.old = Default::default();
        h.new = "new".into();
        let diff = row("Storage", &h);
        assert_eq!(diff.field, "ssd_health");
        assert_eq!(diff.old, None);
        assert_eq!(diff.new.as_deref(), Some("new"));
        assert_eq!(compact(&"光".repeat(75)).chars().count(), 65);
    }
}
