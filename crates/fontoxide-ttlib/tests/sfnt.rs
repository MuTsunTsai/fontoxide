//! `Tests/ttLib/sfnt_test.py`.
//!
//! fontTools' tests of `SFNTDirectoryEntry`, `WOFFDirectoryEntry` and
//! `WOFFFlavorData` call them on streams; here the same data goes through
//! small sfnt and WOFF files. The decompression bomb tests that call
//! `WOFFDirectoryEntry.decodeData` directly are unit tests in `src/sfnt.rs`.
//!
//! fontTools' limits are module variables that the tests monkeypatch; here they
//! are a [`WoffLimits`] passed to [`SfntReader::with_woff_limits`]. The
//! `tracemalloc` peak memory checks are not ported: the data is in memory and
//! decompression stops once the output exceeds the declared size.

#![allow(non_snake_case)]

use std::path::PathBuf;

use fontoxide_ttlib::binary::calc_checksum;
use fontoxide_ttlib::sfnt::{
	SFNT_DIRECTORY_ENTRY_SIZE, SFNT_DIRECTORY_SIZE, SfntReader, SfntReaderOptions,
	WOFF_MAX_DECOMPRESSED_SIZE, WoffLimits, ZLIB_COMPRESSION_LEVEL, zlib_compress,
};
use fontoxide_ttlib::tables::Head;
use fontoxide_ttlib::{Error, Flavor, FlavorData, Font, ReadOptions, Tag, WriteOptions};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The `ttfont_path` fixture: `TestTTF-Regular.ttx` compiled.
fn ttfont_data() -> fontoxide_ttlib::Result<Vec<u8>> {
	let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
		.join("../../upstream/fonttools/Tests/ttLib/data/TestTTF-Regular.ttx");
	let mut font = Font::from_ttx(&std::fs::read_to_string(path)?)?;
	font.write(&WriteOptions::default())
}

fn read(data: Vec<u8>) -> fontoxide_ttlib::Result<Font> {
	Font::read(data, ReadOptions::default())
}

/// Asserts a `TTLibError` whose message contains `expected`.
fn assert_ttlib_error<T: std::fmt::Debug>(result: fontoxide_ttlib::Result<T>, expected: &str) {
	match result {
		Err(Error::TtLib(message)) => assert!(message.contains(expected), "{message}"),
		other => panic!("expected TTLibError({expected:?}), got {other:?}"),
	}
}

#[test]
fn test_calcChecksum() {
	assert_eq!(calc_checksum(b"abcd"), 1633837924);
	assert_eq!(calc_checksum(b"abcdxyz"), 3655064932);
}

/// `SFNTDirectoryEntry.loadData` past the end of the data: an sfnt file whose
/// only table record claims 1000 bytes.
#[test]
fn test_loadData_truncated_raises_TTLibError() -> TestResult {
	let mut data = Vec::new();
	data.extend_from_slice(b"\0\x01\0\0");
	data.extend_from_slice(&[0, 1, 0, 16, 0, 0, 0, 0]);
	data.extend_from_slice(b"test");
	data.extend_from_slice(&0u32.to_be_bytes()); // checkSum
	data.extend_from_slice(&0u32.to_be_bytes()); // offset
	data.extend_from_slice(&1000u32.to_be_bytes()); // length
	let reader = SfntReader::new(data, SfntReaderOptions::default())?;
	assert_ttlib_error(
		reader.table_data(Tag::new(b"test")),
		"unexpected end of 'test' table data",
	);
	Ok(())
}

#[test]
fn test_load_truncated_font_raises_TTLibError() -> TestResult {
	// Cut inside the last table, whatever its padding.
	let mut data = ttfont_data()?;
	data.truncate(data.len() - 4);
	let mut font = read(data)?;
	let mut error = None;
	for tag in font.tags() {
		if let Err(e) = font.load(tag) {
			error = Some(e);
			break;
		}
	}
	let error = error.ok_or("no table failed to load")?;
	let message = error.to_string();
	let start = message
		.find("unexpected end of '")
		.ok_or_else(|| format!("unexpected error: {message}"))?;
	let rest = &message[start + "unexpected end of '".len()..];
	assert_eq!(rest.get(4..20), Some("' table data: ex"), "{message}");
	assert!(matches!(error.root_cause(), Error::TtLib(_)), "{error:?}");
	Ok(())
}

#[test]
fn test_truncated_table_directory_raises_TTLibError() -> TestResult {
	let mut data = ttfont_data()?;
	data.truncate(SFNT_DIRECTORY_SIZE + SFNT_DIRECTORY_ENTRY_SIZE / 2);
	assert_ttlib_error(read(data), "unexpected end of table directory");
	Ok(())
}

