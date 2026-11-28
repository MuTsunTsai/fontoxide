//! Port of the classes `CFF2ToCFFTest` and `CFFToCFF2Test` of fontTools'
//! `Tests/cffLib/cffLib_test.py`, and of `Tests/cffLib/width_test.py`.
//!
//! `_makeCFF2Font` is in `tools/reference/cff2_to_cff_fixtures.py`, as FontBuilder is not
//! ported. It also saves what fontTools converts the fonts to, for comparing;
//! `tools/reference/cff_to_cff2_fixtures.py` does the same for `CFFToCFF2Test`.

use std::path::PathBuf;

use fontoxide_misc::transform::Transform;
use fontoxide_pens::{Pen, Point};
use fontoxide_ttlib::cff::cff_to_cff2::convert_cff_to_cff2;
use fontoxide_ttlib::cff::cff2_to_cff::{convert_cff2_to_cff, get_hmtx_tag};
use fontoxide_ttlib::cff::dict::Value;
use fontoxide_ttlib::tables::{Cff, Cff2, Hmtx};
use fontoxide_ttlib::{
	DefaultTable, Font, GlyphSet, ReadOptions, Result, TableKey, Tag, TtxOptions, WriteOptions,
};

fn data(name: &str) -> String {
	let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
		.join("tests/data")
		.join(name);
	std::fs::read_to_string(path)
		.expect("a fixture")
		.replace("\r\n", "\n")
}

fn save_and_load(font: &mut Font, options: ReadOptions) -> Result<Font> {
	Font::read(font.write(&WriteOptions::default())?, options)
}

/// `_makeCFF2Font`: the fixture is loaded from binary, not from XML, as
/// `convertCFF2ToCFF` needs.
fn make_cff2_font(fixture: &str) -> Result<Font> {
	let mut font = Font::new();
	font.recalc_bboxes = false;
	font.recalc_timestamp = false;
	font.import_ttx(&data(&format!("{fixture}.ttx")))?;
	save_and_load(
		&mut font,
		ReadOptions {
			recalc_bboxes: false,
			recalc_timestamp: false,
			..Default::default()
		},
	)
}

/// A pen that records what is drawn (`RecordingPen`).
#[derive(Default)]
struct RecordingPen {
	value: Vec<(&'static str, Vec<Point>)>,
}

impl Pen for RecordingPen {
	fn move_to(&mut self, pt: Point) -> fontoxide_pens::Result<()> {
		self.value.push(("moveTo", vec![pt]));
		Ok(())
	}

	fn line_to(&mut self, pt: Point) -> fontoxide_pens::Result<()> {
		self.value.push(("lineTo", vec![pt]));
		Ok(())
	}

	fn curve_to(&mut self, points: &[Point]) -> fontoxide_pens::Result<()> {
		self.value.push(("curveTo", points.to_vec()));
		Ok(())
	}

	fn q_curve_to(
		&mut self,
		off_curves: &[Point],
		on_curve: Option<Point>,
	) -> fontoxide_pens::Result<()> {
		let mut points = off_curves.to_vec();
		points.extend(on_curve);
		self.value.push(("qCurveTo", points));
		Ok(())
	}

	fn close_path(&mut self) -> fontoxide_pens::Result<()> {
		self.value.push(("closePath", Vec::new()));
		Ok(())
	}

	fn end_path(&mut self) -> fontoxide_pens::Result<()> {
		self.value.push(("endPath", Vec::new()));
		Ok(())
	}

