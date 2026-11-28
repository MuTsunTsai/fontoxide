//! The parts of SciPy that `fontTools.varLib.avar.reverse` calls:
//! `scipy.optimize.least_squares` with the options it passes (method `"trf"`
//! with finite bounds, `tr_solver="exact"`, linear loss, `x_scale=1`), ported
//! from `scipy/optimize/_lsq/{least_squares,trf,common}.py` of SciPy 1.18.
//!
//! The algorithm, its iteration and its tolerances are SciPy's. The linear
//! algebra is not bit-identical: SciPy calls LAPACK (`gesdd`) for the singular
//! value decomposition and BLAS for dot products, whose results depend on the
//! library build; here the decomposition is a one-sided Jacobi SVD and dot
//! products are summed in order. The solutions agree to the solver tolerance,
//! not to the last bit.

use fontoxide_ttlib::Error;

use crate::errors::Result;

const EPS: f64 = f64::EPSILON;

/// A dense row-major matrix.
#[derive(Debug, Clone, PartialEq)]
pub struct Matrix {
	/// The number of rows.
	pub rows: usize,
	/// The number of columns.
	pub cols: usize,
	/// The entries, row by row.
	pub data: Vec<f64>,
}

impl Matrix {
	/// A matrix of zeros.
	pub fn zeros(rows: usize, cols: usize) -> Self {
		Matrix {
			rows,
			cols,
			data: vec![0.0; rows * cols],
		}
	}

	/// The entry at row `i`, column `j`.
	pub fn get(&self, i: usize, j: usize) -> f64 {
		self.data[i * self.cols + j]
	}

	/// A mutable reference to the entry at row `i`, column `j`.
	pub fn at(&mut self, i: usize, j: usize) -> &mut f64 {
		&mut self.data[i * self.cols + j]
	}

	/// `J.dot(s)`.
	fn dot_vec(&self, s: &[f64]) -> Vec<f64> {
		(0..self.rows)
			.map(|i| dot(&self.data[i * self.cols..(i + 1) * self.cols], s))
			.collect()
	}

	/// `J.T.dot(f)`.
	fn t_dot_vec(&self, f: &[f64]) -> Vec<f64> {
		(0..self.cols)
			.map(|j| {
				let mut sum = 0.0;
				for (i, fi) in f.iter().enumerate() {
					sum += self.get(i, j) * fi;
				}
				sum
			})
			.collect()
	}
}

/// `np.dot(a, b)` of two vectors.
pub fn dot(a: &[f64], b: &[f64]) -> f64 {
	let mut sum = 0.0;
	for (x, y) in a.iter().zip(b) {
		sum += x * y;
	}
	sum
}

/// `np.sum(a)` of a vector: the first element plus NumPy's pairwise sum of the
/// others.
pub fn sum(a: &[f64]) -> f64 {
	fn pairwise(a: &[f64]) -> f64 {
		let n = a.len();
		if n < 8 {
			let mut res = 0.0;
			for v in a {
				res += v;
			}
			res
		} else if n <= 128 {
			let mut r = [0.0; 8];
			r.copy_from_slice(&a[..8]);
			let mut i = 8;
			while i < n - n % 8 {
				for (j, r) in r.iter_mut().enumerate() {
					*r += a[i + j];
				}
				i += 8;
			}
			let mut res = ((r[0] + r[1]) + (r[2] + r[3])) + ((r[4] + r[5]) + (r[6] + r[7]));
			for v in &a[i..] {
				res += v;
			}
			res
		} else {
			let mut n2 = n / 2;
			n2 -= n2 % 8;
			pairwise(&a[..n2]) + pairwise(&a[n2..])
		}
	}
	match a.split_first() {
		None => 0.0,
		Some((first, rest)) => first + pairwise(rest),
	}
}

/// `np.linalg.norm(a)`.
pub fn norm(a: &[f64]) -> f64 {
	dot(a, a).sqrt()
}

