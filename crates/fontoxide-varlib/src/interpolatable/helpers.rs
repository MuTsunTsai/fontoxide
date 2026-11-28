//! Port of `fontTools.varLib.interpolatableHelpers`.

use std::collections::{BTreeSet, HashMap, VecDeque};

use fontoxide_misc::complex::Complex;
use fontoxide_misc::fixed_tools::float_to_fixed_to_str;
use fontoxide_misc::py::{self, sum_floats};
use fontoxide_misc::round_tools::nearest_multiple_shortest_repr;
use fontoxide_pens::base_pen::SegmentPen;
use fontoxide_pens::recording_pen::RecordingPen;
use fontoxide_pens::statistics_pen::Statistics;
use fontoxide_pens::{BasePen, Pen, Point, PointPen, SegmentType, Transform};
use fontoxide_ttlib::tables::{Avar, Fvar};
use fontoxide_ttlib::{Font, TableType};

use super::scipy::linear_sum_assignment;
use super::{InterpolatableError, Problem, ProblemType, Problems, Result};
use crate::avar::forward::ForwardMapper;
use crate::avar::reverse::{ReverseMapper, ReverseOptions};
use crate::models::piecewise_linear_map;

/// A location as a Python `dict`: axis names and values, in insertion order.
pub type Location = Vec<(String, f64)>;

/// The vector of a contour made by [`contour_vector_from_stats`]: signed size,
/// mean x and y, twice the standard deviations, and the correlation scaled by
/// the size.
pub type ContourVector = [f64; 6];

/// `sort_problems`: the glyphs sorted by their most severe problem (the
/// smallest severity plus tolerance), keeping the order of ties.
pub fn sort_problems(problems: Problems) -> Problems {
	let mut items: Vec<(f64, (String, Vec<Problem>))> = problems
		.into_iter()
		.map(|(name, list)| {
			let key = list
				.iter()
				.map(|p| p.kind().severity() as f64 + p.tolerance().unwrap_or(0.0))
				.fold(f64::INFINITY, |a, b| if b < a { b } else { a });
			(key, (name, list))
		})
		.collect();
	// LENIENT(L40): `sorted(..., key=lambda _: -min(...), reverse=True)` with NaN
	// tolerances has no meaningful order; a total order is used here.
	items.sort_by(|a, b| a.0.total_cmp(&b.0));
	items.into_iter().map(|(_, item)| item).collect()
}

/// `rot_list(l, k)`: the list rotated by `k` items forward, so that the item
/// at position 0 is at position `k`. Negative `k` is allowed.
pub fn rot_list<T: Clone>(l: &[T], k: isize) -> Vec<T> {
	let n = l.len() as isize;
	if n == 0 {
		return Vec::new();
	}
	// `l[-k:] + l[:-k]`, with Python's clamping of slice bounds.
	let split = if k > 0 { (n - k).max(0) } else { (-k).min(n) } as usize;
	let mut out = l[split..].to_vec();
	out.extend_from_slice(&l[..split]);
	out
}

/// The pens of the contours of a [`PerContourPen`] (`PerContourPen` without
/// the curve splitting of `BasePen`).
#[derive(Debug, Default)]
pub struct PerContour {
	/// One recording per contour or component (`value`).
	pub value: Vec<RecordingPen>,
	/// The recording being drawn into (`_pen`).
	current: Option<usize>,
}

impl PerContour {
	fn pen(&mut self) -> fontoxide_pens::Result<&mut RecordingPen> {
		match self.current.and_then(|i| self.value.get_mut(i)) {
			Some(pen) => Ok(pen),
			None => Err(fontoxide_pens::Error::Usage(
				"AttributeError: 'NoneType' object has no attribute".into(),
			)),
		}
	}

	/// `_newItem`.
	fn new_item(&mut self) -> &mut RecordingPen {
		self.value.push(RecordingPen::new());
		self.current = Some(self.value.len() - 1);
		let last = self.value.len() - 1;
		&mut self.value[last]
	}
}

