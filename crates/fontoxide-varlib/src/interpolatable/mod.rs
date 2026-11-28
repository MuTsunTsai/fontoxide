//! Port of `fontTools.varLib.interpolatable`: finds wrong contour order
//! between masters, and other interpolatability (or lack thereof) issues.
//!
//! | fontoxide                 | fontTools                                          |
//! |---------------------------|----------------------------------------------------|
//! | this module               | `fontTools.varLib.interpolatable`                  |
//! | [`helpers`]               | `fontTools.varLib.interpolatableHelpers`           |
//! | [`test_contour_order()`]  | `fontTools.varLib.interpolatableTestContourOrder`  |
//! | [`test_starting_point()`] | `fontTools.varLib.interpolatableTestStartingPoint` |
//! | [`scipy`]                 | the SciPy routine fontTools uses                   |
//!
//! fontTools uses SciPy, when installed, for the minimum-cost matching of
//! contours; the `interpolatable` extra of fontTools installs it. Like the
//! rest of fontoxide, this module matches fontTools with all its extras: the
//! SciPy routine is ported exactly (see [`scipy`]), and the fallback fontTools
//! takes without SciPy is not.
//!
//! The PDF, PostScript and HTML reports (`interpolatablePlot`, which needs
//! cairo) are not ported; the text and JSON reports, and the master tree of
//! `--show-graph`, are. fontTools' worker processes (`--jobs`) are threads
//! here, with the same report.

mod cli;
pub mod helpers;
pub mod scipy;
mod test_contour_order;
mod test_starting_point;

use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;

use fontoxide_misc::complex::Complex;
use fontoxide_misc::py;
use fontoxide_pens::area_pen::AreaPen;
use fontoxide_pens::point_pen::SegmentToPointPen;
use fontoxide_pens::recording_pen::{
	DecomposingRecordingPen, PenOp, RecordingPen, lerp_recordings, replay_recording,
};
use fontoxide_pens::statistics_pen::{Statistics, StatisticsControlPen, StatisticsPen};
use fontoxide_pens::{Pen, Point};
use indexmap::IndexMap;

pub use cli::{main, print_master_tree, run};
pub use helpers::{
	ContourVector, Isomorphism, Location, LocationLabeler, PerContourOrComponentPen,
	SimpleRecordingPointPen, add_isomorphisms, contour_vector_from_stats, find_parents_and_order,
	matching_for_vectors, sort_problems,
};
pub use test_contour_order::test_contour_order;
pub use test_starting_point::test_starting_point;

/// `DEFAULT_TOLERANCE`.
pub const DEFAULT_TOLERANCE: f64 = 0.95;
/// `DEFAULT_KINKINESS`.
pub const DEFAULT_KINKINESS: f64 = 0.5;
/// `DEFAULT_KINKINESS_LENGTH`: a ratio of the UPEM.
pub const DEFAULT_KINKINESS_LENGTH: f64 = 0.002;
/// `DEFAULT_UPEM`.
pub const DEFAULT_UPEM: f64 = 1000.0;

