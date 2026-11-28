//! The command line of `fontTools.varLib.interpolatable` (`main`).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{IsTerminal, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use fontoxide_designspacelib::{Axis, DesignSpaceDocument};
use fontoxide_misc::argparse::{self, Argument, Command, Nargs, Ty};
use fontoxide_misc::fixed_tools::float_to_fixed_to_str;
use fontoxide_misc::py;
use fontoxide_pens::Pen;
use fontoxide_ttlib::cff::charstring::Token;
use fontoxide_ttlib::cff::font::PrivateRef;
use fontoxide_ttlib::tables::{Avar, Cff2, Fvar, Glyf, Gvar, Head};
use fontoxide_ttlib::{Font, GlyphSet as TtGlyphSet, ReadOptions, TableType, Tag};
use fontoxide_ufolib::{UfoReader, Value};
use indexmap::IndexSet;

use super::helpers::{Location, LocationLabeler};
use super::{
	DEFAULT_KINKINESS, DEFAULT_TOLERANCE, DEFAULT_UPEM, InterpolatableError,
	InterpolatableGlyphSet, MidpointFn, Problem, Problems, Result, TestHooks, TestOptions,
	find_parents_and_order, problems_to_json, sort_problems, test_gen_with,
};
use crate::models::{normalize_value_decreasing, piecewise_linear_map};

const HELP: &str = "\
usage: fonttools varLib.interpolatable [-h] [--glyphs GLYPHS] [--show-all]
                                       [--show-graph] [--progress] [-j JOBS]
                                       [--tolerance TOLERANCE]
                                       [--kinkiness KINKINESS] [--json]
                                       [--pdf PDF] [--ps PS] [--html HTML]
                                       [--quiet] [--output OUTPUT]
                                       [--ignore-missing] [--name NAME] [-v]
                                       [--debug]
                                       FILE [FILE ...]

Test for interpolatability issues between fonts

positional arguments:
  FILE                  Input a single variable font / DesignSpace / Glyphs
                        file, or multiple TTF/UFO files

options:
  -h, --help            show this help message and exit
  --glyphs GLYPHS       Space-separate name of glyphs to check
  --show-all            Show all glyph pairs, even if no problems are found
  --show-graph          Show the resolved master comparison tree and exit
  --progress            Show a progress bar when stderr is a terminal
  -j, --jobs JOBS       Number of worker processes; 0 uses all available CPUs
                        (default: 1)
  --tolerance TOLERANCE
                        Error tolerance. Between 0 and 1. Default 0.95
  --kinkiness KINKINESS
                        How aggressively report kinks. Default 0.5
  --json                Output report in JSON format
  --pdf PDF             Output report in PDF format
  --ps PS               Output report in PostScript format
  --html HTML           Output report in HTML format
  --quiet               Only exit with code 1 or 0, no output
  --output OUTPUT       Output file for the problem report; Default: stdout
  --ignore-missing      Will not report glyphs missing from sparse masters as
                        errors
  --name NAME           Name of the master to use in the report. If not
                        provided, all are used.
  -v, --verbose         Run verbosely.
  --debug               Run with debug output.
";

/// The parsed command line.
#[derive(Debug, Default, Clone)]
struct Args {
	glyphs: Option<String>,
	show_all: bool,
	show_graph: bool,
	progress: bool,
	jobs: usize,
	tolerance: Option<f64>,
	kinkiness: Option<f64>,
	json: bool,
	pdf: Option<String>,
	ps: Option<String>,
	html: Option<String>,
	quiet: bool,
	output: Option<String>,
	ignore_missing: bool,
	inputs: Vec<String>,
	name: Option<Vec<String>>,
	help: bool,
}

/// The arguments of the parser.
const ARGUMENTS: &[Argument] = &[
	Argument::help(),
	Argument::option(&["--glyphs"]),
	Argument::flag(&["--show-all"]),
	Argument::flag(&["--show-graph"]),
	Argument::flag(&["--progress"]),
	Argument::option(&["-j", "--jobs"]).ty(Ty::Int),
	Argument::option(&["--tolerance"]).ty(Ty::Float),
	Argument::option(&["--kinkiness"]).ty(Ty::Float),
	Argument::flag(&["--json"]),
	Argument::option(&["--pdf"]),
	Argument::option(&["--ps"]),
	Argument::option(&["--html"]),
	Argument::flag(&["--quiet"]),
	Argument::option(&["--output"]),
	Argument::flag(&["--ignore-missing"]),
	Argument::positional("FILE").nargs(Nargs::OneOrMore),
	Argument::append(&["--name"]),
	Argument::flag(&["-v", "--verbose"]),
	Argument::flag(&["--debug"]),
];

const COMMAND: Command = Command {
	prog: "fonttools varLib.interpolatable",
	module: "varLib.interpolatable",
	help: HELP,
	arguments: ARGUMENTS,
	required_groups: &[],
};

fn usage(message: String) -> InterpolatableError {
	let text = format!("{}{}: error: {message}", COMMAND.usage(), COMMAND.prog);
	InterpolatableError::Usage(
		fontoxide_misc::cli_tools::program_text(&text, COMMAND.prog, COMMAND.module).into_owned(),
	)
}

/// Parses the command line as `argparse` does, with `--jobs 0` resolved to
/// the number of CPUs.
fn parse_args(args: &[&str]) -> Result<Args> {
	let parsed = argparse::parse(args, ARGUMENTS, &[]).map_err(usage)?;
	let float = |key: &str| -> Result<Option<f64>> {
		parsed
			.str(key)
			.map(|v| argparse::parse_float(key, v).map_err(usage))
			.transpose()
	};
	let string = |key: &str| parsed.str(key).map(str::to_owned);
	let jobs = match parsed.str("--jobs") {
		Some(v) => argparse::parse_int("-j/--jobs", v).map_err(usage)?,
		None => 1,
	};
	if jobs < 0 {
		return Err(usage("--jobs must be zero or greater".into()));
	}
	let jobs = if jobs == 0 {
		// `os.process_cpu_count() or 1`
		std::thread::available_parallelism().map_or(1, |n| n.get())
	} else {
		usize::try_from(jobs).unwrap_or(usize::MAX)
	};
	Ok(Args {
		glyphs: string("--glyphs"),
		show_all: parsed.flag("--show-all"),
		show_graph: parsed.flag("--show-graph"),
		progress: parsed.flag("--progress"),
		jobs,
		tolerance: float("--tolerance")?,
		kinkiness: float("--kinkiness")?,
		json: parsed.flag("--json"),
		pdf: string("--pdf"),
		ps: string("--ps"),
		html: string("--html"),
		quiet: parsed.flag("--quiet"),
		output: string("--output"),
		ignore_missing: parsed.flag("--ignore-missing"),
		inputs: parsed.list("FILE").to_vec(),
		name: parsed.get("--name").map(|s| s.values.clone()),
		help: parsed.flag("--help"),
	})
}

