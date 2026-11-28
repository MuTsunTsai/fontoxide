//! `Tests/varLib/avar_reachability_test.py`.

mod avar_common;

use avar_common::*;
use fontoxide_ttlib::tables::Fvar;
use fontoxide_ttlib::tables::json::{JsonValue, loads};
use fontoxide_varlib::avar::ForwardMapper;
use fontoxide_varlib::avar::cli::reachability_run;
use fontoxide_varlib::avar::reachability::{ReachabilityMapper, Status, check};
use fontoxide_varlib::avar::reverse::{ReverseMapper, ReverseOptions};

const UNIT: f64 = 1.0 / 16384.0;

fn tent_font() -> TestResult<fontoxide_ttlib::Font> {
	analyze_font(
		Some(&[&[("wght", (0.0, 1.0, 1.0))]]),
		&[("priv", &[1.0])],
		&[],
	)
}

#[test]
fn test_bounds_prove_unreachable_without_scipy() -> TestResult {
	let result = check(
		&mut analyze_font(None, &[], &[])?,
		&loc(&[("priv", 0.5)]),
		true,
		UNIT,
	)?;
	assert_eq!(result.status, Status::Unreachable);
	assert_eq!(result.error_lower_bound, 0.5);
	assert!(result.input.is_none());
	Ok(())
}

#[test]
fn test_out_of_range_target_is_not_clamped() -> TestResult {
	let result = check(
		&mut analyze_font(None, &[], &[])?,
		&loc(&[("wght", 2.0)]),
		false,
		UNIT,
	)?;
	assert_eq!(result.status, Status::Unreachable);
	assert_eq!(result.target, loc(&[("wght", 2.0)]));
	Ok(())
}

#[test]
fn test_empty_target_and_default_need_no_scipy() -> TestResult {
	for target in [vec![], loc(&[("wght", 0.0)])] {
		let result = check(&mut analyze_font(None, &[], &[])?, &target, true, UNIT)?;
		assert_eq!(result.status, Status::Reachable);
		assert_eq!(result.input, Some(vec![]));
	}
	Ok(())
}

#[test]
fn test_tolerance_near_output_cube_boundary() -> TestResult {
	let result = check(
		&mut analyze_font(None, &[], &[])?,
		&loc(&[("wght", 1.1)]),
		true,
		0.11,
	)?;
	assert_eq!(result.status, Status::Reachable);
	assert!((result.error.ok_or("error")? - 0.1).abs() <= 1e-6);
	Ok(())
}

#[test]
fn test_hidden_output_target_leaves_omitted_outputs_free() -> TestResult {
	let mut mapper = ReachabilityMapper::new(&mut tent_font()?)?;
	for value in [0.25, 0.75, 0.25] {
		let result = mapper.check(&loc(&[("priv", value)]), true, UNIT)?;
		assert_eq!(result.status, Status::Reachable);
		let input = result.input.ok_or("input")?;
		assert!(get(&input, "priv").is_none());
		assert!(get(&input, "wdth").is_none());
		assert!((get(&input, "wght").ok_or("wght")? - value).abs() <= 1e-6 * value);
		assert_eq!(get(&result.output.ok_or("output")?, "priv"), Some(value));
		assert_eq!(result.error, Some(0.0));
	}
	Ok(())
}

#[test]
fn test_joint_infeasibility_is_not_claimed_from_marginal_bounds() -> TestResult {
	let result = check(
		&mut tent_font()?,
		&loc(&[("wght", 0.75), ("priv", 0.25)]),
		true,
		UNIT,
	)?;
	assert_eq!(result.status, Status::Undetermined);
	assert!(result.error.ok_or("error")? > 0.3);
	assert_eq!(result.error_lower_bound, 0.0);
	assert!(get(&result.input.ok_or("input")?, "priv").is_none());
	Ok(())
}

#[test]
fn test_witness_omits_nonzero_defaults() -> TestResult {
	let mut font = analyze_font(None, &[], &[])?;
	for axis in &mut font.require::<Fvar>()?.axes {
		axis.min_value = 100.0;
		axis.default_value = 400.0;
		axis.max_value = 900.0;
	}
	let result = check(&mut font, &loc(&[("wght", 0.5)]), true, UNIT)?;
	assert_eq!(result.status, Status::Reachable);
	let input = result.input.ok_or("input")?;
	assert_eq!(input, loc(&[("wght", 650.0)]));
	assert_eq!(
		ForwardMapper::new(&mut font)?.map(&input, false, true, false)?,
		result.output.ok_or("output")?
	);
	Ok(())
}

#[test]
fn test_partial_reverse_cache_distinguishes_scored_axes() -> TestResult {
	let mut mapper = ReverseMapper::new(&mut tent_font()?, &[], None, 128)?;
	let options = ReverseOptions {
		input_normalized: true,
		..Default::default()
	};
	let (_, constrained_error) = mapper.reverse(&loc(&[("priv", 0.5)]), &options)?;
	let (witness, partial_error) = mapper.reverse(
		&loc(&[("priv", 0.5)]),
		&ReverseOptions {
			partial: true,
			..options
		},
	)?;
	assert!(constrained_error > 0.3);
	assert_eq!(partial_error, 0.0);
	assert!((get(&witness, "wght").ok_or("wght")? - 0.5).abs() <= 0.5e-6);
	Ok(())
}

#[test]
fn test_cli() -> TestResult {
	let dir = temp_dir("reachability-cli")?;
	let path = save(&mut tent_font()?, &dir)?;
	let (code, out, _) = run(reachability_run, &["-i", &path, "priv=0.5"])?;
	assert_eq!(code, 0);
	assert_eq!(
		loads(&out)?.get("status"),
		Some(&JsonValue::str("reachable"))
	);
	std::fs::remove_dir_all(dir)?;
	Ok(())
}