impl SegmentPen for PerContour {
	fn move_to(&mut self, pt: Point) -> fontoxide_pens::Result<()> {
		self.new_item().move_to(pt)
	}
	fn line_to(&mut self, pt: Point) -> fontoxide_pens::Result<()> {
		self.pen()?.line_to(pt)
	}
	fn q_curve_to_one(
		&mut self,
		_: Option<Point>,
		p1: Point,
		p2: Point,
	) -> fontoxide_pens::Result<()> {
		self.pen()?.q_curve_to(&[p1], Some(p2))
	}
	fn curve_to_one(
		&mut self,
		_: Option<Point>,
		p1: Point,
		p2: Point,
		p3: Point,
	) -> fontoxide_pens::Result<()> {
		self.pen()?.curve_to(&[p1, p2, p3])
	}
	fn close_path(&mut self) -> fontoxide_pens::Result<()> {
		self.pen()?.close_path()?;
		self.current = None;
		Ok(())
	}
	fn end_path(&mut self) -> fontoxide_pens::Result<()> {
		self.pen()?.end_path()?;
		self.current = None;
		Ok(())
	}
}

/// `PerContourPen(RecordingPen)`: records each contour separately, with the
/// curves split into single segments.
pub type PerContourPen<'g> = BasePen<'g, PerContour>;

/// `PerContourOrComponentPen(RecordingPen)`: a [`PerContourPen`] that also
/// records each component separately, without decomposing it.
#[derive(Debug)]
pub struct PerContourOrComponentPen<'g> {
	/// The pen.
	pub pen: PerContourPen<'g>,
}

impl Default for PerContourOrComponentPen<'_> {
	fn default() -> Self {
		PerContourOrComponentPen {
			pen: BasePen::with_inner(PerContour::default(), None),
		}
	}
}

impl PerContourOrComponentPen<'_> {
	/// `value`: the recordings.
	pub fn into_value(self) -> Vec<RecordingPen> {
		self.pen.inner.value
	}
}

impl Pen for PerContourOrComponentPen<'_> {
	fn move_to(&mut self, pt: Point) -> fontoxide_pens::Result<()> {
		self.pen.move_to(pt)
	}
	fn line_to(&mut self, pt: Point) -> fontoxide_pens::Result<()> {
		self.pen.line_to(pt)
	}
	fn curve_to(&mut self, points: &[Point]) -> fontoxide_pens::Result<()> {
		self.pen.curve_to(points)
	}
	fn q_curve_to(
		&mut self,
		off_curves: &[Point],
		on_curve: Option<Point>,
	) -> fontoxide_pens::Result<()> {
		self.pen.q_curve_to(off_curves, on_curve)
	}
	fn close_path(&mut self) -> fontoxide_pens::Result<()> {
		self.pen.close_path()
	}
	fn end_path(&mut self) -> fontoxide_pens::Result<()> {
		self.pen.end_path()
	}
	fn add_component(
		&mut self,
		glyph_name: &str,
		transformation: Transform,
	) -> fontoxide_pens::Result<()> {
		self.pen
			.inner
			.new_item()
			.add_component(glyph_name, transformation)
	}
}

/// `SimpleRecordingPointPen`: records the points and whether they are on the
/// curve.
#[derive(Debug, Default, Clone)]
pub struct SimpleRecordingPointPen {
	/// `value`: the points, and whether each is on the curve.
	pub value: Vec<(Point, bool)>,
}

impl PointPen for SimpleRecordingPointPen {
	fn begin_path(&mut self, _: Option<&str>) -> fontoxide_pens::Result<()> {
		Ok(())
	}
	fn end_path(&mut self) -> fontoxide_pens::Result<()> {
		Ok(())
	}
	fn add_point(
		&mut self,
		pt: Point,
		segment_type: Option<SegmentType>,
		_: bool,
		_: Option<&str>,
		_: Option<&str>,
	) -> fontoxide_pens::Result<()> {
		self.value.push((pt, segment_type.is_some()));
		Ok(())
	}
	fn add_component(
		&mut self,
		_: &str,
		_: Transform,
		_: Option<&str>,
	) -> fontoxide_pens::Result<()> {
		// `AbstractPointPen.addComponent` raises `NotImplementedError`.
		Err(fontoxide_pens::Error::Usage("NotImplementedError".into()))
	}
}