/// A progress bar on standard error (`_make_progress`).
struct Progress {
	label: &'static str,
	total: usize,
	done: usize,
	last_update: Instant,
}

impl Progress {
	/// `_make_progress(label, total, enabled)`: a progress bar, if enabled and
	/// standard error is a terminal.
	fn new(label: &'static str, total: usize, enabled: bool) -> Option<Progress> {
		if !enabled || total == 0 || !std::io::stderr().is_terminal() {
			return None;
		}
		let progress = Progress {
			label,
			total,
			done: 0,
			last_update: Instant::now(),
		};
		progress.draw();
		Some(progress)
	}

	fn draw(&self) {
		let filled = 20 * self.done / self.total;
		let bar = format!("{}{}", "#".repeat(filled), "-".repeat(20 - filled.min(20)));
		let end = if self.done == self.total { "\n" } else { "" };
		let mut stream = std::io::stderr().lock();
		let _ = write!(
			stream,
			"\r{}: [{bar}] {}/{}{end}",
			self.label, self.done, self.total
		);
		let _ = stream.flush();
	}

	/// `advance(glyph_name)`.
	fn advance(&mut self, _glyph_name: &str) {
		self.done += 1;
		let now = Instant::now();
		if self.done == self.total || now - self.last_update >= Duration::from_millis(100) {
			self.draw();
			self.last_update = now;
		}
	}
}

/// `os.path.basename` (of `ntpath`, as on Windows).
fn basename(path: &str) -> &str {
	let path = match path.as_bytes() {
		[d, b':', ..] if d.is_ascii_alphabetic() => &path[2..],
		_ => path,
	};
	path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// A Python `dict` built from pairs: the first position of each key, with the
/// last value.
fn dict_from_pairs(pairs: impl IntoIterator<Item = (f64, f64)>) -> Vec<(f64, f64)> {
	let mut out: Vec<(f64, f64)> = Vec::new();
	for (k, v) in pairs {
		dict_set(&mut out, k, v);
	}
	out
}

/// `d[k] = v` on a `dict` of floats.
fn dict_set(dict: &mut Vec<(f64, f64)>, k: f64, v: f64) {
	match dict.iter_mut().find(|(key, _)| *key == k) {
		Some(entry) => entry.1 = v,
		None => dict.push((k, v)),
	}
}

/// A glyph set of a variable font at a location (`font.getGlyphSet(location=...,
/// normalized=True)`), sharing the glyph set of the default location.
struct LocatedGlyphSet<'a, 'f> {
	glyph_set: &'a TtGlyphSet<'f>,
	location: BTreeMap<String, f64>,
}

impl fontoxide_pens::GlyphSet for LocatedGlyphSet<'_, '_> {
	fn draw_glyph(&self, glyph_name: &str, pen: &mut dyn Pen) -> fontoxide_pens::Result<bool> {
		self.glyph_set.push_location(&self.location, true, || {
			self.glyph_set.draw_glyph(glyph_name, pen)
		})
	}

	fn contains(&self, glyph_name: &str) -> bool {
		fontoxide_pens::GlyphSet::contains(self.glyph_set, glyph_name)
	}
}

impl InterpolatableGlyphSet for LocatedGlyphSet<'_, '_> {
	fn glyph_names(&self) -> Vec<String> {
		self.glyph_set.keys().to_vec()
	}
}

/// The glyph set of a master as `main` passes it to `test_gen`: a `dict` of
/// some glyphs of a glyph set; the others are missing (`None`).
struct MasterGlyphSet<'a> {
	inner: &'a dyn InterpolatableGlyphSet,
	keys: Vec<String>,
	present: HashSet<String>,
}

impl<'a> MasterGlyphSet<'a> {
	fn new(inner: &'a dyn InterpolatableGlyphSet, keys: Vec<String>) -> Self {
		let present = keys.iter().cloned().collect();
		MasterGlyphSet {
			inner,
			keys,
			present,
		}
	}
}

impl fontoxide_pens::GlyphSet for MasterGlyphSet<'_> {
	/// LENIENT(L40): a component that is missing from a sparse master (`None`) is
	/// skipped with a warning, as one that is not in the master at all;
	/// fontTools fails with an `AttributeError`.
	fn draw_glyph(&self, glyph_name: &str, pen: &mut dyn Pen) -> fontoxide_pens::Result<bool> {
		if !self.present.contains(glyph_name) {
			return Ok(false);
		}
		self.inner.draw_glyph(glyph_name, pen)
	}

	fn contains(&self, glyph_name: &str) -> bool {
		self.present.contains(glyph_name)
	}
}

impl InterpolatableGlyphSet for MasterGlyphSet<'_> {
	fn glyph_names(&self) -> Vec<String> {
		self.keys.clone()
	}

	fn draw_outline(&self, glyph_name: &str, pen: &mut dyn Pen) -> fontoxide_pens::Result<bool> {
		if !self.present.contains(glyph_name) {
			return Ok(false);
		}
		self.inner.draw_outline(glyph_name, pen)
	}
}

/// The masters of a variable font: their names and normalized locations, and
/// the glyphs that vary at each location.
struct VariableFont {
	upem: f64,
	names: Vec<String>,
	locations: Vec<Location>,
	/// The location and the glyphs of each master after the default one.
	masters: Vec<(BTreeMap<String, f64>, IndexSet<String>)>,
	axis_tags: Vec<String>,
}

fn key_error(key: &str) -> InterpolatableError {
	InterpolatableError::Type(format!("KeyError: {}", py::str_repr(key)))
}

/// A location tuple (`locTuple`) and the glyphs of the master there.
type LocatedGlyphs = (Vec<(String, f64)>, IndexSet<String>);

