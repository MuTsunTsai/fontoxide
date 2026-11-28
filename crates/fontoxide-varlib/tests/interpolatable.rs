//! `Tests/varLib/interpolatable_test.py`.
//!
//! Besides the assertions of the upstream tests, the complete reports of
//! `main` (text, JSON, `--show-all`, and the problems returned) are compared
//! with those of fontTools for every font set the tests use, a few more, and
//! synthetic masters with every kind of problem, also with `--show-graph` and
//! `--jobs`. The references come from
//! `tools/reference/interpolatable_fixtures.py` (fontTools with SciPy).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use fontoxide_designspacelib::{
	Axis, AxisDescriptor, DesignSpaceDocument, DiscreteAxisDescriptor, LocationValue, Number,
	SourceDescriptor,
};
use fontoxide_pens::recording_pen::RecordingPen;
use fontoxide_pens::{PointPen, SegmentType};
use fontoxide_ttlib::{Font, WriteOptions};
use fontoxide_ufolib::{
	Dict, GlifPointPen, UfoWriter, UfoWriterOptions, Value, WriterGlyphSetOptions,
};
use fontoxide_varlib::interpolatable::helpers::Location;
use fontoxide_varlib::interpolatable::scipy::linear_sum_assignment;
use fontoxide_varlib::interpolatable::{
	InterpolatableError, InterpolatableGlyphSet, MasterPair, Problem, Problems, TestHooks,
	TestOptions, find_parents_and_order, print_master_tree, problems_to_json, run, test_gen_with,
};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const DATA: &str = concat!(
	env!("CARGO_MANIFEST_DIR"),
	"/../../upstream/fonttools/Tests/varLib/data"
);
const TTLIB_DATA: &str = concat!(
	env!("CARGO_MANIFEST_DIR"),
	"/../../upstream/fonttools/Tests/ttLib/data"
);
const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/interpolatable");

/// A temporary directory, removed when dropped (`self.tempdir`).
struct TempDir(PathBuf);

impl TempDir {
	fn new() -> TestResult<Self> {
		static COUNTER: AtomicUsize = AtomicUsize::new(0);
		let path = std::env::temp_dir().join(format!(
			"fontoxide-interpolatable-{}-{}",
			std::process::id(),
			COUNTER.fetch_add(1, Ordering::Relaxed)
		));
		std::fs::create_dir_all(&path)?;
		Ok(TempDir(path))
	}

	fn path(&self) -> &Path {
		&self.0
	}

	fn join(&self, name: &str) -> String {
		self.0.join(name).to_string_lossy().into_owned()
	}
}

impl Drop for TempDir {
	fn drop(&mut self) {
		let _ = std::fs::remove_dir_all(&self.0);
	}
}

/// `get_test_input`.
fn test_input(parts: &[&str]) -> String {
	let mut path = PathBuf::from(DATA);
	for p in parts {
		path.push(p);
	}
	path.to_string_lossy().into_owned()
}

/// `get_file_list`: the files of `folder` with a prefix and a suffix, sorted.
fn file_list(folder: impl AsRef<Path>, suffix: &str, prefix: &str) -> TestResult<Vec<String>> {
	let mut out = Vec::new();
	for entry in std::fs::read_dir(folder.as_ref())? {
		let entry = entry?;
		let name = entry.file_name().to_string_lossy().into_owned();
		if name.starts_with(prefix) && name.ends_with(suffix) {
			out.push(entry.path().to_string_lossy().into_owned());
		}
	}
	out.sort();
	Ok(out)
}

/// `compile_font`: a TTX file saved as a binary font in `dir`.
fn compile_font(path: &str, suffix: &str, dir: &Path) -> TestResult<(Font, String)> {
	let name = Path::new(path)
		.file_name()
		.map(|n| n.to_string_lossy().replace(".ttx", suffix))
		.unwrap_or_default();
	let save_path = dir.join(name).to_string_lossy().into_owned();
	let mut font = Font::new();
	font.recalc_bboxes = false;
	font.recalc_timestamp = false;
	font.import_ttx(&std::fs::read_to_string(path)?)?;
	save(&mut font, &save_path)?;
	Ok((font, save_path))
}

/// `font.save(path, reorderTables=None)`.
fn save(font: &mut Font, path: &str) -> TestResult {
	let data = font.write(&WriteOptions {
		reorder_tables: None,
		..Default::default()
	})?;
	std::fs::write(path, data)?;
	Ok(())
}

/// Compiles the TTX files of a folder with a prefix.
fn compile_all(folder: &str, prefix: &str, suffix: &str, dir: &Path) -> TestResult<Vec<String>> {
	for path in file_list(folder, ".ttx", prefix)? {
		compile_font(&path, suffix, dir)?;
	}
	file_list(dir, suffix, prefix)
}

/// `interpolatable_main(args)`, with the report discarded.
fn interpolatable_main(args: &[&str]) -> Result<Option<Problems>, InterpolatableError> {
	run(args, &mut Vec::new())
}

fn strs(v: &[String]) -> Vec<&str> {
	v.iter().map(String::as_str).collect()
}

/// The report of `main` as the fixture script writes it.
fn report(args: &[&str], inputs: &[String]) -> String {
	let mut all: Vec<&str> = args.to_vec();
	all.extend(strs(inputs));
	let mut out = Vec::new();
	let result = run(&all, &mut out);
	let mut text = format!("=== {}\n{}", args.join("\t"), String::from_utf8_lossy(&out));
	match result {
		Ok(None) => text.push_str("--- return\nNone\n"),
		Ok(Some(problems)) => {
			text.push_str("--- return\n");
			text.push_str(&problems_to_json(&problems));
			text.push('\n');
		}
		Err(e) => {
			text.push_str("--- error\n");
			text.push_str(&e.to_string());
			text.push('\n');
		}
	}
	text
}

/// Compares the reports of `main` with those of fontTools. `lenient` lists the
/// option sets whose fontTools report ends with an error that fontoxide does
/// not raise.
fn check_case_with(name: &str, inputs: &[String], lenient: &[&str]) -> TestResult {
	let expected = std::fs::read_to_string(Path::new(FIXTURES).join(format!("{name}.txt")))?;
	let expected = expected.replace("\r\n", "\n");
	for block in expected.split("=== ").skip(1) {
		let header = block.lines().next().unwrap_or_default();
		let args: Vec<&str> = header.split('\t').filter(|a| !a.is_empty()).collect();
		let expected = format!("=== {block}");
		let actual = report(&args, inputs);
		if lenient.contains(&header) {
			// fontTools fails; fontoxide reports the same lines first.
			let (expected_head, _) = expected
				.split_once("--- error\n")
				.ok_or("expected an error")?;
			assert!(
				actual.starts_with(expected_head),
				"{name} [{header}]:\n{actual}"
			);
			continue;
		}
		if actual != expected {
			let first = actual
				.lines()
				.zip(expected.lines())
				.position(|(a, b)| a != b)
				.unwrap_or(0);
			panic!(
				"{name} [{header}] differs at line {first}:\n  actual:   {:?}\n  expected: {:?}",
				actual.lines().nth(first),
				expected.lines().nth(first)
			);
		}
	}
	Ok(())
}

