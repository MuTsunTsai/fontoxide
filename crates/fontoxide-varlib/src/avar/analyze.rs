//! Port of `fontTools.varLib.avar.analyze`: inspects avar features on the
//! slice with hidden inputs at their defaults.
//!
//! Structural features are candidates: overlapping regions can cancel them.
//! Coordinates describing their loci use user units; deltas and output bounds
//! use normalized coordinates. Quantization steps are not structural features.

use fontoxide_misc::py::sum_floats;
use fontoxide_misc::round_tools::ot_round;
use fontoxide_ttlib::ot::varc::NO_VARIATION_INDEX;
use fontoxide_ttlib::tables::json::JsonValue;
use fontoxide_ttlib::{Error, Font};

use super::contour;
use super::forward::{ForwardMapper, denormalize, get};
use super::reverse::{jump_preimages, next_after, sorted_set};
use crate::errors::Result;
use crate::models::{DictLocation, Support, normalize_value, piecewise_linear_map, support_scalar};

/// A Python number that may be an `int` or a `float`, as `json.dumps` prints
/// it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Number {
	/// An `int`.
	Int(i64),
	/// A `float`.
	Float(f64),
}

impl Number {
	/// The value.
	pub fn value(self) -> f64 {
		match self {
			Number::Int(v) => v as f64,
			Number::Float(v) => v,
		}
	}

	fn json(self) -> JsonValue {
		match self {
			Number::Int(v) => JsonValue::int(v),
			Number::Float(v) => JsonValue::Float(v),
		}
	}
}

fn float(v: f64) -> JsonValue {
	JsonValue::Float(v)
}

