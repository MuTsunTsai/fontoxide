//! `ForwardMapper` of `fontTools.varLib.avar.map`: a font's axis mappings,
//! prepared for repeated forward evaluations.

use fontoxide_misc::fixed_tools::{fixed_to_float, float_to_fixed};
use fontoxide_misc::round_tools::ot_round;
use fontoxide_ttlib::ot::types as ot;
use fontoxide_ttlib::ot::varc::NO_VARIATION_INDEX;
use fontoxide_ttlib::tables::{Avar, Fvar};
use fontoxide_ttlib::var::{Location, VarStoreInstancer};
use fontoxide_ttlib::{Error, Font, Tag};

use crate::errors::Result;
use crate::models::{DictLocation, normalize_value, piecewise_linear_map};

/// `_denormalize`: a normalized value in the units of a min/default/max triple.
pub fn denormalize(v: f64, triple: (f64, f64, f64)) -> f64 {
	if v >= 0.0 {
		triple.1 + v * (triple.2 - triple.1)
	} else {
		triple.1 + v * (triple.1 - triple.0)
	}
}

/// `dict.get(key)` of a location given as pairs: the last value of the key, as a
/// `dict` built from them holds.
pub(crate) fn get(location: &[(String, f64)], key: &str) -> Option<f64> {
	location.iter().rev().find(|(k, _)| k == key).map(|e| e.1)
}

/// `sorted(keys - known)`, joined for an "Unknown axis tag(s)" message.
pub(crate) fn unknown_tags<'a>(
	keys: impl IntoIterator<Item = &'a str>,
	known: &[String],
) -> Option<String> {
	let mut unknown: Vec<&str> = keys
		.into_iter()
		.filter(|k| !known.iter().any(|t| t == k))
		.collect();
	unknown.sort_unstable();
	unknown.dedup();
	(!unknown.is_empty()).then(|| unknown.join(", "))
}

/// One `fvar` axis, as the mappers use it.
#[derive(Debug, Clone, PartialEq)]
pub struct AxisInfo {
	/// `axisTag`.
	pub tag: String,
	/// `(minValue, defaultValue, maxValue)`.
	pub triple: (f64, f64, f64),
	/// `flags`; bit 0 is the hidden flag.
	pub flags: u16,
}

/// `ForwardMapper`: prepares a font's axis mappings for repeated forward
/// evaluations.
///
/// [`map`](Self::map) accepts the same location and unit options as the
/// module-level [`map`](super::map) function. Axis metadata, segment maps,
/// delta-set indices and the variation store are prepared once. Construct a
/// new mapper after changing the font's `fvar` or `avar` tables.
#[derive(Debug, Clone)]
pub struct ForwardMapper {
	/// The `fvar` axes (`axes`, `triples`).
	pub axes: Vec<AxisInfo>,
	/// The axis tags (`tags`).
	pub tags: Vec<String>,
	/// The `avar` major version, 1 without `avar` (`version`).
	pub version: u16,
	/// The segment maps of `avar`, by axis tag (`segments`).
	pub segments: Vec<(String, Vec<(f64, f64)>)>,
	/// The delta-set index of each axis, for version 2 (`_indices`).
	pub indices: Vec<u64>,
	/// The variation store of a version 2 `avar`; `_instancer` is not None when
	/// it is present.
	pub store: Option<ot::VarStore>,
}

