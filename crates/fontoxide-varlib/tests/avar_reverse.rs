//! `Tests/varLib/avar_reverse_test.py`.
//!
//! The tests that replace SciPy's `least_squares` or the solver's methods with
//! mocks check, instead, the counters of [`ReverseMapper::stats`].

#![allow(clippy::type_complexity)]

mod avar_common;

use avar_common::*;
use fontoxide_ttlib::Font;
use fontoxide_ttlib::ot::varmap::DeltaSetIndexMap;
use fontoxide_ttlib::tables::{Avar, Fvar};
use fontoxide_varlib::avar::cli::{map_run, reverse_run, roundtrip_run};
use fontoxide_varlib::avar::forward::ForwardMapper;
use fontoxide_varlib::avar::reverse::{AvarMapping, ReverseMapper, ReverseOptions, reverse};
use fontoxide_varlib::avar::roundtrip::roundtrip;
use fontoxide_varlib::avar::{MapOptions, Mapped, map, map_with};
use fontoxide_varlib::models::DictLocation;

const UNIT: f64 = 1.0 / 16384.0;

const ABC: &[&str] = &["aaaa", "bbbb", "cccc"];

fn normalized() -> ReverseOptions {
	ReverseOptions {
		input_normalized: true,
		..Default::default()
	}
}

fn reverse_n(font: &mut Font, target: &[(String, f64)]) -> TestResult<(DictLocation, f64)> {
	Ok(reverse(font, target, &[], None, &normalized())?.ok_or("fvar")?)
}

fn pins(items: &[(&str, Option<f64>)]) -> Vec<(String, Option<f64>)> {
	items.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect()
}

fn strings(items: &[&str]) -> Vec<String> {
	items.iter().map(|s| (*s).to_owned()).collect()
}

fn mapping(font: &mut Font) -> TestResult<AvarMapping> {
	Ok(AvarMapping::new(&ForwardMapper::new(font)?)?)
}

#[test]
fn test_constant_output_error_floor_needs_no_iterations() -> TestResult {
	for pinned in [vec![], pins(&[("bbbb", Some(650.0))])] {
		let mut font = make_font(ABC, &["cccc"], &[]);
		add_avar2(
			&mut font,
			&[&[("aaaa", (0.0, 1.0, 1.0))]],
			&[("bbbb", &[0.5])],
		)?;
		let mut solver = ReverseMapper::new(&mut font, &pinned, None, 128)?;
		let pinned_values: DictLocation = pinned
			.iter()
			.map(|(k, v)| (k.clone(), v.unwrap_or(0.0)))
			.collect();
		let mut target = forward(&mut font, &pinned_values)?;
		for entry in &mut target {
			if entry.0 == "cccc" {
				entry.1 = 1.0;
			}
		}
		let (result, error) = solver.reverse(&target, &normalized())?;
		// The default inputs already attain the proven error floor.
		assert_eq!(solver.stats().least_squares, 0);
		let bbbb = pinned.first().and_then(|p| p.1).unwrap_or(400.0);
		assert_eq!(
			result,
			loc(&[("aaaa", 400.0), ("bbbb", bbbb), ("cccc", 400.0)])
		);
		assert_eq!(error, 1.0);
	}
	Ok(())
}

#[test]
fn test_default_attains_quantization_floor() -> TestResult {
	for target in [1.0 / 65536.0, 1.0 / 32768.0, -1.0 / 32768.0] {
		for store in [true, false] {
			let mut font = make_font(ABC, &["cccc"], &[]);
			add_avar2(
				&mut font,
				&[&[("aaaa", (0.0, 1.0, 1.0))]],
				&[("cccc", &[1.0])],
			)?;
			if !store {
				avar(&mut font)?.table.var_store = None;
			}
			let mut solver = ReverseMapper::new(&mut font, &[], None, 128)?;
			let (result, error) = solver.reverse(
				&loc(&[("aaaa", target)]),
				&ReverseOptions {
					input_normalized: true,
					tolerance: 0.0,
					drop_zeroes: true,
					..Default::default()
				},
			)?;
			// Default inputs already attain the quantization error floor.
			assert_eq!(solver.stats().scores, 0);
			assert_eq!(solver.stats().least_squares, 0);
			assert_eq!(result, vec![]);
			assert_eq!(error, target.abs());
		}
	}
	Ok(())
}

#[test]
fn test_changing_hidden_output_is_not_constant() -> TestResult {
	let mut font = make_font(ABC, &["cccc"], &[]);
	add_avar2(
		&mut font,
		&[&[("aaaa", (0.0, 1.0, 1.0))]],
		&[("cccc", &[1.0])],
	)?;
	let target = forward(&mut font, &loc(&[("aaaa", 650.0)]))?;
	let (result, error) = reverse_n(&mut font, &target)?;
	assert!(error <= UNIT);
	assert_target(&mut font, &result, &target, UNIT)
}

#[test]
fn test_mapping_reduced_jacobian() -> TestResult {
	let mut font = make_font(ABC, &[], &[]);
	add_avar2(
		&mut font,
		&[&[("aaaa", (0.0, 1.0, 1.0)), ("bbbb", (0.0, 1.0, 1.0))]],
		&[("cccc", &[1.0])],
	)?;
	let mapping = mapping(&mut font)?;
	for columns in [vec![], vec![0], vec![2, 0], vec![0, 1, 2]] {
		for x in [[0.2, 0.7, 0.1], [0.0, 0.7, 0.1]] {
			let (values, full) = mapping.call(&x, None);
			let (actual_values, reduced) = mapping.call(&x, Some(&columns));
			assert_eq!(actual_values, values);
			for r in 0..3 {
				for (c, &column) in columns.iter().enumerate() {
					assert_eq!(reduced.get(r, c), full.get(r, column));
				}
			}
		}
	}
	Ok(())
}

#[test]
fn test_separable_inverse_needs_no_iterations() -> TestResult {
	for version in [None, Some(1), Some(2)] {
		let mut font = make_font(ABC, &[], &[]);
		match version {
			Some(2) => add_avar2(&mut font, &[&[]], &[("bbbb", &[0.125])])?,
			Some(1) => {
				let mut avar = Avar::default();
				avar.segments.insert(
					tag("aaaa"),
					vec![(-1.0, -1.0), (0.0, 0.0), (0.5, 0.75), (1.0, 1.0)],
				);
				font.insert(Box::new(avar));
			}
			_ => {}
		}
		let mut solver = ReverseMapper::new(&mut font, &[], None, 128)?;
		let target = forward(&mut font, &loc(&[("aaaa", 650.0), ("bbbb", 525.0)]))?;
		let (result, error) = solver.reverse(&target, &normalized())?;
		assert_eq!(
			solver.stats().least_squares,
			0,
			"separable inverse used the optimizer"
		);
		assert!(error <= UNIT);
		assert_target(&mut font, &result, &target, UNIT)?;
	}
	Ok(())
}

