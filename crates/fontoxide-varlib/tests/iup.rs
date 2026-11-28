//! `Tests/varLib/iup_test.py` (the tests not ported in `src/iup.rs`).

use std::collections::BTreeSet;

use fontoxide_varlib::iup::{
	iup_contour, iup_contour_bound_forced_set, iup_contour_optimize, iup_contour_optimize_dp,
};

type Case = (
	&'static [(f64, f64)],
	&'static [(f64, f64)],
	&'static [usize],
);

/// `IupTest.test_forced_set`.
#[test]
fn iup_test_test_forced_set() {
	let cases: &[Case] = &[
		(&[(0.0, 0.0)], &[(1.0, 2.0)], &[]),
		(
			&[(0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
			&[(1.0, 2.0), (3.0, 2.0), (2.0, 3.0)],
			&[],
		),
		(
			&[(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)],
			&[(0.0, 0.0), (2.0, 0.0), (2.0, 2.0), (0.0, 2.0)],
			&[],
		),
		(
			&[
				(-1.0, 0.0),
				(-1.0, 0.0),
				(-1.0, 0.0),
				(-1.0, 0.0),
				(-1.0, 0.0),
				(0.0, 0.0),
				(0.0, 0.0),
				(0.0, 0.0),
				(0.0, 0.0),
				(0.0, 0.0),
				(0.0, 0.0),
				(-1.0, 0.0),
			],
			&[
				(-35.0, -152.0),
				(-86.0, -101.0),
				(-50.0, -65.0),
				(0.0, -116.0),
				(51.0, -65.0),
				(86.0, -99.0),
				(35.0, -151.0),
				(87.0, -202.0),
				(51.0, -238.0),
				(-1.0, -187.0),
				(-53.0, -239.0),
				(-88.0, -205.0),
			],
			&[11],
		),
		(
			&[
				(0.0, 0.0),
				(1.0, 0.0),
				(2.0, 0.0),
				(2.0, 0.0),
				(0.0, 0.0),
				(1.0, 0.0),
				(3.0, 0.0),
				(3.0, 0.0),
				(2.0, 0.0),
				(2.0, 0.0),
				(0.0, 0.0),
				(0.0, 0.0),
				(-1.0, 0.0),
				(-1.0, 0.0),
				(-1.0, 0.0),
				(-3.0, 0.0),
				(-1.0, 0.0),
				(0.0, 0.0),
				(0.0, 0.0),
				(-2.0, 0.0),
				(-2.0, 0.0),
				(-1.0, 0.0),
				(-1.0, 0.0),
				(-1.0, 0.0),
				(-4.0, 0.0),
			],
			&[
				(330.0, 65.0),
				(401.0, 65.0),
				(499.0, 117.0),
				(549.0, 225.0),
				(549.0, 308.0),
				(549.0, 422.0),
				(549.0, 500.0),
				(497.0, 600.0),
				(397.0, 648.0),
				(324.0, 648.0),
				(271.0, 648.0),
				(200.0, 620.0),
				(165.0, 570.0),
				(165.0, 536.0),
				(165.0, 473.0),
				(252.0, 407.0),
				(355.0, 407.0),
				(396.0, 407.0),
				(396.0, 333.0),
				(354.0, 333.0),
				(249.0, 333.0),
				(141.0, 268.0),
				(141.0, 203.0),
				(141.0, 131.0),
				(247.0, 65.0),
			],
			&[5, 15, 24],
		),
	];
	for (deltas, coords, forced) in cases {
		let f = iup_contour_bound_forced_set(deltas, coords, 0.0);
		assert_eq!(f, forced.iter().copied().collect::<BTreeSet<usize>>());
		let (chain1, costs1) = iup_contour_optimize_dp(deltas, coords, &f, 0.0);
		let (chain2, costs2) = iup_contour_optimize_dp(deltas, coords, &BTreeSet::new(), 0.0);
		assert_eq!(chain1, chain2);
		assert_eq!(costs1, costs2);
	}
}

type Point = (f64, f64);

/// `otRound`.
fn ot_round(v: f64) -> f64 {
	(v + 0.5).floor()
}

/// `iup.iup_contour_optimize`, with the left-out deltas as `None`.
fn optimize(deltas: &[Point], coords: &[Point], tolerance: f64) -> Vec<Option<Point>> {
	let keep = iup_contour_optimize(deltas, coords, tolerance).expect("an optimization");
	deltas
		.iter()
		.zip(keep)
		.map(|(&d, k)| k.then_some(d))
		.collect()
}

/// The deltas as they are encoded: rounded.
fn encode(optimized: &[Option<Point>]) -> Vec<Option<Point>> {
	optimized
		.iter()
		.map(|d| d.map(|(x, y)| (ot_round(x), ot_round(y))))
		.collect()
}

fn contour(deltas: &[Option<Point>], coords: &[Point]) -> Vec<Point> {
	iup_contour(deltas, coords).expect("an interpolation")
}

/// Whether the inferred deltas are within `tolerance` of the expected ones.
fn within(expected: &[Point], inferred: &[Point], tolerance: f64) -> bool {
	expected
		.iter()
		.zip(inferred)
		.all(|(&(x, y), &(p, q))| (x - p).hypot(y - q) <= tolerance)
}

fn rotate<T: Clone>(v: &[T], rotation: usize) -> Vec<T> {
	[&v[rotation..], &v[..rotation]].concat()
}

/// `IupTest.test_optimize_preserves_rounded_deltas`.
#[test]
fn iup_test_test_optimize_preserves_rounded_deltas() {
	for delta in [1.0, -2.0] {
		let coords = [(0.0, 0.0), (0.125, 10.0), (0.25, 20.0)];
		let deltas = [(delta, 0.0), (delta + 0.5, 0.0), (delta + 1.0, 0.0)];
		let encoded = encode(&optimize(&deltas, &coords, 0.0));
		assert_eq!(
			contour(&encoded, &[(0.0, 0.0), (0.0, 10.0), (0.0, 20.0)]),
			[
				(delta, 0.0),
				(ot_round(delta + 0.5), 0.0),
				(delta + 1.0, 0.0)
			],
			"{delta}"
		);
	}
}

/// `IupTest.test_interpolate_fractional_reference_deltas`.
#[test]
fn iup_test_test_interpolate_fractional_reference_deltas() {
	for (left, right) in [(1.5, 2.0), (-1.5, -1.0)] {
		let result = contour(
			&[Some((left, 0.0)), None, Some((right, 0.0))],
			&[(0.0, 0.0), (0.0, 10.0), (0.0, 20.0)],
		);
		assert_eq!(result, [(left, 0.0), (0.0, 0.0), (right, 0.0)]);
	}
}

/// `IupTest.test_interpolate_fractional_coordinates`.
#[test]
fn iup_test_test_interpolate_fractional_coordinates() {
	for rotation in 0..3 {
		let coords = rotate(&[(0.0, 0.0), (0.125, 10.0), (0.25, 20.0)], rotation);
		let deltas = rotate(&[Some((1.0, 0.0)), None, Some((2.0, 0.0))], rotation);
		let expected = rotate(&[(1.0, 0.0), (1.5, 0.0), (2.0, 0.0)], rotation);
		assert_eq!(contour(&deltas, &coords), expected, "{rotation}");
	}
}

/// `IupTest.test_optimize_equal_rounded_deltas`.
#[test]
fn iup_test_test_optimize_equal_rounded_deltas() {
	for tolerance in [0.0, 0.03] {
		let coords = [(0.0, 0.0), (0.0, 10.0), (0.0, 20.0)];
		let deltas = [(1.01, 0.0), (1.02, 0.0), (1.03, 0.0)];
		let optimized = optimize(&deltas, &coords, tolerance);
		assert!(within(&deltas, &contour(&optimized, &coords), tolerance));
		assert_eq!(
			contour(&encode(&optimized), &coords),
			[(1.0, 0.0), (1.0, 0.0), (1.0, 0.0)],
			"{tolerance}"
		);
	}
}

/// The checks of `test_optimize_preserves_rounded_interpolation` and
/// `test_optimize_fractional_contours`.
fn check_rounded(deltas: &[Point], coords: &[Point], tolerance: f64, optimized: &[Option<Point>]) {
	assert!(within(deltas, &contour(optimized, coords), tolerance));
	let round = |points: &[Point]| -> Vec<Point> {
		points
			.iter()
			.map(|&(x, y)| (ot_round(x), ot_round(y)))
			.collect()
	};
	let inferred = contour(&encode(optimized), &round(coords));
	assert!(
		within(&round(deltas), &inferred, tolerance),
		"{deltas:?} {coords:?} {tolerance}"
	);
}

/// `IupTest.test_optimize_preserves_rounded_interpolation`.
#[test]
fn iup_test_test_optimize_preserves_rounded_interpolation() {
	for rotation in 0..4 {
		for tolerance in [0.0, 0.25] {
			let coords = rotate(
				&[(-0.625, 0.0), (-0.25, 10.0), (0.5, 20.0), (-0.5, 70.0)],
				rotation,
			);
			let deltas = rotate(
				&[(-0.375, 0.0), (-0.625, 0.0), (-1.125, 0.0), (-0.375, 0.0)],
				rotation,
			);
			let optimized = optimize(&deltas, &coords, tolerance);
			check_rounded(&deltas, &coords, tolerance, &optimized);
		}
	}
}

/// `IupTest.test_optimize_zero_checks_rounded_deltas`.
#[test]
fn iup_test_test_optimize_zero_checks_rounded_deltas() {
	for delta in [(0.5, 0.0), (0.0, 0.5), (0.4, 0.4), (-0.5, 0.0)] {
		let coords = [(0.0, 0.0), (10.0, 10.0), (20.0, 0.0)];
		let deltas = [delta; 3];
		let optimized = optimize(&deltas, &coords, 0.5);
		assert!(within(&deltas, &contour(&optimized, &coords), 0.5));
		assert_eq!(
			contour(&encode(&optimized), &coords),
			[(ot_round(delta.0), ot_round(delta.1)); 3],
			"{delta:?}"
		);
	}
}

/// Python's `random.Random`, for `randrange` with small ranges.
struct Random {
	state: [u32; 624],
	index: usize,
}

impl Random {
	/// `random.Random(seed)`, for a seed below 2 ** 32.
	fn new(seed: u32) -> Self {
		let mut state = [0u32; 624];
		// init_genrand(19650218)
		state[0] = 19650218;
		for i in 1..624 {
			state[i] = 1812433253u32
				.wrapping_mul(state[i - 1] ^ (state[i - 1] >> 30))
				.wrapping_add(i as u32);
		}
		// init_by_array([seed])
		let (mut i, mut j) = (1, 0);
		for _ in 0..624 {
			state[i] = (state[i] ^ (state[i - 1] ^ (state[i - 1] >> 30)).wrapping_mul(1664525))
				.wrapping_add(seed)
				.wrapping_add(j);
			i += 1;
			j = 0;
			if i >= 624 {
				state[0] = state[623];
				i = 1;
			}
		}
		for _ in 0..623 {
			state[i] = (state[i] ^ (state[i - 1] ^ (state[i - 1] >> 30)).wrapping_mul(1566083941))
				.wrapping_sub(i as u32);
			i += 1;
			if i >= 624 {
				state[0] = state[623];
				i = 1;
			}
		}
		state[0] = 0x8000_0000;
		Random { state, index: 624 }
	}

	fn genrand(&mut self) -> u32 {
		if self.index >= 624 {
			for k in 0..624 {
				let y = (self.state[k] & 0x8000_0000) | (self.state[(k + 1) % 624] & 0x7FFF_FFFF);
				self.state[k] = self.state[(k + 397) % 624]
					^ (y >> 1)
					^ if y & 1 != 0 { 0x9908_B0DF } else { 0 };
			}
			self.index = 0;
		}
		let mut y = self.state[self.index];
		self.index += 1;
		y ^= y >> 11;
		y ^= (y << 7) & 0x9D2C_5680;
		y ^= (y << 15) & 0xEFC6_0000;
		y ^ (y >> 18)
	}

	/// `randrange(start, stop)`, for a small range (`_randbelow`).
	fn randrange(&mut self, start: i64, stop: i64) -> i64 {
		let n = (stop - start) as u32;
		let k = 32 - n.leading_zeros();
		loop {
			let r = self.genrand() >> (32 - k);
			if r < n {
				return start + i64::from(r);
			}
		}
	}

	/// A point with coordinates `randrange(-16, 17) / 8`.
	fn point(&mut self) -> Point {
		let x = self.randrange(-16, 17) as f64 / 8.0;
		let y = self.randrange(-16, 17) as f64 / 8.0;
		(x, y)
	}
}

/// `IupTest.test_optimize_fractional_contours`, also checking that the kept
/// deltas are those of fontTools (`tests/data/iup/fractional_contours.txt`,
/// generated by `tools/reference/iup_fixtures.py`).
#[test]
fn iup_test_test_optimize_fractional_contours() {
	let fixture = include_str!("data/iup/fractional_contours.txt");
	let mut expected = fixture.lines();
	for (label, tolerance) in [("0", 0.0), ("0.5", 0.5), ("1", 1.0)] {
		let mut randomizer = Random::new(3636);
		for index in 0..200 {
			let count = randomizer.randrange(1, 10) as usize;
			let coords: Vec<Point> = (0..count).map(|_| randomizer.point()).collect();
			let mut deltas: Vec<Point> = (0..count).map(|_| randomizer.point()).collect();
			if index % 5 == 0 {
				deltas = vec![deltas[0]; count];
			}
			let optimized = optimize(&deltas, &coords, tolerance);
			for (d, original) in optimized.iter().zip(&deltas) {
				assert!(d.is_none_or(|d| d == *original));
			}
			let kept: String = optimized
				.iter()
				.map(|d| if d.is_some() { '1' } else { '0' })
				.collect();
			let line = format!("{label} {index} {kept}");
			assert_eq!(Some(line.as_str()), expected.next());
			check_rounded(&deltas, &coords, tolerance, &optimized);
		}
	}
	assert_eq!(expected.next(), None);
}