fn object(items: Vec<(&str, JsonValue)>) -> JsonValue {
	JsonValue::Object(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn location_json(location: &[(String, f64)]) -> JsonValue {
	JsonValue::Object(
		location
			.iter()
			.map(|(k, v)| (k.clone(), float(*v)))
			.collect(),
	)
}

/// `_tent(value, triple)`: `supportScalar` of one axis.
fn tent(value: f64, triple: (f64, f64, f64)) -> f64 {
	support_scalar(&[("axis".into(), value)], &[("axis".into(), triple)])
}

/// The keys of a mapping strictly between `lower` and `upper`, with both.
fn inner_points(mapping: &[(f64, f64)], lower: f64, upper: f64) -> Vec<f64> {
	sorted_set(
		[lower, upper].into_iter().chain(
			mapping
				.iter()
				.map(|e| e.0)
				.filter(|k| lower < *k && *k < upper),
		),
	)
}

/// `_preimages`: the preimages of `value` under a segment map within
/// `[lower, upper]`, including both ends of plateaus at `value`.
fn preimages(value: f64, mapping: &[(f64, f64)], lower: f64, upper: f64) -> Vec<f64> {
	let points = inner_points(mapping, lower, upper);
	let mut roots = Vec::new();
	for w in points.windows(2) {
		let (a, b) = (w[0], w[1]);
		let va = piecewise_linear_map(a, mapping);
		let vb = piecewise_linear_map(b, mapping);
		if va == vb && vb == value {
			roots.extend([a, b]);
		} else if va != vb && va.min(vb) <= value && value <= va.max(vb) {
			roots.push(a + (value - va) * (b - a) / (vb - va));
		}
	}
	sorted_set(roots)
}

/// `_merge_intervals`.
fn merge_intervals(mut intervals: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
	intervals.sort_by(|a, b| {
		a.0.partial_cmp(&b.0)
			.unwrap_or(std::cmp::Ordering::Equal)
			.then(a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
	});
	let mut merged: Vec<(f64, f64)> = Vec::new();
	for (a, b) in intervals {
		match merged.last_mut() {
			Some(last) if a <= last.1 => {
				// `max(b, last)`: `b` unless `last` is greater.
				if last.1.partial_cmp(&b) != Some(std::cmp::Ordering::Greater) {
					last.1 = b;
				}
			}
			_ => merged.push((a, b)),
		}
	}
	merged
}

/// `_support_ranges`: closed support bounds, including isolated peaks and
/// plateau preimages.
fn support_ranges(
	triple: (f64, f64, f64),
	mapping: &[(f64, f64)],
	lower: f64,
	upper: f64,
) -> Vec<(f64, f64)> {
	let mut points = inner_points(mapping, lower, upper);
	for v in [triple.0, triple.1, triple.2] {
		points.extend(preimages(v, mapping, lower, upper));
	}
	let points = sorted_set(points);
	let mut intervals: Vec<(f64, f64)> = points
		.iter()
		.filter(|p| tent(piecewise_linear_map(**p, mapping), triple) != 0.0)
		.map(|p| (*p, *p))
		.collect();
	intervals.extend(
		points
			.windows(2)
			.filter(|w| tent(piecewise_linear_map((w[0] + w[1]) / 2.0, mapping), triple) != 0.0)
			.map(|w| (w[0], w[1])),
	);
	merge_intervals(intervals)
}

/// A region with varying deltas, as `_AxisSpace` keeps it.
#[derive(Debug, Clone)]
struct Region {
	index: usize,
	support: Support,
	deltas: Vec<(String, f64)>,
	ranges: Vec<(String, Vec<(f64, f64)>)>,
}

/// `_AxisSpace`: the public input space of a font, with hidden and collapsed
/// inputs at their defaults.
#[derive(Debug, Clone)]
pub(crate) struct AxisSpace {
	pub(crate) forward: ForwardMapper,
	pub(crate) free: Vec<String>,
	pub(crate) fixed: Vec<(String, f64)>,
	domains: Vec<(String, (f64, f64))>,
	knots: Vec<(String, Vec<f64>)>,
	zranges: Vec<(String, (Number, Number))>,
	regions: Vec<Region>,
	/// The original terms of each output row: delta and support.
	rows: Vec<(String, Vec<(i64, Support)>)>,
}

fn lookup<'a, T>(items: &'a [(String, T)], key: &str) -> Option<&'a T> {
	items.iter().find(|(k, _)| k == key).map(|e| &e.1)
}

impl AxisSpace {
	pub(crate) fn new(font: &mut Font) -> Result<Self> {
		let forward = ForwardMapper::new(font)?;
		let free: Vec<String> = forward
			.axes
			.iter()
			.filter(|a| a.flags & 1 == 0 && a.triple.0 < a.triple.2)
			.map(|a| a.tag.clone())
			.collect();
		let fixed: Vec<(String, f64)> = forward
			.axes
			.iter()
			.filter(|a| !free.contains(&a.tag))
			.map(|a| (a.tag.clone(), a.triple.1))
			.collect();
		let domains: Vec<(String, (f64, f64))> = forward
			.axes
			.iter()
			.map(|a| {
				let (lo, default, hi) = a.triple;
				(
					a.tag.clone(),
					(
						if lo < default { -1.0 } else { 0.0 },
						if default < hi { 1.0 } else { 0.0 },
					),
				)
			})
			.collect();
		let mut knots = Vec::new();
		let mut zranges = Vec::new();
		for tag in &forward.tags {
			let is_free = free.contains(tag);
			let (lo, hi) = if is_free {
				*lookup(&domains, tag).unwrap_or(&(0.0, 0.0))
			} else {
				(0.0, 0.0)
			};
			let mapping = forward.segment(tag);
			let mut points = vec![lo, hi, 0.0];
			points.extend(mapping.iter().map(|e| e.0).filter(|k| lo < *k && *k < hi));
			let points = {
				let mut unique: Vec<f64> = Vec::new();
				for p in points {
					if !unique.contains(&p) {
						unique.push(p);
					}
				}
				unique
			};
			// For a fixed axis, the point is the integer 0; `piecewiseLinearMap`
			// returns it unchanged when the axis has no segment map.
			let as_number = |v: f64| {
				if !is_free && mapping.is_empty() {
					Number::Int(v as i64)
				} else {
					Number::Float(v)
				}
			};
			let mapped: Vec<f64> = points
				.iter()
				.map(|p| piecewise_linear_map(*p, mapping))
				.collect();
			let mut min = mapped[0];
			let mut max = mapped[0];
			for &v in &mapped[1..] {
				if v < min {
					min = v;
				}
				if v > max {
					max = v;
				}
			}
			knots.push((tag.clone(), points));
			zranges.push((tag.clone(), (as_number(min), as_number(max))));
		}
		let mut space = AxisSpace {
			rows: forward
				.tags
				.iter()
				.map(|t| (t.clone(), Vec::new()))
				.collect(),
			forward,
			free,
			fixed,
			domains,
			knots,
			zranges,
			regions: Vec::new(),
		};
		space.collect_regions()?;
		Ok(space)
	}

	fn domain(&self, tag: &str) -> (f64, f64) {
		*lookup(&self.domains, tag).unwrap_or(&(0.0, 0.0))
	}

	fn zrange(&self, tag: &str) -> (Number, Number) {
		*lookup(&self.zranges, tag).unwrap_or(&(Number::Float(0.0), Number::Float(0.0)))
	}

	fn add_knots(&mut self, tag: &str, values: Vec<f64>) {
		if let Some((_, knots)) = self.knots.iter_mut().find(|(t, _)| t == tag) {
			for v in values {
				if !knots.contains(&v) {
					knots.push(v);
				}
			}
		}
	}

	fn collect_regions(&mut self) -> Result<()> {
		if !self.forward.has_instancer() {
			return Ok(());
		}
		let Some(store) = self.forward.store.as_ref() else {
			return Ok(());
		};
		let regions = store.var_region_list.as_deref().map(|l| &l.region);
		// `by_region`, keyed by region index.
		// `by_region`: the support and the summed deltas of each region.
		type RegionDeltas = (usize, Support, Vec<(String, i64)>);
		let mut by_region: Vec<RegionDeltas> = Vec::new();
		for (tag, &index) in self.forward.tags.iter().zip(&self.forward.indices) {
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
			for (&r, &delta) in data.var_region_index.iter().zip(row) {
				if delta == 0 {
					continue;
				}
				let r = usize::from(r);
				let region = regions
					.and_then(|regions| regions.get(r))
					.ok_or_else(|| Error::ttlib("IndexError: list index out of range"))?;
				// `instancer._getSupport(r)`, filtered.
				let mut support: Support = Vec::new();
				for (i, a) in region.var_region_axis.iter().enumerate() {
					if a.peak_coord == 0.0 {
						continue;
					}
					let t = self
						.forward
						.tags
						.get(i)
						.ok_or_else(|| Error::ttlib("IndexError: tuple index out of range"))?;
					let triple = (a.start_coord, a.peak_coord, a.end_coord);
					match support.iter_mut().find(|(k, _)| k == t) {
						Some(entry) => entry.1 = triple,
						None => support.push((t.clone(), triple)),
					}
				}
				support.retain(|(_, (lo, peak, hi))| {
					*peak != 0.0 && lo <= peak && peak <= hi && !(*lo < 0.0 && 0.0 < *hi)
				});
				let position = match by_region.iter().position(|e| e.0 == r) {
					Some(position) => position,
					None => {
						by_region.push((r, support.clone(), Vec::new()));
						by_region.len() - 1
					}
				};
				let deltas = &mut by_region[position].2;
				match deltas.iter_mut().find(|(k, _)| k == tag) {
					Some(entry) => entry.1 += delta,
					None => deltas.push((tag.clone(), delta)),
				}
				// Keep original terms for conservative bounds and summation.
				if let Some((_, terms)) = self.rows.iter_mut().find(|(t, _)| t == tag) {
					terms.push((delta, support));
				}
			}
		}
		by_region.sort_by_key(|e| e.0);
		for (index, support, region_deltas) in by_region {
			let fixed_location: DictLocation = self
				.fixed
				.iter()
				.map(|(t, _)| (t.clone(), self.zrange(t).0.value()))
				.collect();
			let fixed_support: Support = support
				.iter()
				.filter(|(t, _)| self.fixed.iter().any(|(f, _)| f == t))
				.cloned()
				.collect();
			if support_scalar(&fixed_location, &fixed_support) == 0.0 {
				continue;
			}
			let mut ranges: Vec<(String, Vec<(f64, f64)>)> = Vec::new();
			let mut complete = true;
			for (tag, triple) in &support {
				if !self.free.contains(tag) {
					continue;
				}
				let mapping = self.forward.segment(tag).to_vec();
				let (lower, upper) = self.domain(tag);
				let r = support_ranges(*triple, &mapping, lower, upper);
				let empty = r.is_empty();
				match ranges.iter_mut().find(|(k, _)| k == tag) {
					Some(entry) => entry.1 = r,
					None => ranges.push((tag.clone(), r)),
				}
				if empty {
					complete = false;
					break;
				}
				for edge in [triple.0, triple.1, triple.2] {
					let roots = preimages(edge, &mapping, lower, upper);
					self.add_knots(tag, roots);
				}
			}
			if !complete {
				continue;
			}
			let deltas: Vec<(String, f64)> = region_deltas
				.iter()
				.filter(|(_, d)| *d != 0)
				.map(|(t, d)| (t.clone(), *d as f64 / 16384.0))
				.collect();
			if !deltas.is_empty() {
				self.regions.push(Region {
					index,
					support,
					deltas,
					ranges,
				});
			}
		}
		Ok(())
	}

	/// `continuous(location)`: the unrounded, unclipped output in normalized
	/// coordinates, at a location in user units.
	pub(crate) fn continuous(&self, location: &[(String, f64)]) -> Result<DictLocation> {
		let z = self
			.forward
			.axes
			.iter()
			.map(|a| {
				let v =
					normalize_value(get(location, &a.tag).unwrap_or(a.triple.1), a.triple, false)?;
				Ok((
					a.tag.clone(),
					piecewise_linear_map(v, self.forward.segment(&a.tag)),
				))
			})
			.collect::<Result<DictLocation>>()?;
		Ok(self
			.rows
			.iter()
			.map(|(tag, terms)| {
				let sum =
					sum_floats(terms.iter().map(|(delta, support)| {
						*delta as f64 * support_scalar(&z, support) / 16384.0
					}));
				(tag.clone(), get(&z, tag).unwrap_or(0.0) + sum)
			})
			.collect())
	}

	/// `bounds()`: conservative marginal bounds; these do not describe joint
	/// reachability.
	pub(crate) fn bounds(&self) -> Vec<(String, (Number, Number))> {
		let mut result = Vec::new();
		for (tag, (lo, hi)) in &self.zranges {
			let (mut lo, mut hi) = (*lo, *hi);
			if self.forward.version == 2 {
				let lo_i = ot_round(lo.value() * 16384.0);
				let hi_i = ot_round(hi.value() * 16384.0);
				let (mut delta_lo, mut delta_hi) = (0.0f64, 0.0f64);
				for (delta, support) in lookup(&self.rows, tag).map_or(&[][..], |r| r.as_slice()) {
					if support.iter().any(|(t, triple)| {
						self.fixed.iter().any(|(f, _)| f == t)
							&& tent(self.zrange(t).0.value(), *triple) == 0.0
					}) {
						continue;
					}
					// Each scalar is in [0, 1]. Constant regions are exactly 1.
					let delta = *delta as f64;
					let (a, b) = if support.is_empty() {
						(delta, delta)
					} else {
						(delta.min(0.0), delta.max(0.0))
					};
					delta_lo = next_after(delta_lo + a, f64::NEG_INFINITY);
					delta_hi = next_after(delta_hi + b, f64::INFINITY);
				}
				let mut l = Number::Float((lo_i + ot_round(delta_lo)) as f64 / 16384.0);
				let mut h = Number::Float((hi_i + ot_round(delta_hi)) as f64 / 16384.0);
				if self.forward.has_instancer() {
					// `min(1, max(-1, v))` returns the integer on ties.
					let clamp = |v: Number| {
						let x = v.value();
						let x = if -1.0 >= x { Number::Int(-1) } else { v };
						if 1.0 < x.value() || 1.0 == x.value() {
							Number::Int(1)
						} else {
							x
						}
					};
					l = clamp(l);
					h = clamp(h);
				}
				lo = l;
				hi = h;
			}
			result.push((tag.clone(), (lo, hi)));
		}
		result
	}

	fn user(&self, tag: &str, value: f64) -> f64 {
		denormalize(value, self.forward.triple(tag).unwrap_or_default())
	}
}

/// `analyze(font)`: the JSON-compatible structural features of a font's
/// `avar`, in the public input space.
///
/// Hidden and collapsed input axes stay at default. Hidden outputs are
/// retained. A boundary fixes one input coordinate, with the other coordinates
/// restricted to the listed unions of closed intervals. Interaction regions
/// identify products of at least two varying input factors.
pub fn analyze(font: &mut Font) -> Result<JsonValue> {
	let space = AxisSpace::new(font)?;
	let mut boundaries = Vec::new();
	for tag in &space.free {
		let mapping = space.forward.segment(tag);
		let (lo, hi) = space.domain(tag);
		let keys = inner_points(mapping, lo, hi);
		for w in keys.windows(3) {
			let (a, k, b) = (w[0], w[1], w[2]);
			let va = piecewise_linear_map(a, mapping);
			let vk = piecewise_linear_map(k, mapping);
			let vb = piecewise_linear_map(b, mapping);
			if (vk - va) / (k - a) != (vb - vk) / (b - k) {
				boundaries.push(object(vec![
					("kind", JsonValue::str("segment")),
					("axis", JsonValue::str(tag)),
					("value", float(space.user(tag, k))),
				]));
			}
		}
	}
	let mut regions = Vec::new();
	for region in &space.regions {
		let ranges: Vec<(String, JsonValue)> = region
			.ranges
			.iter()
			.map(|(tag, intervals)| {
				(
					tag.clone(),
					JsonValue::Array(
						intervals
							.iter()
							.map(|(a, b)| {
								JsonValue::Array(vec![
									float(space.user(tag, *a)),
									float(space.user(tag, *b)),
								])
							})
							.collect(),
					),
				)
			})
			.collect();
		let varying: Vec<&String> = region
			.ranges
			.iter()
			.map(|e| &e.0)
			.filter(|tag| {
				let (lo, hi) = space.zrange(tag);
				lo.value() != hi.value()
			})
			.collect();
		regions.push(object(vec![
			("index", JsonValue::int(region.index as i64)),
			("ranges", JsonValue::Object(ranges.clone())),
			("outputs", location_json(&region.deltas)),
			("interaction", JsonValue::Bool(varying.len() > 1)),
		]));
		for tag in varying {
			let mapping = space.forward.segment(tag);
			let Some(&(start, peak, end)) = lookup(&region.support, tag) else {
				continue;
			};
			let mut edges = vec![(start, "start"), (peak, "peak"), (end, "end")];
			edges.sort_by(|a, b| {
				a.0.partial_cmp(&b.0)
					.unwrap_or(std::cmp::Ordering::Equal)
					.then(a.1.cmp(b.1))
			});
			let mut groups: Vec<(f64, Vec<&str>)> = Vec::new();
			for (edge, role) in edges {
				match groups.last_mut() {
					Some(last) if last.0 == edge => last.1.push(role),
					_ => groups.push((edge, vec![role])),
				}
			}
			let (lower, upper) = space.domain(tag);
			for (edge, roles) in groups {
				for value in preimages(edge, mapping, lower, upper) {
					boundaries.push(object(vec![
						("kind", JsonValue::str("region")),
						("region", JsonValue::int(region.index as i64)),
						("axis", JsonValue::str(tag)),
						("value", float(space.user(tag, value))),
						(
							"roles",
							JsonValue::Array(roles.iter().map(|r| JsonValue::str(r)).collect()),
						),
						(
							"ranges",
							JsonValue::Object(
								ranges.iter().filter(|(t, _)| t != tag).cloned().collect(),
							),
						),
						(
							"outputs",
							JsonValue::Array(
								region
									.deltas
									.iter()
									.map(|(t, _)| JsonValue::str(t))
									.collect(),
							),
						),
					]));
				}
			}
		}
	}
	let axes: Vec<(String, JsonValue)> = space
		.free
		.iter()
		.map(|tag| {
			let (minimum, default, maximum) = space.forward.triple(tag).unwrap_or_default();
			let knots = sorted_set(lookup(&space.knots, tag).cloned().unwrap_or_default());
			(
				tag.clone(),
				object(vec![
					("minimum", float(minimum)),
					("default", float(default)),
					("maximum", float(maximum)),
					(
						"knots",
						JsonValue::Array(
							knots.iter().map(|v| float(space.user(tag, *v))).collect(),
						),
					),
				]),
			)
		})
		.collect();
	let default_output = space.forward.map(&[], false, true, false)?;
	let bounds = space
		.bounds()
		.into_iter()
		.map(|(tag, (lo, hi))| (tag, JsonValue::Array(vec![lo.json(), hi.json()])))
		.collect();
	Ok(object(vec![
		("axes", JsonValue::Object(axes)),
		("fixed", location_json(&space.fixed)),
		("defaultOutput", location_json(&default_output)),
		("outputBounds", JsonValue::Object(bounds)),
		("boundaries", JsonValue::Array(boundaries)),
		("regions", JsonValue::Array(regions)),
	]))
}

/// `scipy.optimize.brentq(f, a, b)` with its default tolerances
/// (`xtol=2e-12`, `rtol=4*eps`, `maxiter=100`), ported from SciPy's
/// `brentq.c`.
pub fn brentq(f: &mut dyn FnMut(f64) -> Result<f64>, xa: f64, xb: f64) -> Result<f64> {
	let xtol = 2e-12;
	let rtol = 4.0 * f64::EPSILON;
	let (mut xpre, mut xcur) = (xa, xb);
	let (mut xblk, mut fblk, mut spre, mut scur) = (0.0, 0.0, 0.0, 0.0);
	let mut fpre = f(xpre)?;
	let mut fcur = f(xcur)?;
	if fpre == 0.0 {
		return Ok(xpre);
	}
	if fcur == 0.0 {
		return Ok(xcur);
	}
	if fpre.is_sign_negative() == fcur.is_sign_negative() {
		return Err(Error::value("f(a) and f(b) must have different signs").into());
	}
	for _ in 0..100 {
		if fpre != 0.0 && fcur != 0.0 && fpre.is_sign_negative() != fcur.is_sign_negative() {
			xblk = xpre;
			fblk = fpre;
			spre = xcur - xpre;
			scur = spre;
		}
		if fblk.abs() < fcur.abs() {
			xpre = xcur;
			xcur = xblk;
			xblk = xpre;
			fpre = fcur;
			fcur = fblk;
			fblk = fpre;
		}
		let delta = (xtol + rtol * xcur.abs()) / 2.0;
		let sbis = (xblk - xcur) / 2.0;
		if fcur == 0.0 || sbis.abs() < delta {
			return Ok(xcur);
		}
		if spre.abs() > delta && fcur.abs() < fpre.abs() {
			let stry = if xpre == xblk {
				// Interpolate.
				-fcur * (xcur - xpre) / (fcur - fpre)
			} else {
				// Extrapolate.
				let dpre = (fpre - fcur) / (xpre - xcur);
				let dblk = (fblk - fcur) / (xblk - xcur);
				-fcur * (fblk * dblk - fpre * dpre) / (dblk * dpre * (fblk - fpre))
			};
			if 2.0 * stry.abs() < spre.abs().min(3.0 * sbis.abs() - delta) {
				// Good short step.
				spre = scur;
				scur = stry;
			} else {
				// Bisect.
				spre = sbis;
				scur = sbis;
			}
		} else {
			// Bisect.
			spre = sbis;
			scur = sbis;
		}
		xpre = xcur;
		fpre = fcur;
		if scur.abs() > delta {
			xcur += scur;
		} else {
			xcur += if sbis > 0.0 { delta } else { -delta };
		}
		fcur = f(xcur)?;
	}
	Err(Error::ttlib("RuntimeError: Failed to converge after 100 iterations").into())
}

/// The options of [`contours`].
#[derive(Debug, Clone)]
pub struct ContourOptions {
	/// `location`: other inputs, in user units; hidden inputs must stay at
	/// default.
	pub location: DictLocation,
	/// `samples`: grid points per axis, at least 2.
	pub samples: i64,
}

impl Default for ContourOptions {
	fn default() -> Self {
		ContourOptions {
			location: DictLocation::new(),
			samples: 33,
		}
	}
}

/// `contours(font, axes, output, level, ...)`: extracts an unrounded output
/// level set on a one- or two-axis slice, as JSON.
///
/// Input geometry uses user units; `level` uses normalized output units.
/// One-dimensional roots use Brent's method; two-dimensional curves use
/// ContourPy's line tracing. Knots are inserted in the sampling grid. Slices
/// with jumps are rejected rather than interpolated across.
pub fn contours(
	font: &mut Font,
	axes: &[String],
	output: &str,
	level: f64,
	options: &ContourOptions,
) -> Result<JsonValue> {
	let space = AxisSpace::new(font)?;
	let value_error = |m: String| -> crate::errors::VarLibError { Error::value(m).into() };
	let distinct = axes.iter().enumerate().all(|(i, a)| !axes[..i].contains(a));
	if !matches!(axes.len(), 1 | 2) || !distinct {
		return Err(value_error("Choose one or two distinct input axes".into()));
	}
	if axes.iter().any(|t| !space.free.contains(t)) {
		return Err(value_error(
			"Slice axes must be non-hidden, non-collapsed input axes".into(),
		));
	}
	if !space.forward.tags.iter().any(|t| t == output) {
		return Err(value_error(format!("Unknown output axis: {output}")));
	}
	if !level.is_finite() {
		return Err(value_error("level must be finite".into()));
	}
	let samples = options.samples;
	if samples < 2 {
		return Err(value_error("samples must be an integer >= 2".into()));
	}
	// `dict(location)`.
	let mut location: DictLocation = Vec::new();
	for (tag, value) in &options.location {
		match location.iter_mut().find(|(t, _)| t == tag) {
			Some(entry) => entry.1 = *value,
			None => location.push((tag.clone(), *value)),
		}
	}
	for (tag, value) in &location {
		let Some((lo, default, hi)) = space.forward.triple(tag) else {
			return Err(value_error(format!("Unknown axis: {tag}")));
		};
		if !value.is_finite() || !(lo <= *value && *value <= hi) {
			return Err(value_error(format!(
				"Coordinate for {tag} must be in [{}, {}]",
				fontoxide_misc::py::float_repr(lo),
				fontoxide_misc::py::float_repr(hi)
			)));
		}
		if axes.contains(tag) {
			return Err(value_error(format!("Cannot fix slice axis {tag}")));
		}
		if space.fixed.iter().any(|(t, _)| t == tag) && *value != default {
			return Err(value_error(format!(
				"Hidden or collapsed input {tag} must stay at default"
			)));
		}
	}
	// A contouring grid assumes continuity. The structural report still
	// describes zero-width supports, whose contours need one-sided tracing.
	for region in &space.regions {
		if !region.deltas.iter().any(|(t, _)| t == output) {
			continue;
		}
		let fixed_z = space
			.forward
			.axes
			.iter()
			.filter(|a| !axes.contains(&a.tag))
			.map(|a| {
				let v = normalize_value(
					get(&location, &a.tag).unwrap_or(a.triple.1),
					a.triple,
					false,
				)?;
				Ok((
					a.tag.clone(),
					piecewise_linear_map(v, space.forward.segment(&a.tag)),
				))
			})
			.collect::<Result<DictLocation>>()?;
		let support: Support = region
			.support
			.iter()
			.filter(|(t, _)| !axes.contains(t))
			.cloned()
			.collect();
		if support_scalar(&fixed_z, &support) == 0.0 {
			continue;
		}
		for tag in axes {
			let Some(&(start, peak, end)) = lookup(&region.support, tag) else {
				continue;
			};
			if start == peak || peak == end {
				let mut items = space.forward.segment(tag).to_vec();
				items.sort_by(|a, b| {
					a.0.partial_cmp(&b.0)
						.unwrap_or(std::cmp::Ordering::Equal)
						.then(a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
				});
				let (lo, hi) = space.domain(tag);
				let roots = jump_preimages(peak, start == peak, peak == end, &items, lo, hi);
				if !roots.is_empty() {
					return Err(value_error(
						"Slice contains a jump; inspect analyze() boundaries".into(),
					));
				}
			}
		}
	}

	if (samples as f64).powi(axes.len() as i32) > 65536.0 {
		return Err(value_error(
			"Slice grid exceeds 65536 points; reduce samples".into(),
		));
	}
	let mut grids: Vec<Vec<f64>> = Vec::new();
	for tag in axes {
		let (lo, hi) = space.domain(tag);
		let mut values = lookup(&space.knots, tag).cloned().unwrap_or_default();
		for i in 0..samples {
			let v = lo + (hi - lo) * i as f64 / (samples - 1) as f64;
			if !values.contains(&v) {
				values.push(v);
			}
		}
		let grid = sorted_set(values);
		grids.push(grid.iter().map(|v| space.user(tag, *v)).collect());
	}
	if grids.iter().map(Vec::len).product::<usize>() > 65536 {
		return Err(value_error(
			"Slice grid exceeds 65536 points after adding avar knots".into(),
		));
	}

	let evaluate = |values: &[f64]| -> Result<f64> {
		let mut at = location.clone();
		for (tag, v) in axes.iter().zip(values) {
			match at.iter_mut().find(|(t, _)| t == tag) {
				Some(entry) => entry.1 = *v,
				None => at.push((tag.clone(), *v)),
			}
		}
		Ok(get(&space.continuous(&at)?, output).unwrap_or(0.0) - level)
	};

	let fixed: DictLocation = space
		.forward
		.axes
		.iter()
		.filter(|a| !axes.contains(&a.tag))
		.map(|a| (a.tag.clone(), get(&location, &a.tag).unwrap_or(a.triple.1)))
		.collect();
	let mut points_json = Vec::new();
	let mut lines_json = Vec::new();
	let mut boxes_json = Vec::new();
	let point = |p: &[f64]| JsonValue::Array(p.iter().map(|v| float(*v)).collect());
	if axes.len() == 1 {
		let grid = &grids[0];
		let values = grid
			.iter()
			.map(|x| evaluate(&[*x]))
			.collect::<Result<Vec<f64>>>()?;
		let mut intervals = Vec::new();
		let mut points: Vec<f64> = Vec::new();
		for k in 0..grid.len().saturating_sub(1) {
			let (a, b, va, vb) = (grid[k], grid[k + 1], values[k], values[k + 1]);
			if va == vb && vb == 0.0 {
				intervals.push((a, b));
			} else if va * vb < 0.0 {
				let root = brentq(&mut |x| evaluate(&[x]), a, b)?;
				if !points.contains(&root) {
					points.push(root);
				}
			}
		}
		for (x, value) in grid.iter().zip(&values) {
			if *value == 0.0 && !points.contains(x) {
				points.push(*x);
			}
		}
		let intervals = merge_intervals(intervals);
		for p in sorted_set(points) {
			if !intervals.iter().any(|(a, b)| *a <= p && p <= *b) {
				points_json.push(point(&[p]));
			}
		}
		for (a, b) in intervals {
			lines_json.push(JsonValue::Array(vec![point(&[a]), point(&[b])]));
		}
	} else {
		let (x, y) = (&grids[0], &grids[1]);
		let z = y
			.iter()
			.map(|b| {
				x.iter()
					.map(|a| evaluate(&[*a, *b]))
					.collect::<Result<Vec<f64>>>()
			})
			.collect::<Result<Vec<Vec<f64>>>>()?;
		let lines = contour::lines(x, y, &z, 0.0).unwrap_or_default();
		let (nx, ny) = (x.len(), y.len());
		let flat_cell = |i: usize, j: usize| {
			z[j][i] == 0.0 && z[j][i + 1] == 0.0 && z[j + 1][i] == 0.0 && z[j + 1][i + 1] == 0.0
		};
		for j in 0..ny - 1 {
			for i in 0..nx - 1 {
				if flat_cell(i, j) {
					boxes_json.push(point(&[x[i], y[j], x[i + 1], y[j + 1]]));
				}
			}
		}
		// ContourPy traces separating curves. A level attained only at a vertex
		// or along a grid edge need not separate signs, so retain these
		// lower-dimensional level sets explicitly as well.
		let key = |p: [f64; 2]| [p[0].to_bits(), p[1].to_bits()];
		let mut covered_points: Vec<[u64; 2]> = Vec::new();
		let mut covered_edges: Vec<([f64; 2], [f64; 2])> = Vec::new();
		let ordered = |a: [f64; 2], b: [f64; 2]| {
			if (a[0], a[1]) <= (b[0], b[1]) {
				(a, b)
			} else {
				(b, a)
			}
		};
		for line in &lines {
			for p in line {
				let k = key(*p);
				if !covered_points.iter().any(|c| same_point(*c, k)) {
					covered_points.push(k);
				}
			}
			for w in line.windows(2) {
				covered_edges.push(ordered(w[0], w[1]));
			}
			lines_json.push(JsonValue::Array(line.iter().map(|p| point(p)).collect()));
		}
		let mut flat: Vec<(usize, usize)> = Vec::new();
		for j in 0..ny - 1 {
			for i in 0..nx - 1 {
				if flat_cell(i, j) {
					for a in [i, i + 1] {
						for b in [j, j + 1] {
							if !flat.contains(&(a, b)) {
								flat.push((a, b));
							}
						}
					}
				}
			}
		}
		for (j, b) in y.iter().enumerate() {
			for (i, a) in x.iter().enumerate() {
				if z[j][i] != 0.0 {
					continue;
				}
				for (ni, nj) in [(i + 1, j), (i, j + 1)] {
					if ni >= nx || nj >= ny || z[nj][ni] != 0.0 {
						continue;
					}
					let edge = ordered([*a, *b], [x[ni], y[nj]]);
					if covered_edges.contains(&edge)
						|| (flat.contains(&(i, j)) && flat.contains(&(ni, nj)))
					{
						continue;
					}
					lines_json.push(JsonValue::Array(vec![point(&edge.0), point(&edge.1)]));
					for p in [edge.0, edge.1] {
						let k = key(p);
						if !covered_points.iter().any(|c| same_point(*c, k)) {
							covered_points.push(k);
						}
					}
				}
			}
		}
		for (j, b) in y.iter().enumerate() {
			for (i, a) in x.iter().enumerate() {
				let k = key([*a, *b]);
				if z[j][i] == 0.0
					&& !covered_points.iter().any(|c| same_point(*c, k))
					&& !flat.contains(&(i, j))
				{
					points_json.push(point(&[*a, *b]));
				}
			}
		}
	}
	Ok(object(vec![
		(
			"axes",
			JsonValue::Array(axes.iter().map(|a| JsonValue::str(a)).collect()),
		),
		("output", JsonValue::str(output)),
		("level", float(level)),
		("fixed", location_json(&fixed)),
		("points", JsonValue::Array(points_json)),
		("lines", JsonValue::Array(lines_json)),
		("boxes", JsonValue::Array(boxes_json)),
		("approximate", JsonValue::Bool(axes.len() == 2)),
	]))
}

/// Tuple equality of two points: `0.0 == -0.0`.
fn same_point(a: [u64; 2], b: [u64; 2]) -> bool {
	f64::from_bits(a[0]) == f64::from_bits(b[0]) && f64::from_bits(a[1]) == f64::from_bits(b[1])
}