/// `vdiff_hypot2(v0, v1)`: the squared distance of two vectors, summed in
/// order.
pub fn vdiff_hypot2(v0: &[f64], v1: &[f64]) -> f64 {
	let mut s = 0.0;
	for (x0, x1) in v0.iter().zip(v1) {
		let d = x1 - x0;
		s += d * d;
	}
	s
}

/// `vdiff_hypot2_complex(v0, v1)`: the squared distance of two complex
/// vectors.
pub fn vdiff_hypot2_complex(v0: &[Complex], v1: &[Complex]) -> f64 {
	let mut s = 0.0;
	for (x0, x1) in v0.iter().zip(v1) {
		let d = *x1 - *x0;
		s += d.re * d.re + d.im * d.im;
	}
	s
}

/// `matching_cost(G, matching)`: `sum(G[i][j] for i, j in enumerate(matching))`.
pub fn matching_cost(g: &[Vec<f64>], matching: &[usize]) -> f64 {
	sum_floats(matching.iter().enumerate().map(|(i, &j)| g[i][j]))
}

/// `min_cost_perfect_bipartite_matching_scipy(G)`: the matching found by
/// `scipy.optimize.linear_sum_assignment`, and its cost.
pub fn min_cost_perfect_bipartite_matching_scipy(g: &[Vec<f64>]) -> Result<(Vec<usize>, f64)> {
	let cols = linear_sum_assignment(g)?;
	let cost = matching_cost(g, &cols);
	Ok((cols, cost))
}

/// `min_cost_perfect_bipartite_matching(G)`: fontTools picks the SciPy
/// implementation when SciPy is installed, as it is with `fonttools[all]`.
pub fn min_cost_perfect_bipartite_matching(g: &[Vec<f64>]) -> Result<(Vec<usize>, f64)> {
	min_cost_perfect_bipartite_matching_scipy(g)
}

/// `contour_vector_from_stats(stats)`.
pub fn contour_vector_from_stats(stats: &Statistics) -> ContourVector {
	// Don't change the order of items here.
	let size = stats.area.abs().sqrt();
	[
		size.copysign(stats.area),
		stats.mean_x,
		stats.mean_y,
		stats.stddev_x * 2.0,
		stats.stddev_y * 2.0,
		stats.correlation * size,
	]
}

/// `matching_for_vectors(m0, m1)`: the best matching of the contours, its cost,
/// and the cost of the identity matching.
pub fn matching_for_vectors(
	m0: &[ContourVector],
	m1: &[ContourVector],
) -> Result<(Vec<usize>, f64, f64)> {
	let n = m0.len();
	let costs: Vec<Vec<f64>> = m0
		.iter()
		.map(|v0| m1.iter().map(|v1| vdiff_hypot2(v0, v1)).collect())
		.collect();
	let (matching, matching_cost) = min_cost_perfect_bipartite_matching(&costs)?;
	let identity_cost = sum_floats((0..n).map(|i| costs[i].get(i).copied().unwrap_or(f64::NAN)));
	Ok((matching, matching_cost, identity_cost))
}

/// `points_characteristic_bits(points)`: whether each point is on the curve.
/// fontTools packs them in an integer, the first point in the lowest bit.
pub fn points_characteristic_bits(points: &[(Point, bool)]) -> Vec<bool> {
	points.iter().map(|&(_, b)| b).collect()
}

/// `points_complex_vector(points)`: for each point, the point, the vector to
/// the next point, the turn vector and the angle to the next point.
pub fn points_complex_vector(points: &[(Point, bool)]) -> Vec<Complex> {
	let mut vector = Vec::new();
	if points.is_empty() {
		return vector;
	}
	let pts: Vec<Complex> = points
		.iter()
		.map(|&(pt, _)| Complex::from_point(pt))
		.collect();
	let n = pts.len();
	for i in 0..n {
		// The weights are magic numbers.

		// The point itself
		let p0 = pts[i];
		vector.push(p0);

		// The vector to the next point
		let p1 = pts[(i + 1) % n];
		let d0 = p1 - p0;
		vector.push(d0 * 3.0);

		// The turn vector
		let p2 = pts[(i + 2) % n];
		let d1 = p2 - p1;
		vector.push(d1 - d0);

		// The angle to the next point, as a cross product; square root of, to
		// match dimentionality of distance.
		let cross = d0.re * d1.im - d0.im * d1.re;
		let cross = cross.abs().sqrt().copysign(cross);
		vector.push(Complex::real(cross * 4.0));
	}
	vector
}