	fn add_component(
		&mut self,
		_glyph_name: &str,
		_transformation: Transform,
	) -> fontoxide_pens::Result<()> {
		self.value.push(("addComponent", Vec::new()));
		Ok(())
	}
}

type Drawing = Vec<(u16, Vec<(&'static str, Vec<Point>)>)>;

/// `_drawGlyphs`.
fn draw_glyphs(font: &mut Font) -> Result<Drawing> {
	let order = font.glyph_order()?;
	let names = order.names().to_vec();
	let widths = font.require::<Hmtx>()?.metrics.clone();
	let glyph_set = GlyphSet::new(font)?;
	let mut result = Vec::new();
	for (gid, name) in names.iter().enumerate() {
		let mut pen = RecordingPen::default();
		glyph_set.draw(name, &mut pen)?;
		result.push((widths[&(gid as u32)].0, pen.value));
	}
	Ok(result)
}

/// `_convertAndReload`.
fn convert_and_reload(font: &mut Font) -> Result<Font> {
	convert_cff2_to_cff(font, true)?;
	save_and_load(font, ReadOptions::default())
}

fn glyph_order(font: &mut Font) -> Result<Vec<String>> {
	Ok(font.glyph_order()?.names().to_vec())
}

/// What fontTools converts the font to.
fn assert_same_as_font_tools(font: &mut Font, fixture: &str) -> Result<()> {
	let ttx = font.to_ttx(&TtxOptions {
		tables: vec![TableKey::Table(Tag::new(b"CFF "))],
		newline: "\n".into(),
		..Default::default()
	})?;
	// `ttLibVersion` and `sfntVersion` are not of interest.
	let lines = |s: &str| {
		s.lines()
			.filter(|l| !l.starts_with("<ttFont "))
			.map(str::to_owned)
			.collect::<Vec<_>>()
	};
	assert_eq!(
		lines(&ttx),
		lines(&data(&format!("{fixture}.converted.ttx")))
	);
	Ok(())
}

#[test]
fn test_single_fontdict_converts_to_name_keyed() -> Result<()> {
	let glyphs = [".notdef", "A", "B"];
	let fixture = "cff2_single_fontdict";
	let mut font = make_cff2_font(fixture)?;
	let expected = draw_glyphs(&mut font)?;

	let mut font = convert_and_reload(&mut font)?;

	let top = &font.require::<Cff>()?.cff.top_dicts[0];
	assert!(top.get("ROS").is_none());
	assert!(top.fd_array.is_none());
	assert!(top.fd_select.is_none());
	assert!(top.private.is_some());
	assert_eq!(glyph_order(&mut font)?, glyphs);
	assert_eq!(draw_glyphs(&mut font)?, expected);
	assert_same_as_font_tools(&mut font, fixture)
}

#[test]
fn test_multiple_fontdicts_converts_to_cid_keyed() -> Result<()> {
	let fixture = "cff2_multiple_fontdicts";
	let mut font = make_cff2_font(fixture)?;
	let expected = draw_glyphs(&mut font)?;

	let mut font = convert_and_reload(&mut font)?;

	let top = &font.require::<Cff>()?.cff.top_dicts[0];
	assert!(top.is_cid());
	assert_eq!(
		top.get("ROS"),
		Some(Value::Tuple(vec![
			Value::Str("Adobe".to_owned()),
			Value::Str("Identity".to_owned()),
			Value::Int(0),
		]))
	);
	assert_eq!(top.fd_array.as_ref().map(Vec::len), Some(2));
	assert_eq!(glyph_order(&mut font)?, [".notdef", "cid00001", "cid00002"]);
	assert_eq!(draw_glyphs(&mut font)?, expected);
	assert_same_as_font_tools(&mut font, fixture)
}

#[test]
fn test_fd_select_not_yet_loaded() -> Result<()> {
	// fontTools reads the FDSelect of a freshly loaded font lazily, with the CFF2
	// glyph order that the conversion drops. Load the font as the CFF2ToCFF
	// command does.
	let fixture = "cff2_multiple_fontdicts";
	let mut font = make_cff2_font(fixture)?;
	let expected = draw_glyphs(&mut font)?;
	let mut font = save_and_load(
		&mut font,
		ReadOptions {
			recalc_bboxes: false,
			..Default::default()
		},
	)?;

	let mut font = convert_and_reload(&mut font)?;

	let top = &font.require::<Cff>()?.cff.top_dicts[0];
	assert_eq!(top.fd_array.as_ref().map(Vec::len), Some(2));
	assert_eq!(
		top.fd_select.as_ref().map(|s| s.gid_array.clone()),
		Some(vec![Some(0), Some(1), Some(1)])
	);
	assert_eq!(draw_glyphs(&mut font)?, expected);
	// fontTools 4.69.1 converts the freshly loaded font to the same table.
	assert_same_as_font_tools(&mut font, fixture)
}

// `Tests/cffLib/width_test.py`.

const HMTX: Tag = Tag::new(b"hmtx");
const UPPERCASE_HMTX: Tag = Tag::new(b"HMTX");

#[test]
fn test_get_hmtx_prefers_uppercase_companion() {
	let mut font = Font::new();
	font.insert(Box::new(DefaultTable::new(HMTX, Vec::new())));
	font.insert(Box::new(DefaultTable::new(UPPERCASE_HMTX, Vec::new())));

	assert_eq!(get_hmtx_tag(&font), UPPERCASE_HMTX);
}

#[test]
fn test_get_hmtx_uses_lowercase_without_companion() {
	let mut font = Font::new();
	font.insert(Box::new(DefaultTable::new(HMTX, Vec::new())));

	assert_eq!(get_hmtx_tag(&font), HMTX);
}

/// The widths come from `HMTX` in a font with the companion tables.
#[test]
fn uppercase_companion_is_not_ignored() -> Result<()> {
	use fontoxide_ttlib::beyond64k::{ConvertOptions, upper_tables};
	let mut font = make_cff2_font("cff2_single_fontdict")?;
	let mut expected = make_cff2_font("cff2_single_fontdict")?;
	convert_cff2_to_cff(&mut expected, true)?;
	upper_tables(&mut font, &ConvertOptions::default())?;
	assert!(font.contains(UPPERCASE_HMTX));
	convert_cff2_to_cff(&mut font, true)?;
	assert_eq!(
		font.require::<fontoxide_ttlib::tables::Cff>()?.cff,
		expected.require::<fontoxide_ttlib::tables::Cff>()?.cff
	);
	Ok(())
}

// `CFFToCFF2Test`.

fn cff_lib_data(name: &str) -> PathBuf {
	PathBuf::from(env!("CARGO_MANIFEST_DIR"))
		.join("../../upstream/fonttools/Tests/cffLib/data")
		.join(name)
}

fn read_font(path: PathBuf, options: ReadOptions) -> Result<Font> {
	Font::read(std::fs::read(path)?, options)
}

#[test]
fn test_conversion_without_glyph_names_in_post() -> Result<()> {
	// With a format 3 post table, the glyph names are only in the CFF charset. A
	// freshly loaded font has not read its glyph order yet. The fixture is the
	// font that the upstream test builds with FontBuilder.
	let fixture = "cff_without_glyph_names_in_post";
	let mut font = Font::new();
	font.recalc_timestamp = false;
	font.import_ttx(&data(&format!("{fixture}.ttx")))?;
	let binary = font.write(&WriteOptions::default())?;
	let mut font = Font::read(binary.clone(), ReadOptions::default())?;
	let expected = draw_glyphs(&mut font)?;
	let mut font = Font::read(binary, ReadOptions::default())?;

	convert_cff_to_cff2(&mut font)?;
	let mut font = save_and_load(&mut font, ReadOptions::default())?;

	// CFF2 has no glyph names: they come from the post table now.
	assert_eq!(glyph_order(&mut font)?, [".notdef", "A", "glyph00002"]);
	assert_eq!(draw_glyphs(&mut font)?, expected);
	// What fontTools converts the freshly loaded font to.
	let ttx = font.to_ttx(&TtxOptions {
		tables: vec![TableKey::Table(Tag::new(b"CFF2"))],
		newline: "\n".into(),
		..Default::default()
	})?;
	let lines = |s: &str| {
		s.lines()
			.filter(|l| !l.starts_with("<ttFont "))
			.map(str::to_owned)
			.collect::<Vec<_>>()
	};
	assert_eq!(lines(&ttx), lines(&data(&format!("{fixture}.CFF2.ttx"))));
	Ok(())
}

#[test]
fn test_roundtrip_with_local_subrs() -> Result<()> {
	let mut font = read_font(cff_lib_data("CFFToCFF2-1.otf"), ReadOptions::default())?;
	let expected = draw_glyphs(&mut font)?;
	convert_cff_to_cff2(&mut font)?;
	// Load the CFF2 font without touching the charstrings, so that the local Subrs
	// are still undecompiled when converting back to CFF.
	let mut font = save_and_load(
		&mut font,
		ReadOptions {
			recalc_bboxes: false,
			..Default::default()
		},
	)?;
	convert_cff2_to_cff(&mut font, true)?;
	let mut font = save_and_load(&mut font, ReadOptions::default())?;
	assert_eq!(draw_glyphs(&mut font)?, expected);
	Ok(())
}

#[test]
fn test_conversion() -> Result<()> {
	let mut font = read_font(cff_lib_data("CFFToCFF2-1.otf"), ReadOptions::default())?;
	convert_cff_to_cff2(&mut font)?;
	let mut font = save_and_load(&mut font, ReadOptions::default())?;
	assert!(!font.contains(Tag::new(b"CFF ")));
	font.require::<Cff2>()?;
	// What fontTools converts the font to.
	let ttx = font.to_ttx(&TtxOptions {
		tables: vec![TableKey::Table(Tag::new(b"CFF2"))],
		newline: "\n".into(),
		..Default::default()
	})?;
	let lines = |s: &str| {
		s.lines()
			.filter(|l| !l.starts_with("<ttFont "))
			.map(str::to_owned)
			.collect::<Vec<_>>()
	};
	assert_eq!(lines(&ttx), lines(&data("CFFToCFF2-1.CFF2.ttx")));
	Ok(())
}
