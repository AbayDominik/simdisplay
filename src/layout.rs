use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};

pub const DPI_VALS: [u32; 12] = [100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500];

fn yes_true() -> bool {
    true
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct MonitorState {
    pub device_path: String,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub refresh: u32,
    #[serde(default)]
    pub refresh_exact: Option<(u32, u32)>,
    pub scale: u32,
    /// DMDO_DEFAULT = 0, DMDO_90 = 1, DMDO_180 = 2, DMDO_270 = 3
    #[serde(default)]
    pub orientation: u32,
    #[serde(default)]
    pub hdr: Option<bool>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Profile {
    pub name: String,
    pub monitors: Vec<MonitorState>,
    #[serde(default = "yes_true")]
    pub confirmed: bool,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            name: String::new(),
            monitors: Vec::new(),
            confirmed: true,
        }
    }
}

pub fn percent_from_rel(min_rel: i32, cur_rel: i32) -> Result<u32> {
    let idx = -i64::from(min_rel) + i64::from(cur_rel);
    usize::try_from(idx)
        .ok()
        .and_then(|i| DPI_VALS.get(i).copied())
        .ok_or_else(|| anyhow!("unexpected DPI index {idx}"))
}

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

pub fn select_triple_monitors(base_monitors: &[MonitorState]) -> Result<Vec<MonitorState>> {
    if base_monitors.len() < 3 {
        bail!("need at least 3 monitors, found {}", base_monitors.len());
    }
    let mut sorted = base_monitors.to_vec();
    sorted.sort_by_key(|m| m.x);
    if sorted.len() == 3 {
        Ok(sorted)
    } else {
        let p = sorted
            .iter()
            .position(|m| m.x == 0 && m.y == 0)
            .unwrap_or(sorted.len() / 2);
        let start = p.saturating_sub(1).min(sorted.len() - 3);
        Ok(sorted[start..start + 3].to_vec())
    }
}

pub fn sim_triple_exact_layout(
    base_monitors: &[MonitorState],
    cw: u32,
    ch: u32,
    sw: u32,
    sh: u32,
    refresh_rates: [(u32, Option<(u32, u32)>); 3],
) -> Result<Vec<MonitorState>> {
    let v = select_triple_monitors(base_monitors)?;
    if cw == 0 || ch == 0 || sw == 0 || sh == 0 {
        bail!("monitor dimensions must be greater than zero");
    }
    if refresh_rates.iter().any(|(hz, _)| *hz == 0) {
        bail!("monitor refresh rate must be greater than zero");
    }
    let cw_i = i32::try_from(cw).map_err(|_| anyhow!("center width overflow"))?;
    let ch_i = i32::try_from(ch).map_err(|_| anyhow!("center height overflow"))?;
    let sw_i = i32::try_from(sw).map_err(|_| anyhow!("side width overflow"))?;
    let sh_i = i32::try_from(sh).map_err(|_| anyhow!("side height overflow"))?;
    if cw_i > i32::MAX / 2 || sw_i > i32::MAX / 2 {
        bail!("monitor width is too large for a three-display layout");
    }
    let sy = (ch_i - sh_i) / 2;
    Ok(v.into_iter()
        .zip([
            (-sw_i, sy, sw, sh, refresh_rates[0]),
            (0, 0, cw, ch, refresh_rates[1]),
            (cw_i, sy, sw, sh, refresh_rates[2]),
        ])
        .map(
            |(m, (x, y, width, height, (refresh, refresh_exact)))| MonitorState {
                x,
                y,
                width,
                height,
                refresh,
                refresh_exact,
                orientation: 0,
                ..m
            },
        )
        .collect())
}

pub fn sim_triple_custom_layout(
    base_monitors: &[MonitorState],
    cw: u32,
    ch: u32,
    sw: u32,
    sh: u32,
    refresh_rates: [u32; 3],
) -> Result<Vec<MonitorState>> {
    sim_triple_exact_layout(
        base_monitors,
        cw,
        ch,
        sw,
        sh,
        [
            (refresh_rates[0], None),
            (refresh_rates[1], None),
            (refresh_rates[2], None),
        ],
    )
}

pub fn sim_triple_mixed_layout(
    base_monitors: &[MonitorState],
    cw: u32,
    ch: u32,
    sw: u32,
    sh: u32,
    hz: u32,
) -> Result<Vec<MonitorState>> {
    sim_triple_custom_layout(base_monitors, cw, ch, sw, sh, [hz, hz, hz])
}

pub fn sim_triple_layout(
    base_monitors: &[MonitorState],
    w: u32,
    h: u32,
    hz: u32,
) -> Result<Vec<MonitorState>> {
    sim_triple_custom_layout(base_monitors, w, h, w, h, [hz, hz, hz])
}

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
    Some((
        i32::try_from(x0).ok()?,
        i32::try_from(y0).ok()?,
        i32::try_from(x1 - x0).ok()?,
        i32::try_from(y1 - y0).ok()?,
    ))
}

/// Exact refresh-rate tolerance in Hz, matching `display::HZ_TOLERANCE`.
pub const EXACT_HZ_TOLERANCE: f64 = 0.1;

