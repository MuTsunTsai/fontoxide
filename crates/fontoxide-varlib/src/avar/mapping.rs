//! Port of `fontTools.varLib.avar._mapping`: the numerical avar evaluator,
//! an unrounded forward map with its analytic Jacobian.
//!
//! fontTools compiles this module with Cython when it can; the compiled and
//! the pure-Python code keep the same arithmetic order, which this port
//! follows (`_evaluatePython`, `_segment`). The packed, compiled-only scorer
//! (`score`, `scoreBatch`) evaluates the exact forward map, which
//! [`ForwardMapper`](super::forward::ForwardMapper) does here.

use super::least_squares::Matrix;

/// One factor of a region: input axis index, start, peak and end.
pub type Factor = (usize, f64, f64, f64);

/// `_tent`: the tent value and its right derivative (inward at a one-sided
/// peak).
pub fn tent(value: f64, start: f64, peak: f64, end: f64) -> (f64, f64) {
	if value < start || value > end {
		return (0.0, 0.0);
	}
	if value == peak {
		if peak < end {
			return (1.0, -1.0 / (end - peak));
		}
		return (
			1.0,
			if start < peak {
				1.0 / (peak - start)
			} else {
				0.0
			},
		);
	}
	if value == end && end < 1.0 {
		return (0.0, 0.0);
	}
	if value < peak {
		let slope = 1.0 / (peak - start);
		return ((value - start) * slope, slope);
	}
	let slope = -1.0 / (end - peak);
	((value - end) * slope, slope)
}

/// `_segment`: the piecewise-linear segment value and a one-sided derivative,
/// for sorted `items`.
pub fn segment(value: f64, items: &[(f64, f64)]) -> (f64, f64) {
	if items.is_empty() {
		return (value, 1.0);
	}
	let n = items.len();
	let first = items[0].0;
	let last = items[n - 1].0;
	// `bisect_right(keys, value)`.
	let i = items.partition_point(|(k, _)| *k <= value);
	if value < first || value > last || n == 1 {
		let (k, v) = items[if value < first { 0 } else { n - 1 }];
		return (value + v - k, 1.0);
	}
	let i = i.clamp(1, n - 1);
	let (a, va) = items[i - 1];
	let (b, vb) = items[i];
	let slope = (vb - va) / (b - a);
	(va + (value - a) * slope, slope)
}

/// `mapSegments`: the segment values and slopes of each input.
pub fn map_segments(x: &[f64], segments: &[Vec<(f64, f64)>]) -> (Vec<f64>, Vec<f64>) {
	x.iter().zip(segments).map(|(&v, s)| segment(v, s)).unzip()
}

/// `evaluate` (`_evaluatePython`): the values `z + D s(z)` and the Jacobian
/// columns `columns` (all inputs if `None`), scaled by the segment slopes.
///
/// `deltas` has one row per output axis and one column per region.
pub fn evaluate(
	z: &[f64],
	slopes: &[f64],
	deltas: &Matrix,
	supports: &[Vec<Factor>],
	columns: Option<&[usize]>,
) -> (Vec<f64>, Matrix) {
	let all: Vec<usize>;
	let columns = match columns {
		Some(c) => c,
		None => {
			all = (0..z.len()).collect();
			&all
		}
	};
	let position = |i: usize| columns.iter().position(|&c| c == i);
	let mut values = z.to_vec();
	let mut jac = Matrix::zeros(z.len(), columns.len());
	for (j, &i) in columns.iter().enumerate() {
		*jac.at(i, j) = 1.0;
	}
	for (r, support) in supports.iter().enumerate() {
		let factors: Vec<(f64, f64)> = support
			.iter()
			.map(|&(i, a, p, b)| tent(z[i], a, p, b))
			.collect();
		let mut scalar = 1.0;
		for (v, _) in &factors {
			scalar *= v;
		}
		let mut gradient = vec![0.0; columns.len()];
		for (j, &(i, _, _, _)) in support.iter().enumerate() {
			let Some(pos) = position(i) else {
				continue;
			};
			let mut product = 1.0;
			for (k, (v, _)) in factors.iter().enumerate() {
				if k != j {
					product *= v;
				}
			}
			gradient[pos] = factors[j].1 * product;
		}
		for (out, value) in values.iter_mut().enumerate() {
			let delta = deltas.get(out, r);
			for (c, g) in gradient.iter().enumerate() {
				*jac.at(out, c) += delta * g;
			}
			*value += delta * scalar;
		}
	}
	for out in 0..z.len() {
		for (c, &i) in columns.iter().enumerate() {
			*jac.at(out, c) *= slopes[i];
		}
	}
	(values, jac)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn segments() {
		let items = [
			(-1.0, -1.0),
			(0.0, 0.0),
			(0.25, 0.5),
			(0.5, 0.5),
			(1.0, 1.0),
		];
		assert_eq!(segment(0.125, &items), (0.25, 2.0));
		assert_eq!(segment(0.25, &items), (0.5, 0.0));
		assert_eq!(segment(2.0, &items), (2.0, 1.0));
		assert_eq!(segment(0.3, &[(0.0, 0.125)]), (0.425, 1.0));
	}

	#[test]
	fn shared_tent_boundary() {
		// `test_jacobian_at_shared_tent_boundary`.
		let deltas = Matrix {
			rows: 1,
			cols: 2,
			data: vec![-0.25, 0.25],
		};
		let supports = vec![vec![(0, -1.0, -1.0, 0.0)], vec![(0, 0.0, 1.0, 1.0)]];
		let (_, jac) = evaluate(&[0.0], &[1.0], &deltas, &supports, None);
		assert_eq!(jac.data, vec![1.25]);
	}
}
