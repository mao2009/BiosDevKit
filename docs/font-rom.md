# Font ROM layout (`biosdevkit::font_rom`)

Generic layer: glyph layout validation (1/4/8 bpp, MSB/LSB-first bit
order, explicit row stride), overflow-checked glyph offsets and ROM
size, coverage reports (missing/duplicate codepoints), duplicate
glyph detection, and row pack/unpack round-trips.

Adapter layer (e.g. 3DO): character-code mapping (JIS ku-ten), JFNT
container/header layout, bank placement. None of that lives here.

Licenses stay separate:
- This tool: MIT.
- Shinonome Gothic 16 (oss-3do-bios standard path): effective public
  domain upstream, local identifier `PublicDomain-Shinonome`;
  glyphs are explicitly **not** relicensed as MIT
  (oss-3do-bios `docs/THIRD_PARTY.md`).
- Unifont-derived ROMs: SIL OFL 1.1 plus upstream GPL conditions.
Input/output provenance hashes use the existing sha256 manifest.
No glyph data ships in this repository.

## Round 2: resource limits and duplicate groups (CR-BDK-13/14)

`MAX_ROW_BYTES`(1MiB)/`MAX_GLYPH_BYTES`(16MiB)/`MAX_ROM_BYTES`(512MiB)/
`MAX_GLYPHS`(16M) are enforced in `validate()` before allocation;
usize conversions are checked. `duplicate_glyph_groups()` groups by
exact bytes in O(n log n) (no O(n^2) scan); legacy
`find_duplicate_glyphs()` derives capped pairs
(`MAX_DUPLICATE_PAIRS`) from the groups.

## Round 3 (R3-01/R3-02)

`validate()` also enforces the whole-ROM contract with checked
arithmetic: `base_offset + glyph_count * glyph_stride <=
MAX_ROM_BYTES` (previously only `rom_size()`/`glyph_offset()`
checked it). `find_duplicate_glyphs_report()` returns
`(pairs, truncated)` so cap truncation is observable; the legacy
`find_duplicate_glyphs()` keeps its signature and drops the flag.
