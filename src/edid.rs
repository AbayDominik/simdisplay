//! EDID 1.4 / CTA-861 Detailed Timing Descriptor parser, Surround compatibility
//! checker, and reversible Windows `EDID_OVERRIDE` patcher.

use anyhow::{anyhow, bail, Result};

/// Decoded 18-byte EDID Detailed Timing Descriptor (DTD).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailedTiming {
    pub width: u32,
    pub height: u32,
    pub pixel_clock_hz: u64,
    pub h_total: u32,
    pub v_total: u32,
    pub h_front_porch: u32,
    pub h_sync_width: u32,
    pub v_front_porch: u32,
    pub v_sync_width: u32,
    pub h_sync_positive: bool,
    pub v_sync_positive: bool,
    pub raw: [u8; 18],
}

impl DetailedTiming {
    pub fn decode(d: &[u8; 18]) -> Option<Self> {
        let pclk_10khz = u16::from_le_bytes([d[0], d[1]]);
        if pclk_10khz == 0 {
            return None;
        }
        let width = u32::from(d[2]) | (u32::from(d[4] & 0xF0) << 4);
        let h_blank = u32::from(d[3]) | (u32::from(d[4] & 0x0F) << 8);
        let height = u32::from(d[5]) | (u32::from(d[7] & 0xF0) << 4);
        let v_blank = u32::from(d[6]) | (u32::from(d[7] & 0x0F) << 8);
        if width == 0 || height == 0 || h_blank == 0 || v_blank == 0 {
            return None;
        }
        let h_front_porch = u32::from(d[8]) | (u32::from(d[11] & 0xC0) << 2);
        let h_sync_width = u32::from(d[9]) | (u32::from(d[11] & 0x30) << 4);
        let v_front_porch = u32::from((d[10] & 0xF0) >> 4) | (u32::from(d[11] & 0x0C) << 2);
        let v_sync_width = u32::from(d[10] & 0x0F) | (u32::from(d[11] & 0x03) << 4);
        let flags = d[17];
        // Digital separate sync uses bit 1 for H polarity and bit 2 for V polarity.
        let h_sync_positive = (flags & 0x02) != 0;
        let v_sync_positive = (flags & 0x04) != 0;
        Some(Self {
            width,
            height,
            pixel_clock_hz: u64::from(pclk_10khz) * 10_000,
            h_total: width + h_blank,
            v_total: height + v_blank,
            h_front_porch,
            h_sync_width,
            v_front_porch,
            v_sync_width,
            h_sync_positive,
            v_sync_positive,
            raw: *d,
        })
    }

    pub fn refresh_hz(&self) -> f64 {
        let denom = u64::from(self.h_total) * u64::from(self.v_total);
        if denom == 0 {
            0.0
        } else {
            self.pixel_clock_hz as f64 / denom as f64
        }
    }

