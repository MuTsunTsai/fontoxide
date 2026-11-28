//! `Tests/otlLib/gsub_test.py`.

use std::collections::BTreeMap;

use fontoxide_misc::Tag;
use fontoxide_otllib::builder::{
	LayoutTable, LookupBuilder, MapKey, build_lookup, build_single_subst_subtable,
};
use fontoxide_otllib::optimize::gsub::{SingleSubstPlan, compact_single_subst};
use fontoxide_otllib::{GlyphMap, Result};
use fontoxide_ttlib::Font;
use fontoxide_ttlib::ot::table::OtTable;
use fontoxide_ttlib::ot::types::{self as ot, LookupSubTable, SingleSubst};
use fontoxide_ttlib::ot::{OtReader, WriterGraph};
use indexmap::IndexMap;

type Pairs = Vec<(u32, u32)>;

fn make_font(pairs: &[(u32, u32)]) -> Font {
	let last = pairs.iter().map(|&(a, b)| a.max(b)).max().unwrap_or(0);
	let mut font = Font::new();
	font.set_glyph_order((0..=last).map(|i| format!("g{i}")).collect());
	font
}

/// `mapping(pairs)`, by glyph name.
fn mapping(pairs: &[(u32, u32)]) -> IndexMap<String, String> {
	pairs
		.iter()
		.map(|(a, b)| (format!("g{a}"), format!("g{b}")))
		.collect()
}

/// `mapping(pairs)`, by glyph ID, to compare with [`roundtrip`].
fn ids(pairs: &[(u32, u32)]) -> BTreeMap<u32, u32> {
	pairs.iter().copied().collect()
}

fn compile_lookup(lookup: &ot::Lookup, font: &mut Font) -> Result<Vec<u8>> {
	let mut graph = WriterGraph::new(Tag::new(b"GSUB"));
	lookup.compile(&mut graph.root(), font)?;
	Ok(graph.get_all_data()?)
}

/// The substitutions of the compiled lookup, the first subtable winning.
fn roundtrip(lookup: &ot::Lookup, font: &mut Font) -> Result<BTreeMap<u32, u32>> {
	let data = compile_lookup(lookup, font)?;
	let decoded = ot::Lookup::decompile(&mut OtReader::new(&data, Tag::new(b"GSUB")), font)?;
	let mut actual = BTreeMap::new();
	for st in decoded.sub_table.iter().flatten() {
		let st = match &**st {
			LookupSubTable::ExtensionSubst(ot::ExtensionSubst::Format1(e))
				if decoded.lookup_type == 7 =>
			{
				e.ext_sub_table.as_deref().expect("ExtSubTable")
			}
			st => st,
		};
		let LookupSubTable::SingleSubst(st) = st else {
			panic!("not a SingleSubst: {st:?}");
		};
		for (&source, &target) in &st.mapping {
			actual.entry(source).or_insert(target);
		}
	}
	Ok(actual)
}

fn make_lookup(
	font: &mut Font,
	blocks: &[Pairs],
	extension: bool,
	mark_filter: bool,
) -> Result<ot::Lookup> {
	let gm = GlyphMap::from_font(font)?;
	let tables = blocks
		.iter()
		.map(|pairs| {
			Ok(build_single_subst_subtable(&mapping(pairs), &gm)?.map(LookupSubTable::SingleSubst))
		})
		.collect::<Result<Vec<_>>>()?;
	Ok(build_lookup(
		tables,
		0,
		mark_filter.then_some(0),
		Some(LayoutTable::Gsub),
		extension,
	)?
	.expect("lookup"))
}

fn compact(font: &mut Font, mut lookup: ot::Lookup) -> Result<ot::Lookup> {
	compact_single_subst(font, &mut lookup)?;
	Ok(lookup)
}

fn single_subst_builder(font: &mut Font) -> Result<LookupBuilder> {
	Ok(LookupBuilder::single_subst(
		GlyphMap::from_font(font)?,
		None,
	))
}

fn add_mapping(builder: &mut LookupBuilder, pairs: &[(u32, u32)]) {
	let LookupBuilder::SingleSubst(b) = builder else {
		unreachable!();
	};
	for (a, b2) in mapping(pairs) {
		b.mapping.insert(MapKey::Key(a), b2);
	}
}

fn subtable_count(lookup: &ot::Lookup) -> u32 {
	lookup.sub_table_count.expect("SubTableCount")
}

