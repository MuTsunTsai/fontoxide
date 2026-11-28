//! Port of the `fontTools.varLib.avar` package: building `avar` from a
//! designspace (`build`), mapping coordinates through it (`map`,
//! [`forward`]), and writing it back as a designspace snippet (`unbuild`);
//! inverting the mapping ([`reverse`], [`roundtrip`]); inspecting its structure
//! ([`analyze`], [`reachability`]); and planning the standard axis mappings of
//! a variable font ([`plan`]).
//!
//! `varLib.avar.plot` draws with matplotlib and is not ported; [`analyze`]
//! provides its data.

pub mod analyze;
pub mod cli;
pub mod contour;
pub mod forward;
pub mod least_squares;
pub mod mapping;
pub mod plan;
pub mod random;
pub mod reachability;
pub mod reverse;
pub mod roundtrip;

use std::fmt::Write as _;

use fontoxide_designspacelib::DesignSpaceDocument;
use fontoxide_misc::py::float_repr;
use fontoxide_misc::xml_writer::escape_attr;
use fontoxide_ttlib::tables::{Avar, Fvar, Name};
use fontoxide_ttlib::var::{Location, VarStoreInstancer};
use fontoxide_ttlib::{Font, Tag};

pub use self::forward::{ForwardMapper, denormalize};
use crate::build::{add_avar, add_fvar, load_designspace};
use crate::errors::Result;
use crate::models::{DictLocation, VariationModel};

/// `fontTools.varLib.avar.build.build`: adds an `avar` table to a font from the
/// axes and mappings of a designspace, and an `fvar` table if it has none.
pub fn build(font: &mut Font, designspace: &mut DesignSpaceDocument) -> Result<()> {
	let ds = load_designspace(designspace, true, false)?;
	if !font.contains(Tag::new(b"fvar")) {
		if !font.contains(Tag::new(b"name")) {
			font.insert(Box::new(Name::default()));
		}
		add_fvar(font, &ds.axes, &ds.instances)?;
	}
	let axis_tags = fvar_tags(font)?;
	if font.contains(Tag::new(b"avar")) {
		log::warn!("avar table already present, overwriting.");
		font.remove(Tag::new(b"avar"));
	}
	add_avar(font, &ds.axes, &ds.axis_mappings, &axis_tags)?;
	Ok(())
}

fn fvar_tags(font: &mut Font) -> Result<Vec<String>> {
	Ok(font
		.require::<Fvar>()?
		.axes
		.iter()
		.map(|a| Tag::new(&a.axis_tag).to_string())
		.collect())
}

/// The minimum, default and maximum of the `fvar` axes, by tag.
#[allow(clippy::type_complexity)]
fn fvar_triples(font: &mut Font) -> Result<Vec<(String, (f64, f64, f64))>> {
	Ok(font
		.require::<Fvar>()?
		.axes
		.iter()
		.map(|a| {
			(
				Tag::new(&a.axis_tag).to_string(),
				(a.min_value, a.default_value, a.max_value),
			)
		})
		.collect())
}

/// The options of [`map_with`]: `fontTools.varLib.avar.map.map`'s keyword
/// arguments.
#[derive(Debug, Clone, Copy, Default)]
pub struct MapOptions<'a> {
	/// `inputNormalized`.
	pub input_normalized: bool,
	/// `outputNormalized`.
	pub output_normalized: bool,
	/// `dropZeroes`: omit the normalized-zero output axes.
	pub drop_zeroes: bool,
	/// `reverse`: approximately invert the mapping ([`reverse::reverse`]).
	pub reverse: bool,
	/// `pinned`, for reverse mapping only.
	pub pinned: Option<&'a [(String, Option<f64>)]>,
	/// `vary`, for reverse mapping only.
	pub vary: Option<&'a [String]>,
}

/// The result of [`map_with`].
#[derive(Debug, Clone, PartialEq)]
pub enum Mapped {
	/// The mapped location.
	Forward(DictLocation),
	/// The `(location, error)` of a reverse mapping.
	Reverse(DictLocation, f64),
}