/// `np.argmin`: the first NaN, or else the first minimum.
fn argmin(values: &[f64]) -> usize {
	if let Some(i) = values.iter().position(|v| v.is_nan()) {
		return i;
	}
	let mut best = 0;
	for (i, v) in values.iter().enumerate() {
		if *v < values[best] {
			best = i;
		}
	}
	best
}

/// The thin singular value decomposition of an `r x n` matrix with `r >= n`:
/// `U` (`r x n`), the singular values in decreasing order, and `V` (`n x n`,
/// not transposed).
fn svd(a: &Matrix) -> (Matrix, Vec<f64>, Matrix) {
	let (r, n) = (a.rows, a.cols);
	let mut u = a.clone();
	let mut v = Matrix::zeros(n, n);
	for i in 0..n {
		*v.at(i, i) = 1.0;
	}
	for _ in 0..80 {
		let mut rotated = false;
		for p in 0..n {
			for q in p + 1..n {
				let (mut alpha, mut beta, mut gamma) = (0.0, 0.0, 0.0);
				for k in 0..r {
					let (up, uq) = (u.get(k, p), u.get(k, q));
					alpha += up * up;
					beta += uq * uq;
					gamma += up * uq;
				}
				if gamma == 0.0 || gamma.abs() <= EPS * (alpha * beta).sqrt() {
					continue;
				}
				rotated = true;
				let zeta = (beta - alpha) / (2.0 * gamma);
				let t = zeta.signum() / (zeta.abs() + (1.0 + zeta * zeta).sqrt());
				let c = 1.0 / (1.0 + t * t).sqrt();
				let s = c * t;
				for k in 0..r {
					let (up, uq) = (u.get(k, p), u.get(k, q));
					*u.at(k, p) = c * up - s * uq;
					*u.at(k, q) = s * up + c * uq;
				}
				for k in 0..n {
					let (vp, vq) = (v.get(k, p), v.get(k, q));
					*v.at(k, p) = c * vp - s * vq;
					*v.at(k, q) = s * vp + c * vq;
				}
			}
		}
		if !rotated {
			break;
		}
	}
	let mut sigma: Vec<f64> = (0..n)
		.map(|j| {
			let mut sum = 0.0;
			for k in 0..r {
				sum += u.get(k, j) * u.get(k, j);
			}
			sum.sqrt()
		})
		.collect();
	for (j, &s) in sigma.iter().enumerate() {
		for k in 0..r {
			let value = if s > 0.0 { u.get(k, j) / s } else { 0.0 };
			*u.at(k, j) = value;
		}
	}
	let mut order: Vec<usize> = (0..n).collect();
	order.sort_by(|&i, &j| sigma[j].total_cmp(&sigma[i]));
	let mut u_sorted = Matrix::zeros(r, n);
	let mut v_sorted = Matrix::zeros(n, n);
	for (new, &old) in order.iter().enumerate() {
		for k in 0..r {
			*u_sorted.at(k, new) = u.get(k, old);
		}
		for k in 0..n {
			*v_sorted.at(k, new) = v.get(k, old);
		}
	}
	sigma = order.iter().map(|&i| sigma[i]).collect();
	(u_sorted, sigma, v_sorted)
}

/// `intersect_trust_region`.
fn intersect_trust_region(x: &[f64], s: &[f64], delta: f64) -> Result<(f64, f64)> {
	let a = dot(s, s);
	if a == 0.0 {
		return Err(Error::value("`s` is zero.").into());
	}
	let b = dot(x, s);
	let c = dot(x, x) - delta * delta;
	if c > 0.0 {
		return Err(Error::value("`x` is not within the trust region.").into());
	}
	let d = (b * b - a * c).sqrt();
	let q = -(b + d.copysign(b));
	let t1 = q / a;
	let t2 = c / q;
	Ok(if t1 < t2 { (t1, t2) } else { (t2, t1) })
}