/// The single variable font branch of `main`.
fn read_variable_font(
	font: &mut Font,
	glyphs: &mut Option<Vec<String>>,
	args: &Args,
	show_progress: bool,
) -> Result<VariableFont> {
	let upem = f64::from(font.require::<Head>()?.units_per_em);

	if !font.contains(Fvar::TAG) {
		return Err(key_error("fvar"));
	}
	let fvar_axes: Vec<(String, f64, f64, f64)> = font
		.require::<Fvar>()?
		.axes
		.iter()
		.map(|a| (a.tag_text(), a.min_value, a.default_value, a.max_value))
		.collect();
	// `axisMapping`: normalized to user values, as `dict`s.
	let mut axis_mapping: Vec<(String, Vec<(f64, f64)>)> = Vec::new();
	for (tag, min, default, max) in &fvar_axes {
		let mapping = dict_from_pairs([(-1.0, *min), (0.0, *default), (1.0, *max)]);
		match axis_mapping.iter_mut().find(|(t, _)| t == tag) {
			Some(entry) => entry.1 = mapping,
			None => axis_mapping.push((tag.clone(), mapping)),
		}
	}
	let mut normalized = false;
	if font.contains(Avar::TAG) {
		let avar = font.require::<Avar>()?;
		if avar.table.var_store.is_some() {
			for (_, mapping) in &mut axis_mapping {
				*mapping = dict_from_pairs([(-1.0, -1.0), (0.0, 0.0), (1.0, 1.0)]);
			}
			normalized = true;
		} else {
			for (tag, segments) in &avar.segments {
				let tag = tag.as_string();
				let Some((_, mapping)) = axis_mapping.iter_mut().find(|(t, _)| *t == tag) else {
					return Err(key_error(&tag));
				};
				let fvar_mapping = mapping.clone();
				for &(location, value) in segments {
					dict_set(
						mapping,
						value,
						piecewise_linear_map(location, &fvar_mapping),
					);
				}
			}
		}
	}

	let mut location_labeler =
		LocationLabeler::for_font(axis_mapping.clone(), font, BTreeSet::new())?;

	// Gather all glyphs at their "master" locations
	let order = font.glyph_order()?;
	// The masters by location tuple, with their glyphs.
	let mut glyph_sets: Vec<LocatedGlyphs> = Vec::new();
	fn add(glyph_sets: &mut Vec<LocatedGlyphs>, loc: Vec<(String, f64)>) -> usize {
		match glyph_sets.iter().position(|(l, _)| *l == loc) {
			Some(i) => i,
			None => {
				glyph_sets.push((loc, IndexSet::new()));
				glyph_sets.len() - 1
			}
		}
	}
	let gvar_tag = Tag::new(b"GVAR");
	let glyf_upper = Tag::new(b"GLYF");
	if font.contains(Gvar::TAG) || font.contains(gvar_tag) {
		let (gvar_tag, glyf_tag) = if font.contains(gvar_tag) {
			(gvar_tag, glyf_upper)
		} else {
			(Gvar::TAG, Glyf::TAG)
		};
		// The location tuples of each glyph's variations.
		let gvar = font
			.get_at::<Gvar>(gvar_tag)?
			.ok_or_else(|| key_error(&gvar_tag.as_string()))?;
		let mut variations: Vec<Vec<Vec<(String, f64)>>> = vec![Vec::new(); order.len()];
		for (gid, vars) in &gvar.variations {
			if let Some(slot) = variations.get_mut(*gid as usize) {
				*slot = vars
					.iter()
					.map(|var| {
						// `sorted(var.axes.items())`
						var.axes
							.iter()
							.map(|(tag, region)| (tag.clone(), region.1))
							.collect()
					})
					.collect();
			}
		}
		let glyf = font
			.get_at::<Glyf>(glyf_tag)?
			.ok_or_else(|| key_error(&glyf_tag.as_string()))?;
		let components = |name: &str| -> Vec<String> {
			order
				.id(name)
				.and_then(|gid| glyf.glyphs.get(&gid))
				.map(|g| {
					g.components
						.iter()
						.map(|c| order.name(c.glyph).into_owned())
						.collect()
				})
				.unwrap_or_default()
		};
		if glyphs.is_none() {
			let mut names = order.names().to_vec();
			names.sort();
			*glyphs = Some(names);
		}
		let all = glyphs.as_deref().unwrap_or_default();
		let mut progress = Progress::new("Finding masters", all.len(), show_progress);
		for glyph_name in all {
			let gid = order.id(glyph_name).ok_or_else(|| key_error(glyph_name))?;
			for loc in &variations[gid as usize] {
				let i = add(&mut glyph_sets, loc.clone());
				let set = &mut glyph_sets[i].1;
				// `recursivelyAddGlyph`
				let mut stack = vec![glyph_name.clone()];
				while let Some(name) = stack.pop() {
					if set.contains(&name) {
						continue;
					}
					if order.id(&name).is_none() {
						return Err(key_error(&name));
					}
					set.insert(name.clone());
					// Depth first, in the order of the components.
					let mut comps = components(&name);
					comps.reverse();
					stack.extend(comps);
				}
			}
			if let Some(progress) = &mut progress {
				progress.advance(glyph_name);
			}
		}
	} else if font.contains(Cff2::TAG) {
		let fvar_tags: Vec<String> = fvar_axes.iter().map(|a| a.0.clone()).collect();
		let cff2 = font.require::<Cff2>()?;
		let top = cff2.cff.top_dicts.first().ok_or_else(|| {
			InterpolatableError::Type("IndexError: list index out of range".into())
		})?;
		let char_strings = top
			.char_strings
			.as_ref()
			.ok_or_else(|| InterpolatableError::Type("AttributeError: CharStrings".into()))?;
		if glyphs.is_none() {
			let mut names = char_strings.names.clone();
			names.sort();
			*glyphs = Some(names);
		}
		let all = glyphs.as_deref().unwrap_or_default();
		let mut progress = Progress::new("Finding masters", all.len(), show_progress);
		for glyph_name in all {
			let index = char_strings
				.index(glyph_name)
				.ok_or_else(|| key_error(glyph_name))?;
			let cs = &char_strings.items[index];
			let private = match char_strings.privates.get(index) {
				Some(PrivateRef::Top) => top.private.as_deref(),
				Some(PrivateRef::Fd(fd)) => top
					.fd_array
					.as_ref()
					.and_then(|a| a.get(*fd))
					.and_then(|f| f.private.as_deref()),
				_ => None,
			};
			let private_vsindex = private
				.and_then(|p| p.get("vsindex"))
				.and_then(|v| v.number())
				.unwrap_or(0.0) as i64;

			// Extract vsindex for the glyph
			let mut vsindices = BTreeSet::from([private_vsindex]);
			let mut vsindex = private_vsindex;
			let mut last_op: Option<i64> = Some(0);
			// The spec says vsindex can only appear once and must be the first
			// operator in the charstring, but we support multiple.
			for token in &cs.program {
				match token {
					Token::Op("blend") => {
						vsindices.insert(vsindex);
					}
					Token::Op("vsindex") => {
						vsindex = last_op.ok_or_else(|| {
							InterpolatableError::Assertion("isinstance(last_op, int)".into())
						})?;
					}
					_ => {}
				}
				last_op = match token {
					Token::Int(v) => Some(*v),
					_ => None,
				};
			}

			// LENIENT(L40): a CFF2 font without a variation store fails with an
			// `AttributeError` in fontTools; its glyphs are skipped here.
			let Some(var_store) = top.var_store.as_deref() else {
				if let Some(progress) = &mut progress {
					progress.advance(glyph_name);
				}
				continue;
			};
			for vsindex in vsindices {
				let var_data = usize::try_from(vsindex)
					.ok()
					.and_then(|i| var_store.var_data.get(i))
					.and_then(|d| d.as_deref())
					.ok_or_else(|| {
						InterpolatableError::Type("IndexError: list index out of range".into())
					})?;
				for &region_index in &var_data.var_region_index {
					let region = var_store
						.var_region_list
						.as_ref()
						.and_then(|l| l.region.get(usize::from(region_index)))
						.ok_or_else(|| {
							InterpolatableError::Type("IndexError: list index out of range".into())
						})?;
					let mut loc = Vec::new();
					for (axis_index, axis) in region.var_region_axis.iter().enumerate() {
						let tag = fvar_tags.get(axis_index).ok_or_else(|| {
							InterpolatableError::Type("IndexError: list index out of range".into())
						})?;
						loc.push((tag.clone(), axis.peak_coord));
					}
					let i = add(&mut glyph_sets, loc);
					glyph_sets[i].1.insert(glyph_name.clone());
				}
			}
			if let Some(progress) = &mut progress {
				progress.advance(glyph_name);
			}
		}
	}
	let mut sets = glyph_sets;

	// `location_name(location)`: quiet diagnostics need only normalized names.
	// Graphical panels request input labels separately; --name filtering still
	// matches the complete names used in text/JSON output.
	let include_input = (!args.quiet && !args.show_graph) || args.name.is_some();
	let mut location_name = |location: &Location| -> Result<String> {
		Ok(location_labeler
			.label(Some(&mut *font), location, include_input)?
			.join(" | "))
	};

	let mut names = vec![if normalized {
		location_name(&Vec::new())?
	} else {
		"''".to_owned()
	}];
	let mut locations: Vec<Location> = vec![Vec::new()];
	let mut axis_tags: Vec<String> = axis_mapping.iter().map(|(t, _)| t.clone()).collect();
	axis_tags.sort();
	// `sorted(glyphsets.keys(), key=lambda v: (len(v), v))`
	sets.sort_by(|(a, _), (b, _)| {
		a.len().cmp(&b.len()).then_with(|| {
			for ((ta, va), (tb, vb)) in a.iter().zip(b) {
				let c = ta
					.cmp(tb)
					.then(va.partial_cmp(vb).unwrap_or(std::cmp::Ordering::Equal));
				if c != std::cmp::Ordering::Equal {
					return c;
				}
			}
			std::cmp::Ordering::Equal
		})
	});
	let mut masters = Vec::new();
	for (loc, glyph_names) in sets {
		let name = if normalized {
			location_name(&dict_from_location(&loc))?
		} else {
			let parts: Vec<String> = loc
				.iter()
				.map(|(k, v)| {
					let mapping = axis_mapping
						.iter()
						.find(|(t, _)| t == k)
						.map(|(_, m)| m.as_slice())
						.ok_or_else(|| key_error(k))?;
					Ok(format!(
						"{k}={}",
						float_to_fixed_to_str(piecewise_linear_map(*v, mapping), 14)
					))
				})
				.collect::<Result<_>>()?;
			format!("'{}'", parts.join(" "))
		};
		names.push(name);
		locations.push(dict_from_location(&loc));
		masters.push((loc.into_iter().collect(), glyph_names));
	}
	Ok(VariableFont {
		upem,
		names,
		locations,
		masters,
		axis_tags,
	})
}