#[test]
fn test_one_dimensional_inverse_minimizes_all_outputs() -> TestResult {
	for saturating in [false, true] {
		for zero_default in [false, true] {
			let mut font = make_font(&["aaaa", "bbbb"], &["bbbb"], &[]);
			if zero_default {
				let axis = &mut font.require::<Fvar>()?.axes[0];
				axis.min_value = -16384.0;
				axis.default_value = 0.0;
				axis.max_value = 16384.0;
			}
			let (default, max) = {
				let axis = &font.require::<Fvar>()?.axes[0];
				(axis.default_value, axis.max_value)
			};
			add_avar2(
				&mut font,
				&[&[("aaaa", (0.0, 1.0, 1.0))]],
				&[("bbbb", &[if saturating { 2.0 } else { 1.0 }])],
			)?;
			let mut solver = ReverseMapper::new(&mut font, &[], None, 128)?;
			let target = if saturating {
				loc(&[("aaaa", 0.8), ("bbbb", 0.8)])
			} else {
				loc(&[("aaaa", 0.2), ("bbbb", 0.6)])
			};
			let (result, error) = solver.reverse(&target, &normalized())?;
			assert_eq!(
				solver.stats().least_squares,
				0,
				"one-dimensional inverse used the optimizer"
			);
			let expected = if saturating { 0.8 } else { 0.4 };
			let extent = max - default;
			let aaaa = get(&result, "aaaa").ok_or("aaaa")?;
			assert!((aaaa - (default + extent * expected)).abs() <= 0.05f64.max(extent / 16384.0));
			let expected_error = if saturating { 0.2 } else { 0.08f64.sqrt() };
			assert!((error - expected_error).abs() <= UNIT);
		}
	}
	Ok(())
}

#[test]
fn test_reusable_solver_matches_one_shot() -> TestResult {
	let constraints: [(Vec<(String, Option<f64>)>, Option<Vec<String>>); 3] = [
		(vec![], None),
		(pins(&[("bbbb", Some(650.0))]), None),
		(vec![], Some(strings(&["aaaa", "cccc"]))),
	];
	for input_normalized in [false, true] {
		for output_normalized in [false, true] {
			for drop_zeroes in [false, true] {
				for (pinned, vary) in &constraints {
					let mut font = make_font(ABC, &["cccc"], &[]);
					add_avar2(
						&mut font,
						&[&[("aaaa", (0.0, 1.0, 1.0))], &[("bbbb", (-1.0, -1.0, 0.0))]],
						&[
							("aaaa", &[0.25, 0.0]),
							("bbbb", &[0.5, 0.0]),
							("cccc", &[0.5, -0.25]),
						],
					)?;
					let mut mapper = ReverseMapper::new(&mut font, pinned, vary.as_deref(), 0)?;
					let options = ReverseOptions {
						input_normalized,
						output_normalized,
						drop_zeroes,
						..Default::default()
					};
					let sources = [loc(&[("aaaa", 600.0)]), loc(&[("bbbb", 250.0)]), vec![]];
					let mut targets = Vec::new();
					for source in &sources {
						targets.push(
							map(&mut font, source, false, input_normalized, false)?
								.ok_or("fvar")?,
						);
					}
					let mut expected = Vec::new();
					for target in &targets {
						expected.push(
							reverse(&mut font, target, pinned, vary.as_deref(), &options)?
								.ok_or("fvar")?,
						);
					}
					// Revisit targets in a different order without memoization.
					for i in [0, 1, 2, 1, 0] {
						assert_eq!(mapper.reverse(&targets[i], &options)?, expected[i]);
					}
				}
			}
		}
	}
	Ok(())
}

#[test]
fn test_solver_cache_reuses_units_and_returns_fresh_results() -> TestResult {
	let mut mapper = ReverseMapper::new(&mut make_font(ABC, &[], &[]), &[], None, 128)?;
	let (result, error) = mapper.reverse(&loc(&[("aaaa", 600.0)]), &Default::default())?;
	assert!(approx(
		&result,
		&loc(&[("aaaa", 600.0), ("bbbb", 400.0), ("cccc", 400.0)]),
		1e-6
	));
	let (result, cached_error) = mapper.reverse(
		&loc(&[("aaaa", 0.4)]),
		&ReverseOptions {
			input_normalized: true,
			output_normalized: true,
			drop_zeroes: true,
			..Default::default()
		},
	)?;
	assert!(approx(&result, &loc(&[("aaaa", 0.4)]), 1e-6));
	assert_eq!(cached_error, error);
	assert_eq!(mapper.stats().solves, 1);
	mapper.clear_cache();
	mapper.reverse(&loc(&[("aaaa", 600.0)]), &Default::default())?;
	assert_eq!(mapper.stats().solves, 2);
	Ok(())
}

#[test]
fn test_solver_cache_distinguishes_omitted_fixed_outputs() -> TestResult {
	let mut font = make_font(&["aaaa", "bbbb"], &["bbbb"], &[]);
	add_avar2(
		&mut font,
		&[&[("aaaa", (0.0, 1.0, 1.0))]],
		&[("bbbb", &[1.0])],
	)?;
	let mut mapper = ReverseMapper::new(&mut font, &[], None, 128)?;
	let (unconstrained, error) = mapper.reverse(&loc(&[("aaaa", 0.5)]), &normalized())?;
	let (constrained, constrained_error) =
		mapper.reverse(&loc(&[("aaaa", 0.5), ("bbbb", 0.0)]), &normalized())?;
	assert!((get(&unconstrained, "aaaa").ok_or("aaaa")? - 650.0).abs() <= 650e-6);
	assert!(error <= UNIT);
	assert!((get(&constrained, "aaaa").ok_or("aaaa")? - 525.0).abs() <= 0.1);
	assert!((constrained_error - 0.5 / 2f64.sqrt()).abs() <= UNIT);
	assert_eq!(mapper.stats().solves, 2);
	Ok(())
}

#[test]
fn test_solver_cache_distinguishes_tolerance() -> TestResult {
	let mut mapper = ReverseMapper::new(&mut make_font(ABC, &[], &[]), &[], None, 128)?;
	for tolerance in [0.0, UNIT, 0.0] {
		mapper.reverse(
			&loc(&[("aaaa", 600.0)]),
			&ReverseOptions {
				tolerance,
				..Default::default()
			},
		)?;
	}
	assert_eq!(mapper.stats().solves, 2);
	Ok(())
}

#[test]
fn test_solver_cache_eviction() -> TestResult {
	for (cache_size, expected_calls) in [(0, 6), (2, 4)] {
		let mut mapper = ReverseMapper::new(&mut make_font(ABC, &[], &[]), &[], None, cache_size)?;
		// Touch 600 before adding 800: 700 must be evicted first.
		for value in [600.0, 700.0, 600.0, 800.0, 600.0, 700.0] {
			mapper.reverse(&loc(&[("aaaa", value)]), &Default::default())?;
		}
		assert_eq!(mapper.stats().solves, expected_calls);
	}
	Ok(())
}