/// `fontTools.varLib.avar.map.map` with all its options: maps coordinates
/// through `avar`, or approximately inverts it. `None` if the font has no
/// `fvar`.
pub fn map_with(
	font: &mut Font,
	location: &[(String, f64)],
	options: &MapOptions<'_>,
) -> Result<Option<Mapped>> {
	if options.reverse {
		let reverse_options = reverse::ReverseOptions {
			input_normalized: options.input_normalized,
			output_normalized: options.output_normalized,
			drop_zeroes: options.drop_zeroes,
			..Default::default()
		};
		return Ok(reverse::reverse(
			font,
			location,
			options.pinned.unwrap_or_default(),
			options.vary,
			&reverse_options,
		)?
		.map(|(l, e)| Mapped::Reverse(l, e)));
	}
	if options.pinned.is_some() {
		return Err(fontoxide_ttlib::Error::value("Axis pins require reverse mapping").into());
	}
	if options.vary.is_some() {
		return Err(
			fontoxide_ttlib::Error::value("Axis vary lists require reverse mapping").into(),
		);
	}
	Ok(map(
		font,
		location,
		options.input_normalized,
		options.output_normalized,
		options.drop_zeroes,
	)?
	.map(Mapped::Forward))
}

/// `fontTools.varLib.avar.map.map`: maps a location (user coordinates unless
/// `input_normalized`) through `avar`. Omitted axes use their `fvar` defaults
/// in user coordinates, or zero when `input_normalized`; `drop_zeroes` omits
/// the normalized-zero output axes, independently of the units and the `avar`
/// version. `None` if the font has no `fvar`.
///
/// For repeated evaluations, use [`ForwardMapper`] to reuse prepared state.
pub fn map(
	font: &mut Font,
	location: &[(String, f64)],
	input_normalized: bool,
	output_normalized: bool,
	drop_zeroes: bool,
) -> Result<Option<DictLocation>> {
	if !font.contains(Tag::new(b"fvar")) {
		return Ok(None);
	}
	ForwardMapper::new(font)?
		.map(location, input_normalized, output_normalized, drop_zeroes)
		.map(Some)
}

/// `_pruneLocations`: the input locations that the poles need.
pub fn prune_locations(
	locations: &[DictLocation],
	poles: &[DictLocation],
	axis_tags: &[String],
) -> Result<Vec<DictLocation>> {
	let model = VariationModel::new(locations, Some(axis_tags), false, None)?;
	let same = |a: &DictLocation, b: &DictLocation| {
		a.len() == b.len()
			&& a.iter()
				.all(|(k, v)| b.iter().any(|(k2, v2)| k == k2 && v == v2))
	};
	let mut pins: Vec<DictLocation> = Vec::new();
	for p in poles {
		if !pins.iter().any(|x| x == p) {
			pins.push(p.clone());
		}
	}
	for location in poles {
		let i = locations
			.iter()
			.position(|l| same(l, location))
			.ok_or_else(|| fontoxide_ttlib::Error::value("location is not in list"))?;
		let i = model.mapping[i];
		let support = &model.supports[i];
		let support_axes: std::collections::BTreeSet<&String> =
			support.iter().map(|e| &e.0).collect();
		for (axis_tag, (min_v, _, max_v)) in support {
			for v in [*min_v, *max_v] {
				if v == -1.0 || v == 0.0 || v == 1.0 {
					continue;
				}
				let found = pins.iter().any(|pin| {
					let pin_axes: std::collections::BTreeSet<&String> =
						pin.iter().map(|e| &e.0).collect();
					pin_axes == support_axes
						&& pin
							.iter()
							.find(|(k, _)| k == axis_tag)
							.is_some_and(|e| e.1 == v)
				});
				if found {
					continue;
				}
				// No pin found. Go through the previous masters and find a suitable
				// pin.
				let mut added = false;
				for candidate_idx in (0..i).rev() {
					let candidate = &model.supports[candidate_idx];
					let candidate_axes: std::collections::BTreeSet<&String> =
						candidate.iter().map(|e| &e.0).collect();
					if candidate_axes != support_axes {
						continue;
					}
					let pin: DictLocation = candidate
						.iter()
						.map(|(k, (_, d, _))| (k.clone(), *d))
						.collect();
					if pin
						.iter()
						.find(|(k, _)| k == axis_tag)
						.is_some_and(|e| e.1 == v)
					{
						if !pins.contains(&pin) {
							pins.push(pin);
						}
						added = true;
						break;
					}
				}
				if !added {
					return Err(fontoxide_ttlib::Error::Assertion("No pin found".into()).into());
				}
			}
		}
	}
	Ok(pins)
}

/// A segment map and the axis mappings: maps from input to output locations.
pub type AvarMappings = (
	Vec<(String, Vec<(f64, f64)>)>,
	Vec<(DictLocation, DictLocation)>,
);

