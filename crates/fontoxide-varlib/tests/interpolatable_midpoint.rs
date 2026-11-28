//! `Tests/varLib/interpolatable_midpoint_test.py`.
//!
//! The font of `test_gvar_midpoint_corrected_by_off_axis_master` is built by
//! `tools/reference/interpolatable_fixtures.py` (`synthetic/Midpoint.ttx`).

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use fontoxide_pens::recording_pen::lerp_recordings;
use fontoxide_pens::{GlyphSet, Pen, Point, RecordingPen};
use fontoxide_ttlib::{Font, GlyphSet as TtGlyphSet, WriteOptions};
use fontoxide_varlib::interpolatable::{
	InterpolatableError, InterpolatableGlyphSet, Location, MidpointFn, Problem, ProblemType,
	TestHooks, TestOptions, run, test_gen_with,
};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const SQUARE: [Point; 4] = [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)];
const ROTATED: [Point; 4] = [(0.0, 0.0), (0.0, 100.0), (-100.0, 100.0), (-100.0, 0.0)];
const MID_SQUARE: [Point; 4] = [(0.0, 0.0), (50.0, 50.0), (0.0, 100.0), (-50.0, 50.0)];

/// A glyph set with the single glyph `A`, counting how often it is drawn.
struct Glyphs {
	a: RecordingPen,
	draws: Cell<usize>,
}

impl Glyphs {
	fn new(a: RecordingPen) -> Self {
		Glyphs {
			a,
			draws: Cell::new(0),
		}
	}
}

impl GlyphSet for Glyphs {
	fn draw_glyph(&self, glyph_name: &str, pen: &mut dyn Pen) -> fontoxide_pens::Result<bool> {
		if glyph_name != "A" {
			return Ok(false);
		}
		self.draws.set(self.draws.get() + 1);
		self.a.replay(pen)?;
		Ok(true)
	}

	fn contains(&self, glyph_name: &str) -> bool {
		glyph_name == "A"
	}
}

impl InterpolatableGlyphSet for Glyphs {
	fn glyph_names(&self) -> Vec<String> {
		vec!["A".into()]
	}
}

fn polygon(points: &[Point], count: usize) -> RecordingPen {
	let mut pen = RecordingPen::new();
	for _ in 0..count {
		let _ = pen.move_to(points[0]);
		for point in &points[1..] {
			let _ = pen.line_to(*point);
		}
		let _ = pen.close_path();
	}
	pen
}

fn wght(v: f64) -> Location {
	vec![("wght".into(), v)]
}

/// `problems(glyphsets, kind, **kwargs)`.
fn problems(
	glyph_sets: &[&dyn InterpolatableGlyphSet],
	kind: ProblemType,
	options: &TestOptions,
	midpoint: Option<&MidpointFn<'_>>,
) -> Result<Vec<Problem>, InterpolatableError> {
	let mut out = Vec::new();
	test_gen_with(
		glyph_sets,
		None,
		None,
		options,
		TestHooks {
			progress: None,
			midpoint,
		},
		&mut |_, problem| {
			if problem.kind() == kind {
				out.push(problem);
			}
			Ok(())
		},
	)?;
	Ok(out)
}

fn located() -> TestOptions {
	TestOptions {
		locations: Some(vec![Vec::new(), wght(1.0)]),
		..TestOptions::default()
	}
}

fn underweight(problem: &Problem) -> (f64, bool) {
	match problem {
		Problem::Underweight {
			tolerance,
			actual_midpoint,
			..
		}
		| Problem::Kink {
			tolerance,
			actual_midpoint,
			..
		} => (*tolerance, *actual_midpoint),
		_ => panic!("{problem:?}"),
	}
}

fn approx(a: f64, b: f64) -> bool {
	(a - b).abs() <= 1e-6 * b.abs().max(1e-12)
}

#[test]
fn test_underweight_actual_midpoint() -> TestResult {
	for (scale, expected) in [(2f64.sqrt(), None), (1.0, Some(0.5)), (0.5, Some(0.125))] {
		let g0 = Glyphs::new(polygon(&SQUARE, 1));
		let g1 = Glyphs::new(polygon(&ROTATED, 1));
		let actual: Vec<Point> = MID_SQUARE
			.iter()
			.map(|(x, y)| (scale * x, scale * y))
			.collect();
		let calls = RefCell::new(Vec::new());
		let midpoint = |location: &Location| -> Result<Box<dyn InterpolatableGlyphSet>, _> {
			calls.borrow_mut().push(location.clone());
			Ok(Box::new(Glyphs::new(polygon(&actual, 1))) as Box<dyn InterpolatableGlyphSet>)
		};
		let result = problems(
			&[&g0, &g1],
			ProblemType::Underweight,
			&located(),
			Some(&midpoint),
		)?;
		assert_eq!(*calls.borrow(), [wght(0.5)]);
		match expected {
			None => assert!(result.is_empty(), "{result:?}"),
			Some(expected) => {
				assert_eq!(result.len(), 1);
				let (tolerance, actual_midpoint) = underweight(&result[0]);
				assert!(approx(tolerance, expected), "{tolerance}");
				assert!(actual_midpoint);
			}
		}
	}
	Ok(())
}