fn check_case(name: &str, inputs: &[String]) -> TestResult {
	check_case_with(name, inputs, &[])
}

fn masters(m1: &str, m2: &str, i1: usize, i2: usize) -> MasterPair {
	MasterPair {
		master_1: m1.into(),
		master_2: m2.into(),
		master_1_idx: i1,
		master_2_idx: i2,
	}
}

fn missing(master: &str, master_idx: usize) -> Vec<Problem> {
	vec![Problem::Missing {
		master: master.into(),
		master_idx,
	}]
}

// -----
// Tests
// -----

#[test]
fn test_interpolatable_ttf() -> TestResult {
	let tmp = TempDir::new()?;
	let ttx_dir = test_input(&["master_ttx_interpolatable_ttf"]);
	let ttf_paths = compile_all(&ttx_dir, "TestFamily2-", ".ttf", tmp.path())?;
	assert!(interpolatable_main(&strs(&ttf_paths))?.is_none());
	check_case("ttf_TestFamily2", &ttf_paths)
}

#[test]
fn test_interpolatable_beyond64k_variable_ttf() -> TestResult {
	let tmp = TempDir::new()?;
	let ttx_path = test_input(&["MutatorSans_All_Variable.ttx"]);
	let (mut font, font_path) = compile_font(&ttx_path, ".ttf", tmp.path())?;
	fontoxide_ttlib::beyond64k::upper_tables(&mut font, &Default::default())?;
	save(&mut font, &font_path)?;
	assert!(interpolatable_main(&[&font_path])?.is_none());
	check_case("beyond64k", &[font_path])
}

#[test]
fn test_interpolatable_otf() -> TestResult {
	let tmp = TempDir::new()?;
	let ttx_dir = test_input(&["master_ttx_interpolatable_otf"]);
	let otf_paths = compile_all(&ttx_dir, "TestFamily2-", ".otf", tmp.path())?;
	assert!(interpolatable_main(&strs(&otf_paths))?.is_none());
	check_case("otf_TestFamily2", &otf_paths)
}

fn cff2_font(tmp: &TempDir) -> TestResult<String> {
	let ttx_path = test_input(&[
		"variable_ttx_interpolatable_cff2",
		"interpolatable-test.ttx",
	]);
	Ok(compile_font(&ttx_path, ".otf", tmp.path())?.1)
}

#[test]
fn test_interpolatable_cff2() -> TestResult {
	let tmp = TempDir::new()?;
	let otf_path = cff2_font(&tmp)?;
	let problems = interpolatable_main(&[&otf_path])?.ok_or("no problems")?;
	let uni0408 = &problems["uni0408"];
	assert_eq!(uni0408.len(), 1);
	let Problem::Underweight {
		contour,
		masters: m,
		tolerance,
		actual_midpoint,
	} = &uni0408[0]
	else {
		panic!("{uni0408:?}");
	};
	assert_eq!(*contour, 0);
	assert_eq!(
		*m,
		masters("'wght=200.0 opsz=20.0'", "'wght=200.0 opsz=60.0'", 2, 3)
	);
	assert!((tolerance - 0.9184032411892079).abs() < 1e-6);
	assert!(*actual_midpoint);
	check_case("cff2", &[otf_path])
}

#[test]
fn test_interpolatable_ufo() -> TestResult {
	let ttx_dir = test_input(&["master_ufo"]);
	let ufo_paths = file_list(&ttx_dir, ".ufo", "TestFamily2-")?;
	assert!(interpolatable_main(&strs(&ufo_paths))?.is_none());
	check_case("ufo_TestFamily2", &ufo_paths)
}

#[test]
fn test_interpolatable_cff2_json() -> TestResult {
	let tmp = TempDir::new()?;
	let otf_path = cff2_font(&tmp)?;
	let mut output = Vec::new();
	let problems = run(&["--json", &otf_path], &mut output)?.ok_or("no problems")?;
	// One glyph: the order of the report and of the sorted problems agree.
	assert_eq!(
		String::from_utf8(output)?,
		problems_to_json(&problems) + "\n"
	);
	let m = problems["uni0408"][0].masters().ok_or("no masters")?;
	assert_eq!(m.master_1_idx, 2);
	assert_eq!(m.master_2_idx, 3);
	Ok(())
}

#[test]
fn test_designspace() -> TestResult {
	let designspace_path = test_input(&["InterpolateLayout.designspace"]);
	assert!(interpolatable_main(&[&designspace_path])?.is_none());
	check_case("ds_InterpolateLayout", &[designspace_path])
}

#[test]
fn test_designspace_decreasing_axis_map() -> TestResult {
	let tmp = TempDir::new()?;
	let mut doc = DesignSpaceDocument::from_file(test_input(&["InterpolateLayout.designspace"]))?;
	if let Some(Axis::Continuous(axis)) = doc.axes.first_mut() {
		axis.map = vec![
			(Number::Int(0), Number::Int(1000)),
			(Number::Int(1000), Number::Int(0)),
		];
	}
	for source in &mut doc.sources {
		let weight = source
			.design_location
			.get("weight")
			.map_or(Number::Int(0), |v| v.x());
		source.design_location.clear();
		source.design_location.insert(
			"weight".into(),
			LocationValue::Value(Number::Int(1000) - weight),
		);
		// save absolute paths with tostring() rather than write(), which makes
		// them relative to the temp dir and fails if it's on another drive
		source.filename = source.path.clone();
	}
	let path = tmp.join("tmp1.designspace");
	std::fs::write(&path, doc.tostring()?)?;
	assert!(interpolatable_main(&[&path])?.is_none());
	// The fixture script names the file differently; the report does not show it.
	check_case("ds_decreasing", &[path])
}

// `test_glyphsapp`: n/a, glyphsLib is not available.

#[test]
fn test_vf() -> TestResult {
	let tmp = TempDir::new()?;
	let ttx_dir = test_input(&["master_ttx_varfont_ttf"]);
	let ttf_paths = compile_all(&ttx_dir, "SparseMasters-", ".ttf", tmp.path())?;
	let mut args = vec!["--quiet"];
	args.extend(strs(&ttf_paths));
	assert!(interpolatable_main(&args)?.is_none());
	check_case("vf_SparseMasters-VF", &ttf_paths)
}

fn check_sparse(problems: &Problems, medium: &str) {
	for glyph in ["a", "s", "edotabove", "dotabovecomb"] {
		assert_eq!(problems[glyph], missing(medium, 1), "{glyph}");
	}
}

