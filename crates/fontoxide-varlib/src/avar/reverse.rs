//! Port of `fontTools.varLib.avar.reverse`: finds pre-fvar coordinates that
//! approximate a post-avar location.
//!
//! The numerical solver uses an unrounded forward map and its local Jacobian.
//! Candidates are ranked using the actual forward map, including avar2
//! rounding and clipping. fontTools solves with SciPy's `least_squares`, which
//! [`least_squares`] ports; see there for how closely
//! the results agree.

use std::cell::Cell;
use std::cmp::Ordering;
use std::collections::HashMap;

use fontoxide_misc::py::float_repr;
use fontoxide_ttlib::ot::varc::NO_VARIATION_INDEX;
use fontoxide_ttlib::{Error, Font, Tag};

use super::forward::{AxisInfo, ForwardMapper, denormalize, get, unknown_tags};
use super::least_squares::{self, Matrix, Tolerances, dot, norm};
use super::mapping::{self, Factor, segment};
use super::random::Generator;
use crate::errors::Result;
use crate::models::{DictLocation, normalize_value, piecewise_linear_map};

/// `_SOLVER_TOLERANCE`: inputs and outputs are normalized. Solve below the
/// output quantization scale; candidate ranking and the final stencil still use
/// the exact rounded map.
const SOLVER_TOLERANCE: f64 = 1e-8;

/// The default `tolerance` of [`reverse`]: one F2Dot14 unit.
pub const DEFAULT_TOLERANCE: f64 = 1.0 / 16384.0;

/// `math.nextafter`.
pub(crate) fn next_after(x: f64, toward: f64) -> f64 {
	if x.is_nan() || toward.is_nan() {
		return f64::NAN;
	}
	if x == toward {
		return toward;
	}
	if x == 0.0 {
		let tiny = f64::from_bits(1);
		return if toward > 0.0 { tiny } else { -tiny };
	}
	let bits = x.to_bits();
	let up = (toward > x) == (x > 0.0);
	f64::from_bits(if up { bits + 1 } else { bits - 1 })
}

/// `sorted({...})` of floats: the distinct values (by `==`, keeping the first),
/// sorted.
pub(crate) fn sorted_set(values: impl IntoIterator<Item = f64>) -> Vec<f64> {
	let mut out: Vec<f64> = Vec::new();
	for v in values {
		if !out.contains(&v) {
			out.push(v);
		}
	}
	out.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
	out
}

/// The keys of a segment map within `[lo, hi]`, with `lo` and `hi`, sorted.
fn segment_points(items: &[(f64, f64)], lo: f64, hi: f64) -> Vec<f64> {
	sorted_set(
		[lo, hi]
			.into_iter()
			.chain(items.iter().map(|e| e.0).filter(|k| lo <= *k && *k <= hi)),
	)
}

/// `_segmentPreimages`: all isolated preimages of `value` under a segment map
/// (sorted items) within `[lo, hi]`, and representatives of flat intervals.
pub fn segment_preimages(value: f64, items: &[(f64, f64)], lo: f64, hi: f64) -> Vec<f64> {
	let points = segment_points(items, lo, hi);
	let mut preimages = Vec::new();
	for w in points.windows(2) {
		let (a, b) = (w[0], w[1]);
		let va = piecewise_linear_map(a, items);
		let vb = piecewise_linear_map(b, items);
		if va.min(vb) <= value && value <= va.max(vb) {
			if va == vb {
				let m = if a > 0.0 { a } else { 0.0 };
				preimages.push(if b < m { b } else { m });
				// A whole interval maps to this value. Its ends are needed
				// when a jump occurs on entering or leaving the plateau.
				preimages.push(a);
				preimages.push(b);
			} else {
				preimages.push(a + (value - va) * (b - a) / (vb - va));
			}
		}
	}
	sorted_set(preimages)
}

/// `min(values, key=abs)`: the first value of smallest magnitude.
fn min_by_key(values: &[f64], key: impl Fn(f64) -> f64) -> f64 {
	let mut best = values[0];
	let mut best_key = key(best);
	for &v in &values[1..] {
		let k = key(v);
		if k < best_key {
			best = v;
			best_key = k;
		}
	}
	best
}

/// `_inverseSegment`: the segment preimage of `value` nearest the default,
/// including flat intervals; or the knot whose value is nearest.
pub fn inverse_segment(value: f64, items: &[(f64, f64)], lo: f64, hi: f64) -> f64 {
	let preimages = segment_preimages(value, items, lo, hi);
	if !preimages.is_empty() {
		return min_by_key(&preimages, f64::abs);
	}
	let points = segment_points(items, lo, hi);
	min_by_key(&points, |v| (piecewise_linear_map(v, items) - value).abs())
}

/// `_jumpPreimages`: a collapsed tent edge jumps from zero to one at its peak.
/// Pulls that plane back through every avar1 branch, including plateau
/// endpoints.
pub fn jump_preimages(
	peak: f64,
	at_start: bool,
	at_end: bool,
	items: &[(f64, f64)],
	lo: f64,
	hi: f64,
) -> Vec<f64> {
	let roots = segment_preimages(peak, items, lo, hi);
	let points = sorted_set(
		[lo, hi]
			.into_iter()
			.chain(items.iter().map(|e| e.0).filter(|k| lo <= *k && *k <= hi))
			.chain(roots.iter().copied()),
	);
	let mut jumps = Vec::new();
	for &root in &roots {
		let index = points.partition_point(|p| *p < root);
		let mut neighbors = Vec::new();
		if index > 0 {
			neighbors.push((points[index - 1] + root) / 2.0);
		}
		if index + 1 < points.len() {
			neighbors.push((root + points[index + 1]) / 2.0);
		}
		if neighbors.iter().any(|&v| {
			let value = piecewise_linear_map(v, items);
			(at_start && value < peak) || (at_end && value > peak)
		}) {
			jumps.push(root);
		}
	}
	jumps
}

/// `_adjacentInput`: the nearest normalized value beyond `value` in
/// `direction` that a user coordinate produces. Chooses an open endpoint in
/// user units, so the normalization round trip cannot round a supposedly
/// one-sided probe back onto a jump plane.
pub fn adjacent_input(value: f64, triple: (f64, f64, f64), direction: f64) -> Result<f64> {
	let toward = f64::INFINITY * direction;
	let mut user = denormalize(next_after(value, toward), triple);
	// fontTools loops until it finds one; its callers only ask for values
	// strictly inside the axis range, where the loop ends.
	for _ in 0..1 << 24 {
		let normalized = normalize_value(user, triple, false)?;
		if (normalized - value) * direction > 0.0 {
			return Ok(normalized);
		}
		user = next_after(user, toward);
	}
	Err(Error::Assertion("no adjacent input".into()).into())
}