#[test]
fn test_solver_copies_constraints() -> TestResult {
	let mut pinned = pins(&[("bbbb", Some(650.0))]);
	let mut vary = strings(&["aaaa", "cccc"]);
	let mut mapper = ReverseMapper::new(&mut make_font(ABC, &[], &[]), &pinned, Some(&vary), 128)?;
	pinned[0].1 = Some(800.0);
	vary.clear();
	let (result, error) = mapper.reverse(&loc(&[("aaaa", 600.0)]), &Default::default())?;
	assert!(approx(
		&result,
		&loc(&[("aaaa", 600.0), ("bbbb", 650.0), ("cccc", 400.0)]),
		1e-6
	));
	assert!(error <= UNIT);
	Ok(())
}

#[test]
fn test_solver_requires_fvar() {
	let err = ReverseMapper::new(&mut Font::new(), &[], None, 128).expect_err("an error");
	assert!(err.to_string().contains("fvar"), "{err}");
}

#[test]
fn test_empty_solver_does_not_require_scipy() -> TestResult {
	let mut mapper = ReverseMapper::new(&mut make_font(&[], &[], &[]), &[], None, 128)?;
	assert_eq!(mapper.reverse(&[], &Default::default())?, (vec![], 0.0));
	mapper.clear_cache();
	Ok(())
}

#[test]
fn test_identity_units_and_omitted_targets() -> TestResult {
	let mut font = make_font(ABC, &[], &[]);
	let (result, _) = reverse(
		&mut font,
		&loc(&[("aaaa", 0.4)]),
		&[],
		None,
		&ReverseOptions {
			input_normalized: true,
			drop_zeroes: true,
			..Default::default()
		},
	)?
	.ok_or("fvar")?;
	assert!(approx(&result, &loc(&[("aaaa", 600.0)]), 1e-6));
	let (normalized, _) = reverse(
		&mut font,
		&loc(&[("aaaa", 600.0)]),
		&[],
		None,
		&ReverseOptions {
			output_normalized: true,
			..Default::default()
		},
	)?
	.ok_or("fvar")?;
	assert!(approx(
		&normalized,
		&loc(&[("aaaa", 0.4), ("bbbb", 0.0), ("cccc", 0.0)]),
		1e-6
	));
	let mapped = map_with(
		&mut font,
		&loc(&[("aaaa", 0.4)]),
		&MapOptions {
			reverse: true,
			input_normalized: true,
			..Default::default()
		},
	)?;
	let Some(Mapped::Reverse(mapped, _)) = mapped else {
		return Err("not a reverse mapping".into());
	};
	assert!(approx(
		&mapped,
		&loc(&[("aaaa", 600.0), ("bbbb", 400.0), ("cccc", 400.0)]),
		1e-6
	));
	Ok(())
}

#[test]
fn test_avar1() -> TestResult {
	let cases: [(&[(f64, f64)], f64, f64); 2] = [
		(
			&[(-1.0, -1.0), (0.0, 0.0), (0.5, 0.25), (1.0, 1.0)],
			0.25,
			650.0,
		),
		// A plateau has infinitely many preimages. Prefer its nearest end.
		(
			&[
				(-1.0, -1.0),
				(0.0, 0.0),
				(0.25, 0.5),
				(0.75, 0.5),
				(1.0, 1.0),
			],
			0.5,
			525.0,
		),
	];
	for (segment, target, expected) in cases {
		let mut font = make_font(&["aaaa"], &[], &[]);
		let mut avar = Avar::default();
		avar.segments.insert(tag("aaaa"), segment.to_vec());
		font.insert(Box::new(avar));
		let target = loc(&[("aaaa", target)]);
		let (result, _) = reverse_n(&mut font, &target)?;
		assert_target(&mut font, &result, &target, UNIT)?;
		assert!((get(&result, "aaaa").ok_or("aaaa")? - expected).abs() <= 0.05);
	}
	Ok(())
}

#[test]
fn test_hidden_inputs_stay_default_but_outputs_can_change() -> TestResult {
	let mut font = make_font(&["aaaa", "bbbb"], &["bbbb"], &[]);
	add_avar2(
		&mut font,
		&[&[("aaaa", (0.0, 1.0, 1.0))]],
		&[("bbbb", &[1.0])],
	)?;
	let target = loc(&[("aaaa", 0.5), ("bbbb", 0.5)]);
	let (result, _) = reverse_n(&mut font, &target)?;
	assert_eq!(get(&result, "bbbb"), Some(400.0));
	assert_target(&mut font, &result, &target, UNIT)
}

#[test]
fn test_pins_use_pre_fvar_units_with_normalized_flags() -> TestResult {
	let mut font = make_font(&["aaaa", "bbbb"], &[], &[]);
	let (result, _) = reverse(
		&mut font,
		&loc(&[("aaaa", 0.25), ("bbbb", 0.5)]),
		&pins(&[("aaaa", Some(525.0))]),
		None,
		&ReverseOptions {
			input_normalized: true,
			output_normalized: true,
			..Default::default()
		},
	)?
	.ok_or("fvar")?;
	assert!(approx(
		&result,
		&loc(&[("aaaa", 0.25), ("bbbb", 0.5)]),
		1e-6
	));
	let (result, _) = reverse(
		&mut font,
		&[],
		&pins(&[("aaaa", Some(525.0)), ("bbbb", Some(400.0))]),
		None,
		&normalized(),
	)?
	.ok_or("fvar")?;
	assert_eq!(result, loc(&[("aaaa", 525.0), ("bbbb", 400.0)]));
	Ok(())
}

#[test]
fn test_pin_none_means_default_including_hidden_axes() -> TestResult {
	let mut font = make_font(ABC, &["cccc"], &[]);
	let (result, _) = reverse(
		&mut font,
		&loc(&[("bbbb", 0.5)]),
		&pins(&[("aaaa", None), ("cccc", None)]),
		None,
		&normalized(),
	)?
	.ok_or("fvar")?;
	assert!(approx(
		&result,
		&loc(&[("aaaa", 400.0), ("bbbb", 650.0), ("cccc", 400.0)]),
		1e-6
	));
	Ok(())
}

#[test]
fn test_hidden_output_is_unconstrained() -> TestResult {
	// bbbb is hidden (input fixed) and omitted from the target, so its coupled
	// output does not pull the solution: aaaa reaches its target exactly.
	let mut font = make_font(&["aaaa", "bbbb"], &["bbbb"], &[]);
	add_avar2(
		&mut font,
		&[&[("aaaa", (0.0, 1.0, 1.0))]],
		&[("bbbb", &[1.0])],
	)?;
	let (result, error) = reverse(
		&mut font,
		&loc(&[("aaaa", 1.0)]),
		&[],
		None,
		&ReverseOptions {
			input_normalized: true,
			output_normalized: true,
			..Default::default()
		},
	)?
	.ok_or("fvar")?;
	assert!((get(&result, "aaaa").ok_or("aaaa")? - 1.0).abs() <= UNIT);
	assert!(error.abs() <= UNIT);
	Ok(())
}

