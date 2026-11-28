//! The command lines of `fontTools.varLib.avar.build`, `.unbuild`, `.map`,
//! `.reverse`, `.roundtrip`, `.analyze` and `.reachability` (their `main`).
//! `varLib.avar.plot` draws with matplotlib and is not ported.

use std::io::Write;

use fontoxide_designspacelib::DesignSpaceDocument;
use fontoxide_misc::argparse::{Argument, Command, Nargs, Ty, parse_int};
use fontoxide_misc::cli_tools::make_output_file_name;
use fontoxide_misc::fixed_tools::float_to_fixed_to_str;
use fontoxide_misc::py::{float_repr, format_g_lower, parse_float as py_parse_float, str_repr};
use fontoxide_misc::round_tools::nearest_multiple_shortest_repr;
use fontoxide_ttlib::tables::Fvar;
use fontoxide_ttlib::tables::json::{DumpOptions, JsonValue, dumps};
use fontoxide_ttlib::{Font, ReadOptions, Tag, WriteOptions};

use super::reverse::{self, ReverseOptions};
use super::{analyze, build, map, reachability, roundtrip, unbuild};
use crate::errors::{Result, VarLibError};
use crate::models::DictLocation;

const BUILD_HELP: &str = "\
usage: fonttools varLib.avar.build [-h] [-o OUTPUT_FILE] [-v]
                                   varfont.ttf family.designspace

Add `avar` table from designspace file to variable font.

positional arguments:
  varfont.ttf           Variable-font file.
  family.designspace    Designspace file.

options:
  -h, --help            show this help message and exit
  -o, --output-file OUTPUT_FILE
                        Output font file name.
  -v, --verbose         Run more verbosely.
";

const BUILD: Command = Command {
	prog: "fonttools varLib.avar.build",
	module: "varLib.avar.build",
	help: BUILD_HELP,
	arguments: &[
		Argument::help(),
		Argument::positional("varfont.ttf"),
		Argument::positional("family.designspace"),
		Argument::option(&["-o", "--output-file"]),
		Argument::flag(&["-v", "--verbose"]),
	],
	required_groups: &[],
};

const UNBUILD_HELP: &str = "\
usage: fonttools varLib.avar.unbuild [-h] varfont.ttf

Print `avar` table as a designspace snippet.

positional arguments:
  varfont.ttf  Variable-font file.

options:
  -h, --help   show this help message and exit
";

const UNBUILD: Command = Command {
	prog: "fonttools varLib.avar.unbuild",
	module: "varLib.avar.unbuild",
	help: UNBUILD_HELP,
	arguments: &[Argument::help(), Argument::positional("varfont.ttf")],
	required_groups: &[],
};

/// `fontTools.varLib.avar.build.main`: adds an `avar` table from a designspace
/// file to a variable font, saving it to `-o` or `<font>.avar.<ext>`. Returns
/// the exit code.
///
/// `-v` is accepted; logging is up to the caller's `log` implementation.
pub fn build_main(args: &[&str]) -> Result<i32> {
	build_run(
		args,
		&mut std::io::stdout().lock(),
		&mut std::io::stderr().lock(),
	)
}

/// [`build_main`], writing the help to `out` and the usage errors to `err`.
pub fn build_run(args: &[&str], out: &mut dyn Write, err: &mut dyn Write) -> Result<i32> {
	let options = match BUILD.parse_args(args, out, err)? {
		Ok(options) => options,
		Err(code) => return Ok(code),
	};
	let font_path = options.str("varfont.ttf").unwrap_or_default();
	let designspace_path = options.str("family.designspace").unwrap_or_default();

	let mut font = Font::read(std::fs::read(font_path)?, ReadOptions::default())?;
	let mut designspace = DesignSpaceDocument::from_file(designspace_path)?;
	build(&mut font, &mut designspace)?;

	let outfile = match options.str("--output-file") {
		None => make_output_file_name(font_path, None, None, true, ".avar"),
		Some(outfile) => outfile.to_owned(),
	};
	if !outfile.is_empty() {
		log::info!("Saving {outfile}");
		std::fs::write(&outfile, font.write(&WriteOptions::default())?)?;
	}
	Ok(0)
}

/// `fontTools.varLib.avar.unbuild.main`: prints the `avar` table of a variable
/// font as a designspace snippet. Returns the exit code: 1 if the font is not
/// variable.
pub fn unbuild_main(args: &[&str]) -> Result<i32> {
	unbuild_run(
		args,
		&mut std::io::stdout().lock(),
		&mut std::io::stderr().lock(),
	)
}

