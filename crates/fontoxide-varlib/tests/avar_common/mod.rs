//! Helpers of the tests ported from fontTools' `Tests/varLib/avar_*_test.py`.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::PathBuf;

use fontoxide_ttlib::ot::var_store::{build_var_data, build_var_region_list, build_var_store};
use fontoxide_ttlib::tables::fvar::Axis;
use fontoxide_ttlib::tables::{Avar, Fvar};
use fontoxide_ttlib::{Font, Tag, WriteOptions};
use fontoxide_varlib::avar::map;
use fontoxide_varlib::models::DictLocation;

pub type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// A support: axis tags and (start, peak, end).
pub type Support<'a> = &'a [(&'a str, (f64, f64, f64))];

pub fn tag(text: &str) -> Tag {
	Tag::from_str_padded(text).expect("a tag")
}

/// A location from pairs.
pub fn loc(items: &[(&str, f64)]) -> DictLocation {
	items.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect()
}

/// `make_font` of avar_reverse_test.py: axes 100/400/900 (400/400/900 for
/// `positive` ones), with the `hidden` ones flagged as hidden.
pub fn make_font(tags: &[&str], hidden: &[&str], positive: &[&str]) -> Font {
	let mut font = Font::new();
	let mut fvar = Fvar::default();
	for t in tags {
		fvar.axes.push(Axis {
			axis_tag: tag(t).0,
			min_value: if positive.contains(t) { 400.0 } else { 100.0 },
			default_value: 400.0,
			max_value: 900.0,
			flags: u16::from(hidden.contains(t)),
			axis_name_id: 256,
		});
	}
	font.insert(Box::new(fvar));
	font
}

/// The axis tags of a font.
pub fn axis_tags(font: &mut Font) -> TestResult<Vec<String>> {
	Ok(font
		.require::<Fvar>()?
		.axes
		.iter()
		.map(|a| Tag(a.axis_tag).to_string())
		.collect())
}

/// `round(v * 16384)`.
pub fn f2dot14(v: f64) -> i64 {
	(v * 16384.0).round_ties_even() as i64
}

/// The variation store of `add_avar2`: one region per support, one row per
/// axis (zeros where `deltas` has no entry).
pub fn var_store(
	tags: &[String],
	supports: &[Support<'_>],
	deltas: &[(&str, &[f64])],
) -> TestResult<fontoxide_ttlib::ot::types::VarStore> {
	let regions: Vec<BTreeMap<String, (f64, f64, f64)>> = supports
		.iter()
		.map(|s| s.iter().map(|(t, r)| ((*t).to_owned(), *r)).collect())
		.collect();
	let region_list = build_var_region_list(&regions, tags)?;
	let rows = tags
		.iter()
		.map(|t| match deltas.iter().find(|(k, _)| k == t) {
			Some((_, values)) => values.iter().map(|v| f2dot14(*v)).collect(),
			None => vec![0; supports.len()],
		})
		.collect();
	let data = build_var_data((0..supports.len() as u16).collect(), rows, false);
	Ok(build_var_store(region_list, vec![data]))
}

/// `add_avar2` of avar_reverse_test.py: an `avar` version 2 with identity
/// segment maps.
pub fn add_avar2(
	font: &mut Font,
	supports: &[Support<'_>],
	deltas: &[(&str, &[f64])],
) -> TestResult {
	let tags = axis_tags(font)?;
	let mut avar = Avar {
		major_version: 2,
		minor_version: 0,
		..Default::default()
	};
	for t in &tags {
		avar.segments
			.insert(tag(t), vec![(-1.0, -1.0), (0.0, 0.0), (1.0, 1.0)]);
	}
	avar.table.var_store = Some(Box::new(var_store(&tags, supports, deltas)?));
	font.insert(Box::new(avar));
	Ok(())
}

/// `make_font` of avar_analyze_test.py: axes `wght`, `wdth` and the hidden
/// `priv`, all -1/0/1.
pub fn analyze_font(
	supports: Option<&[Support<'_>]>,
	deltas: &[(&str, &[f64])],
	segments: &[(&str, &[(f64, f64)])],
) -> TestResult<Font> {
	let tags = ["wght", "wdth", "priv"];
	let mut font = Font::new();
	let mut fvar = Fvar::default();
	for t in tags {
		let mut axis = Axis::new(tag(t));
		axis.flags = u16::from(t == "priv");
		axis.axis_name_id = 256;
		fvar.axes.push(axis);
	}
	font.insert(Box::new(fvar));
	if supports.is_some() || !segments.is_empty() {
		let mut avar = Avar {
			major_version: if supports.is_some() { 2 } else { 1 },
			..Default::default()
		};
		for t in tags {
			avar.segments
				.insert(tag(t), vec![(-1.0, -1.0), (0.0, 0.0), (1.0, 1.0)]);
		}
		for (t, map) in segments {
			avar.segments.insert(tag(t), map.to_vec());
		}
		if let Some(supports) = supports {
			let names: Vec<String> = tags.iter().map(|t| (*t).to_owned()).collect();
			avar.table.var_store = Some(Box::new(var_store(&names, supports, deltas)?));
		}
		font.insert(Box::new(avar));
	}
	Ok(font)
}

/// The `avar` table of a font.
pub fn avar(font: &mut Font) -> TestResult<&mut Avar> {
	Ok(font.require::<Avar>()?)
}

/// `forward(font, location)`: `map(..., outputNormalized=True, dropZeroes=False)`.
pub fn forward(font: &mut Font, location: &[(String, f64)]) -> TestResult<DictLocation> {
	Ok(map(font, location, false, true, false)?.ok_or("no fvar")?)
}

/// `dict.get` of a location.
pub fn get(location: &[(String, f64)], key: &str) -> Option<f64> {
	location.iter().rev().find(|(k, _)| k == key).map(|e| e.1)
}

/// `assert_target`: the forward-mapped result is within `atol` of the target
/// (omitted axes target zero).
pub fn assert_target(
	font: &mut Font,
	result: &[(String, f64)],
	target: &[(String, f64)],
	atol: f64,
) -> TestResult {
	let actual = forward(font, result)?;
	let distance = fontoxide_misc::py::hypot(
		&actual
			.iter()
			.map(|(t, v)| v - get(target, t).unwrap_or(0.0))
			.collect::<Vec<_>>(),
	);
	assert!(distance <= atol, "{actual:?} vs {target:?}: {distance}");
	Ok(())
}

/// `pytest.approx` of two locations.
pub fn approx(a: &[(String, f64)], b: &[(String, f64)], abs: f64) -> bool {
	a.len() == b.len()
		&& a.iter()
			.all(|(k, v)| get(b, k).is_some_and(|w| (v - w).abs() <= abs.max(1e-6 * w.abs())))
}

/// A unique temporary directory for a test.
pub fn temp_dir(name: &str) -> TestResult<PathBuf> {
	let dir = std::env::temp_dir().join(format!("fontoxide-avar-{}-{name}", std::process::id()));
	std::fs::create_dir_all(&dir)?;
	Ok(dir)
}

/// Saves a font to `dir/test.ttf`; returns the path.
pub fn save(font: &mut Font, dir: &std::path::Path) -> TestResult<String> {
	let path = dir.join("test.ttf");
	std::fs::write(&path, font.write(&WriteOptions::default())?)?;
	Ok(path.to_string_lossy().into_owned())
}

/// Runs a command line; returns the exit code, stdout and stderr.
pub fn run(
	main: fn(
		&[&str],
		&mut dyn std::io::Write,
		&mut dyn std::io::Write,
	) -> fontoxide_varlib::errors::Result<i32>,
	args: &[&str],
) -> TestResult<(i32, String, String)> {
	let (mut out, mut err) = (Vec::new(), Vec::new());
	let code = main(args, &mut out, &mut err)?;
	Ok((code, String::from_utf8(out)?, String::from_utf8(err)?))
}

/// The `TAG=value` lines of a command line, as a location.
pub fn parse_lines(out: &str) -> DictLocation {
	out.lines()
		.filter_map(|line| line.split_once('='))
		.map(|(k, v)| (k.to_owned(), v.parse().unwrap_or(f64::NAN)))
		.collect()
}