/// `solve_lsq_trust_region`: the step and the Levenberg-Marquardt parameter.
#[allow(clippy::too_many_arguments)]
fn solve_lsq_trust_region(
	n: usize,
	m: usize,
	uf: &[f64],
	s: &[f64],
	v: &Matrix,
	delta: f64,
	initial_alpha: f64,
) -> (Vec<f64>, f64) {
	let phi_and_derivative = |alpha: f64, suf: &[f64]| {
		let denom: Vec<f64> = s.iter().map(|s| s * s + alpha).collect();
		let ratio: Vec<f64> = suf.iter().zip(&denom).map(|(a, b)| a / b).collect();
		let p_norm = norm(&ratio);
		let phi = p_norm - delta;
		let terms: Vec<f64> = suf
			.iter()
			.zip(&denom)
			.map(|(a, d)| a * a / d.powf(3.0))
			.collect();
		(phi, -sum(&terms) / p_norm)
	};
	let suf: Vec<f64> = s.iter().zip(uf).map(|(s, u)| s * u).collect();
	let full_rank = if m >= n {
		let threshold = EPS * m as f64 * s[0];
		s[n - 1] > threshold
	} else {
		false
	};
	let v_dot = |w: &[f64]| -> Vec<f64> { v.dot_vec(w) };
	if full_rank {
		let w: Vec<f64> = uf.iter().zip(s).map(|(u, s)| u / s).collect();
		let p: Vec<f64> = v_dot(&w).iter().map(|x| -x).collect();
		if norm(&p) <= delta {
			return (p, 0.0);
		}
	}
	let mut alpha_upper = norm(&suf) / delta;
	let mut alpha_lower = if full_rank {
		let (phi, phi_prime) = phi_and_derivative(0.0, &suf);
		-phi / phi_prime
	} else {
		0.0
	};
	let mut alpha = if !full_rank && initial_alpha == 0.0 {
		(0.001 * alpha_upper).max((alpha_lower * alpha_upper).powf(0.5))
	} else {
		initial_alpha
	};
	for _ in 0..10 {
		if alpha < alpha_lower || alpha > alpha_upper {
			alpha = (0.001 * alpha_upper).max((alpha_lower * alpha_upper).powf(0.5));
		}
		let (phi, phi_prime) = phi_and_derivative(alpha, &suf);
		if phi < 0.0 {
			alpha_upper = alpha;
		}
		let ratio = phi / phi_prime;
		alpha_lower = alpha_lower.max(alpha - ratio);
		alpha -= (phi + delta) * ratio / delta;
		if phi.abs() < 0.01 * delta {
			break;
		}
	}
	let w: Vec<f64> = suf
		.iter()
		.zip(s)
		.map(|(u, s)| u / (s * s + alpha))
		.collect();
	let mut p: Vec<f64> = v_dot(&w).iter().map(|x| -x).collect();
	let scale = delta / norm(&p);
	for x in &mut p {
		*x *= scale;
	}
	(p, alpha)
}

/// `update_tr_radius`: the new radius and the reduction ratio.
fn update_tr_radius(
	delta: f64,
	actual_reduction: f64,
	predicted_reduction: f64,
	step_norm: f64,
	bound_hit: bool,
) -> (f64, f64) {
	let ratio = if predicted_reduction > 0.0 {
		actual_reduction / predicted_reduction
	} else if predicted_reduction == actual_reduction && actual_reduction == 0.0 {
		1.0
	} else {
		0.0
	};
	let delta = if ratio < 0.25 {
		0.25 * step_norm
	} else if ratio > 0.75 && bound_hit {
		delta * 2.0
	} else {
		delta
	};
	(delta, ratio)
}

/// `build_quadratic_1d` with `diag`, and optionally `s0`: `(a, b, c)`.
fn build_quadratic_1d(
	j: &Matrix,
	g: &[f64],
	s: &[f64],
	diag: &[f64],
	s0: Option<&[f64]>,
) -> (f64, f64, f64) {
	let v = j.dot_vec(s);
	let mut a = dot(&v, &v);
	let sd: Vec<f64> = s.iter().zip(diag).map(|(s, d)| s * d).collect();
	a += dot(&sd, s);
	a *= 0.5;
	let mut b = dot(g, s);
	let mut c = 0.0;
	if let Some(s0) = s0 {
		let u = j.dot_vec(s0);
		b += dot(&u, &v);
		c = 0.5 * dot(&u, &u) + dot(g, s0);
		let s0d: Vec<f64> = s0.iter().zip(diag).map(|(s, d)| s * d).collect();
		b += dot(&s0d, s);
		c += 0.5 * dot(&s0d, s0);
	}
	(a, b, c)
}