/// `mappings_from_avar`: the non-trivial segment maps of `avar` by axis tag, and
/// for version 2, the mappings from input to output locations; denormalized to
/// user coordinates if `denormalize`.
pub fn mappings_from_avar(font: &mut Font, denormalize_values: bool) -> Result<AvarMappings> {
	let axes = fvar_triples(font)?;
	let axis_tags: Vec<String> = axes.iter().map(|a| a.0.clone()).collect();
	if !font.contains(Tag::new(b"avar")) {
		return Ok((Vec::new(), Vec::new()));
	}
	let avar = font.require::<Avar>()?.clone();
	let identity = [(-1.0, -1.0), (0.0, 0.0), (1.0, 1.0)];
	let mut axis_maps: Vec<(String, Vec<(f64, f64)>)> = avar
		.segments
		.iter()
		.filter(|(_, seg)| {
			let mut s = (*seg).clone();
			s.sort_by(|a, b| a.0.total_cmp(&b.0));
			!seg.is_empty() && s != identity
		})
		.map(|(t, seg)| (t.to_string(), seg.clone()))
		.collect();
	let mut mappings: Vec<(DictLocation, DictLocation)> = Vec::new();

	if avar.major_version == 2 {
		let store = avar.table.var_store.as_deref().ok_or_else(|| {
			fontoxide_ttlib::Error::ttlib(
				"AttributeError: 'NoneType' object has no attribute 'VarRegionList'",
			)
		})?;
		let regions = &store
			.var_region_list
			.as_deref()
			.ok_or_else(|| fontoxide_ttlib::Error::ttlib("AttributeError: VarRegionList"))?
			.region;

		// Find all the input locations: the "poles" (locations of the peaks) and
		// the "corners" of the regions.
		type Loc = Vec<(String, f64)>;
		let mut poles: Vec<Loc> = vec![Vec::new()];
		let mut input_locations: Vec<Loc> = vec![Vec::new()];
		let add = |list: &mut Vec<Loc>, l: Loc| {
			if !list.contains(&l) {
				list.push(l);
			}
		};
		for var_data in store.var_data.iter().flatten() {
			for &region_index in &var_data.var_region_index {
				let region = regions.get(usize::from(region_index)).ok_or_else(|| {
					fontoxide_ttlib::Error::ttlib("IndexError: list index out of range")
				})?;
				let mut peak = Loc::new();
				let mut corners: Vec<Vec<(String, f64)>> = Vec::new();
				for (axis_index, axis) in region.var_region_axis.iter().enumerate() {
					if axis.peak_coord == 0.0 {
						continue;
					}
					let tag = axis_tags.get(axis_index).cloned().unwrap_or_default();
					peak.push((tag.clone(), axis.peak_coord));
					let mut corner = Vec::new();
					if axis.start_coord != 0.0 {
						corner.push((tag.clone(), axis.start_coord));
					}
					if axis.end_coord != 0.0 {
						corner.push((tag.clone(), axis.end_coord));
					}
					corners.push(corner);
				}
				add(&mut poles, peak.clone());
				add(&mut input_locations, peak);
				// `product(*corners)`.
				let mut product: Vec<Loc> = vec![Vec::new()];
				for c in &corners {
					let mut next = Vec::new();
					for p in &product {
						for item in c {
							let mut q = p.clone();
							q.push(item.clone());
							next.push(q);
						}
					}
					product = next;
				}
				for p in product {
					add(&mut input_locations, p);
				}
			}
		}
		// Sort them by number of axes, then by axis order.
		let index = |t: &str| axis_tags.iter().position(|a| a == t).unwrap_or(usize::MAX);
		input_locations.sort_by(|a, b| {
			a.len().cmp(&b.len()).then_with(|| {
				let ka: Vec<usize> = a.iter().map(|e| index(&e.0)).collect();
				let kb: Vec<usize> = b.iter().map(|e| index(&e.0)).collect();
				ka.cmp(&kb)
			})
		});
		let input_locations = prune_locations(&input_locations, &poles, &axis_tags)?;

		// Find the output locations, at input locations.
		let map = avar.table.var_idx_map.as_deref();
		let mut instancer = VarStoreInstancer::new(Some(store), &axis_tags, Location::new());
		for location in input_locations {
			instancer.set_location(location.iter().cloned().collect());
			let mut output = DictLocation::new();
			for (axis_index, tag) in axis_tags.iter().enumerate() {
				let var_idx = match map {
					Some(map) => map
						.mapping
						.get(axis_index)
						.or(map.mapping.last())
						.copied()
						.ok_or_else(|| {
							fontoxide_ttlib::Error::ttlib("IndexError: list index out of range")
						})?,
					None => axis_index as u64,
				};
				let delta = instancer.get(var_idx)?;
				if delta != 0.0 {
					let v = location.iter().find(|(k, _)| k == tag).map_or(0.0, |e| e.1);
					output.push((tag.clone(), v + delta / f64::from(1 << 14)));
				}
			}
			mappings.push((location, output));
		}
		// Remove base master we added, if it maps to the default location.
		if mappings.first().is_some_and(|m| m.1.is_empty()) {
			mappings.remove(0);
		}
	}

	if denormalize_values {
		let triple = |tag: &str| -> Result<(f64, f64, f64)> {
			axes.iter()
				.find(|(t, _)| t == tag)
				.map(|e| e.1)
				.ok_or_else(|| {
					fontoxide_ttlib::Error::value(format!("Unknown axis tag {tag}")).into()
				})
		};
		for (tag, seg) in &mut axis_maps {
			let tr = triple(tag)?;
			*seg = seg
				.iter()
				.map(|(k, v)| (denormalize(*k, tr), denormalize(*v, tr)))
				.collect();
		}
		for (input, output) in &mut mappings {
			for (t, v) in input.iter_mut().chain(output.iter_mut()) {
				*v = denormalize(*v, triple(t)?);
			}
		}
	}
	Ok((axis_maps, mappings))
}