/// `dict(locTuple)`.
fn dict_from_location(loc: &[(String, f64)]) -> Location {
	let mut out: Location = Vec::new();
	for (k, v) in loc {
		match out.iter_mut().find(|(key, _)| key == k) {
			Some(entry) => entry.1 = *v,
			None => out.push((k.clone(), *v)),
		}
	}
	out
}

/// `ensure_parent_dir(path)`.
fn ensure_parent_dir(path: &str) -> Result<&str> {
	if let Some(parent) = std::path::Path::new(path).parent()
		&& !parent.as_os_str().is_empty()
	{
		std::fs::create_dir_all(parent)?;
	}
	Ok(path)
}

/// The number of units per em of a UFO's font info (`info.unitsPerEm`).
fn ufo_upem(reader: &UfoReader) -> Result<f64> {
	let info = reader.read_info(None)?;
	match info.get("unitsPerEm") {
		Some(Value::Integer(i)) => Ok(*i as f64),
		Some(Value::Real(f)) => Ok(*f),
		_ => Err(InterpolatableError::Type(
			"AttributeError: 'types.SimpleNamespace' object has no attribute 'unitsPerEm'".into(),
		)),
	}
}

/// `print_master_tree(parents, order, names, locations, discrete_axes, file=...)`:
/// prints the master comparison tree with normalized locations.
pub fn print_master_tree(
	parents: &[Option<usize>],
	order: &[usize],
	names: &[String],
	locations: &[Location],
	discrete_axes: &BTreeSet<String>,
	file: &mut dyn Write,
) -> Result<()> {
	let index_error = || InterpolatableError::Type("IndexError: list index out of range".into());
	let mut children: HashMap<Option<usize>, Vec<usize>> = HashMap::new();
	for &i in order {
		let parent = *parents.get(i).ok_or_else(index_error)?;
		children.entry(parent).or_default().push(i);
	}
	let no_children = Vec::new();
	let children_of = |i: Option<usize>| children.get(&i).unwrap_or(&no_children);
	let mut stack: Vec<(usize, String, &str)> = children_of(None)
		.iter()
		.rev()
		.map(|&i| (i, String::new(), ""))
		.collect();
	while let Some((i, prefix, branch)) = stack.pop() {
		let mut label = format!("[{i}] {}", names.get(i).ok_or_else(index_error)?);
		if !locations.is_empty() {
			let mut items: Vec<(String, f64)> = Vec::new();
			for (k, v) in locations.get(i).ok_or_else(index_error)? {
				items.retain(|(key, _)| key != k);
				items.push((k.clone(), *v));
			}
			items.sort_by(|a, b| a.0.cmp(&b.0));
			let coordinates: Vec<String> = items
				.iter()
				.filter(|(k, v)| *v != 0.0 || discrete_axes.contains(k))
				.map(|(k, v)| format!("{k}={}", py::float_repr(*v)))
				.collect();
			let coordinates = if coordinates.is_empty() {
				"default".to_owned()
			} else {
				coordinates.join(" ")
			};
			let location_label = format!("normalized: {coordinates}");
			if names[i] != location_label {
				label.push_str(&format!(" ({location_label})"));
			}
		}
		writeln!(file, "{prefix}{branch}{label}")?;
		let child_prefix = format!(
			"{prefix}{}",
			if branch == "└── " {
				"    "
			} else if !branch.is_empty() {
				"│   "
			} else {
				""
			}
		);
		let kids = children_of(Some(i));
		for (j, &child) in kids.iter().enumerate().rev() {
			let child_branch = if j == kids.len() - 1 {
				"└── "
			} else {
				"├── "
			};
			stack.push((child, child_prefix.clone(), child_branch));
		}
	}
	Ok(())
}