/// [`unbuild_main`], writing the snippet and the help to `out`, and the errors
/// to `err`.
pub fn unbuild_run(args: &[&str], out: &mut dyn Write, err: &mut dyn Write) -> Result<i32> {
	let options = match UNBUILD.parse_args(args, out, err)? {
		Ok(options) => options,
		Err(code) => return Ok(code),
	};
	let font_path = options.str("varfont.ttf").unwrap_or_default();
	let mut font = Font::read(std::fs::read(font_path)?, ReadOptions::default())?;
	if !font.contains(Tag::new(b"fvar")) {
		writeln!(err, "Not a variable font.")?;
		return Ok(1);
	}
	out.write_all(unbuild(&mut font)?.as_bytes())?;
	Ok(0)
}

const MAP_HELP: &str = "\
usage: fonttools varLib.avar.map [-h] [-f] [-i] [-o]
                                 varfont.ttf [[AXIS=value...] ...]

Map variation coordinates through the `avar` table. To invert the mapping, see
`fonttools varLib.avar.reverse`.

positional arguments:
  varfont.ttf      Variable-font file.
  [AXIS=value...]  Coordinates to map, e.g. 'wght=700 wdth=75'. Omit
                   coordinates to map the default location.

options:
  -h, --help       show this help message and exit
  -f               Do not omit axes at default location.
  -i               Input coordinates are normalized (-1..1).
  -o               Output coordinates as normalized (-1..1).
";

const COORDS: &str = "[AXIS=value...]";

const MAP: Command = Command {
	prog: "fonttools varLib.avar.map",
	module: "varLib.avar.map",
	help: MAP_HELP,
	arguments: &[
		Argument::help(),
		Argument::positional("varfont.ttf"),
		Argument::positional(COORDS).nargs(Nargs::ZeroOrMore),
		Argument::flag(&["-f"]),
		Argument::flag(&["-i"]),
		Argument::flag(&["-o"]),
	],
	required_groups: &[],
};

const REVERSE_HELP: &str = "\
usage: fonttools varLib.avar.reverse [-h] [-f] [-i] [-o] [--pin AXIS[=value]]
                                     [--vary AXIS[,AXIS...]] [--show-error]
                                     varfont.ttf [[AXIS=value...] ...]

Find pre-fvar inputs for post-avar targets (requires scipy).

positional arguments:
  varfont.ttf           Variable-font file.
  [AXIS=value...]       Post-avar targets, e.g. 'wght=0.6 wdth=-0.2'. Omit for
                        the default location. An omitted free axis targets
                        normalized zero.

options:
  -h, --help            show this help message and exit
  -f                    Do not omit axes at default location.
  -i                    Target coordinates are normalized (-1..1).
  -o                    Output coordinates as normalized (-1..1).
  --pin AXIS[=value]    Fix an input axis in pre-fvar units; omit the value to
                        pin at its fvar default. Repeat or comma-separate for
                        more axes.
  --vary AXIS[,AXIS...]
                        Vary only these axes, pinning every other axis to its
                        fvar default (overrides hidden flags). Repeat or
                        comma-separate. Default: vary all non-hidden axes.
  --show-error          Print the normalized residual error to stderr.
";

const ROUNDTRIP_HELP: &str = "\
usage: fonttools varLib.avar.roundtrip [-h] [-f] [-i] [-o]
                                       [--pin AXIS[=value]]
                                       [--vary AXIS[,AXIS...]] [--show-error]
                                       varfont.ttf [[AXIS=value...] ...]

Forward-map a source through avar, then recover equivalent pre-fvar inputs
(requires scipy). The residual measures output error; a non-injective map may
recover a different but equivalent input.

positional arguments:
  varfont.ttf           Variable-font file.
  [AXIS=value...]       Pre-fvar source coordinates, e.g. 'wght=700 wdth=125'.
                        Omit for the default location.

options:
  -h, --help            show this help message and exit
  -f                    Do not omit axes at default location.
  -i                    Source coordinates are normalized (-1..1).
  -o                    Output coordinates as normalized (-1..1).
  --pin AXIS[=value]    Fix an input axis in pre-fvar units; omit the value to
                        pin at its fvar default. Repeat or comma-separate for
                        more axes.
  --vary AXIS[,AXIS...]
                        Vary only these axes, pinning every other axis to its
                        fvar default (overrides hidden flags). Repeat or
                        comma-separate. Default: vary all non-hidden axes.
  --show-error          Print the normalized residual error to stderr.