/// `_AvarMapping`: the unrounded, piecewise-smooth forward mapping and its
/// analytic Jacobian.
#[derive(Debug, Clone)]
pub struct AvarMapping {
	/// The axis tags (`tags`).
	pub tags: Vec<String>,
	/// The sorted segment map of each axis (`segments`).
	pub segments: Vec<Vec<(f64, f64)>>,
	/// The factors of each used region (`supports`).
	pub supports: Vec<Vec<Factor>>,
	/// `D[output axis, used region]`, in normalized units (`deltas`).
	pub deltas: Matrix,
	/// Whether the delta row of each output is all zeros (`constant_deltas`).
	pub constant_deltas: Vec<bool>,
}

impl AvarMapping {
	/// `_AvarMapping(font)`, from a prepared forward mapper.
	pub fn new(forward: &ForwardMapper) -> Result<Self> {
		let n = forward.axes.len();
		let tags = forward.tags.clone();
		let segments = tags
			.iter()
			.map(|t| {
				let mut items = forward.segment(t).to_vec();
				items.sort_by(|a, b| {
					a.0.partial_cmp(&b.0)
						.unwrap_or(std::cmp::Ordering::Equal)
						.then(a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
				});
				items
			})
			.collect();
		let mut supports = Vec::new();
		let mut deltas = Matrix::zeros(n, 0);
		let mut constant_deltas = vec![true; n];
		let store = if forward.version == 2 {
			forward.store.as_ref()
		} else {
			None
		};
		if let Some(store) = store {
			let regions = &store
				.var_region_list
				.as_deref()
				.ok_or_else(|| {
					Error::ttlib("AttributeError: 'NoneType' object has no attribute 'Region'")
				})?
				.region;
			// Assemble D[output axis, region] in normalized-coordinate units.
			// Resolving VarIdxMap here also handles axes that share delta rows.
			// Missing/out-of-range rows contribute zero, as in VarStoreInstancer.
			let mut full = Matrix::zeros(n, regions.len());
			for (i, &index) in forward.indices.iter().enumerate() {
				let (outer, inner) = ((index >> 16) as usize, (index & 0xFFFF) as usize);
				if index == NO_VARIATION_INDEX || outer >= store.var_data.len() {
					continue;
				}
				let data = store.var_data[outer]
					.as_deref()
					.ok_or_else(|| Error::ttlib("AttributeError: 'NoneType' object"))?;
				let Some(row) = data.item.get(inner) else {
					continue;
				};
				// Inspect the original row, conservatively: do not infer
				// constancy from cancellations in the assembled matrix.
				constant_deltas[i] = !row.iter().any(|&d| d != 0);
				for (&region, &delta) in data.var_region_index.iter().zip(row) {
					let region = usize::from(region);
					if region >= regions.len() {
						return Err(Error::ttlib("IndexError: index out of bounds").into());
					}
					*full.at(i, region) += delta as f64 / 16384.0;
				}
			}
			// Ignore unused regions and axes ignored by OpenType supportScalar.
			let used: Vec<usize> = (0..regions.len())
				.filter(|&r| (0..n).any(|i| full.get(i, r) != 0.0))
				.collect();
			for &r in &used {
				let mut support = Vec::new();
				for (i, a) in regions[r].var_region_axis.iter().enumerate() {
					if a.peak_coord != 0.0
						&& a.start_coord <= a.peak_coord
						&& a.peak_coord <= a.end_coord
						&& !(a.start_coord < 0.0 && 0.0 < a.end_coord)
					{
						if i >= n {
							return Err(Error::ttlib("IndexError: index out of bounds").into());
						}
						support.push((i, a.start_coord, a.peak_coord, a.end_coord));
					}
				}
				supports.push(support);
			}
			deltas = Matrix::zeros(n, used.len());
			for i in 0..n {
				for (c, &r) in used.iter().enumerate() {
					*deltas.at(i, c) = full.get(i, r);
				}
			}
		}
		Ok(AvarMapping {
			tags,
			segments,
			supports,
			deltas,
			constant_deltas,
		})
	}

	/// `__call__(x, columns)`: `H(x) = A(x) + D s(A(x))` and the Jacobian
	/// columns `columns` (all if `None`).
	pub fn call(&self, x: &[f64], columns: Option<&[usize]>) -> (Vec<f64>, Matrix) {
		let (values, slopes) = mapping::map_segments(x, &self.segments);
		mapping::evaluate(&values, &slopes, &self.deltas, &self.supports, columns)
	}
}

/// The options of [`reverse`] and [`ReverseMapper::reverse`].
#[derive(Debug, Clone, Copy)]
pub struct ReverseOptions {
	/// `inputNormalized`: the targets are normalized.
	pub input_normalized: bool,
	/// `outputNormalized`: return normalized coordinates.
	pub output_normalized: bool,
	/// `dropZeroes`: omit the normalized-zero results.
	pub drop_zeroes: bool,
	/// `tolerance`: the sparsity budget of the output error.
	pub tolerance: f64,
	/// `partial`: score only the axes given in the target.
	pub partial: bool,
}

impl Default for ReverseOptions {
	fn default() -> Self {
		ReverseOptions {
			input_normalized: false,
			output_normalized: false,
			drop_zeroes: false,
			tolerance: DEFAULT_TOLERANCE,
			partial: false,
		}
	}
}

/// How often a [`ReverseMapper`] solved, ran the optimizer, and evaluated the
/// exact forward map; for the tests that fontTools runs with mock solvers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReverseStats {
	/// Calls of `_solve` (not served from the cache).
	pub solves: usize,
	/// Calls of `least_squares`.
	pub least_squares: usize,
	/// Exact forward evaluations of candidates (`_score`).
	pub scores: usize,
}

type CacheKey = (Vec<f64>, Vec<bool>, f64);

/// The target-independent preparation of a [`ReverseMapper`] with axes.
#[derive(Debug, Clone)]
struct Prepared {
	mapping: AvarMapping,
	forward: ForwardMapper,
	lower: Vec<f64>,
	upper: Vec<f64>,
	fixed: Vec<f64>,
	free: Vec<usize>,
	separable: bool,
	offset: Vec<f64>,
	clipped: bool,
	one_dim_knots: HashMap<usize, Vec<f64>>,
	constant_outputs: Vec<bool>,
	default_output: Vec<f64>,
	peak_seeds: Vec<(Vec<f64>, Vec<f64>)>,
	jumps: Vec<(usize, Vec<f64>)>,
	jump_contexts: Vec<(Vec<f64>, Vec<usize>)>,
	random_seeds: Vec<Vec<f64>>,
}

