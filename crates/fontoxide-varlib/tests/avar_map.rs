//! `Tests/varLib/avar_map_test.py`.

mod avar_common;

use avar_common::*;
use fontoxide_misc::fixed_tools::{fixed_to_float, float_to_fixed};
use fontoxide_misc::round_tools::ot_round;
use fontoxide_ttlib::ot::var_store::{build_var_data, build_var_region_list, build_var_store};
use fontoxide_ttlib::ot::varmap::DeltaSetIndexMap;
use fontoxide_ttlib::tables::fvar::Axis;
use fontoxide_ttlib::tables::{Avar, Fvar};
use fontoxide_ttlib::var::{Location, VarStoreInstancer};
use fontoxide_ttlib::{Font, ReadOptions};
use fontoxide_varlib::avar::cli::map_run;
use fontoxide_varlib::avar::{ForwardMapper, denormalize, map};
use fontoxide_varlib::models::{DictLocation, normalize_value, piecewise_linear_map};

const NO_VARIATION_INDEX: u64 = 0xFFFF_FFFF;

/// The `font` fixture: `None` (no avar), 1 or 2.
fn font(version: Option<u16>) -> TestResult<Font> {
	let mut font = Font::new();
	let mut fvar = Fvar::default();
	for (t, (lo, default, hi)) in [
		("wght", (100.0, 400.0, 900.0)),
		("wdth", (50.0, 100.0, 125.0)),
	] {
		let mut axis = Axis::new(tag(t));
		axis.min_value = lo;
		axis.default_value = default;
		axis.max_value = hi;
		axis.axis_name_id = 256;
		fvar.axes.push(axis);
	}
	font.insert(Box::new(fvar));
	if let Some(version) = version {
		let mut avar = Avar {
			major_version: version,
			..Default::default()
		};
		avar.segments.insert(
			tag("wght"),
			vec![(-1.0, -1.0), (0.0, 0.0), (0.5, 0.75), (1.0, 1.0)],
		);
		avar.segments
			.insert(tag("wdth"), vec![(-1.0, -1.0), (0.0, 0.0), (1.0, 1.0)]);
		if version == 2 {
			let tags = vec!["wght".to_owned(), "wdth".to_owned()];
			avar.table.var_store = Some(Box::new(var_store(
				&tags,
				&[&[("wght", (0.0, 1.0, 1.0))]],
				&[("wght", &[0.0]), ("wdth", &[0.25])],
			)?));
		}
		font.insert(Box::new(avar));
	}
	Ok(font)
}

const VERSIONS: [Option<u16>; 3] = [None, Some(1), Some(2)];

#[test]
fn test_empty_location_uses_defaults() -> TestResult {
	for version in VERSIONS {
		let mut font = font(version)?;
		for input_normalized in [false, true] {
			for output_normalized in [false, true] {
				for drop_zeroes in [false, true] {
					let expected = if drop_zeroes {
						vec![]
					} else if output_normalized {
						loc(&[("wght", 0.0), ("wdth", 0.0)])
					} else {
						loc(&[("wght", 400.0), ("wdth", 100.0)])
					};
					let result = map(
						&mut font,
						&[],
						input_normalized,
						output_normalized,
						drop_zeroes,
					)?;
					assert_eq!(result, Some(expected));
				}
			}
		}
	}
	Ok(())
}

#[test]
fn test_sparse_location_uses_defaults() -> TestResult {
	for version in VERSIONS {
		let mut font = font(version)?;
		for input_normalized in [false, true] {
			for drop_zeroes in [false, true] {
				let mut expected = loc(&[
					("wght", if version.is_some() { 0.75 } else { 0.5 }),
					("wdth", if version == Some(2) { 0.1875 } else { 0.0 }),
				]);
				if drop_zeroes {
					expected.retain(|e| e.1 != 0.0);
				}
				let location = loc(&[("wght", if input_normalized { 0.5 } else { 650.0 })]);
				assert_eq!(
					map(&mut font, &location, input_normalized, true, drop_zeroes)?,
					Some(expected)
				);
			}
		}
	}
	Ok(())
}

#[test]
fn test_explicit_defaults_are_omitted() -> TestResult {
	for version in VERSIONS {
		let mut font = font(version)?;
		for input_normalized in [false, true] {
			let location = if input_normalized {
				loc(&[("wght", 0.0), ("wdth", 0.0)])
			} else {
				loc(&[("wght", 400.0), ("wdth", 100.0)])
			};
			assert_eq!(
				map(&mut font, &location, input_normalized, false, true)?,
				Some(vec![])
			);
		}
	}
	Ok(())
}

