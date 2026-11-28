//! The SciPy routine that `fontTools.varLib.interpolatable` uses when SciPy
//! is installed, ported so that its results, ties included, are the same:
//! `scipy.optimize.linear_sum_assignment` (`rectangular_lsap.cpp`, the
//! shortest augmenting path algorithm of Crouse).

use super::{InterpolatableError, Result};

/// `scipy.optimize.linear_sum_assignment(cost)` for a square matrix: the column
/// assigned to each row, with the minimum total cost.
///
/// The ties are broken as in SciPy (`rectangular_lsap.cpp`): the columns are
/// scanned from the last one, and among columns of equal reduced cost one that
/// ends an augmenting path is preferred.
pub fn linear_sum_assignment(cost: &[Vec<f64>]) -> Result<Vec<usize>> {
	let nr = cost.len();
	if nr == 0 {
		return Ok(Vec::new());
	}
	let nc = cost[0].len();
	if cost.iter().any(|row| row.len() != nc) {
		return Err(InterpolatableError::Value(
			"setting an array element with a sequence. The requested array has an inhomogeneous shape after 1 dimensions.".into(),
		));
	}
	if nc != nr {
		// fontTools only asks for square matrices; SciPy would transpose a tall
		// one, and its result would fail fontTools' assertion anyway.
		return Err(InterpolatableError::Assertion(
			"linear_sum_assignment of a non-square matrix".into(),
		));
	}
	if cost
		.iter()
		.flatten()
		.any(|&c| c.is_nan() || c == f64::NEG_INFINITY)
	{
		return Err(InterpolatableError::Value(
			"matrix contains invalid numeric entries".into(),
		));
	}

	let mut u = vec![0.0f64; nr];
	let mut v = vec![0.0f64; nc];
	let mut shortest_path_costs = vec![0.0f64; nc];
	let mut path = vec![usize::MAX; nc];
	let mut col4row = vec![usize::MAX; nr];
	let mut row4col = vec![usize::MAX; nc];
	let mut sr = vec![false; nr];
	let mut sc = vec![false; nc];
	let mut remaining = vec![0usize; nc];

	for cur_row in 0..nr {
		// `augmenting_path`.
		let mut min_val = 0.0f64;
		let mut num_remaining = nc;
		for (it, r) in remaining.iter_mut().enumerate() {
			// Filling this up in reverse order ensures that the solution of a
			// constant cost matrix is the identity matrix.
			*r = nc - it - 1;
		}
		sr.fill(false);
		sc.fill(false);
		shortest_path_costs.fill(f64::INFINITY);

		let mut i = cur_row;
		let sink;
		loop {
			let mut index = usize::MAX;
			let mut lowest = f64::INFINITY;
			sr[i] = true;
			for (it, &j) in remaining.iter().enumerate().take(num_remaining) {
				let r = min_val + cost[i][j] - u[i] - v[j];
				if r < shortest_path_costs[j] {
					path[j] = i;
					shortest_path_costs[j] = r;
				}
				// When multiple nodes have the minimum cost, we select one which
				// gives us a new sink node.
				if shortest_path_costs[j] < lowest
					|| (shortest_path_costs[j] == lowest && row4col[j] == usize::MAX)
				{
					lowest = shortest_path_costs[j];
					index = it;
				}
			}
			min_val = lowest;
			if min_val == f64::INFINITY || index == usize::MAX {
				return Err(InterpolatableError::Value(
					"cost matrix is infeasible".into(),
				));
			}
			let j = remaining[index];
			sc[j] = true;
			num_remaining -= 1;
			remaining[index] = remaining[num_remaining];
			if row4col[j] == usize::MAX {
				sink = j;
				break;
			}
			i = row4col[j];
		}

		// Update the dual variables.
		u[cur_row] += min_val;
		for i in 0..nr {
			if sr[i] && i != cur_row {
				u[i] += min_val - shortest_path_costs[col4row[i]];
			}
		}
		for j in 0..nc {
			if sc[j] {
				v[j] -= min_val - shortest_path_costs[j];
			}
		}

		// Augment the previous solution.
		let mut j = sink;
		loop {
			let i = path[j];
			row4col[j] = i;
			std::mem::swap(&mut col4row[i], &mut j);
			if i == cur_row {
				break;
			}
		}
	}
	Ok(col4row)
}