#[test]
fn test_pinned_coupled_output_not_scored() -> TestResult {
	let mut font = make_font(&["aaaa", "bbbb"], &[], &[]);
	add_avar2(
		&mut font,
		&[&[("aaaa", (0.0, 1.0, 1.0))]],
		&[("bbbb", &[0.8])],
	)?;
	let (result, error) = reverse(
		&mut font,
		&loc(&[("aaaa", 0.5)]),
		&pins(&[("bbbb", None)]),
		None,
		&ReverseOptions {
			input_normalized: true,
			output_normalized: true,
			..Default::default()
		},
	)?
	.ok_or("fvar")?;
	assert!((get(&result, "aaaa").ok_or("aaaa")? - 0.5).abs() <= UNIT);
	assert!(error.abs() <= UNIT);
	Ok(())
}

#[test]
fn test_unreachable_target_returns_error() -> TestResult {
	let mut font = make_font(&["aaaa"], &[], &[]);
	add_avar2(
		&mut font,
		&[&[("aaaa", (0.0, 1.0, 1.0))]],
		&[("aaaa", &[-0.5])],
	)?;
	let (result, error) = reverse_n(&mut font, &loc(&[("aaaa", 1.0)]))?;
	assert!((get(&result, "aaaa").ok_or("aaaa")? - 900.0).abs() <= 1.0);
	assert!((error - 0.5).abs() <= 0.01);
	Ok(())
}

#[test]
fn test_cross_axis_product_roundtrip() -> TestResult {
	let mut font = make_font(ABC, &["cccc"], &[]);
	add_avar2(
		&mut font,
		&[&[("aaaa", (0.0, 1.0, 1.0)), ("bbbb", (0.0, 1.0, 1.0))]],
		&[("cccc", &[0.5])],
	)?;
	let target = forward(
		&mut font,
		&loc(&[("aaaa", 600.0), ("bbbb", 700.0), ("cccc", 400.0)]),
	)?;
	let (result, _) = reverse_n(&mut font, &target)?;
	assert_eq!(get(&result, "cccc"), Some(400.0));
	assert_target(&mut font, &result, &target, UNIT)
}

#[test]
fn test_multistart_escapes_zero_product_gradient() -> TestResult {
	let mut font = make_font(ABC, &["cccc"], &[]);
	add_avar2(
		&mut font,
		&[&[("aaaa", (0.0, 1.0, 1.0)), ("bbbb", (0.0, 1.0, 1.0))]],
		&[("cccc", &[1.5])],
	)?;
	let (result, _) = reverse_n(&mut font, &loc(&[("cccc", 1.0)]))?;
	// min 2*x^2 + (1.5*x^2 - 1)^2 occurs at x = sqrt(2)/3.
	let expected = 400.0 + 500.0 * 2f64.sqrt() / 3.0;
	assert!((get(&result, "aaaa").ok_or("aaaa")? - expected).abs() <= 0.1);
	assert!((get(&result, "bbbb").ok_or("bbbb")? - expected).abs() <= 0.1);
	let actual = forward(&mut font, &result)?;
	let sum: f64 = actual
		.iter()
		.map(|(t, v)| (v - if t == "cccc" { 1.0 } else { 0.0 }).powi(2))
		.sum();
	assert!(sum < 0.9);
	Ok(())
}

#[test]
fn test_prefers_one_nondefault_axis_over_two() -> TestResult {
	let mut font = make_font(ABC, &["cccc"], &["aaaa", "bbbb"]);
	add_avar2(
		&mut font,
		&[&[("aaaa", (0.0, 1.0, 1.0))], &[("bbbb", (0.0, 1.0, 1.0))]],
		&[
			("aaaa", &[-1.0, 0.0]),
			("bbbb", &[0.0, -1.0]),
			("cccc", &[1.0, 1.0]),
		],
	)?;
	let target = loc(&[("cccc", 0.75)]);
	let (result, _) = reverse_n(&mut font, &target)?;
	assert_eq!(result.iter().filter(|e| e.1 != 400.0).count(), 1);
	assert_target(&mut font, &result, &target, UNIT)?;
	let (pinned, _) = reverse(
		&mut font,
		&target,
		&pins(&[("aaaa", Some(400.0))]),
		None,
		&normalized(),
	)?
	.ok_or("fvar")?;
	assert!(approx(
		&pinned,
		&loc(&[("aaaa", 400.0), ("bbbb", 775.0), ("cccc", 400.0)]),
		0.04
	));
	Ok(())
}

#[test]
fn test_clipping_and_saturation() -> TestResult {
	for target in [0.5, 1.0, -1.0] {
		let mut font = make_font(&["aaaa"], &[], &[]);
		add_avar2(
			&mut font,
			&[&[("aaaa", (-1.0, -1.0, 0.0))], &[("aaaa", (0.0, 1.0, 1.0))]],
			&[("aaaa", &[-1.0, 1.0])],
		)?;
		let target = loc(&[("aaaa", target)]);
		let (result, _) = reverse_n(&mut font, &target)?;
		assert_target(&mut font, &result, &target, UNIT)?;
	}
	Ok(())
}

#[test]
fn test_jacobian_matches_unrounded_finite_differences() -> TestResult {
	let mut font = make_font(ABC, &[], &[]);
	add_avar2(
		&mut font,
		&[
			&[],
			&[("aaaa", (0.0, 0.8, 1.0)), ("bbbb", (0.0, 0.7, 1.0))],
			&[("aaaa", (-1.0, -0.8, 0.0)), ("cccc", (0.0, 1.0, 1.0))],
		],
		&[
			("aaaa", &[0.125, 0.5, 0.0]),
			("bbbb", &[0.0, 0.0, -0.25]),
			("cccc", &[0.0, 0.5, 0.25]),
		],
	)?;
	avar(&mut font)?.segments.insert(
		tag("aaaa"),
		vec![(-1.0, -1.0), (0.0, 0.0), (0.5, 0.7), (1.0, 1.0)],
	);
	let mapping = mapping(&mut font)?;
	for x in [[0.3, 0.4, 0.2], [-0.4, 0.3, 0.7]] {
		let (_, jac) = mapping.call(&x, None);
		for c in 0..3 {
			let mut plus = x;
			let mut minus = x;
			plus[c] += 1e-6;
			minus[c] -= 1e-6;
			let (a, _) = mapping.call(&plus, None);
			let (b, _) = mapping.call(&minus, None);
			for r in 0..3 {
				let numerical = (a[r] - b[r]) / 2e-6;
				assert!((jac.get(r, c) - numerical).abs() <= 1e-8, "{r} {c}");
			}
		}
	}
	Ok(())
}

