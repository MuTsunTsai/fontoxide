//! `Tests/diff/diff_test.py`.

use std::path::{Path, PathBuf};

use fontoxide_ttlib::tables::Head;
use fontoxide_ttlib::{Font, TtCollection, WriteOptions};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// A unique temporary directory (`tmp_path`).
fn tmp_path(name: &str) -> PathBuf {
	use std::sync::atomic::{AtomicUsize, Ordering};
	static COUNTER: AtomicUsize = AtomicUsize::new(0);
	let n = COUNTER.fetch_add(1, Ordering::Relaxed);
	let dir = std::env::temp_dir().join(format!(
		"fontoxide-diff-test-{name}-{}-{n}",
		std::process::id()
	));
	let _ = std::fs::remove_dir_all(&dir);
	std::fs::create_dir_all(&dir).expect("temporary directory");
	dir
}

/// `_load_font`.
fn load_font() -> fontoxide_ttlib::Result<Font> {
	let mut font = Font::new();
	font.import_ttx_file(
		Path::new(env!("CARGO_MANIFEST_DIR"))
			.join("../../upstream/fonttools/Tests/ttLib/data/TestTTF-Regular.ttx"),
	)?;
	Ok(font)
}

/// `font_paths`: two fonts that only differ in the `head` table.
fn font_paths(name: &str) -> Result<(String, String), Box<dyn std::error::Error>> {
	let dir = tmp_path(name);
	let path1 = dir.join("font1.ttf");
	let path2 = dir.join("font2.ttf");
	let mut font = load_font()?;
	std::fs::write(&path1, font.write(&WriteOptions::default())?)?;
	let mut font = load_font()?;
	font.require::<Head>()?.font_revision = 2.0;
	std::fs::write(&path2, font.write(&WriteOptions::default())?)?;
	Ok((
		path1.to_string_lossy().into_owned(),
		path2.to_string_lossy().into_owned(),
	))
}

/// `collection_path`.
fn collection_path(name: &str) -> Result<String, Box<dyn std::error::Error>> {
	let path = tmp_path(name).join("collection.ttc");
	let mut coll = TtCollection {
		fonts: vec![load_font()?, load_font()?],
		legacy_fonts: None,
		dsig: None,
	};
	std::fs::write(&path, coll.write(true)?)?;
	Ok(path.to_string_lossy().into_owned())
}

/// `run`, returning the exit code and what it wrote to standard output and
/// standard error.
fn run(args: &[&str]) -> Result<(i32, String, String), Box<dyn std::error::Error>> {
	let mut out = Vec::new();
	let mut err = Vec::new();
	let code = fontoxide_diff::run(args, &mut out, &mut err)?;
	Ok((code, String::from_utf8(out)?, String::from_utf8(err)?))
}

#[test]
fn test_diff() -> TestResult {
	let (p1, p2) = font_paths("diff")?;
	let (code, out, _) = run(&["--diff", "", &p1, &p2])?;
	assert_eq!(code, 1);
	assert!(out.contains("fontRevision"));
	Ok(())
}

#[test]
fn test_diff_color_auto_not_a_tty() -> TestResult {
	// The output of `run` is not a TTY.
	let (p1, p2) = font_paths("color_auto")?;
	let (code, out, _) = run(&["--diff", "", "--color", "auto", &p1, &p2])?;
	assert_eq!(code, 1);
	assert!(out.contains("fontRevision"));
	assert!(!out.contains("\x1b["));
	Ok(())
}

#[test]
fn test_diff_color_always() -> TestResult {
	let (p1, p2) = font_paths("color_always")?;
	let (code, out, _) = run(&["--diff", "", "--color", "always", &p1, &p2])?;
	assert_eq!(code, 1);
	assert!(out.contains("\x1b["));
	Ok(())
}

#[test]
fn test_diff_include_only_identical_tables() -> TestResult {
	let (p1, p2) = font_paths("only_identical")?;
	let (code, out, _) = run(&["--diff", "", "-t", "OS/2", "cmap", "--", &p1, &p2])?;
	assert_eq!(code, 0);
	assert_eq!(out, "");
	Ok(())
}

#[test]
fn test_diff_include_some_identical_tables() -> TestResult {
	let (p1, p2) = font_paths("some_identical")?;
	let (code, out, _) = run(&["--diff", "", "-t", "OS/2", "head", "--", &p1, &p2])?;
	assert_eq!(code, 1);
	assert!(out.contains("fontRevision"));
	assert!(!out.contains("<OS_2>"));
	Ok(())
}

#[test]
fn test_diff_collection_without_font_number() -> TestResult {
	let path = collection_path("collection")?;
	for summary in [false, true] {
		let args: &[&str] = if summary { &["-l"] } else { &[] };
		let mut argv = args.to_vec();
		argv.extend([path.as_str(), path.as_str()]);
		let (code, _, err) = run(&argv)?;
		assert_eq!(code, 2);
		assert!(err.starts_with("[*] ERROR: specify a font number"), "{err}");
		let mut argv = args.to_vec();
		argv.extend(["--y1", "0", "--y2", "1", path.as_str(), path.as_str()]);
		let (code, _, _) = run(&argv)?;
		assert_eq!(code, 0);
	}
	Ok(())
}