";

const REVERSE_ARGUMENTS: &[Argument] = &[
	Argument::help(),
	Argument::positional("varfont.ttf"),
	Argument::positional(COORDS).nargs(Nargs::ZeroOrMore),
	Argument::flag(&["-f"]),
	Argument::flag(&["-i"]),
	Argument::flag(&["-o"]),
	Argument::append(&["--pin"]),
	Argument::append(&["--vary"]),
	Argument::flag(&["--show-error"]),
];

const REVERSE: Command = Command {
	prog: "fonttools varLib.avar.reverse",
	module: "varLib.avar.reverse",
	help: REVERSE_HELP,
	arguments: REVERSE_ARGUMENTS,
	required_groups: &[],
};

const ROUNDTRIP: Command = Command {
	prog: "fonttools varLib.avar.roundtrip",
	module: "varLib.avar.roundtrip",
	help: ROUNDTRIP_HELP,
	arguments: REVERSE_ARGUMENTS,
	required_groups: &[],
};

const ANALYZE_HELP: &str = "\
usage: fonttools varLib.avar.analyze [-h] [--axes AXES] [--contour AXIS=value]
                                     [--samples SAMPLES] [--at AXIS=value]
                                     font

Inspect avar structure or extract an output contour as JSON.

positional arguments:
  font

options:
  -h, --help            show this help message and exit
  --axes AXES           One or two slice axes, comma-separated
  --contour AXIS=value  Normalized output level
  --samples SAMPLES
  --at AXIS=value       Fix another input in user units
";

const ANALYZE: Command = Command {
	prog: "fonttools varLib.avar.analyze",
	module: "varLib.avar.analyze",
	help: ANALYZE_HELP,
	arguments: &[
		Argument::help(),
		Argument::positional("font"),
		Argument::option(&["--axes"]),
		Argument::option(&["--contour"]),
		Argument::option(&["--samples"]).ty(Ty::Int),
		Argument::append(&["--at"]),
	],
	required_groups: &[],
};

const REACHABILITY_HELP: &str = "\
usage: fonttools varLib.avar.reachability [-h] [-i] [--tolerance TOLERANCE]
                                          font [AXIS=value ...]

Check output reachability and print a verified input witness as JSON.

positional arguments:
  font
  AXIS=value

options:
  -h, --help            show this help message and exit
  -i                    Targets are normalized output coordinates
  --tolerance TOLERANCE
                        Normalized Euclidean output error
";

const REACHABILITY: Command = Command {
	prog: "fonttools varLib.avar.reachability",
	module: "varLib.avar.reachability",
	help: REACHABILITY_HELP,
	arguments: &[
		Argument::help(),
		Argument::positional("font"),
		Argument::positional("AXIS=value").nargs(Nargs::ZeroOrMore),
		Argument::flag(&["-i"]),
		Argument::option(&["--tolerance"]).ty(Ty::Float),
	],
	required_groups: &[],
};

/// `_load_font`: loads a variable font, or builds one from a designspace;
/// `Err(2)` after a usage error if the font has no `fvar`.
fn load_font(
	command: &Command,
	path: &str,
	err: &mut dyn Write,
) -> Result<std::result::Result<Font, i32>> {
	if path.ends_with(".designspace") {
		let mut font = Font::new();
		let mut designspace = DesignSpaceDocument::from_file(path)?;
		build(&mut font, &mut designspace)?;
		return Ok(Ok(font));
	}
	let font = Font::read(std::fs::read(path)?, ReadOptions::default())?;
	if !font.contains(Tag::new(b"fvar")) {
		let message = format!("Font '{path}' does not contain an 'fvar' table.");
		return Ok(Err(command.error(err, &message)?));
	}
	Ok(Ok(font))
}

/// A location parsed from the command line; `None` is the axis default.
type ParsedLocation = Vec<(String, Option<f64>)>;