#[test]
fn test_jacobian_at_shared_tent_boundary() -> TestResult {
	// The individual tents kink at zero, but their sum is linear there.
	let mut font = make_font(&["aaaa"], &[], &[]);
	add_avar2(
		&mut font,
		&[&[("aaaa", (-1.0, -1.0, 0.0))], &[("aaaa", (0.0, 1.0, 1.0))]],
		&[("aaaa", &[-0.25, 0.25])],
	)?;
	let (_, jac) = mapping(&mut font)?.call(&[0.0], None);
	assert!((jac.get(0, 0) - 1.25).abs() <= 1e-12);
	Ok(())
}

#[test]
fn test_reverse_zero_width_support() -> TestResult {
	for peak in [-1.0, -0.5, 0.5, 1.0] {
		let mut font = make_font(ABC, &["cccc"], &[]);
		add_avar2(
			&mut font,
			&[&[("aaaa", (peak, peak, peak)), ("bbbb", (0.0, 1.0, 1.0))]],
			&[("aaaa", &[-2.0 * peak]), ("cccc", &[1.0])],
		)?;
		let source = loc(&[
			(
				"aaaa",
				400.0 + if peak > 0.0 { 500.0 } else { 300.0 } * peak,
			),
			("bbbb", 650.0),
		]);
		let target = forward(&mut font, &source)?;
		let (result, error) = reverse_n(&mut font, &target)?;
		// The inverse exists only on this exact plane.
		let mut expected = source.clone();
		expected.push(("cccc".into(), 400.0));
		assert!(approx(&result, &expected, 0.01), "{peak}: {result:?}");
		assert!(error <= UNIT);
		assert_target(&mut font, &result, &target, UNIT)?;
	}
	Ok(())
}

#[test]
fn test_jump_solver_can_be_reused() -> TestResult {
	let mut font = make_font(ABC, &["cccc"], &[]);
	add_avar2(
		&mut font,
		&[&[("aaaa", (0.5, 0.5, 0.5)), ("bbbb", (0.0, 1.0, 1.0))]],
		&[("aaaa", &[-1.0]), ("cccc", &[1.0])],
	)?;
	let mut mapper = ReverseMapper::new(&mut font, &[], None, 0)?;
	for coordinate in [650.0, 525.0, 775.0, 650.0] {
		let source = loc(&[("aaaa", 650.0), ("bbbb", coordinate)]);
		let target = forward(&mut font, &source)?;
		let (result, error) = mapper.reverse(&target, &normalized())?;
		let mut expected = source.clone();
		expected.push(("cccc".into(), 400.0));
		assert!(approx(&result, &expected, 0.01));
		assert!(error <= UNIT);
		assert_target(&mut font, &result, &target, UNIT)?;
	}
	Ok(())
}

#[test]
fn test_reverse_intersecting_jump_planes() -> TestResult {
	let mut font = make_font(&["aaaa", "bbbb", "cccc", "dddd"], &["dddd"], &[]);
	add_avar2(
		&mut font,
		&[&[
			("aaaa", (0.5, 0.5, 0.5)),
			("bbbb", (-0.5, -0.5, -0.5)),
			("cccc", (0.0, 1.0, 1.0)),
		]],
		&[("aaaa", &[-1.0]), ("bbbb", &[1.0]), ("dddd", &[1.0])],
	)?;
	let target = forward(
		&mut font,
		&loc(&[("aaaa", 650.0), ("bbbb", 250.0), ("cccc", 650.0)]),
	)?;
	let (result, error) = reverse_n(&mut font, &target)?;
	assert!(error <= UNIT);
	assert_target(&mut font, &result, &target, UNIT)
}

#[test]
fn test_reverse_searches_each_side_of_jump() -> TestResult {
	for direction in [-1.0, 1.0] {
		let mut font = make_font(&["aaaa", "bbbb"], &["bbbb"], &[]);
		let (peak, width) = (0.5, 1.0 / 128.0);
		let distractors = [-0.875, -0.75, -0.625, -0.5, -0.375, -0.25, -0.125, -0.0625];
		let mut supports: Vec<Vec<(&str, (f64, f64, f64))>> = distractors
			.iter()
			.map(|p| vec![("aaaa", (p - 1.0 / 64.0, *p, p + 1.0 / 64.0))])
			.collect();
		supports.push(vec![(
			"aaaa",
			if direction > 0.0 {
				(peak, peak, peak + width)
			} else {
				(peak - width, peak, peak)
			},
		)]);
		let supports: Vec<&[(&str, (f64, f64, f64))]> =
			supports.iter().map(Vec::as_slice).collect();
		let mut aaaa: Vec<f64> = distractors.iter().map(|p| 0.25 - p).collect();
		aaaa.push(-0.5);
		let mut bbbb = vec![0.25; distractors.len()];
		bbbb.push(1.0);
		add_avar2(&mut font, &supports, &[("aaaa", &aaaa), ("bbbb", &bbbb)])?;
		let source = loc(&[("aaaa", 400.0 + 500.0 * (peak + direction * width / 2.0))]);
		let target = forward(&mut font, &source)?;
		let (result, error) = reverse_n(&mut font, &target)?;
		assert!(error <= UNIT);
		assert_target(&mut font, &result, &target, UNIT)?;
	}
	Ok(())
}

#[test]
fn test_reverse_unreachable_target_nearest_on_jump() -> TestResult {
	let mut font = make_font(ABC, &["cccc"], &[]);
	add_avar2(
		&mut font,
		&[&[("aaaa", (0.5, 0.5, 0.5)), ("bbbb", (0.0, 1.0, 1.0))]],
		&[("aaaa", &[-1.0]), ("cccc", &[1.0])],
	)?;
	let target = loc(&[("aaaa", 0.0), ("bbbb", 0.5), ("cccc", 0.25)]);
	let (result, error) = reverse_n(&mut font, &target)?;
	let actual = forward(&mut font, &result)?;
	assert_eq!(get(&result, "aaaa"), Some(650.0));
	assert!((error - (1.0f64 / 24.0).sqrt()).abs() <= UNIT);
	let distance = fontoxide_misc::py::hypot(
		&target
			.iter()
			.map(|(t, v)| get(&actual, t).unwrap_or(0.0) - v)
			.collect::<Vec<_>>(),
	);
	assert!((error - distance).abs() <= 1e-6 * distance);
	Ok(())
}

