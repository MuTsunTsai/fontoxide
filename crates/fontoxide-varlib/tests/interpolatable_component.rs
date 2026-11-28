//! `Tests/varLib/interpolatable_component_test.py`.

use std::cell::Cell;

use fontoxide_pens::area_pen::AreaPen;
use fontoxide_pens::recording_pen::replay_recording;
use fontoxide_pens::statistics_pen::{Statistics, StatisticsControlPen, StatisticsPen};
use fontoxide_pens::{GlyphSet, Pen, RecordingPen, Transform};
use fontoxide_varlib::interpolatable::{
	Glyph, InterpolatableGlyphSet, Problem, TestOptions, contour_vector_from_stats, test_gen,
};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const IDENTITY: Transform = Transform::new(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);

/// A glyph of a test glyph set.
enum TestGlyph {
	/// A recording.
	Recording(RecordingPen),
	/// The recording of the base outline, with the number of times it was
	/// drawn.
	Counted(RecordingPen),
	/// A glyph whose drawing fails with this error message.
	Failing(&'static str),
}

/// A `dict` glyph set.
struct Glyphs {
	glyphs: Vec<(&'static str, TestGlyph)>,
	draws: Cell<usize>,
}

impl Glyphs {
	fn new(glyphs: Vec<(&'static str, TestGlyph)>) -> Self {
		Glyphs {
			glyphs,
			draws: Cell::new(0),
		}
	}
}

impl GlyphSet for Glyphs {
	fn draw_glyph(&self, glyph_name: &str, pen: &mut dyn Pen) -> fontoxide_pens::Result<bool> {
		let Some((_, glyph)) = self.glyphs.iter().find(|(n, _)| *n == glyph_name) else {
			return Ok(false);
		};
		match glyph {
			TestGlyph::Recording(recording) => recording.replay(pen)?,
			TestGlyph::Counted(recording) => {
				self.draws.set(self.draws.get() + 1);
				recording.replay(pen)?;
			}
			TestGlyph::Failing(message) => {
				return Err(fontoxide_pens::Error::Usage((*message).into()));
			}
		}
		Ok(true)
	}