/// A starting point of a contour that keeps the pattern of on- and off-curve
/// points: the complex vector of the contour from there, the index of the
/// point, and whether the contour is reversed.
#[derive(Debug, Clone, PartialEq)]
pub struct Isomorphism {
	/// The complex vector ([`points_complex_vector`]), rotated.
	pub vector: Vec<Complex>,
	/// The index of the starting point in the original contour.
	pub point: usize,
	/// Whether the contour is reversed.
	pub reverse: bool,
}

/// `add_isomorphisms(points, isomorphisms, reverse)`: adds the rotations, or
/// the mirrored rotations, of the contour that keep its pattern of on- and
/// off-curve points.
pub fn add_isomorphisms(
	points: &[(Point, bool)],
	isomorphisms: &mut Vec<Isomorphism>,
	reverse: bool,
) {
	let reference_bits = points_characteristic_bits(points);
	let n = points.len();
	if n == 0 {
		// fontTools fails with a ZeroDivisionError; contours always have a point.
		return;
	}
	let reversed: Vec<(Point, bool)>;
	let points = if reverse {
		reversed = points.iter().rev().copied().collect();
		&reversed[..]
	} else {
		points
	};
	let bits = points_characteristic_bits(points);
	let vector = points_complex_vector(points);
	let mult = vector.len() / n;
	for i in 0..n {
		// `((bits << (n - i)) & mask) | (bits >> i)`: bit k is bit (k + i) % n.
		let matches = (0..n).all(|k| bits[(k + i) % n] == reference_bits[k]);
		if matches {
			isomorphisms.push(Isomorphism {
				vector: rot_list(&vector, -((i * mult) as isize)),
				point: if reverse { n - 1 - i } else { i },
				reverse,
			});
		}
	}
}