#[test]
fn test_reverse_jump_after_avar1() -> TestResult {
	let cases: [&[(f64, f64)]; 3] = [
		&[(-1.0, -1.0), (0.0, 0.0), (0.25, 0.5), (1.0, 1.0)],
		// The same jump has two preimages in this folded segment map.
		&[
			(-1.0, -1.0),
			(0.0, 0.0),
			(0.25, 0.5),
			(0.5, 0.0),
			(0.75, 0.5),
			(1.0, 1.0),
		],
		// A point support becomes an interval after an avar1 plateau.
		&[
			(-1.0, -1.0),
			(0.0, 0.0),
			(0.25, 0.5),
			(0.5, 0.5),
			(1.0, 1.0),
		],
	];
	for segments in cases {
		let mut font = make_font(ABC, &["cccc"], &[]);
		add_avar2(
			&mut font,
			&[&[("aaaa", (0.5, 0.5, 0.5)), ("bbbb", (0.0, 1.0, 1.0))]],
			&[("aaaa", &[-1.0]), ("cccc", &[1.0])],
		)?;
		avar(&mut font)?
			.segments
			.insert(tag("aaaa"), segments.to_vec());
		let target = forward(&mut font, &loc(&[("aaaa", 525.0), ("bbbb", 650.0)]))?;
		let (result, error) = reverse_n(&mut font, &target)?;
		assert!((get(&result, "aaaa").ok_or("aaaa")? - 525.0).abs() <= 0.01);
		assert!(error <= UNIT);
		assert_target(&mut font, &result, &target, UNIT)?;
	}
	Ok(())
}

#[test]
fn test_jump_search_respects_fixed_inputs() -> TestResult {
	for constraint in ["hidden", "pinned", "vary"] {
		let hidden: &[&str] = if constraint == "hidden" {
			&["cccc", "aaaa"]
		} else {
			&["cccc"]
		};
		let mut font = make_font(ABC, hidden, &[]);
		add_avar2(
			&mut font,
			&[&[("aaaa", (0.5, 0.5, 0.5)), ("bbbb", (0.0, 1.0, 1.0))]],
			&[("aaaa", &[-1.0]), ("cccc", &[1.0])],
		)?;
		let target = forward(&mut font, &loc(&[("aaaa", 650.0), ("bbbb", 650.0)]))?;
		let pinned = if constraint == "pinned" {
			pins(&[("aaaa", None)])
		} else {
			vec![]
		};
		let vary = (constraint == "vary").then(|| strings(&["bbbb"]));
		let (result, error) =
			reverse(&mut font, &target, &pinned, vary.as_deref(), &normalized())?.ok_or("fvar")?;
		assert_eq!(get(&result, "aaaa"), Some(400.0));
		assert!(error >= 0.5);
	}
	Ok(())
}

#[test]
fn test_degenerate_and_one_sided_axes() -> TestResult {
	let mut font = make_font(&["aaaa", "bbbb"], &[], &["aaaa"]);
	{
		let axis = &mut font.require::<Fvar>()?.axes[1];
		axis.min_value = 400.0;
		axis.max_value = 400.0;
	}
	let (result, _) = reverse_n(&mut font, &loc(&[("aaaa", -0.5), ("bbbb", 1.0)]))?;
	assert_eq!(result, loc(&[("aaaa", 400.0), ("bbbb", 400.0)]));
	Ok(())
}

#[test]
fn test_varstore_index_variants() -> TestResult {
	for variant in ["null", "invalid", "shared"] {
		let mut font = make_font(&["aaaa", "bbbb"], &[], &[]);
		add_avar2(
			&mut font,
			&[&[("aaaa", (0.0, 1.0, 1.0))]],
			&[("aaaa", &[0.25]), ("bbbb", &[0.5])],
		)?;
		let table = &mut avar(&mut font)?.table;
		match variant {
			"null" => table.var_store = None,
			"invalid" => {
				table.var_idx_map = Some(Box::new(DeltaSetIndexMap {
					format: None,
					mapping: vec![0xFFFF_FFFF, 0x1234_5678],
				}))
			}
			_ => {
				table.var_idx_map = Some(Box::new(DeltaSetIndexMap {
					format: None,
					mapping: vec![0, 0],
				}))
			}
		}
		let target = forward(&mut font, &loc(&[("aaaa", 550.0), ("bbbb", 650.0)]))?;
		let (result, _) = reverse_n(&mut font, &target)?;
		assert_target(&mut font, &result, &target, UNIT)?;
	}
	Ok(())
}

fn amstelvar() -> TestResult<Font> {
	let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
		.join("../../upstream/fonttools/Tests/ttLib/tables/data/Amstelvar-avar2.subset.ttf");
	Ok(Font::read(std::fs::read(path)?, Default::default())?)
}

#[test]
fn test_real_avar2_roundtrip() -> TestResult {
	let mut font = amstelvar()?;
	let source = loc(&[("wght", 650.0), ("wdth", 85.0), ("opsz", 24.0)]);
	let target = forward(&mut font, &source)?;
	let before = font.require::<Avar>()?.segments.clone();
	let (result, _) = reverse(
		&mut font,
		&target,
		&[],
		None,
		&ReverseOptions {
			input_normalized: true,
			drop_zeroes: true,
			..Default::default()
		},
	)?
	.ok_or("fvar")?;
	assert_target(&mut font, &result, &target, 2.0 * UNIT)?;
	assert!(result.len() <= source.len());
	assert_eq!(font.require::<Avar>()?.segments, before);
	Ok(())
}

#[test]
fn test_vary_restricts_to_named_axes() -> TestResult {
	let mut font = amstelvar()?;
	let source = loc(&[("wght", 650.0), ("wdth", 85.0), ("opsz", 24.0)]);
	let target = forward(&mut font, &source)?;
	let vary = strings(&["wght", "wdth", "opsz"]);
	let (result, _) = reverse(
		&mut font,
		&target,
		&[],
		Some(&vary),
		&ReverseOptions {
			input_normalized: true,
			drop_zeroes: true,
			..Default::default()
		},
	)?
	.ok_or("fvar")?;
	assert!(result.iter().all(|(t, _)| vary.contains(t)));
	assert_target(&mut font, &result, &target, 2.0 * UNIT)
}

#[test]
fn test_vary_can_use_a_hidden_axis() -> TestResult {
	let mut font = make_font(&["aaaa", "bbbb"], &["bbbb"], &[]);
	let options = ReverseOptions {
		input_normalized: true,
		output_normalized: true,
		..Default::default()
	};
	let (_, default_error) =
		reverse(&mut font, &loc(&[("bbbb", 0.5)]), &[], None, &options)?.ok_or("fvar")?;
	assert!((default_error - 0.5).abs() <= 0.01);
	let vary = strings(&["bbbb"]);
	let (result, error) = reverse(
		&mut font,
		&loc(&[("bbbb", 0.5)]),
		&[],
		Some(&vary),
		&options,
	)?
	.ok_or("fvar")?;
	assert!((get(&result, "bbbb").ok_or("bbbb")? - 0.5).abs() <= UNIT);
	assert!(error.abs() <= UNIT);
	Ok(())
}