/// `minimize_quadratic_1d`: the argument and the value of the minimum of
/// `a*t^2 + b*t + c` on `[lb, ub]`.
fn minimize_quadratic_1d(a: f64, b: f64, lb: f64, ub: f64, c: f64) -> (f64, f64) {
	let mut t = vec![lb, ub];
	if a != 0.0 {
		let extremum = -0.5 * b / a;
		if lb < extremum && extremum < ub {
			t.push(extremum);
		}
	}
	let y: Vec<f64> = t.iter().map(|t| t * (a * t + b) + c).collect();
	let i = argmin(&y);
	(t[i], y[i])
}

/// `evaluate_quadratic` of a vector, with `diag`.
fn evaluate_quadratic(j: &Matrix, g: &[f64], s: &[f64], diag: &[f64]) -> f64 {
	let js = j.dot_vec(s);
	let mut q = dot(&js, &js);
	let sd: Vec<f64> = s.iter().zip(diag).map(|(s, d)| s * d).collect();
	q += dot(&sd, s);
	let l = dot(s, g);
	0.5 * q + l
}

/// `in_bounds`.
fn in_bounds(x: &[f64], lb: &[f64], ub: &[f64]) -> bool {
	x.iter()
		.zip(lb.iter().zip(ub))
		.all(|(x, (lb, ub))| x >= lb && x <= ub)
}

/// `step_size_to_bound`: the step to the nearest bound, and which bounds it
/// hits (with the sign of the step).
fn step_size_to_bound(x: &[f64], s: &[f64], lb: &[f64], ub: &[f64]) -> (f64, Vec<i32>) {
	let steps: Vec<f64> = (0..x.len())
		.map(|i| {
			if s[i] != 0.0 {
				((lb[i] - x[i]) / s[i]).max((ub[i] - x[i]) / s[i])
			} else {
				f64::INFINITY
			}
		})
		.collect();
	let min_step = steps.iter().copied().fold(f64::INFINITY, |a, b| {
		if a.is_nan() || b.is_nan() {
			f64::NAN
		} else {
			a.min(b)
		}
	});
	let hits = steps
		.iter()
		.zip(s)
		.map(|(step, s)| {
			if *step == min_step {
				if *s > 0.0 {
					1
				} else if *s < 0.0 {
					-1
				} else {
					0
				}
			} else {
				0
			}
		})
		.collect();
	(min_step, hits)
}

/// `find_active_constraints`.
fn find_active_constraints(x: &[f64], lb: &[f64], ub: &[f64], rtol: f64) -> Vec<i32> {
	let mut active = vec![0; x.len()];
	for i in 0..x.len() {
		if rtol == 0.0 {
			if x[i] <= lb[i] {
				active[i] = -1;
			}
			if x[i] >= ub[i] {
				active[i] = 1;
			}
			continue;
		}
		let lower_dist = x[i] - lb[i];
		let upper_dist = ub[i] - x[i];
		let lower_threshold = rtol * lb[i].abs().max(1.0);
		let upper_threshold = rtol * ub[i].abs().max(1.0);
		if lb[i].is_finite() && lower_dist <= upper_dist.min(lower_threshold) {
			active[i] = -1;
		}
		if ub[i].is_finite() && upper_dist <= lower_dist.min(upper_threshold) {
			active[i] = 1;
		}
	}
	active
}

/// `np.nextafter`.
fn next_after(x: f64, toward: f64) -> f64 {
	if x.is_nan() || toward.is_nan() {
		return f64::NAN;
	}
	if x == toward {
		return toward;
	}
	if x == 0.0 {
		let tiny = f64::from_bits(1);
		return if toward > 0.0 { tiny } else { -tiny };
	}
	let bits = x.to_bits();
	let up = (toward > x) == (x > 0.0);
	f64::from_bits(if up { bits + 1 } else { bits - 1 })
}