#[test]
fn test_cli_accepts_empty_location() -> TestResult {
	for (index, version) in VERSIONS.into_iter().enumerate() {
		let dir = temp_dir(&format!("map-cli-{index}"))?;
		let path = save(&mut font(version)?, &dir)?;
		for input_normalized in [false, true] {
			for (flags, expected) in [
				(vec![], vec![]),
				(vec!["-f"], loc(&[("wght", 400.0), ("wdth", 100.0)])),
				(vec!["-f", "-o"], loc(&[("wght", 0.0), ("wdth", 0.0)])),
			] {
				let mut args = flags.clone();
				if input_normalized {
					args.push("-i");
				}
				args.push(&path);
				let (code, out, err) = run(map_run, &args)?;
				assert_eq!(code, 0);
				assert_eq!(parse_lines(&out), expected);
				assert_eq!(err, "");
			}
		}
		std::fs::remove_dir_all(dir)?;
	}
	Ok(())
}

#[test]
fn test_default_location_applies_avar2_bias() -> TestResult {
	let mut font = Font::new();
	let mut fvar = Fvar::default();
	let mut axis = Axis::new(tag("wght"));
	axis.min_value = 100.0;
	axis.default_value = 400.0;
	axis.max_value = 900.0;
	fvar.axes.push(axis);
	font.insert(Box::new(fvar));
	let mut avar = Avar {
		major_version: 2,
		..Default::default()
	};
	avar.segments
		.insert(tag("wght"), vec![(-1.0, -1.0), (0.0, 0.0), (1.0, 1.0)]);
	avar.table.var_store = Some(Box::new(var_store(
		&["wght".to_owned()],
		&[&[]],
		&[("wght", &[0.25])],
	)?));
	font.insert(Box::new(avar));
	// A constant avar2 bias can move the default. Empty input must still go
	// through avar instead of returning early or unconditionally dropping axes.
	for normalized in [false, true] {
		assert_eq!(
			map(&mut font, &[], normalized, true, true)?,
			Some(loc(&[("wght", 0.25)]))
		);
	}
	Ok(())
}

/// `reference_map`: `normalizeValue`, then `avar.renormalizeLocation(...,
/// dropZeroes=False)`, then the units and the filter.
fn reference_map(
	font: &mut Font,
	location: &[(String, f64)],
	input_normalized: bool,
	output_normalized: bool,
	drop_zeroes: bool,
) -> TestResult<DictLocation> {
	let axes: Vec<(String, (f64, f64, f64))> = font
		.require::<Fvar>()?
		.axes
		.iter()
		.map(|a| {
			(
				a.tag().to_string(),
				(a.min_value, a.default_value, a.max_value),
			)
		})
		.collect();
	let tags: Vec<String> = axes.iter().map(|a| a.0.clone()).collect();
	let mut normalized: DictLocation = Vec::new();
	for (t, triple) in &axes {
		let v = if input_normalized {
			get(location, t).unwrap_or(0.0)
		} else {
			normalize_value(get(location, t).unwrap_or(triple.1), *triple, false)?
		};
		normalized.push((t.clone(), v));
	}
	if font.contains(tag("avar")) {
		let avar = font.require::<Avar>()?.clone();
		for (t, v) in &mut normalized {
			if let Some(mapping) = avar.segments.get(&tag(t)) {
				*v = piecewise_linear_map(*v, mapping);
			}
		}
		if avar.major_version == 2 {
			let store = avar.table.var_store.as_deref();
			let instancer = VarStoreInstancer::new(
				store,
				&tags,
				normalized.iter().cloned().collect::<Location>(),
			);
			let mut out = Vec::new();
			for (index, (t, v)) in normalized.iter().enumerate() {
				let mut v = float_to_fixed(*v, 14);
				let var_idx = match avar.table.var_idx_map.as_deref() {
					Some(map) => map
						.mapping
						.get(index)
						.copied()
						.unwrap_or(NO_VARIATION_INDEX),
					None => index as u64,
				};
				if store.is_some() {
					v += ot_round(instancer.get(var_idx)?);
					v = v.clamp(-16384, 16384);
				}
				out.push((t.clone(), fixed_to_float(v, 14)));
			}
			normalized = out;
		}
	}
	Ok(normalized
		.into_iter()
		.filter(|e| !drop_zeroes || e.1 != 0.0)
		.map(|(t, v)| {
			let triple = axes
				.iter()
				.find(|a| a.0 == t)
				.map(|a| a.1)
				.unwrap_or_default();
			let v = if output_normalized {
				v
			} else {
				denormalize(v, triple)
			};
			(t, v)
		})
		.collect())
}

