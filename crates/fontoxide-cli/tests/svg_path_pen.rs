//! `Tests/pens/svgPathPen_test.py`: the test of `main`, which is
//! [`fontoxide_cli::svg_path_pen`] (the other tests are in `fontoxide-pens`).

use std::path::PathBuf;

use fontoxide_cli::svg_path_pen::run;
use fontoxide_ttlib::Font;
use fontoxide_ttlib::beyond64k::{ConvertOptions, upper_tables};

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn test_main_beyond64k_hhea() -> TestResult {
	let data_dir =
		PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../upstream/fonttools/Tests/ttLib/data");
	let mut font = Font::new();
	font.import_ttx_file(data_dir.join("TestTTF-Regular.ttx"))?;
	upper_tables(&mut font, &ConvertOptions::default())?;

	let tmp_path =
		std::env::temp_dir().join(format!("fontoxide-cli-svg-path-pen-{}", std::process::id()));
	std::fs::create_dir_all(&tmp_path)?;
	let font_path = tmp_path.join("TestTTF-Regular.ttf");
	std::fs::write(&font_path, font.write(&Default::default())?)?;

	let mut out = Vec::new();
	let result = run(
		&[&font_path.to_string_lossy(), "--glyphs", "period"],
		&mut out,
	);
	let _ = std::fs::remove_dir_all(&tmp_path);
	assert_eq!(result?, 0);

	let output = String::from_utf8(out)?;
	assert!(output.contains("<svg "), "{output}");
	assert!(output.contains("<path "), "{output}");
	Ok(())
}

#[test]
fn test_number_precision_geometry() -> TestResult {
	use fontoxide::pens::Pen;
	use fontoxide::pens::bounds_pen::BoundsPen;
	use fontoxide::pens::svg_path_pen::SvgPathPen;
	use fontoxide::svglib::parse_path;

	type Ntos = Option<fn(f64) -> String>;
	let cases: [(Ntos, Option<i64>, [f64; 4]); 4] = [
		(None, None, [1.234567, 2.345678, 3.456789, 4.567891]),
		(None, Some(2), [1.23, 2.35, 3.46, 4.57]),
		(None, Some(0), [1.0, 2.0, 3.0, 5.0]),
		(
			Some(|value| format!("{value:.4}")),
			Some(2),
			[1.2346, 2.3457, 3.4568, 4.5679],
		),
	];
	for (ntos, precision, expected_bounds) in cases {
		let mut pen = SvgPathPen::new_svg_path_with_precision(None, ntos, precision);
		pen.move_to((1.234567, 2.345678))?;
		pen.line_to((3.456789, 4.567891))?;
		pen.end_path()?;
		let mut bounds = BoundsPen::new_bounds(None);
		parse_path(&pen.get_commands(), &mut bounds, (0.0, 0.0))?;

		assert_eq!(bounds.bounds(), Some(expected_bounds), "{precision:?}");
	}
	Ok(())
}