/// `find_parents_and_order(glyphsets, locations, discrete_axes=...)`: the
/// master each master is compared to, and the order in which they are
/// compared, for `count` masters.
///
/// With locations, the masters form a minimum spanning tree of their
/// locations, traversed from the base masters; without, each master is
/// compared to the previous one.
pub fn find_parents_and_order(
	count: usize,
	locations: Option<&[Location]>,
	discrete_axes: &BTreeSet<String>,
) -> Result<(Vec<Option<usize>>, Vec<usize>)> {
	let Some(locations) = locations.filter(|l| !l.is_empty()) else {
		let parents = (0..count)
			.map(|i| if i == 0 { None } else { Some(i - 1) })
			.collect();
		return Ok((parents, (0..count).collect()));
	};
	// Order base master first
	let bases: Vec<usize> = locations
		.iter()
		.enumerate()
		.filter(|(_, l)| {
			l.iter()
				.filter(|(k, _)| !discrete_axes.contains(k))
				.all(|(_, v)| *v == 0.0)
		})
		.map(|(i, _)| i)
		.collect();
	if bases.is_empty() {
		log::warn!("No base master location found");
	} else {
		log::info!("Found {} base masters: {:?}", bases.len(), bases);
	}

	// Form a minimum spanning tree of the locations.
	let n = locations.len();
	let get = |l: &Location, k: &str| {
		l.iter()
			.rev()
			.find(|(name, _)| name == k)
			.map_or(0.0, |(_, v)| *v)
	};
	let axes: BTreeSet<&String> = locations
		.iter()
		.flatten()
		.map(|(k, _)| k)
		.filter(|k| !discrete_axes.contains(*k))
		.collect();
	let axes: Vec<&String> = axes.into_iter().collect();
	let vectors: Vec<Vec<f64>> = locations
		.iter()
		.map(|l| axes.iter().map(|k| get(l, k)).collect())
		.collect();
	let active_axes: Vec<BTreeSet<&String>> = vectors
		.iter()
		.map(|vector| {
			axes.iter()
				.zip(vector)
				.filter(|(_, v)| **v != 0.0)
				.map(|(k, _)| *k)
				.collect()
		})
		.collect();
	let discrete_locations: Vec<Vec<f64>> = locations
		.iter()
		.map(|l| discrete_axes.iter().map(|k| get(l, k)).collect())
		.collect();
	let mut edges: Vec<((usize, f64), usize, usize)> = Vec::new();
	for i in 0..n {
		for j in i + 1..n {
			if discrete_locations[i] != discrete_locations[j] {
				continue;
			}
			// Compare masters within the same axis subspace or one of its
			// lower-dimensional subspaces.
			if !(active_axes[i].is_subset(&active_axes[j])
				|| active_axes[j].is_subset(&active_axes[i]))
			{
				continue;
			}
			// First change fewer coordinates, then minimize distance.
			let changed = vectors[i]
				.iter()
				.zip(&vectors[j])
				.filter(|(v0, v1)| v0 != v1)
				.count();
			let distance = vdiff_hypot2(&vectors[i], &vectors[j]);
			edges.push(((changed, distance), i, j));
		}
	}

	let mut graph: HashMap<usize, BTreeSet<usize>> = HashMap::new();
	for (_, i, j) in fontoxide_misc::tree_tools::minimum_spanning_tree(edges) {
		graph.entry(i).or_default().insert(j);
		graph.entry(j).or_default().insert(i);
	}

	// Traverse graph from the bases and assign parents.
	let mut parents = vec![None; n];
	let mut order = Vec::new();
	let mut visited = vec![false; n];
	for &i in &bases {
		visited[i] = true;
	}
	let mut queue: VecDeque<usize> = bases.iter().copied().collect();
	while let Some(i) = queue.pop_front() {
		order.push(i);
		if let Some(neighbors) = graph.get(&i) {
			for &j in neighbors {
				if !visited[j] {
					visited[j] = true;
					parents[j] = Some(i);
					queue.push_back(j);
				}
			}
		}
	}
	if order.len() != parents.len() {
		return Err(InterpolatableError::Assertion(
			"Not all masters are reachable; report an issue".into(),
		));
	}

	log::info!("Parents: {parents:?}");
	log::info!("Order: {order:?}");
	Ok((parents, order))
}

impl ProblemType {
	/// `InterpolatableProblem.severity`.
	pub fn severity(self) -> u32 {
		match self {
			ProblemType::Missing => 1,
			ProblemType::OpenPath => 2,
			ProblemType::PathCount => 3,
			ProblemType::NodeCount => 4,
			ProblemType::NodeIncompatibility => 5,
			ProblemType::ContourOrder => 6,
			ProblemType::WrongStartPoint => 7,
			ProblemType::Kink => 8,
			ProblemType::Underweight => 9,
			ProblemType::Overweight => 10,
			ProblemType::Nothing => 11,
		}
	}
}

/// `LocationLabeler`: describes tested locations without changing their
/// coordinate space.
///
/// For a font with an `avar` version 2 variation store, the input (`fvar`)
/// coordinates that reach a location are found with
/// [`ReverseMapper`](crate::avar::reverse::ReverseMapper), built the first
/// time a label needs them; the font is passed to [`label`](Self::label) for
/// that.
#[derive(Debug, Clone, Default)]
pub struct LocationLabeler {
	/// `axis_mapping`: for each axis, the mapping of normalized to input or
	/// design coordinates (a `dict`).
	pub axis_mapping: Vec<(String, Vec<(f64, f64)>)>,
	/// Whether the locations are those of a font (`font is not None`): the
	/// mapped coordinates are input coordinates, not design ones.
	pub font: bool,
	/// `discrete_axes`.
	pub discrete_axes: BTreeSet<String>,
	/// `avar2`: the font has an `avar` version 2 variation store.
	pub avar2: bool,
	/// `reverse_unavailable`.
	pub reverse_unavailable: bool,
	/// The `fvar` axes of the font: tags, and minimum, default and maximum
	/// values.
	axes: Vec<(String, (f64, f64, f64))>,
	cache: HashMap<Vec<(String, u64)>, Vec<String>>,
	reverse_mapper: Option<Box<ReverseMapper>>,
	forward_mapper: Option<Box<ForwardMapper>>,
}