/// An error while checking interpolatability.
#[derive(Debug, thiserror::Error)]
pub enum InterpolatableError {
	/// A font could not be read.
	#[error(transparent)]
	Font(#[from] fontoxide_ttlib::Error),
	/// A UFO could not be read (`UFOLibError`).
	#[error(transparent)]
	Ufo(#[from] fontoxide_ufolib::UfoLibError),
	/// A designspace could not be read.
	#[error(transparent)]
	DesignSpace(#[from] fontoxide_designspacelib::DesignSpaceDocumentError),
	/// A glyph could not be drawn.
	#[error(transparent)]
	Pen(#[from] fontoxide_pens::Error),
	/// A file could not be read or written.
	#[error(transparent)]
	Io(#[from] std::io::Error),
	/// A wrong command line (`argparse` errors).
	#[error("{0}")]
	Usage(String),
	/// `AssertionError`.
	#[error("AssertionError: {0}")]
	Assertion(String),
	/// `ValueError`.
	#[error("{0}")]
	Value(String),
	/// `TypeError`, `KeyError`, `AttributeError`, `ZeroDivisionError` and the
	/// like: the input is not what fontTools expects.
	#[error("{0}")]
	Type(String),
	/// A feature that is not ported: the PDF, PostScript and HTML reports, and
	/// `.glyphs` sources.
	#[error("{0}")]
	Unsupported(String),
}

/// A `Result` with an [`InterpolatableError`].
pub type Result<T> = std::result::Result<T, InterpolatableError>;

/// The kinds of problems (`InterpolatableProblem`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProblemType {
	/// `NOTHING`: shown with `--show-all` only.
	Nothing,
	/// `MISSING`.
	Missing,
	/// `OPEN_PATH`.
	OpenPath,
	/// `PATH_COUNT`.
	PathCount,
	/// `NODE_COUNT`.
	NodeCount,
	/// `NODE_INCOMPATIBILITY`.
	NodeIncompatibility,
	/// `CONTOUR_ORDER`.
	ContourOrder,
	/// `WRONG_START_POINT`.
	WrongStartPoint,
	/// `KINK`.
	Kink,
	/// `UNDERWEIGHT`.
	Underweight,
	/// `OVERWEIGHT`: never reported; the check is disabled in fontTools.
	Overweight,
}

impl ProblemType {
	/// The name fontTools uses, such as `"wrong_start_point"`.
	pub fn as_str(self) -> &'static str {
		match self {
			ProblemType::Nothing => "nothing",
			ProblemType::Missing => "missing",
			ProblemType::OpenPath => "open_path",
			ProblemType::PathCount => "path_count",
			ProblemType::NodeCount => "node_count",
			ProblemType::NodeIncompatibility => "node_incompatibility",
			ProblemType::ContourOrder => "contour_order",
			ProblemType::WrongStartPoint => "wrong_start_point",
			ProblemType::Kink => "kink",
			ProblemType::Underweight => "underweight",
			ProblemType::Overweight => "overweight",
		}
	}
}

/// The two masters a problem is about: `master_1`, `master_2`,
/// `master_1_idx` and `master_2_idx`.
#[derive(Debug, Clone, PartialEq)]
pub struct MasterPair {
	/// `master_1`: the name of the parent master.
	pub master_1: String,
	/// `master_2`: the name of the master compared to it.
	pub master_2: String,
	/// `master_1_idx`.
	pub master_1_idx: usize,
	/// `master_2_idx`.
	pub master_2_idx: usize,
}

/// A problem: one of the dictionaries that fontTools reports, with its keys
/// in the same order.
#[derive(Debug, Clone, PartialEq)]
pub enum Problem {
	/// `nothing`: a pair of masters, with `--show-all`.
	Nothing {
		/// The masters.
		masters: MasterPair,
	},
	/// `missing`: the glyph is not in a master.
	Missing {
		/// `master`.
		master: String,
		/// `master_idx`.
		master_idx: usize,
	},
	/// `open_path`: a contour of the glyph is open.
	OpenPath {
		/// `master`.
		master: String,
		/// `master_idx`.
		master_idx: usize,
		/// `contour`.
		contour: usize,
	},
	/// `path_count`: the numbers of contours (and components) differ.
	PathCount {
		/// The masters.
		masters: MasterPair,
		/// `value_1`.
		value_1: usize,
		/// `value_2`.
		value_2: usize,
	},
	/// `node_count`: the numbers of segments of a path differ.
	NodeCount {
		/// `path`.
		path: usize,
		/// The masters.
		masters: MasterPair,
		/// `value_1`.
		value_1: usize,
		/// `value_2`.
		value_2: usize,
	},
	/// `node_incompatibility`: the types of a segment differ.
	NodeIncompatibility {
		/// `path`.
		path: usize,
		/// `node`.
		node: usize,
		/// The masters.
		masters: MasterPair,
		/// `value_1`: the pen method, such as `"lineTo"`.
		value_1: String,
		/// `value_2`.
		value_2: String,
	},
	/// `contour_order`: the contours seem to be in a different order.
	ContourOrder {
		/// The masters.
		masters: MasterPair,
		/// `value_1`: `0..n`.
		value_1: Vec<usize>,
		/// `value_2`: the matching contours of the second master.
		value_2: Vec<usize>,
		/// `tolerance`.
		tolerance: f64,
	},
	/// `wrong_start_point`: a contour seems to start at another point.
	WrongStartPoint {
		/// `contour`.
		contour: usize,
		/// The masters.
		masters: MasterPair,
		/// `value_1`: always 0.
		value_1: usize,
		/// `value_2`: the proposed starting point.
		value_2: usize,
		/// `reversed`.
		reversed: bool,
		/// `tolerance`.
		tolerance: f64,
	},
	/// `kink`: a smooth point becomes a corner halfway.
	Kink {
		/// `contour`.
		contour: usize,
		/// The masters.
		masters: MasterPair,
		/// `value`: the point.
		value: usize,
		/// `tolerance`.
		tolerance: f64,
		/// `actual_midpoint`: the kink was confirmed at the actual midpoint
		/// of the masters (the key is only present when true).
		actual_midpoint: bool,
	},
	/// `underweight`: the contour is thinner halfway.
	Underweight {
		/// `contour`.
		contour: usize,
		/// The masters.
		masters: MasterPair,
		/// `tolerance`.
		tolerance: f64,
		/// `actual_midpoint`: the contour was confirmed to be thinner at the
		/// actual midpoint of the masters (the key is only present when true).
		actual_midpoint: bool,
	},
	/// `overweight`: the contour is thicker halfway (never reported).
	Overweight {
		/// `contour`.
		contour: usize,
		/// The masters.
		masters: MasterPair,
		/// `tolerance`.
		tolerance: f64,
	},
}

/// The problems by glyph name, in the order they were found (or sorted by
/// [`sort_problems`]).
pub type Problems = IndexMap<String, Vec<Problem>>;

impl Problem {
	/// `type`.
	pub fn kind(&self) -> ProblemType {
		match self {
			Problem::Nothing { .. } => ProblemType::Nothing,
			Problem::Missing { .. } => ProblemType::Missing,
			Problem::OpenPath { .. } => ProblemType::OpenPath,
			Problem::PathCount { .. } => ProblemType::PathCount,
			Problem::NodeCount { .. } => ProblemType::NodeCount,
			Problem::NodeIncompatibility { .. } => ProblemType::NodeIncompatibility,
			Problem::ContourOrder { .. } => ProblemType::ContourOrder,
			Problem::WrongStartPoint { .. } => ProblemType::WrongStartPoint,
			Problem::Kink { .. } => ProblemType::Kink,
			Problem::Underweight { .. } => ProblemType::Underweight,
			Problem::Overweight { .. } => ProblemType::Overweight,
		}
	}

	/// `tolerance`, if the problem has one.
	pub fn tolerance(&self) -> Option<f64> {
		match self {
			Problem::ContourOrder { tolerance, .. }
			| Problem::WrongStartPoint { tolerance, .. }
			| Problem::Kink { tolerance, .. }
			| Problem::Underweight { tolerance, .. }
			| Problem::Overweight { tolerance, .. } => Some(*tolerance),
			_ => None,
		}
	}

	/// The masters of a problem about a pair of masters.
	pub fn masters(&self) -> Option<&MasterPair> {
		match self {
			Problem::Missing { .. } | Problem::OpenPath { .. } => None,
			Problem::Nothing { masters }
			| Problem::PathCount { masters, .. }
			| Problem::NodeCount { masters, .. }
			| Problem::NodeIncompatibility { masters, .. }
			| Problem::ContourOrder { masters, .. }
			| Problem::WrongStartPoint { masters, .. }
			| Problem::Kink { masters, .. }
			| Problem::Underweight { masters, .. }
			| Problem::Overweight { masters, .. } => Some(masters),
		}
	}

	/// The indices of the masters (`(master_idx,)` or `(master_1_idx,
	/// master_2_idx)`).
	pub fn master_indices(&self) -> Vec<usize> {
		match self {
			Problem::Missing { master_idx, .. } | Problem::OpenPath { master_idx, .. } => {
				vec![*master_idx]
			}
			_ => self
				.masters()
				.map(|m| vec![m.master_1_idx, m.master_2_idx])
				.unwrap_or_default(),
		}
	}

	/// The names of the masters (`(master,)` or `(master_1, master_2)`).
	pub fn master_names(&self) -> Vec<&str> {
		match self {
			Problem::Missing { master, .. } | Problem::OpenPath { master, .. } => vec![master],
			_ => self
				.masters()
				.map(|m| vec![m.master_1.as_str(), m.master_2.as_str()])
				.unwrap_or_default(),
		}
	}

	/// The problem as `json.dumps` writes the dictionary.
	pub fn to_json(&self) -> String {
		let mut out = String::from("{");
		let mut first = true;
		let mut key = |out: &mut String, k: &str| {
			if !first {
				out.push_str(", ");
			}
			first = false;
			out.push_str(&json_string(k));
			out.push_str(": ");
		};
		key(&mut out, "type");
		out.push_str(&json_string(self.kind().as_str()));
		let masters = |out: &mut String, key: &mut dyn FnMut(&mut String, &str), m: &MasterPair| {
			key(out, "master_1");
			out.push_str(&json_string(&m.master_1));
			key(out, "master_2");
			out.push_str(&json_string(&m.master_2));
			key(out, "master_1_idx");
			let _ = write!(out, "{}", m.master_1_idx);
			key(out, "master_2_idx");
			let _ = write!(out, "{}", m.master_2_idx);
		};
		let int = |out: &mut String, key: &mut dyn FnMut(&mut String, &str), k: &str, v: usize| {
			key(out, k);
			let _ = write!(out, "{v}");
		};
		let float = |out: &mut String, key: &mut dyn FnMut(&mut String, &str), k: &str, v: f64| {
			key(out, k);
			out.push_str(&json_float(v));
		};
		let list =
			|out: &mut String, key: &mut dyn FnMut(&mut String, &str), k: &str, v: &[usize]| {
				key(out, k);
				out.push('[');
				for (i, x) in v.iter().enumerate() {
					if i > 0 {
						out.push_str(", ");
					}
					let _ = write!(out, "{x}");
				}
				out.push(']');
			};
		match self {
			Problem::Nothing { masters: m } => masters(&mut out, &mut key, m),
			Problem::Missing { master, master_idx } => {
				key(&mut out, "master");
				out.push_str(&json_string(master));
				int(&mut out, &mut key, "master_idx", *master_idx);
			}
			Problem::OpenPath {
				master,
				master_idx,
				contour,
			} => {
				key(&mut out, "master");
				out.push_str(&json_string(master));
				int(&mut out, &mut key, "master_idx", *master_idx);
				int(&mut out, &mut key, "contour", *contour);
			}
			Problem::PathCount {
				masters: m,
				value_1,
				value_2,
			} => {
				masters(&mut out, &mut key, m);
				int(&mut out, &mut key, "value_1", *value_1);
				int(&mut out, &mut key, "value_2", *value_2);
			}
			Problem::NodeCount {
				path,
				masters: m,
				value_1,
				value_2,
			} => {
				int(&mut out, &mut key, "path", *path);
				masters(&mut out, &mut key, m);
				int(&mut out, &mut key, "value_1", *value_1);
				int(&mut out, &mut key, "value_2", *value_2);
			}
			Problem::NodeIncompatibility {
				path,
				node,
				masters: m,
				value_1,
				value_2,
			} => {
				int(&mut out, &mut key, "path", *path);
				int(&mut out, &mut key, "node", *node);
				masters(&mut out, &mut key, m);
				key(&mut out, "value_1");
				out.push_str(&json_string(value_1));
				key(&mut out, "value_2");
				out.push_str(&json_string(value_2));
			}
			Problem::ContourOrder {
				masters: m,
				value_1,
				value_2,
				tolerance,
			} => {
				masters(&mut out, &mut key, m);
				list(&mut out, &mut key, "value_1", value_1);
				list(&mut out, &mut key, "value_2", value_2);
				float(&mut out, &mut key, "tolerance", *tolerance);
			}
			Problem::WrongStartPoint {
				contour,
				masters: m,
				value_1,
				value_2,
				reversed,
				tolerance,
			} => {
				int(&mut out, &mut key, "contour", *contour);
				masters(&mut out, &mut key, m);
				int(&mut out, &mut key, "value_1", *value_1);
				int(&mut out, &mut key, "value_2", *value_2);
				key(&mut out, "reversed");
				out.push_str(if *reversed { "true" } else { "false" });
				float(&mut out, &mut key, "tolerance", *tolerance);
			}
			Problem::Kink {
				contour,
				masters: m,
				value,
				tolerance,
				actual_midpoint,
			} => {
				int(&mut out, &mut key, "contour", *contour);
				masters(&mut out, &mut key, m);
				int(&mut out, &mut key, "value", *value);
				float(&mut out, &mut key, "tolerance", *tolerance);
				if *actual_midpoint {
					key(&mut out, "actual_midpoint");
					out.push_str("true");
				}
			}
			Problem::Underweight {
				contour,
				masters: m,
				tolerance,
				actual_midpoint,
			} => {
				int(&mut out, &mut key, "contour", *contour);
				masters(&mut out, &mut key, m);
				float(&mut out, &mut key, "tolerance", *tolerance);
				if *actual_midpoint {
					key(&mut out, "actual_midpoint");
					out.push_str("true");
				}
			}
			Problem::Overweight {
				contour,
				masters: m,
				tolerance,
			} => {
				int(&mut out, &mut key, "contour", *contour);
				masters(&mut out, &mut key, m);
				float(&mut out, &mut key, "tolerance", *tolerance);
			}
		}
		out.push('}');
		out
	}
}

/// `json.dumps(problems)`: the problems by glyph name.
pub fn problems_to_json(problems: &Problems) -> String {
	let mut out = String::from("{");
	for (i, (name, list)) in problems.iter().enumerate() {
		if i > 0 {
			out.push_str(", ");
		}
		out.push_str(&json_string(name));
		out.push_str(": [");
		for (j, p) in list.iter().enumerate() {
			if j > 0 {
				out.push_str(", ");
			}
			out.push_str(&p.to_json());
		}
		out.push(']');
	}
	out.push('}');
	out
}

/// A string as `json.dumps` writes it, with `ensure_ascii`.
fn json_string(s: &str) -> String {
	let mut out = String::with_capacity(s.len() + 2);
	out.push('"');
	for c in s.chars() {
		match c {
			'"' => out.push_str("\\\""),
			'\\' => out.push_str("\\\\"),
			'\n' => out.push_str("\\n"),
			'\r' => out.push_str("\\r"),
			'\t' => out.push_str("\\t"),
			'\u{8}' => out.push_str("\\b"),
			'\u{c}' => out.push_str("\\f"),
			' '..='~' => out.push(c),
			_ => {
				let mut buf = [0u16; 2];
				for unit in c.encode_utf16(&mut buf) {
					let _ = write!(out, "\\u{unit:04x}");
				}
			}
		}
	}
	out.push('"');
	out
}

/// A float as `json.dumps` writes it.
fn json_float(v: f64) -> String {
	if v.is_nan() {
		"NaN".into()
	} else if v.is_infinite() {
		if v > 0.0 { "Infinity" } else { "-Infinity" }.into()
	} else {
		py::float_repr(v)
	}
}

/// A glyph set of a master, as `interpolatable` uses it: a mapping of glyph
/// names to glyphs, where a glyph may be missing (`None`).
pub trait InterpolatableGlyphSet: fontoxide_pens::GlyphSet {
	/// The glyph names (`keys()`).
	fn glyph_names(&self) -> Vec<String>;

	/// Draws a glyph onto `pen` the way `Glyph` does:
	/// `glyph.draw(pen, outputImpliedClosingLine=True)`, or `glyph.draw(pen)`
	/// for glyphs that do not take the argument. Returns `Ok(false)` if the
	/// glyph is missing.
	fn draw_outline(&self, glyph_name: &str, pen: &mut dyn Pen) -> fontoxide_pens::Result<bool> {
		self.draw_glyph(glyph_name, pen)
	}
}

impl InterpolatableGlyphSet for fontoxide_ttlib::GlyphSet<'_> {
	fn glyph_names(&self) -> Vec<String> {
		self.keys().to_vec()
	}
}

impl InterpolatableGlyphSet for fontoxide_ufolib::GlyphSet {
	fn glyph_names(&self) -> Vec<String> {
		self.keys()
	}

	fn draw_outline(&self, glyph_name: &str, pen: &mut dyn Pen) -> fontoxide_pens::Result<bool> {
		if !self.contains(glyph_name) {
			return Ok(false);
		}
		self.draw(glyph_name, pen, true)?;
		Ok(true)
	}
}

/// Whether an error is one of those `_contour_area` and `Glyph._populate`
/// catch: `ValueError` or `NotImplementedError` (`OpenContourError` among
/// them).
fn is_value_or_not_implemented_error(e: &fontoxide_pens::Error) -> bool {
	match e {
		fontoxide_pens::Error::Usage(m) | fontoxide_pens::Error::Pen(m) => {
			m.starts_with("ValueError")
				|| m.starts_with("NotImplementedError")
				|| m.ends_with("not defined on open contours.")
		}
		_ => false,
	}
}

/// `_record_glyph(glyph, glyphset)`: the recording of each contour or
/// component of a glyph, or `None` if the glyph is missing.
fn record_glyph(
	glyph_set: &dyn InterpolatableGlyphSet,
	glyph_name: &str,
) -> Result<Option<Vec<RecordingPen>>> {
	let mut pen = PerContourOrComponentPen::default();
	if !glyph_set.draw_outline(glyph_name, &mut pen)? {
		return Ok(None);
	}
	Ok(Some(pen.into_value()))
}

/// `_contour_area(recording, glyphset)`: the signed area of a recording, or
/// `None` if it cannot be computed (an open contour, say).
fn contour_area(
	recording: &[PenOp],
	glyph_set: Option<&dyn fontoxide_pens::GlyphSet>,
) -> fontoxide_pens::Result<Option<f64>> {
	let mut pen = AreaPen::new_area(glyph_set);
	match replay_recording(recording, &mut pen) {
		Ok(()) => Ok(Some(pen.value())),
		Err(e) if is_value_or_not_implemented_error(&e) => Ok(None),
		Err(e) => Err(e),
	}
}

/// `_contour_isomorphisms(points)`: the possible starting points of a
/// contour: all its rotations, then all its mirrored rotations.
fn contour_isomorphisms(points: &[(Point, bool)]) -> Vec<Isomorphism> {
	let mut isomorphisms = Vec::new();
	add_isomorphisms(points, &mut isomorphisms, false);
	add_isomorphisms(points, &mut isomorphisms, true);
	isomorphisms
}

/// `_underweight_tolerance(area0, area1, mid_area, tolerance)`.
fn underweight_tolerance(area0: f64, area1: f64, mid_area: f64, tolerance: f64) -> f64 {
	if area0 * area1 <= 0.0 {
		return 1.0;
	}
	let expected = (area0.abs() * area1.abs()).sqrt();
	// Preserve the endpoints' winding: a reversed midpoint has crossed zero
	// area, even if its absolute area has grown again.
	let mid_area = 1.0f64.copysign(area0) * mid_area;
	log::debug!(
		"underweight: midpoint area {}; threshold {}, endpoint areas {}, {}",
		py::format_g(mid_area, 6),
		py::format_g(expected * tolerance, 6),
		py::format_g(area0, 6),
		py::format_g(area1, 6),
	);
	if expected * tolerance <= mid_area + 1e-5 {
		return 1.0;
	}
	// `max(0, mid_area / expected)`: the first of equal values.
	let ratio = mid_area / expected;
	if ratio > 0.0 { ratio } else { 0.0 }
}

/// `_kink_tolerance(d0, d1, tolerance, kinkiness, upem)`.
fn kink_tolerance(d0: Complex, d1: Complex, tolerance: f64, kinkiness: f64, upem: f64) -> f64 {
	if kinkiness == 0.0 {
		return 1.0;
	}
	let t = 0.1;
	let (length0, length1) = (d0.abs(), d1.abs());
	let arc_len = (d0 + d1).abs();
	if length0 == 0.0 || length1 == 0.0 || arc_len == 0.0 {
		return 1.0;
	}
	let cross = d0.re * d1.im - d0.im * d1.re;
	let sin_mid = cross / (length0 * length1);
	if sin_mid.abs() * tolerance * kinkiness <= t {
		return 1.0;
	}
	let deviation = cross.abs() / arc_len;
	let deviation_threshold = upem * DEFAULT_KINKINESS_LENGTH * DEFAULT_KINKINESS / kinkiness;
	if deviation < deviation_threshold || deviation / arc_len > t {
		return 1.0;
	}
	log::debug!(
		"kink: deviation {}; deviation_ratio {}; sin_mid {}",
		py::format_g(deviation, 6),
		py::format_g(deviation / arc_len, 6),
		py::format_g(sin_mid, 6),
	);
	t / (sin_mid.abs() * kinkiness)
}

/// A glyph of a master, analysed (`Glyph`).
///
/// Each contour or component is recorded separately; the lists have an entry
/// per contour or component, `None` where it does not apply (`_fill_in`): the
/// areas and statistics of open contours, and the points of components.
/// fontTools computes the statistics and the isomorphisms lazily
/// (`LazyList`); they are computed here when the glyph is analysed.
#[derive(Debug, Clone, Default)]
pub struct Glyph {
	/// `name`.
	pub name: String,
	/// `doesnt_exist`: the glyph is missing from the master.
	pub doesnt_exist: bool,
	/// `recordings`: the recording of each contour or component.
	pub recordings: Vec<RecordingPen>,
	/// `areas`: the signed area of each contour or (decomposed) component.
	pub areas: Vec<Option<f64>>,
	/// `greenStats`: the statistics of the outline (`StatisticsPen`).
	pub green_stats: Vec<Option<Statistics>>,
	/// `controlStats`: the statistics of the control polygon
	/// (`StatisticsControlPen`).
	pub control_stats: Vec<Option<Statistics>>,
	/// `greenVectors`.
	pub green_vectors: Vec<Option<ContourVector>>,
	/// `controlVectors`.
	pub control_vectors: Vec<Option<ContourVector>>,
	/// `nodeTypes`: the pen methods of each recording.
	pub node_types: Vec<Vec<&'static str>>,
	/// `isomorphisms`: the possible starting points of each contour.
	pub isomorphisms: Vec<Option<Vec<Isomorphism>>>,
	/// `points`: the points of each contour, and whether they are on the curve.
	pub points: Vec<Option<Vec<(Point, bool)>>>,
	/// `openContours`.
	pub open_contours: Vec<bool>,
}

impl Glyph {
	/// `Glyph(glyphname, glyphset)`.
	pub fn new(glyph_name: &str, glyph_set: &dyn InterpolatableGlyphSet) -> Result<Glyph> {
		let mut glyph = Glyph {
			name: glyph_name.to_owned(),
			..Glyph::default()
		};
		glyph.populate(glyph_set)?;
		Ok(glyph)
	}

	/// `_fill_in(ix)`.
	fn fill_in(&mut self, ix: usize) {
		fn fill<T>(list: &mut Vec<Option<T>>, ix: usize) {
			if list.len() == ix {
				list.push(None);
			}
		}
		fill(&mut self.areas, ix);
		fill(&mut self.green_stats, ix);
		fill(&mut self.control_stats, ix);
		fill(&mut self.green_vectors, ix);
		fill(&mut self.control_vectors, ix);
		fill(&mut self.isomorphisms, ix);
		fill(&mut self.points, ix);
	}

	/// `_populate(glyphset)`.
	fn populate(&mut self, glyph_set: &dyn InterpolatableGlyphSet) -> Result<()> {
		let Some(recordings) = record_glyph(glyph_set, &self.name)? else {
			self.doesnt_exist = true;
			return Ok(());
		};
		self.recordings = recordings;
		let components: &dyn fontoxide_pens::GlyphSet = glyph_set;

		for ix in 0..self.recordings.len() {
			let contour = &self.recordings[ix];
			let node_types: Vec<&'static str> = contour.value.iter().map(PenOp::operator).collect();
			self.node_types.push(node_types.clone());
			let first = *node_types.first().ok_or_else(|| {
				InterpolatableError::Type("IndexError: list index out of range".into())
			})?;

			// Reuse the expanded outline of a component for the area and both
			// statistics pens.
			let mut expanded: Option<RecordingPen> = None;
			let mut area = || -> fontoxide_pens::Result<Option<f64>> {
				let stats_contour: &RecordingPen = if first == "addComponent" {
					let mut pen = DecomposingRecordingPen::new(components);
					pen.decomposer.skip_missing_components = true;
					contour.replay(&mut pen)?;
					expanded.insert(pen.recording)
				} else {
					contour
				};
				contour_area(&stats_contour.value, Some(components))
			};
			let area = match area() {
				Ok(area) => area,
				Err(e) if is_value_or_not_implemented_error(&e) => None,
				Err(e) => return Err(e.into()),
			};
			let Some(area) = area else {
				self.open_contours.push(true);
				self.fill_in(ix);
				continue;
			};
			self.open_contours.push(false);
			self.areas.push(Some(area));
			let contour = &self.recordings[ix];
			let stats_contour = expanded.as_ref().unwrap_or(contour);
			let mut green = StatisticsPen::new_statistics(Some(components));
			stats_contour.replay(&mut green)?;
			let mut control = StatisticsControlPen::new_statistics_control(Some(components));
			stats_contour.replay(&mut control)?;
			let green = green.statistics();
			let control = control.statistics();
			self.green_stats.push(Some(green));
			self.control_stats.push(Some(control));
			self.green_vectors
				.push(Some(contour_vector_from_stats(&green)));
			self.control_vectors
				.push(Some(contour_vector_from_stats(&control)));

			// Check starting point
			if first == "addComponent" {
				self.fill_in(ix);
				continue;
			}

			if first != "moveTo" {
				return Err(InterpolatableError::Assertion(
					"nodeTypes[0] == \"moveTo\"".into(),
				));
			}
			if !matches!(node_types.last(), Some(&"closePath") | Some(&"endPath")) {
				return Err(InterpolatableError::Assertion(
					"nodeTypes[-1] in (\"closePath\", \"endPath\")".into(),
				));
			}
			let mut points = SimpleRecordingPointPen::default();
			{
				let mut converter = SegmentToPointPen::new(&mut points, false);
				self.recordings[ix].replay(&mut converter)?;
			}
			// points.value is a list of pt,bool where bool is true if on-curve
			// and false if off-curve; now check all rotations and
			// mirror-rotations of the contour and build list of isomorphic
			// possible starting points.
			self.isomorphisms
				.push(Some(contour_isomorphisms(&points.value)));
			self.points.push(Some(points.value));
		}
		Ok(())
	}

	/// `draw(pen, contour_idx=None)`: draws all the recordings, or one.
	pub fn draw(&self, pen: &mut dyn Pen, contour_idx: Option<usize>) -> Result<()> {
		match contour_idx {
			None => {
				for contour in &self.recordings {
					contour.replay(pen)?;
				}
			}
			Some(i) => {
				self.recordings
					.get(i)
					.ok_or_else(|| {
						InterpolatableError::Type("IndexError: list index out of range".into())
					})?
					.replay(pen)?;
			}
		}
		Ok(())
	}
}

/// The options of [`test_gen`].
#[derive(Debug, Clone)]
pub struct TestOptions {
	/// Do not report glyphs missing from masters (`ignore_missing`).
	pub ignore_missing: bool,
	/// The normalized locations of the masters (`locations`), to order them.
	pub locations: Option<Vec<Location>>,
	/// `sparse`: the masters that may omit glyphs without a report; none if
	/// `None`.
	pub sparse: Option<Vec<bool>>,
	/// `tolerance`: between 0 and 1, or a percentage from 10 to 100.
	pub tolerance: f64,
	/// `kinkiness`: or a percentage from 10.
	pub kinkiness: f64,
	/// `upem`.
	pub upem: f64,
	/// Report all pairs of masters, even without problems (`show_all`).
	pub show_all: bool,
	/// The names of the discrete axes (`discrete_axes`).
	pub discrete_axes: BTreeSet<String>,
	/// `_parents_and_order`: the result of [`find_parents_and_order`], if
	/// already known.
	pub parents_and_order: Option<(Vec<Option<usize>>, Vec<usize>)>,
}

impl Default for TestOptions {
	fn default() -> Self {
		TestOptions {
			ignore_missing: false,
			locations: None,
			sparse: None,
			tolerance: DEFAULT_TOLERANCE,
			kinkiness: DEFAULT_KINKINESS,
			upem: DEFAULT_UPEM,
			show_all: false,
			discrete_axes: BTreeSet::new(),
			parents_and_order: None,
		}
	}
}

/// `midpointFunc`: the glyph set of the font at a normalized location.
pub type MidpointFn<'a> = dyn Fn(&Location) -> Result<Box<dyn InterpolatableGlyphSet + 'a>> + 'a;

/// The callbacks of [`test_gen_with`].
#[derive(Default)]
pub struct TestHooks<'a, 'b> {
	/// `progressFunc`: called with the name of each glyph once it is checked.
	pub progress: Option<&'b mut dyn FnMut(&str)>,
	/// `midpointFunc`: the glyph set at a normalized location, to confirm
	/// candidate kinks and underweight contours at the actual midpoint of two
	/// masters. Needs the locations of the masters.
	pub midpoint: Option<&'b MidpointFn<'a>>,
}

impl std::fmt::Debug for TestHooks<'_, '_> {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("TestHooks")
			.field("progress", &self.progress.is_some())
			.field("midpoint", &self.midpoint.is_some())
			.finish()
	}
}

/// `test(glyphsets, glyphs, names, ...)`: the problems by glyph name.
pub fn test(
	glyph_sets: &[&dyn InterpolatableGlyphSet],
	glyphs: Option<&[String]>,
	names: Option<&[String]>,
	options: &TestOptions,
) -> Result<Problems> {
	let mut problems = Problems::new();
	test_gen(glyph_sets, glyphs, names, options, &mut |name, problem| {
		problems.entry(name.to_owned()).or_default().push(problem);
		Ok(())
	})?;
	Ok(problems)
}

/// `test_gen(glyphsets, glyphs, names, ...)`: checks each glyph and passes the
/// problems to `sink`, with the glyph name, as they are found.
///
/// Without `glyphs`, all the glyphs of the masters are checked, sorted.
/// LENIENT(L40): fontTools checks them in the order of a `set`. Without `names`, the
/// masters are named by their index (fontTools uses the `repr` of the glyph
/// sets).
pub fn test_gen(
	glyph_sets: &[&dyn InterpolatableGlyphSet],
	glyphs: Option<&[String]>,
	names: Option<&[String]>,
	options: &TestOptions,
	sink: &mut dyn FnMut(&str, Problem) -> Result<()>,
) -> Result<()> {
	test_gen_with(
		glyph_sets,
		glyphs,
		names,
		options,
		TestHooks::default(),
		sink,
	)
}

/// [`test_gen`] with `progressFunc` and `midpointFunc`.
pub fn test_gen_with(
	glyph_sets: &[&dyn InterpolatableGlyphSet],
	glyphs: Option<&[String]>,
	names: Option<&[String]>,
	options: &TestOptions,
	mut hooks: TestHooks<'_, '_>,
	sink: &mut dyn FnMut(&str, Problem) -> Result<()>,
) -> Result<()> {
	let mut tolerance = options.tolerance;
	if tolerance >= 10.0 {
		tolerance *= 0.01;
	}
	if !(0.0..=1.0).contains(&tolerance) {
		return Err(InterpolatableError::Assertion("0 <= tolerance <= 1".into()));
	}
	let mut kinkiness = options.kinkiness;
	if kinkiness >= 10.0 {
		kinkiness *= 0.01;
	}
	if kinkiness
		.partial_cmp(&0.0)
		.is_none_or(|o| o == std::cmp::Ordering::Less)
	{
		return Err(InterpolatableError::Assertion("0 <= kinkiness".into()));
	}
	let locations = options.locations.as_deref().filter(|l| !l.is_empty());
	if hooks.midpoint.is_some() && locations.is_none() {
		return Err(InterpolatableError::Value(
			"midpointFunc requires master locations".into(),
		));
	}

	let default_names: Vec<String>;
	let names: &[String] = match names {
		Some(names) if !names.is_empty() => names,
		_ => {
			default_names = (0..glyph_sets.len()).map(|i| i.to_string()).collect();
			&default_names
		}
	};
	let default_sparse: Vec<bool>;
	let sparse: &[bool] = match &options.sparse {
		Some(sparse) => sparse,
		None => {
			default_sparse = vec![false; glyph_sets.len()];
			&default_sparse
		}
	};

	let all_glyphs: Vec<String>;
	let glyphs: &[String] = match glyphs {
		Some(glyphs) => glyphs,
		None => {
			let set: BTreeSet<String> = glyph_sets.iter().flat_map(|g| g.glyph_names()).collect();
			all_glyphs = set.into_iter().collect();
			&all_glyphs
		}
	};

	let computed;
	let (parents, order) = match &options.parents_and_order {
		Some(p) => p,
		None => {
			computed = find_parents_and_order(
				glyph_sets.len(),
				options.locations.as_deref(),
				&options.discrete_axes,
			)?;
			&computed
		}
	};

	let context = Context {
		glyph_sets,
		names,
		sparse,
		locations,
		parents,
		order,
		options,
		tolerance,
		kinkiness,
		midpoint: hooks.midpoint,
	};
	for glyph_name in glyphs {
		context.check_glyph(glyph_name, sink)?;
		if let Some(progress) = hooks.progress.as_deref_mut() {
			progress(glyph_name);
		}
	}
	Ok(())
}

/// What [`test_gen_with`] checks each glyph with.
struct Context<'s, 'a, 'b> {
	glyph_sets: &'s [&'s dyn InterpolatableGlyphSet],
	names: &'s [String],
	sparse: &'s [bool],
	locations: Option<&'s [Location]>,
	parents: &'s [Option<usize>],
	order: &'s [usize],
	options: &'s TestOptions,
	tolerance: f64,
	kinkiness: f64,
	midpoint: Option<&'b MidpointFn<'a>>,
}

