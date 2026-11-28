//! Choosing SingleSubst partitions using a size/subtable-count tradeoff
//! (`fontTools.otlLib.optimize.gsub`).

use std::cell::OnceCell;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};

use fontoxide_ttlib::Font;
use fontoxide_ttlib::ot::types::{self as ot, LookupSubTable, SingleSubst};

use crate::{Error, Result};

/// A substitution of a plan: source and target glyph IDs.
type Row = (u32, u32);

/// `_suffix_sizes`: the estimated size of each suffix of the groups, including
/// its lookup slot and wrapper; the last item, for the empty suffix, is 0.
///
/// Adding glyphs in reverse group order tracks Coverage ranges without
/// repeatedly sorting or scanning all the remaining substitutions.
pub fn suffix_sizes(groups: &[Vec<Row>], extended: bool, slot_size: usize) -> Vec<usize> {
	let mut covered: HashSet<u32> = HashSet::new();
	let mut deltas16: HashSet<i64> = HashSet::new();
	let mut deltas24: HashSet<i64> = HashSet::new();
	let (mut count, mut ranges, mut max_source, mut max_glyph) = (0usize, 0i64, 0u32, 0u32);
	let mut sizes = vec![0];
	for group in groups.iter().rev() {
		for &(source, target) in group {
			ranges += 1;
			if source > 0 && covered.contains(&(source - 1)) {
				ranges -= 1;
			}
			if covered.contains(&(source + 1)) {
				ranges -= 1;
			}
			covered.insert(source);
			count += 1;
			max_source = max_source.max(source);
			max_glyph = max_glyph.max(source).max(target);
			let delta = i64::from(target) - i64::from(source);
			deltas16.insert(delta.rem_euclid(0x10000));
			deltas24.insert(delta.rem_euclid(0x100_0000));
		}
		let wide_count = count > 0xFFFF;
		let width = if extended && (wide_count || max_glyph > 0xFFFF) {
			3
		} else {
			2
		};
		let coverage_width = if extended && (wide_count || max_source > 0xFFFF) {
			3
		} else {
			2
		};
		let ranges = usize::try_from(ranges).unwrap_or(0);
		let coverage_size = 2 + coverage_width * (1 + count.min(3 * ranges));
		let constant = if width == 3 {
			deltas24.len() == 1
		} else {
			deltas16.len() == 1
		};
		// Format, Coverage offset, and either delta or substitute count.
		let header_size = if width == 3 { 9 } else { 6 };
		let substitutes_size = if constant { 0 } else { width * count };
		sizes.push(slot_size + header_size + coverage_size + substitutes_size);
	}
	sizes.reverse();
	sizes
}

/// `_SingleSubstPlan`: the substitutions of a subtable grouped by delta,
/// largest group first.
#[derive(Debug, Clone)]
pub struct SingleSubstPlan {
	/// The subtable (`original`).
	pub original: SingleSubst,
	/// The substitutions by delta (`groups`), or all of them in one group if
	/// no two have the same delta.
	pub groups: Vec<Vec<Row>>,
	extended: bool,
	slot_size: usize,
	suffix_sizes: OnceCell<Vec<usize>>,
	group_sizes: OnceCell<Vec<usize>>,
}

impl SingleSubstPlan {
	/// `_SingleSubstPlan(subtable, font, slot_size)`, with `extended` being
	/// `font.hasExtendedGlyphIDs()`.
	pub fn new(subtable: SingleSubst, extended: bool, slot_size: usize) -> Result<Self> {
		let rows: Vec<Row> = subtable.mapping.iter().map(|(&a, &b)| (a, b)).collect();
		let wide = extended
			&& (rows.len() > 0xFFFF || rows.iter().any(|&(a, b)| a > 0xFFFF || b > 0xFFFF));
		let modulus: i64 = if wide { 0x100_0000 } else { 0x10000 };
		let mut by_delta: HashMap<i64, Vec<Row>> = HashMap::new();
		for &row in &rows {
			let delta = (i64::from(row.1) - i64::from(row.0)).rem_euclid(modulus);
			by_delta.entry(delta).or_default().push(row);
		}
		let mut groups: Vec<Vec<Row>> = by_delta.into_values().collect();
		// Sources are distinct, so no two groups have the same key.
		groups.sort_by_key(|group| (Reverse(group.len()), group.iter().map(|r| r.0).min()));
		let Some(first) = groups.first() else {
			return Err(Error::Value("IndexError: list index out of range".into()));
		};
		if first.len() == 1 {
			// Distinct deltas cannot benefit from separate delta subtables.
			groups = vec![rows];
		}
		Ok(SingleSubstPlan {
			original: subtable,
			groups,
			extended,
			slot_size,
			suffix_sizes: OnceCell::new(),
			group_sizes: OnceCell::new(),
		})
	}

	/// `suffix_sizes`: the estimated size of the substitutions of each suffix
	/// of [`SingleSubstPlan::groups`] in one subtable.
	pub fn suffix_sizes(&self) -> &[usize] {
		self.suffix_sizes
			.get_or_init(|| suffix_sizes(&self.groups, self.extended, self.slot_size))
	}

