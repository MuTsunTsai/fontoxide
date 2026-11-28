//! The command lines `varLib.avar.map`, `.reverse`, `.roundtrip`, `.analyze`
//! and `.reachability` against fontTools, on the fonts and cases of
//! `tools/reference/avar_reverse_fixtures.py` (`tests/data/avar`).

mod common;

use std::path::PathBuf;

use common::TestResult;
use fontoxide_ttlib::tables::json::{JsonValue, loads};
use fontoxide_ttlib::{Font, ReadOptions};
use fontoxide_varlib::avar::cli;
use fontoxide_varlib::avar::reverse::{ReverseOptions, reverse};

fn data(name: &str) -> PathBuf {
	PathBuf::from(env!("CARGO_MANIFEST_DIR"))
		.join("tests/data/avar")
		.join(name)
}

fn cases() -> TestResult<JsonValue> {
	Ok(loads(&std::fs::read_to_string(data("cases.json"))?)?)
}

fn str_of(v: &JsonValue) -> &str {
	match v {
		JsonValue::Str(s) => s,
		_ => "",
	}
}

fn float_of(v: &JsonValue) -> f64 {
	match v {
		JsonValue::Float(f) => *f,
		JsonValue::Int(i) => i.parse().unwrap_or(f64::NAN),
		_ => f64::NAN,
	}
}

fn items(v: &JsonValue) -> &[JsonValue] {
	match v {
		JsonValue::Array(a) => a,
		_ => &[],
	}
}

fn location(v: &JsonValue) -> Vec<(String, f64)> {
	match v {
		JsonValue::Object(o) => o.iter().map(|(k, v)| (k.clone(), float_of(v))).collect(),
		_ => Vec::new(),
	}
}

type Run = fn(
	&[&str],
	&mut dyn std::io::Write,
	&mut dyn std::io::Write,
) -> fontoxide_varlib::errors::Result<i32>;

/// Whether two JSON values are equal, up to a relative error of 1e-9 in the
/// floats.
fn close(a: &JsonValue, b: &JsonValue) -> bool {
	match (a, b) {
		(JsonValue::Float(x), JsonValue::Float(y)) => {
			x == y || (x - y).abs() <= 1e-9 * x.abs().max(y.abs())
		}
		(JsonValue::Array(x), JsonValue::Array(y)) => {
			x.len() == y.len() && x.iter().zip(y).all(|(a, b)| close(a, b))
		}
		(JsonValue::Object(x), JsonValue::Object(y)) => {
			x.len() == y.len()
				&& x.iter()
					.zip(y)
					.all(|((k, a), (l, b))| k == l && close(a, b))
		}
		_ => a == b,
	}
}

/// Runs the cases of `command`; returns the mismatches. With `json`, the
/// output is compared as JSON, allowing for solver rounding.
fn run_cases(command: &str, run: Run, json: bool) -> TestResult<Vec<String>> {
	let cases = cases()?;
	let mut failures = Vec::new();
	for case in items(cases.get("cli").ok_or("cli")?) {
		if str_of(case.get("command").ok_or("command")?) != command {
			continue;
		}
		let args: Vec<String> = items(case.get("args").ok_or("args")?)
			.iter()
			.map(|a| {
				let a = str_of(a);
				if a.ends_with(".ttf") {
					data(a).to_string_lossy().into_owned()
				} else {
					a.to_owned()
				}
			})
			.collect();
		let args: Vec<&str> = args.iter().map(String::as_str).collect();
		let (mut out, mut err) = (Vec::new(), Vec::new());
		let code = run(&args, &mut out, &mut err)?;
		let expected_code = float_of(case.get("code").ok_or("code")?) as i32;
		let expected_out = str_of(case.get("stdout").ok_or("stdout")?);
		let expected_err = str_of(case.get("stderr").ok_or("stderr")?);
		let out = String::from_utf8(out)?;
		let err = String::from_utf8(err)?;
		let same_out = if json && out != expected_out {
			// The witness coordinates come from the solver: see
			// `reverse_coordinates`.
			close(&loads(&out)?, &loads(expected_out)?)
		} else {
			out == expected_out
		};
		if code != expected_code || !same_out || err != expected_err {
			failures.push(format!(
				"{command} {args:?}\n  code {code} (expected {expected_code})\n  stdout {out:?}\n  expected {expected_out:?}\n  stderr {err:?}\n  expected {expected_err:?}"
			));
		}
	}
	Ok(failures)
}

fn check(command: &str, run: Run) -> TestResult {
	let failures = run_cases(command, run, false)?;
	assert!(failures.is_empty(), "{}", failures.join("\n"));
	Ok(())
}

#[test]
fn map_cli() -> TestResult {
	check("map", cli::map_run)
}

#[test]
fn reverse_cli() -> TestResult {
	check("reverse", cli::reverse_run)
}

#[test]
fn roundtrip_cli() -> TestResult {
	check("roundtrip", cli::roundtrip_run)
}

#[test]
fn analyze_cli() -> TestResult {
	check("analyze", cli::analyze_run)
}

#[test]
fn reachability_cli() -> TestResult {
	let failures = run_cases("reachability", cli::reachability_run, true)?;
	assert!(
		failures.is_empty(),
		"{}",
		failures.join(
			"
"
		)
	);
	Ok(())
}

/// Full-precision `reverse()` coordinates: the solver ports SciPy's algorithm,
/// but not its LAPACK and BLAS arithmetic, so the coordinates agree to the
/// solver tolerance rather than to the last bit.
#[test]
fn reverse_coordinates() -> TestResult {
	let cases = cases()?;
	for case in items(cases.get("reverse").ok_or("reverse")?) {
		let name = str_of(case.get("font").ok_or("font")?);
		let mut font = Font::read(std::fs::read(data(name))?, ReadOptions::default())?;
		let target = location(case.get("target").ok_or("target")?);
		let options = ReverseOptions {
			input_normalized: true,
			output_normalized: true,
			..Default::default()
		};
		let (result, error) = reverse(&mut font, &target, &[], None, &options)?.ok_or("fvar")?;
		let expected = location(case.get("location").ok_or("location")?);
		let expected_error = float_of(case.get("error").ok_or("error")?);
		assert_eq!(
			result.iter().map(|e| &e.0).collect::<Vec<_>>(),
			expected.iter().map(|e| &e.0).collect::<Vec<_>>(),
			"{name}"
		);
		for ((tag, a), (_, b)) in result.iter().zip(&expected) {
			assert!((a - b).abs() <= 1e-12, "{name} {tag}: {a} != {b}");
		}
		assert!(
			(error - expected_error).abs() <= 1e-12,
			"{name}: error {error} != {expected_error}"
		);
	}
	Ok(())
}