impl LocationLabeler {
	/// `LocationLabeler(axis_mapping, discrete_axes=...)`: design locations.
	pub fn new(
		axis_mapping: Vec<(String, Vec<(f64, f64)>)>,
		discrete_axes: BTreeSet<String>,
	) -> Self {
		LocationLabeler {
			axis_mapping,
			discrete_axes,
			..LocationLabeler::default()
		}
	}

	/// `LocationLabeler(axis_mapping, font=font)`: the locations of a font.
	pub fn for_font(
		axis_mapping: Vec<(String, Vec<(f64, f64)>)>,
		font: &mut Font,
		discrete_axes: BTreeSet<String>,
	) -> Result<Self> {
		let mut avar2 = false;
		if font.contains(Avar::TAG) {
			let avar = font.require::<Avar>()?;
			avar2 = avar.major_version >= 2 && avar.table.var_store.is_some();
		}
		let mut axes = Vec::new();
		if font.contains(Fvar::TAG) {
			for a in &font.require::<Fvar>()?.axes {
				axes.push((a.tag_text(), (a.min_value, a.default_value, a.max_value)));
			}
		}
		Ok(LocationLabeler {
			axis_mapping,
			font: true,
			discrete_axes,
			avar2,
			axes,
			..LocationLabeler::default()
		})
	}

	/// `_coordinates(location)`.
	fn coordinates(location: &[(String, String)]) -> String {
		let parts: Vec<String> = location.iter().map(|(t, v)| format!("{t}={v}")).collect();
		if parts.is_empty() {
			"default".into()
		} else {
			parts.join(" ")
		}
	}

