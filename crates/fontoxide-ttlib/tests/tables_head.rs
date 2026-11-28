//! `Tests/ttLib/tables/_h_e_a_d_test.py`.

#![allow(clippy::unwrap_used)]

mod common;

use common::{capture_logs, count_logs};
use fontoxide_misc::time_tools::{EPOCH_DIFF, timestamp_to_string};
use fontoxide_ttlib::tables::Head;
use fontoxide_ttlib::{Font, TableType};

/// `-epoch_diff`: 1970-01-01 00:00:00 UTC in seconds since 1904.
const UNIX_EPOCH: u64 = EPOCH_DIFF.unsigned_abs();

fn make_head_data(created: u64, modified: u64) -> Vec<u8> {
	let head = Head {
		table_version: 1.0,
		font_revision: 1.0,
		check_sum_adjustment: 0,
		magic_number: 0x5F0F3CF5,
		flags: 0,
		units_per_em: 1000,
		created,
		modified,
		x_min: 0,
		y_min: 0,
		x_max: 0,
		y_max: 0,
		mac_style: 0,
		lowest_rec_ppem: 8,
		font_direction_hint: 2,
		index_to_loc_format: 0,
		glyph_data_format: 0,
	};
	let mut data = Vec::new();
	head.pack(&mut data).unwrap();
	data
}

/// The decompiled table, with the warnings logged.
fn decompile(created: u64, modified: u64) -> (Head, Vec<(log::Level, String)>) {
	let data = make_head_data(created, modified);
	let (records, head) = capture_logs(|| Head::decompile(&data, &mut Font::new()));
	(head.unwrap(), records)
}

#[test]
fn test_decompile_unix_timestamps_converted_to_mac_epoch() {
	// calendar.timegm((2015, 1, 3, 22, 4, 10, 0, 0, 0))
	let unix = 1_420_322_650;
	let (head, records) = decompile(unix, unix);
	assert_eq!(
		timestamp_to_string(head.created as i64),
		"Sat Jan  3 22:04:10 2015"
	);
	assert_eq!(
		timestamp_to_string(head.modified as i64),
		"Sat Jan  3 22:04:10 2015"
	);
	assert!(count_logs(&records, log::Level::Warn, "seems very low") > 0);
}

#[test]
fn test_decompile_unix_epoch_zero() {
	// a unix timestamp of 0 is 1970-01-01 00:00:00 UTC exactly. Check the raw value:
	// timestampToString clamps anything before 1970 to zero, which would hide an offset
	// that is too small.
	let (head, _) = decompile(0, 0);
	assert_eq!(head.created, UNIX_EPOCH);
	assert_eq!(head.modified, UNIX_EPOCH);
}

#[test]
fn test_decompile_mac_timestamps_unchanged() {
	// 1970-01-01 00:00:00 UTC, the boundary between the two interpretations
	let boundary = UNIX_EPOCH;
	let (head, records) = decompile(boundary, boundary + 1);
	assert_eq!(head.created, boundary);
	assert_eq!(head.modified, boundary + 1);
	assert!(records.is_empty(), "{records:?}");
}

#[test]
fn test_decompile_just_below_boundary_is_unix_timestamp() {
	// one second below the boundary is still read as a unix timestamp
	let below = UNIX_EPOCH - 1;
	let (head, records) = decompile(below, below);
	assert_eq!(head.created, below + UNIX_EPOCH);
	assert_eq!(head.modified, below + UNIX_EPOCH);
	assert!(count_logs(&records, log::Level::Warn, "seems very low") > 0);
}
