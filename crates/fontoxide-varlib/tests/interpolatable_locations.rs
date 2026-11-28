//! `Tests/varLib/interpolatable_locations_test.py`.
//!
//! The `avar2_font` fixture (and its variant of `test_pretty_input_is_verified`)
//! is built by `tools/reference/interpolatable_fixtures.py`
//! (`synthetic/Avar2Labels.ttx`, `synthetic/Avar2Pretty.ttx`).

use std::collections::BTreeSet;

use fontoxide_misc::fixed_tools::float_to_fixed;
use fontoxide_ttlib::Font;
use fontoxide_varlib::avar::forward::ForwardMapper;
use fontoxide_varlib::interpolatable::{Location, LocationLabeler, run};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const SYNTHETIC: &str = concat!(
	env!("CARGO_MANIFEST_DIR"),
	"/tests/data/interpolatable/synthetic"
);
const AMSTELVAR: &str = concat!(
	env!("CARGO_MANIFEST_DIR"),
	"/../../upstream/fonttools/Tests/ttLib/tables/data/Amstelvar-avar2.subset.ttf"
);

fn load(name: &str) -> TestResult<Font> {
	let mut font = Font::new();
	font.import_ttx(&std::fs::read_to_string(format!("{SYNTHETIC}/{name}.ttx"))?)?;
	Ok(font)
}

/// An axis mapping of [`LocationLabeler`]: a `dict` of `dict`s.
type AxisMapping = Vec<(String, Vec<(f64, f64)>)>;

fn identity_mapping(font: &mut Font) -> TestResult<AxisMapping> {
	let fvar = font.require::<fontoxide_ttlib::tables::Fvar>()?;
	Ok(fvar
		.axes
		.iter()
		.map(|a| (a.tag_text(), vec![(-1.0, -1.0), (0.0, 0.0), (1.0, 1.0)]))
		.collect())
}

/// `labeler(font)`.
fn labeler(font: &mut Font) -> TestResult<LocationLabeler> {
	let mapping = identity_mapping(font)?;
	Ok(LocationLabeler::for_font(mapping, font, BTreeSet::new())?)
}

fn loc(items: &[(&str, f64)]) -> Location {
	items.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect()
}

#[test]
fn test_reachable_input_keeps_normalized_location() -> TestResult {
	let mut font = load("Avar2Labels")?;
	let mut labels = labeler(&mut font)?;
	assert_eq!(
		labels.label(Some(&mut font), &loc(&[("GRAD", -1.0)]), true)?,
		["normalized: GRAD=-1.0", "input: GRAD=-250.0"]
	);
	Ok(())
}

#[test]
fn test_unreachable_input_shows_only_actual_coordinates() -> TestResult {
	// XOPQ's output equals wght's: neither of these isolated peaks is reachable.
	// In particular, omitting XOPQ must constrain it to zero, rather than
	// allowing reverse() to report an apparent exact inverse for wght alone.
	for location in [loc(&[("XOPQ", 1.0)]), loc(&[("wght", 0.5)])] {
		let mut font = load("Avar2Labels")?;
		let labels = labeler(&mut font)?.label(Some(&mut font), &location, true)?;
		assert_eq!(labels.len(), 1, "{labels:?}");
		assert!(labels[0].starts_with("normalized: "));
		assert!(!labels[0].contains("approx"));
		assert!(!labels[0].contains("error"));
	}
	Ok(())
}

#[test]
fn test_labels_cache_complete_targets() -> TestResult {
	// fontoxide cannot count the calls of the solver; the labels are checked.
	let mut font = load("Avar2Labels")?;
	let mut formatter = labeler(&mut font)?;
	let first = formatter.label(Some(&mut font), &loc(&[("wght", 0.5), ("XOPQ", 0.5)]), true)?;
	assert_eq!(
		first,
		formatter.label(
			Some(&mut font),
			&loc(&[("XOPQ", 0.5), ("wght", 0.5), ("GRAD", 0.0)]),
			true
		)?
	);
	assert_eq!(
		first,
		["normalized: XOPQ=0.5 wght=0.5", "input: wght=650.0"]
	);
	let unreachable = formatter.label(Some(&mut font), &loc(&[("XOPQ", 1.0)]), true)?;
	assert_eq!(unreachable.len(), 1);
	assert_eq!(
		unreachable,
		formatter.label(Some(&mut font), &loc(&[("XOPQ", 1.0), ("wght", 0.0)]), true)?
	);
	Ok(())
}

// `test_labeler_prepares_mappers_once`: n/a, the construction of the mappers
// cannot be observed.