#[test]
fn test_map_vary_requires_reverse() {
	let mut font = make_font(&["aaaa"], &[], &[]);
	let vary = strings(&["aaaa"]);
	let err = map_with(
		&mut font,
		&loc(&[("aaaa", 0.0)]),
		&MapOptions {
			vary: Some(&vary),
			..Default::default()
		},
	)
	.expect_err("an error");
	assert!(err.to_string().contains("vary"), "{err}");
}

#[test]
fn test_invalid_arguments() {
	type Case = (
		DictLocation,
		Vec<(String, Option<f64>)>,
		Option<Vec<String>>,
		ReverseOptions,
		&'static str,
	);
	let cases: Vec<Case> = vec![
		(
			loc(&[("XXXX", 0.0)]),
			vec![],
			None,
			Default::default(),
			"Unknown axis",
		),
		(
			vec![],
			pins(&[("XXXX", Some(400.0))]),
			None,
			Default::default(),
			"Unknown axis",
		),
		(
			loc(&[("aaaa", f64::NAN)]),
			vec![],
			None,
			Default::default(),
			"Invalid target",
		),
		(
			loc(&[("aaaa", 2.0)]),
			vec![],
			None,
			normalized(),
			"Invalid target",
		),
		(
			vec![],
			pins(&[("aaaa", Some(1000.0))]),
			None,
			Default::default(),
			"Pinned coordinate",
		),
		(
			vec![],
			pins(&[("bbbb", Some(500.0))]),
			None,
			Default::default(),
			"Hidden axis",
		),
		(
			vec![],
			vec![],
			Some(strings(&["XXXX"])),
			Default::default(),
			"Unknown axis",
		),
		(
			vec![],
			pins(&[("aaaa", Some(400.0))]),
			Some(strings(&["aaaa"])),
			Default::default(),
			"both varied and pinned",
		),
		(
			vec![],
			vec![],
			None,
			ReverseOptions {
				tolerance: -1.0,
				..Default::default()
			},
			"tolerance",
		),
	];
	for (location, pinned, vary, options, message) in cases {
		let mut font = make_font(&["aaaa", "bbbb"], &["bbbb"], &[]);
		let err =
			reverse(&mut font, &location, &pinned, vary.as_deref(), &options).expect_err(message);
		assert!(err.to_string().contains(message), "{err}");
	}
}

#[test]
fn test_no_fvar() -> TestResult {
	assert!(reverse(&mut Font::new(), &[], &[], None, &Default::default())?.is_none());
	assert!(roundtrip(&mut Font::new(), &[], &[], None, &Default::default())?.is_none());
	Ok(())
}

#[test]
fn test_cli_reverse_and_pins() -> TestResult {
	for (index, pin) in ["bbbb=400", "bbbb"].into_iter().enumerate() {
		let dir = temp_dir(&format!("reverse-pins-{index}"))?;
		let mut font = make_font(&["aaaa", "bbbb"], &[], &[]);
		let path = save(&mut font, &dir)?;
		let (code, out, _) = run(
			reverse_run,
			&["-i", "--pin", pin, &path, "aaaa=0.3333333333333333"],
		)?;
		assert_eq!(code, 0);
		let result = parse_lines(&out);
		assert_eq!(
			result.iter().map(|e| e.0.as_str()).collect::<Vec<_>>(),
			["aaaa"]
		);
		// CLI output is rounded to F2Dot14, so the round trip holds to ~one unit.
		assert_target(&mut font, &result, &loc(&[("aaaa", 1.0 / 3.0)]), 2.0 * UNIT)?;
		std::fs::remove_dir_all(dir)?;
	}
	Ok(())
}

#[test]
fn test_cli_map_rejects_reverse_flags() -> TestResult {
	// The reverse options moved to `fonttools varLib.avar.reverse`.
	for argv in [
		&["--reverse", "font.ttf", "wght=0"][..],
		&["--pin", "wght=0", "font.ttf"],
	] {
		assert_eq!(run(map_run, argv)?.0, 2);
	}
	Ok(())
}

#[test]
fn test_cli_empty_location() -> TestResult {
	let dir = temp_dir("reverse-empty")?;
	let mut font = make_font(&["aaaa", "bbbb"], &[], &[]);
	add_avar2(
		&mut font,
		&[&[("aaaa", (0.0, 1.0, 1.0))]],
		&[("bbbb", &[0.5])],
	)?;
	let path = save(&mut font, &dir)?;
	type Main = fn(
		&[&str],
		&mut dyn std::io::Write,
		&mut dyn std::io::Write,
	) -> fontoxide_varlib::errors::Result<i32>;
	for command in [reverse_run as Main, roundtrip_run] {
		for input_normalized in [false, true] {
			for output_normalized in [false, true] {
				for drop_zeroes in [false, true] {
					let mut args = Vec::new();
					if input_normalized {
						args.push("-i");
					}
					if output_normalized {
						args.push("-o");
					}
					if !drop_zeroes {
						args.push("-f");
					}
					args.push(&path);
					let (_, out, _) = run(command, &args)?;
					let expected = if drop_zeroes {
						vec![]
					} else if output_normalized {
						loc(&[("aaaa", 0.0), ("bbbb", 0.0)])
					} else {
						loc(&[("aaaa", 400.0), ("bbbb", 400.0)])
					};
					assert_eq!(parse_lines(&out), expected);
				}
			}
		}
	}
	std::fs::remove_dir_all(dir)?;
	Ok(())
}

#[test]
fn test_cli_invalid_pin() -> TestResult {
	let dir = temp_dir("reverse-invalid-pin")?;
	let path = save(&mut make_font(&["aaaa"], &[], &[]), &dir)?;
	for pin in ["XXXX", "aaaa=", "aaaa=nan", "aaaa=1000"] {
		assert_eq!(
			run(reverse_run, &["-i", "--pin", pin, &path, "aaaa=0"])?.0,
			2,
			"{pin}"
		);
	}
	std::fs::remove_dir_all(dir)?;
	Ok(())
}

#[test]
fn test_cli_show_error() -> TestResult {
	let dir = temp_dir("reverse-show-error")?;
	let mut font = make_font(&["aaaa"], &[], &[]);
	add_avar2(
		&mut font,
		&[&[("aaaa", (0.0, 1.0, 1.0))]],
		&[("aaaa", &[-0.5])],
	)?;
	let path = save(&mut font, &dir)?;
	let (_, out, err) = run(reverse_run, &["-i", "--show-error", &path, "aaaa=1"])?;
	assert!(out.starts_with("aaaa="));
	assert!(err.contains("residual error"));
	std::fs::remove_dir_all(dir)?;
	Ok(())
}