#[test]
fn test_best_score_keeps_residual() -> Result<()> {
	for extension in [false, true] {
		for speed in [false, true] {
			for mark_filter in [false, true] {
				// Splitting every delta group is smallest in bytes, but extracting
				// just the dominant delta group has the best size/count product.
				let pairs: Pairs = (1..1001)
					.map(|i| (i, i + 2000 + if i <= 600 { 0 } else { 1 + (i - 601) / 10 }))
					.collect();
				let mut font = make_font(&pairs);
				font.optimize_font_speed = speed;
				let original = make_lookup(
					&mut font,
					std::slice::from_ref(&pairs),
					extension,
					mark_filter,
				)?;
				let before = compile_lookup(&original, &mut font)?;
				let result = compact(&mut font, original)?;
				assert_eq!(subtable_count(&result), if speed { 1 } else { 2 });
				let after = compile_lookup(&result, &mut font)?;
				assert!(after.len() * subtable_count(&result) as usize <= before.len());
				if speed {
					assert_eq!(after, before);
				}
				if mark_filter {
					assert_eq!(result.mark_filtering_set, 0);
					assert!(result.lookup_flag & 0x0010 != 0);
				}
				assert_eq!(roundtrip(&result, &mut font)?, ids(&pairs));
			}
		}
	}
	Ok(())
}

#[test]
fn test_builder_honors_speed_option() -> Result<()> {
	let pairs: Pairs = (1..1001)
		.map(|i| (i, i + 2000 + if i <= 900 { 0 } else { i }))
		.collect();
	let mut font = make_font(&pairs);
	for speed in [false, true] {
		font.optimize_font_speed = speed;
		let mut builder = single_subst_builder(&mut font)?;
		add_mapping(&mut builder, &pairs);
		let result = builder.build(&mut font)?.expect("lookup");
		assert_eq!(subtable_count(&result), if speed { 1 } else { 2 });
		assert_eq!(roundtrip(&result, &mut font)?, ids(&pairs));
	}
	Ok(())
}

#[test]
fn test_batch_can_win_after_intermediate_split_loses() -> Result<()> {
	let pairs: Pairs = (1..301).map(|i| (i, i + 2000 + (i - 1) / 100)).collect();
	let mut font = make_font(&pairs);
	let original = make_lookup(&mut font, std::slice::from_ref(&pairs), false, false)?;
	let before = compile_lookup(&original, &mut font)?;
	let result = compact(&mut font, original)?;
	assert_eq!(subtable_count(&result), 3);
	assert!(compile_lookup(&result, &mut font)?.len() * 3 < before.len());
	assert_eq!(roundtrip(&result, &mut font)?, ids(&pairs));
	Ok(())
}

#[test]
fn test_many_groups_do_not_justify_count_growth() -> Result<()> {
	let pairs: Pairs = (1..10001).map(|i| (i, i + 20000 + (i - 1) / 100)).collect();
	let mut font = make_font(&pairs);
	let original = make_lookup(&mut font, &[pairs], false, false)?;
	let before = compile_lookup(&original, &mut font)?;
	let result = compact(&mut font, original)?;
	assert_eq!(subtable_count(&result), 1);
	assert_eq!(compile_lookup(&result, &mut font)?, before);
	Ok(())
}

#[test]
fn test_balanced_groups_can_pay_for_count_growth() -> Result<()> {
	let pairs: Pairs = (1..1001).map(|i| (i, i + 2000 + (i - 1) / 100)).collect();
	let mut font = make_font(&pairs);
	let original = make_lookup(&mut font, std::slice::from_ref(&pairs), false, false)?;
	let before = compile_lookup(&original, &mut font)?;
	let result = compact(&mut font, original)?;
	assert_eq!(subtable_count(&result), 10);
	assert!(compile_lookup(&result, &mut font)?.len() * 10 < before.len());
	assert_eq!(roundtrip(&result, &mut font)?, ids(&pairs));
	Ok(())
}

#[test]
fn test_whole_lookup_count_includes_explicit_blocks() -> Result<()> {
	let common: Pairs = (1..21)
		.map(|i| (i, i + if i <= 10 { 100 } else { 200 }))
		.collect();
	let extra: Vec<Pairs> = (30..34).map(|i| vec![(i, i + 300)]).collect();
	let all: Pairs = common
		.iter()
		.chain(extra.iter().flatten())
		.copied()
		.collect();
	let mut font = make_font(&all);
	let lookup = make_lookup(&mut font, std::slice::from_ref(&common), false, false)?;
	let standalone = compact(&mut font, lookup)?;
	assert_eq!(subtable_count(&standalone), 1);
	let mut builder = single_subst_builder(&mut font)?;
	let blocks: Vec<Pairs> = std::iter::once(common.clone())
		.chain(extra.iter().cloned())
		.collect();
	for (index, block) in blocks.iter().enumerate() {
		if index != 0 {
			builder.add_subtable_break(&Some(index.to_string()));
		}
		add_mapping(&mut builder, block);
	}
	let original = make_lookup(&mut font, &blocks, false, false)?;
	let before = compile_lookup(&original, &mut font)?;
	let result = builder.build(&mut font)?.expect("lookup");
	assert_eq!(subtable_count(&result), 6);
	assert!(compile_lookup(&result, &mut font)?.len() * 6 <= before.len() * 5);
	assert_eq!(roundtrip(&result, &mut font)?, ids(&all));
	Ok(())
}