#[test]
fn test_actual_midpoint_drawn_once_for_multiple_findings() -> TestResult {
	let g0 = Glyphs::new(polygon(&SQUARE, 2));
	let g1 = Glyphs::new(polygon(&ROTATED, 2));
	let calls = Cell::new(0);
	let draws = std::rc::Rc::new(Cell::new(0));
	let midpoint = |_: &Location| -> Result<Box<dyn InterpolatableGlyphSet>, _> {
		calls.set(calls.get() + 1);
		let draws = draws.clone();
		struct Counting(Glyphs, std::rc::Rc<Cell<usize>>);
		impl GlyphSet for Counting {
			fn draw_glyph(
				&self,
				glyph_name: &str,
				pen: &mut dyn Pen,
			) -> fontoxide_pens::Result<bool> {
				self.1.set(self.1.get() + 1);
				self.0.draw_glyph(glyph_name, pen)
			}
			fn contains(&self, glyph_name: &str) -> bool {
				self.0.contains(glyph_name)
			}
		}
		impl InterpolatableGlyphSet for Counting {
			fn glyph_names(&self) -> Vec<String> {
				self.0.glyph_names()
			}
		}
		Ok(
			Box::new(Counting(Glyphs::new(polygon(&MID_SQUARE, 2)), draws))
				as Box<dyn InterpolatableGlyphSet>,
		)
	};
	let result = problems(
		&[&g0, &g1],
		ProblemType::Underweight,
		&located(),
		Some(&midpoint),
	)?;
	assert_eq!(result.len(), 2);
	assert_eq!(calls.get(), 1);
	assert_eq!(draws.get(), 1);
	Ok(())
}

/// `curve(previous, following, point)`.
fn curve(previous: Point, following: Point, point: Point) -> RecordingPen {
	let mut pen = RecordingPen::new();
	let _ = pen.move_to(point);
	let _ = pen.curve_to(&[following, (100.0, 100.0), (0.0, 100.0)]);
	let _ = pen.curve_to(&[(-100.0, 100.0), previous, point]);
	let _ = pen.close_path();
	pen
}

#[test]
fn test_kink_actual_midpoint() -> TestResult {
	let r = 0.5f64.sqrt();
	let (previous0, following0) = ((-30.0, 0.0), (70.0, 0.0));
	let (previous1, following1) = ((-70.0 * r, -70.0 * r), (30.0 * r, 30.0 * r));
	let c0 = curve(previous0, following0, (0.0, 0.0));
	let c1 = curve(previous1, following1, (0.0, 0.0));
	let g0 = Glyphs::new(c0.clone());
	let g1 = Glyphs::new(c1.clone());
	let original = problems(
		&[&g0, &g1],
		ProblemType::Kink,
		&TestOptions::default(),
		None,
	)?;
	assert_eq!(original.len(), 1);
	for repaired in [false, true] {
		let actual = if repaired {
			let mid = |a: Point, b: Point| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
			let previous = mid(previous0, previous1);
			let following = mid(following0, following1);
			let point = mid(previous, following);
			curve(previous, following, point)
		} else {
			// `LerpGlyphSet(*glyphsets)`
			RecordingPen {
				value: lerp_recordings(&c0.value, &c1.value, 0.5)?,
			}
		};
		let calls = RefCell::new(Vec::new());
		let midpoint = |location: &Location| -> Result<Box<dyn InterpolatableGlyphSet>, _> {
			calls.borrow_mut().push(location.clone());
			Ok(Box::new(Glyphs::new(actual.clone())) as Box<dyn InterpolatableGlyphSet>)
		};
		// fontoxide's master names are not lazy: the check that a suppressed
		// finding does not resolve them does not apply.
		let result = problems(&[&g0, &g1], ProblemType::Kink, &located(), Some(&midpoint))?;
		assert_eq!(*calls.borrow(), [wght(0.5)]);
		if repaired {
			assert!(result.is_empty(), "{result:?}");
		} else {
			assert_eq!(result.len(), 1);
			let (tolerance, actual_midpoint) = underweight(&result[0]);
			assert!(approx(tolerance, underweight(&original[0]).0));
			assert!(actual_midpoint);
		}
	}
	Ok(())
}

