//! `Tests/varLib/avar_analyze_test.py`.

mod avar_common;

use avar_common::*;
use fontoxide_ttlib::ot::varmap::DeltaSetIndexMap;
use fontoxide_ttlib::tables::Fvar;
use fontoxide_ttlib::tables::json::{JsonValue, loads};
use fontoxide_varlib::avar::ForwardMapper;
use fontoxide_varlib::avar::analyze::{ContourOptions, analyze, contours};
use fontoxide_varlib::avar::cli::analyze_run;

const PLATEAU: &[(f64, f64)] = &[
	(-1.0, -1.0),
	(0.0, 0.0),
	(0.25, 0.5),
	(0.5, 0.5),
	(1.0, 1.0),
];

fn number(v: &JsonValue) -> f64 {
	match v {
		JsonValue::Float(f) => *f,
		JsonValue::Int(i) => i.parse().unwrap_or(f64::NAN),
		_ => f64::NAN,
	}
}

fn field<'a>(v: &'a JsonValue, key: &str) -> &'a JsonValue {
	v.get(key).unwrap_or(&JsonValue::Null)
}

fn array(v: &JsonValue) -> &[JsonValue] {
	match v {
		JsonValue::Array(a) => a,
		_ => &[],
	}
}

fn keys(v: &JsonValue) -> Vec<&str> {
	match v {
		JsonValue::Object(o) => o.iter().map(|(k, _)| k.as_str()).collect(),
		_ => vec![],
	}
}

/// A JSON value as nested lists of numbers (for comparisons).
fn numbers(v: &JsonValue) -> Vec<Vec<f64>> {
	array(v)
		.iter()
		.map(|item| array(item).iter().map(number).collect())
		.collect()
}

fn location_of(v: &JsonValue) -> Vec<(String, f64)> {
	match v {
		JsonValue::Object(o) => o.iter().map(|(k, v)| (k.clone(), number(v))).collect(),
		_ => vec![],
	}
}

#[test]
fn test_identity() -> TestResult {
	let result = analyze(&mut analyze_font(None, &[], &[])?)?;
	assert_eq!(keys(field(&result, "axes")), ["wght", "wdth"]);
	assert_eq!(location_of(field(&result, "fixed")), loc(&[("priv", 0.0)]));
	assert!(array(field(&result, "boundaries")).is_empty());
	assert!(array(field(&result, "regions")).is_empty());
	let bounds = field(&result, "outputBounds");
	for (t, expected) in [
		("wght", [-1.0, 1.0]),
		("wdth", [-1.0, 1.0]),
		("priv", [0.0, 0.0]),
	] {
		let values: Vec<f64> = array(field(bounds, t)).iter().map(number).collect();
		assert_eq!(values, expected);
	}
	// Without avar, the fixed axis keeps the integer zero of its range.
	assert_eq!(
		field(bounds, "priv"),
		&JsonValue::Array(vec![JsonValue::int(0), JsonValue::int(0)])
	);
	Ok(())
}

#[test]
fn test_hidden_input_disables_region_but_hidden_output_is_retained() -> TestResult {
	let mut font = analyze_font(
		Some(&[
			&[("priv", (0.0, 1.0, 1.0))],
			&[("wght", (0.0, 0.5, 1.0)), ("wdth", (-1.0, -0.5, 0.0))],
		]),
		&[("priv", &[1.0, 1.0])],
		&[],
	)?;
	let result = analyze(&mut font)?;
	let regions = array(field(&result, "regions"));
	assert_eq!(regions.len(), 1);
	assert_eq!(number(field(&regions[0], "index")), 1.0);
	assert_eq!(field(&regions[0], "interaction"), &JsonValue::Bool(true));
	let ranges = field(&regions[0], "ranges");
	assert_eq!(keys(ranges), ["wght", "wdth"]);
	assert_eq!(numbers(field(ranges, "wght")), [[0.0, 1.0]]);
	assert_eq!(numbers(field(ranges, "wdth")), [[-1.0, 0.0]]);
	assert_eq!(
		location_of(field(&regions[0], "outputs")),
		loc(&[("priv", 1.0)])
	);
	assert_eq!(array(field(&result, "boundaries")).len(), 6);
	Ok(())
}

