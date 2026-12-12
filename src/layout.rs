//! Pure data + math (no Windows calls), so it can be unit-tested anywhere.
use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};

/// Windows' DPI scale steps, in percent.
pub const DPI_VALS: [u32; 12] = [100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500];

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct MonitorState {
    /// Stable monitor id (survives reboots, unlike \\.\DISPLAYn)
    pub device_path: String,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub refresh: u32,
    pub scale: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Profile {
    pub name: String,
    pub monitors: Vec<MonitorState>,
}

/// Windows reports scale relative to the *recommended* step:
/// recommended index = -min_rel, current index = recommended + cur_rel.
pub fn percent_from_rel(min_rel: i32, cur_rel: i32) -> Result<u32> {
    let idx = -i64::from(min_rel) + i64::from(cur_rel);
    usize::try_from(idx)
        .ok()
        .and_then(|i| DPI_VALS.get(i).copied())
        .ok_or_else(|| anyhow!("unexpected DPI index {idx}"))
}

/// Relative value to send to Windows for a wanted percentage.
pub fn rel_for_percent(percent: u32, min_rel: i32, max_rel: i32) -> Result<i32> {
    let target = DPI_VALS
        .iter()
        .position(|&v| v == percent)
        .ok_or_else(|| anyhow!("{percent}% is not a Windows scale step"))? as i64;
    let recommended = -i64::from(min_rel);
    let rel = target - recommended;
    if rel < i64::from(min_rel) || rel > i64::from(max_rel) {
        let max_pct = usize::try_from(recommended + i64::from(max_rel))
            .ok()
            .and_then(|i| DPI_VALS.get(i).copied())
            .unwrap_or(100);
        bail!("{percent}% not supported on this monitor right now (max {max_pct}%)");
    }
    i32::try_from(rel).map_err(|_| anyhow!("scale offset is outside the supported range"))
}

/// Three monitors side by side at w x h, middle one at 0,0 (primary), 100% scale.
pub fn sim_triple_mixed_layout(
    current: &[MonitorState],
    cw: u32,
    ch: u32,
    sw: u32,
    sh: u32,
    hz: u32,
) -> Result<Vec<MonitorState>> {
    if current.len() != 3 {
        bail!("need exactly 3 active monitors, found {}", current.len());
    }
    if cw == 0 || ch == 0 || sw == 0 || sh == 0 {
        bail!("monitor dimensions must be greater than zero");
    }
    let cw_i = i32::try_from(cw).map_err(|_| anyhow!("center width overflow"))?;
    let ch_i = i32::try_from(ch).map_err(|_| anyhow!("center height overflow"))?;
    let sw_i = i32::try_from(sw).map_err(|_| anyhow!("side width overflow"))?;
    let sh_i = i32::try_from(sh).map_err(|_| anyhow!("side height overflow"))?;
    if cw_i > i32::MAX / 2 || sw_i > i32::MAX / 2 {
        bail!("monitor width is too large for a three-display layout");
    }
    let sy = (ch_i - sh_i) / 2;
    let mut v = current.to_vec();
    v.sort_by_key(|m| m.x);
    Ok(v.into_iter()
        .zip([(-sw_i, sy, sw, sh), (0, 0, cw, ch), (cw_i, sy, sw, sh)])
        .map(|(m, (x, y, width, height))| MonitorState {
            x,
            y,
            width,
            height,
            refresh: hz,
            scale: 100,
            ..m
        })
        .collect())
}
pub fn sim_triple_layout(
    current: &[MonitorState],
    w: u32,
    h: u32,
    hz: u32,
) -> Result<Vec<MonitorState>> {
    sim_triple_mixed_layout(current, w, h, w, h, hz)
}

/// Bounding box (x, y, w, h) of a set of monitors.
pub fn bounding_box(m: &[MonitorState]) -> Option<(i32, i32, i32, i32)> {
    let x0 = m.iter().map(|m| i64::from(m.x)).min()?;
    let y0 = m.iter().map(|m| i64::from(m.y)).min()?;
    let x1 = m
        .iter()
        .map(|m| i64::from(m.x) + i64::from(m.width))
        .max()?;
    let y1 = m
        .iter()
        .map(|m| i64::from(m.y) + i64::from(m.height))
        .max()?;
    let x1 = i32::try_from(x1).ok()?;
    let y1 = i32::try_from(y1).ok()?;
    Some((
        i32::try_from(x0).ok()?,
        i32::try_from(y0).ok()?,
        i32::try_from(i64::from(x1) - x0).ok()?,
        i32::try_from(i64::from(y1) - y0).ok()?,
    ))
}

/// True when every wanted monitor already looks exactly like this
/// (refresh may differ by 1 Hz because Windows rounds 239.76 etc.).
pub fn same_layout(current: &[MonitorState], wanted: &[MonitorState]) -> bool {
    !wanted.is_empty()
        && current.len() == wanted.len()
        && wanted.iter().all(|w| {
            current.iter().any(|c| {
                c.device_path == w.device_path
                    && c.x == w.x
                    && c.y == w.y
                    && c.width == w.width
                    && c.height == w.height
                    && c.refresh.abs_diff(w.refresh) <= 1
                    && c.scale == w.scale
            })
        })
}

/// Shift coordinates so the primary monitor sits at (0, 0), returning (monitors, primary_idx).
pub fn normalize_primary_origin(monitors: &[MonitorState]) -> Result<(Vec<MonitorState>, usize)> {
    if monitors.is_empty() {
        bail!("profile has no monitors");
    }
    let primary_idx = monitors
        .iter()
        .position(|m| m.x == 0 && m.y == 0)
        .unwrap_or(0);
    let ox = monitors[primary_idx].x;
    let oy = monitors[primary_idx].y;
    let mut normalized = Vec::with_capacity(monitors.len());
    for m in monitors {
        let x = m.x.checked_sub(ox).ok_or_else(|| {
            anyhow!("monitor X coordinate overflows when normalizing primary origin")
        })?;
        let y = m.y.checked_sub(oy).ok_or_else(|| {
            anyhow!("monitor Y coordinate overflows when normalizing primary origin")
        })?;
        normalized.push(MonitorState { x, y, ..m.clone() });
    }
    Ok((normalized, primary_idx))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(path: &str, x: i32, w: u32, h: u32, hz: u32, scale: u32) -> MonitorState {
        MonitorState {
            device_path: path.into(),
            name: path.into(),
            x,
            y: 0,
            width: w,
            height: h,
            refresh: hz,
            scale,
        }
    }

    fn desktop() -> Vec<MonitorState> {
        vec![
            mon("L", -1920, 1920, 1080, 240, 100),
            mon("M", 0, 2560, 1440, 300, 125),
            mon("R", 2560, 1920, 1080, 240, 100),
        ]
    }

    #[test]
    fn triple_positions_and_order() {
        let mut shuffled = desktop();
        shuffled.reverse();
        let t = sim_triple_layout(&shuffled, 1920, 1080, 240).unwrap();
        assert_eq!(
            t.iter().map(|m| m.device_path.as_str()).collect::<Vec<_>>(),
            ["L", "M", "R"]
        );
        assert_eq!(t.iter().map(|m| m.x).collect::<Vec<_>>(), [-1920, 0, 1920]);
        assert!(t.iter().all(|m| m.width == 1920
            && m.height == 1080
            && m.refresh == 240
            && m.scale == 100
            && m.y == 0));
        assert_eq!(bounding_box(&t), Some((-1920, 0, 5760, 1080)));
    }

    #[test]
    fn mixed_triple_aligns_sides() {
        let t = sim_triple_mixed_layout(&desktop(), 2560, 1440, 1920, 1080, 240).unwrap();
        assert_eq!(
            t.iter().map(|m| (m.x, m.y)).collect::<Vec<_>>(),
            [(-1920, 180), (0, 0), (2560, 180)]
        );
    }
    #[test]
    fn triple_needs_three() {
        assert!(sim_triple_layout(&desktop()[..2], 1920, 1080, 240).is_err());
    }

    #[test]
    fn triple_rejects_invalid_dimensions() {
        assert!(sim_triple_layout(&desktop(), 0, 1080, 240).is_err());
        assert!(sim_triple_layout(&desktop(), 1920, 0, 240).is_err());
        assert!(sim_triple_layout(&desktop(), u32::MAX, 1080, 240).is_err());
        assert!(sim_triple_layout(&desktop(), i32::MAX as u32, 1080, 240).is_err());
    }

    #[test]
    fn bbox_desktop() {
        assert_eq!(bounding_box(&desktop()), Some((-1920, 0, 6400, 1440)));
        assert_eq!(bounding_box(&[]), None);
        assert_eq!(bounding_box(&[mon("edge", i32::MAX, 1, 1, 60, 100)]), None);
    }

    #[test]
    fn same_layout_checks() {
        let d = desktop();
        assert!(same_layout(&d, &d));
        let mut off = d.clone();
        off[1].scale = 100;
        assert!(!same_layout(&off, &d));
        let mut hz = d.clone();
        hz[0].refresh = 239; // rounding tolerance
        assert!(same_layout(&hz, &d));
        hz[0].refresh = 144;
        assert!(!same_layout(&hz, &d));
        assert!(!same_layout(&d, &[]));
    }

    #[test]
    fn dpi_math_1440p_recommended_125() {
        // recommended 125% => min_rel = -1; allowed up to 150% => max_rel = 1
        assert_eq!(percent_from_rel(-1, 0).unwrap(), 125);
        assert_eq!(percent_from_rel(-1, -1).unwrap(), 100);
        assert_eq!(rel_for_percent(100, -1, 1).unwrap(), -1);
        assert_eq!(rel_for_percent(125, -1, 1).unwrap(), 0);
        assert_eq!(rel_for_percent(150, -1, 1).unwrap(), 1);
        assert!(rel_for_percent(175, -1, 1).is_err());
        assert!(rel_for_percent(110, -1, 1).is_err());
    }

    #[test]
    fn dpi_math_1080p_recommended_100() {
        assert_eq!(percent_from_rel(0, 0).unwrap(), 100);
        assert_eq!(percent_from_rel(0, 1).unwrap(), 125);
        assert_eq!(rel_for_percent(100, 0, 2).unwrap(), 0);
        assert_eq!(rel_for_percent(125, 0, 2).unwrap(), 1);
        assert!(percent_from_rel(0, -1).is_err());
        assert!(percent_from_rel(i32::MIN, 0).is_err());
    }

    #[test]
    fn profile_json_roundtrip() {
        let p = Profile {
            name: "x".into(),
            monitors: desktop(),
        };
        let s = serde_json::to_string(&p).unwrap();
        let q: Profile = serde_json::from_str(&s).unwrap();
        assert_eq!(q.monitors, p.monitors);
    }
}