    pub fn polarity_label(&self) -> &'static str {
        match (self.h_sync_positive, self.v_sync_positive) {
            (true, true) => "+/+",
            (true, false) => "+/-",
            (false, true) => "-/+",
            (false, false) => "-/-",
        }
    }

    /// Returns true if two DTDs share identical timing parameters (excluding physical mm size).
    pub fn timing_matches(&self, other: &Self) -> bool {
        self.width == other.width
            && self.height == other.height
            && self.pixel_clock_hz == other.pixel_clock_hz
            && self.h_total == other.h_total
            && self.v_total == other.v_total
            && self.h_front_porch == other.h_front_porch
            && self.h_sync_width == other.h_sync_width
            && self.v_front_porch == other.v_front_porch
            && self.v_sync_width == other.v_sync_width
            && self.h_sync_positive == other.h_sync_positive
            && self.v_sync_positive == other.v_sync_positive
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RangeLimits {
    pub v_min_hz: u32,
    pub v_max_hz: u32,
    pub max_pixel_clock_mhz: u32,
}

#[derive(Debug, Clone)]
pub struct DtdLocation {
    pub block_index: usize,
    pub offset: usize,
    pub timing: DetailedTiming,
}

#[derive(Debug, Clone)]
pub struct MonitorEdid {
    pub name: String,
    pub device_path: String,
    pub blocks: Vec<[u8; 128]>,
    pub has_override: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MonitorMatchStatus {
    Matched,
    PolarityOrTimingMismatch {
        current_polarity: &'static str,
        reference_polarity: &'static str,
        current_pclk_khz: u32,
        reference_pclk_khz: u32,
    },
    MissingTiming,
    OutOfRange(String),
}

#[derive(Debug, Clone)]
pub struct MonitorEdidCheck {
    pub name: String,
    pub device_path: String,
    pub status: MonitorMatchStatus,
    pub has_override: bool,
}

#[derive(Debug, Clone)]
pub struct SurroundEdidReport {
    pub target_width: u32,
    pub target_height: u32,
    pub target_hz: u32,
    pub reference_monitor: Option<String>,
    pub reference_timing: Option<DetailedTiming>,
    pub monitors: Vec<MonitorEdidCheck>,
}

impl SurroundEdidReport {
    pub fn all_matched(&self) -> bool {
        self.reference_timing.is_some()
            && !self.monitors.is_empty()
            && self
                .monitors
                .iter()
                .all(|m| m.status == MonitorMatchStatus::Matched)
    }

    pub fn needs_patch(&self) -> bool {
        self.reference_timing.is_some()
            && self.monitors.iter().any(|m| {
                matches!(
                    m.status,
                    MonitorMatchStatus::PolarityOrTimingMismatch { .. }
                        | MonitorMatchStatus::MissingTiming
                )
            })
    }
}

pub fn parse_edid_blocks(raw: &[u8]) -> Result<Vec<[u8; 128]>> {
    if raw.len() < 128 || !raw.len().is_multiple_of(128) {
        bail!("EDID length {} is not a multiple of 128 bytes", raw.len());
    }
    if raw[..8] != [0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00] {
        bail!("invalid EDID header");
    }
    let (chunks, _) = raw.as_chunks::<128>();
    Ok(chunks.to_vec())
}

pub fn recompute_checksum(block: &mut [u8; 128]) {
    let sum = block[..127].iter().fold(0u8, |acc, &b| acc.wrapping_add(b));
    block[127] = 0u8.wrapping_sub(sum);
}

pub fn checksum_valid(block: &[u8; 128]) -> bool {
    block.iter().fold(0u8, |acc, &b| acc.wrapping_add(b)) == 0
}

pub fn parse_range_limits(blocks: &[[u8; 128]]) -> Option<RangeLimits> {
    let blk = blocks.first()?;
    for off in [54usize, 72, 90, 108] {
        if blk[off..off + 4] == [0x00, 0x00, 0x00, 0xFD] {
            let f4 = blk[off + 4];
            let mut v_min = u32::from(blk[off + 5]);
            let mut v_max = u32::from(blk[off + 6]);
            if (f4 & 0x01) != 0 {
                v_min += 255;
            }
            if (f4 & 0x02) != 0 {
                v_max += 255;
            }
            let max_pclk = u32::from(blk[off + 9]) * 10;
            return Some(RangeLimits {
                v_min_hz: v_min,
                v_max_hz: v_max,
                max_pixel_clock_mhz: max_pclk,
            });
        }
    }
    None
}

pub fn find_dtds(blocks: &[[u8; 128]]) -> Vec<DtdLocation> {
    let mut out = Vec::new();
    if let Some(blk0) = blocks.first() {
        for off in [54usize, 72, 90, 108] {
            let mut raw = [0u8; 18];
            raw.copy_from_slice(&blk0[off..off + 18]);
            if let Some(timing) = DetailedTiming::decode(&raw) {
                out.push(DtdLocation {
                    block_index: 0,
                    offset: off,
                    timing,
                });
            }
        }
    }
    for (bi, blk) in blocks.iter().enumerate().skip(1) {
        if blk[0] != 0x02 {
            continue;
        }
        let dtd_start = usize::from(blk[2]);
        if !(4..=127).contains(&dtd_start) {
            continue;
        }
        let mut off = dtd_start;
        while off + 18 <= 127 {
            let mut raw = [0u8; 18];
            raw.copy_from_slice(&blk[off..off + 18]);
            if let Some(timing) = DetailedTiming::decode(&raw) {
                out.push(DtdLocation {
                    block_index: bi,
                    offset: off,
                    timing,
                });
            } else {
                break;
            }
            off += 18;
        }
    }
    out
}

fn native_resolution(blocks: &[[u8; 128]]) -> Option<(u32, u32)> {
    let blk0 = blocks.first()?;
    let mut raw = [0u8; 18];
    raw.copy_from_slice(&blk0[54..72]);
    let t = DetailedTiming::decode(&raw)?;
    Some((t.width, t.height))
}

fn find_matching_mode(
    blocks: &[[u8; 128]],
    target_w: u32,
    target_h: u32,
    target_hz: u32,
) -> Option<DtdLocation> {
    find_dtds(blocks).into_iter().find(|loc| {
        loc.timing.width == target_w
            && loc.timing.height == target_h
            && (loc.timing.refresh_hz() - f64::from(target_hz)).abs() <= 1.25
    })
}
fn decode_displayid_timings(blocks: &[[u8; 128]]) -> Vec<DetailedTiming> {
    let mut out = Vec::new();
    for blk in blocks.iter().skip(1) {
        if blk[0] != 0x70 {
            continue;
        }
        let end = (5 + usize::from(blk[2])).min(127);
        let mut pos = 5usize;
        while pos + 3 <= end {
            let tag = blk[pos];
            let dlen = usize::from(blk[pos + 2]);
            if tag == 0x00 && dlen == 0 {
                break;
            }
            let ps = pos + 3;
            let pe = ps.saturating_add(dlen);
            if pe > end {
                break;
            }
            if tag == 0x03 || tag == 0x22 {
                let mut off = ps;
                while off + 20 <= pe {
                    let d = &blk[off..off + 20];
                    let pclk_units =
                        u64::from(d[0]) | (u64::from(d[1]) << 8) | (u64::from(d[2]) << 16);
                    let pixel_clock_hz = if tag == 0x03 {
                        (pclk_units + 1) * 10_000
                    } else {
                        (pclk_units + 1) * 1_000
                    };
                    let width = (u32::from(d[4]) | (u32::from(d[5]) << 8)) + 1;
                    let h_blank = (u32::from(d[6]) | (u32::from(d[7]) << 8)) + 1;
                    let h_front_porch = (u32::from(d[8]) | (u32::from(d[9] & 0x7F) << 8)) + 1;
                    let h_sync_positive = (d[9] & 0x80) != 0;
                    let h_sync_width = (u32::from(d[10]) | (u32::from(d[11]) << 8)) + 1;
                    let height = (u32::from(d[12]) | (u32::from(d[13]) << 8)) + 1;
                    let v_blank = (u32::from(d[14]) | (u32::from(d[15]) << 8)) + 1;
                    let v_front_porch = (u32::from(d[16]) | (u32::from(d[17] & 0x7F) << 8)) + 1;
                    let v_sync_positive = (d[17] & 0x80) != 0;
                    let v_sync_width = (u32::from(d[18]) | (u32::from(d[19]) << 8)) + 1;
                    if width > 0 && height > 0 && h_blank > 0 && v_blank > 0 {
                        out.push(DetailedTiming {
                            width,
                            height,
                            pixel_clock_hz,
                            h_total: width + h_blank,
                            v_total: height + v_blank,
                            h_front_porch,
                            h_sync_width,
                            v_front_porch,
                            v_sync_width,
                            h_sync_positive,
                            v_sync_positive,
                            raw: [0u8; 18],
                        });
                    }
                    off += 20;
                }
            }
            pos = pe;
        }
    }
    out
}

fn find_matching_mode_any(
    blocks: &[[u8; 128]],
    target_w: u32,
    target_h: u32,
    target_hz: u32,
) -> Option<(bool, DetailedTiming)> {
    if let Some(loc) = find_matching_mode(blocks, target_w, target_h, target_hz) {
        return Some((true, loc.timing));
    }
    decode_displayid_timings(blocks)
        .into_iter()
        .find(|t| {
            t.width == target_w
                && t.height == target_h
                && (t.refresh_hz() - f64::from(target_hz)).abs() <= 1.25
        })
        .map(|t| (false, t))
}

fn merge_edid_override(
    base: Option<Vec<[u8; 128]>>,
    entries: &[(u32, [u8; 128])],
) -> Option<Vec<[u8; 128]>> {
    if entries.is_empty() {
        return base;
    }
    if let Some(mut blocks) = base {
        for &(idx, blk) in entries {
            let idx = idx as usize;
            if idx < blocks.len() {
                blocks[idx] = blk;
            } else if idx == blocks.len() {
                blocks.push(blk);
            }
        }
        return (!blocks.is_empty()).then_some(blocks);
    }
    let blocks: Vec<[u8; 128]> = entries.iter().map(|&(_, blk)| blk).collect();
    (!blocks.is_empty()).then_some(blocks)
}

fn validate_against_range(blocks: &[[u8; 128]], ref_timing: &DetailedTiming) -> Result<()> {
    if let Some(limits) = parse_range_limits(blocks) {
        let hz = ref_timing.refresh_hz();
        if limits.v_max_hz > 0 && hz > f64::from(limits.v_max_hz) + 1.5 {
            bail!(
                "{:.1} Hz exceeds monitor max vertical rate ({} Hz)",
                hz,
                limits.v_max_hz
            );
        }
        let pclk_mhz = (ref_timing.pixel_clock_hz as f64) / 1_000_000.0;
        if limits.max_pixel_clock_mhz > 0 && pclk_mhz > f64::from(limits.max_pixel_clock_mhz) + 1.0
        {
            bail!(
                "{:.1} MHz exceeds monitor max pixel clock ({} MHz)",
                pclk_mhz,
                limits.max_pixel_clock_mhz
            );
        }
    }
    Ok(())
}

/// Analyze connected monitors' EDIDs to see whether NVIDIA Surround can run at
/// `(target_w x target_h) @ target_hz` per display.
pub fn check_surround_timing_compatibility(
    monitors: &[MonitorEdid],
    target_w: u32,
    target_h: u32,
    target_hz: u32,
) -> SurroundEdidReport {
    // Prefer a reference monitor whose native panel resolution matches target_w x target_h
    // (for mixed triples like 1440p center + 1080p sides, the 1080p sides define the Surround timing).
    let ref_candidate = monitors
        .iter()
        .filter_map(|m| {
            let (is_dtd, timing) =
                find_matching_mode_any(&m.blocks, target_w, target_h, target_hz)?;
            let is_native = native_resolution(&m.blocks) == Some((target_w, target_h));
            Some((is_dtd, is_native, m, timing))
        })
        .max_by_key(|(is_dtd, is_native, _, _)| (u8::from(*is_dtd), u8::from(*is_native)));
    let Some((_, _, ref_mon, ref_timing)) = ref_candidate else {
        let checks = monitors
            .iter()
            .map(|m| MonitorEdidCheck {
                name: m.name.clone(),
                device_path: m.device_path.clone(),
                status: MonitorMatchStatus::MissingTiming,
                has_override: m.has_override,
            })
            .collect();
        return SurroundEdidReport {
            target_width: target_w,
            target_height: target_h,
            target_hz,
            reference_monitor: None,
            reference_timing: None,
            monitors: checks,
        };
    };

    let mut checks = Vec::with_capacity(monitors.len());
    for m in monitors {
        let status = match find_matching_mode_any(&m.blocks, target_w, target_h, target_hz) {
            Some((_, timing)) if timing.timing_matches(&ref_timing) => MonitorMatchStatus::Matched,
            Some((_, timing)) => match validate_against_range(&m.blocks, &ref_timing) {
                Ok(()) => MonitorMatchStatus::PolarityOrTimingMismatch {
                    current_polarity: timing.polarity_label(),
                    reference_polarity: ref_timing.polarity_label(),
                    current_pclk_khz: (timing.pixel_clock_hz / 1000) as u32,
                    reference_pclk_khz: (ref_timing.pixel_clock_hz / 1000) as u32,
                },
                Err(e) => MonitorMatchStatus::OutOfRange(format!("{e:#}")),
            },
            None => match validate_against_range(&m.blocks, &ref_timing) {
                Ok(()) => MonitorMatchStatus::MissingTiming,
                Err(e) => MonitorMatchStatus::OutOfRange(format!("{e:#}")),
            },
        };
        checks.push(MonitorEdidCheck {
            name: m.name.clone(),
            device_path: m.device_path.clone(),
            status,
            has_override: m.has_override,
        });
    }

    SurroundEdidReport {
        target_width: target_w,
        target_height: target_h,
        target_hz,
        reference_monitor: Some(ref_mon.name.clone()),
        reference_timing: Some(ref_timing),
        monitors: checks,
    }
}

/// Patch `target_blocks` so matching resolution+Hz DTD(s) in any block (including Base Block 0)
/// advertise the exact `ref_timing` (preserving physical image size bytes, non-matching native
/// modes, Range Limits/VRR, and DisplayID extension blocks verbatim).
pub fn patch_edid_for_timing(
    target_blocks: &[[u8; 128]],
    ref_timing: &DetailedTiming,
) -> Result<Vec<[u8; 128]>> {
    if target_blocks.is_empty() {
        bail!("target EDID has no blocks");
    }
    if ref_timing.raw == [0u8; 18] {
        bail!(
            "cannot patch a DisplayID-only timing ({}x{} @ {:.1} Hz) into a legacy 18-byte EDID DTD",
            ref_timing.width,
            ref_timing.height,
            ref_timing.refresh_hz()
        );
    }
    validate_against_range(target_blocks, ref_timing)?;

    let mut patched = target_blocks.to_vec();
    let mut dtd = ref_timing.raw;

    // Preserve target monitor's physical dimensions (bytes 12..15) from its native DTD.
    if let Some(first_dtd) = find_dtds(target_blocks).first() {
        dtd[12..15].copy_from_slice(&first_dtd.timing.raw[12..15]);
    }

    // 1. If target already has matching resolution+Hz DTD(s) in any block (including base block 0),
    //    replace them in-place so the checker and Windows/NVIDIA Surround see the patched timing.
    let matches: Vec<DtdLocation> = find_dtds(&patched)
        .into_iter()
        .filter(|loc| {
            loc.timing.width == ref_timing.width
                && loc.timing.height == ref_timing.height
                && (loc.timing.refresh_hz() - ref_timing.refresh_hz()).abs() <= 1.25
        })
        .collect();
    if !matches.is_empty() {
        let mut touched_blocks = Vec::new();
        for existing in matches {
            patched[existing.block_index][existing.offset..existing.offset + 18]
                .copy_from_slice(&dtd);
            if touched_blocks.last() != Some(&existing.block_index) {
                touched_blocks.push(existing.block_index);
            }
        }
        for bi in touched_blocks {
            recompute_checksum(&mut patched[bi]);
        }
        return Ok(patched);
    }

    // 2. Otherwise append into the first free 18-byte zero slot in any CTA-861 extension block.
    for blk in patched.iter_mut().skip(1) {
        if blk[0] != 0x02 {
            continue;
        }
        let dtd_start = usize::from(blk[2]);
        if !(4..=127).contains(&dtd_start) {
            continue;
        }
        let mut off = dtd_start;
        while off + 18 <= 127 {
            if blk[off..off + 18].iter().all(|&b| b == 0) {
                blk[off..off + 18].copy_from_slice(&dtd);
                recompute_checksum(blk);
                return Ok(patched);
            }
            off += 18;
        }
    }

    Err(anyhow!(
        "target monitor EDID has no free CTA-861 DTD slot to insert {}x{} @ {:.0} Hz",
        ref_timing.width,
        ref_timing.height,
        ref_timing.refresh_hz()
    ))
}

/// Parse a Windows display device path (`\\?\DISPLAY#AUS271D#5&5ede980&0&UID4353#{...}`)
/// into the registry subkey `SYSTEM\CurrentControlSet\Enum\DISPLAY\<hw>\<inst>\Device Parameters`.
pub fn device_path_to_reg_subkey(device_path: &str) -> Option<String> {
    let trimmed = device_path.trim_start_matches(r"\\?\");
    let mut parts = trimmed.split('#');
    let bus = parts.next()?;
    let hw = parts.next()?;
    let inst = parts.next()?;
    let valid_part =
        |s: &str| !s.is_empty() && s != "." && s != ".." && !s.contains(['\\', '/', '\0']);
    if !bus.eq_ignore_ascii_case("DISPLAY") || !valid_part(hw) || !valid_part(inst) {
        return None;
    }
    Some(format!(
        r"SYSTEM\CurrentControlSet\Enum\DISPLAY\{hw}\{inst}\Device Parameters"
    ))
}

/// Extract Display adapter PnP Instance IDs from `pnputil /enum-devices /class Display /connected`
/// output in a 100% locale-independent way (works on English, Hungarian, German, etc.).
pub fn parse_pnputil_display_instance_ids(output: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for line in output.lines() {
        let Some((_, value)) = line.split_once(':') else {
            continue;
        };
        let val = value.trim();
        let upper = val.to_ascii_uppercase();
        if (upper.starts_with(r"PCI\")
            || upper.starts_with(r"ACPI\")
            || upper.starts_with(r"ROOT\"))
            && val.contains('&')
            && !val.contains(' ')
            && !ids
                .iter()
                .any(|existing: &String| existing.eq_ignore_ascii_case(val))
        {
            ids.push(val.to_string());
        }
    }
    ids
}

fn nvidia_pnputil_display_instance_ids(output: &str) -> Vec<String> {
    parse_pnputil_display_instance_ids(output)
        .into_iter()
        .filter(|id| id.to_ascii_uppercase().contains(r"VEN_10DE&"))
        .collect()
}

#[cfg(windows)]
mod win {
    use super::*;
    use crate::display::MonitorState;
    use anyhow::Context;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::process::CommandExt;
    use std::path::PathBuf;
    use std::process::Command;
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::*;

    const NO_WIN: u32 = 0x0800_0000;

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    fn read_reg_binary(hkey: HKEY, name: &str) -> Option<Vec<u8>> {
        let wname = wide(name);
        let mut typ = REG_VALUE_TYPE(0);
        let mut len = 0u32;
        unsafe {
            if RegQueryValueExW(
                hkey,
                PCWSTR(wname.as_ptr()),
                None,
                Some(&mut typ),
                None,
                Some(&mut len),
            )
            .is_err()
                || typ != REG_BINARY
                || len == 0
            {
                return None;
            }
            let mut buf = vec![0u8; len as usize];
            RegQueryValueExW(
                hkey,
                PCWSTR(wname.as_ptr()),
                None,
                Some(&mut typ),
                Some(buf.as_mut_ptr()),
                Some(&mut len),
            )
            .ok()
            .ok()?;
            buf.truncate(len as usize);
            Some(buf)
        }
    }

    fn read_override_entries(dev_params: HKEY) -> Option<Vec<(u32, [u8; 128])>> {
        let sub = wide("EDID_OVERRIDE");
        let mut ov_key = HKEY::default();
        unsafe {
            if RegOpenKeyExW(
                dev_params,
                PCWSTR(sub.as_ptr()),
                Some(0),
                KEY_READ,
                &mut ov_key,
            )
            .is_err()
            {
                return None;
            }
        }
        let mut entries = Vec::new();
        for idx in 0..8u32 {
            let Some(data) = read_reg_binary(ov_key, &idx.to_string()) else {
                continue;
            };
            if data.len() != 128 {
                continue;
            }
            let mut blk = [0u8; 128];
            blk.copy_from_slice(&data);
            entries.push((idx, blk));
        }
        unsafe {
            let _ = RegCloseKey(ov_key);
        }
        (!entries.is_empty()).then_some(entries)
    }

    /// Read live EDID blocks (merging active `EDID_OVERRIDE` blocks if present) for all connected monitors.
    pub fn read_connected_edids(monitors: &[MonitorState]) -> Vec<MonitorEdid> {
        let mut out = Vec::new();
        for m in monitors {
            let Some(subkey) = device_path_to_reg_subkey(&m.device_path) else {
                continue;
            };
            let wsub = wide(&subkey);
            let mut hkey = HKEY::default();
            if unsafe {
                RegOpenKeyExW(
                    HKEY_LOCAL_MACHINE,
                    PCWSTR(wsub.as_ptr()),
                    Some(0),
                    KEY_READ,
                    &mut hkey,
                )
            }
            .is_err()
            {
                continue;
            }
            let ov = read_override_entries(hkey);
            let base = read_reg_binary(hkey, "EDID").and_then(|raw| parse_edid_blocks(&raw).ok());
            let blocks = match ov {
                Some(entries) => merge_edid_override(base, &entries).map(|b| (b, true)),
                None => base.map(|b| (b, false)),
            };
            unsafe {
                let _ = RegCloseKey(hkey);
            }
            if let Some((blocks, has_override)) = blocks {
                out.push(MonitorEdid {
                    name: m.name.clone(),
                    device_path: m.device_path.clone(),
                    blocks,
                    has_override,
                });
            }
        }
        out
    }

    fn write_override_entries(device_path: &str, entries: &[(u32, [u8; 128])]) -> Result<()> {
        let subkey = device_path_to_reg_subkey(device_path)
            .ok_or_else(|| anyhow!("cannot map monitor path '{device_path}' to registry"))?;
        let ov_path = format!(r"{subkey}\EDID_OVERRIDE");
        let wov = wide(&ov_path);
        let _ = unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, PCWSTR(wov.as_ptr())) };
        let mut ov_key = HKEY::default();
        unsafe {
            RegCreateKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(wov.as_ptr()),
                Some(0),
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                None,
                &mut ov_key,
                None,
            )
            .ok()
            .context("failed to create EDID_OVERRIDE key (run Sim Display as Administrator)")?;
        }
        let res = (|| -> Result<()> {
            for (idx, blk) in entries {
                let wname = wide(&idx.to_string());
                unsafe {
                    RegSetValueExW(
                        ov_key,
                        PCWSTR(wname.as_ptr()),
                        Some(0),
                        REG_BINARY,
                        Some(blk),
                    )
                    .ok()
                    .with_context(|| format!("failed to write EDID_OVERRIDE block {idx}"))?;
                }
            }
            Ok(())
        })();
        unsafe {
            let _ = RegCloseKey(ov_key);
        }
        if res.is_err() {
            let _ = unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, PCWSTR(wov.as_ptr())) };
        }
        res
    }

    fn write_override_blocks(device_path: &str, blocks: &[[u8; 128]]) -> Result<()> {
        let entries: Vec<(u32, [u8; 128])> = blocks
            .iter()
            .enumerate()
            .map(|(idx, &blk)| (idx as u32, blk))
            .collect();
        write_override_entries(device_path, &entries)
    }

    /// Write `EDID_OVERRIDE` entries for any connected monitor whose `(target_w, target_h, target_hz)`
    /// timing disagrees with the reference monitor, then restart the GPU display adapter.
    /// Returns the number of monitors patched.
    pub fn apply_surround_edid_match(
        monitors: &[MonitorState],
        target_w: u32,
        target_h: u32,
        target_hz: u32,
    ) -> Result<usize> {
        if !crate::sys::is_elevated() {
            bail!("Administrator privileges are required to write Windows EDID_OVERRIDE entries");
        }
        let edids = read_connected_edids(monitors);
        let report = check_surround_timing_compatibility(&edids, target_w, target_h, target_hz);
        let ref_timing = report.reference_timing.as_ref().ok_or_else(|| {
            anyhow!(
                "no connected monitor advertises {}x{} @ {} Hz in its EDID",
                target_w,
                target_h,
                target_hz
            )
        })?;

        let mut pending_writes: Vec<(String, Vec<[u8; 128]>)> = Vec::new();
        for (mon_edid, check) in edids.iter().zip(report.monitors.iter()) {
            match &check.status {
                MonitorMatchStatus::Matched => continue,
                MonitorMatchStatus::OutOfRange(reason) => {
                    bail!("{} cannot safely accept timing: {reason}", mon_edid.name);
                }
                MonitorMatchStatus::PolarityOrTimingMismatch { .. }
                | MonitorMatchStatus::MissingTiming => {
                    // Always patch from the original hardware EDID if available so repeated patches stay clean.
                    let base_blocks = read_original_hardware_edid(&mon_edid.device_path)
                        .unwrap_or_else(|| mon_edid.blocks.clone());
                    let new_blocks = patch_edid_for_timing(&base_blocks, ref_timing)?;
                    pending_writes.push((mon_edid.device_path.clone(), new_blocks));
                }
            }
        }
        type BlockBackup = (u32, [u8; 128]);
        let mut applied_backups: Vec<(String, Option<Vec<BlockBackup>>)> = Vec::new();
        for (device_path, new_blocks) in &pending_writes {
            let previous = read_existing_override_entries(device_path);
            if let Err(err) = write_override_blocks(device_path, new_blocks) {
                applied_backups.push((device_path.clone(), previous));
                for (prev_path, prev_entries) in applied_backups.into_iter().rev() {
                    match prev_entries {
                        Some(entries) => {
                            let _ = write_override_entries(&prev_path, &entries);
                        }
                        None => delete_override_tree(&prev_path),
                    }
                }
                return Err(err);
            }
            applied_backups.push((device_path.clone(), previous));
        }
        let patched_count = pending_writes.len();
        if patched_count > 0 {
            restart_nvidia_display_adapters()?;
        }
        Ok(patched_count)
    }

    fn read_existing_override_entries(device_path: &str) -> Option<Vec<(u32, [u8; 128])>> {
        let subkey = device_path_to_reg_subkey(device_path)?;
        let wsub = wide(&subkey);
        let mut hkey = HKEY::default();
        unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(wsub.as_ptr()),
                Some(0),
                KEY_READ,
                &mut hkey,
            )
            .ok()
            .ok()?;
        }
        let existing = read_override_entries(hkey);
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        existing
    }

    fn delete_override_tree(device_path: &str) {
        if let Some(subkey) = device_path_to_reg_subkey(device_path) {
            let ov_path = format!(r"{subkey}\EDID_OVERRIDE");
            let wov = wide(&ov_path);
            let _ = unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, PCWSTR(wov.as_ptr())) };
        }
    }

    fn read_original_hardware_edid(device_path: &str) -> Option<Vec<[u8; 128]>> {
        let subkey = device_path_to_reg_subkey(device_path)?;
        let wsub = wide(&subkey);
        let mut hkey = HKEY::default();
        unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(wsub.as_ptr()),
                Some(0),
                KEY_READ,
                &mut hkey,
            )
            .ok()
            .ok()?;
        }
        let raw = read_reg_binary(hkey, "EDID");
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        raw.and_then(|r| parse_edid_blocks(&r).ok())
    }

    /// Delete any `EDID_OVERRIDE` keys created on connected monitors and restart display adapters.
    pub fn clear_edid_overrides(monitors: &[MonitorState]) -> Result<usize> {
        if !crate::sys::is_elevated() {
            bail!("Administrator privileges are required to remove Windows EDID_OVERRIDE entries");
        }
        let mut removed = 0usize;
        for m in monitors {
            let Some(subkey) = device_path_to_reg_subkey(&m.device_path) else {
                continue;
            };
            let ov_path = format!(r"{subkey}\EDID_OVERRIDE");
            let wov = wide(&ov_path);
            let rc = unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, PCWSTR(wov.as_ptr())) };
            if rc.is_ok() {
                removed += 1;
            }
        }
        if removed > 0 {
            restart_nvidia_display_adapters()?;
        }
        Ok(removed)
    }

    fn pnputil_exe() -> PathBuf {
        if let Some(root) = std::env::var_os("SystemRoot") {
            let p = PathBuf::from(root).join("System32").join("pnputil.exe");
            if p.is_file() {
                return p;
            }
        }
        PathBuf::from("pnputil.exe")
    }

    /// Restart active Windows Display adapters via `pnputil.exe` so `EDID_OVERRIDE`
    /// takes effect immediately without a full reboot (equivalent to CRU restart64).
    fn restart_adapters(nvidia_only: bool) -> Result<()> {
        let exe = pnputil_exe();
        let out = Command::new(&exe)
            .args(["/enum-devices", "/class", "Display", "/connected"])
            .creation_flags(NO_WIN)
            .output()
            .context("run pnputil /enum-devices")?;
        if !out.status.success() {
            let code = out
                .status
                .code()
                .map_or_else(|| "unknown".to_string(), |c| c.to_string());
            let detail = String::from_utf8_lossy(&out.stderr);
            let detail = detail.trim();
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stdout = stdout.trim();
            let msg = if !detail.is_empty() { detail } else { stdout };
            bail!("pnputil /enum-devices failed (exit {code}: {msg})");
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let ids = if nvidia_only {
            super::nvidia_pnputil_display_instance_ids(&text)
        } else {
            super::parse_pnputil_display_instance_ids(&text)
        };
        if ids.is_empty() {
            if nvidia_only {
                bail!("no connected NVIDIA Display adapter found to restart");
            }
            bail!(
                "no connected Display adapter found to restart; reboot Windows to apply EDID_OVERRIDE"
            );
        }
        for id in ids {
            let max_attempts = if nvidia_only { 2 } else { 1 };
            let mut attempt = 0;
            loop {
                attempt += 1;
                let out = Command::new(&exe)
                    .args(["/restart-device", &id])
                    .creation_flags(NO_WIN)
                    .output()
                    .with_context(|| format!("restart display adapter {id}"))?;
                if out.status.success() {
                    break;
                }
                let raw_code = out.status.code();
                if raw_code == Some(3010) && nvidia_only && attempt < max_attempts {
                    std::thread::sleep(std::time::Duration::from_millis(1500));
                    continue;
                }
                let code = raw_code.map_or_else(|| "unknown".to_string(), |c| c.to_string());
                let detail = String::from_utf8_lossy(&out.stderr);
                let detail = detail.trim();
                let stdout = String::from_utf8_lossy(&out.stdout);
                let stdout = stdout.trim();
                let msg = if !detail.is_empty() { detail } else { stdout };
                if raw_code == Some(3010) && nvidia_only {
                    bail!(
                        "pnputil /restart-device requires a Windows reboot for {id} (exit 3010); scaling recovery will finish after reboot"
                    );
                }
                if msg.is_empty() {
                    bail!(
                        "pnputil /restart-device failed for {id} (exit {code}); reboot Windows to apply EDID_OVERRIDE"
                    );
                }
                bail!(
                    "pnputil /restart-device failed for {id} (exit {code}: {msg}); reboot Windows to apply EDID_OVERRIDE"
                );
            }
        }
        Ok(())
    }

    pub fn restart_display_adapters() -> Result<()> {
        restart_adapters(false)
    }

    pub fn restart_nvidia_display_adapters() -> Result<()> {
        restart_adapters(true)
    }
}

