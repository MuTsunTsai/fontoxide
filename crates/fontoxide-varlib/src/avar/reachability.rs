//! Port of `fontTools.varLib.avar.reachability`: checks post-avar targets with
//! hidden input axes held at default.

use fontoxide_misc::py::hypot;
use fontoxide_ttlib::tables::json::JsonValue;
use fontoxide_ttlib::{Error, Font};

use super::analyze::{AxisSpace, Number};
use super::forward::{get, unknown_tags};
use super::reverse::{ReverseMapper, ReverseOptions};
use crate::errors::Result;
use crate::models::{DictLocation, normalize_value};

/// The status of a [`Reachability`] result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
	/// `"reachable"`: forward evaluation of the witness meets the tolerance.
	Reachable,
	/// `"unreachable"`: marginal bounds exclude the target.
	Unreachable,
	/// `"undetermined"`: a numerical search does not establish
	/// non-reachability.
	Undetermined,
}

impl Status {
	/// The JSON name.
	pub fn as_str(self) -> &'static str {
		match self {
			Status::Reachable => "reachable",
			Status::Unreachable => "unreachable",
			Status::Undetermined => "undetermined",
		}
	}
}

/// The result of [`ReachabilityMapper::check`].
#[derive(Debug, Clone, PartialEq)]
pub struct Reachability {
	/// `status`.
	pub status: Status,
	/// `target`: the normalized targets.
	pub target: DictLocation,
	/// `tolerance`.
	pub tolerance: f64,
	/// `errorLowerBound`: the distance of the target from the marginal bounds.
	pub error_lower_bound: f64,
	/// `input`: the witness in user units, omitting inputs at their defaults;
	/// `None` when unreachable.
	pub input: Option<DictLocation>,
	/// `output`: the normalized output of the witness.
	pub output: Option<DictLocation>,
	/// `error`: the output error of the witness.
	pub error: Option<f64>,
}

impl Reachability {
	/// The result as `json.dumps` sees it.
	pub fn to_json(&self) -> JsonValue {
		let location = |l: &DictLocation| {
			JsonValue::Object(
				l.iter()
					.map(|(k, v)| (k.clone(), JsonValue::Float(*v)))
					.collect(),
			)
		};
		let or_null = |v: Option<JsonValue>| v.unwrap_or(JsonValue::Null);
		JsonValue::Object(vec![
			("status".into(), JsonValue::str(self.status.as_str())),
			("target".into(), location(&self.target)),
			("tolerance".into(), JsonValue::Float(self.tolerance)),
			(
				"errorLowerBound".into(),
				JsonValue::Float(self.error_lower_bound),
			),
			("input".into(), or_null(self.input.as_ref().map(location))),
			("output".into(), or_null(self.output.as_ref().map(location))),
			("error".into(), or_null(self.error.map(JsonValue::Float))),
		])
	}
}

/// `ReachabilityMapper`: prepares repeated target checks against a font's
/// public input space.
///
/// Only explicitly supplied outputs are constrained, including any hidden
/// outputs in the target.
#[derive(Debug, Clone)]
pub struct ReachabilityMapper {
	space: AxisSpace,
	bounds: Vec<(String, (Number, Number))>,
	reverse: Option<ReverseMapper>,
}

impl ReachabilityMapper {
	/// `ReachabilityMapper(font)`.
	pub fn new(font: &mut Font) -> Result<Self> {
		let space = AxisSpace::new(font)?;
		let bounds = space.bounds();
		Ok(ReachabilityMapper {
			space,
			bounds,
			reverse: None,
		})
	}