#[test]
fn test_normalized_only_labels_do_not_build_solver() -> TestResult {
	let mut font = load("Avar2Labels")?;
	let mut formatter = labeler(&mut font)?;
	// Without the font, no solver can be built.
	assert_eq!(
		formatter.label(None, &loc(&[("GRAD", -1.0)]), false)?,
		["normalized: GRAD=-1.0"]
	);
	assert!(!formatter.reverse_unavailable);
	Ok(())
}

// `test_successful_check_does_not_resolve_lazy_names`: n/a, fontoxide's master
// names are not lazy.

#[test]
fn test_quiet_cli_does_not_build_solver() -> TestResult {
	// The solver cannot be replaced; this checks that `--quiet` runs.
	run(&["--quiet", AMSTELVAR], &mut Vec::new())?;
	Ok(())
}

#[test]
fn test_name_filter_matches_complete_labels() -> TestResult {
	let mut font = Font::read(std::fs::read(AMSTELVAR)?, Default::default())?;
	let name = labeler(&mut font)?
		.label(Some(&mut font), &Vec::new(), true)?
		.join(" | ");
	assert!(name.contains("input:"), "{name}");
	// fontoxide cannot replace `test_gen`: the master tree shows the names
	// that were kept.
	let mut out = Vec::new();
	run(&["--show-graph", "--name", &name, AMSTELVAR], &mut out)?;
	assert_eq!(
		String::from_utf8(out)?,
		format!("[0] {name} (normalized: default)\n")
	);
	Ok(())
}

#[test]
fn test_pretty_input_is_verified() -> TestResult {
	let mut font = load("Avar2Pretty")?;
	let labels = labeler(&mut font)?.label(Some(&mut font), &loc(&[("wght", 0.6)]), true)?;
	assert_eq!(labels.len(), 2);
	let inputs: Vec<(String, f64)> = labels[1]["input: ".len()..]
		.split(' ')
		.map(|item| -> TestResult<(String, f64)> {
			let (tag, value) = item.split_once('=').ok_or("no =")?;
			Ok((tag.to_owned(), value.parse()?))
		})
		.collect::<TestResult<_>>()?;
	let actual = ForwardMapper::new(&mut font)?.map(&inputs, false, true, false)?;
	let wght = |l: &[(String, f64)]| l.iter().find(|(t, _)| t == "wght").map(|(_, v)| *v);
	assert!((wght(&actual).ok_or("no wght")? - 0.6).abs() <= 1.0 / 16384.0);
	// Shortening this solution to 400.33 would move the output by ~0.008.
	assert_ne!(wght(&inputs), Some(400.33));
	// The label of fontTools.
	assert_eq!(labels[1], "input: wght=400.32551200325514");
	Ok(())
}

// `test_no_scipy_keeps_internal_locations`: n/a, the reverse mapping is always
// available.

#[test]
fn test_midpoint_half_f2dot14_unit_is_preserved() -> TestResult {
	let mut formatter = LocationLabeler::new(
		vec![("wght".into(), vec![(-1.0, -1.0), (0.0, 0.0), (1.0, 1.0)])],
		BTreeSet::new(),
	);
	let text = formatter.label(None, &loc(&[("wght", 1.0 / 32768.0)]), true)?[0].clone();
	let displayed: f64 = text.split('=').nth(1).ok_or("no =")?.parse()?;
	assert_eq!(float_to_fixed(displayed, 15), 1);
	Ok(())
}

#[test]
fn test_simple_mapping_and_discrete_zero() -> TestResult {
	let mut formatter = LocationLabeler::new(
		vec![(
			"Weight".into(),
			vec![(-1.0, 100.0), (0.0, 400.0), (1.0, 900.0)],
		)],
		BTreeSet::from(["Style".to_owned()]),
	);
	assert_eq!(
		formatter.label(None, &loc(&[("Weight", 0.5), ("Style", 0.0)]), true)?,
		[
			"normalized: Style=0.0 Weight=0.5",
			"design: Style=0.0 Weight=650.0"
		]
	);
	Ok(())
}

#[test]
fn test_zero_location_is_explicit() -> TestResult {
	let mut formatter = LocationLabeler::new(
		vec![(
			"wght".into(),
			vec![(-1.0, 100.0), (0.0, 400.0), (1.0, 900.0)],
		)],
		BTreeSet::new(),
	);
	assert_eq!(
		formatter.label(None, &loc(&[("wght", 0.0)]), true)?,
		["normalized: all zero", "design: default"]
	);
	Ok(())
}

// `test_midway_panel_uses_checked_outline`: n/a, the plots (cairo) are not
// ported.