/// `int(v) if v == int(v) else v`, as printed.
fn number(v: f64) -> String {
	if v.fract() == 0.0 && v.abs() < 1e18 {
		(v as i64).to_string()
	} else {
		float_repr(v)
	}
}

/// `unbuild`: the `avar` table as a designspace snippet.
pub fn unbuild(font: &mut Font) -> Result<String> {
	let fvar = font.require::<Fvar>()?.clone();
	let (segments, mappings) = mappings_from_avar(font, true)?;
	// Axis names come from the font's (untrusted) 'name' table, so escape them;
	// likewise the axis tags.
	let mut axis_names: Vec<(String, String)> = Vec::new();
	let name = font.get::<Name>()?.cloned();
	for axis in &fvar.axes {
		let tag = Tag::new(&axis.axis_tag).to_string();
		let n = match &name {
			Some(name) => name
				.get_debug_name(axis.axis_name_id)
				.unwrap_or_else(|| tag.clone()),
			None => tag.clone(),
		};
		axis_names.push((tag, escape_attr(&n).into_owned()));
	}
	let axis_name = |t: &str| {
		axis_names
			.iter()
			.find(|(k, _)| k == t)
			.map_or("", |e| e.1.as_str())
	};

	let mut f = String::new();
	let _ = writeln!(f, "<?xml version='1.0' encoding='UTF-8'?>");
	let _ = writeln!(f, "<designspace format=\"5.1\">");
	let _ = writeln!(f, "  <axes>");
	for axis in &fvar.axes {
		let tag = Tag::new(&axis.axis_tag).to_string();
		let axis_map = segments.iter().find(|(t, _)| *t == tag).map(|e| &e.1);
		let closing = if axis_map.is_none() { "/>" } else { ">" };
		let _ = writeln!(
			f,
			"    <axis tag=\"{}\" name=\"{}\" minimum=\"{}\" maximum=\"{}\" default=\"{}\"{closing}",
			escape_attr(&tag),
			axis_name(&tag),
			number(axis.min_value),
			number(axis.max_value),
			number(axis.default_value)
		);
		if let Some(map) = axis_map {
			let mut items = map.clone();
			items.sort_by(|a, b| a.0.total_cmp(&b.0));
			for (k, v) in items {
				let _ = writeln!(
					f,
					"      <map input=\"{}\" output=\"{}\"/>",
					number(k),
					number(v)
				);
			}
			let _ = writeln!(f, "    </axis>");
		}
	}
	if !mappings.is_empty() {
		let _ = writeln!(f, "    <mappings>");
		for (input, output) in &mappings {
			let _ = writeln!(f, "      <mapping>");
			for (label, loc) in [("input", input), ("output", output)] {
				let _ = writeln!(f, "        <{label}>");
				let mut items = loc.clone();
				items.sort_by(|a, b| a.0.cmp(&b.0));
				for (t, v) in items {
					let _ = writeln!(
						f,
						"          <dimension name=\"{}\" xvalue=\"{}\"/>",
						axis_name(&t),
						number(v)
					);
				}
				let _ = writeln!(f, "        </{label}>");
			}
			let _ = writeln!(f, "      </mapping>");
		}
		let _ = writeln!(f, "    </mappings>");
	}
	let _ = writeln!(f, "  </axes>");
	let _ = writeln!(f, "</designspace>");
	Ok(f)
}