#[test]
fn test_midpoint_not_evaluated_without_candidates() -> TestResult {
	// fontoxide computes the statistics eagerly and its names are not lazy:
	// only the midpoint is checked.
	let g = Glyphs::new(polygon(&SQUARE, 1));
	let midpoint = |_: &Location| -> Result<Box<dyn InterpolatableGlyphSet>, InterpolatableError> {
		panic!("A successful check must not evaluate a midpoint")
	};
	let mut count = 0;
	test_gen_with(
		&[&g, &g],
		None,
		None,
		&located(),
		TestHooks {
			progress: None,
			midpoint: Some(&midpoint),
		},
		&mut |_, _| {
			count += 1;
			Ok(())
		},
	)?;
	assert_eq!(count, 0);
	Ok(())
}

#[test]
fn test_midpoint_not_evaluated_for_structural_errors() -> TestResult {
	let g0 = Glyphs::new(polygon(&SQUARE, 1));
	let g1 = Glyphs::new(polygon(&SQUARE, 2));
	let midpoint = |_: &Location| -> Result<Box<dyn InterpolatableGlyphSet>, InterpolatableError> {
		panic!("A structural error needs no midpoint")
	};
	let result = problems(
		&[&g0, &g1],
		ProblemType::PathCount,
		&located(),
		Some(&midpoint),
	)?;
	assert_eq!(result.len(), 1);
	Ok(())
}

#[test]
fn test_midpoint_requires_locations() {
	let midpoint = |_: &Location| -> Result<Box<dyn InterpolatableGlyphSet>, InterpolatableError> {
		Ok(Box::new(Glyphs::new(RecordingPen::new())))
	};
	let result = problems(
		&[],
		ProblemType::Nothing,
		&TestOptions::default(),
		Some(&midpoint),
	);
	match result {
		Err(InterpolatableError::Value(m)) => assert!(m.contains("requires master locations")),
		other => panic!("{other:?}"),
	}
}

#[test]
fn test_unmatched_midpoint_retains_unconfirmed_finding() -> TestResult {
	let g0 = Glyphs::new(polygon(&SQUARE, 1));
	let g1 = Glyphs::new(polygon(&ROTATED, 1));
	let midpoint = |_: &Location| -> Result<Box<dyn InterpolatableGlyphSet>, InterpolatableError> {
		Ok(Box::new(Glyphs::new(polygon(&SQUARE, 2))))
	};
	let result = problems(
		&[&g0, &g1],
		ProblemType::Underweight,
		&located(),
		Some(&midpoint),
	)?;
	assert_eq!(result.len(), 1);
	assert!(!underweight(&result[0]).1);
	Ok(())
}

#[test]
fn test_underweight_detects_winding_reversal() -> TestResult {
	for reverse in [false, true] {
		let mut points = SQUARE.to_vec();
		if reverse {
			points.reverse();
		}
		let transformed: Vec<Point> = points.iter().map(|(x, y)| (-10.0 * x, -0.1 * y)).collect();
		// Both endpoints have equal, matching signed areas. The midpoint has
		// twice their absolute area, but the opposite winding.
		let g0 = Glyphs::new(polygon(&points, 1));
		let g1 = Glyphs::new(polygon(&transformed, 1));
		let result = problems(
			&[&g0, &g1],
			ProblemType::Underweight,
			&TestOptions::default(),
			None,
		)?;
		assert_eq!(result.len(), 1);
		assert_eq!(underweight(&result[0]).0, 0.0);
	}
	Ok(())
}

#[test]
fn test_underweight_accepts_scaling() -> TestResult {
	for scale in [0.1, 1.0, 10.0] {
		let scaled: Vec<Point> = SQUARE.iter().map(|(x, y)| (scale * x, scale * y)).collect();
		let g0 = Glyphs::new(polygon(&SQUARE, 1));
		let g1 = Glyphs::new(polygon(&scaled, 1));
		let result = problems(
			&[&g0, &g1],
			ProblemType::Underweight,
			&TestOptions::default(),
			None,
		)?;
		assert!(result.is_empty(), "{result:?}");
	}
	Ok(())
}

#[test]
fn test_zero_kinkiness_disables_kink_check() -> TestResult {
	let r = 0.5f64.sqrt();
	let g0 = Glyphs::new(curve((-30.0, 0.0), (70.0, 0.0), (0.0, 0.0)));
	let g1 = Glyphs::new(curve(
		(-70.0 * r, -70.0 * r),
		(30.0 * r, 30.0 * r),
		(0.0, 0.0),
	));
	let options = TestOptions {
		kinkiness: 0.0,
		..TestOptions::default()
	};
	assert!(problems(&[&g0, &g1], ProblemType::Kink, &options, None)?.is_empty());
	Ok(())
}