/// `_parse_coordinates`: `AXIS=value` items as a location; with
/// `allow_default`, a bare `AXIS` maps to `None` (the axis default). `Err(2)`
/// after a usage error.
fn parse_coordinates(
	command: &Command,
	items: &[String],
	allow_default: bool,
	err: &mut dyn Write,
) -> Result<std::result::Result<ParsedLocation, i32>> {
	let mut location: ParsedLocation = Vec::new();
	let mut set = |tag: &str, value: Option<f64>| match location.iter_mut().find(|(t, _)| t == tag)
	{
		Some(entry) => entry.1 = value,
		None => location.push((tag.to_owned(), value)),
	};
	for item in items {
		let (tag, sep, value) = match item.split_once('=') {
			Some((tag, value)) => (tag, true, value),
			None => (item.as_str(), false, ""),
		};
		if allow_default && !tag.is_empty() && !sep {
			set(tag, None);
			continue;
		}
		if !sep || tag.is_empty() || value.is_empty() {
			let message = format!(
				"Invalid coordinate {}. Expected AXIS=value, e.g. wght=500",
				str_repr(item)
			);
			return Ok(Err(command.error(err, &message)?));
		}
		let Some(v) = py_parse_float(value) else {
			let message = format!(
				"Invalid coordinate value in {}. Expected a number after '='",
				str_repr(item)
			);
			return Ok(Err(command.error(err, &message)?));
		};
		set(tag, Some(v));
	}
	Ok(Ok(location))
}

/// The values of a location parsed without `allow_default`.
fn values(location: ParsedLocation) -> Vec<(String, f64)> {
	location
		.into_iter()
		.map(|(t, v)| (t, v.unwrap_or_default()))
		.collect()
}

/// The message of a `ValueError`, which the command lines report with
/// `parser.error`.
fn value_error(e: &VarLibError) -> Option<String> {
	match e {
		VarLibError::Ttlib(fontoxide_ttlib::Error::Value(message)) => Some(message.clone()),
		_ => None,
	}
}

/// `fontTools.varLib.avar.map.main`: maps variation coordinates through the
/// `avar` table and prints them. Returns the exit code.
pub fn map_main(args: &[&str]) -> Result<i32> {
	map_run(
		args,
		&mut std::io::stdout().lock(),
		&mut std::io::stderr().lock(),
	)
}

/// [`map_main`], writing the coordinates and the help to `out` and the usage
/// errors to `err`.
pub fn map_run(args: &[&str], out: &mut dyn Write, err: &mut dyn Write) -> Result<i32> {
	let options = match MAP.parse_args(args, out, err)? {
		Ok(options) => options,
		Err(code) => return Ok(code),
	};
	let font_path = options.str("varfont.ttf").unwrap_or_default();
	let mut font = match load_font(&MAP, font_path, err)? {
		Ok(font) => font,
		Err(code) => return Ok(code),
	};
	let location = match parse_coordinates(&MAP, options.list(COORDS), false, err)? {
		Ok(location) => values(location),
		Err(code) => return Ok(code),
	};
	let mapped = match map(
		&mut font,
		&location,
		options.flag("-i"),
		options.flag("-o"),
		!options.flag("-f"),
	) {
		Ok(mapped) => mapped,
		Err(e) => match value_error(&e) {
			Some(message) => return Ok(MAP.error(err, &message)?),
			None => return Err(e),
		},
	};
	let mapped =
		mapped.ok_or_else(|| fontoxide_ttlib::Error::Assertion("mapped is not None".into()))?;
	for (tag, v) in mapped {
		// `int(v) if v == int(v) else v`, then `:g`.
		let text = if v == 0.0 {
			"0".to_owned()
		} else {
			format_g_lower(v, 6)
		};
		writeln!(out, "{tag}={text}")?;
	}
	Ok(0)
}

/// `_split_items`: flattens comma-separated and repeated items; drops empty
/// fields.
fn split_items(items: &[String]) -> Vec<String> {
	items
		.iter()
		.flat_map(|item| item.split(','))
		.map(str::trim)
		.filter(|f| !f.is_empty())
		.map(str::to_owned)
		.collect()
}

/// The mapping operation of [`reverse_run`] or [`roundtrip_run`].
type Mapper = fn(
	&mut Font,
	&[(String, f64)],
	&[(String, Option<f64>)],
	Option<&[String]>,
	&ReverseOptions,
) -> Result<Option<(DictLocation, f64)>>;