#[test]
fn test_bogus_numTables_raises_TTLibError() -> TestResult {
	let mut data = ttfont_data()?;
	data[5] ^= 0xFF;
	assert_ttlib_error(read(data), "unexpected end of table directory");
	Ok(())
}

/// A WOFF file: the header with the given metadata and private data blocks
/// (offset, length[, original length]), the tables (tag, compressed data,
/// original length), and `tail` at the end.
fn woff(
	meta: (u32, u32, u32),
	private: (u32, u32),
	tables: &[(&[u8; 4], &[u8], u32)],
	tail: &[u8],
) -> Vec<u8> {
	let mut directory = Vec::new();
	let mut body = Vec::new();
	let data_start = 44 + 20 * tables.len();
	for (tag, data, orig_length) in tables {
		directory.extend_from_slice(*tag);
		directory.extend_from_slice(&((data_start + body.len()) as u32).to_be_bytes());
		directory.extend_from_slice(&(data.len() as u32).to_be_bytes());
		directory.extend_from_slice(&orig_length.to_be_bytes());
		directory.extend_from_slice(&0u32.to_be_bytes()); // origChecksum
		body.extend_from_slice(data);
		while body.len() % 4 != 0 {
			body.push(0);
		}
	}
	let length = (data_start + body.len() + tail.len()) as u32;
	let mut file = Vec::new();
	file.extend_from_slice(b"wOFF");
	file.extend_from_slice(b"\0\x01\0\0");
	file.extend_from_slice(&length.to_be_bytes());
	file.extend_from_slice(&(tables.len() as u16).to_be_bytes());
	file.extend_from_slice(&[0, 0]); // reserved
	file.extend_from_slice(&0u32.to_be_bytes()); // totalSfntSize
	file.extend_from_slice(&[0, 1, 0, 0]); // majorVersion, minorVersion
	for v in [meta.0, meta.1, meta.2, private.0, private.1] {
		file.extend_from_slice(&v.to_be_bytes());
	}
	file.extend_from_slice(&directory);
	file.extend_from_slice(&body);
	file.extend_from_slice(tail);
	file
}

#[test]
fn test_woff_table_bad_compressed_length_raises_TTLibError() -> TestResult {
	// A compressed table must be smaller than its original size.
	let mut compressed = zlib_compress(&[b'A'; 10], ZLIB_COMPRESSION_LEVEL);
	compressed.resize(20, 0);
	let font = read(woff((0, 0, 0), (0, 0), &[(b"test", &compressed, 10)], b""))?;
	let reader = font.reader().ok_or("no reader")?;
	assert_ttlib_error(
		reader.table_data(Tag::new(b"test")),
		"corrupt WOFF table 'test'",
	);
	Ok(())
}

#[test]
fn test_woff_table_decompressed_size_mismatch_raises_TTLibError() -> TestResult {
	let payload = [b'A'; 100];
	let raw_data = zlib_compress(&payload, ZLIB_COMPRESSION_LEVEL);
	// Lie about the original size.
	let orig_length = payload.len() as u32 + 5;
	assert!((raw_data.len() as u32) < orig_length);
	let font = read(woff(
		(0, 0, 0),
		(0, 0),
		&[(b"test", &raw_data, orig_length)],
		b"",
	))?;
	let reader = font.reader().ok_or("no reader")?;
	assert_ttlib_error(
		reader.table_data(Tag::new(b"test")),
		"unexpected size for decompressed WOFF table 'test'",
	);
	Ok(())
}

#[test]
fn test_woff_metadata_truncated_raises_TTLibError() {
	// 100 bytes of metadata at the start of a 5-byte tail.
	assert_ttlib_error(
		read(woff((44, 100, 100), (0, 0), &[], b"short")),
		"unexpected end of WOFF metadata",
	);
}

#[test]
fn test_woff_metadata_size_mismatch_raises_TTLibError() {
	let meta = b"<metadata/>";
	let compressed = zlib_compress(meta, ZLIB_COMPRESSION_LEVEL);
	// Lie about the uncompressed size.
	let header = (44, compressed.len() as u32, meta.len() as u32 + 3);
	assert_ttlib_error(
		read(woff(header, (0, 0), &[], &compressed)),
		"unexpected size for decompressed WOFF metadata",
	);
}

#[test]
fn test_woff_privData_truncated_raises_TTLibError() {
	assert_ttlib_error(
		read(woff((0, 0, 0), (44, 100), &[], b"short")),
		"unexpected end of WOFF private data",
	);
}