#[test]
fn test_sparse_interpolatable_ttfs() -> TestResult {
	let tmp = TempDir::new()?;
	let ttx_dir = test_input(&["master_ttx_interpolatable_ttf"]);
	let p = compile_all(&ttx_dir, "SparseMasters-", ".ttf", tmp.path())?;

	// without --ignore-missing
	let mut args = vec!["--quiet"];
	args.extend(strs(&p));
	check_sparse(
		&interpolatable_main(&args)?.ok_or("no problems")?,
		"SparseMasters-Medium",
	);

	// normal order, with --ignore-missing
	let mut args = vec!["--ignore-missing"];
	args.extend(strs(&p));
	assert!(interpolatable_main(&args)?.is_none());
	// purposely putting the sparse master (medium) first
	assert!(interpolatable_main(&["--ignore-missing", &p[1], &p[0], &p[2]])?.is_none());
	// purposely putting the sparse master (medium) last
	assert!(interpolatable_main(&["--ignore-missing", &p[0], &p[2], &p[1]])?.is_none());

	check_case("ttf_SparseMasters", &p)?;
	check_case(
		"ttf_SparseMasters_medium_first",
		&[p[1].clone(), p[0].clone(), p[2].clone()],
	)?;
	check_case(
		"ttf_SparseMasters_medium_last",
		&[p[0].clone(), p[2].clone(), p[1].clone()],
	)
}

#[test]
fn test_sparse_interpolatable_ufos() -> TestResult {
	let ttx_dir = test_input(&["master_ufo"]);
	let p = file_list(&ttx_dir, ".ufo", "SparseMasters-")?;

	// without --ignore-missing
	let mut args = vec!["--quiet"];
	args.extend(strs(&p));
	check_sparse(
		&interpolatable_main(&args)?.ok_or("no problems")?,
		"SparseMasters-Medium",
	);

	// normal order, with --ignore-missing
	let mut args = vec!["--ignore-missing"];
	args.extend(strs(&p));
	assert!(interpolatable_main(&args)?.is_none());
	// purposely putting the sparse master (medium) first
	assert!(interpolatable_main(&["--ignore-missing", &p[1], &p[0], &p[2]])?.is_none());
	// purposely putting the sparse master (medium) last
	assert!(interpolatable_main(&["--ignore-missing", &p[0], &p[2], &p[1]])?.is_none());

	check_case("ufo_SparseMasters", &p)?;
	check_case(
		"ufo_SparseMasters_medium_first",
		&[p[1].clone(), p[0].clone(), p[2].clone()],
	)?;
	check_case(
		"ufo_SparseMasters_medium_last",
		&[p[0].clone(), p[2].clone(), p[1].clone()],
	)
}

#[test]
fn test_sparse_designspace() -> TestResult {
	let designspace_path = test_input(&["SparseMasters_ufo.designspace"]);
	assert!(interpolatable_main(&["--quiet", &designspace_path])?.is_none());
	// normal order, with --ignore-missing
	assert!(interpolatable_main(&["--ignore-missing", &designspace_path])?.is_none());
	check_case("ds_SparseMasters", &[designspace_path])
}

// `test_sparse_glyphsapp`: n/a, glyphsLib is not available.
// `test_html_report_escapes_glyph_name`: n/a, the HTML report (cairo) is not
// ported.

#[test]
fn test_html_report_is_unsupported() {
	let result = interpolatable_main(&["--quiet", "--html", "report.html", "a.ttf", "b.ttf"]);
	assert!(matches!(result, Err(InterpolatableError::Unsupported(_))));
}

#[test]
fn test_interpolatable_var_composite() -> TestResult {
	let input_path = Path::new(TTLIB_DATA)
		.join("varc-ac00-ac01.ttf")
		.to_string_lossy()
		.into_owned();
	// Just make sure the code runs.
	interpolatable_main(&[&input_path])?;
	check_case("varc", &[input_path])
}

/// `draw_contours(count, open_paths)`: `count` squares, open (starting with a
/// `move` point) if `open_paths`.
fn draw_contours(
	pen: &mut GlifPointPen,
	count: usize,
	open_paths: bool,
) -> fontoxide_ufolib::Result<()> {
	for i in 0..count {
		let y = (i * 300) as f64;
		PointPen::begin_path(pen, None)?;
		for (j, point) in [(0.0, y), (200.0, y), (200.0, y + 200.0), (0.0, y + 200.0)]
			.into_iter()
			.enumerate()
		{
			let segment_type = if open_paths && j == 0 {
				SegmentType::Move
			} else {
				SegmentType::Line
			};
			PointPen::add_point(pen, point, Some(segment_type), false, None, None)?;
		}
		PointPen::end_path(pen)?;
	}
	Ok(())
}

/// Writes glyphs of `count` squares (open if `open_paths`) to a layer of a
/// UFO, creating it if needed (`UFOWriter(path)`, `writer.getGlyphSet(...)`,
/// `glyphset.writeGlyph(...)`).
fn write_glyphs(
	path: &str,
	info: bool,
	layer: Option<&str>,
	default_layer: bool,
	glyphs: &[(&str, usize, bool)],
) -> TestResult {
	let mut writer = UfoWriter::new(
		path,
		UfoWriterOptions {
			format_version: Some(3.into()),
			..Default::default()
		},
	)?;
	if info {
		let mut info = Dict::new();
		info.insert("unitsPerEm".into(), Value::Integer(1000));
		writer.write_info(&info, None)?;
	}
	{
		let mut glyph_set =
			writer.get_glyph_set(layer, default_layer, WriterGlyphSetOptions::default())?;
		for &(glyph, contours, open_paths) in glyphs {
			let mut glyph_object = Dict::new();
			glyph_object.insert("width".into(), Value::Integer(500));
			let mut draw = |pen: &mut GlifPointPen| draw_contours(pen, contours, open_paths);
			glyph_set.write_glyph(glyph, Some(&glyph_object), Some(&mut draw), None, None)?;
		}
		glyph_set.write_contents()?;
	}
	writer.write_layer_contents(None, None)?;
	writer.close()?;
	Ok(())
}

/// Deletes a glyph from the default layer of a UFO.
fn delete_glyph(path: &str, glyph: &str) -> TestResult {
	let mut writer = UfoWriter::new(path, UfoWriterOptions::default())?;
	{
		let mut glyph_set = writer.get_glyph_set(None, true, WriterGlyphSetOptions::default())?;
		glyph_set.delete_glyph(glyph)?;
		glyph_set.write_contents()?;
	}
	writer.close()?;
	Ok(())
}

fn source(path: &str, layer: Option<&str>, location: &[(&str, i64)]) -> SourceDescriptor {
	let mut source = SourceDescriptor::new();
	source.set_path(Some(path));
	for (axis, value) in location {
		source
			.design_location
			.insert((*axis).into(), LocationValue::Value(Number::Int(*value)));
	}
	source.layer_name = layer.map(str::to_owned);
	source
}

fn style_axis() -> Axis {
	Axis::Discrete(DiscreteAxisDescriptor {
		name: Some("Style".into()),
		tag: Some("STYL".into()),
		values: vec![Number::Int(0), Number::Int(1)],
		default: Number::Int(0),
		..Default::default()
	})
}

/// The `layered_designspace` fixture: `Regular.ufo` with an `intermediate`
/// layer, and `Bold.ufo`.
struct Layered {
	tmp: TempDir,
	document: DesignSpaceDocument,
	path: String,
}