#[cfg(windows)]
pub use win::{
    apply_surround_edid_match, clear_edid_overrides, read_connected_edids,
    restart_display_adapters, restart_nvidia_display_adapters,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_b64_fixture(s: &str) -> Vec<u8> {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut val = 0u32;
        let mut bits = 0u32;
        let mut out = Vec::new();
        for b in s.bytes() {
            if b == b'=' {
                break;
            }
            if let Some(pos) = TABLE.iter().position(|&c| c == b) {
                val = (val << 6) | (pos as u32);
                bits += 6;
                if bits >= 8 {
                    bits -= 8;
                    out.push(((val >> bits) & 0xFF) as u8);
                }
            }
        }
        out
    }

    // Real EDID captures from AOC 27G4ZR (1080p 240Hz) + ASUS VG27AQML5A (1440p 300Hz).
    const AOC_27G4ZR_B64: &str = "AP///////wAF45K05AgAACIkAQS1PCJ4P1q1rlBPnSQNUFS/7wDRwIGAMWgxfEVoRXxhaGF8AjqAGHE4LUBYLEUAVVAhAAAeAAAA/wAyUzVTOEhBMDAyMjc2AAAA/AAyN0c0WlIKICAgICAgAAAA/Qww8BkZPAEKICAgICAgASECAzLxTAEDBRQEEx8SAhGQPyMJBweDAQAA4wXjAeYGBwFiYgBtGgAAAgEw8AAAAAAAAHTYgKBwOB5AMEA1AFVQIQAAHhyCgIhwOC1AMCA1AFVQIQAAGotvgKBwOEBAMCA1AFVQIQAAHgAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAkw==";
    const ASUS_VG27AQML5A_B64: &str = "AP///////wAGsx0nAQEBARgkAQS1PCF4O9FArVBDrSYMUFQlSgCBQIGAgcCpQNHAAQEBAQEBVl4AoKCgKVAwIDUAVE8hAAAaAAAA/Q4wLaCgfwEKICAgICAgAAAA/ABWRzI3QVFNTDVBCiAgAAAA/wBXNkxNQVMwMzAzMjMKAvoCAzjxSwEDAhIREwQfkD9AIwkHB4MBAADjBcAAdBoAAAMBMPAAAAAAAAAsAQAAAAAA5gYFAWlpJBrmgKBwOGRAMCA1AFRPIQAAGm/CAKCgoFVQMCA6AFRPIQAAGgAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA/3ASeQMAAwFkXjEBBH8HnwAvgB8ANwSsAAIABAAI7AAE/wmfAC+AHwCfBWYAAgAJAD0RAQT/CZ8AL4AfAJ8FdgACAAkAypwBBP8JnwAvgB8AnwWyAAIACQDf6gEE/wmfAC+AHwCfBWMAAgAEAAAAAAAAAAAAAAAAAAAAAAAAAJaQ";

    #[test]
    fn detects_and_patches_real_mixed_triple_240hz_polarity_mismatch() {
        let aoc = parse_edid_blocks(&decode_b64_fixture(AOC_27G4ZR_B64)).unwrap();
        let asus = parse_edid_blocks(&decode_b64_fixture(ASUS_VG27AQML5A_B64)).unwrap();
        assert_eq!(aoc.len(), 2);
        assert_eq!(asus.len(), 3);
        assert!(aoc.iter().all(checksum_valid));
        assert!(asus.iter().all(checksum_valid));

        let monitors = vec![
            MonitorEdid {
                name: "27G4ZR Left".into(),
                device_path: r"\\?\DISPLAY#AOCB492#5&5ede980&0&UID4355#{e6f07b5f}".into(),
                blocks: aoc.clone(),
                has_override: false,
            },
            MonitorEdid {
                name: "VG27AQML5A Center".into(),
                device_path: r"\\?\DISPLAY#AUS271D#5&5ede980&0&UID4353#{e6f07b5f}".into(),
                blocks: asus.clone(),
                has_override: false,
            },
            MonitorEdid {
                name: "27G4ZR Right".into(),
                device_path: r"\\?\DISPLAY#AOCB492#5&5ede980&0&UID4357#{e6f07b5f}".into(),
                blocks: aoc.clone(),
                has_override: false,
            },
        ];

        let report = check_surround_timing_compatibility(&monitors, 1920, 1080, 240);
        assert!(!report.all_matched());
        assert!(report.needs_patch());
        assert_eq!(
            report.monitors[1].status,
            MonitorMatchStatus::PolarityOrTimingMismatch {
                current_polarity: "+/-",
                reference_polarity: "+/+",
                current_pclk_khz: 589_060,
                reference_pclk_khz: 554_120,
            }
        );

        let ref_timing = report.reference_timing.as_ref().unwrap();
        let patched_asus = patch_edid_for_timing(&asus, ref_timing).unwrap();
        assert_eq!(patched_asus.len(), 3);
        assert!(patched_asus.iter().all(checksum_valid));
        // Block 0 (native 2560x1440 + VRR range limits) and Block 2 (DisplayID 300 Hz) remain intact!
        assert_eq!(patched_asus[0], asus[0]);
        assert_eq!(patched_asus[2], asus[2]);

        let mut after = monitors;
        after[1].blocks = patched_asus;
        let report_after = check_surround_timing_compatibility(&after, 1920, 1080, 240);
        assert!(report_after.all_matched());
        assert!(!report_after.needs_patch());
    }

    #[test]
    fn patches_mismatched_timing_in_base_and_extension_blocks() {
        let aoc = parse_edid_blocks(&decode_b64_fixture(AOC_27G4ZR_B64)).unwrap();
        let asus = parse_edid_blocks(&decode_b64_fixture(ASUS_VG27AQML5A_B64)).unwrap();
        let mismatch_dtd = find_matching_mode(&asus, 1920, 1080, 240)
            .unwrap()
            .timing
            .raw;

        // Place the mismatched 1920x1080@240Hz DTD in block 0 as well as its extension block.
        let mut base_mismatch = asus;
        base_mismatch[0][54..72].copy_from_slice(&mismatch_dtd);
        recompute_checksum(&mut base_mismatch[0]);
        assert!(base_mismatch.iter().all(checksum_valid));

        let monitors = vec![
            MonitorEdid {
                name: "27G4ZR Left".into(),
                device_path: r"\\?\DISPLAY#AOCB492#5&5ede980&0&UID4355#{e6f07b5f}".into(),
                blocks: aoc.clone(),
                has_override: false,
            },
            MonitorEdid {
                name: "Base Block Mismatch".into(),
                device_path: r"\\?\DISPLAY#AUS271D#5&5ede980&0&UID4353#{e6f07b5f}".into(),
                blocks: base_mismatch.clone(),
                has_override: false,
            },
            MonitorEdid {
                name: "27G4ZR Right".into(),
                device_path: r"\\?\DISPLAY#AOCB492#5&5ede980&0&UID4357#{e6f07b5f}".into(),
                blocks: aoc,
                has_override: false,
            },
        ];

        let report = check_surround_timing_compatibility(&monitors, 1920, 1080, 240);
        assert!(!report.all_matched());
        let ref_timing = report.reference_timing.as_ref().unwrap();
        let patched = patch_edid_for_timing(&base_mismatch, ref_timing).unwrap();
        assert_ne!(patched[0], base_mismatch[0]);
        assert_ne!(patched[1], base_mismatch[1]);
        assert!(patched.iter().all(checksum_valid));
        assert!(find_dtds(&patched)
            .into_iter()
            .filter(|loc| {
                loc.timing.width == ref_timing.width
                    && loc.timing.height == ref_timing.height
                    && (loc.timing.refresh_hz() - ref_timing.refresh_hz()).abs() <= 1.25
            })
            .all(|loc| loc.timing.timing_matches(ref_timing)));

        let mut after = monitors;
        after[1].blocks = patched;
        let report_after = check_surround_timing_compatibility(&after, 1920, 1080, 240);
        assert!(report_after.all_matched());
    }

    #[test]
    fn device_path_maps_to_expected_registry_subkey() {
        assert_eq!(
            device_path_to_reg_subkey(
                r"\\?\DISPLAY#AUS271D#5&5ede980&0&UID4353#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"
            )
            .as_deref(),
            Some(
                r"SYSTEM\CurrentControlSet\Enum\DISPLAY\AUS271D\5&5ede980&0&UID4353\Device Parameters"
            )
        );
        assert_eq!(device_path_to_reg_subkey(r"\\?\USB#VID_1234#1234"), None);
        assert_eq!(device_path_to_reg_subkey(r"\\?\DISPLAY#..#inst"), None);
        assert_eq!(device_path_to_reg_subkey(r"\\?\DISPLAY#AUS271D#a\b"), None);
    }

    #[test]
    fn pnputil_parser_handles_english_and_hungarian_locales() {
        let en = "\
Instance ID:                PCI\\VEN_10DE&DEV_2704&SUBSYS_1234&REV_A1\\4&1234&0&0008
Device Description:         NVIDIA GeForce RTX 4080
Class Name:                 Display
Status:                     Started
";
        let hu = "\
Példányazonosító:           PCI\\VEN_10DE&DEV_2704&SUBSYS_1234&REV_A1\\4&1234&0&0008
Eszköz leírása:             NVIDIA GeForce RTX 4080
Osztály neve:               Display
Állapot:                    Elindítva
";
        assert_eq!(
            parse_pnputil_display_instance_ids(en),
            vec![r"PCI\VEN_10DE&DEV_2704&SUBSYS_1234&REV_A1\4&1234&0&0008"]
        );
        assert_eq!(
            parse_pnputil_display_instance_ids(hu),
            vec![r"PCI\VEN_10DE&DEV_2704&SUBSYS_1234&REV_A1\4&1234&0&0008"]
        );
    }

    #[test]
    fn scaling_recovery_restart_filter_keeps_only_nvidia_adapters() {
        let devices = "\
Instance ID: PCI\\VEN_8086&DEV_1234&SUBSYS_1234&REV_01\\1&1&1
Instance ID: PCI\\VEN_10DE&DEV_2704&SUBSYS_1234&REV_A1\\4&1234&0&0008
";
        assert_eq!(
            nvidia_pnputil_display_instance_ids(devices),
            vec![r"PCI\VEN_10DE&DEV_2704&SUBSYS_1234&REV_A1\4&1234&0&0008"]
        );
    }

    #[test]
    fn displayid_type1_timings_are_decoded_from_asus_fixture() {
        let asus = parse_edid_blocks(&decode_b64_fixture(ASUS_VG27AQML5A_B64)).unwrap();
        let did = decode_displayid_timings(&asus);
        assert!(did
            .iter()
            .any(|t| t.width == 2560 && t.height == 1440 && (t.refresh_hz() - 300.0).abs() <= 0.5));
        assert!(did
            .iter()
            .any(|t| t.width == 2560 && t.height == 1440 && (t.refresh_hz() - 240.0).abs() <= 0.5));
        assert!(find_matching_mode_any(&asus, 2560, 1440, 300).is_some());
    }

    #[test]
    fn merge_edid_override_applies_partial_block_one() {
        let base = parse_edid_blocks(&decode_b64_fixture(AOC_27G4ZR_B64)).unwrap();
        assert!(base.len() >= 2);
        let mut custom_blk1 = base[1];
        custom_blk1[127] ^= 0x01;
        let merged = merge_edid_override(Some(base.clone()), &[(1, custom_blk1)]).unwrap();
        assert_eq!(merged[0], base[0]);
        assert_eq!(merged[1], custom_blk1);
    }
}