/// The contours drawn at the actual midpoints of pairs of masters, for a
/// glyph (`midpoints`), and their points (`midpoint_points`).
#[derive(Default)]
struct Midpoints {
	contours: HashMap<(usize, usize), Vec<RecordingPen>>,
	points: HashMap<(usize, usize, usize), Option<ContourPoints>>,
}

/// The points of a contour, and whether they are on the curve.
type ContourPoints = Vec<(Point, bool)>;

impl Context<'_, '_, '_> {
	fn name(&self, i: usize) -> Result<String> {
		self.names
			.get(i)
			.cloned()
			.ok_or_else(|| InterpolatableError::Type("IndexError: list index out of range".into()))
	}

	fn pair(&self, m0: usize, m1: usize) -> Result<MasterPair> {
		Ok(MasterPair {
			master_1: self.name(m0)?,
			master_2: self.name(m1)?,
			master_1_idx: m0,
			master_2_idx: m1,
		})
	}

	/// `actual_midpoint_contour(m0idx, m1idx, ix, node_types)`: contour `ix`
	/// of the glyph at the actual midpoint of two masters, if it has the
	/// given node types.
	fn actual_midpoint_contour<'m>(
		&self,
		midpoints: &'m mut Midpoints,
		glyph_name: &str,
		all: &[Glyph],
		(m0idx, m1idx, ix): (usize, usize, usize),
		node_types: &[&'static str],
	) -> Result<Option<&'m RecordingPen>> {
		let (Some(midpoint), Some(locations)) = (self.midpoint, self.locations) else {
			return Ok(None);
		};
		let key = (m0idx, m1idx);
		if let Entry::Vacant(entry) = midpoints.contours.entry(key) {
			let index_error =
				|| InterpolatableError::Type("IndexError: list index out of range".into());
			let loc0 = locations.get(m0idx).ok_or_else(index_error)?;
			let loc1 = locations.get(m1idx).ok_or_else(index_error)?;
			let get = |l: &Location, k: &str| {
				l.iter()
					.rev()
					.find(|(name, _)| name == k)
					.map_or(0.0, |(_, v)| *v)
			};
			let mut location: Location = Vec::new();
			for (k, _) in loc0.iter().chain(loc1) {
				if !location.iter().any(|(name, _)| name == k) {
					location.push((k.clone(), (get(loc0, k) + get(loc1, k)) / 2.0));
				}
			}
			let glyph_set = midpoint(&location)?;
			let contours = record_glyph(&*glyph_set, glyph_name)?.unwrap_or_default();
			entry.insert(contours);
		}
		let contours = &midpoints.contours[&key];
		if contours.len() != all[m0idx].recordings.len() {
			return Ok(None);
		}
		let contour = &contours[ix];
		if !contour
			.value
			.iter()
			.map(PenOp::operator)
			.eq(node_types.iter().copied())
		{
			return Ok(None);
		}
		Ok(Some(contour))
	}

	/// The body of the loop of `test_gen` over the glyphs.
	fn check_glyph(
		&self,
		glyph_name: &str,
		sink: &mut dyn FnMut(&str, Problem) -> Result<()>,
	) -> Result<()> {
		let options = self.options;
		let tolerance = self.tolerance;
		let kinkiness = self.kinkiness;
		let parents = self.parents;
		log::info!("Testing glyph {glyph_name}");
		let all: Vec<Glyph> = self
			.glyph_sets
			.iter()
			.map(|gs| Glyph::new(glyph_name, *gs))
			.collect::<Result<_>>()?;
		if all.iter().filter(|g| !g.doesnt_exist).count() <= 1 {
			return Ok(());
		}
		for (master_idx, glyph) in all.iter().enumerate() {
			if glyph.doesnt_exist {
				let sparse = *self.sparse.get(master_idx).ok_or_else(|| {
					InterpolatableError::Type("IndexError: list index out of range".into())
				})?;
				if !options.ignore_missing && !sparse {
					sink(
						glyph_name,
						Problem::Missing {
							master: self.name(master_idx)?,
							master_idx,
						},
					)?;
				}
				continue;
			}
			for (ix, &open) in glyph.open_contours.iter().enumerate() {
				if open {
					sink(
						glyph_name,
						Problem::OpenPath {
							master: self.name(master_idx)?,
							master_idx,
							contour: ix,
						},
					)?;
				}
			}
		}

		// `grand_parent(i, allGlyphs)`: missing and empty glyphs are both
		// skipped by the pair comparisons. Walk past either kind of
		// intermediate to reach a usable ancestor.
		let grand_parent = |i: usize| -> Option<usize> {
			let mut i = parents.get(i).copied().flatten()?;
			while let Some(p) = parents[i]
				&& all[i].node_types.is_empty()
			{
				i = p;
			}
			Some(i)
		};

		let mut matchings: Vec<Option<Vec<usize>>> = vec![None; self.glyph_sets.len()];
		let mut midpoints = Midpoints::default();
		let index_error =
			|| InterpolatableError::Type("IndexError: list index out of range".into());

		for &m1idx in self.order {
			let glyph1 = all.get(m1idx).ok_or_else(index_error)?;
			if glyph1.node_types.is_empty() {
				continue;
			}
			let Some(m0idx) = grand_parent(m1idx) else {
				continue;
			};
			let glyph0 = &all[m0idx];
			if glyph0.node_types.is_empty() {
				continue;
			}

			//
			// Basic compatibility checks
			//

			let m0 = &glyph0.node_types;
			let m1 = &glyph1.node_types;
			if m0.len() != m1.len() {
				sink(
					glyph_name,
					Problem::PathCount {
						masters: self.pair(m0idx, m1idx)?,
						value_1: m0.len(),
						value_2: m1.len(),
					},
				)?;
				continue;
			}

			if m0 != m1 {
				for (path_ix, (nodes1, nodes2)) in m0.iter().zip(m1).enumerate() {
					if nodes1 == nodes2 {
						continue;
					}
					if nodes1.len() != nodes2.len() {
						sink(
							glyph_name,
							Problem::NodeCount {
								path: path_ix,
								masters: self.pair(m0idx, m1idx)?,
								value_1: nodes1.len(),
								value_2: nodes2.len(),
							},
						)?;
						continue;
					}
					for (node_ix, (n1, n2)) in nodes1.iter().zip(nodes2).enumerate() {
						if n1 != n2 {
							sink(
								glyph_name,
								Problem::NodeIncompatibility {
									path: path_ix,
									node: node_ix,
									masters: self.pair(m0idx, m1idx)?,
									value_1: (*n1).to_owned(),
									value_2: (*n2).to_owned(),
								},
							)?;
						}
					}
				}
			}

			//
			// InterpolatableProblem.CONTOUR_ORDER check
			//

			let (this_tolerance, matching) = test_contour_order(glyph0, glyph1)?;
			if this_tolerance < tolerance
				&& let Some(matching) = matching
			{
				sink(
					glyph_name,
					Problem::ContourOrder {
						masters: self.pair(m0idx, m1idx)?,
						value_1: (0..matching.len()).collect(),
						value_2: matching.clone(),
						tolerance: this_tolerance,
					},
				)?;
				matchings[m1idx] = Some(matching);
			}

			//
			// wrong-start-point / weight check
			//

			let m0_isomorphisms = &glyph0.isomorphisms;
			let mut m1_isomorphisms: Vec<&Option<Vec<Isomorphism>>> =
				glyph1.isomorphisms.iter().collect();
			let recording0 = &glyph0.recordings;
			let mut recording1: Vec<&RecordingPen> = glyph1.recordings.iter().collect();

			// If contour-order is wrong, adjust it
			let matching = matchings[m1idx].as_deref();
			if let Some(matching) = matching
				&& !m1_isomorphisms.is_empty()
			{
				// m1 is empty for composite glyphs
				m1_isomorphisms = matching
					.iter()
					.map(|&i| glyph1.isomorphisms.get(i).ok_or_else(index_error))
					.collect::<Result<_>>()?;
				recording1 = matching
					.iter()
					.map(|&i| glyph1.recordings.get(i).ok_or_else(index_error))
					.collect::<Result<_>>()?;
			}

			for (ix, (contour0, contour1)) in
				m0_isomorphisms.iter().zip(&m1_isomorphisms).enumerate()
			{
				let (Some(contour0), Some(contour1)) = (contour0, contour1) else {
					continue;
				};
				if contour0.is_empty() || contour0.len() != contour1.len() {
					// We already reported this; or nothing to do; or not compatible
					// after reordering above.
					continue;
				}

				let (this_tolerance, proposed_point, reverse) =
					test_starting_point(glyph0, glyph1, ix, tolerance, matching)?;

				if this_tolerance < tolerance {
					sink(
						glyph_name,
						Problem::WrongStartPoint {
							contour: ix,
							masters: self.pair(m0idx, m1idx)?,
							value_1: 0,
							value_2: proposed_point,
							reversed: reverse,
							tolerance: this_tolerance,
						},
					)?;
				}

				// A geometric-mean area baseline tolerates ordinary scaling.
				// Opposite endpoint windings can be self-intersections; skip.
				let not_a_number = || {
					InterpolatableError::Type(
						"TypeError: unsupported operand type(s) for *: 'NoneType' and 'float'"
							.into(),
					)
				};
				let area0 = glyph0
					.areas
					.get(ix)
					.ok_or_else(index_error)?
					.ok_or_else(not_a_number)?;
				let m1ix = match matching {
					None => ix,
					Some(matching) => *matching.get(ix).ok_or_else(index_error)?,
				};
				let area1 = glyph1
					.areas
					.get(m1ix)
					.ok_or_else(index_error)?
					.ok_or_else(not_a_number)?;
				if area0 * area1 <= 0.0 {
					continue;
				}
				let c0 = recording0.get(ix).ok_or_else(index_error)?;
				let c1 = recording1.get(ix).ok_or_else(index_error)?;
				let mid_area = match lerp_recordings(&c0.value, &c1.value, 0.5) {
					Ok(value) => contour_area(&value, None)?,
					// `lerpRecordings` is a generator: its `ValueError` is raised
					// while `_contour_area` replays it.
					Err(e) if is_value_or_not_implemented_error(&e) => None,
					Err(e) => return Err(e.into()),
				};
				let Some(mid_area) = mid_area else {
					continue;
				};
				let mut this_tolerance = underweight_tolerance(area0, area1, mid_area, tolerance);
				if this_tolerance >= tolerance {
					continue;
				}
				let mut verified = false;
				let actual = self.actual_midpoint_contour(
					&mut midpoints,
					glyph_name,
					&all,
					(m0idx, m1idx, ix),
					&glyph0.node_types[ix],
				)?;
				if let Some(actual) = actual
					&& let Some(actual_area) = contour_area(&actual.value, None)?
				{
					verified = true;
					this_tolerance = underweight_tolerance(area0, area1, actual_area, tolerance);
					if this_tolerance >= tolerance {
						continue;
					}
				}
				sink(
					glyph_name,
					Problem::Underweight {
						contour: ix,
						masters: self.pair(m0idx, m1idx)?,
						tolerance: this_tolerance,
						actual_midpoint: verified,
					},
				)?;
			}

			//
			// "kink" detector
			//
			let m0 = &glyph0.points;
			let mut m1: Vec<&Option<Vec<(Point, bool)>>> = glyph1.points.iter().collect();

			// If contour-order is wrong, adjust it
			if let Some(matching) = &matchings[m1idx]
				&& !m1.is_empty()
			{
				// m1 is empty for composite glyphs
				m1 = matching
					.iter()
					.map(|&i| glyph1.points.get(i).ok_or_else(index_error))
					.collect::<Result<_>>()?;
			}

			let t = 0.1; // ~sin(radian(6)) for tolerance 0.95

			for (ix, (contour0, contour1)) in m0.iter().zip(&m1).enumerate() {
				let (Some(contour0), Some(contour1)) = (contour0, contour1) else {
					continue;
				};
				if contour0.is_empty() || contour0.len() != contour1.len() {
					// We already reported this; or nothing to do; or not compatible
					// after reordering above.
					continue;
				}
				for (i, mid_d0, mid_d1) in kink_candidates(contour0, contour1, t)? {
					let mut this_tolerance =
						kink_tolerance(mid_d0, mid_d1, tolerance, kinkiness, options.upem);
					if this_tolerance >= tolerance {
						continue;
					}
					let mut verified = false;
					let actual = self.actual_midpoint_contour(
						&mut midpoints,
						glyph_name,
						&all,
						(m0idx, m1idx, ix),
						&glyph0.node_types[ix],
					)?;
					if let Some(actual) = actual {
						let actual = actual.clone();
						let key = (m0idx, m1idx, ix);
						if let Entry::Vacant(entry) = midpoints.points.entry(key) {
							let mut points = SimpleRecordingPointPen::default();
							{
								let mut converter = SegmentToPointPen::new(&mut points, false);
								actual.replay(&mut converter)?;
							}
							let same_points = points.value.len() == contour0.len()
								&& points.value.iter().zip(contour0).all(|(p, q)| p.1 == q.1);
							entry.insert(same_points.then_some(points.value));
						}
						if let Some(actual_points) = &midpoints.points[&key] {
							let n = actual_points.len();
							let at = |j: usize| Complex::from_point(actual_points[j].0);
							let actual_pt = at(i);
							let actual_prev = at((i + n - 1) % n);
							let actual_next = at((i + 1) % n);
							verified = true;
							this_tolerance = kink_tolerance(
								actual_pt - actual_prev,
								actual_next - actual_pt,
								tolerance,
								kinkiness,
								options.upem,
							);
							if this_tolerance >= tolerance {
								continue;
							}
						}
					}
					sink(
						glyph_name,
						Problem::Kink {
							contour: ix,
							masters: self.pair(m0idx, m1idx)?,
							value: i,
							tolerance: this_tolerance,
							actual_midpoint: verified,
						},
					)?;
				}
			}

			//
			// --show-all
			//

			if options.show_all {
				sink(
					glyph_name,
					Problem::Nothing {
						masters: self.pair(m0idx, m1idx)?,
					},
				)?;
			}
		}
		Ok(())
	}
}