impl Layered {
	fn new() -> TestResult<Self> {
		let tmp = TempDir::new()?;
		let paths = [tmp.join("Regular.ufo"), tmp.join("Bold.ufo")];
		for (i, path) in paths.iter().enumerate() {
			write_glyphs(path, true, None, true, &[("A", 1, false), ("B", 1, false)])?;
			if i == 0 {
				write_glyphs(path, false, Some("intermediate"), false, &[("A", 2, false)])?;
			}
		}

		let mut document = DesignSpaceDocument::new();
		let axis = AxisDescriptor {
			name: Some("Weight".into()),
			tag: Some("wght".into()),
			minimum: Number::Int(100),
			default: Number::Int(100),
			maximum: Number::Int(900),
			..Default::default()
		};
		document.axes.push(Axis::Continuous(axis));
		for (path, location, layer) in [
			(&paths[0], 100, None),
			(&paths[0], 400, Some("intermediate")),
			(&paths[1], 900, None),
		] {
			document
				.sources
				.push(source(path, layer, &[("Weight", location)]));
		}
		let path = tmp.join("Layered.designspace");
		document.write(&path)?;
		Ok(Layered {
			tmp,
			document,
			path,
		})
	}

	fn write(&mut self) -> TestResult {
		self.document.write(&self.path)?;
		Ok(())
	}

	fn source_path(&self, i: usize) -> String {
		self.document.sources[i].path.clone().unwrap_or_default()
	}

	/// Sets the `Weight` of the sources to `1000 - Weight`, with a decreasing
	/// map.
	fn decrease(&mut self) {
		if let Some(Axis::Continuous(axis)) = self.document.axes.first_mut() {
			axis.map = vec![
				(Number::Int(100), Number::Int(900)),
				(Number::Int(900), Number::Int(100)),
			];
		}
		for source in &mut self.document.sources {
			let weight = source
				.design_location
				.get("Weight")
				.map_or(Number::Int(0), |v| v.x());
			source.design_location.insert(
				"Weight".into(),
				LocationValue::Value(Number::Int(1000) - weight),
			);
		}
	}
}

fn path_count_a() -> Problem {
	Problem::PathCount {
		masters: masters("Regular", "Regular (intermediate)", 0, 1),
		value_1: 1,
		value_2: 2,
	}
}

fn designspace_named_layer(axes: &str, jobs: &str) -> TestResult {
	let mut layered = Layered::new()?;
	if axes == "decreasing" {
		layered.decrease();
	} else if axes == "discrete" {
		layered.document.axes.push(style_axis());
		for (i, source) in layered.document.sources.iter_mut().enumerate() {
			source.design_location.insert(
				"Style".into(),
				LocationValue::Value(Number::Int(i64::from(i == 2))),
			);
		}
		// Each discrete subspace needs its own default master.
		let mut source = SourceDescriptor::new();
		source.path = layered.document.sources[0].path.clone();
		source
			.design_location
			.insert("Weight".into(), LocationValue::Value(Number::Int(100)));
		source
			.design_location
			.insert("Style".into(), LocationValue::Value(Number::Int(1)));
		layered.document.sources.push(source);
	}
	layered.write()?;
	let problems =
		interpolatable_main(&["--quiet", "--jobs", jobs, "--glyphs", "A", &layered.path])?
			.ok_or("no problems")?;
	assert_eq!(problems["A"][0], path_count_a());
	Ok(())
}

#[test]
fn test_designspace_named_layer() -> TestResult {
	for axes in ["continuous", "decreasing", "discrete"] {
		for jobs in ["1", "2"] {
			designspace_named_layer(axes, jobs)?;
		}
	}
	Ok(())
}

fn designspace_default_layer(layer: Option<&str>) -> TestResult {
	let mut layered = Layered::new()?;
	layered.document.sources[1].layer_name = layer.map(str::to_owned);
	layered.write()?;
	assert!(interpolatable_main(&["--quiet", &layered.path])?.is_none());
	Ok(())
}

#[test]
fn test_designspace_default_layer() -> TestResult {
	designspace_default_layer(None)?;
	designspace_default_layer(Some("public.default"))
}

#[test]
fn test_designspace_sparse_layer() -> TestResult {
	let layered = Layered::new()?;
	let args = ["--quiet", "--glyphs", "B", &layered.path];
	assert!(interpolatable_main(&args)?.is_none());
	let mut args2 = vec!["--ignore-missing"];
	args2.extend(args);
	assert!(interpolatable_main(&args2)?.is_none());
	Ok(())
}

fn designspace_missing_default_source(layer: Option<&str>, filter_names: bool) -> TestResult {
	// Completeness is required at the Designspace default, regardless of
	// which UFO layer it uses.
	let mut layered = Layered::new()?;
	let path = layered.tmp.join("Missing.ufo");
	let intermediate = layer == Some("intermediate");
	if intermediate {
		write_glyphs(&path, true, None, true, &[("A", 1, false)])?;
	}
	write_glyphs(
		&path,
		!intermediate,
		layer,
		!intermediate,
		&[("B", 1, false)],
	)?;
	layered.document.sources[0].set_path(Some(&path));
	layered.document.sources[0].layer_name = layer.map(str::to_owned);
	let name = match layer {
		None => "Missing".to_owned(),
		Some(layer) => format!("Missing ({layer})"),
	};
	let mut args: Vec<String> = ["--quiet", "--glyphs", "A"].map(String::from).to_vec();
	if filter_names {
		// Filtering out an earlier sparse source must keep the remaining
		// sources' sparse flags aligned with their glyph sets.
		write_glyphs(&path, false, Some("unused"), false, &[])?;
		layered
			.document
			.sources
			.insert(0, source(&path, Some("unused"), &[("Weight", 250)]));
		for accepted_name in [name.as_str(), "Regular (intermediate)", "Bold"] {
			args.extend(["--name".to_owned(), accepted_name.to_owned()]);
		}
	}
	layered.write()?;
	args.push(layered.path.clone());
	let args: Vec<&str> = args.iter().map(String::as_str).collect();
	let problems = interpolatable_main(&args)?.ok_or("no problems")?;
	let missing_problems: Vec<&Problem> = problems["A"]
		.iter()
		.filter(|p| matches!(p, Problem::Missing { .. }))
		.collect();
	assert_eq!(missing_problems, [&missing(&name, 0)[0]], "{layer:?}");
	let mut args2 = vec!["--ignore-missing"];
	args2.extend(&args);
	let problems = interpolatable_main(&args2)?.ok_or("no problems")?;
	assert!(
		!problems["A"]
			.iter()
			.any(|p| matches!(p, Problem::Missing { .. }))
	);
	Ok(())
}

#[test]
fn test_designspace_missing_default_source() -> TestResult {
	for layer in [
		None,
		Some("public.default"),
		Some("foreground"),
		Some("intermediate"),
	] {
		for filter_names in [false, true] {
			designspace_missing_default_source(layer, filter_names)?;
		}
	}
	Ok(())
}