/// `fonttools varLib.interpolatable`: checks the fonts given on the command
/// line and prints the problems found to standard output. Returns the exit
/// code: 1 if there are problems.
pub fn main(args: &[&str]) -> Result<i32> {
	let stdout = std::io::stdout();
	let mut out = stdout.lock();
	let problems = run(args, &mut out)?;
	Ok(i32::from(problems.is_some()))
}

/// The fonts and the masters of the command line, loaded: what the glyph sets
/// of [`Prepared`] are made of.
struct Sources {
	glyphs: Option<Vec<String>>,
	names: Vec<String>,
	locations: Vec<Location>,
	sparse: Option<Vec<bool>>,
	discrete_axes: BTreeSet<String>,
	upem: f64,
	ignore_missing: bool,
	axis_triples: Vec<(String, (f64, f64, f64))>,
	variable: Option<(Box<Font>, VariableFont)>,
	ufo_sets: Vec<Option<fontoxide_ufolib::GlyphSet>>,
	fonts: Vec<Option<Font>>,
}

/// Reads the inputs of the command line: the part of `main` before the glyph
/// sets are made.
fn load(args: &Args, show_progress: bool) -> Result<Sources> {
	let mut glyphs: Option<Vec<String>> = args
		.glyphs
		.as_deref()
		.filter(|g| !g.is_empty())
		.map(|g| g.split_whitespace().map(str::to_owned).collect());

	let mut names: Vec<String> = Vec::new();
	let mut locations: Vec<Location> = Vec::new();
	let mut sparse: Option<Vec<bool>> = None;
	let mut discrete_axes: BTreeSet<String> = BTreeSet::new();
	let mut upem = DEFAULT_UPEM;
	let mut ignore_missing = args.ignore_missing;
	let mut axis_triples: Vec<(String, (f64, f64, f64))> = Vec::new();
	let mut inputs: Vec<(String, Option<String>)> =
		args.inputs.iter().map(|i| (i.clone(), None)).collect();
	let mut variable: Option<(Box<Font>, VariableFont)> = None;

	if args.inputs.len() == 1 {
		let input = &args.inputs[0];
		if input.ends_with(".designspace") {
			let designspace = DesignSpaceDocument::from_file(input)?;
			inputs = designspace
				.sources
				.iter()
				.map(|s| {
					s.path
						.clone()
						.map(|p| (p, s.layer_name.clone()))
						.ok_or_else(|| {
							InterpolatableError::Type(
							"TypeError: expected str, bytes or os.PathLike object, not NoneType".into(),
						)
						})
				})
				.collect::<Result<_>>()?;
			// LENIENT(L40): the x value of anisotropic locations is used; fontTools
			// fails with a `TypeError`.
			locations = designspace
				.sources
				.iter()
				.map(|s| {
					s.design_location
						.iter()
						.map(|(k, v)| (k.clone(), v.x().to_f64()))
						.collect()
				})
				.collect();
			for axis in &designspace.axes {
				if let Axis::Discrete(a) = axis {
					discrete_axes.insert(a.name.clone().unwrap_or_default());
				}
			}
			for axis in &designspace.axes {
				let Axis::Continuous(a) = axis else {
					continue;
				};
				let name = a.name.clone().unwrap_or_default();
				if discrete_axes.contains(&name) {
					continue;
				}
				let mapping = dict_from_pairs(a.map.iter().map(|(k, v)| (k.to_f64(), v.to_f64())));
				let triple = (
					piecewise_linear_map(a.minimum.to_f64(), &mapping),
					piecewise_linear_map(a.default.to_f64(), &mapping),
					piecewise_linear_map(a.maximum.to_f64(), &mapping),
				);
				match axis_triples.iter_mut().find(|(n, _)| *n == name) {
					Some(entry) => entry.1 = triple,
					None => axis_triples.push((name, triple)),
				}
			}
			// Any non-default Designspace source can omit glyphs, even when it
			// uses a separate UFO's default layer. Each discrete subspace has
			// its own default at the continuous axes' default location.
			sparse = Some(
				locations
					.iter()
					.map(|loc| {
						axis_triples.iter().any(|(k, triple)| {
							let v = loc
								.iter()
								.rev()
								.find(|(key, _)| key == k)
								.map_or(triple.1, |(_, v)| *v);
							v != triple.1
						})
					})
					.collect(),
			);
		} else if input.ends_with(".glyphs") || input.ends_with(".glyphspackage") {
			return Err(InterpolatableError::Unsupported(
				"Glyphs sources need glyphsLib, which is not available".into(),
			));
		} else if input.ends_with(".ttf") || input.ends_with(".otf") {
			// Is variable font?
			let mut font = Box::new(Font::read(std::fs::read(input)?, ReadOptions::default())?);
			let vf = read_variable_font(&mut font, &mut glyphs, args, show_progress)?;
			upem = vf.upem;
			names.clone_from(&vf.names);
			locations.clone_from(&vf.locations);
			axis_triples = vf
				.axis_tags
				.iter()
				.map(|t| (t.clone(), (-1.0, 0.0, 1.0)))
				.collect();
			ignore_missing = true;
			inputs = Vec::new();
			variable = Some((font, vf));
		}
	}

	// `if not locations: locations = [{} for _ in fonts]`: fonts is empty here
	// unless the input is a variable font.

	// The sources: a UFO glyph set or a font for each input.
	let mut ufo_sets: Vec<Option<fontoxide_ufolib::GlyphSet>> = Vec::new();
	let mut fonts: Vec<Option<Font>> = Vec::new();
	for (filename, layer_name) in &inputs {
		if filename.ends_with(".ufo") {
			let reader = UfoReader::new(filename, true)?;
			upem = ufo_upem(&reader)?;
			let glyph_set = reader.get_glyph_set(layer_name.as_deref(), None, None)?;
			ufo_sets.push(Some(glyph_set));
			fonts.push(None);
		} else {
			let mut font = Font::read(std::fs::read(filename)?, ReadOptions::default())?;
			upem = f64::from(font.require::<Head>()?.units_per_em);
			ufo_sets.push(None);
			fonts.push(Some(font));
		}
		let base = basename(filename);
		let mut name = base.rsplit_once('.').map_or(base, |(n, _)| n).to_owned();
		if let Some(layer) = layer_name {
			name.push_str(&format!(" ({layer})"));
		}
		names.push(name);
	}

	Ok(Sources {
		glyphs,
		names,
		locations,
		sparse,
		discrete_axes,
		upem,
		ignore_missing,
		axis_triples,
		variable,
		ufo_sets,
		fonts,
	})
}