/// `make_strictly_feasible`.
fn make_strictly_feasible(x: &[f64], lb: &[f64], ub: &[f64], rstep: f64) -> Vec<f64> {
	let mut x_new = x.to_vec();
	let active = find_active_constraints(x, lb, ub, rstep);
	for i in 0..x.len() {
		if rstep == 0.0 {
			if active[i] == -1 {
				x_new[i] = next_after(lb[i], ub[i]);
			} else if active[i] == 1 {
				x_new[i] = next_after(ub[i], lb[i]);
			}
		} else if active[i] == -1 {
			x_new[i] = lb[i] + rstep * lb[i].abs().max(1.0);
		} else if active[i] == 1 {
			x_new[i] = ub[i] - rstep * ub[i].abs().max(1.0);
		}
	}
	for i in 0..x.len() {
		if x_new[i] < lb[i] || x_new[i] > ub[i] {
			x_new[i] = 0.5 * (lb[i] + ub[i]);
		}
	}
	x_new
}

/// `CL_scaling_vector`.
fn cl_scaling_vector(x: &[f64], g: &[f64], lb: &[f64], ub: &[f64]) -> (Vec<f64>, Vec<f64>) {
	let mut v = vec![1.0; x.len()];
	let mut dv = vec![0.0; x.len()];
	for i in 0..x.len() {
		if g[i] < 0.0 && ub[i].is_finite() {
			v[i] = ub[i] - x[i];
			dv[i] = -1.0;
		}
		if g[i] > 0.0 && lb[i].is_finite() {
			v[i] = x[i] - lb[i];
			dv[i] = 1.0;
		}
	}
	(v, dv)
}

/// `check_termination`.
fn check_termination(
	df: f64,
	f: f64,
	dx_norm: f64,
	x_norm: f64,
	ratio: f64,
	ftol: f64,
	xtol: f64,
) -> Option<i32> {
	let ftol_satisfied = df < ftol * f && ratio > 0.25;
	let xtol_satisfied = dx_norm < xtol * (xtol + x_norm);
	match (ftol_satisfied, xtol_satisfied) {
		(true, true) => Some(4),
		(true, false) => Some(2),
		(false, true) => Some(3),
		(false, false) => None,
	}
}

