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
