//! Generic bitmap font-ROM layout arithmetic and row packing.
//!
//! Platform adapters own character-code mapping and container formats
//! (e.g. the 3DO JFNT header / JIS ku-ten mapping stays in the 3DO
//! adapter). This module owns only the machine-neutral parts:
//! layout validation, glyph addressing with overflow checks, coverage
//! (missing/duplicate glyphs), and 1/4/8-bpp row bit packing.
//!
//! Provenance/license note: the tool is MIT; generated ROMs inherit the
//! *font's* license. Shinonome Gothic 16 is effective public domain
//! upstream (glyphs are explicitly NOT relicensed as MIT — see
//! oss-3do-bios docs/THIRD_PARTY.md, local identifier
//! `PublicDomain-Shinonome`); Unifont-derived ROMs remain under
//! SIL OFL 1.1 (plus upstream GPL conditions). Never conflate the two.
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// Resource ceilings (CR-BDK-13). Sizes above these are rejected before
/// any allocation proportional to the layout is attempted.
pub const MAX_ROW_BYTES: u64 = 1 << 20;
pub const MAX_GLYPH_BYTES: u64 = 1 << 24;
pub const MAX_ROM_BYTES: u64 = 1 << 29;
pub const MAX_GLYPHS: u32 = 1 << 24;
/// Cap on legacy pair enumeration output (CR-BDK-14).
pub const MAX_DUPLICATE_PAIRS: usize = 100_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitOrder {
    MsbFirst,
    LsbFirst,
}