/// `select_step`: the step, its scaled version, and the predicted reduction.
#[allow(clippy::too_many_arguments)]
fn select_step(
	x: &[f64],
	j_h: &Matrix,
	diag_h: &[f64],
	g_h: &[f64],
	mut p: Vec<f64>,
	mut p_h: Vec<f64>,
	d: &[f64],
	delta: f64,
	lb: &[f64],
	ub: &[f64],
	theta: f64,
) -> Result<(Vec<f64>, Vec<f64>, f64)> {
	let x_p: Vec<f64> = x.iter().zip(&p).map(|(a, b)| a + b).collect();
	if in_bounds(&x_p, lb, ub) {
		let p_value = evaluate_quadratic(j_h, g_h, &p_h, diag_h);
		return Ok((p, p_h, -p_value));
	}
	let (p_stride, hits) = step_size_to_bound(x, &p, lb, ub);

	// Compute the reflected direction.
	let mut r_h = p_h.clone();
	for (r, hit) in r_h.iter_mut().zip(&hits) {
		if *hit != 0 {
			*r *= -1.0;
		}
	}
	let mut r: Vec<f64> = d.iter().zip(&r_h).map(|(a, b)| a * b).collect();

	// Restrict the trust-region step, such that it hits the bound.
	for v in &mut p {
		*v *= p_stride;
	}
	for v in &mut p_h {
		*v *= p_stride;
	}
	let x_on_bound: Vec<f64> = x.iter().zip(&p).map(|(a, b)| a + b).collect();

	// The reflected direction will cross first either the feasible region or
	// the trust region boundary.
	let (_, to_tr) = intersect_trust_region(&p_h, &r_h, delta)?;
	let (to_bound, _) = step_size_to_bound(&x_on_bound, &r, lb, ub);

	// Find the lower and upper bounds on the step size along the reflected
	// direction, considering the strict feasibility requirement.
	let r_stride = to_bound.min(to_tr);
	let (r_stride_l, r_stride_u) = if r_stride > 0.0 {
		(
			(1.0 - theta) * p_stride / r_stride,
			if r_stride == to_bound {
				theta * to_bound
			} else {
				to_tr
			},
		)
	} else {
		(0.0, -1.0)
	};

	// Check if the reflection step is available.
	let r_value = if r_stride_l <= r_stride_u {
		let (a, b, c) = build_quadratic_1d(j_h, g_h, &r_h, diag_h, Some(&p_h));
		let (r_stride, r_value) = minimize_quadratic_1d(a, b, r_stride_l, r_stride_u, c);
		for (v, p) in r_h.iter_mut().zip(&p_h) {
			*v = *v * r_stride + p;
		}
		r = r_h.iter().zip(d).map(|(a, b)| a * b).collect();
		r_value
	} else {
		f64::INFINITY
	};

	// Now correct p_h to make it strictly interior.
	for v in &mut p {
		*v *= theta;
	}
	for v in &mut p_h {
		*v *= theta;
	}
	let p_value = evaluate_quadratic(j_h, g_h, &p_h, diag_h);

	let mut ag_h: Vec<f64> = g_h.iter().map(|g| -g).collect();
	let mut ag: Vec<f64> = d.iter().zip(&ag_h).map(|(a, b)| a * b).collect();

	let to_tr = delta / norm(&ag_h);
	let (to_bound, _) = step_size_to_bound(x, &ag, lb, ub);
	let ag_stride = if to_bound < to_tr {
		theta * to_bound
	} else {
		to_tr
	};

	let (a, b, _) = build_quadratic_1d(j_h, g_h, &ag_h, diag_h, None);
	let (ag_stride, ag_value) = minimize_quadratic_1d(a, b, 0.0, ag_stride, 0.0);
	for v in &mut ag_h {
		*v *= ag_stride;
	}
	for v in &mut ag {
		*v *= ag_stride;
	}

	Ok(if p_value < r_value && p_value < ag_value {
		(p, p_h, -p_value)
	} else if r_value < p_value && r_value < ag_value {
		(r, r_h, -r_value)
	} else {
		(ag, ag_h, -ag_value)
	})
}

/// The residuals and the Jacobian at a point, for [`least_squares`].
pub type FunJac<'a> = dyn FnMut(&[f64]) -> Result<(Vec<f64>, Matrix)> + 'a;

/// The `OptimizeResult` of [`least_squares`], with the fields that avar uses.
#[derive(Debug, Clone)]
pub struct LeastSquaresResult {
	/// `x`: the solution.
	pub x: Vec<f64>,
	/// `cost`: half the sum of squared residuals.
	pub cost: f64,
	/// `fun`: the residuals at the solution.
	pub fun: Vec<f64>,
	/// `jac`: the Jacobian at the solution.
	pub jac: Matrix,
	/// `optimality`: the first-order optimality measure.
	pub optimality: f64,
	/// `nfev`: the number of function evaluations.
	pub nfev: usize,
	/// `status`: the reason for termination.
	pub status: i32,
}

/// The tolerances and the evaluation budget of [`least_squares`].
#[derive(Debug, Clone, Copy)]
pub struct Tolerances {
	/// `ftol`.
	pub ftol: f64,
	/// `xtol`.
	pub xtol: f64,
	/// `gtol`.
	pub gtol: f64,
	/// `max_nfev`.
	pub max_nfev: usize,
}