/// A glyph set of a variable font at a normalized location
/// (`font.getGlyphSet(location=location, normalized=True)`).
struct Instance<'a, 'f> {
	glyph_set: &'a TtGlyphSet<'f>,
	location: BTreeMap<String, f64>,
}

impl GlyphSet for Instance<'_, '_> {
	fn draw_glyph(&self, glyph_name: &str, pen: &mut dyn Pen) -> fontoxide_pens::Result<bool> {
		self.glyph_set.push_location(&self.location, true, || {
			self.glyph_set.draw_glyph(glyph_name, pen)
		})
	}

	fn contains(&self, glyph_name: &str) -> bool {
		GlyphSet::contains(self.glyph_set, glyph_name)
	}
}

impl InterpolatableGlyphSet for Instance<'_, '_> {
	fn glyph_names(&self) -> Vec<String> {
		self.glyph_set.keys().to_vec()
	}
}

/// A unique temporary directory, removed when dropped.
struct TempDir(std::path::PathBuf);

impl TempDir {
	fn new() -> TestResult<Self> {
		static COUNTER: AtomicUsize = AtomicUsize::new(0);
		let path = std::env::temp_dir().join(format!(
			"fontoxide-interpolatable-midpoint-{}-{}",
			std::process::id(),
			COUNTER.fetch_add(1, Ordering::Relaxed)
		));
		std::fs::create_dir_all(&path)?;
		Ok(TempDir(path))
	}
}

impl Drop for TempDir {
	fn drop(&mut self) {
		let _ = std::fs::remove_dir_all(&self.0);
	}
}

#[test]
fn test_gvar_midpoint_corrected_by_off_axis_master() -> TestResult {
	let ttx = concat!(
		env!("CARGO_MANIFEST_DIR"),
		"/tests/data/interpolatable/synthetic/Midpoint.ttx"
	);
	let mut font = Font::new();
	font.import_ttx(&std::fs::read_to_string(ttx)?)?;
	let data = font.write(&WriteOptions::default())?;
	let tmp = TempDir::new()?;
	let path = tmp.0.join("midpoint.ttf").to_string_lossy().into_owned();
	std::fs::write(&path, &data)?;
	// The font as saved (`font.save(path)`), as `main` reads it.
	let mut font = Font::read(data, Default::default())?;

	let locations: Vec<Location> = vec![
		Vec::new(),
		wght(0.75),
		vec![("wght".into(), 0.75), ("wdth".into(), 1.0)],
		vec![("wght".into(), 0.5), ("wdth".into(), 0.5)],
	];
	{
		let glyph_set = TtGlyphSet::new(&mut font)?;
		let instance = |location: &Location| Instance {
			glyph_set: &glyph_set,
			location: location.iter().cloned().collect(),
		};
		let instances: Vec<Instance<'_, '_>> = locations.iter().map(instance).collect();
		let sets: Vec<&dyn InterpolatableGlyphSet> = instances
			.iter()
			.map(|g| g as &dyn InterpolatableGlyphSet)
			.collect();
		let options = TestOptions {
			locations: Some(locations.clone()),
			..TestOptions::default()
		};
		let between_1_and_2 = |p: &Problem| {
			p.masters()
				.is_some_and(|m| m.master_1_idx == 1 && m.master_2_idx == 2)
		};
		let pair_only = problems(&sets, ProblemType::Underweight, &options, None)?;
		assert!(pair_only.iter().any(between_1_and_2), "{pair_only:?}");
		let midpoint = |location: &Location| -> Result<Box<dyn InterpolatableGlyphSet + '_>, _> {
			Ok(Box::new(instance(location)) as Box<dyn InterpolatableGlyphSet + '_>)
		};
		let confirmed = problems(&sets, ProblemType::Underweight, &options, Some(&midpoint))?;
		assert!(!confirmed.iter().any(between_1_and_2), "{confirmed:?}");
	}

	// Filtering the off-axis master out of the comparison tree must still
	// include its contribution when confirming the actual font instance.
	for jobs in ["1", "2"] {
		let result = run(
			&[
				"--quiet",
				"--jobs",
				jobs,
				"--glyphs",
				"A",
				"--name",
				"''",
				"--name",
				"'wght=0.75'",
				"--name",
				"'wdth=1.0 wght=0.75'",
				&path,
			],
			&mut Vec::new(),
		)?;
		assert!(
			!result
				.iter()
				.flat_map(|p| p.values().flatten())
				.any(|p| p.kind() == ProblemType::Underweight)
		);
	}
	Ok(())
}
