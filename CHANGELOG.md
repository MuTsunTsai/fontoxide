# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). fontoxide
is 0.x: each update to a new fontTools release bumps the minor version.

## 0.2.1 — 2026-12-23

### Fixed

- `varLib.instancer`: a SinglePos format 2 subtable whose Coverage is longer than its Value
  list (e.g. ValueCount 0, as in Noto Sans CJK VF) no longer fails with
  `IndexError: list index out of range`; the extra glyphs are dropped as fontTools does.

## 0.2.0 — 2026-11-28

Tracks fontTools 4.69.1 (the same code as 4.69.0). Every change of fontTools 4.69.0 is
ported, so the output changes where fontTools' does; see its
[release notes](https://github.com/fonttools/fonttools/releases/tag/4.69.0).

### Added

- `varLib.avar`: reverse coordinate mapping (`reverse`, `map` with `reverse`), `roundtrip`,
  `analyze` and `reachability`, with their command lines (fonttools#4424, #4432, #4433,
  #4434, #4444). The solver is a port of SciPy's `least_squares`, and the contours of
  ContourPy and `brentq` are ported too, so no Python package is needed. `varLib.avar.plot`
  is not ported (plotting).
- subset: `--retain-all-variation-sequences` (#4353).
- `pens.svgPathPen`: the `precision` parameter and `--precision` (#4358).
- `varLib.interpolatable`: `--show-graph`, `--progress` and `-j`/`--jobs` (#4440, #4442);
  `--jobs` uses threads and gives the same report as one process.
- merge: `-h`/`--help` (#4356), and `Merger::merge_inputs`, which also takes fonts in
  memory (#4407).
- WOFF and WOFF 2.0 reading bounds decompression as fontTools does
  (GHSA-868m-5w35-h9cq): the declared sizes are checked against `WoffLimits`
  (`ReadOptions::woff_limits`, `SfntReader::with_woff_limits`) before anything is
  decompressed, and decompression stops once the output exceeds the declared size.
- `misc.treeTools.minimum_spanning_tree`.

### Changed

- Fixes contributed upstream and released in fontTools 4.69.0 are now followed instead of
  reproduced: unknown charstring operators are ignored and kept as `unknown_*` tokens
  (#4410), `cffLib.CFF2ToCFF` and the instancer's `downgradeCFF2` handle an FDSelect
  (#4401), `CFFToCFF2` handles freshly loaded fonts (#4404), `scaleUpem` of COLRv1 by 2
  (#4405), `reorderGlyphs` on CFF2 and CID-keyed fonts (#4411, #4416), subset
  `--recalc-max-context` with `OS/2` versions 0 and 1 (#4417), cu2qu.ufo's modified check
  (#4419), `ttLib --optimize-font-speed` on collections (#4420), `fonttools diff` (#4421),
  `FontBuilder.setupAvar` with axis names (#4426), `avarPlanner`'s exit code (#4428),
  mtiLib's `subtable end` in any case (#4429), and the EBDT/CBDT composite closure when
  subsetting (#4453).
- subset keeps all standard name IDs (0–255) by default (#4403).
- Other changes of fontTools 4.69.0: TTX shows the axis name beside `STAT` `AxisIndex`
  values (#4398); cmap format 2 rejects a byte that is both a single-byte code and a lead
  byte (#4324); glyf rounds component offsets when calculating bounds (#4374); feaLib keeps
  the point order of `LigatureCaretByIndex` (#4357) and warns about a repeated
  `languagesystem` instead of failing (#4423); otlLib repartitions overlapping class-pair
  kerning rules (#4381) and splits `SingleSubst` lookups by size (#4383); IUP is validated
  before and after rounding (#4382); cu2qu computes the number of segments directly
  (#4452); cu2qu and qu2cu stop their fit tests after 64 halvings and on NaN (#4455); the
  instancer culls avar 2 regions at zero-support endpoints (#4449); `varLib.avar.map`
  handles omitted axes consistently (#4425); interpolatable handles sparse sources, labels
  masters with normalized and input locations, compares masters within axis subspaces and
  confirms candidates at the actual midpoint (#4386, #4431, #4432, #4440, #4441, #4443);
  designspaceLib checks `processing` across `<rules>` elements (#4439); head fixes the
  offset of very low timestamps (#4456); merge handles oversized cmap format 4 subtables
  (#4408).
- otlLib's PairPos compaction keeps Extension lookups as they are, as fontTools does,
  instead of failing.
- **Breaking:** `sfnt::zlib_decompress` takes the expected size and a description;
  `fontoxide_merge::USAGE` is replaced by `HELP`; `varlib::avar::map_main` moved to
  `varlib::avar::cli::map_main` and returns the exit code; `ReadOptions` has a new field,
  `woff_limits`.
- **Breaking:** `to_xml` and `from_xml` moved from the `Table` trait to a new trait,
  `TableXml`, and `fmt::Debug` is no longer a supertrait of `Table`. Programs that never
  read or write TTX no longer link the XML code of every table, which the vtable of
  `dyn Table` kept; a WebAssembly build that reads, instantiates, subsets and saves fonts
  shrank by about 38%. To migrate:
  - import `fontoxide_ttlib::TableXml` to call `to_xml` or `from_xml` on a table type;
  - on a `dyn Table`, call `fontoxide_ttlib::table::table_to_xml` or `table_from_xml`,
    which dispatch on the table's tag;
  - the `Debug` of `dyn Table` shows only its tag; downcast to see the contents.
- The tables of the multi-byte codecs (`shift_jis`, `gb2312`, `big5`, `euc_kr`, `johab`)
  are stored in a compact binary format, 114 KB instead of 734 KB, exported by
  `tools/reference/codecs_export.py`. Decoding and encoding are unchanged.

## 0.1.0 — 2026-11-11

Tracks fontTools 4.68.0.

### Added

- First release: a complete port of fontTools in 23 crates, producing byte-for-byte the
  same output as fontTools 4.68.0 with `fonttools[all]`, except for the differences
  listed in [COMPATIBILITY.md](COMPATIBILITY.md).
- Every fontTools subpackage except drawing and rendering: ttLib (with cffLib, TTX, WOFF
  and WOFF 2.0, all table types), subset, varLib (build, instancer, mutator, merger,
  interpolatable, avar, featureVars, …), merge, feaLib, otlLib, fontBuilder, colorLib,
  designspaceLib, ufoLib, cu2qu, qu2cu, pens, svgLib, t1Lib, voltLib, mtiLib, diff,
  unicodedata, encodings, agl, afmLib, tfmLib and misc, plus a port of the HarfBuzz
  repacker.
- The `fontoxide` command line (`fontoxide-cli`), which runs every fontTools command line
  (`fontoxide ttx`, `fontoxide subset`, `fontoxide varLib.instancer`, …); the
  `fonttools-names` feature also installs `fonttools`, `ttx`, `pyftsubset` and
  `pyftmerge`.
- Cargo features for each subpackage in the umbrella crate `fontoxide`, and for
  fontTools' extras (`woff`, `graphite`, `pathops`, `repacker`); all are on by default,
  like `pip install fonttools[all]`.
- Pure safe Rust (`#![forbid(unsafe_code)]`), building for `wasm32-unknown-unknown`.
