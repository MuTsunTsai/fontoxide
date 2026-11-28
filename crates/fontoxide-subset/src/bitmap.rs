//! The `EBLC`, `EBDT`, `CBLC`, `CBDT` and `sbix` parts of `fontTools.subset`.

use fontoxide_ttlib::Font;
use fontoxide_ttlib::tables::{BitmapData, BitmapLocator, Sbix};

use crate::{GlyphSet, Result, Subsetter};

/// `EBLC.subset_glyphs`, which `CBLC` inherits.
///
/// The locations are not touched: compiling the bitmap data table sets them.
pub(crate) fn locator_subset_glyphs<const COLOR: bool>(
	s: &Subsetter,
	font: &mut Font,
) -> Result<bool> {
	let table = font.require::<BitmapLocator<COLOR>>()?;
	for strike in table.strikes.iter_mut().flatten() {
		for sub_table in &mut strike.index_sub_tables {
			sub_table.names.retain(|n| s.glyphs.contains(n));
		}
		strike.index_sub_tables.retain(|t| !t.names.is_empty());
	}
	table.strikes.retain(|strike| {
		strike
			.as_ref()
			.is_none_or(|s| !s.index_sub_tables.is_empty())
	});
	Ok(true)
}

/// `EBDT.closure_glyphs`, which `CBDT` inherits: adds the components of the
/// composite glyphs (formats 8 and 9).
///
/// The composites are parsed now, while the glyph IDs are those of the original
/// font, so that remapping the font to the new glyph order remaps them too.
pub(crate) fn data_closure_glyphs<const COLOR: bool>(
	s: &mut Subsetter,
	font: &mut Font,
) -> Result<()> {
	let table = font.require::<BitmapData<COLOR>>()?;
	let mut decompose = s.glyphs.clone();
	while !decompose.is_empty() {
		let mut components = GlyphSet::new();
		for &g in &decompose {
			for strike in &table.strike_data {
				// `g not in strike` of a strike missing from a TTX document.
				let strike = strike.as_ref().ok_or_else(|| {
					fontoxide_ttlib::Error::ttlib(
						"TypeError: argument of type 'NoneType' is not iterable",
					)
				})?;
				let Some(index) = strike.get(g) else {
					continue;
				};
				let glyph = &mut table.glyphs[index];
				if !glyph.is_composite() {
					continue;
				}
				glyph.ensure_decompiled()?;
				let parsed = glyph.parsed()?;
				components.extend(parsed.components.iter().flatten().map(|c| c.glyph));
			}
		}
		components.retain(|g| !s.glyphs.contains(g));
		s.glyphs.extend(components.iter().copied());
		decompose = components;
	}
	Ok(())
}

/// `EBDT.subset_glyphs`, which `CBDT` inherits.
pub(crate) fn data_subset_glyphs<const COLOR: bool>(
	s: &Subsetter,
	font: &mut Font,
) -> Result<bool> {
	let table = font.require::<BitmapData<COLOR>>()?;
	for strike in table.strike_data.iter_mut().flatten() {
		strike.retain(&s.glyphs);
	}
	// Prune empty strikes: https://github.com/fonttools/fonttools/issues/1633
	table
		.strike_data
		.retain(|strike| strike.as_ref().is_none_or(|s| !s.is_empty()));
	Ok(true)
}

/// `sbix.subset_glyphs`. Strikes that become empty are kept.
pub(crate) fn sbix_subset_glyphs(s: &Subsetter, font: &mut Font) -> Result<bool> {
	for strike in font.require::<Sbix>()?.strikes.values_mut() {
		strike.glyphs.retain(|g, _| s.glyphs.contains(g));
	}
	Ok(true)
}