#[test]
fn test_segment_and_region_preimages_in_user_units() -> TestResult {
	let mut font = analyze_font(
		Some(&[&[("wght", (0.0, 0.5, 1.0))]]),
		&[("priv", &[1.0])],
		&[("wght", PLATEAU)],
	)?;
	{
		let axis = &mut font.require::<Fvar>()?.axes[0];
		axis.min_value = 100.0;
		axis.default_value = 400.0;
		axis.max_value = 900.0;
	}
	let result = analyze(&mut font)?;
	let boundaries = array(field(&result, "boundaries"));
	let peaks: Vec<f64> = boundaries
		.iter()
		.filter(|b| {
			field(b, "kind") == &JsonValue::str("region")
				&& array(field(b, "roles")).contains(&JsonValue::str("peak"))
		})
		.map(|b| number(field(b, "value")))
		.collect();
	assert_eq!(peaks, [525.0, 650.0]);
	let regions = array(field(&result, "regions"));
	assert_eq!(
		numbers(field(field(&regions[0], "ranges"), "wght")),
		[[400.0, 900.0]]
	);
	let mut segments: Vec<f64> = boundaries
		.iter()
		.filter(|b| field(b, "kind") == &JsonValue::str("segment"))
		.map(|b| number(field(b, "value")))
		.collect();
	segments.sort_by(f64::total_cmp);
	segments.dedup();
	assert_eq!(segments, [400.0, 525.0, 650.0]);
	Ok(())
}

#[test]
fn test_plateau_preimage_of_zero_width_support() -> TestResult {
	let mut font = analyze_font(
		Some(&[&[("wght", (0.5, 0.5, 0.5))]]),
		&[("priv", &[1.0])],
		&[("wght", PLATEAU)],
	)?;
	let result = analyze(&mut font)?;
	let regions = array(field(&result, "regions"));
	let ranges = field(&regions[0], "ranges");
	assert_eq!(keys(ranges), ["wght"]);
	assert_eq!(numbers(field(ranges, "wght")), [[0.25, 0.5]]);
	Ok(())
}

#[test]
fn test_varstore_indices() -> TestResult {
	for variant in ["null", "invalid", "shared", "truncated"] {
		let mut font = analyze_font(
			Some(&[&[("wght", (0.0, 1.0, 1.0))]]),
			&[("wght", &[0.25]), ("priv", &[0.5])],
			&[],
		)?;
		let table = &mut avar(&mut font)?.table;
		let index_map = |mapping: Vec<u64>| {
			Some(Box::new(DeltaSetIndexMap {
				format: None,
				mapping,
			}))
		};
		match variant {
			"null" => table.var_store = None,
			"invalid" => table.var_idx_map = index_map(vec![0xFFFF_FFFF; 3]),
			"shared" => table.var_idx_map = index_map(vec![2, 2, 2]),
			_ => table.var_idx_map = index_map(vec![2]),
		}
		let result = analyze(&mut font)?;
		let regions = array(field(&result, "regions"));
		assert_eq!(
			!regions.is_empty(),
			matches!(variant, "shared" | "truncated"),
			"{variant}"
		);
		if variant == "shared" {
			assert_eq!(
				location_of(field(&regions[0], "outputs")),
				loc(&[("wght", 0.5), ("wdth", 0.5), ("priv", 0.5)])
			);
		} else if variant == "truncated" {
			assert_eq!(
				location_of(field(&regions[0], "outputs")),
				loc(&[("wght", 0.5)])
			);
		}
	}
	Ok(())
}

#[test]
fn test_bounds_cover_rounded_clipped_outputs() -> TestResult {
	let mut font = analyze_font(
		Some(&[
			&[],
			&[("wght", (0.0, 0.5, 1.0))],
			&[("wght", (-1.0, -0.5, 0.0)), ("wdth", (0.0, 1.0, 1.0))],
			&[("priv", (0.0, 1.0, 1.0))],
		]),
		&[
			("wght", &[0.1, 0.75, -0.5, 1.0]),
			("priv", &[0.25, -0.5, 1.0, 1.0]),
		],
		&[],
	)?;
	let result = analyze(&mut font)?;
	let bounds = field(&result, "outputBounds");
	let mapper = ForwardMapper::new(&mut font)?;
	for x in [-1.0, -0.5, 0.0, 0.25, 0.5, 0.75, 1.0] {
		for y in [-1.0, 0.0, 0.5, 1.0] {
			let actual = mapper.map(&loc(&[("wght", x), ("wdth", y)]), false, true, false)?;
			for (t, value) in actual {
				let range: Vec<f64> = array(field(bounds, &t)).iter().map(number).collect();
				assert!(
					range[0] <= value && value <= range[1],
					"{t} {value} {range:?}"
				);
			}
		}
	}
	Ok(())
}

#[test]
fn test_constant_bias_bounds_clamp_both_ends() -> TestResult {
	let mut font = analyze_font(Some(&[&[]]), &[("priv", &[2.0])], &[])?;
	let result = analyze(&mut font)?;
	// `min(1, max(-1, v))` keeps the integers.
	assert_eq!(
		field(field(&result, "outputBounds"), "priv"),
		&JsonValue::Array(vec![JsonValue::int(1), JsonValue::int(1)])
	);
	Ok(())
}