/// `scipy.optimize.least_squares(fun, x0, jac=jac, bounds=(lb, ub), ftol=...,
/// xtol=..., gtol=..., max_nfev=...)`, where `fun_jac` returns both the
/// residuals and the Jacobian at a point. A `ValueError` for invalid bounds or
/// residuals that are not finite at the initial point.
pub fn least_squares(
	fun_jac: &mut FunJac<'_>,
	x0: &[f64],
	lb: &[f64],
	ub: &[f64],
	tolerances: Tolerances,
) -> Result<LeastSquaresResult> {
	let Tolerances {
		ftol,
		xtol,
		gtol,
		max_nfev,
	} = tolerances;
	if lb.iter().zip(ub).any(|(l, u)| l >= u) {
		return Err(
			Error::value("Each lower bound must be strictly less than each upper bound.").into(),
		);
	}
	if !in_bounds(x0, lb, ub) {
		return Err(Error::value("Initial guess is outside of provided bounds").into());
	}
	let x0 = make_strictly_feasible(x0, lb, ub, 1e-10);
	let (f0, j0) = fun_jac(&x0)?;
	if !f0.iter().all(|v| v.is_finite()) {
		return Err(Error::value("Residuals are not finite in the initial point.").into());
	}
	let n = x0.len();
	let m = f0.len();
	if j0.rows != m || j0.cols != n {
		return Err(Error::value(format!(
			"The return value of `jac` has wrong shape: expected ({m}, {n}), actual ({}, {}).",
			j0.rows, j0.cols
		))
		.into());
	}
	trf_bounds(fun_jac, x0, f0, j0, lb, ub, ftol, xtol, gtol, max_nfev)
}