#[test]
fn test_ttLib_sfnt_write_privData() -> TestResult {
	let mut font = read(ttfont_data()?)?;
	let priv_data = b"Private Eyes".to_vec();
	let mut data = FlavorData::new(Flavor::Woff);
	let revision = format!("{:.3}", font.require::<Head>()?.font_revision);
	let (major, minor) = revision.split_once('.').ok_or("no dot")?;
	data.major_version = Some(major.parse()?);
	data.minor_version = Some(minor.parse()?);
	data.priv_data = Some(priv_data.clone());
	font.flavor = Some(Flavor::Woff);
	font.flavor_data = Some(data);
	let output = font.write(&WriteOptions::default())?;

	let font = read(output)?;
	let flavor_data = font.flavor_data.as_ref().ok_or("no flavor data")?;
	assert_eq!(flavor_data.priv_data.as_ref(), Some(&priv_data));
	Ok(())
}

/// `_zlib_zeros`: `size` zero bytes, zlib-compressed at level 9.
fn zlib_zeros(size: usize) -> Vec<u8> {
	zlib_compress(&vec![0; size], 9)
}

/// `entry.decodeData(raw_data)` of a `glyf` entry with the given original length,
/// through a WOFF file.
fn woff_table(raw_data: &[u8], orig_length: u32) -> fontoxide_ttlib::Result<Vec<u8>> {
	let font = read(woff(
		(0, 0, 0),
		(0, 0),
		&[(b"glyf", raw_data, orig_length)],
		b"",
	))?;
	let reader = font.reader().ok_or(Error::ttlib("no reader"))?;
	reader.stored_table_data(Tag::new(b"glyf"))
}

#[test]
fn test_woff_table_decompression_bomb_lying_header() -> TestResult {
	// A 20 MiB zlib stream whose directory entry claims origLength=100 KiB
	// (length < origLength < actual) must abort via bounded decompression.
	let bomb = zlib_zeros(20 * 1024 * 1024);
	assert!((bomb.len() as u32) < 100_000);
	assert_ttlib_error(
		woff_table(&bomb, 100_000),
		"unexpected size for decompressed WOFF table 'glyf': exceeds expected",
	);
	Ok(())
}

/// A WOFF file whose tables all point at the same data.
fn woff_overlapping(tags: &[[u8; 4]], data: &[u8], orig_length: u32) -> Vec<u8> {
	let data_offset = 44 + 20 * tags.len() as u32;
	let mut file = Vec::new();
	file.extend_from_slice(b"wOFF");
	file.extend_from_slice(b"\0\x01\0\0");
	file.extend_from_slice(&(data_offset + data.len() as u32).to_be_bytes());
	file.extend_from_slice(&(tags.len() as u16).to_be_bytes());
	file.extend_from_slice(&[0, 0]); // reserved
	file.extend_from_slice(&0u32.to_be_bytes()); // totalSfntSize
	file.extend_from_slice(&[0, 1, 0, 0]); // majorVersion, minorVersion
	file.extend_from_slice(&[0; 20]); // metadata and private data
	for tag in tags {
		file.extend_from_slice(tag);
		file.extend_from_slice(&data_offset.to_be_bytes());
		file.extend_from_slice(&(data.len() as u32).to_be_bytes());
		file.extend_from_slice(&orig_length.to_be_bytes());
		file.extend_from_slice(&0u32.to_be_bytes()); // origChecksum
	}
	file.extend_from_slice(data);
	file
}

#[test]
fn test_woff_table_decompression_bomb_declared_limits() -> TestResult {
	// Excess compression ratio (20 KiB -> 20 MiB = ~1000x > 100x) rejected
	// before zlib runs, at SFNTReader open.
	let bomb = zlib_zeros(20 * 1024 * 1024);
	assert_ttlib_error(
		read(woff(
			(0, 0, 0),
			(0, 0),
			&[(b"glyf", &bomb, 20 * 1024 * 1024)],
			b"",
		)),
		"exceeds maximum compression ratio",
	);

	// Excess absolute size (> WOFF_MAX_DECOMPRESSED_SIZE).
	let huge = (WOFF_MAX_DECOMPRESSED_SIZE + 1) as u32;
	assert_ttlib_error(
		read(woff((0, 0, 0), (0, 0), &[(b"glyf", &bomb, huge)], b"")),
		"exceeds maximum allowed size",
	);

	// Overlapping table offsets: 50 tables pointing to the same ~40 KiB blob,
	// each with a modest 50x per-table ratio, totaling 100 MiB (> 100x file size).
	let mut payload: Vec<u8> = (0..150).flat_map(|_| 0..=255u8).collect();
	payload.resize(2 * 1024 * 1024, 0);
	let chunk = zlib_compress(&payload, 9);
	let tags: Vec<[u8; 4]> = (0..50)
		.map(|i| {
			let tag = format!("t{i:03}");
			tag.as_bytes().try_into().unwrap_or_default()
		})
		.collect();
	assert_ttlib_error(
		SfntReader::new(
			woff_overlapping(&tags, &chunk, 2 * 1024 * 1024),
			SfntReaderOptions::default(),
		),
		"exceeds maximum compression ratio",
	);
	Ok(())
}