/// `ReverseMapper`: prepares an avar inverse solver for multiple targets.
///
/// Pin and vary constraints are fixed at construction.
/// [`reverse`](Self::reverse) takes the target, unit flags, output filtering
/// and sparsity tolerance, returning the same `(location, error)` pair as the
/// module-level [`reverse`] function. Up to `cache_size` target solutions are
/// memoized; zero disables this cache.
#[derive(Debug, Clone)]
pub struct ReverseMapper {
	axes: Vec<AxisInfo>,
	pinned: Vec<(String, f64)>,
	cache_size: usize,
	cache: Vec<(CacheKey, (Vec<f64>, f64))>,
	prepared: Option<Box<Prepared>>,
	stats: Cell<ReverseStats>,
}

/// `np.clip(v, lo, hi)`.
fn clip(v: f64, lo: f64, hi: f64) -> f64 {
	if v.is_nan() {
		return v;
	}
	let v = if v < lo { lo } else { v };
	if v > hi { hi } else { v }
}

/// `tuple(x)` as a hashable key: `0.0` and `-0.0` are equal.
fn key_of(x: &[f64]) -> Vec<u64> {
	x.iter()
		.map(|v| if *v == 0.0 { 0 } else { v.to_bits() })
		.collect()
}

/// The `np.linalg.norm` of the scored components of `a - b`.
fn scored_norm(a: &[f64], b: &[f64], scored: &[bool]) -> f64 {
	let diff: Vec<f64> = a
		.iter()
		.zip(b)
		.zip(scored)
		.filter(|(_, s)| **s)
		.map(|((a, b), _)| a - b)
		.collect();
	norm(&diff)
}

fn count_nonzero(x: &[f64]) -> usize {
	x.iter().filter(|v| **v != 0.0).count()
}

impl ReverseMapper {
	/// `ReverseMapper(font, pinned=..., vary=..., cache_size=...)`. `pinned`
	/// fixes axes at pre-fvar values (`None` for the default); `vary` restricts
	/// the inputs that may move.
	pub fn new(
		font: &mut Font,
		pinned: &[(String, Option<f64>)],
		vary: Option<&[String]>,
		cache_size: usize,
	) -> Result<Self> {
		if !font.contains(Tag::new(b"fvar")) {
			return Err(Error::value("Font does not contain an 'fvar' table").into());
		}
		let forward = ForwardMapper::new(font)?;
		Self::from_forward(forward, pinned, vary, cache_size)
	}

	/// [`new`](Self::new) with a prepared forward mapper.
	pub(crate) fn from_forward(
		forward: ForwardMapper,
		pinned: &[(String, Option<f64>)],
		vary: Option<&[String]>,
		cache_size: usize,
	) -> Result<Self> {
		let axes = forward.axes.clone();
		let triple = |tag: &str| forward.triple(tag).unwrap_or_default();
		// `dict(pinned)`: the last value of a tag wins, at its first position.
		let mut pins: Vec<(String, Option<f64>)> = Vec::new();
		for (tag, value) in pinned {
			match pins.iter_mut().find(|(t, _)| t == tag) {
				Some(entry) => entry.1 = *value,
				None => pins.push((tag.clone(), *value)),
			}
		}
		let keys = pins
			.iter()
			.map(|e| e.0.as_str())
			.chain(vary.into_iter().flatten().map(String::as_str));
		if let Some(unknown) = unknown_tags(keys, &forward.tags) {
			return Err(Error::value(format!("Unknown axis tag(s): {unknown}")).into());
		}
		if let Some(vary) = vary {
			let mut conflict: Vec<&str> = vary
				.iter()
				.filter(|t| pins.iter().any(|(p, _)| p == *t))
				.map(String::as_str)
				.collect();
			conflict.sort_unstable();
			conflict.dedup();
			if !conflict.is_empty() {
				return Err(Error::value(format!(
					"Axis(es) cannot be both varied and pinned: {}",
					conflict.join(", ")
				))
				.into());
			}
		}
		let mut pinned: Vec<(String, f64)> = pins
			.into_iter()
			.map(|(tag, value)| {
				let v = value.unwrap_or_else(|| triple(&tag).1);
				(tag, v)
			})
			.collect();
		for axis in &axes {
			let tag = &axis.tag;
			let position = pinned.iter().position(|(t, _)| t == tag);
			// An explicit vary list overrides hidden flags and fixes every
			// unlisted input; otherwise hidden inputs stay at their defaults.
			match vary {
				None => {
					if axis.flags & 1 != 0 {
						match position {
							Some(p) => {
								if pinned[p].1 != axis.triple.1 {
									return Err(Error::value(format!(
										"Hidden axis {tag} must stay at its default"
									))
									.into());
								}
								pinned[p].1 = axis.triple.1;
							}
							None => pinned.push((tag.clone(), axis.triple.1)),
						}
					}
				}
				Some(vary) => {
					if !vary.contains(tag) && position.is_none() {
						pinned.push((tag.clone(), axis.triple.1));
					}
				}
			}
		}
		for (tag, value) in &pinned {
			let (lo, _, hi) = triple(tag);
			if !value.is_finite() || !(lo <= *value && *value <= hi) {
				return Err(Error::value(format!(
					"Pinned coordinate for {tag} must be in [{}, {}]",
					float_repr(lo),
					float_repr(hi)
				))
				.into());
			}
		}
		let mut mapper = ReverseMapper {
			axes,
			pinned,
			cache_size,
			cache: Vec::new(),
			prepared: None,
			stats: Cell::new(ReverseStats::default()),
		};
		if mapper.axes.is_empty() {
			return Ok(mapper);
		}
		mapper.prepared = Some(Box::new(mapper.prepare(forward)?));
		Ok(mapper)
	}

	fn pinned_value(&self, tag: &str) -> Option<f64> {
		self.pinned.iter().find(|(t, _)| t == tag).map(|e| e.1)
	}