/// The glyph sets and options of the command line, ready for `test_gen`
/// (`main(args, _prepare=True)`).
struct Prepared<'p, 'a> {
	/// The glyph sets of the masters; empty with `--show-graph`.
	glyph_sets: &'p [&'p dyn InterpolatableGlyphSet],
	glyphs: Vec<String>,
	names: Vec<String>,
	/// The normalized locations.
	locations: Vec<Location>,
	options: TestOptions,
	midpoint: Option<&'p MidpointFn<'a>>,
}

/// Loads the inputs and calls `f` with the glyph sets and the options; or
/// returns `None` if there are fewer than two masters.
fn prepare<R>(
	args: &Args,
	show_progress: bool,
	f: impl FnOnce(Prepared<'_, '_>) -> Result<R>,
) -> Result<Option<R>> {
	let mut sources = load(args, show_progress)?;

	if sources.sparse.is_none() {
		sources.sparse = Some(vec![false; sources.ufo_sets.len()]);
	}
	let font_count = sources.ufo_sets.len()
		+ sources
			.variable
			.as_ref()
			.map_or(0, |(_, vf)| vf.masters.len() + 1);
	if sources.variable.is_some() {
		sources.sparse = Some(vec![false; font_count]);
	}
	if font_count < 2 {
		log::warn!("Font file does not seem to be variable. Nothing to check.");
		return Ok(None);
	}

	// The glyph sets.
	let Sources {
		glyphs,
		mut names,
		mut locations,
		sparse,
		discrete_axes,
		upem,
		ignore_missing,
		axis_triples,
		mut variable,
		ufo_sets,
		mut fonts,
	} = sources;
	let mut sparse = sparse.unwrap_or_default();
	let mut variable_default: Option<TtGlyphSet<'_>> = None;
	let mut variable_masters: Vec<(BTreeMap<String, f64>, IndexSet<String>)> = Vec::new();
	if let Some((font, vf)) = variable.as_mut() {
		variable_default = Some(TtGlyphSet::new(font)?);
		variable_masters = std::mem::take(&mut vf.masters);
	}
	let mut tt_sets: Vec<Option<TtGlyphSet<'_>>> = Vec::new();
	for font in &mut fonts {
		tt_sets.push(match font {
			Some(font) => Some(TtGlyphSet::new(font)?),
			None => None,
		});
	}
	let located: Vec<LocatedGlyphSet<'_, '_>> = match &variable_default {
		Some(default) => variable_masters
			.iter()
			.map(|(loc, _)| LocatedGlyphSet {
				glyph_set: default,
				location: loc.clone(),
			})
			.collect(),
		None => Vec::new(),
	};
	let mut glyph_sets: Vec<Option<MasterGlyphSet<'_>>> = Vec::new();
	if let Some(default) = &variable_default {
		glyph_sets.push(Some(MasterGlyphSet::new(default, default.keys().to_vec())));
		for (set, (_, keys)) in located.iter().zip(&variable_masters) {
			glyph_sets.push(Some(MasterGlyphSet::new(
				set,
				keys.iter().cloned().collect(),
			)));
		}
	}
	for (ufo, tt) in ufo_sets.iter().zip(&tt_sets) {
		let inner: &dyn InterpolatableGlyphSet = match (ufo, tt) {
			(_, Some(tt)) => tt,
			(Some(ufo), None) => ufo,
			(None, None) => continue,
		};
		glyph_sets.push(Some(MasterGlyphSet::new(inner, inner.glyph_names())));
	}
	if args.show_graph {
		// `glyphsets.append(None)`
		glyph_sets = glyph_sets.iter().map(|_| None).collect();
	}

	if let Some(accepted) = &args.name {
		let accepted: HashSet<&String> = accepted.iter().collect();
		let keep: Vec<bool> = names.iter().map(|n| accepted.contains(n)).collect();
		// `zip` stops at the shorter list.
		let filter =
			|len: usize| -> Vec<bool> { (0..len).map(|i| keep.get(i) == Some(&true)).collect() };
		let mut it = filter(glyph_sets.len()).into_iter();
		glyph_sets.retain(|_| it.next().unwrap_or(false));
		let mut it = filter(locations.len()).into_iter();
		locations.retain(|_| it.next().unwrap_or(false));
		let mut it = filter(sparse.len()).into_iter();
		sparse.retain(|_| it.next().unwrap_or(false));
		names.retain(|n| accepted.contains(n));
	}

	// Normalize locations
	let mut normalized_locations: Vec<Location> = Vec::new();
	for loc in &locations {
		let mut out: Location = Vec::new();
		for (tag, triple) in &axis_triples {
			let v = loc
				.iter()
				.find(|(k, _)| k == tag)
				.map_or(triple.1, |(_, v)| *v);
			let v = normalize_value_decreasing(v, *triple, false)
				.map_err(|e| InterpolatableError::Value(e.to_string()))?;
			out.push((tag.clone(), v));
		}
		for (k, v) in loc {
			if discrete_axes.contains(k) {
				match out.iter_mut().find(|(key, _)| key == k) {
					Some(entry) => entry.1 = *v,
					None => out.push((k.clone(), *v)),
				}
			}
		}
		normalized_locations.push(out);
	}

	let glyph_sets: Vec<MasterGlyphSet<'_>> = glyph_sets.into_iter().flatten().collect();
	let glyphs: Vec<String> = match glyphs.filter(|g| !g.is_empty()) {
		Some(g) => g,
		None if args.show_graph => Vec::new(),
		None => {
			let set: BTreeSet<String> = glyph_sets
				.iter()
				.flat_map(|g| g.keys.iter().cloned())
				.collect();
			set.into_iter().collect()
		}
	};
	// The glyphs missing from a master are `None`; `MasterGlyphSet` already
	// treats them so.

	let tolerance = match args.tolerance {
		Some(t) if t != 0.0 => t,
		_ => DEFAULT_TOLERANCE,
	};
	let kinkiness = args.kinkiness.unwrap_or(DEFAULT_KINKINESS);
	let options = TestOptions {
		ignore_missing,
		locations: Some(normalized_locations.clone()),
		sparse: Some(sparse),
		tolerance,
		kinkiness,
		upem,
		show_all: args.show_all,
		discrete_axes,
		parents_and_order: None,
	};
	// `midpointFunc`: the variable font at a normalized location.
	let midpoint = variable_default.as_ref().map(|default| {
		move |location: &Location| -> Result<Box<dyn InterpolatableGlyphSet + '_>> {
			Ok(Box::new(LocatedGlyphSet {
				glyph_set: default,
				location: location.iter().cloned().collect(),
			}))
		}
	});
	let sets: Vec<&dyn InterpolatableGlyphSet> = glyph_sets
		.iter()
		.map(|g| g as &dyn InterpolatableGlyphSet)
		.collect();
	let result = f(Prepared {
		glyph_sets: &sets,
		glyphs,
		names,
		locations: normalized_locations,
		options,
		midpoint: midpoint.as_ref().map(|m| m as &MidpointFn<'_>),
	})?;
	Ok(Some(result))
}