/// `trf_bounds` with `x_scale=1`, linear loss and `tr_solver="exact"`.
#[allow(clippy::too_many_arguments)]
fn trf_bounds(
	fun_jac: &mut FunJac<'_>,
	x0: Vec<f64>,
	f0: Vec<f64>,
	j0: Matrix,
	lb: &[f64],
	ub: &[f64],
	ftol: f64,
	xtol: f64,
	gtol: f64,
	max_nfev: usize,
) -> Result<LeastSquaresResult> {
	let mut x = x0.clone();
	let mut f = f0;
	let mut f_true = f.clone();
	let mut nfev = 1;
	let mut j = j0;
	let (m, n) = (j.rows, j.cols);
	let mut cost = 0.5 * dot(&f, &f);
	let mut g = j.t_dot_vec(&f);

	let (v, _) = cl_scaling_vector(&x, &g, lb, ub);
	let scaled: Vec<f64> = x0.iter().zip(&v).map(|(x, v)| x / v.sqrt()).collect();
	let mut delta = norm(&scaled);
	if delta == 0.0 {
		delta = 1.0;
	}

	let mut g_norm;
	let mut alpha = 0.0;
	let mut termination_status: Option<i32> = None;
	loop {
		let (v, dv) = cl_scaling_vector(&x, &g, lb, ub);
		g_norm = g
			.iter()
			.zip(&v)
			.map(|(g, v)| (g * v).abs())
			.fold(0.0, |a: f64, b| if a.is_nan() || b > a { b } else { a });
		if g_norm < gtol {
			termination_status = Some(1);
		}
		if termination_status.is_some() || nfev == max_nfev {
			break;
		}

		let d: Vec<f64> = v.iter().map(|v| v.sqrt()).collect();
		let diag_h: Vec<f64> = g.iter().zip(&dv).map(|(g, dv)| g * dv).collect();
		let g_h: Vec<f64> = d.iter().zip(&g).map(|(d, g)| d * g).collect();

		let mut f_augmented = vec![0.0; m + n];
		f_augmented[..m].copy_from_slice(&f);
		let mut j_augmented = Matrix::zeros(m + n, n);
		let mut j_h = Matrix::zeros(m, n);
		for i in 0..m {
			for (k, dk) in d.iter().enumerate() {
				let value = j.get(i, k) * dk;
				*j_augmented.at(i, k) = value;
				*j_h.at(i, k) = value;
			}
		}
		for (k, dh) in diag_h.iter().enumerate() {
			*j_augmented.at(m + k, k) = dh.sqrt();
		}
		let (u, s, vv) = svd(&j_augmented);
		let uf = u.t_dot_vec(&f_augmented);

		let theta = 0.995f64.max(1.0 - g_norm);

		let mut actual_reduction = -1.0;
		let mut accepted: Option<(Vec<f64>, Vec<f64>, f64)> = None;
		while actual_reduction <= 0.0 && nfev < max_nfev {
			let (p_h, new_alpha) = solve_lsq_trust_region(n, m, &uf, &s, &vv, delta, alpha);
			alpha = new_alpha;
			let p: Vec<f64> = d.iter().zip(&p_h).map(|(d, p)| d * p).collect();
			let (step, step_h, predicted_reduction) =
				select_step(&x, &j_h, &diag_h, &g_h, p, p_h, &d, delta, lb, ub, theta)?;

			let x_step: Vec<f64> = x.iter().zip(&step).map(|(a, b)| a + b).collect();
			let x_new = make_strictly_feasible(&x_step, lb, ub, 0.0);
			let (f_new, j_new) = fun_jac(&x_new)?;
			nfev += 1;

			let step_h_norm = norm(&step_h);

			if !f_new.iter().all(|v| v.is_finite()) {
				delta = 0.25 * step_h_norm;
				continue;
			}

			let cost_new = 0.5 * dot(&f_new, &f_new);
			actual_reduction = cost - cost_new;
			let (delta_new, ratio) = update_tr_radius(
				delta,
				actual_reduction,
				predicted_reduction,
				step_h_norm,
				step_h_norm > 0.95 * delta,
			);

			let step_norm = norm(&step);
			termination_status = check_termination(
				actual_reduction,
				cost,
				step_norm,
				norm(&x),
				ratio,
				ftol,
				xtol,
			);
			accepted = Some((x_new, f_new, cost_new));
			if termination_status.is_some() {
				if actual_reduction > 0.0 {
					j = j_new;
				}
				break;
			}

			alpha *= delta / delta_new;
			delta = delta_new;
			if actual_reduction > 0.0 {
				j = j_new;
			}
		}

		if actual_reduction > 0.0
			&& let Some((x_new, f_new, cost_new)) = accepted
		{
			x = x_new;
			f = f_new;
			f_true = f.clone();
			cost = cost_new;
			g = j.t_dot_vec(&f);
		}
	}

	Ok(LeastSquaresResult {
		x,
		cost,
		fun: f_true,
		jac: j,
		optimality: g_norm,
		nfev,
		status: termination_status.unwrap_or(0),
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn svd_reconstructs() {
		let a = Matrix {
			rows: 3,
			cols: 2,
			data: vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
		};
		let (u, s, v) = svd(&a);
		assert!(s[0] >= s[1]);
		for i in 0..3 {
			for j in 0..2 {
				let mut sum = 0.0;
				for (k, sk) in s.iter().enumerate() {
					sum += u.get(i, k) * sk * v.get(j, k);
				}
				assert!((sum - a.get(i, j)).abs() < 1e-12);
			}
		}
	}

	#[test]
	fn rosenbrock_like() -> Result<()> {
		// Minimize (x0 - 0.3)^2 + (10 (x1 - x0^2))^2 on [-1, 1]^2.
		let mut fun = |x: &[f64]| -> Result<(Vec<f64>, Matrix)> {
			Ok((
				vec![x[0] - 0.3, 10.0 * (x[1] - x[0] * x[0])],
				Matrix {
					rows: 2,
					cols: 2,
					data: vec![1.0, 0.0, -20.0 * x[0], 10.0],
				},
			))
		};
		let tol = Tolerances {
			ftol: 1e-8,
			xtol: 1e-8,
			gtol: 1e-8,
			max_nfev: 200,
		};
		let result = least_squares(&mut fun, &[0.0, 0.0], &[-1.0, -1.0], &[1.0, 1.0], tol)?;
		assert!((result.x[0] - 0.3).abs() < 1e-6);
		assert!((result.x[1] - 0.09).abs() < 1e-6);
		Ok(())
	}
}