	fn prepare(&self, forward: ForwardMapper) -> Result<Prepared> {
		let mapping = AvarMapping::new(&forward)?;
		let axes = &self.axes;
		let n = axes.len();
		// Normalize inputs so weight, optical size, etc. have comparable
		// scales. An endpoint default makes the domain one-sided. Hidden,
		// pinned, and collapsed inputs are excluded from optimization.
		let lower: Vec<f64> = axes
			.iter()
			.map(|a| if a.triple.0 < a.triple.1 { -1.0 } else { 0.0 })
			.collect();
		let upper: Vec<f64> = axes
			.iter()
			.map(|a| if a.triple.1 < a.triple.2 { 1.0 } else { 0.0 })
			.collect();
		let fixed = axes
			.iter()
			.map(|a| {
				normalize_value(
					self.pinned_value(&a.tag).unwrap_or(a.triple.1),
					a.triple,
					false,
				)
			})
			.collect::<fontoxide_ttlib::Result<Vec<f64>>>()?;
		let free: Vec<usize> = (0..n)
			.filter(|&i| self.pinned_value(&axes[i].tag).is_none() && lower[i] < upper[i])
			.collect();
		let separable = !mapping.supports.iter().any(|s| !s.is_empty());
		let offset: Vec<f64> = (0..n)
			.map(|i| {
				let row: Vec<f64> = (0..mapping.deltas.cols)
					.map(|c| mapping.deltas.get(i, c))
					.collect();
				least_squares::sum(&row)
			})
			.collect();
		let clipped = forward.has_instancer();
		let mut one_dim_knots = HashMap::new();
		if !separable {
			for &i in &free {
				let segments = &mapping.segments[i];
				let (lo, hi) = (lower[i], upper[i]);
				let mut knots: Vec<f64> = [lo, hi]
					.into_iter()
					.chain(
						segments
							.iter()
							.map(|e| e.0)
							.filter(|k| lo <= *k && *k <= hi),
					)
					.collect();
				let mut edges: Vec<f64> = Vec::new();
				for support in &mapping.supports {
					for &(axis, a, p, b) in support {
						if axis == i {
							edges.extend([a, p, b]);
						}
					}
				}
				for edge in sorted_set(edges) {
					knots.extend(segment_preimages(edge, segments, lo, hi));
				}
				one_dim_knots.insert(i, sorted_set(knots));
			}
		}
		let constant_outputs: Vec<bool> = (0..n)
			.map(|i| mapping.constant_deltas[i] && !free.contains(&i))
			.collect();
		let default_location: DictLocation = axes
			.iter()
			.map(|a| {
				(
					a.tag.clone(),
					self.pinned_value(&a.tag).unwrap_or(a.triple.1),
				)
			})
			.collect();
		let default_output = forward.map(&default_location, false, true, false)?;
		let default_output: Vec<f64> = mapping
			.tags
			.iter()
			.map(|t| get(&default_output, t).unwrap_or(0.0))
			.collect();
		// Cache each region-peak seed and its unrounded forward value. Only
		// ranking these seeds against the new target must happen per call.
		let mut peak_seeds = Vec::new();
		let mut jumps: Vec<(usize, Vec<f64>)> = Vec::new();
		let mut jump_contexts: Vec<(Vec<f64>, Vec<usize>)> = Vec::new();
		// `jump_preimages` by (axis, peak, start == peak, end == peak).
		type JumpKey = (usize, u64, bool, bool);
		let mut jump_cache: Vec<(JumpKey, Vec<f64>)> = Vec::new();
		for support in &mapping.supports {
			let mut x = fixed.clone();
			for &(i, _, peak, _) in support {
				if free.contains(&i) {
					x[i] = inverse_segment(peak, &mapping.segments[i], lower[i], upper[i]);
				}
			}
			let raw = mapping.call(&x, Some(&[])).0;
			peak_seeds.push((x.clone(), raw.iter().map(|v| clip(*v, -1.0, 1.0)).collect()));
			let mut boundaries: Vec<(usize, Vec<f64>)> = Vec::new();
			for &(i, start, peak, end) in support {
				if !free.contains(&i) || (start != peak && peak != end) {
					continue;
				}
				let key = (
					i,
					if peak == 0.0 { 0 } else { peak.to_bits() },
					start == peak,
					end == peak,
				);
				let roots = match jump_cache.iter().find(|(k, _)| *k == key) {
					Some((_, roots)) => roots.clone(),
					None => {
						let roots = jump_preimages(
							peak,
							start == peak,
							end == peak,
							&mapping.segments[i],
							lower[i],
							upper[i],
						);
						jump_cache.push((key, roots.clone()));
						roots
					}
				};
				if !roots.is_empty() {
					match boundaries.iter_mut().find(|(k, _)| *k == i) {
						Some(entry) => entry.1 = roots.clone(),
						None => boundaries.push((i, roots.clone())),
					}
					let position = match jumps.iter().position(|(k, _)| *k == i) {
						Some(position) => position,
						None => {
							jumps.push((i, Vec::new()));
							jumps.len() - 1
						}
					};
					for root in roots {
						if !jumps[position].1.contains(&root) {
							jumps[position].1.push(root);
						}
					}
				}
			}
			if !boundaries.is_empty() {
				// Keep a region-peak context so product tents are active even
				// when the current best solution has zero gradient elsewhere.
				// Hold all its jump coordinates together to test intersections
				// that would disappear if any one coordinate moved off-plane.
				let mut context = x.clone();
				for (i, roots) in &boundaries {
					context[*i] = min_by_key(roots, |value| (value - x[*i]).abs());
				}
				let locked: Vec<usize> = boundaries.iter().map(|e| e.0).collect();
				jump_contexts.push((context.clone(), locked.clone()));
				// Cover alternate avar1 preimages without forming an
				// exponential Cartesian product across every affected axis.
				for (i, roots) in &boundaries {
					for &value in roots {
						let mut alternate = context.clone();
						alternate[*i] = value;
						jump_contexts.push((alternate, locked.clone()));
					}
				}
			}
		}
		for (_, values) in &mut jumps {
			*values = sorted_set(values.iter().copied());
		}
		// `dict.fromkeys`: drop repeated contexts, keeping the first.
		let mut unique: Vec<(Vec<f64>, Vec<usize>)> = Vec::new();
		for (context, locked) in jump_contexts {
			let key = key_of(&context);
			if !unique.iter().any(|(c, l)| key_of(c) == key && *l == locked) {
				unique.push((context, locked));
			}
		}
		let mut rng = Generator::new(0);
		let random_seeds = (0..4).map(|_| rng.uniform(&lower, &upper)).collect();
		Ok(Prepared {
			mapping,
			forward,
			lower,
			upper,
			fixed,
			free,
			separable,
			offset,
			clipped,
			one_dim_knots,
			constant_outputs,
			default_output,
			peak_seeds,
			jumps,
			jump_contexts: unique,
			random_seeds,
		})
	}