/// `_run_cli`: loads the inputs, runs a mapping operation, and prints its
/// location and error.
fn run_reverse_cli(
	command: &Command,
	args: &[&str],
	mapper: Mapper,
	out: &mut dyn Write,
	err: &mut dyn Write,
) -> Result<i32> {
	let options = match command.parse_args(args, out, err)? {
		Ok(options) => options,
		Err(code) => return Ok(code),
	};
	let font_path = options.str("varfont.ttf").unwrap_or_default();
	let mut font = match load_font(command, font_path, err)? {
		Ok(font) => font,
		Err(code) => return Ok(code),
	};
	let location = match parse_coordinates(command, options.list(COORDS), false, err)? {
		Ok(location) => values(location),
		Err(code) => return Ok(code),
	};
	let pin = options.list("--pin");
	let pinned = if pin.is_empty() {
		Vec::new()
	} else {
		match parse_coordinates(command, &split_items(pin), true, err)? {
			Ok(pinned) => pinned,
			Err(code) => return Ok(code),
		}
	};
	let vary_items = options.list("--vary");
	let vary = if vary_items.is_empty() {
		None
	} else {
		let tags = split_items(vary_items);
		if let Some(tag) = tags.iter().find(|t| t.contains('=')) {
			let message = format!(
				"Invalid --vary axis {}. Expected an axis tag, e.g. wght",
				str_repr(tag)
			);
			return Ok(command.error(err, &message)?);
		}
		Some(tags)
	};
	let reverse_options = ReverseOptions {
		input_normalized: options.flag("-i"),
		output_normalized: options.flag("-o"),
		drop_zeroes: !options.flag("-f"),
		..Default::default()
	};
	let result = match mapper(
		&mut font,
		&location,
		&pinned,
		vary.as_deref(),
		&reverse_options,
	) {
		Ok(result) => result,
		Err(e) => match value_error(&e) {
			Some(message) => return Ok(command.error(err, &message)?),
			None => return Err(e),
		},
	};
	let (mapped, error) =
		result.ok_or_else(|| fontoxide_ttlib::Error::Assertion("result is not None".into()))?;
	if options.flag("--show-error") {
		writeln!(
			err,
			"normalized residual error: {}",
			format_g_lower(error, 6)
		)?;
	}
	// Both commands print at the font's F2Dot14 resolution for readability;
	// the library APIs retain the solver's full-precision coordinates.
	let axes = &font.require::<Fvar>()?.axes;
	for (tag, v) in mapped {
		let text = if options.flag("-o") {
			float_to_fixed_to_str(v, 14)
		} else {
			let (lo, default, hi) = axes
				.iter()
				.rev()
				.find(|a| Tag::new(&a.axis_tag).to_string() == tag)
				.map_or((0.0, 0.0, 0.0), |a| {
					(a.min_value, a.default_value, a.max_value)
				});
			let step = (if v >= default {
				hi - default
			} else {
				default - lo
			}) / 16384.0;
			if step != 0.0 {
				nearest_multiple_shortest_repr(v, step)
			} else {
				float_repr(v)
			}
		};
		writeln!(out, "{tag}={text}")?;
	}
	Ok(0)
}

/// `fontTools.varLib.avar.reverse.main`: finds pre-fvar inputs that produce
/// post-avar targets (inverts `avar`). Returns the exit code.
pub fn reverse_main(args: &[&str]) -> Result<i32> {
	reverse_run(
		args,
		&mut std::io::stdout().lock(),
		&mut std::io::stderr().lock(),
	)
}

/// [`reverse_main`], writing the coordinates and the help to `out`, and the
/// error and the usage errors to `err`.
pub fn reverse_run(args: &[&str], out: &mut dyn Write, err: &mut dyn Write) -> Result<i32> {
	run_reverse_cli(&REVERSE, args, reverse::reverse, out, err)
}

/// `fontTools.varLib.avar.roundtrip.main`: maps pre-fvar inputs through avar,
/// then recovers equivalent inputs. Returns the exit code.
pub fn roundtrip_main(args: &[&str]) -> Result<i32> {
	roundtrip_run(
		args,
		&mut std::io::stdout().lock(),
		&mut std::io::stderr().lock(),
	)
}

/// [`roundtrip_main`], writing the coordinates and the help to `out`, and the
/// error and the usage errors to `err`.
pub fn roundtrip_run(args: &[&str], out: &mut dyn Write, err: &mut dyn Write) -> Result<i32> {
	run_reverse_cli(&ROUNDTRIP, args, roundtrip::roundtrip, out, err)
}