/// The candidate kinks between two compatible contours: the points whose
/// handles are colinear in both masters but with different ratios, and the
/// vectors to them from their neighbours at the nominal midpoint
/// (`mid_d0`, `mid_d1`).
fn kink_candidates(
	contour0: &[(Point, bool)],
	contour1: &[(Point, bool)],
	t: f64,
) -> Result<Vec<(usize, Complex, Complex)>> {
	let mut out = Vec::new();
	let n = contour0.len();
	// Walk the contour, keeping track of three consecutive points, with middle
	// one being an on-curve. If the three are co-linear then check for
	// kinky-ness.
	for i in 0..n {
		let pt0 = contour0[i];
		let pt1 = contour1[i];
		if !pt0.1 || !pt1.1 {
			// Skip off-curves
			continue;
		}
		let prev = (i + n - 1) % n;
		let pt0_prev = contour0[prev];
		let pt1_prev = contour1[prev];
		let pt0_next = contour0[(i + 1) % n];
		let pt1_next = contour1[(i + 1) % n];

		if pt0_prev.1 && pt1_prev.1 {
			// At least one off-curve is required
			continue;
		}
		if pt0_next.1 && pt1_next.1 {
			// At least one off-curve is required
			continue;
		}

		let pt0 = Complex::from_point(pt0.0);
		let pt1 = Complex::from_point(pt1.0);
		let pt0_prev = Complex::from_point(pt0_prev.0);
		let pt1_prev = Complex::from_point(pt1_prev.0);
		let pt0_next = Complex::from_point(pt0_next.0);
		let pt1_next = Complex::from_point(pt1_next.0);

		// We have three consecutive points. Check whether they are colinear.
		let d0_prev = pt0 - pt0_prev;
		let d0_next = pt0_next - pt0;
		let d1_prev = pt1 - pt1_prev;
		let d1_next = pt1_next - pt1;

		let mut sin0 = d0_prev.re * d0_next.im - d0_prev.im * d0_next.re;
		let mut sin1 = d1_prev.re * d1_next.im - d1_prev.im * d1_next.re;
		let div0 = d0_prev.abs() * d0_next.abs();
		if div0 == 0.0 {
			continue;
		}
		sin0 /= div0;
		let div1 = d1_prev.abs() * d1_next.abs();
		if div1 == 0.0 {
			continue;
		}
		sin1 /= div1;

		if sin0.abs() > t || sin1.abs() > t {
			// Not colinear / not smooth.
			continue;
		}

		// Check the mid-point is actually, well, in the middle.
		let dot0 = d0_prev.re * d0_next.re + d0_prev.im * d0_next.im;
		let dot1 = d1_prev.re * d1_next.re + d1_prev.im * d1_next.im;
		if dot0 < 0.0 || dot1 < 0.0 {
			// Sharp corner.
			continue;
		}

		// Fine, if handle ratios are similar...
		let r0 = py_div(d0_prev.abs(), d0_prev.abs() + d0_next.abs())?;
		let r1 = py_div(d1_prev.abs(), d1_prev.abs() + d1_next.abs())?;
		let r_diff = (r0 - r1).abs();
		if r_diff.abs() < t {
			// Smooth enough.
			continue;
		}

		let half = |z: Complex| z.div_real(2.0).unwrap_or(z);
		let mid = half(pt0 + pt1);
		let mid_prev = half(pt0_prev + pt1_prev);
		let mid_next = half(pt0_next + pt1_next);

		let mid_d0 = mid - mid_prev;
		let mid_d1 = mid_next - mid;
		out.push((i, mid_d0, mid_d1));
	}
	Ok(out)
}

/// `a / b`, with Python's `ZeroDivisionError`.
fn py_div(a: f64, b: f64) -> Result<f64> {
	if b == 0.0 {
		return Err(InterpolatableError::Type(
			"ZeroDivisionError: float division by zero".into(),
		));
	}
	Ok(a / b)
}