	/// `labeler(location, include_input=...)`: the labels of a location.
	/// `font` is the font of [`for_font`](Self::for_font), needed for the
	/// input coordinates of an `avar` version 2 font; without it, these are
	/// left out.
	pub fn label(
		&mut self,
		font: Option<&mut Font>,
		location: &Location,
		include_input: bool,
	) -> Result<Vec<String>> {
		// Include every nonzero coordinate, including hidden axes. These are
		// the actual tested masters, regardless of whether public inputs can
		// reach them. Discrete zero values are meaningful, not defaults.
		let mut items: Vec<(String, f64)> = Vec::new();
		for (tag, value) in location {
			// A `dict`: the last value of a key wins.
			items.retain(|(t, _)| t != tag);
			items.push((tag.clone(), *value));
		}
		let mut key: Vec<(String, f64)> = items
			.into_iter()
			.filter(|(tag, value)| *value != 0.0 || self.discrete_axes.contains(tag))
			.collect();
		key.sort_by(|a, b| {
			a.0.cmp(&b.0)
				.then(a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
		});
		// `0.0 == -0.0` in a Python tuple key.
		let cache_key: Vec<(String, u64)> = key
			.iter()
			.map(|(t, v)| (t.clone(), if *v == 0.0 { 0 } else { v.to_bits() }))
			.collect();
		if include_input && let Some(labels) = self.cache.get(&cache_key) {
			return Ok(labels.clone());
		}
		// Midpoints of F2Dot14 peaks can contain a half-unit; retain that
		// extra bit instead of rounding the nominal location to another point.
		let coordinates: Vec<(String, String)> = key
			.iter()
			.map(|(t, v)| (t.clone(), float_to_fixed_to_str(*v, 15)))
			.collect();
		let normalized = if coordinates.is_empty() {
			"all zero".to_owned()
		} else {
			Self::coordinates(&coordinates)
		};
		let mut labels = vec![format!("normalized: {normalized}")];
		if !include_input {
			return Ok(labels);
		}
		if !self.avar2 {
			let mapped: Vec<(String, String)> = key
				.iter()
				.map(|(t, v)| {
					let mapping = self
						.axis_mapping
						.iter()
						.find(|(tag, _)| tag == t)
						.map_or(&[][..], |(_, m)| m.as_slice());
					(
						t.clone(),
						float_to_fixed_to_str(piecewise_linear_map(*v, mapping), 14),
					)
				})
				.collect();
			let space = if self.font { "input" } else { "design" };
			labels.push(format!("{space}: {}", Self::coordinates(&mapped)));
		} else if !self.reverse_unavailable {
			match font {
				Some(font) => self.add_input_label(&mut labels, font, &key)?,
				// Without the font, as without SciPy in fontTools.
				None => self.reverse_unavailable = true,
			}
		}
		self.cache.insert(cache_key, labels.clone());
		Ok(labels)
	}

	/// `_add_input_label(labels, location)`.
	fn add_input_label(
		&mut self,
		labels: &mut Vec<String>,
		font: &mut Font,
		location: &[(String, f64)],
	) -> Result<()> {
		let varlib = |e: crate::errors::VarLibError| InterpolatableError::Value(e.to_string());
		if self.reverse_mapper.is_none() {
			// Build only when a report needs an input label. The formatted label
			// cache already memoizes both matches and failed inversions.
			self.reverse_mapper = Some(Box::new(
				ReverseMapper::new(font, &[], None, 0).map_err(varlib)?,
			));
			self.forward_mapper = Some(Box::new(ForwardMapper::new(font).map_err(varlib)?));
		}
		let (Some(reverse_mapper), Some(forward_mapper)) =
			(&mut self.reverse_mapper, &self.forward_mapper)
		else {
			return Ok(());
		};

		// A gvar peak is a complete post-avar location: omitted hidden outputs
		// must target zero too. reverse() otherwise leaves those unconstrained.
		let get = |tag: &str| {
			location
				.iter()
				.find(|(t, _)| t == tag)
				.map_or(0.0, |(_, v)| *v)
		};
		let target: Vec<(String, f64)> = self
			.axes
			.iter()
			.map(|(tag, _)| (tag.clone(), get(tag)))
			.collect();
		let options = ReverseOptions {
			input_normalized: true,
			drop_zeroes: true,
			..ReverseOptions::default()
		};
		let (inputs, error) = reverse_mapper.reverse(&target, &options).map_err(varlib)?;
		let tolerance = 1.0 / 16384.0;
		if error > tolerance {
			return Ok(()); // Retain the actual internal coordinates, not an approximation.
		}
		let input = |tag: &str| inputs.iter().find(|(t, _)| t == tag).map(|(_, v)| *v);
		let mut formatted: Vec<(String, String)> = Vec::new();
		for (tag, (min, default, max)) in &self.axes {
			let Some(value) = input(tag) else {
				continue;
			};
			let extent = if value >= *default {
				max - default
			} else {
				default - min
			};
			let text = if extent != 0.0 {
				nearest_multiple_shortest_repr(value, extent / 16384.0)
			} else {
				py::float_repr(value)
			};
			formatted.retain(|(t, _)| t != tag);
			formatted.push((tag.clone(), text));
		}
		// Pretty decimals can move an input across a steep avar segment.
		// Verify the displayed inputs, falling back to full precision when
		// shortening them would turn a good inverse into a misleading label.
		let shown: Vec<(String, f64)> = formatted
			.iter()
			.map(|(tag, value)| {
				py::parse_float(value)
					.map(|v| (tag.clone(), v))
					.ok_or_else(|| {
						InterpolatableError::Value(format!(
							"could not convert string to float: {value}"
						))
					})
			})
			.collect::<Result<_>>()?;
		let actual = forward_mapper
			.map(&shown, false, true, false)
			.map_err(varlib)?;
		let mut sum = 0.0;
		for (tag, value) in &target {
			let a = actual
				.iter()
				.find(|(t, _)| t == tag)
				.map(|(_, v)| *v)
				.ok_or_else(|| InterpolatableError::Type(format!("KeyError: '{tag}'")))?;
			let d = a - value;
			sum += d * d;
		}
		let display_error = sum.sqrt();
		if display_error > tolerance {
			formatted = inputs
				.iter()
				.map(|(tag, value)| (tag.clone(), py::float_repr(*value)))
				.collect();
		}
		labels.push(format!("input: {}", Self::coordinates(&formatted)));
		Ok(())
	}
}