/// Compare two layouts with control over whether DPI scale, exact refresh rational,
/// and HDR state are required to match.
pub fn same_layout_mode(
    current: &[MonitorState],
    wanted: &[MonitorState],
    check_scale: bool,
    check_exact_hz: bool,
    check_hdr: bool,
) -> bool {
    if wanted.is_empty() || current.len() != wanted.len() {
        return false;
    }
    let mut used = vec![false; current.len()];
    for w in wanted {
        let matches_props = |c: &MonitorState| -> bool {
            c.x == w.x
                && c.y == w.y
                && c.width == w.width
                && c.height == w.height
                && c.refresh.abs_diff(w.refresh) <= 1
                && (!check_exact_hz
                    || match (c.refresh_exact, w.refresh_exact) {
                        (Some((cn, cd)), Some((wn, wd))) if cd > 0 && wd > 0 => {
                            ((f64::from(cn) / f64::from(cd)) - (f64::from(wn) / f64::from(wd)))
                                .abs()
                                <= EXACT_HZ_TOLERANCE
                        }
                        _ => true,
                    })
                && (!check_scale || w.scale == 0 || c.scale == w.scale)
                && c.orientation == w.orientation
                && (!check_hdr || w.hdr.is_none() || c.hdr == w.hdr)
        };

        let matched = current
            .iter()
            .enumerate()
            .position(|(i, c)| !used[i] && c.device_path == w.device_path && matches_props(c))
            .or_else(|| {
                (!w.name.is_empty()).then(|| {
                    current
                        .iter()
                        .enumerate()
                        .position(|(i, c)| !used[i] && c.name == w.name && matches_props(c))
                })?
            });

        match matched {
            Some(idx) => used[idx] = true,
            None => return false,
        }
    }
    true
}

pub fn same_layout(current: &[MonitorState], wanted: &[MonitorState]) -> bool {
    same_layout_mode(current, wanted, true, true, true)
}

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
        let x =
            m.x.checked_sub(ox)
                .ok_or_else(|| anyhow!("monitor X coordinate overflows"))?;
        let y =
            m.y.checked_sub(oy)
                .ok_or_else(|| anyhow!("monitor Y coordinate overflows"))?;
        normalized.push(MonitorState { x, y, ..m.clone() });
    }
    Ok((normalized, primary_idx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpi_roundtrip() {
        assert_eq!(percent_from_rel(-2, 0).unwrap(), 150);
        assert_eq!(rel_for_percent(150, -2, 4).unwrap(), 0);
        assert!(rel_for_percent(500, -2, 2).is_err());
    }

    #[test]
    fn mixed_triple_centers_vertically() {
        let mons = vec![
            MonitorState {
                device_path: "L".into(),
                x: -1920,
                width: 1920,
                height: 1080,
                ..Default::default()
            },
            MonitorState {
                device_path: "C".into(),
                x: 0,
                width: 2560,
                height: 1440,
                ..Default::default()
            },
            MonitorState {
                device_path: "R".into(),
                x: 2560,
                width: 1920,
                height: 1080,
                ..Default::default()
            },
        ];
        let out = sim_triple_mixed_layout(&mons, 2560, 1440, 1920, 1080, 240).unwrap();
        assert_eq!((out[0].x, out[0].y), (-1920, 180));
        assert_eq!((out[1].x, out[1].y), (0, 0));
        assert_eq!((out[2].x, out[2].y), (2560, 180));

        let per_hz =
            sim_triple_custom_layout(&mons, 1920, 1080, 1920, 1080, [240, 300, 240]).unwrap();
        assert_eq!(
            (per_hz[0].refresh, per_hz[1].refresh, per_hz[2].refresh),
            (240, 300, 240)
        );
    }

    #[test]
    fn same_layout_respects_orientation_and_hdr() {
        let a = vec![MonitorState {
            device_path: "M1".into(),
            width: 2560,
            height: 1440,
            refresh: 240,
            scale: 100,
            orientation: 0,
            hdr: Some(false),
            ..Default::default()
        }];
        let mut b = a.clone();
        assert!(same_layout(&a, &b));
        b[0].orientation = 1;
        assert!(!same_layout(&a, &b));
        b[0].orientation = 0;
        b[0].hdr = Some(true);
        assert!(!same_layout(&a, &b));
        b[0].hdr = None;
        assert!(same_layout(&a, &b));
    }

    #[test]
    fn same_layout_mode_handles_tolerance_duplicates_and_partial_checks() {
        let cur = vec![MonitorState {
            device_path: "M1".into(),
            name: "Center".into(),
            width: 1920,
            height: 1080,
            refresh: 300,
            refresh_exact: Some((299_953, 1000)),
            scale: 150,
            hdr: Some(false),
            ..Default::default()
        }];
        let wanted = vec![MonitorState {
            device_path: "M1-REASSIGNED".into(),
            name: "Center".into(),
            width: 1920,
            height: 1080,
            refresh: 300,
            refresh_exact: Some((300_000, 1000)),
            scale: 100,
            hdr: Some(true),
            ..Default::default()
        }];

        // 0.047 Hz difference is within 0.1 Hz tolerance, but scale & HDR differ
        assert!(!same_layout(&cur, &wanted));
        // Ignoring scale, exact Hz, and HDR (pre-DPI/HDR commit check) matches via friendly_name
        assert!(same_layout_mode(&cur, &wanted, false, false, false));

        // Duplicate wanted entries cannot double-match a single current monitor
        let cur2 = vec![
            MonitorState {
                device_path: "A".into(),
                width: 1920,
                height: 1080,
                refresh: 60,
                scale: 100,
                ..Default::default()
            },
            MonitorState {
                device_path: "B".into(),
                width: 1920,
                height: 1080,
                refresh: 60,
                scale: 100,
                ..Default::default()
            },
        ];
        let dup_wanted = vec![cur2[0].clone(), cur2[0].clone()];
        assert!(!same_layout(&cur2, &dup_wanted));
    }
}