fn designspace_sparse_source(layer: Option<&str>, axes: &str) -> TestResult {
	let mut layered = Layered::new()?;
	let path = layered.tmp.join("Medium.ufo");
	write_glyphs(&path, true, layer, true, &[("A", 1, false)])?;
	layered.document.sources[1].set_path(Some(&path));
	layered.document.sources[1].layer_name = layer.map(str::to_owned);
	// Put the sparse source first and the actual default last.
	let mut sources = std::mem::take(&mut layered.document.sources);
	let bold = sources.pop().ok_or("no source")?;
	let medium = sources.pop().ok_or("no source")?;
	let regular = sources.pop().ok_or("no source")?;
	let regular_path = regular.path.clone().unwrap_or_default();
	layered.document.sources = vec![medium, bold, regular];
	if axes == "decreasing" {
		layered.decrease();
	} else if axes == "discrete" {
		layered.document.axes.push(style_axis());
		for source in &mut layered.document.sources {
			source
				.design_location
				.insert("Style".into(), LocationValue::Value(Number::Int(1)));
		}
		layered.document.sources.push(source(
			&regular_path,
			None,
			&[("Weight", 100), ("Style", 0)],
		));
	}
	layered.write()?;
	assert!(interpolatable_main(&["--quiet", "--glyphs", "B", &layered.path])?.is_none());
	Ok(())
}

#[test]
fn test_designspace_sparse_source() -> TestResult {
	for layer in [None, Some("public.default"), Some("foreground")] {
		for axes in ["continuous", "decreasing", "discrete"] {
			designspace_sparse_source(layer, axes)?;
		}
	}
	Ok(())
}

#[test]
fn test_designspace_missing_discrete_default() -> TestResult {
	let mut layered = Layered::new()?;
	layered.document.axes.push(style_axis());
	// The named layer contains A but lacks B. At the continuous default
	// location it must still report B as missing, even in discrete subspace 1.
	let (regular, bold) = (layered.source_path(0), layered.source_path(2));
	layered.document.sources.push(source(
		&regular,
		Some("intermediate"),
		&[("Weight", 100), ("Style", 1)],
	));
	layered
		.document
		.sources
		.push(source(&bold, None, &[("Weight", 900), ("Style", 1)]));
	layered.write()?;
	let problems =
		interpolatable_main(&["--quiet", "--glyphs", "B", &layered.path])?.ok_or("no problems")?;
	assert_eq!(problems["B"], missing("Regular (intermediate)", 3));
	Ok(())
}

fn designspace_sparse_layer_comparison(
	extra_sparse_source: bool,
	empty_intermediate: bool,
	bold_contours: usize,
) -> TestResult {
	let mut layered = Layered::new()?;
	if empty_intermediate {
		write_glyphs(
			&layered.source_path(0),
			false,
			Some("intermediate"),
			false,
			&[("B", 0, false)],
		)?;
	}
	let last = layered.document.sources.len() - 1;
	write_glyphs(
		&layered.source_path(last),
		false,
		None,
		true,
		&[("B", bold_contours, false)],
	)?;
	if extra_sparse_source {
		let regular = layered.source_path(0);
		layered.document.sources.insert(
			2,
			source(&regular, Some("intermediate"), &[("Weight", 600)]),
		);
	}
	layered.write()?;
	let m = masters("Regular", "Bold", 0, layered.document.sources.len() - 1);
	let expected = if bold_contours == 1 {
		Problem::Nothing { masters: m }
	} else {
		Problem::PathCount {
			masters: m,
			value_1: 1,
			value_2: bold_contours,
		}
	};
	let problems = interpolatable_main(&["--quiet", "--show-all", "--glyphs", "B", &layered.path])?
		.ok_or("no problems")?;
	assert_eq!(problems["B"], [expected]);
	Ok(())
}

#[test]
fn test_designspace_sparse_layer_comparison() -> TestResult {
	for extra_sparse_source in [false, true] {
		for empty_intermediate in [false, true] {
			for bold_contours in [1, 2] {
				designspace_sparse_layer_comparison(
					extra_sparse_source,
					empty_intermediate,
					bold_contours,
				)?;
			}
		}
	}
	Ok(())
}

/// Makes the `intermediate` layer's `A` two open contours.
fn open_intermediate(layered: &Layered) -> TestResult {
	write_glyphs(
		&layered.source_path(0),
		false,
		Some("intermediate"),
		false,
		&[("A", 2, true)],
	)
}

#[test]
fn test_designspace_sparse_layer_open_path() -> TestResult {
	let layered = Layered::new()?;
	open_intermediate(&layered)?;
	let problems =
		interpolatable_main(&["--quiet", "--glyphs", "A", &layered.path])?.ok_or("no problems")?;
	let open: Vec<&Problem> = problems["A"]
		.iter()
		.filter(|p| matches!(p, Problem::OpenPath { .. }))
		.collect();
	let expected: Vec<Problem> = (0..2)
		.map(|i| Problem::OpenPath {
			master: "Regular (intermediate)".into(),
			master_idx: 1,
			contour: i,
		})
		.collect();
	assert_eq!(open, expected.iter().collect::<Vec<_>>());
	Ok(())
}

#[test]
fn test_designspace_missing_layer() -> TestResult {
	let mut layered = Layered::new()?;
	layered.document.sources[1].layer_name = Some("nonexistent".into());
	layered.write()?;
	match interpolatable_main(&["--quiet", &layered.path]) {
		Err(InterpolatableError::Ufo(e)) => assert!(e.to_string().contains("nonexistent"), "{e}"),
		other => panic!("{other:?}"),
	}
	Ok(())
}

#[test]
fn test_designspace_layer_name_filter() -> TestResult {
	for jobs in ["1", "2"] {
		let layered = Layered::new()?;
		assert!(
			interpolatable_main(&[
				"--quiet",
				"--jobs",
				jobs,
				"--name",
				"Regular",
				"--name",
				"Bold",
				&layered.path
			])?
			.is_none()
		);
		let problems = interpolatable_main(&[
			"--quiet",
			"--jobs",
			jobs,
			"--glyphs",
			"A",
			"--name",
			"Regular",
			"--name",
			"Regular (intermediate)",
			&layered.path,
		])?
		.ok_or("no problems")?;
		let Problem::PathCount { masters: m, .. } = &problems["A"][0] else {
			panic!("{problems:?}");
		};
		assert_eq!(m.master_2, "Regular (intermediate)");
	}
	Ok(())
}

/// The output of `main(args)`.
fn output_of(args: &[&str]) -> TestResult<(Option<Problems>, String)> {
	let mut out = Vec::new();
	let problems = run(args, &mut out)?;
	Ok((problems, String::from_utf8(out)?))
}

#[test]
fn test_show_graph() -> TestResult {
	// `--show-graph` exits before checking glyphs; fontoxide cannot replace
	// `test_gen`, so this only checks the output.
	let expected = "[0] Regular (normalized: default)\n\
		└── [1] Regular (intermediate) (normalized: Weight=0.375)\n    \
		└── [2] Bold (normalized: Weight=1.0)\n";
	for output_file in [false, true] {
		let layered = Layered::new()?;
		let mut args = vec!["--show-graph", "--jobs", "2", &layered.path];
		let path = layered.tmp.path().join("graphs").join("masters.txt");
		let path = path.to_string_lossy().into_owned();
		if output_file {
			args.extend(["--output", &path]);
		}
		let (problems, out) = output_of(&args)?;
		assert!(problems.is_none());
		if output_file {
			assert_eq!(out, "");
			assert_eq!(std::fs::read_to_string(&path)?, expected);
		} else {
			assert_eq!(out, expected);
		}
	}
	Ok(())
}