/// `main(args)`: checks the fonts given on the command line, writes the report
/// to `out` (or to `--output`), and returns the problems, sorted by
/// [`sort_problems`], or `None` if there are none.
///
/// With `--jobs`, the glyphs are checked in batches by worker threads, each
/// with its own copy of the fonts, as fontTools' worker processes do; the
/// report is the same as with a single process.
///
/// LENIENT(L40): the PDF, PostScript and HTML reports, and `.glyphs` sources, are
/// not supported.
pub fn run(args: &[&str], out: &mut dyn Write) -> Result<Option<Problems>> {
	let args = parse_args(args)?;
	if args.help {
		COMMAND.print_help(out)?;
		return Ok(None);
	}
	for (option, value) in [
		("--pdf", &args.pdf),
		("--ps", &args.ps),
		("--html", &args.html),
	] {
		if value.is_some() {
			return Err(InterpolatableError::Unsupported(format!(
				"{option}: the PDF, PostScript and HTML reports are not supported"
			)));
		}
	}
	let show_progress = args.progress && !args.quiet;

	let result = prepare(&args, show_progress, |prepared| {
		if args.show_graph {
			let (parents, order) = find_parents_and_order(
				prepared.names.len().max(prepared.glyph_sets.len()),
				Some(&prepared.locations),
				&prepared.options.discrete_axes,
			)?;
			match &args.output {
				None => print_master_tree(
					&parents,
					&order,
					&prepared.names,
					&prepared.locations,
					&prepared.options.discrete_axes,
					out,
				)?,
				Some(path) => {
					let mut file =
						std::io::BufWriter::new(std::fs::File::create(ensure_parent_dir(path)?)?);
					print_master_tree(
						&parents,
						&order,
						&prepared.names,
						&prepared.locations,
						&prepared.options.discrete_axes,
						&mut file,
					)?;
					file.flush()?;
				}
			}
			return Ok(None);
		}
		check(&args, prepared, show_progress, out)
	})?;
	Ok(result.flatten())
}

/// The output of the problems as they are found.
struct Report<'w> {
	f: &'w mut dyn Write,
	json: bool,
	quiet: bool,
	problems: Problems,
	last_glyph_name: Option<String>,
	last_master_idxs: Option<Vec<usize>>,
}

impl Report<'_> {
	fn add(&mut self, glyph_name: &str, p: Problem) -> Result<()> {
		if !self.quiet && !self.json {
			if self.last_glyph_name.as_deref() != Some(glyph_name) {
				writeln!(self.f, "Glyph {glyph_name} was not compatible:")?;
				self.last_glyph_name = Some(glyph_name.to_owned());
				self.last_master_idxs = None;
			}
			let master_idxs = p.master_indices();
			if self.last_master_idxs.as_ref() != Some(&master_idxs) {
				writeln!(self.f, "  Masters: {}:", p.master_names().join(", "))?;
				self.last_master_idxs = Some(master_idxs);
			}
			write_problem(self.f, &p)?;
		}
		self.problems
			.entry(glyph_name.to_owned())
			.or_default()
			.push(p);
		Ok(())
	}
}

/// The rest of `main`, after the glyph sets are prepared: checks the glyphs and
/// writes the report.
fn check(
	args: &Args,
	prepared: Prepared<'_, '_>,
	show_progress: bool,
	out: &mut dyn Write,
) -> Result<Option<Problems>> {
	log::info!("Running on {} glyphsets", prepared.glyph_sets.len());
	log::info!("Locations: {:?}", prepared.locations);
	let mut progress = Progress::new("Checking glyphs", prepared.glyphs.len(), show_progress);
	// With a progress bar, all the problems are found before the report is
	// written: finish the bar before writing diagnostics to the same terminal.
	let collecting = progress.is_some();
	let mut collected: Vec<(String, Problem)> = Vec::new();

	let mut file;
	let f: &mut dyn Write = match &args.output {
		None => out,
		Some(path) => {
			file = std::io::BufWriter::new(std::fs::File::create(ensure_parent_dir(path)?)?);
			&mut file
		}
	};
	let mut report = Report {
		f,
		json: args.json,
		quiet: args.quiet,
		problems: Problems::new(),
		last_glyph_name: None,
		last_master_idxs: None,
	};

	{
		let mut sink = |glyph_name: &str, problem: Problem| -> Result<()> {
			if collecting {
				collected.push((glyph_name.to_owned(), problem));
				Ok(())
			} else {
				report.add(glyph_name, problem)
			}
		};
		let mut advance = |glyph_name: &str| {
			if let Some(progress) = &mut progress {
				progress.advance(glyph_name);
			}
		};
		if args.jobs == 1 {
			test_gen_with(
				prepared.glyph_sets,
				Some(&prepared.glyphs),
				Some(&prepared.names),
				&prepared.options,
				TestHooks {
					progress: Some(&mut advance),
					midpoint: prepared.midpoint,
				},
				&mut sink,
			)?;
		} else {
			parallel_test_gen(
				args,
				prepared.glyph_sets.len(),
				&prepared.glyphs,
				&prepared.names,
				&prepared.options,
				args.jobs,
				&mut advance,
				&mut sink,
			)?;
		}
	}
	for (glyph_name, problem) in collected {
		report.add(&glyph_name, problem)?;
	}
	if !args.quiet && args.json {
		writeln!(report.f, "{}", problems_to_json(&report.problems))?;
	}
	report.f.flush()?;

	let problems = sort_problems(report.problems);
	Ok(if problems.is_empty() {
		None
	} else {
		Some(problems)
	})
}

/// The problems of a batch of glyphs, from a worker.
type BatchResult = Result<Vec<(String, Problem)>>;