impl BitOrder {
    pub fn as_str(&self) -> &'static str {
        match self {
            BitOrder::MsbFirst => "msb_first",
            BitOrder::LsbFirst => "lsb_first",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlyphLayout {
    pub glyph_width_px: u32,
    pub glyph_height_px: u32,
    pub bits_per_pixel: u32,
    pub bit_order: BitOrder,
    /// `None` means tightly packed rows.
    pub row_stride_bytes: Option<u32>,
    pub glyph_count: u32,
    pub base_offset: u64,
}

impl GlyphLayout {
    pub fn validate(&self) -> Result<(), String> {
        if self.glyph_width_px == 0 || self.glyph_height_px == 0 {
            return Err("glyph dimensions must be nonzero".into());
        }
        if !matches!(self.bits_per_pixel, 1 | 4 | 8) {
            return Err(format!(
                "unsupported bits_per_pixel {}",
                self.bits_per_pixel
            ));
        }
        if self.glyph_count == 0 {
            return Err("glyph_count must be nonzero".into());
        }
        if self.glyph_count > MAX_GLYPHS {
            return Err(format!(
                "glyph_count {} exceeds limit {MAX_GLYPHS}",
                self.glyph_count
            ));
        }
        if self.packed_row_bytes() > MAX_ROW_BYTES {
            return Err(format!(
                "packed row {} exceeds limit {MAX_ROW_BYTES}",
                self.packed_row_bytes()
            ));
        }
        if let Some(s) = self.row_stride_bytes {
            if u64::from(s) > MAX_ROW_BYTES {
                return Err(format!(
                    "row_stride_bytes {s} exceeds limit {MAX_ROW_BYTES}"
                ));
            }
        }
        if self.glyph_stride_bytes_ceil_exceeds() {
            return Err("glyph size exceeds limit".into());
        }
        // R3-01: whole-ROM contract belongs in validate() itself, so
        // every entry point (pack/unpack/offset/rom_size) rejects the
        // same layouts. Checked math on the raw stride (calling
        // glyph_stride_bytes() here would recurse into validate()).
        let stride = self
            .row_stride()
            .checked_mul(u64::from(self.glyph_height_px))
            .ok_or("glyph stride overflow")?;
        let total = u64::from(self.glyph_count)
            .checked_mul(stride)
            .and_then(|body| self.base_offset.checked_add(body))
            .ok_or("rom size overflow")?;
        if total > MAX_ROM_BYTES {
            return Err(format!("rom size {total} exceeds limit {MAX_ROM_BYTES}"));
        }
        if self.packed_row_bytes() > u64::from(u32::MAX) {
            return Err("packed row bytes overflow u32".into());
        }
        if let Some(s) = self.row_stride_bytes {
            if s == 0 {
                return Err("row_stride_bytes must be nonzero when set".into());
            }
            if u64::from(s) < self.packed_row_bytes() {
                return Err(format!(
                    "row_stride_bytes {s} smaller than packed row {}",
                    self.packed_row_bytes()
                ));
            }
        }
        Ok(())
    }
    pub fn packed_row_bytes(&self) -> u64 {
        (u64::from(self.glyph_width_px) * u64::from(self.bits_per_pixel)).div_ceil(8)
    }
    pub fn row_stride(&self) -> u64 {
        match self.row_stride_bytes {
            Some(s) if s > 0 => u64::from(s),
            _ => self.packed_row_bytes(),
        }
    }
    fn glyph_stride_bytes_ceil_exceeds(&self) -> bool {
        self.row_stride()
            .checked_mul(u64::from(self.glyph_height_px))
            .map(|v| v > MAX_GLYPH_BYTES)
            .unwrap_or(true)
    }
    pub fn glyph_stride_bytes(&self) -> Result<u64, String> {
        self.validate()?;
        self.row_stride()
            .checked_mul(u64::from(self.glyph_height_px))
            .ok_or_else(|| "glyph stride overflow".to_string())
    }
    pub fn glyph_offset(&self, index: u32) -> Result<u64, String> {
        self.validate()?;
        if index >= self.glyph_count {
            return Err(format!(
                "glyph index {index} out of range (count {})",
                self.glyph_count
            ));
        }
        let offset = self
            .base_offset
            .checked_add(
                u64::from(index)
                    .checked_mul(self.glyph_stride_bytes()?)
                    .ok_or("offset overflow")?,
            )
            .ok_or_else(|| "offset overflow".to_string())?;
        let end = offset
            .checked_add(self.glyph_stride_bytes()?)
            .ok_or("offset overflow")?;
        if end > MAX_ROM_BYTES {
            return Err(format!("glyph end {end} exceeds ROM limit {MAX_ROM_BYTES}"));
        }
        Ok(offset)
    }
    pub fn rom_size(&self) -> Result<u64, String> {
        self.validate()?;
        let total = self
            .base_offset
            .checked_add(
                u64::from(self.glyph_count)
                    .checked_mul(self.glyph_stride_bytes()?)
                    .ok_or("rom size overflow")?,
            )
            .ok_or_else(|| "rom size overflow".to_string())?;
        if total > MAX_ROM_BYTES {
            return Err(format!("rom size {total} exceeds limit {MAX_ROM_BYTES}"));
        }
        Ok(total)
    }
    pub fn to_json(&self) -> Value {
        json!({
            "glyph_width_px": self.glyph_width_px,
            "glyph_height_px": self.glyph_height_px,
            "bits_per_pixel": self.bits_per_pixel,
            "bit_order": self.bit_order.as_str(),
            "row_stride_bytes": self.row_stride(),
            "glyph_count": self.glyph_count,
            "base_offset": self.base_offset,
            "rom_size": self.rom_size().ok(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverageReport {
    pub missing: Vec<u32>,
    pub duplicates_in_available: Vec<u32>,
    pub duplicated_required: Vec<u32>,
}

fn sorted_dups(values: &[u32]) -> Vec<u32> {
    let mut seen = BTreeSet::new();
    let mut dups = BTreeSet::new();
    for v in values {
        if !seen.insert(*v) {
            dups.insert(*v);
        }
    }
    dups.into_iter().collect()
}

pub fn check_coverage(required: &[u32], available: &[u32]) -> CoverageReport {
    let avail: BTreeSet<u32> = available.iter().cloned().collect();
    let mut missing: BTreeSet<u32> = BTreeSet::new();
    for r in required {
        if !avail.contains(r) {
            missing.insert(*r);
        }
    }
    CoverageReport {
        missing: missing.into_iter().collect(),
        duplicates_in_available: sorted_dups(available),
        duplicated_required: sorted_dups(required),
    }
}

pub fn pack_row(pixels: &[u16], layout: &GlyphLayout) -> Result<Vec<u8>, String> {
    layout.validate()?;
    if pixels.len() != layout.glyph_width_px as usize {
        return Err(format!(
            "row has {} pixels, expected {}",
            pixels.len(),
            layout.glyph_width_px
        ));
    }
    let max = 1u32 << layout.bits_per_pixel;
    if pixels.iter().any(|p| u32::from(*p) >= max) {
        return Err(format!("pixel value >= 2^{}", layout.bits_per_pixel));
    }
    let stride =
        usize::try_from(layout.row_stride()).map_err(|_| "row stride exceeds usize".to_string())?;
    let mut out = Vec::new();
    out.try_reserve_exact(stride)
        .map_err(|_| "row allocation failed".to_string())?;
    out.resize(stride, 0);
    match layout.bits_per_pixel {
        8 => {
            for (i, p) in pixels.iter().enumerate() {
                out[i] = *p as u8;
            }
        }
        bpp => {
            let per_byte = 8 / bpp;
            for (i, p) in pixels.iter().enumerate() {
                let byte_idx = i / per_byte as usize;
                let slot = (i % per_byte as usize) as u32;
                let shift = match layout.bit_order {
                    BitOrder::MsbFirst => 8 - bpp * (slot + 1),
                    BitOrder::LsbFirst => bpp * slot,
                };
                out[byte_idx] |= (*p as u8) << shift;
            }
        }
    }
    Ok(out)
}

pub fn unpack_row(bytes: &[u8], layout: &GlyphLayout) -> Result<Vec<u16>, String> {
    layout.validate()?;
    if (bytes.len() as u64) < layout.packed_row_bytes() {
        return Err("row bytes shorter than packed row".into());
    }
    let mask: u16 = ((1u32 << layout.bits_per_pixel) - 1) as u16;
    let mut out = Vec::with_capacity(layout.glyph_width_px as usize);
    match layout.bits_per_pixel {
        8 => out.extend(
            bytes
                .iter()
                .take(layout.glyph_width_px as usize)
                .map(|b| u16::from(*b)),
        ),
        bpp => {
            let per_byte = 8 / bpp;
            for i in 0..layout.glyph_width_px as usize {
                let byte_idx = i / per_byte as usize;
                let slot = (i % per_byte as usize) as u32;
                let shift = match layout.bit_order {
                    BitOrder::MsbFirst => 8 - bpp * (slot + 1),
                    BitOrder::LsbFirst => bpp * slot,
                };
                out.push((u16::from(bytes[byte_idx] >> shift)) & mask);
            }
        }
    }
    Ok(out)
}

/// Groups of glyph indices with identical packed bytes, sorted by
/// first index. Uses ordered grouping plus exact byte comparison —
/// no O(n^2) scan, no hash-collision risk (CR-BDK-14). Result size is
/// O(n) groups worst case, never O(n^2).
pub fn duplicate_glyph_groups(glyphs: &[Vec<u8>]) -> Vec<Vec<usize>> {
    let mut by_bytes: BTreeMap<&[u8], Vec<usize>> = BTreeMap::new();
    for (i, g) in glyphs.iter().enumerate() {
        by_bytes.entry(g.as_slice()).or_default().push(i);
    }
    let mut groups: Vec<Vec<usize>> = by_bytes.into_values().filter(|g| g.len() > 1).collect();
    groups.sort_by_key(|g| g[0]);
    groups
}

/// Pairs of duplicated glyphs, derived from `duplicate_glyph_groups`.
/// Capped at `MAX_DUPLICATE_PAIRS` entries in deterministic order so
/// pathological inputs (all glyphs identical) cannot explode output.
/// Prefer `find_duplicate_glyphs_report` when truncation matters:
/// this legacy wrapper silently drops pairs beyond the cap (R3-02).
pub fn find_duplicate_glyphs(glyphs: &[Vec<u8>]) -> Vec<(usize, usize)> {
    find_duplicate_glyphs_capped(glyphs, MAX_DUPLICATE_PAIRS).0
}

/// Like `find_duplicate_glyphs`, but also reports whether the pair
/// list was truncated at the cap (R3-02).
pub fn find_duplicate_glyphs_report(glyphs: &[Vec<u8>]) -> (Vec<(usize, usize)>, bool) {
    find_duplicate_glyphs_capped(glyphs, MAX_DUPLICATE_PAIRS)
}

fn find_duplicate_glyphs_capped(glyphs: &[Vec<u8>], cap: usize) -> (Vec<(usize, usize)>, bool) {
    let mut pairs = Vec::new();
    let mut truncated = false;
    'outer: for group in duplicate_glyph_groups(glyphs) {
        for a in 0..group.len() {
            for b in (a + 1)..group.len() {
                if pairs.len() >= cap {
                    truncated = true;
                    break 'outer;
                }
                pairs.push((group[a], group[b]));
            }
        }
    }
    (pairs, truncated)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(bpp: u32, order: BitOrder) -> GlyphLayout {
        GlyphLayout {
            glyph_width_px: 16,
            glyph_height_px: 16,
            bits_per_pixel: bpp,
            bit_order: order,
            row_stride_bytes: None,
            glyph_count: 256,
            base_offset: 0x1000,
        }
    }

    #[test]
    fn validate_rejects_bad_layouts() {
        let mut l = layout(2, BitOrder::MsbFirst);
        assert!(l.validate().is_err());
        l = layout(1, BitOrder::MsbFirst);
        l.row_stride_bytes = Some(1); // packed is 2
        assert!(l.validate().is_err());
        l.row_stride_bytes = Some(4);
        assert!(l.validate().is_ok());
        assert_eq!(l.row_stride(), 4);
    }

    #[test]
    fn offsets_bounds_and_overflow() {
        let l = layout(1, BitOrder::MsbFirst);
        assert_eq!(l.glyph_offset(0).unwrap(), 0x1000);
        assert_eq!(l.glyph_offset(1).unwrap(), 0x1000 + 32);
        assert!(l.glyph_offset(256).is_err());
        let mut huge = l.clone();
        huge.glyph_count = u32::MAX;
        huge.base_offset = u64::MAX - 10;
        assert!(huge.rom_size().is_err());
        assert!(huge.glyph_offset(255).is_err());
    }

    #[test]
    fn coverage_reports_missing_and_duplicates() {
        let r = check_coverage(&[1, 2, 2, 9], &[1, 2, 2, 3]);
        assert_eq!(r.missing, vec![9]);
        assert_eq!(r.duplicates_in_available, vec![2]);
        assert_eq!(r.duplicated_required, vec![2]);
        let ok = check_coverage(&[1, 2], &[3, 2, 1]);
        assert!(ok.missing.is_empty() && ok.duplicates_in_available.is_empty());
    }

    #[test]
    fn pack_unpack_roundtrips_all_modes() {
        for (bpp, order) in [
            (1, BitOrder::MsbFirst),
            (1, BitOrder::LsbFirst),
            (4, BitOrder::MsbFirst),
            (4, BitOrder::LsbFirst),
            (8, BitOrder::MsbFirst),
        ] {
            let l = layout(bpp, order);
            let max = ((1u32 << bpp) - 1) as u16;
            let pixels: Vec<u16> = (0..16).map(|i| (i as u16) & max).collect();
            let bytes = pack_row(&pixels, &l).unwrap();
            assert_eq!(bytes.len() as u64, l.packed_row_bytes());
            assert_eq!(
                unpack_row(&bytes, &l).unwrap(),
                pixels,
                "bpp={bpp} {order:?}"
            );
        }
    }

    #[test]
    fn pack_rejects_out_of_range_and_wrong_width() {
        let l = layout(1, BitOrder::MsbFirst);
        let mut px = vec![0u16; 16];
        px[3] = 2;
        assert!(pack_row(&px, &l).is_err());
        assert!(pack_row(&[0u16; 15], &l).is_err());
        let mut l4 = layout(4, BitOrder::MsbFirst);
        l4.row_stride_bytes = Some(16);
        let bytes = pack_row(&[1u16; 16], &l4).unwrap();
        assert_eq!(bytes.len(), 16);
        assert!(bytes[8..].iter().all(|b| *b == 0));
    }

    #[test]
    fn huge_width_rejected_not_wrapped() {
        let mut l = layout(8, BitOrder::MsbFirst);
        // Reviewer case: u32 multiplication would wrap (0x2000_0000*8);
        // u64 math must stay exact and checked paths must Err on overflow.
        l.glyph_width_px = 0x2000_0000;
        l.glyph_height_px = u32::MAX;
        l.glyph_count = 256;
        assert_eq!(l.packed_row_bytes(), 0x2000_0000);
        assert!(l.validate().is_err()); // now also bounded by MAX_ROW_BYTES
        assert!(l.rom_size().is_err());
        let mut z = layout(1, BitOrder::MsbFirst);
        z.row_stride_bytes = Some(0);
        assert!(z.validate().is_err());
    }

    #[test]
    fn resource_limits_reject_oversize_layouts() {
        let mut l = layout(8, BitOrder::MsbFirst);
        l.glyph_width_px = 2_000_000; // packed row 2MB > 1MiB
        assert!(l.validate().unwrap_err().contains("exceeds limit"));
        let mut l2 = layout(8, BitOrder::MsbFirst);
        l2.glyph_count = MAX_GLYPHS + 1;
        assert!(l2.validate().is_err());
        let mut l3 = layout(1, BitOrder::MsbFirst);
        l3.glyph_height_px = 100_000; // glyph stride 200_000 < 16MiB ok; make rom huge:
        l3.glyph_count = MAX_GLYPHS;
        assert!(l3.rom_size().unwrap_err().contains("exceeds limit"));
        // R3-01: validate() itself enforces the whole-ROM contract
        // (base + count*stride <= MAX_ROM_BYTES), not just rom_size().
        assert!(l3.validate().unwrap_err().contains("rom size"));
        let mut l4 = layout(8, BitOrder::MsbFirst);
        l4.base_offset = u64::MAX - 8;
        assert!(l4.validate().is_err());
    }

    #[test]
    fn duplicate_pairs_report_truncation() {
        // R3-02: truncation must be observable, not silent.
        let same = vec![vec![7u8; 4]; 5];
        let (pairs, truncated) = find_duplicate_glyphs_capped(&same, 3);
        assert_eq!(pairs.len(), 3);
        assert!(truncated);
        let (pairs, truncated) = find_duplicate_glyphs_report(&same);
        assert_eq!(pairs.len(), 10);
        assert!(!truncated);
    }

    #[test]
    fn duplicate_groups_scale_and_cap() {
        // Shinonome-scale: 8000 distinct glyphs, one duplicated pair.
        let glyphs: Vec<Vec<u8>> = (0..8000u32)
            .map(|i| {
                let mut v = vec![0u8; 32];
                v[0..4].copy_from_slice(&i.to_le_bytes());
                v
            })
            .collect();
        let groups = duplicate_glyph_groups(&glyphs);
        assert!(groups.is_empty());
        let mut g2 = glyphs.clone();
        g2[123] = g2[4567].clone();
        assert_eq!(duplicate_glyph_groups(&g2), vec![vec![123, 4567]]);
        // all-identical: groups stay O(n), pairs capped
        let same = vec![vec![7u8; 16]; 5000];
        assert_eq!(duplicate_glyph_groups(&same).len(), 1);
        assert_eq!(duplicate_glyph_groups(&same)[0].len(), 5000);
        let pairs = find_duplicate_glyphs(&same);
        assert_eq!(pairs.len(), MAX_DUPLICATE_PAIRS);
    }

    #[test]
    fn duplicate_glyph_pairs_found() {
        let g = vec![vec![1, 2], vec![3], vec![1, 2], vec![1, 2]];
        assert_eq!(find_duplicate_glyphs(&g), vec![(0, 2), (0, 3), (2, 3)]);
    }
}