#[test]
fn test_show_graph_name_filter() -> TestResult {
	let layered = Layered::new()?;
	let (problems, out) = output_of(&[
		"--show-graph",
		"--name",
		"Regular",
		"--name",
		"Bold",
		&layered.path,
	])?;
	assert!(problems.is_none());
	assert_eq!(
		out,
		"[0] Regular (normalized: default)\n└── [1] Bold (normalized: Weight=1.0)\n"
	);
	Ok(())
}

#[test]
fn test_print_master_tree_branches_and_roots() -> TestResult {
	let mut out = Vec::new();
	let names: Vec<String> = ["Regular", "Medium", "Wide", "Bold", "Italic", "Bold Italic"]
		.map(String::from)
		.to_vec();
	print_master_tree(
		&[None, Some(0), Some(0), Some(1), None, Some(4)],
		&[0, 4, 1, 2, 5, 3],
		&names,
		&[],
		&BTreeSet::new(),
		&mut out,
	)?;
	assert_eq!(
		String::from_utf8(out)?,
		"[0] Regular\n\
		├── [1] Medium\n\
		│   └── [3] Bold\n\
		└── [2] Wide\n\
		[4] Italic\n\
		└── [5] Bold Italic\n"
	);
	Ok(())
}

/// A glyph set of recordings, where a glyph may be missing (`None`).
struct Recordings(Vec<(String, Option<RecordingPen>)>);

impl fontoxide_pens::GlyphSet for Recordings {
	fn draw_glyph(
		&self,
		glyph_name: &str,
		pen: &mut dyn fontoxide_pens::Pen,
	) -> fontoxide_pens::Result<bool> {
		match self.0.iter().find(|(n, _)| n == glyph_name) {
			Some((_, Some(recording))) => {
				recording.replay(pen)?;
				Ok(true)
			}
			_ => Ok(false),
		}
	}

	fn contains(&self, glyph_name: &str) -> bool {
		self.0.iter().any(|(n, g)| n == glyph_name && g.is_some())
	}
}

impl InterpolatableGlyphSet for Recordings {
	fn glyph_names(&self) -> Vec<String> {
		self.0.iter().map(|(n, _)| n.clone()).collect()
	}
}

/// `count` squares.
fn squares(count: usize) -> RecordingPen {
	use fontoxide_pens::Pen as _;
	let mut pen = RecordingPen::new();
	for i in 0..count {
		let y = (i * 300) as f64;
		let _ = pen.move_to((0.0, y));
		let _ = pen.line_to((200.0, y));
		let _ = pen.line_to((200.0, y + 200.0));
		let _ = pen.line_to((0.0, y + 200.0));
		let _ = pen.close_path();
	}
	pen
}

#[test]
fn test_progress_callback_after_each_glyph() -> TestResult {
	let glyph_sets = [
		Recordings(vec![
			("A".into(), Some(squares(1))),
			("sparse".into(), None),
			("empty".into(), Some(squares(0))),
		]),
		Recordings(vec![
			("A".into(), Some(squares(2))),
			("sparse".into(), Some(squares(1))),
			("empty".into(), Some(squares(0))),
		]),
	];
	let sets: Vec<&dyn InterpolatableGlyphSet> = glyph_sets
		.iter()
		.map(|g| g as &dyn InterpolatableGlyphSet)
		.collect();
	let glyphs: Vec<String> = ["A", "sparse", "empty"].map(String::from).to_vec();
	let completed = std::cell::RefCell::new(Vec::<String>::new());
	let mut problems = Vec::new();
	let mut progress = |glyph: &str| completed.borrow_mut().push(glyph.to_owned());
	test_gen_with(
		&sets,
		Some(&glyphs),
		None,
		&TestOptions::default(),
		TestHooks {
			progress: Some(&mut progress),
			midpoint: None,
		},
		&mut |_, problem| {
			if problems.is_empty() {
				assert!(completed.borrow().is_empty());
			}
			problems.push(problem);
			Ok(())
		},
	)?;
	assert_eq!(problems.len(), 1);
	assert!(matches!(problems[0], Problem::PathCount { .. }));
	assert_eq!(*completed.borrow(), glyphs);
	Ok(())
}

/// `test_progress_terminal_only`: standard error is not a terminal in the
/// tests, so `--progress` must not change the output (the terminal cases
/// cannot be reproduced).
#[test]
fn test_progress_terminal_only() -> TestResult {
	let layered = Layered::new()?;
	for quiet in [false, true] {
		let mut args = vec!["--json", "--glyphs", "A B", &layered.path];
		if quiet {
			args.push("--quiet");
		}
		let (problems, out) = output_of(&args)?;
		args.push("--progress");
		let (problems2, out2) = output_of(&args)?;
		assert_eq!(problems, problems2);
		assert_eq!(out, out2);
		if quiet {
			assert_eq!(out, "");
		} else {
			assert_eq!(
				out,
				problems_to_json(&problems.ok_or("no problems")?) + "\n"
			);
		}
	}
	Ok(())
}

fn parallel_designspace(kind: &str) -> TestResult {
	let layered = Layered::new()?;
	if kind == "missing" {
		delete_glyph(&layered.source_path(0), "A")?;
	} else if kind == "open_path" {
		open_intermediate(&layered)?;
	}
	let args = ["--json", "--show-all", "--glyphs", "B A", &layered.path];
	let (expected, serial_output) = output_of(&args)?;
	let expected = expected.ok_or("no problems")?;
	assert!(expected["A"].iter().any(|p| p.kind().as_str() == kind));
	let mut parallel = vec!["--jobs", "2"];
	parallel.extend(args);
	let (actual, output) = output_of(&parallel)?;
	let actual = actual.ok_or("no problems")?;
	assert_eq!(actual, expected);
	assert_eq!(output, serial_output);
	assert!(actual.keys().eq(expected.keys()));
	assert!(serial_output.starts_with("{\"B\": "));
	Ok(())
}

#[test]
fn test_parallel_designspace() -> TestResult {
	// fontoxide's workers are threads: the start methods do not apply.
	for kind in ["path_count", "missing", "open_path"] {
		parallel_designspace(kind)?;
	}
	Ok(())
}

#[test]
fn test_parallel_variable_font() -> TestResult {
	let tmp = TempDir::new()?;
	for (source, suffix) in [
		("MutatorSans_All_Variable.ttx", ".ttf"),
		(
			"variable_ttx_interpolatable_cff2/interpolatable-test.ttx",
			".otf",
		),
	] {
		let mut font = Font::new();
		font.recalc_bboxes = false;
		font.recalc_timestamp = false;
		font.import_ttx(&std::fs::read_to_string(test_input(&[source]))?)?;
		let path = tmp.join(&format!("font{suffix}"));
		std::fs::write(&path, font.write(&WriteOptions::default())?)?;
		let args = ["--json", "--show-all", &path];
		let (expected, serial_output) = output_of(&args)?;
		let (actual, output) = output_of(&["-j", "2", "--json", "--show-all", &path])?;
		assert_eq!(actual, expected);
		assert_eq!(output, serial_output);
		if suffix == ".otf" {
			let expected = expected.ok_or("no problems")?;
			assert!(expected["uni0408"].iter().any(|p| matches!(
				p,
				Problem::Underweight {
					actual_midpoint: true,
					..
				} | Problem::Kink {
					actual_midpoint: true,
					..
				}
			)));
		}
	}
	Ok(())
}