	/// `group_sizes`: the estimated size of each group in a subtable of its own.
	pub fn group_sizes(&self) -> &[usize] {
		self.group_sizes.get_or_init(|| {
			if self.groups.len() == 1 {
				vec![self.suffix_sizes()[0]]
			} else {
				self.groups
					.iter()
					.map(|group| {
						suffix_sizes(std::slice::from_ref(group), self.extended, self.slot_size)[0]
					})
					.collect()
			}
		})
	}

	/// `subtables(extracted)`: the first `extracted` groups in subtables of
	/// their own, and the rest in one subtable.
	pub fn subtables(&self, extracted: usize) -> Vec<SingleSubst> {
		if extracted == 0 {
			return vec![self.original.clone()];
		}
		let mut groups: Vec<Vec<Row>> = self.groups[..extracted].to_vec();
		groups.push(self.groups[extracted..].concat());
		groups
			.into_iter()
			.map(|group| SingleSubst {
				mapping: group.into_iter().collect::<BTreeMap<u32, u32>>(),
				dont_share: false,
			})
			.collect()
	}
}

/// `compact_single_subst(font, lookup)`: minimizes estimated lookup bytes times
/// subtable count over split candidates.
///
/// Candidates extract delta groups largest first and retain a residual
/// subtable for each original explicit block. Every prefix is considered: an
/// intermediate split can lose even when a later batch wins.
pub fn compact_single_subst(font: &mut Font, lookup: &mut ot::Lookup) -> Result<()> {
	let extended = font.glyph_order()?.len() > 0x10000;
	compact_single_subst_with(extended, font.optimize_font_speed, lookup)
}

/// [`compact_single_subst`] with `font.hasExtendedGlyphIDs()` and
/// `font.cfg[OPTIMIZE_FONT_SPEED]` given.
pub fn compact_single_subst_with(
	extended: bool,
	optimize_font_speed: bool,
	lookup: &mut ot::Lookup,
) -> Result<()> {
	if optimize_font_speed {
		return Ok(());
	}
	let extension = lookup.lookup_type == 7;
	let not_single = || Error::Value("AttributeError: subtable has no attribute 'mapping'".into());
	let mut subtables = Vec::with_capacity(lookup.sub_table.len());
	for st in &lookup.sub_table {
		let st = match st.as_deref() {
			Some(LookupSubTable::ExtensionSubst(ot::ExtensionSubst::Format1(e))) if extension => {
				e.ext_sub_table.as_deref()
			}
			other if !extension => other,
			_ => {
				return Err(Error::Value(
					"AttributeError: subtable has no attribute 'ExtSubTable'".into(),
				));
			}
		};
		match st {
			Some(LookupSubTable::SingleSubst(s)) => subtables.push(s.clone()),
			_ => return Err(not_single()),
		}
	}
	let slot_size = if extension { 10 } else { 2 };
	let count = subtables.len();
	let plans = subtables
		.into_iter()
		.map(|st| SingleSubstPlan::new(st, extended, slot_size))
		.collect::<Result<Vec<_>>>()?;
	let mut events: Vec<(Reverse<usize>, u32, usize, usize)> = Vec::new();
	for (index, plan) in plans.iter().enumerate() {
		let n = plan.groups.len();
		for (position, group) in plan.groups[..n.saturating_sub(1)].iter().enumerate() {
			let min = group.iter().map(|r| r.0).min().unwrap_or(0);
			events.push((Reverse(group.len()), min, index, position));
		}
	}
	events.sort();
	if events.is_empty() {
		return Ok(());
	}

	// Include the complete lookup header, offsets, and extension wrappers.
	let header_size = if lookup.lookup_flag & 0x0010 != 0 {
		8
	} else {
		6
	}; // UseMarkFilteringSet
	let mut size: usize = header_size + plans.iter().map(|p| p.suffix_sizes()[0]).sum::<usize>();
	let mut count = count;
	let (mut best_size, mut best_score, mut best_prefix) = (size, size * count, 0);
	for (prefix, &(_, _, index, position)) in events.iter().enumerate() {
		let plan = &plans[index];
		let suffix = plan.suffix_sizes();
		size = size + plan.group_sizes()[position] + suffix[position + 1] - suffix[position];
		count += 1;
		let score = size * count;
		// Conservatively leave oversized lookups to overflow repair.
		if size <= 0xFFFF && (score < best_score || (score == best_score && size < best_size)) {
			(best_size, best_score, best_prefix) = (size, score, prefix + 1);
		}
	}

	if best_prefix == 0 {
		return Ok(());
	}
	let mut selected = vec![0; plans.len()];
	for &(_, _, index, _) in &events[..best_prefix] {
		selected[index] += 1;
	}
	let result: Vec<SingleSubst> = plans
		.iter()
		.zip(selected)
		.flat_map(|(plan, count)| plan.subtables(count))
		.collect();
	lookup.sub_table_count = Some(result.len() as u32);
	lookup.sub_table = result
		.into_iter()
		.map(|st| {
			let st = LookupSubTable::SingleSubst(st);
			Some(Box::new(if extension {
				LookupSubTable::ExtensionSubst(ot::ExtensionSubst::Format1(
					ot::ExtensionSubstFormat1 {
						extension_lookup_type: 1,
						ext_sub_table: Some(Box::new(st)),
						dont_share: false,
					},
				))
			} else {
				st
			}))
		})
		.collect();
	Ok(())
}