#[test]
fn test_analyze_cli() -> TestResult {
	let dir = temp_dir("analyze-cli")?;
	let path = save(&mut analyze_font(None, &[], &[])?, &dir)?;
	let (code, out, _) = run(analyze_run, &[&path])?;
	assert_eq!(code, 0);
	assert_eq!(
		location_of(field(&loads(&out)?, "fixed")),
		loc(&[("priv", 0.0)])
	);
	std::fs::remove_dir_all(dir)?;
	Ok(())
}

fn options(samples: i64) -> ContourOptions {
	ContourOptions {
		samples,
		..Default::default()
	}
}

fn strings(items: &[&str]) -> Vec<String> {
	items.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn test_one_axis_contours_and_plateaus() -> TestResult {
	let mut font = analyze_font(
		Some(&[&[("wght", (0.0, 0.5, 1.0))]]),
		&[("priv", &[1.0])],
		&[],
	)?;
	let axes = strings(&["wght"]);
	let result = contours(&mut font, &axes, "priv", 0.25, &options(2))?;
	let points: Vec<f64> = numbers(field(&result, "points"))
		.iter()
		.map(|p| p[0])
		.collect();
	assert_eq!(points.len(), 2);
	assert!((points[0] - 0.125).abs() <= 1e-6 && (points[1] - 0.875).abs() <= 1e-6);
	assert!(array(field(&result, "lines")).is_empty());
	let result = contours(&mut font, &axes, "priv", 0.0, &options(2))?;
	let lines: Vec<Vec<Vec<f64>>> = array(field(&result, "lines")).iter().map(numbers).collect();
	assert_eq!(lines, [[[-1.0], [0.0]]]);
	assert_eq!(numbers(field(&result, "points")), [[1.0]]);
	Ok(())
}

#[test]
fn test_two_axis_hyperbola() -> TestResult {
	let mut font = analyze_font(
		Some(&[&[("wght", (0.0, 1.0, 1.0)), ("wdth", (0.0, 1.0, 1.0))]]),
		&[("priv", &[1.0])],
		&[],
	)?;
	let result = contours(
		&mut font,
		&strings(&["wght", "wdth"]),
		"priv",
		0.25,
		&options(17),
	)?;
	let lines = array(field(&result, "lines"));
	assert_eq!(lines.len(), 1);
	assert_eq!(field(&result, "approximate"), &JsonValue::Bool(true));
	for p in numbers(&lines[0]) {
		assert!((p[0] * p[1] - 0.25).abs() <= 0.25e-6, "{p:?}");
	}
	assert_eq!(location_of(field(&result, "fixed")), loc(&[("priv", 0.0)]));
	Ok(())
}

#[test]
fn test_two_axis_isolated_maximum() -> TestResult {
	let mut font = analyze_font(
		Some(&[&[("wght", (0.0, 0.5, 1.0)), ("wdth", (0.0, 0.5, 1.0))]]),
		&[("priv", &[1.0])],
		&[],
	)?;
	let result = contours(
		&mut font,
		&strings(&["wght", "wdth"]),
		"priv",
		1.0,
		&options(3),
	)?;
	assert_eq!(numbers(field(&result, "points")), [[0.5, 0.5]]);
	assert!(array(field(&result, "lines")).is_empty());
	assert!(array(field(&result, "boxes")).is_empty());
	Ok(())
}

#[test]
fn test_contours_reject_jumps_including_domain_edge() -> TestResult {
	for peak in [0.5, 1.0] {
		let mut font = analyze_font(
			Some(&[&[("wght", (peak, peak, peak))]]),
			&[("priv", &[1.0])],
			&[],
		)?;
		let err = contours(
			&mut font,
			&strings(&["wght"]),
			"priv",
			0.5,
			&Default::default(),
		)
		.expect_err("a jump");
		assert!(err.to_string().contains("jump"), "{err}");
	}
	Ok(())
}

#[test]
fn test_slice_validation() -> TestResult {
	let cases: [(&[&str], ContourOptions, &str); 5] = [
		(&["priv"], Default::default(), "non-hidden"),
		(&["wght", "wght"], Default::default(), "distinct"),
		(
			&["wght"],
			ContourOptions {
				location: loc(&[("priv", 0.5)]),
				..Default::default()
			},
			"default",
		),
		(
			&["wght"],
			ContourOptions {
				location: loc(&[("wght", 0.5)]),
				..Default::default()
			},
			"fix slice",
		),
		(&["wght", "wdth"], options(1000), "65536"),
	];
	for (axes, options, message) in cases {
		let mut font = analyze_font(None, &[], &[])?;
		let err = contours(&mut font, &strings(axes), "priv", 0.0, &options).expect_err(message);
		assert!(err.to_string().contains(message), "{err}");
	}
	Ok(())
}