#[test]
fn test_parallel_worker_error() -> TestResult {
	// Tolerance is validated by test_gen, after input preparation succeeds.
	let layered = Layered::new()?;
	let result = interpolatable_main(&["--jobs", "2", "--tolerance", "-1", &layered.path]);
	assert!(
		matches!(result, Err(InterpolatableError::Assertion(_))),
		"{result:?}"
	);
	Ok(())
}

#[test]
fn test_jobs_all_cpus() -> TestResult {
	let layered = Layered::new()?;
	let args = ["--quiet", "--show-all", &layered.path];
	assert_eq!(
		interpolatable_main(&["--jobs", "0", "--quiet", "--show-all", &layered.path])?,
		interpolatable_main(&args)?
	);
	Ok(())
}

#[test]
fn test_jobs_negative() {
	match interpolatable_main(&["--jobs", "-1", "font.ttf"]) {
		Err(InterpolatableError::Usage(message)) => {
			assert!(
				message.contains("--jobs must be zero or greater"),
				"{message}"
			);
		}
		other => panic!("{other:?}"),
	}
}

#[test]
fn test_show_graph_progress() -> TestResult {
	// Standard error is not a terminal in the tests: only the graph is checked.
	let tmp = TempDir::new()?;
	for (source, suffix) in [
		("MutatorSans_All_Variable.ttx", ".ttf"),
		(
			"variable_ttx_interpolatable_cff2/interpolatable-test.ttx",
			".otf",
		),
	] {
		let mut font = Font::new();
		font.recalc_bboxes = false;
		font.recalc_timestamp = false;
		font.import_ttx(&std::fs::read_to_string(test_input(&[source]))?)?;
		let path = tmp.join(&format!("font{suffix}"));
		std::fs::write(&path, font.write(&WriteOptions::default())?)?;
		let (problems, out) = output_of(&["--show-graph", "--progress", &path])?;
		assert!(problems.is_none());
		assert!(out.contains("[0]"));
		assert!(!out.contains("Finding masters:"));
	}
	Ok(())
}

fn loc(items: &[(&str, f64)]) -> Location {
	items.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect()
}

#[test]
fn test_find_parents_and_order() -> TestResult {
	type Case = (
		Vec<Location>,
		Vec<&'static str>,
		Vec<Option<usize>>,
		Vec<usize>,
	);
	let cases: Vec<Case> = vec![
		(
			vec![loc(&[]), loc(&[("wght", 0.5)]), loc(&[("wght", 1.0)])],
			vec![],
			vec![None, Some(0), Some(1)],
			vec![0, 1, 2],
		),
		(
			vec![loc(&[("wght", 1.0)]), loc(&[]), loc(&[("wght", 0.5)])],
			vec![],
			vec![Some(2), None, Some(1)],
			vec![1, 2, 0],
		),
		(
			vec![
				loc(&[]),
				loc(&[("wght", 1.0)]),
				loc(&[("wdth", 2.0)]),
				loc(&[("wght", 1.0), ("wdth", 2.0)]),
			],
			vec![],
			vec![None, Some(0), Some(0), Some(2)],
			vec![0, 1, 2, 3],
		),
		(
			vec![
				loc(&[("ital", 0.0)]),
				loc(&[("ital", 0.0), ("wght", 0.5)]),
				loc(&[("ital", 1.0)]),
				loc(&[("ital", 1.0), ("wght", 0.5)]),
			],
			vec!["ital"],
			vec![None, Some(0), None, Some(2)],
			vec![0, 2, 1, 3],
		),
		// incomparable-axis-sets
		(
			vec![
				loc(&[]),
				loc(&[("wght", 1.0), ("wdth", 0.1)]),
				loc(&[("wght", 1.0), ("opsz", 0.1)]),
			],
			vec![],
			vec![None, Some(0), Some(0)],
			vec![0, 1, 2],
		),
		// explicit-zero-coordinates
		(
			vec![
				loc(&[("wght", 0.0), ("wdth", 0.0), ("opsz", 0.0)]),
				loc(&[("wght", 1.0), ("wdth", 0.1), ("opsz", 0.0)]),
				loc(&[("wght", 1.0), ("wdth", 0.0), ("opsz", 0.1)]),
			],
			vec![],
			vec![None, Some(0), Some(0)],
			vec![0, 1, 2],
		),
		// fewer-coordinate-changes-before-distance
		(
			vec![
				loc(&[]),
				loc(&[("wght", 1.0)]),
				loc(&[("wght", 0.95), ("wdth", 0.95)]),
				loc(&[("wght", 1.0), ("wdth", 1.0)]),
			],
			vec![],
			vec![None, Some(0), Some(3), Some(1)],
			vec![0, 1, 3, 2],
		),
		// subset-with-different-values
		(
			vec![
				loc(&[]),
				loc(&[("wght", 0.5)]),
				loc(&[("wght", 1.0), ("wdth", 1.0)]),
			],
			vec![],
			vec![None, Some(0), Some(1)],
			vec![0, 1, 2],
		),
		// axis-subsets-in-discrete-subspaces
		(
			vec![
				loc(&[("ital", 0.0)]),
				loc(&[("ital", 0.0), ("wght", 1.0), ("wdth", 0.1)]),
				loc(&[("ital", 0.0), ("wght", 1.0), ("opsz", 0.1)]),
				loc(&[("ital", 1.0)]),
				loc(&[("ital", 1.0), ("wght", 1.0), ("wdth", 0.1)]),
				loc(&[("ital", 1.0), ("wght", 1.0), ("opsz", 0.1)]),
			],
			vec!["ital"],
			vec![None, Some(0), Some(0), None, Some(3), Some(3)],
			vec![0, 3, 1, 2, 4, 5],
		),
		// nearby-masters
		(
			vec![
				loc(&[]),
				loc(&[("wght", 1.0 / 16384.0)]),
				loc(&[("wght", 2.0 / 16384.0)]),
			],
			vec![],
			vec![None, Some(0), Some(1)],
			vec![0, 1, 2],
		),
		// duplicate-defaults
		(
			vec![loc(&[]), loc(&[]), loc(&[("wght", 1.0)])],
			vec![],
			vec![None, None, Some(0)],
			vec![0, 1, 2],
		),
		// duplicate-nondefault-locations
		(
			vec![loc(&[]), loc(&[("wght", 1.0)]), loc(&[("wght", 1.0)])],
			vec![],
			vec![None, Some(0), Some(1)],
			vec![0, 1, 2],
		),
	];
	for (locations, discrete_axes, parents, order) in cases {
		let discrete: BTreeSet<String> = discrete_axes.iter().map(|s| (*s).to_owned()).collect();
		let (actual_parents, actual_order) =
			find_parents_and_order(locations.len(), Some(&locations), &discrete)?;
		assert_eq!(actual_parents, parents, "{locations:?}");
		assert_eq!(actual_order, order, "{locations:?}");
	}
	Ok(())
}