	/// The counters of the work done so far.
	pub fn stats(&self) -> ReverseStats {
		self.stats.get()
	}

	fn count(&self, f: impl FnOnce(&mut ReverseStats)) {
		let mut stats = self.stats.get();
		f(&mut stats);
		self.stats.set(stats);
	}

	/// `clear_cache`: discards the memoized targets; retains the prepared
	/// font and constraints.
	pub fn clear_cache(&mut self) {
		self.cache.clear();
	}

	/// `reverse(location, ...)`: solves one target, with the same options as
	/// the module-level [`reverse`]. Returns the location and the output error.
	pub fn reverse(
		&mut self,
		location: &[(String, f64)],
		options: &ReverseOptions,
	) -> Result<(DictLocation, f64)> {
		let tolerance = options.tolerance;
		if !tolerance.is_finite() || tolerance < 0.0 {
			return Err(Error::value("tolerance must be finite and non-negative").into());
		}
		let tags: Vec<String> = self.axes.iter().map(|a| a.tag.clone()).collect();
		if let Some(unknown) = unknown_tags(location.iter().map(|e| e.0.as_str()), &tags) {
			return Err(Error::value(format!("Unknown axis tag(s): {unknown}")).into());
		}
		// `location.items()` of the dict.
		let mut items: Vec<(String, f64)> = Vec::new();
		for (tag, value) in location {
			match items.iter_mut().find(|(t, _)| t == tag) {
				Some(entry) => entry.1 = *value,
				None => items.push((tag.clone(), *value)),
			}
		}
		for (tag, value) in &items {
			if !value.is_finite()
				|| (options.input_normalized && !(-1.0 <= *value && *value <= 1.0))
			{
				return Err(Error::value(format!(
					"Invalid target coordinate for {tag}: {}",
					float_repr(*value)
				))
				.into());
			}
		}
		let Some(prepared) = self.prepared.as_deref() else {
			return Ok((DictLocation::new(), 0.0));
		};
		let target = self
			.axes
			.iter()
			.map(|a| {
				if options.input_normalized {
					Ok(get(&items, &a.tag).unwrap_or(0.0))
				} else {
					normalize_value(get(&items, &a.tag).unwrap_or(a.triple.1), a.triple, false)
				}
			})
			.collect::<fontoxide_ttlib::Result<Vec<f64>>>()?;
		// Equal numeric targets can constrain different outputs: an omitted
		// hidden/pinned axis is unconstrained, while an explicit zero is not.
		let scored: Vec<bool> = self
			.axes
			.iter()
			.enumerate()
			.map(|(i, a)| {
				get(&items, &a.tag).is_some() || (!options.partial && prepared.free.contains(&i))
			})
			.collect();
		let same_key = |k: &CacheKey| {
			k.0.len() == target.len()
				&& k.0.iter().zip(&target).all(|(a, b)| a == b)
				&& k.1 == scored
				&& k.2 == tolerance
		};
		let cached = if self.cache_size > 0 {
			self.cache.iter().position(|(k, _)| same_key(k))
		} else {
			None
		};
		let (coordinates, error) = match cached {
			Some(p) => {
				let entry = self.cache.remove(p);
				let value = entry.1.clone();
				self.cache.push(entry);
				value
			}
			None => {
				let value = self.solve(prepared, &target, &scored, tolerance)?;
				if self.cache_size > 0 {
					self.cache
						.push(((target.clone(), scored.clone(), tolerance), value.clone()));
					if self.cache.len() > self.cache_size {
						self.cache.remove(0);
					}
				}
				value
			}
		};
		let mut result = DictLocation::new();
		for (axis, &value) in self.axes.iter().zip(&coordinates) {
			if options.drop_zeroes && value == 0.0 {
				continue;
			}
			let v = if options.output_normalized {
				value
			} else {
				self.pinned_value(&axis.tag)
					.unwrap_or_else(|| denormalize(value, axis.triple))
			};
			result.push((axis.tag.clone(), v));
		}
		Ok((result, error))
	}

	/// `_linearCandidates`: with every other input fixed, product tents and
	/// avar1 are affine between their knots. Splits again where an output
	/// saturates, then minimizes `||a*t+b-target||^2` by projecting onto the
	/// line segment.
	#[allow(clippy::too_many_arguments)]
	fn linear_candidates(
		&self,
		p: &Prepared,
		seed: &[f64],
		i: usize,
		lo: f64,
		hi: f64,
		target: &[f64],
		scored: &[bool],
	) -> Result<Vec<Vec<f64>>> {
		let knots = p.one_dim_knots.get(&i).map_or(&[][..], |k| k.as_slice());
		let points = sorted_set(
			[lo, hi]
				.into_iter()
				.chain(knots.iter().copied().filter(|v| lo <= *v && *v <= hi)),
		);
		let mut candidates = points.clone();
		if lo <= 0.0 && 0.0 <= hi && !candidates.contains(&0.0) {
			candidates.push(0.0);
		}
		let triple = self.axes[i].triple;
		for w in points.windows(2) {
			let (left, right) = (w[0], w[1]);
			let mid = (left + right) / 2.0;
			if !(left < mid && mid < right) {
				continue;
			}
			let mut x = seed.to_vec();
			x[i] = mid;
			let (raw, jac) = p.mapping.call(&x, Some(&[i]));
			let slope: Vec<f64> = (0..jac.rows).map(|r| jac.get(r, 0)).collect();
			let mut cuts = vec![left, right];
			if p.clipped {
				for (value, derivative) in raw.iter().zip(&slope) {
					if *derivative != 0.0 {
						for edge in [-1.0, 1.0] {
							let root = mid + (edge - value) / derivative;
							if left < root && root < right && !cuts.contains(&root) {
								cuts.push(root);
							}
						}
					}
				}
			}
			let cuts = sorted_set(cuts);
			for c in cuts.windows(2) {
				let (a, b) = (c[0], c[1]);
				let center = (a + b) / 2.0;
				let values: Vec<f64> = raw
					.iter()
					.zip(&slope)
					.map(|(r, s)| r + s * (center - mid))
					.collect();
				let active: Vec<bool> = (0..values.len())
					.map(|k| scored[k] && (!p.clipped || (values[k] > -1.0 && values[k] < 1.0)))
					.collect();
				let direction: Vec<f64> = (0..slope.len())
					.filter(|&k| active[k])
					.map(|k| slope[k])
					.collect();
				let denominator = dot(&direction, &direction);
				let optimum = if denominator != 0.0 {
					let residual: Vec<f64> = (0..values.len())
						.filter(|&k| active[k])
						.map(|k| values[k] - target[k])
						.collect();
					center - dot(&direction, &residual) / denominator
				} else {
					0.0
				};
				// Evaluate the exact knot separately: its value can differ
				// from either limit when a tent has a collapsed edge.
				let lower = adjacent_input(a, triple, 1.0)?;
				let upper = adjacent_input(b, triple, -1.0)?;
				if lower <= upper {
					for v in [clip(optimum, lower, upper), clip(0.0, lower, upper)] {
						if !candidates.contains(&v) {
							candidates.push(v);
						}
					}
				}
			}
		}
		Ok(sorted_set(candidates)
			.into_iter()
			.map(|value| {
				let mut x = seed.to_vec();
				x[i] = value;
				x
			})
			.collect())
	}

