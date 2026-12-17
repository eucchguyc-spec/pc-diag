/// The window, taskbar and Explorer use the same pulse mark as the navigation.
pub fn rgba(size: usize) -> Vec<u8> {
    let mut icon = Vec::with_capacity(size * size * 4);
    let pts: [(f32, f32); 6] = [
        (-11., 1.),
        (-6., 1.),
        (-2.9, -6.6),
        (2.1, 6.6),
        (5.4, -1.),
        (10., -1.),
    ];
    for y in 0..size {
        for x in 0..size {
            let mut count = 0u32;
            let mut line = 0;
            for i in 0..16 {
                let f = |v: usize, k: usize| {
                    (v as f32 + (k as f32 + 0.5) / 4.) * 30. / size as f32 - 15.
                };
                let (u, v) = (f(x, i % 4), f(y, i / 4));
                if (u.abs() - 7.).max(0.).hypot((v.abs() - 7.).max(0.)) > 8. {
                    continue;
                }
                count += 1;
                if pts.windows(2).any(|p| {
                    let (x, y) = p[0];
                    let dx = p[1].0 - x;
                    let dy = p[1].1 - y;
                    let t = (((u - x) * dx + (v - y) * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
                    (u - x - dx * t).hypot(v - y - dy * t) < 1.18
                }) {
                    line += 1;
                }
            }
            let blend = |c: u32| (c + (255 - c) * line / count.max(1)) as u8;
            icon.extend([blend(51), blend(111), blend(234), (255 * count / 16) as u8]);
        }
    }
    icon
}