	/// `check(location, inputNormalized=..., tolerance=...)`: checks a possibly
	/// partial output target; omitted axes are unconstrained. Targets use user
	/// units unless `input_normalized`; `tolerance` is the Euclidean output
	/// distance in normalized coordinates.
	pub fn check(
		&mut self,
		location: &[(String, f64)],
		input_normalized: bool,
		tolerance: f64,
	) -> Result<Reachability> {
		if !tolerance.is_finite() || tolerance < 0.0 {
			return Err(Error::value("tolerance must be finite and non-negative").into());
		}
		let forward = &self.space.forward;
		if let Some(unknown) = unknown_tags(location.iter().map(|e| e.0.as_str()), &forward.tags) {
			return Err(Error::value(format!("Unknown axis tag(s): {unknown}")).into());
		}
		let mut target: DictLocation = Vec::new();
		let mut items: Vec<(String, f64)> = Vec::new();
		for (tag, value) in location {
			match items.iter_mut().find(|(t, _)| t == tag) {
				Some(entry) => entry.1 = *value,
				None => items.push((tag.clone(), *value)),
			}
		}
		for (tag, value) in &items {
			if !value.is_finite() {
				return Err(Error::value(format!(
					"Invalid target coordinate for {tag}: {}",
					fontoxide_misc::py::float_repr(*value)
				))
				.into());
			}
			let triple = forward.triple(tag).unwrap_or_default();
			if !input_normalized && triple.0 == triple.2 && *value != triple.1 {
				return Err(Error::value(format!(
					"Collapsed output axis {tag} has no user scale beyond its default"
				))
				.into());
			}
			let v = if input_normalized {
				*value
			} else {
				normalize_value(*value, triple, true)?
			};
			target.push((tag.clone(), v));
		}
		let distances: Vec<f64> = target
			.iter()
			.map(|(tag, value)| {
				let (lo, hi) = self
					.bounds
					.iter()
					.find(|(t, _)| t == tag)
					.map_or((0.0, 0.0), |e| (e.1.0.value(), e.1.1.value()));
				// `max(lo - value, 0, value - hi)`.
				let mut m = lo - value;
				if 0.0 > m {
					m = 0.0;
				}
				if value - hi > m {
					m = value - hi;
				}
				m
			})
			.collect();
		let lower_bound = hypot(&distances);
		let mut result = Reachability {
			status: Status::Unreachable,
			target: target.clone(),
			tolerance,
			error_lower_bound: lower_bound,
			input: None,
			output: None,
			error: None,
		};
		if lower_bound > tolerance {
			return Ok(result);
		}
		let defaults: DictLocation = forward
			.axes
			.iter()
			.map(|a| (a.tag.clone(), a.triple.1))
			.collect();
		let mut witness = defaults.clone();
		let error_of = |actual: &DictLocation| {
			let d: Vec<f64> = target
				.iter()
				.map(|(t, v)| get(actual, t).unwrap_or(0.0) - v)
				.collect();
			hypot(&d)
		};
		let mut actual = forward.map(&witness, false, true, false)?;
		let mut error = error_of(&actual);
		if error > tolerance {
			// Delay the inverse solver until a target actually needs it.
			if self.reverse.is_none() {
				self.reverse = Some(ReverseMapper::from_forward(
					forward.clone(),
					&[],
					None,
					128,
				)?);
			}
			let reverse = self
				.reverse
				.as_mut()
				.ok_or_else(|| Error::Assertion("reverse".into()))?;
			// Targets just beyond the output cube can still be reached to a
			// caller's tolerance. Seek its boundary, then verify the original
			// target rather than silently clamping the reported residual.
			let clamped: DictLocation = target
				.iter()
				.map(|(t, v)| (t.clone(), v.clamp(-1.0, 1.0)))
				.collect();
			witness = reverse
				.reverse(
					&clamped,
					&ReverseOptions {
						input_normalized: true,
						partial: true,
						tolerance: 0.0,
						..Default::default()
					},
				)?
				.0;
			actual = forward.map(&witness, false, true, false)?;
			error = error_of(&actual);
		}
		result.status = if error <= tolerance {
			Status::Reachable
		} else {
			Status::Undetermined
		};
		result.input = Some(
			witness
				.into_iter()
				.filter(|(t, v)| get(&defaults, t) != Some(*v))
				.collect(),
		);
		result.output = Some(actual);
		result.error = Some(error);
		Ok(result)
	}
}

/// `check(font, location, ...)`: checks one target; use
/// [`ReachabilityMapper`] to reuse preparation and caching.
pub fn check(
	font: &mut Font,
	location: &[(String, f64)],
	input_normalized: bool,
	tolerance: f64,
) -> Result<Reachability> {
	ReachabilityMapper::new(font)?.check(location, input_normalized, tolerance)
}