#[test]
fn test_find_parents_and_order_without_locations() -> TestResult {
	let (parents, order) = find_parents_and_order(3, None, &BTreeSet::new())?;
	assert_eq!(parents, [None, Some(0), Some(1)]);
	assert_eq!(order, [0, 1, 2]);
	Ok(())
}

// ------------------------------------------------------------------------
// Beyond the upstream tests: complete reports, and the SciPy routine.

/// The font of `test_gvar_midpoint_corrected_by_off_axis_master`, whose
/// findings are confirmed at the actual midpoints.
#[test]
fn report_of_midpoint() -> TestResult {
	let tmp = TempDir::new()?;
	let (_, path) = compile_font(&synthetic("Midpoint.ttx"), ".ttf", tmp.path())?;
	check_case("midpoint", &[path])
}

/// An `avar` version 2 font: its masters are named by their normalized
/// locations, and by the input locations that reach them.
#[test]
fn report_of_avar2() -> TestResult {
	let path = Path::new(DATA)
		.join("../../ttLib/tables/data/Amstelvar-avar2.subset.ttf")
		.to_string_lossy()
		.into_owned();
	check_case("avar2", &[path])
}

#[test]
fn reports_of_other_ttf_masters() -> TestResult {
	let tmp = TempDir::new()?;
	let ttx_dir = test_input(&["master_ttx_interpolatable_ttf"]);
	for prefix in [
		"TestFamily-",
		"TestFamily3-",
		"TestFamily4-",
		"InconsistentUseMyMetrics-",
	] {
		let paths = compile_all(&ttx_dir, prefix, ".ttf", tmp.path())?;
		check_case(&format!("ttf_{}", prefix.trim_end_matches('-')), &paths)?;
	}
	Ok(())
}

#[test]
fn reports_of_other_ufo_masters() -> TestResult {
	let dir = test_input(&["master_ufo"]);
	for prefix in ["TestFamily-", "TestFamily3-", "TestFamily4-"] {
		let paths = file_list(&dir, ".ufo", prefix)?;
		check_case(&format!("ufo_{}", prefix.trim_end_matches('-')), &paths)?;
	}
	Ok(())
}

#[test]
fn report_of_mutator_iup() -> TestResult {
	let tmp = TempDir::new()?;
	let (_, path) = compile_font(
		&test_input(&["master_ttx_varfont_ttf", "Mutator_IUP.ttx"]),
		".ttf",
		tmp.path(),
	)?;
	check_case("vf_Mutator_IUP", &[path])
}

fn synthetic(name: &str) -> String {
	Path::new(FIXTURES)
		.join("synthetic")
		.join(name)
		.to_string_lossy()
		.into_owned()
}

#[test]
fn reports_of_synthetic_binary_masters() -> TestResult {
	let tmp = TempDir::new()?;
	for (kind, suffix) in [("TTF", ".ttf"), ("OTF", ".otf")] {
		let paths: Vec<String> = (0..3)
			.map(|m| {
				compile_font(
					&synthetic(&format!("Synthetic{kind}-Master{m}.ttx")),
					suffix,
					tmp.path(),
				)
			})
			.map(|r| r.map(|(_, p)| p))
			.collect::<TestResult<_>>()?;
		let kind = kind.to_lowercase();
		check_case(&format!("synthetic_{kind}"), &paths)?;
		check_case(
			&format!("synthetic_{kind}_reordered"),
			&[paths[2].clone(), paths[0].clone(), paths[1].clone()],
		)?;
	}
	Ok(())
}

#[test]
fn reports_of_synthetic_ufo_masters() -> TestResult {
	let paths: Vec<String> = (0..3)
		.map(|m| synthetic(&format!("SyntheticUFO-Master{m}.ufo")))
		.collect();
	check_case("synthetic_ufo", &paths)
}

/// LENIENT(L40): fontTools fails with a `TypeError` when a glyph of several
/// contours has an open contour.
#[test]
fn reports_of_open_contours() -> TestResult {
	let paths: Vec<String> = (0..3)
		.map(|m| synthetic(&format!("SyntheticOpen-Master{m}.ufo")))
		.collect();
	check_case_with(
		"synthetic_open",
		&paths,
		&["--glyphs\topen.1", "--glyphs\topen.2"],
	)
}

/// Reads the rows of a matrix, then the last field.
fn parse_matrix_line(line: &str) -> TestResult<(Vec<Vec<f64>>, String)> {
	let mut fields: Vec<&str> = line.split(" | ").collect();
	let last = fields.pop().ok_or("empty line")?.trim().to_owned();
	let rows = fields
		.iter()
		.map(|row| {
			row.split(' ')
				.map(str::parse::<f64>)
				.collect::<Result<Vec<_>, _>>()
		})
		.collect::<Result<Vec<_>, _>>()?;
	Ok((rows, last))
}

#[test]
fn linear_sum_assignment_matches_scipy() -> TestResult {
	let text = std::fs::read_to_string(Path::new(FIXTURES).join("lsap.txt"))?;
	for line in text.lines().filter(|l| !l.is_empty()) {
		let (cost, cols) = parse_matrix_line(line)?;
		let expected: Vec<usize> = cols.split(' ').map(str::parse).collect::<Result<_, _>>()?;
		assert_eq!(linear_sum_assignment(&cost)?, expected, "{line}");
	}
	Ok(())
}

/// Compares the reports of fontoxide and fontTools on other fonts, and times
/// them: `FONTOXIDE_INTERPOLATABLE_FONTS` lists the fonts (separated by `;`),
/// and `FONTOXIDE_INTERPOLATABLE_REFERENCE` is a folder with the text and JSON
/// reports of fontTools (with SciPy) as `<font stem>.txt` and `.json`.
#[test]
#[ignore = "needs fonts and reference reports"]
fn reports_of_other_fonts() -> TestResult {
	let (Ok(fonts), Ok(reference)) = (
		std::env::var("FONTOXIDE_INTERPOLATABLE_FONTS"),
		std::env::var("FONTOXIDE_INTERPOLATABLE_REFERENCE"),
	) else {
		return Ok(());
	};
	for font in fonts.split(';').filter(|f| !f.is_empty()) {
		let stem = Path::new(font)
			.file_stem()
			.map(|s| s.to_string_lossy().into_owned())
			.unwrap_or_default();
		for (ext, args) in [("txt", vec![]), ("json", vec!["--json"])] {
			let expected =
				std::fs::read_to_string(Path::new(&reference).join(format!("{stem}.{ext}")))?;
			let mut all = args.clone();
			all.push(font);
			let mut out = Vec::new();
			let start = std::time::Instant::now();
			run(&all, &mut out)?;
			eprintln!("{stem} {ext}: {:.2?}", start.elapsed());
			assert_eq!(
				String::from_utf8(out)?,
				expected.replace("\r\n", "\n"),
				"{stem}.{ext}"
			);
		}
	}
	Ok(())
}