/// `_parallel_test_gen(glyphsets, options, jobs, worker_args)`: checks the
/// glyphs in batches with `jobs` worker threads, and passes the problems to
/// `sink` in the order of the glyphs.
///
/// Each worker loads its own copy of the fonts (`_init_worker`, as with
/// spawned processes), and reports the masters by their indices; their names
/// are filled in here.
#[allow(clippy::too_many_arguments)]
fn parallel_test_gen(
	args: &Args,
	master_count: usize,
	glyphs: &[String],
	names: &[String],
	options: &TestOptions,
	jobs: usize,
	progress: &mut dyn FnMut(&str),
	sink: &mut dyn FnMut(&str, Problem) -> Result<()>,
) -> Result<()> {
	if glyphs.is_empty() {
		return Ok(());
	}
	let jobs = jobs.min(glyphs.len());
	let parents_and_order = find_parents_and_order(
		master_count,
		options.locations.as_deref(),
		&options.discrete_axes,
	)?;
	let batch_size = 1.max(8.min(glyphs.len().div_ceil(jobs * 8)));
	let batches: Vec<&[String]> = glyphs.chunks(batch_size).collect();

	// `main(args, _prepare=True)` in each worker.
	let mut worker_args = args.clone();
	worker_args.quiet = true;
	worker_args.jobs = 1;
	let worker_args = &worker_args;
	let parents_and_order = &parents_and_order;
	let batches = &batches;
	let next = AtomicUsize::new(0);
	let cancelled = AtomicBool::new(false);
	let (next, cancelled) = (&next, &cancelled);

	std::thread::scope(|scope| {
		let (tx, rx) = std::sync::mpsc::channel::<(usize, BatchResult)>();
		for _ in 0..jobs {
			let tx = tx.clone();
			scope.spawn(move || {
				let result = prepare(worker_args, false, |prepared| {
					let mut options = prepared.options.clone();
					options.parents_and_order = Some(parents_and_order.clone());
					let indices: Vec<String> = (0..prepared.glyph_sets.len())
						.map(|i| i.to_string())
						.collect();
					while !cancelled.load(Ordering::Relaxed) {
						let index = next.fetch_add(1, Ordering::Relaxed);
						let Some(batch) = batches.get(index) else {
							break;
						};
						let mut problems = Vec::new();
						let result = test_gen_with(
							prepared.glyph_sets,
							Some(batch),
							Some(&indices),
							&options,
							TestHooks {
								progress: None,
								midpoint: prepared.midpoint,
							},
							&mut |glyph_name, problem| {
								problems.push((glyph_name.to_owned(), problem));
								Ok(())
							},
						)
						.map(|()| problems);
						let failed = result.is_err();
						if tx.send((index, result)).is_err() || failed {
							break;
						}
					}
					Ok(())
				});
				if let Err(e) = result {
					let _ = tx.send((usize::MAX, Err(e)));
				}
			});
		}
		drop(tx);

		let mut pending: BTreeMap<usize, Vec<(String, Problem)>> = BTreeMap::new();
		let mut next_batch = 0;
		let outcome = (|| -> Result<()> {
			for (index, result) in &rx {
				let problems = result?;
				for glyph in batches[index].iter() {
					progress(glyph);
				}
				pending.insert(index, problems);
				while let Some(problems) = pending.remove(&next_batch) {
					for (glyph, mut problem) in problems {
						rename_masters(&mut problem, names)?;
						sink(&glyph, problem)?;
					}
					next_batch += 1;
				}
			}
			if next_batch < batches.len() {
				return Err(InterpolatableError::Value(
					"A worker stopped before checking all glyphs".into(),
				));
			}
			Ok(())
		})();
		if outcome.is_err() {
			cancelled.store(true, Ordering::Relaxed);
		}
		outcome
	})
}

/// Replaces the indices that name the masters of a problem from a worker by
/// their names.
fn rename_masters(problem: &mut Problem, names: &[String]) -> Result<()> {
	let name = |i: usize| {
		names
			.get(i)
			.cloned()
			.ok_or_else(|| InterpolatableError::Type("IndexError: list index out of range".into()))
	};
	match problem {
		Problem::Missing { master, master_idx }
		| Problem::OpenPath {
			master, master_idx, ..
		} => *master = name(*master_idx)?,
		Problem::Nothing { masters }
		| Problem::PathCount { masters, .. }
		| Problem::NodeCount { masters, .. }
		| Problem::NodeIncompatibility { masters, .. }
		| Problem::ContourOrder { masters, .. }
		| Problem::WrongStartPoint { masters, .. }
		| Problem::Kink { masters, .. }
		| Problem::Underweight { masters, .. }
		| Problem::Overweight { masters, .. } => {
			masters.master_1 = name(masters.master_1_idx)?;
			masters.master_2 = name(masters.master_2_idx)?;
		}
	}
	Ok(())
}

/// The line of a problem in the text report.
fn write_problem(f: &mut dyn Write, p: &Problem) -> Result<()> {
	let list = |v: &[usize]| {
		let items: Vec<String> = v.iter().map(usize::to_string).collect();
		format!("[{}]", items.join(", "))
	};
	match p {
		Problem::Missing { master, .. } => writeln!(f, "    Glyph was missing in master {master}")?,
		Problem::OpenPath { master, .. } => {
			writeln!(f, "    Glyph has an open path in master {master}")?;
		}
		Problem::PathCount {
			masters,
			value_1,
			value_2,
		} => writeln!(
			f,
			"    Path count differs: {value_1} in {}, {value_2} in {}",
			masters.master_1, masters.master_2
		)?,
		Problem::NodeCount {
			path,
			masters,
			value_1,
			value_2,
		} => writeln!(
			f,
			"    Node count differs in path {path}: {value_1} in {}, {value_2} in {}",
			masters.master_1, masters.master_2
		)?,
		Problem::NodeIncompatibility {
			path,
			node,
			masters,
			value_1,
			value_2,
		} => writeln!(
			f,
			"    Node {node} incompatible in path {path}: {value_1} in {}, {value_2} in {}",
			masters.master_1, masters.master_2
		)?,
		Problem::ContourOrder {
			masters,
			value_1,
			value_2,
			..
		} => writeln!(
			f,
			"    Contour order differs: {} in {}, {} in {}",
			list(value_1),
			masters.master_1,
			list(value_2),
			masters.master_2
		)?,
		Problem::WrongStartPoint {
			contour,
			masters,
			value_1,
			value_2,
			reversed,
			..
		} => writeln!(
			f,
			"    Contour {contour} start point differs: {value_1} in {}, {value_2} in {}; reversed: {}",
			masters.master_1,
			masters.master_2,
			if *reversed { "True" } else { "False" }
		)?,
		Problem::Underweight {
			contour, masters, ..
		} => writeln!(
			f,
			"    Contour {contour} interpolation is underweight: {}, {}",
			masters.master_1, masters.master_2
		)?,
		Problem::Overweight {
			contour, masters, ..
		} => writeln!(
			f,
			"    Contour {contour} interpolation is overweight: {}, {}",
			masters.master_1, masters.master_2
		)?,
		Problem::Kink {
			contour,
			masters,
			value,
			..
		} => writeln!(
			f,
			"    Contour {contour} has a kink at {value}: {}, {}",
			masters.master_1, masters.master_2
		)?,
		Problem::Nothing { masters } => writeln!(
			f,
			"    Showing {} and {}",
			masters.master_1, masters.master_2
		)?,
	}
	Ok(())
}