	fn solve(
		&self,
		p: &Prepared,
		target: &[f64],
		scored: &[bool],
		tolerance: f64,
	) -> Result<(Vec<f64>, f64)> {
		self.count(|s| s.solves += 1);
		Solver {
			mapper: self,
			p,
			target,
			scored,
			tolerance,
			candidates: Vec::new(),
			index: HashMap::new(),
			linear_solved: Vec::new(),
		}
		.run()
	}
}

/// A candidate of `_solve`: its output error and its coordinates.
type Candidate = (f64, Vec<f64>);

/// The state of one `_solve`.
struct Solver<'a> {
	mapper: &'a ReverseMapper,
	p: &'a Prepared,
	target: &'a [f64],
	scored: &'a [bool],
	tolerance: f64,
	/// `candidates`, in insertion order.
	candidates: Vec<Candidate>,
	index: HashMap<Vec<u64>, usize>,
	#[allow(clippy::type_complexity)]
	linear_solved: Vec<((usize, Vec<u64>), Vec<(f64, f64)>)>,
}

impl Solver<'_> {
	fn add_many(&mut self, points: &[Vec<f64>]) -> Result<()> {
		let p = self.p;
		let mut pending: Vec<Vec<f64>> = Vec::new();
		let mut pending_keys: Vec<Vec<u64>> = Vec::new();
		for x in points {
			let mut x = x.clone();
			for &i in &p.free {
				if x[i].abs() < 1e-10 {
					x[i] = 0.0;
				}
			}
			let key = key_of(&x);
			if !self.index.contains_key(&key) && !pending_keys.contains(&key) {
				pending_keys.push(key);
				pending.push(x);
			}
		}
		for (key, x) in pending_keys.into_iter().zip(pending) {
			let user: DictLocation = self
				.mapper
				.axes
				.iter()
				.zip(&x)
				.map(|(a, v)| {
					(
						a.tag.clone(),
						self.mapper
							.pinned_value(&a.tag)
							.unwrap_or_else(|| denormalize(*v, a.triple)),
					)
				})
				.collect();
			self.mapper.count(|s| s.scores += 1);
			let actual = p.forward.map(&user, false, true, false)?;
			let actual: Vec<f64> = p
				.mapping
				.tags
				.iter()
				.map(|t| get(&actual, t).unwrap_or(0.0))
				.collect();
			let error = scored_norm(&actual, self.target, self.scored);
			self.index.insert(key, self.candidates.len());
			self.candidates.push((error, x));
		}
		Ok(())
	}

	fn add(&mut self, x: &[f64]) -> Result<()> {
		self.add_many(std::slice::from_ref(&x.to_vec()))
	}

	/// `best()`: output accuracy comes first, up to the requested tolerance.
	/// Uses the smallest residual seen across all candidates as the error
	/// budget's anchor, so successive axis removals cannot accumulate tolerance
	/// loss. Within that budget prefers fewer non-default inputs, then
	/// accuracy, then proximity to default.
	fn best(&self) -> (f64, Vec<f64>) {
		let error = self
			.candidates
			.iter()
			.map(|c| c.0)
			.fold(f64::INFINITY, f64::min);
		let bound = error + self.tolerance;
		let mut best: Option<(&Candidate, (usize, f64, f64))> = None;
		for c in &self.candidates {
			if !matches!(
				c.0.partial_cmp(&bound),
				Some(Ordering::Less | Ordering::Equal)
			) {
				continue;
			}
			let key = (count_nonzero(&c.1), c.0, dot(&c.1, &c.1));
			let better = match &best {
				None => true,
				Some((_, k)) => {
					key.0 < k.0 || (key.0 == k.0 && (key.1 < k.1 || (key.1 == k.1 && key.2 < k.2)))
				}
			};
			if better {
				best = Some((c, key));
			}
		}
		best.map_or((f64::INFINITY, Vec::new()), |(c, _)| c.clone())
	}

	fn solve(
		&mut self,
		seed: &[f64],
		varying: &[usize],
		bounds: Option<(&[f64], &[f64])>,
	) -> Result<()> {
		let p = self.p;
		let target = self.target;
		let scored = self.scored;
		let mut x = seed.to_vec();
		let (box_lower, box_upper) = bounds.unwrap_or((&p.lower, &p.upper));
		if bounds.is_some() {
			for &i in varying {
				x[i] = clip(x[i], box_lower[i], box_upper[i]);
			}
		}
		self.add(&x)?;
		if varying.is_empty() {
			return Ok(());
		}
		if p.separable {
			// No region depends on an input: outputs separate by axis,
			// possibly with a constant avar2 offset. Invert each segment map
			// directly, choosing its preimage nearest the default.
			for &i in varying {
				x[i] = inverse_segment(
					target[i] - p.offset[i],
					&p.mapping.segments[i],
					box_lower[i],
					box_upper[i],
				);
			}
			return self.add(&x);
		}
		if varying.len() == 1 {
			let i = varying[0];
			let others: Vec<f64> = x
				.iter()
				.enumerate()
				.filter(|(j, _)| *j != i)
				.map(|e| *e.1)
				.collect();
			let key = (i, key_of(&others));
			let (lo, hi) = (box_lower[i], box_upper[i]);
			let position = match self.linear_solved.iter().position(|(k, _)| *k == key) {
				Some(position) => position,
				None => {
					self.linear_solved.push((key, Vec::new()));
					self.linear_solved.len() - 1
				}
			};
			let ranges = &mut self.linear_solved[position].1;
			if ranges.iter().any(|&(a, b)| a <= lo && hi <= b) {
				return Ok(());
			}
			ranges.push((lo, hi));
			let candidates = self
				.mapper
				.linear_candidates(p, &x, i, lo, hi, target, scored)?;
			for candidate in candidates {
				self.add(&candidate)?;
			}
			return Ok(());
		}
		// First seek an exact inverse without the flat plateaus introduced by
		// clipping. At +/-1 the target is an inequality on the unclipped map.
		// Then minimize the true clipped output error, also for unreachable
		// targets (the two objectives need not have the same nearest point).
		let lb: Vec<f64> = varying.iter().map(|&i| box_lower[i]).collect();
		let ub: Vec<f64> = varying.iter().map(|&i| box_upper[i]).collect();
		for clipped in [false, true] {
			let x0: Vec<f64> = varying.iter().map(|&i| x[i]).collect();
			let mut evaluate = |v: &[f64]| -> Result<(Vec<f64>, Matrix)> {
				for (&i, &value) in varying.iter().zip(v) {
					x[i] = value;
				}
				let (raw, mut jac) = p.mapping.call(&x, Some(varying));
				let mut residual = Vec::with_capacity(raw.len());
				let mut active = Vec::with_capacity(raw.len());
				for k in 0..raw.len() {
					if clipped {
						let r = clip(raw[k], -1.0, 1.0) - target[k];
						residual.push(if scored[k] { r } else { 0.0 });
						active.push(raw[k] >= -1.0 && raw[k] <= 1.0 && scored[k]);
					} else {
						let a = scored[k]
							&& !((target[k] == 1.0 && raw[k] > 1.0)
								|| (target[k] == -1.0 && raw[k] < -1.0));
						residual.push(if a { raw[k] - target[k] } else { 0.0 });
						active.push(a);
					}
				}
				for (k, active) in active.iter().enumerate() {
					let factor = if *active { 1.0 } else { 0.0 };
					for c in 0..jac.cols {
						*jac.at(k, c) *= factor;
					}
				}
				Ok((residual, jac))
			};
			// Trust-region least squares repeatedly solves a bounded local
			// linear problem using this Jacobian, then checks the nonlinear
			// residual before accepting a step.
			self.mapper.count(|s| s.least_squares += 1);
			let result = least_squares::least_squares(
				&mut evaluate,
				&x0,
				&lb,
				&ub,
				Tolerances {
					ftol: SOLVER_TOLERANCE,
					xtol: SOLVER_TOLERANCE,
					gtol: SOLVER_TOLERANCE,
					max_nfev: 200,
				},
			)?;
			for (&i, &value) in varying.iter().zip(&result.x) {
				x[i] = value;
			}
			self.add(&x)?;
			if !clipped
				&& result.optimality < SOLVER_TOLERANCE
				&& result.x.iter().zip(&lb).all(|(x, l)| *x > l + 1e-9)
				&& result.x.iter().zip(&ub).all(|(x, u)| *x < u - 1e-9)
			{
				// A second solve would immediately satisfy the same gtol if
				// clipping leaves both residual and Jacobian unchanged. Stay
				// away from the bounds: SciPy nudges an initial point inward
				// there, which can change the restarted problem.
				let (raw, mut jac) = p.mapping.call(&x, Some(varying));
				let clipped_residual: Vec<f64> = (0..raw.len())
					.map(|k| {
						if scored[k] {
							clip(raw[k], -1.0, 1.0) - target[k]
						} else {
							0.0
						}
					})
					.collect();
				for k in 0..jac.rows {
					let active = scored[k] && raw[k] >= -1.0 && raw[k] <= 1.0;
					let factor = if active { 1.0 } else { 0.0 };
					for c in 0..jac.cols {
						*jac.at(k, c) *= factor;
					}
				}
				if result.fun == clipped_residual && result.jac.data == jac.data {
					break;
				}
			}
		}
		Ok(())
	}

	fn run(mut self) -> Result<(Vec<f64>, f64)> {
		let p = self.p;
		let target = self.target;
		let scored = self.scored;
		let (lower, upper, fixed, free) = (&p.lower, &p.upper, &p.fixed, &p.free);
		let n = fixed.len();
		// Fixed inputs with zero delta rows produce constant outputs. Their
		// residual is an unavoidable error floor. If the default free inputs fit
		// all remaining outputs exactly, they attain that floor with the
		// smallest possible number of non-default coordinates.
		let dynamic: Vec<bool> = (0..n)
			.map(|i| scored[i] && !p.constant_outputs[i])
			.collect();
		let mut nearest = target.to_vec();
		if p.forward.version == 2 {
			// Every avar2 output lies on the F2Dot14 grid, even with a NULL
			// VarStore. Include both half-tick ties by comparing distances,
			// rather than requiring the particular rounded coordinate.
			for v in &mut nearest {
				*v = (*v * 16384.0 + 0.5).floor() / 16384.0;
			}
		}
		for i in 0..n {
			if p.constant_outputs[i] {
				nearest[i] = p.default_output[i];
			}
		}
		let minimum_deviation: Vec<f64> = (0..n).map(|i| (nearest[i] - target[i]).abs()).collect();
		let error_floor = {
			let v: Vec<f64> = (0..n)
				.filter(|&i| scored[i])
				.map(|i| minimum_deviation[i])
				.collect();
			norm(&v)
		};
		if (0..n)
			.filter(|&i| dynamic[i])
			.all(|i| (p.default_output[i] - target[i]).abs() == minimum_deviation[i])
		{
			return Ok((
				fixed.clone(),
				scored_norm(&p.default_output, target, scored),
			));
		}

		// The default promotes sparse solutions; inverting avar1 alone gives
		// a better guess when its segment maps depart substantially from
		// identity. Keep the target-as-input guess too, since avar2 can undo
		// that remapping.
		let mut seeds: Vec<Vec<f64>> = vec![
			fixed.clone(),
			(0..n)
				.map(|i| inverse_segment(target[i], &p.mapping.segments[i], lower[i], upper[i]))
				.collect(),
			(0..n)
				.map(|i| clip(target[i], lower[i], upper[i]))
				.collect(),
		];
		// Rank the prepared seeds for this target, preserving their original
		// order on ties.
		let mut peaks: Vec<(f64, &Vec<f64>)> = p
			.peak_seeds
			.iter()
			.map(|(x, value)| (scored_norm(value, target, scored), x))
			.collect();
		peaks.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
		seeds.extend(peaks.iter().take(8).map(|e| e.1.clone()));
		seeds.extend(p.random_seeds.iter().cloned());
		if p.separable || free.len() == 1 {
			seeds = vec![fixed.clone()];
		}
		let mut seen: Vec<Vec<u64>> = Vec::new();
		for seed in seeds {
			let mut seed = seed;
			for i in 0..n {
				if !free.contains(&i) {
					seed[i] = fixed[i];
				}
			}
			let key = key_of(&seed);
			if seen.contains(&key) {
				continue;
			}
			seen.push(key);
			self.solve(&seed, free, None)?;
		}

		if !p.jumps.is_empty() && free.len() > 1 {
			// A gradient cannot guide a solve onto a zero-width support. Fit
			// its exact boundary with the jump axes held fixed, including
			// intersections of several jump planes in the same product tent.
			for (seed, locked) in &p.jump_contexts {
				let varying: Vec<usize> = free
					.iter()
					.copied()
					.filter(|i| !locked.contains(i))
					.collect();
				self.solve(seed, &varying, None)?;
			}
			let adjacent = |value: f64, i: usize, direction: f64| {
				adjacent_input(value, self.mapper.axes[i].triple, direction)
			};
			for (i, boundaries) in &p.jumps {
				let i = *i;
				for (index, &boundary) in boundaries.iter().enumerate() {
					// Project the current best fit onto each plane as well:
					// other axes may need values far from the region peak.
					let mut seed = self.best().1;
					seed[i] = boundary;
					let others: Vec<usize> = free.iter().copied().filter(|&j| j != i).collect();
					self.solve(&seed, &others, None)?;
					let contexts: Vec<&Vec<f64>> = p
						.jump_contexts
						.iter()
						.filter(|(x, locked)| locked.contains(&i) && x[i] == boundary)
						.map(|e| &e.0)
						.collect();
					let mut anchors = vec![self.best().1];
					if !contexts.is_empty() {
						let errors: Vec<f64> = contexts
							.iter()
							.map(|x| {
								let raw = p.mapping.call(x, Some(&[])).0;
								let clipped: Vec<f64> =
									raw.iter().map(|v| clip(*v, -1.0, 1.0)).collect();
								scored_norm(&clipped, target, scored)
							})
							.collect();
						let mut best = 0;
						for (k, e) in errors.iter().enumerate() {
							if *e < errors[best] {
								best = k;
							}
						}
						anchors.push(contexts[best].clone());
					}
					// Search the two adjacent intervals independently. Bounds
					// prevent trust-region steps from crossing this axis's
					// jumps and invalidating the local linear approximation.
					let mut intervals = Vec::new();
					if lower[i] < boundary {
						let left = if index > 0 {
							boundaries[index - 1]
						} else {
							lower[i]
						};
						intervals.push((
							if index > 0 {
								adjacent(left, i, 1.0)?
							} else {
								left
							},
							adjacent(boundary, i, -1.0)?,
						));
					}
					if boundary < upper[i] {
						let last = index + 1 >= boundaries.len();
						let right = if last {
							upper[i]
						} else {
							boundaries[index + 1]
						};
						intervals.push((
							adjacent(boundary, i, 1.0)?,
							if last {
								right
							} else {
								adjacent(right, i, -1.0)?
							},
						));
					}
					for (lo, hi) in intervals {
						if lo > hi {
							continue; // No representable input between these jumps.
						}
						let mut box_lower = lower.clone();
						let mut box_upper = upper.clone();
						box_lower[i] = lo;
						box_upper[i] = hi;
						let varying: Vec<usize> = if lo < hi {
							free.clone()
						} else {
							free.iter().copied().filter(|&j| j != i).collect()
						};
						for anchor in &anchors {
							let mut seed = anchor.clone();
							seed[i] = if hi < boundary {
								lo.max(hi - ((hi - lo) / 2.0).min(1.0 / 16384.0))
							} else {
								hi.min(lo + ((hi - lo) / 2.0).min(1.0 / 16384.0))
							};
							self.solve(&seed, &varying, Some((&box_lower, &box_upper)))?;
						}
					}
				}
			}
		}

		// Try dropping each non-default axis, refitting the others. Accept only
		// candidates within the output-error budget, then repeat after a
		// removal. Backward elimination is greedy; finding the sparsest
		// possible subset would be combinatorial.
		loop {
			let (_, x) = self.best();
			let active: Vec<usize> = free.iter().copied().filter(|&i| x[i] != 0.0).collect();
			for &i in &active {
				let mut seed = x.clone();
				seed[i] = 0.0;
				let others: Vec<usize> = active.iter().copied().filter(|&j| j != i).collect();
				self.solve(&seed, &others, None)?;
			}
			if count_nonzero(&self.best().1) >= count_nonzero(&x) {
				break;
			}
		}

		// Refine against the rounded forward map on a small coordinate
		// stencil. One tick in intermediate space is divided by the local avar1
		// slope, so the intermediate coordinate moves about one F2Dot14 unit
		// even where the segment compresses.
		for _ in 0..3 {
			let (error, x) = self.best();
			// An unattainable zero is not a reason to keep probing: fixed
			// outputs and quantization may impose a strictly positive floor.
			if error <= error_floor {
				break;
			}
			let mut trials = Vec::new();
			for &i in free {
				let (_, slope) = segment(x[i], &p.mapping.segments[i]);
				if slope == 0.0 {
					continue; // A flat segment cannot move the intermediate value.
				}
				let step = 1.0 / (16384.0 * slope.abs());
				for offset in [-1.0, -0.5, 0.5, 1.0] {
					let mut trial = x.clone();
					trial[i] = clip(x[i] + offset * step, lower[i], upper[i]);
					trials.push(trial);
				}
			}
			self.add_many(&trials)?;
			if self.best().1 == x {
				break;
			}
		}

		let (error, x) = self.best();
		Ok((x, error))
	}
}

/// `reverse(font, location, ...)`: approximately inverts an avar (version 1 or
/// 2) mapping. Returns the location and the residual output error in
/// normalized coordinates, or `None` for a font without `fvar`.
///
/// `location` specifies post-avar targets. An omitted axis targets normalized
/// zero while its input is free; when its input is pinned or hidden it is left
/// unconstrained. `pinned` maps other axis tags to fixed pre-fvar values
/// (`None` for the default); `vary` restricts the inputs that may move.
pub fn reverse(
	font: &mut Font,
	location: &[(String, f64)],
	pinned: &[(String, Option<f64>)],
	vary: Option<&[String]>,
	options: &ReverseOptions,
) -> Result<Option<(DictLocation, f64)>> {
	if !font.contains(Tag::new(b"fvar")) {
		return Ok(None);
	}
	if !options.tolerance.is_finite() || options.tolerance < 0.0 {
		return Err(Error::value("tolerance must be finite and non-negative").into());
	}
	let mut mapper = ReverseMapper::new(font, pinned, vary, 0)?;
	mapper.reverse(location, options).map(Some)
}