impl ForwardMapper {
	/// `ForwardMapper(font)`; a `ValueError` if the font has no `fvar`.
	pub fn new(font: &mut Font) -> Result<Self> {
		if !font.contains(Tag::new(b"fvar")) {
			return Err(Error::value("Font does not contain an 'fvar' table").into());
		}
		let axes: Vec<AxisInfo> = font
			.require::<Fvar>()?
			.axes
			.iter()
			.map(|a| AxisInfo {
				tag: Tag::new(&a.axis_tag).to_string(),
				triple: (a.min_value, a.default_value, a.max_value),
				flags: a.flags,
			})
			.collect();
		let tags = axes.iter().map(|a| a.tag.clone()).collect();
		let avar = if font.contains(Tag::new(b"avar")) {
			Some(font.require::<Avar>()?.clone())
		} else {
			None
		};
		let version = avar.as_ref().map_or(1, |a| a.major_version);
		if !matches!(version, 1 | 2) {
			return Err(Error::ttlib("NotImplementedError: Unknown avar table version").into());
		}
		let segments = avar.as_ref().map_or_else(Vec::new, |a| {
			a.segments
				.iter()
				.map(|(t, m)| (t.to_string(), m.clone()))
				.collect()
		});
		let mut indices = Vec::new();
		let mut store = None;
		if version == 2
			&& let Some(avar) = avar
		{
			let index_map = avar.table.var_idx_map.as_deref();
			indices = (0..axes.len())
				.map(|i| match index_map {
					Some(map) => map.mapping.get(i).copied().unwrap_or(NO_VARIATION_INDEX),
					None => i as u64,
				})
				.collect();
			store = avar.table.var_store.map(|s| *s);
		}
		Ok(ForwardMapper {
			axes,
			tags,
			version,
			segments,
			indices,
			store,
		})
	}

	/// `triples[tag]`.
	pub fn triple(&self, tag: &str) -> Option<(f64, f64, f64)> {
		self.axes.iter().find(|a| a.tag == tag).map(|a| a.triple)
	}

	/// `segments.get(tag, {})`.
	pub fn segment(&self, tag: &str) -> &[(f64, f64)] {
		self.segments
			.iter()
			.find(|(t, _)| t == tag)
			.map_or(&[], |e| e.1.as_slice())
	}

	/// Whether `_instancer` is not None: a version 2 `avar` with a store.
	pub fn has_instancer(&self) -> bool {
		self.version == 2 && self.store.is_some()
	}

	/// `map(location, ...)`: maps a location through `avar`. Omitted axes use
	/// their `fvar` defaults in user coordinates, or zero when
	/// `input_normalized`; `drop_zeroes` omits the normalized-zero outputs.
	pub fn map(
		&self,
		location: &[(String, f64)],
		input_normalized: bool,
		output_normalized: bool,
		drop_zeroes: bool,
	) -> Result<DictLocation> {
		if let Some(unknown) = unknown_tags(location.iter().map(|e| e.0.as_str()), &self.tags) {
			return Err(Error::value(format!("Unknown axis tag(s): {unknown}")).into());
		}
		let mut mapped = DictLocation::with_capacity(self.axes.len());
		for axis in &self.axes {
			let normalized = if input_normalized {
				get(location, &axis.tag).unwrap_or(0.0)
			} else {
				normalize_value(
					get(location, &axis.tag).unwrap_or(axis.triple.1),
					axis.triple,
					false,
				)?
			};
			mapped.push((
				axis.tag.clone(),
				piecewise_linear_map(normalized, self.segment(&axis.tag)),
			));
		}
		if self.version == 2 {
			let instancer = self.store.as_ref().map(|store| {
				VarStoreInstancer::new(
					Some(store),
					&self.tags,
					mapped.iter().cloned().collect::<Location>(),
				)
			});
			let mut output = DictLocation::with_capacity(mapped.len());
			for ((tag, value), &index) in mapped.iter().zip(&self.indices) {
				let mut value = float_to_fixed(*value, 14);
				if let Some(instancer) = &instancer {
					value += ot_round(instancer.get(index)?);
					value = value.clamp(-16384, 16384);
				}
				output.push((tag.clone(), fixed_to_float(value, 14)));
			}
			mapped = output;
		}
		// Filtering happens in normalized space: zero can correspond to a nonzero
		// default when converted back to pre-fvar units.
		if drop_zeroes {
			mapped.retain(|e| e.1 != 0.0);
		}
		if !output_normalized {
			for (tag, value) in &mut mapped {
				if let Some(triple) = self.triple(tag) {
					*value = denormalize(*value, triple);
				}
			}
		}
		Ok(mapped)
	}
}