#[test]
fn test_woff_metadata_decompression_bomb_lying_header() {
	// zlib's max_length=0 means unbounded; small declared metaOrigLength values.
	let bomb = zlib_zeros(20 * 1024 * 1024);
	for declared_orig in [0, 100] {
		assert_ttlib_error(
			read(woff(
				(44, bomb.len() as u32, declared_orig),
				(0, 0),
				&[],
				&bomb,
			)),
			"unexpected size for decompressed WOFF metadata: exceeds expected",
		);
	}
}

#[test]
fn test_woff_metadata_decompression_bomb_declared_limits() {
	let bomb = zlib_zeros(20 * 1024 * 1024);
	let header = (44, bomb.len() as u32, 20 * 1024 * 1024);
	assert_ttlib_error(
		read(woff(header, (0, 0), &[], &bomb)),
		"exceeds maximum allowed size",
	);

	// Under WOFF_MAX_METADATA_SIZE (5 MiB) but > 100x compression ratio.
	let bomb_5m = zlib_zeros(5 * 1024 * 1024);
	let header = (44, bomb_5m.len() as u32, 5 * 1024 * 1024);
	assert_ttlib_error(
		read(woff(header, (0, 0), &[], &bomb_5m)),
		"exceeds maximum compression ratio",
	);
}

#[test]
fn test_woff_truncated_zlib_stream_raises_TTLibError() -> TestResult {
	let payload = [b'A'; 100];
	let compressed = zlib_compress(&payload, ZLIB_COMPRESSION_LEVEL);
	// Drop the Adler-32 tail.
	let truncated = &compressed[..compressed.len() - 2];
	let font = read(woff((0, 0, 0), (0, 0), &[(b"test", truncated, 100)], b""))?;
	let reader = font.reader().ok_or("no reader")?;
	assert_ttlib_error(
		reader.table_data(Tag::new(b"test")),
		"unexpected end of compressed WOFF table",
	);
	Ok(())
}

/// fontTools reads in bounded chunks; here the file is in memory and nothing is
/// allocated for the declared length.
#[test]
fn test_loadData_huge_length_on_real_file_does_not_preallocate() -> TestResult {
	let mut data = Vec::new();
	data.extend_from_slice(b"\0\x01\0\0");
	data.extend_from_slice(&[0, 1, 0, 16, 0, 0, 0, 0]);
	data.extend_from_slice(b"test");
	data.extend_from_slice(&0u32.to_be_bytes()); // checkSum
	data.extend_from_slice(&0u32.to_be_bytes()); // offset
	data.extend_from_slice(&0xFFFF_FFFFu32.to_be_bytes()); // length
	let reader = SfntReader::new(data, SfntReaderOptions::default())?;
	assert_ttlib_error(
		reader.table_data(Tag::new(b"test")),
		"unexpected end of 'test' table data",
	);
	assert_ttlib_error(
		read(woff((44, 0xFFFF_FFFF, 10), (0, 0), &[], b"short")),
		"unexpected end of WOFF metadata",
	);
	assert_ttlib_error(
		read(woff((0, 0, 0), (44, 0xFFFF_FFFF), &[], b"short")),
		"unexpected end of WOFF private data",
	);
	Ok(())
}

#[test]
fn test_woff_metadata_limit_none_disables_cap() -> TestResult {
	// `max_metadata_size: None` disables the metadata size cap rather than
	// falling back to `max_decompressed_size`.
	let limits = WoffLimits {
		max_metadata_size: None,
		max_decompressed_size: Some(10),
		max_compression_ratio: None,
		..Default::default()
	};
	let meta = b"<metadata>0123456789abcdef</metadata>";
	let compressed = zlib_compress(meta, ZLIB_COMPRESSION_LEVEL);
	let file = woff(
		(44, compressed.len() as u32, meta.len() as u32),
		(0, 0),
		&[],
		&compressed,
	);
	let reader = SfntReader::with_woff_limits(file, SfntReaderOptions::default(), limits)?;
	let flavor_data = reader.flavor_data.as_ref().ok_or("no flavor data")?;
	assert_eq!(flavor_data.meta_data.as_deref(), Some(&meta[..]));
	Ok(())
}