#[test]
fn test_batch_spans_multiple_explicit_blocks() -> Result<()> {
	let blocks: Vec<Pairs> = [1, 1001]
		.into_iter()
		.map(|start| {
			(0..500)
				.map(|i| (start + i, start + i + 2000 + if i < 300 { 0 } else { i }))
				.collect()
		})
		.collect();
	let all: Pairs = blocks.iter().flatten().copied().collect();
	let mut font = make_font(&all);
	let original = make_lookup(&mut font, &blocks, false, false)?;
	let before = compile_lookup(&original, &mut font)?;
	let result = compact(&mut font, original)?;
	assert_eq!(subtable_count(&result), 4);
	assert!(compile_lookup(&result, &mut font)?.len() * 4 <= before.len() * 2);
	assert_eq!(roundtrip(&result, &mut font)?, ids(&all));
	Ok(())
}

#[test]
fn test_suffix_estimates_match_serialization() -> Result<()> {
	for extension in [false, true] {
		let pairs: Pairs = (1..40)
			.map(|i| (i, i + if i % 3 != 0 { 70000 } else { 100 }))
			.chain((0..20).map(|i| (70000 + i, i)))
			.collect();
		let mut font = make_font(&pairs);
		let extended = font.glyph_order()?.len() > 0x10000;
		let subtable = SingleSubst {
			mapping: ids(&pairs),
			dont_share: false,
		};
		let plan = SingleSubstPlan::new(subtable, extended, if extension { 10 } else { 2 })?;
		for index in 0..plan.groups.len() {
			let suffix: BTreeMap<u32, u32> =
				plan.groups[index..].iter().flatten().copied().collect();
			let lookup = build_lookup(
				vec![Some(LookupSubTable::SingleSubst(SingleSubst {
					mapping: suffix,
					dont_share: false,
				}))],
				0,
				None,
				Some(LayoutTable::Gsub),
				extension,
			)?
			.expect("lookup");
			assert_eq!(
				plan.suffix_sizes()[index],
				compile_lookup(&lookup, &mut font)?.len() - 6,
				"extension={extension} index={index}"
			);
		}
	}
	Ok(())
}

#[test]
fn test_count_boundary_can_use_narrow_subtables() -> Result<()> {
	let mut font = Font::new();
	font.set_glyph_order((0..0x10001).map(|i| format!("g{i}")).collect());
	let pairs: Pairs = (0..0x10000).map(|i| (i, (i + 1) % 0x10000)).collect();
	let lookup = make_lookup(&mut font, std::slice::from_ref(&pairs), false, false)?;
	let result = compact(&mut font, lookup)?;
	assert_eq!(subtable_count(&result), 2);
	assert_eq!(roundtrip(&result, &mut font)?, ids(&pairs));
	Ok(())
}

#[test]
fn test_deterministic_for_mapping_order() -> Result<()> {
	let mut pairs: Pairs = (1..301).map(|i| (i, i + 2000 + (i - 1) / 100)).collect();
	let mut font = make_font(&pairs);
	let lookup = make_lookup(&mut font, std::slice::from_ref(&pairs), false, false)?;
	let first = compact(&mut font, lookup)?;
	// fontTools shuffles with random.Random(3259); any other order will do.
	pairs.reverse();
	pairs.rotate_left(97);
	let lookup = make_lookup(&mut font, &[pairs], false, false)?;
	let second = compact(&mut font, lookup)?;
	assert_eq!(
		compile_lookup(&first, &mut font)?,
		compile_lookup(&second, &mut font)?
	);
	Ok(())
}

#[test]
fn test_empty_lookup() -> Result<()> {
	let mut font = Font::new();
	font.set_glyph_order(vec![".notdef".to_owned()]);
	assert!(single_subst_builder(&mut font)?.build(&mut font)?.is_none());
	Ok(())
}
