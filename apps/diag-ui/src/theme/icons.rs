//! Simple vectors avoid depending on icon fonts or a specific CJK fallback.
use crate::state::Page;
use eframe::egui::{Color32, Painter, Pos2, Rect, Stroke, StrokeKind, pos2, vec2};

#[derive(Clone, Copy)]
pub(crate) enum Glyph {
    Page(Page),
    Refresh,
    Lookup,
    Json,
    Markdown,
    Copy,
    Folder,
    Close,
    Check,
    Shield(bool),
    Clock,
    Warning,
}

/// All paths use a 24-unit view box and retain a logical-pixel hairline at small sizes.
pub(crate) fn glyph(p: &Painter, rect: Rect, shape: Glyph, color: Color32) {
    let scale = rect.width().min(rect.height()) / 24.;
    let pt = |x: f32, y: f32| rect.center() + vec2(x - 12., y - 12.) * scale;
    let pen = Stroke::new((1.85 * scale).max(1.28), color);
    let path = |points: &[(f32, f32)]| {
        p.line(points.iter().map(|&(x, y)| pt(x, y)).collect(), pen);
    };
    let line = |x, y, a, b| {
        p.line_segment([pt(x, y), pt(a, b)], pen);
    };
    let outline = |x, y, a, b, r: f32| {
        p.rect_stroke(
            Rect::from_two_pos(pt(x, y), pt(a, b)),
            r * scale,
            pen,
            StrokeKind::Middle,
        );
    };
    let ring = |x, y, r: f32| {
        p.circle_stroke(pt(x, y), r * scale, pen);
    };
    match shape {
        Glyph::Page(Page::Overview) => {
            for x in [2.8, 13.8] {
                for y in [2.8, 13.8] {
                    outline(x, y, x + 7.4, y + 7.4, 1.6);
                }
            }
        }
        Glyph::Page(Page::Events) => {
            outline(4., 2.5, 20., 21.5, 2.2);
            for y in [7.5, 12., 16.5] {
                p.circle_filled(pt(8., y), 0.95 * scale, color);
                line(11., y, 16.8, y);
            }
        }
        Glyph::Page(Page::Ram) => {
            outline(1.8, 5., 22.2, 17., 1.8);
            for x in [5., 10.5, 16.] {
                outline(x, 8.5, x + 3., 13.5, 0.5);
            }
            for x in [5., 8., 13., 16., 19.] {
                line(x, 17., x, 19.6);
            }
        }
        Glyph::Page(Page::AiGpu) => {
            // A compact, fully connected three-layer network.
            for x in [3.5, 20.5] {
                for y in [7., 17.] {
                    for v in [4., 12., 20.] {
                        line(x, y, 12., v);
                    }
                    p.circle_filled(pt(x, y), 2.1 * scale, color);
                }
            }
            for y in [4., 12., 20.] {
                p.circle_filled(pt(12., y), 2.3 * scale, color);
            }
        }
        Glyph::Page(Page::CpuDiag) => {
            outline(3.5, 4., 20.5, 20., 3.);
            for c in [8., 12., 16.] {
                line(c, 1.5, c, 4.);
                line(c, 20., c, 22.5);
            }
            path(&[
                (2., 12.),
                (8., 12.),
                (10., 8.),
                (13.5, 16.),
                (16., 12.),
                (22., 12.),
            ]);
        }
        Glyph::Page(Page::Devices) => {
            outline(3., 3., 9., 9., 1.3);
            outline(14., 6., 21., 12., 1.3);
            outline(14., 15., 21., 21., 1.3);
            path(&[(6., 9.), (6., 18.), (14., 18.)]);
            path(&[(6., 13.), (10., 13.), (10., 9.), (14., 9.)]);
        }
        Glyph::Page(Page::Wireless) => {
            for radius in [14.5, 10., 5.5] {
                let arc = (0..=12)
                    .map(|i| {
                        let angle = (i as f32 - 6.) * std::f32::consts::FRAC_PI_4 / 6.;
                        pt(12. + radius * angle.sin(), 19. - radius * angle.cos())
                    })
                    .collect();
                p.line(arc, pen);
            }
            p.circle_filled(pt(12., 19.), 1.65 * scale, color);
        }
        Glyph::Page(Page::Sensors) => {
            path(&[
                (2.5, 17.),
                (2., 14.),
                (2.8, 10.3),
                (4.8, 7.5),
                (8., 5.4),
                (12., 4.6),
                (16., 5.4),
                (19.2, 7.5),
                (21.2, 10.3),
                (22., 14.),
                (21.5, 17.),
            ]);
            for (x, y, a, b) in [
                (5., 13.5, 6.7, 13.5),
                (7., 9., 8.2, 10.3),
                (12., 7.5, 12., 9.),
            ] {
                line(x, y, a, b);
            }
            p.circle_filled(pt(12., 15.), 2.1 * scale, color);
            line(12., 15., 17.7, 9.3);
            line(7., 19.6, 17., 19.6);
        }
        Glyph::Page(Page::Storage) => {
            path(&[
                (2., 14.),
                (5.4, 4.8),
                (6.5, 4.),
                (17.5, 4.),
                (18.6, 4.8),
                (22., 14.),
            ]);
            outline(2., 12.6, 22., 20., 2.3);
            for x in [6.3, 10.] {
                p.circle_filled(pt(x, 16.4), 1.1 * scale, color);
            }
        }
        Glyph::Page(Page::Gpu) => {
            outline(2., 3.8, 22., 17., 2.2);
            line(12., 17., 12., 20.6);
            line(7.2, 20.6, 16.8, 20.6);
        }
        Glyph::Page(Page::Platform) => {
            outline(5., 5., 19., 19., 2.);
            outline(9., 9., 15., 15., 0.5);
            for c in [8., 12., 16.] {
                line(c, 1.5, c, 5.);
                line(c, 19., c, 22.5);
                line(1.5, c, 5., c);
                line(19., c, 22.5, c);
            }
        }
        Glyph::Page(Page::Session) => {
            path(&[
                (1., 12.8),
                (6., 12.8),
                (9.3, 3.2),
                (14.5, 20.5),
                (17.9, 10.8),
                (19., 12.8),
                (23., 12.8),
            ]);
        }
        Glyph::Page(Page::Rma) => {
            outline(2., 3., 22., 9., 1.5);
            outline(2., 15., 22., 21., 1.5);
            line(5., 6., 7., 6.);
            line(5., 18., 7., 18.);
            line(14., 6., 14., 17.);
            path(&[(11., 14.), (14., 17.), (17., 14.)]);
        }
        Glyph::Page(Page::Diff) => {
            ring(5.6, 5.4, 2.55);
            ring(18.4, 18.6, 2.55);
            path(&[(5.6, 8.), (5.6, 15.4), (6.3, 17.2), (8., 18.), (11., 18.)]);
            path(&[(8.1, 14.9), (11.2, 18.), (8.1, 21.1)]);
            path(&[(18.4, 16.), (18.4, 8.6), (17.7, 6.8), (16., 6.), (13., 6.)]);
            path(&[(15.9, 2.9), (12.8, 6.), (15.9, 9.1)]);
        }
        Glyph::Lookup => {
            ring(10., 10., 7.);
            line(15., 15., 21., 21.);
        }
        Glyph::Refresh => {
            for flip in [false, true] {
                let point = |angle: f32| {
                    let sign = if flip { -1. } else { 1. };
                    pt(
                        12. + sign * angle.cos() * 8.4,
                        12. + sign * angle.sin() * 8.4,
                    )
                };
                let arc: Vec<Pos2> = (0..=12).map(|i| point(0.14 + i as f32 * 0.207)).collect();
                p.line(arc, pen);
                let f = |x, y| if flip { pt(24. - x, 24. - y) } else { pt(x, y) };
                p.line(vec![f(4.9, 22.), f(4.9, 16.), f(10.9, 16.)], pen);
            }
        }
        Glyph::Json => {
            path(&[
                (9.2, 3.),
                (6.7, 3.),
                (5.5, 4.5),
                (5.5, 9.),
                (4.7, 11.),
                (2., 12.),
                (4.7, 13.),
                (5.5, 15.),
                (5.5, 19.5),
                (6.7, 21.),
                (9.2, 21.),
            ]);
            path(&[
                (14.8, 3.),
                (17.3, 3.),
                (18.5, 4.5),
                (18.5, 9.),
                (19.3, 11.),
                (22., 12.),
                (19.3, 13.),
                (18.5, 15.),
                (18.5, 19.5),
                (17.3, 21.),
                (14.8, 21.),
            ]);
        }
        Glyph::Markdown => {
            path(&[
                (5., 2.5),
                (14.8, 2.5),
                (20., 7.7),
                (20., 21.5),
                (5., 21.5),
                (5., 2.5),
            ]);
            path(&[(14.5, 2.5), (14.5, 8.), (20., 8.)]);
            line(12.4, 10.2, 12.4, 17.8);
            path(&[(9., 14.4), (12.4, 17.8), (15.8, 14.4)]);
        }
        Glyph::Copy => {
            outline(8., 8., 21., 21., 2.);
            path(&[
                (15.6, 5.5),
                (15.6, 3.7),
                (14.6, 2.7),
                (3.7, 2.7),
                (2.7, 3.7),
                (2.7, 14.6),
                (3.7, 15.6),
                (5.5, 15.6),
            ]);
        }
        Glyph::Folder => {
            path(&[
                (2., 19.6),
                (2., 4.2),
                (9.2, 4.2),
                (12., 7.1),
                (21.7, 7.1),
                (21.7, 19.6),
                (2., 19.6),
            ]);
            line(2.5, 10.4, 21.5, 10.4);
        }
        Glyph::Close => {
            line(5., 5., 19., 19.);
            line(5., 19., 19., 5.);
        }
        Glyph::Check => path(&[(3., 12.), (9., 17.8), (21., 5.8)]),
        Glyph::Shield(admin) => {
            path(&[
                (12., 2.),
                (20., 5.),
                (20., 12.),
                (19., 15.),
                (17., 18.),
                (12., 21.6),
                (7., 18.),
                (5., 15.),
                (4., 12.),
                (4., 5.),
                (12., 2.),
            ]);
            if admin {
                path(&[(8., 11.), (11., 14.), (16., 8.9)]);
            } else {
                line(12., 7., 12., 12.);
                p.circle_filled(pt(12., 15.1), 1.1 * scale, color);
            }
        }
        Glyph::Page(Page::Timeline) | Glyph::Clock => {
            ring(12., 12., 9.);
            path(&[(12., 6.3), (12., 12.), (15.8, 14.2)]);
        }
        Glyph::Warning => {
            ring(12., 12., 9.);
            line(12., 6., 12., 13.1);
            p.circle_filled(pt(12., 16.8), 1.2 * scale, color);
        }
    }
}

/// Standalone signal trace, kept independent of the navigation selection.
pub(crate) fn logo(p: &Painter, center: Pos2) {
    let pts = [
        (-11., 1.),
        (-6., 1.),
        (-2.9, -6.6),
        (2.1, 6.6),
        (5.4, -1.),
        (10., -1.),
    ];
    let line: Vec<Pos2> = pts
        .iter()
        .map(|&(x, y)| pos2(center.x + x, center.y + y))
        .collect();
    for &pt in &line {
        p.circle_filled(pt, 1.15, super::TEXT_PRIMARY);
    }
    p.line(line, Stroke::new(2.3_f32, super::TEXT_PRIMARY));
}