#[test]
fn test_cli_vary() -> TestResult {
	let dir = temp_dir("reverse-vary")?;
	let path = save(&mut make_font(ABC, &[], &[]), &dir)?;
	let (_, out, _) = run(
		reverse_run,
		&[
			"-i",
			"-o",
			"--vary",
			"aaaa,bbbb",
			&path,
			"aaaa=0.5",
			"bbbb=0.25",
		],
	)?;
	assert!(approx(
		&parse_lines(&out),
		&loc(&[("aaaa", 0.5), ("bbbb", 0.25)]),
		1e-6
	));
	std::fs::remove_dir_all(dir)?;
	Ok(())
}

#[test]
fn test_cli_roundtrip() -> TestResult {
	let dir = temp_dir("roundtrip-cli")?;
	let mut font = make_font(&["aaaa", "bbbb"], &[], &[]);
	add_avar2(
		&mut font,
		&[&[("aaaa", (0.0, 1.0, 1.0))]],
		&[("bbbb", &[0.5])],
	)?;
	let path = save(&mut font, &dir)?;
	for input_normalized in [false, true] {
		for output_normalized in [false, true] {
			let mut args = vec!["--show-error"];
			if input_normalized {
				args.push("-i");
			}
			if output_normalized {
				args.push("-o");
			}
			args.push(&path);
			if input_normalized {
				args.extend(["aaaa=0.4", "bbbb=0.6"]);
			} else {
				args.extend(["aaaa=600", "bbbb=700"]);
			}
			let (_, out, err) = run(roundtrip_run, &args)?;
			let expected = if output_normalized {
				loc(&[("aaaa", 0.4), ("bbbb", 0.6)])
			} else {
				loc(&[("aaaa", 600.0), ("bbbb", 700.0)])
			};
			let abs = if output_normalized { UNIT } else { 0.04 };
			assert!(approx(&parse_lines(&out), &expected, abs), "{out}");
			assert!(err.contains("residual error"));
		}
	}
	std::fs::remove_dir_all(dir)?;
	Ok(())
}

#[test]
fn test_roundtrip_api_includes_hidden_outputs() -> TestResult {
	for input_normalized in [false, true] {
		for output_normalized in [false, true] {
			for version in [None, Some(1), Some(2)] {
				let mut font = make_font(ABC, &["cccc"], &[]);
				match version {
					Some(2) => add_avar2(
						&mut font,
						&[&[("aaaa", (0.0, 1.0, 1.0)), ("bbbb", (0.0, 1.0, 1.0))]],
						&[("cccc", &[0.5])],
					)?,
					Some(1) => {
						let mut avar = Avar::default();
						avar.segments.insert(
							tag("aaaa"),
							vec![(-1.0, -1.0), (0.0, 0.0), (0.5, 0.75), (1.0, 1.0)],
						);
						for t in ["bbbb", "cccc"] {
							avar.segments
								.insert(tag(t), vec![(-1.0, -1.0), (0.0, 0.0), (1.0, 1.0)]);
						}
						font.insert(Box::new(avar));
					}
					_ => {}
				}
				let source = if input_normalized {
					loc(&[("aaaa", 0.4), ("bbbb", 0.6)])
				} else {
					loc(&[("aaaa", 600.0), ("bbbb", 700.0)])
				};
				let (result, error) = roundtrip(
					&mut font,
					&source,
					&[],
					None,
					&ReverseOptions {
						input_normalized,
						output_normalized,
						drop_zeroes: true,
						..Default::default()
					},
				)?
				.ok_or("fvar")?;
				let mut tags: Vec<&str> = result.iter().map(|e| e.0.as_str()).collect();
				tags.sort_unstable();
				assert_eq!(tags, ["aaaa", "bbbb"]);
				let target =
					map(&mut font, &source, input_normalized, true, false)?.ok_or("fvar")?;
				let actual =
					map(&mut font, &result, output_normalized, true, false)?.ok_or("fvar")?;
				let actual_error = fontoxide_misc::py::hypot(
					&target
						.iter()
						.map(|(t, v)| get(&actual, t).unwrap_or(0.0) - v)
						.collect::<Vec<_>>(),
				);
				assert!((error - actual_error).abs() <= 1e-12);
				assert!(error <= 2.0 * UNIT);
			}
		}
	}
	Ok(())
}

#[test]
fn test_cli_roundtrip_pins_and_vary() -> TestResult {
	let dir = temp_dir("roundtrip-pins")?;
	let mut font = make_font(ABC, &[], &[]);
	add_avar2(
		&mut font,
		&[&[("aaaa", (0.0, 1.0, 1.0))]],
		&[("cccc", &[0.5])],
	)?;
	let path = save(&mut font, &dir)?;
	let (_, out, err) = run(
		roundtrip_run,
		&[
			"-o",
			"--show-error",
			"--vary",
			"aaaa",
			"--pin",
			"bbbb=650,cccc",
			&path,
			"aaaa=600",
			"bbbb=650",
		],
	)?;
	assert!(approx(
		&parse_lines(&out),
		&loc(&[("aaaa", 0.4), ("bbbb", 0.5)]),
		UNIT
	));
	assert!(err.contains("residual error"));
	std::fs::remove_dir_all(dir)?;
	Ok(())
}

#[test]
fn test_cli_rejects_roundtrip_flag() -> TestResult {
	assert_eq!(
		run(reverse_run, &["--roundtrip", "font.ttf", "aaaa=600"])?.0,
		2
	);
	assert_eq!(
		run(roundtrip_run, &["--roundtrip", "font.ttf", "aaaa=600"])?.0,
		2
	);
	Ok(())
}

#[test]
fn test_cli_pin_comma_separated() -> TestResult {
	let dir = temp_dir("reverse-pin-comma")?;
	let path = save(&mut make_font(ABC, &[], &[]), &dir)?;
	let (_, out, _) = run(
		reverse_run,
		&["-i", "-o", "--pin", "bbbb=650,cccc", &path, "aaaa=0.3"],
	)?;
	let result = parse_lines(&out);
	assert!((get(&result, "aaaa").ok_or("aaaa")? - 0.3).abs() <= UNIT);
	assert!((get(&result, "bbbb").ok_or("bbbb")? - 0.5).abs() <= UNIT);
	assert!(get(&result, "cccc").is_none());
	std::fs::remove_dir_all(dir)?;
	Ok(())
}

#[test]
fn test_cli_output_rounds_to_f2dot14() -> TestResult {
	let dir = temp_dir("reverse-f2dot14")?;
	let path = save(&mut make_font(&["aaaa"], &[], &[]), &dir)?;
	// Output reads cleanly at F2Dot14 resolution, not as solver noise.
	assert_eq!(
		run(reverse_run, &["-i", "-o", &path, "aaaa=0.6"])?.1.trim(),
		"aaaa=0.6"
	);
	// User units: norm 0.6 -> 700.
	assert_eq!(
		run(reverse_run, &["-i", &path, "aaaa=0.6"])?.1.trim(),
		"aaaa=700.0"
	);
	std::fs::remove_dir_all(dir)?;
	Ok(())
}