	fn contains(&self, glyph_name: &str) -> bool {
		self.glyphs.iter().any(|(n, _)| *n == glyph_name)
	}
}

impl InterpolatableGlyphSet for Glyphs {
	fn glyph_names(&self) -> Vec<String> {
		self.glyphs.iter().map(|(n, _)| (*n).to_owned()).collect()
	}
}

/// `component(name, transform)`.
fn component(name: &str, transform: Transform) -> TestResult<RecordingPen> {
	let mut pen = RecordingPen::new();
	pen.add_component(name, transform)?;
	Ok(pen)
}

fn fields(s: &Statistics) -> [f64; 10] {
	[
		s.area,
		s.mean_x,
		s.mean_y,
		s.variance_x,
		s.variance_y,
		s.stddev_x,
		s.stddev_y,
		s.covariance,
		s.correlation,
		s.slant,
	]
}

fn component_statistics_reuse(nested: bool, transform: Transform) -> TestResult {
	let mut outline = RecordingPen::new();
	outline.move_to((0.0, 0.0))?;
	outline.q_curve_to(&[(50.0, 125.0)], Some((100.0, 0.0)))?;
	outline.line_to((120.0, -20.0))?;
	outline.curve_to(&[(80.0, -50.0), (20.0, -30.0), (0.0, 0.0)])?;
	outline.close_path()?;
	outline.move_to((150.0, 0.0))?;
	outline.line_to((180.0, 60.0))?;
	outline.line_to((200.0, 0.0))?;
	outline.close_path()?;

	let mut composite = component(if nested { "nested" } else { "base" }, transform)?;
	composite.add_component("base", Transform::new(0.5, 0.0, 0.0, 0.5, 200.0, 50.0))?;
	let glyph_set = Glyphs::new(vec![
		("base", TestGlyph::Counted(outline)),
		(
			"nested",
			TestGlyph::Recording(component(
				"base",
				Transform::new(1.25, 0.125, -0.25, 0.75, 40.0, -20.0),
			)?),
		),
		("composite", TestGlyph::Recording(composite.clone())),
	]);
	let mut expected = Vec::new();
	for entry in &composite.value {
		let mut area = AreaPen::new_area(Some(&glyph_set));
		let mut green = StatisticsPen::new_statistics(Some(&glyph_set));
		let mut control = StatisticsControlPen::new_statistics_control(Some(&glyph_set));
		replay_recording(std::slice::from_ref(entry), &mut area)?;
		replay_recording(std::slice::from_ref(entry), &mut green)?;
		replay_recording(std::slice::from_ref(entry), &mut control)?;
		expected.push((area.value(), green.statistics(), control.statistics()));
	}
	glyph_set.draws.set(0);

	let glyph = Glyph::new("composite", &glyph_set)?;
	assert_eq!(glyph_set.draws.get(), 2);
	assert_eq!(
		glyph.node_types,
		[vec!["addComponent"], vec!["addComponent"]]
	);
	let recordings: Vec<_> = glyph.recordings.iter().map(|r| r.value.clone()).collect();
	let entries: Vec<_> = composite.value.iter().map(|e| vec![e.clone()]).collect();
	assert_eq!(recordings, entries);
	assert!(glyph.points.iter().all(Option::is_none) && glyph.points.len() == 2);
	assert!(glyph.isomorphisms.iter().all(Option::is_none) && glyph.isomorphisms.len() == 2);
	for (i, (area, green, control)) in expected.iter().enumerate() {
		assert_eq!(glyph.areas[i], Some(*area));
		let actual_green = glyph.green_stats[i].as_ref().ok_or("no statistics")?;
		let actual_control = glyph.control_stats[i].as_ref().ok_or("no statistics")?;
		assert_eq!(fields(actual_green), fields(green));
		assert_eq!(fields(actual_control), fields(control));
		assert_eq!(
			glyph.green_vectors[i],
			Some(contour_vector_from_stats(green))
		);
		assert_eq!(
			glyph.control_vectors[i],
			Some(contour_vector_from_stats(control))
		);
	}
	assert_eq!(glyph_set.draws.get(), 2);
	Ok(())
}

#[test]
fn test_component_statistics_reuse() -> TestResult {
	for nested in [false, true] {
		for transform in [
			IDENTITY,
			Transform::new(-1.0, 0.0, 0.0, 1.0, 80.0, 25.0),
			Transform::new(0.75, 0.25, -0.125, 1.5, 10.0, -30.0),
			Transform::new(1.0, 2.0, 2.0, 4.0, -10.0, 20.0),
		] {
			component_statistics_reuse(nested, transform)?;
		}
	}
	Ok(())
}

#[test]
fn test_missing_component_is_skipped() -> TestResult {
	// fontoxide logs the warning ("missing from glyphSet; skipped") with the
	// `log` crate; the tests do not capture it.
	let glyph_set = Glyphs::new(vec![(
		"composite",
		TestGlyph::Recording(component("missing", IDENTITY)?),
	)]);
	let glyph = Glyph::new("composite", &glyph_set)?;
	assert_eq!(glyph.areas, [Some(0.0)]);
	assert_eq!(
		glyph.green_stats[0].as_ref().ok_or("no statistics")?.area,
		0.0
	);
	assert_eq!(
		glyph.control_stats[0].as_ref().ok_or("no statistics")?.area,
		0.0
	);
	Ok(())
}

#[test]
fn test_open_component_is_reported() -> TestResult {
	let mut outline = RecordingPen::new();
	outline.move_to((0.0, 0.0))?;
	outline.line_to((100.0, 0.0))?;
	outline.end_path()?;
	let glyph_set = Glyphs::new(vec![
		("base", TestGlyph::Recording(outline)),
		(
			"composite",
			TestGlyph::Recording(component("base", IDENTITY)?),
		),
	]);
	let names: Vec<String> = vec!["Regular".into(), "Bold".into()];
	let glyphs = vec!["composite".to_owned()];
	let mut problems = Vec::new();
	test_gen(
		&[&glyph_set, &glyph_set],
		Some(&glyphs),
		Some(&names),
		&TestOptions::default(),
		&mut |glyph_name, problem| {
			problems.push((glyph_name.to_owned(), problem));
			Ok(())
		},
	)?;
	let expected: Vec<(String, Problem)> = names
		.iter()
		.enumerate()
		.map(|(i, name)| {
			(
				"composite".to_owned(),
				Problem::OpenPath {
					master: name.clone(),
					master_idx: i,
					contour: 0,
				},
			)
		})
		.collect();
	assert_eq!(problems, expected);
	Ok(())
}

#[test]
fn test_unsupported_component_is_open() -> TestResult {
	for error in ["ValueError", "NotImplementedError"] {
		let glyph_set = Glyphs::new(vec![
			("base", TestGlyph::Failing(error)),
			(
				"composite",
				TestGlyph::Recording(component("base", IDENTITY)?),
			),
		]);
		let glyph = Glyph::new("composite", &glyph_set)?;
		assert_eq!(glyph.open_contours, [true]);
		assert_eq!(glyph.areas, [None]);
		assert!(glyph.green_stats.len() == 1 && glyph.green_stats[0].is_none());
		assert!(glyph.control_stats.len() == 1 && glyph.control_stats[0].is_none());
	}
	Ok(())
}
