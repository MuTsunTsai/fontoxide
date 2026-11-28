//! Port of `fontTools.varLib.avar.roundtrip`: forward-maps a location through
//! avar, then recovers equivalent inputs.

use fontoxide_ttlib::Font;

use super::map;
use super::reverse::{ReverseOptions, reverse};
use crate::errors::Result;
use crate::models::DictLocation;

/// `roundtrip(font, location, ...)`: maps a pre-fvar source through avar and
/// reverses the resulting location. Returns `(location, error)` as
/// [`reverse`] does, or `None` for a font without `fvar`.
///
/// `options.input_normalized` describes the source units,
/// `options.output_normalized` the recovered input units; `options.partial` is
/// ignored. All forward-mapped output axes, including hidden and pinned axes,
/// are scored during reversal.
pub fn roundtrip(
	font: &mut Font,
	location: &[(String, f64)],
	pinned: &[(String, Option<f64>)],
	vary: Option<&[String]>,
	options: &ReverseOptions,
) -> Result<Option<(DictLocation, f64)>> {
	let Some(target) = map(font, location, options.input_normalized, true, false)? else {
		return Ok(None);
	};
	reverse(
		font,
		&target,
		pinned,
		vary,
		&ReverseOptions {
			input_normalized: true,
			output_normalized: options.output_normalized,
			drop_zeroes: options.drop_zeroes,
			tolerance: options.tolerance,
			partial: false,
		},
	)
}