#[test]
fn test_prepared_mapper_matches_table_across_locations() -> TestResult {
	for version in VERSIONS {
		let mut font = font(version)?;
		let mapper = ForwardMapper::new(&mut font)?;
		for input_normalized in [false, true] {
			for output_normalized in [false, true] {
				for drop_zeroes in [false, true] {
					let locations = if input_normalized {
						vec![
							loc(&[("wght", 1.0), ("wdth", 1.0)]),
							loc(&[("wght", -1.0)]),
							loc(&[("wght", 0.5)]),
							vec![],
							loc(&[("wdth", -0.25)]),
						]
					} else {
						vec![
							loc(&[("wght", 900.0), ("wdth", 125.0)]),
							loc(&[("wght", 100.0)]),
							loc(&[("wght", 650.0)]),
							vec![],
							loc(&[("wdth", 87.5)]),
						]
					};
					for location in locations {
						assert_eq!(
							mapper.map(
								&location,
								input_normalized,
								output_normalized,
								drop_zeroes
							)?,
							reference_map(
								&mut font,
								&location,
								input_normalized,
								output_normalized,
								drop_zeroes
							)?
						);
					}
				}
			}
		}
	}
	Ok(())
}

#[test]
fn test_prepared_mapper_avar2_indices() -> TestResult {
	let index_maps: [Option<Vec<u64>>; 4] = [
		None,
		Some(vec![0, 0]),
		Some(vec![0xFFFF_FFFF, 0x1234_5678]),
		Some(vec![0]),
	];
	for indices in index_maps {
		let mut font = Font::new();
		let mut fvar = Fvar::default();
		for t in ["wght", "wdth"] {
			let mut axis = Axis::new(tag(t));
			axis.min_value = 100.0;
			axis.default_value = 400.0;
			axis.max_value = 900.0;
			fvar.axes.push(axis);
		}
		font.insert(Box::new(fvar));
		let tags = vec!["wght".to_owned(), "wdth".to_owned()];
		let mut avar = Avar {
			major_version: 2,
			..Default::default()
		};
		for t in &tags {
			avar.segments
				.insert(tag(t), vec![(-1.0, -1.0), (0.0, 0.0), (1.0, 1.0)]);
		}
		avar.table.var_idx_map = indices.map(|mapping| {
			Box::new(DeltaSetIndexMap {
				format: None,
				mapping,
			})
		});
		let region = [(String::from("wght"), (0.0, 1.0, 1.0))]
			.into_iter()
			.collect();
		avar.table.var_store = Some(Box::new(build_var_store(
			build_var_region_list(&[region], &tags)?,
			vec![build_var_data(vec![0], vec![vec![1], vec![32768]], false)],
		)));
		font.insert(Box::new(avar));
		let mapper = ForwardMapper::new(&mut font)?;
		for location in [
			loc(&[("wght", 0.5)]),
			loc(&[("wght", 1.0)]),
			vec![],
			loc(&[("wdth", -1.0)]),
		] {
			assert_eq!(
				mapper.map(&location, true, true, false)?,
				reference_map(&mut font, &location, true, true, false)?
			);
		}
		// A NULL store still quantizes the identity term but does not clamp it.
		font.require::<Avar>()?.table.var_store = None;
		let mapper = ForwardMapper::new(&mut font)?;
		for location in [loc(&[("wght", 0.5 / 16384.0)]), loc(&[("wght", 2.5)])] {
			assert_eq!(
				mapper.map(&location, true, true, false)?,
				reference_map(&mut font, &location, true, true, false)?
			);
		}
	}
	Ok(())
}

#[test]
fn test_prepared_mapper_requires_fvar() -> TestResult {
	let err = ForwardMapper::new(&mut Font::new()).expect_err("an error");
	assert!(err.to_string().contains("fvar"), "{err}");
	assert_eq!(map(&mut Font::new(), &[], false, false, false)?, None);
	Ok(())
}

#[test]
fn test_prepared_mapper_rejects_unknown_axes() -> TestResult {
	for version in VERSIONS {
		let mut font = font(version)?;
		let err = ForwardMapper::new(&mut font)?
			.map(&loc(&[("XXXX", 0.0)]), false, false, false)
			.expect_err("an error");
		assert!(err.to_string().contains("Unknown axis"), "{err}");
	}
	Ok(())
}

/// The Amstelvar subset through the mapper and the reference, at half-tick
/// positions and both sides of support boundaries (the locations of
/// `test_packed_scorer_rounding_and_row_order`).
#[test]
fn test_prepared_mapper_amstelvar() -> TestResult {
	let path = tests_path("ttLib/tables/data/Amstelvar-avar2.subset.ttf");
	let mut font = Font::read(std::fs::read(path)?, ReadOptions::default())?;
	let mapper = ForwardMapper::new(&mut font)?;
	for i in 0..33 {
		let location: DictLocation = mapper
			.axes
			.iter()
			.map(|a| {
				(
					a.tag.clone(),
					denormalize((i as f64 - 16.5) / 32.0, a.triple),
				)
			})
			.collect();
		assert_eq!(
			mapper.map(&location, false, true, false)?,
			reference_map(&mut font, &location, false, true, false)?
		);
	}
	Ok(())
}

fn tests_path(relative: &str) -> String {
	std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
		.join("../../upstream/fonttools/Tests")
		.join(relative)
		.to_string_lossy()
		.into_owned()
}
