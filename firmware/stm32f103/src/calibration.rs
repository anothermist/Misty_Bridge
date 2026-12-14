pub type Points = [[u16; 2]; 4];

fn cross(a: [i64; 2], b: [i64; 2]) -> i64 {
    a[0] * b[1] - a[1] * b[0]
}

fn project(p: Points, raw: [u16; 2]) -> Option<[i64; 2]> {
    let center =
        core::array::from_fn::<_, 2, _>(|i| p.iter().map(|v| v[i] as i64).sum::<i64>() / 4);

    let h = core::array::from_fn(|i| {
        (p[1][i] as i64 + p[2][i] as i64 - p[0][i] as i64 - p[3][i] as i64) / 2
    });

    let v = core::array::from_fn(|i| {
        (p[2][i] as i64 + p[3][i] as i64 - p[0][i] as i64 - p[1][i] as i64) / 2
    });

    let det = cross(h, v);

    if det.abs() < 200_000 {
        return None;
    }

    let delta = core::array::from_fn(|i| raw[i] as i64 - center[i]);

    Some([
        160 + cross(delta, v) * 303 / det,
        120 + cross(h, delta) * 223 / det,
    ])
}

pub fn valid(points: Points) -> bool {
    if points.iter().flatten().any(|&v| v > 4095) {
        return false;
    }

    points
        .into_iter()
        .zip([[8, 8], [311, 8], [311, 231], [8, 231]])
        .all(|(raw, target)| {
            project(points, raw)
                .is_some_and(|p| (p[0] - target[0]).abs() <= 45 && (p[1] - target[1]).abs() <= 45)
        })
}

pub fn position(points: Points, raw: [u16; 2]) -> Option<[u16; 2]> {
    let p = project(points, raw)?;
    Some([239 - p[1].clamp(0, 239) as u16, p[0].clamp(0, 319) as u16])
}