/// `json.dumps(result, indent=2, allow_nan=False)`, printed.
fn print_json(value: &JsonValue, out: &mut dyn Write) -> Result<()> {
	writeln!(out, "{}", dumps(value, &DumpOptions::indented("  ")))?;
	Ok(())
}

/// `fontTools.varLib.avar.analyze.main`: inspects avar structure or extracts
/// an output contour, as JSON. Returns the exit code.
pub fn analyze_main(args: &[&str]) -> Result<i32> {
	analyze_run(
		args,
		&mut std::io::stdout().lock(),
		&mut std::io::stderr().lock(),
	)
}

/// [`analyze_main`], writing the JSON and the help to `out` and the usage
/// errors to `err`.
pub fn analyze_run(args: &[&str], out: &mut dyn Write, err: &mut dyn Write) -> Result<i32> {
	let options = match ANALYZE.parse_args(args, out, err)? {
		Ok(options) => options,
		Err(code) => return Ok(code),
	};
	let font_path = options.str("font").unwrap_or_default();
	let mut font = match load_font(&ANALYZE, font_path, err)? {
		Ok(font) => font,
		Err(code) => return Ok(code),
	};
	let axes = options.str("--axes").filter(|a| !a.is_empty());
	let at = options.list("--at");
	let contour = options.str("--contour").filter(|c| !c.is_empty());
	let result = if let Some(contour) = contour {
		let Some(axes) = axes else {
			return Ok(ANALYZE.error(err, "--contour requires --axes")?);
		};
		let target = match parse_coordinates(&ANALYZE, &[contour.to_owned()], false, err)? {
			Ok(target) => values(target),
			Err(code) => return Ok(code),
		};
		let Some((output, level)) = target.into_iter().next() else {
			return Ok(2);
		};
		let location = match parse_coordinates(&ANALYZE, at, false, err)? {
			Ok(location) => values(location),
			Err(code) => return Ok(code),
		};
		let samples = match options.str("--samples") {
			Some(s) => {
				i64::try_from(parse_int("--samples", s).unwrap_or_default()).unwrap_or(i64::MAX)
			}
			None => 33,
		};
		let axes: Vec<String> = axes.split(',').map(str::to_owned).collect();
		analyze::contours(
			&mut font,
			&axes,
			&output,
			level,
			&analyze::ContourOptions { location, samples },
		)
	} else {
		if axes.is_some() || !at.is_empty() {
			return Ok(ANALYZE.error(err, "--axes and --at require --contour")?);
		}
		analyze::analyze(&mut font)
	};
	let result = match result {
		Ok(result) => result,
		Err(e) => match value_error(&e) {
			Some(message) => return Ok(ANALYZE.error(err, &message)?),
			None => return Err(e),
		},
	};
	print_json(&result, out)?;
	Ok(0)
}

/// `fontTools.varLib.avar.reachability.main`: checks output reachability and
/// prints a verified input witness as JSON. Returns the exit code.
pub fn reachability_main(args: &[&str]) -> Result<i32> {
	reachability_run(
		args,
		&mut std::io::stdout().lock(),
		&mut std::io::stderr().lock(),
	)
}

/// [`reachability_main`], writing the JSON and the help to `out` and the
/// usage errors to `err`.
pub fn reachability_run(args: &[&str], out: &mut dyn Write, err: &mut dyn Write) -> Result<i32> {
	let options = match REACHABILITY.parse_args(args, out, err)? {
		Ok(options) => options,
		Err(code) => return Ok(code),
	};
	let font_path = options.str("font").unwrap_or_default();
	let mut font = match load_font(&REACHABILITY, font_path, err)? {
		Ok(font) => font,
		Err(code) => return Ok(code),
	};
	let location = match parse_coordinates(&REACHABILITY, options.list("AXIS=value"), false, err)? {
		Ok(location) => values(location),
		Err(code) => return Ok(code),
	};
	let tolerance = match options.str("--tolerance") {
		Some(s) => py_parse_float(s).unwrap_or(f64::NAN),
		None => reverse::DEFAULT_TOLERANCE,
	};
	let result = match reachability::check(&mut font, &location, options.flag("-i"), tolerance) {
		Ok(result) => result,
		Err(e) => match value_error(&e) {
			Some(message) => return Ok(REACHABILITY.error(err, &message)?),
			None => return Err(e),
		},
	};
	print_json(&result.to_json(), out)?;
	Ok(0)
}
