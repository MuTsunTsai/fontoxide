//! The part of ContourPy that `fontTools.varLib.avar.analyze.contours` calls:
//! `contourpy.contour_generator(x=x, y=y, z=z, line_type="Separate")` with
//! one-dimensional `x` and `y`, no mask, and its `lines(level)`.
//!
//! Ported from the `serial` algorithm of ContourPy 1.4 (`base_impl.h`,
//! `serial.cpp`), reduced to what these arguments use: a single chunk, no
//! masked quads or corners, linear interpolation and no `quad_as_tri`. The
//! lines, their order, their starting points and their coordinates are
//! ContourPy's.

const MASK_Z_LEVEL: u32 = 0x3;
const MASK_MIDDLE: u32 = 0x3 << 2;
const MASK_BOUNDARY_E: u32 = 1 << 4;
const MASK_BOUNDARY_N: u32 = 1 << 5;
const MASK_EXISTS_QUAD: u32 = 1 << 6;
const MASK_START_E: u32 = 1 << 11;
const MASK_START_N: u32 = 1 << 12;
const MASK_START_BOUNDARY_E: u32 = 1 << 13;
const MASK_START_BOUNDARY_N: u32 = 1 << 14;
const MASK_START_BOUNDARY_S: u32 = 1 << 15;
const MASK_START_BOUNDARY_W: u32 = 1 << 16;
const MASK_ANY_START: u32 = MASK_START_N
	| MASK_START_E
	| MASK_START_BOUNDARY_N
	| MASK_START_BOUNDARY_E
	| MASK_START_BOUNDARY_S
	| MASK_START_BOUNDARY_W;
const MASK_NO_STARTS_IN_ROW: u32 = 1 << 21;
const MASK_NO_MORE_STARTS: u32 = 1 << 22;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Location {
	quad: isize,
	forward: isize,
	left: isize,
	on_boundary: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
	Left,
	Right,
	Straight,
}

/// A contour line generator over a rectilinear grid.
struct Generator<'a> {
	x: &'a [f64],
	y: &'a [f64],
	z: &'a [f64],
	nx: isize,
	ny: isize,
	cache: Vec<u32>,
	level: f64,
	pass: u32,
	line_count: usize,
	total_point_count: usize,
	points: Vec<[f64; 2]>,
	line_offsets: Vec<usize>,
}

impl Generator<'_> {
	fn c(&self, quad: isize) -> u32 {
		self.cache[quad as usize]
	}

	fn z_level(&self, point: isize) -> u32 {
		self.c(point) & MASK_Z_LEVEL
	}

	fn middle_z_level(&self, quad: isize) -> u32 {
		(self.c(quad) & MASK_MIDDLE) >> 2
	}

	fn boundary_e(&self, quad: isize) -> bool {
		self.c(quad) & MASK_BOUNDARY_E != 0
	}

	fn boundary_n(&self, quad: isize) -> bool {
		self.c(quad) & MASK_BOUNDARY_N != 0
	}

	fn boundary_s(&self, quad: isize) -> bool {
		self.c(quad - self.nx) & MASK_BOUNDARY_N != 0
	}

	fn boundary_w(&self, quad: isize) -> bool {
		self.c(quad - 1) & MASK_BOUNDARY_E != 0
	}

	fn point_x(&self, point: isize) -> f64 {
		self.x[(point % self.nx) as usize]
	}

	fn point_y(&self, point: isize) -> f64 {
		self.y[(point / self.nx) as usize]
	}

	fn point_z(&self, point: isize) -> f64 {
		self.z[point as usize]
	}

	fn z_to_zlevel(&self, z: f64) -> u32 {
		u32::from(z > self.level)
	}

	fn calc_and_set_middle_z_level(&mut self, quad: isize) {
		let nx = self.nx;
		let middle = 0.25
			* (self.point_z(quad - nx - 1)
				+ self.point_z(quad - nx)
				+ self.point_z(quad - 1)
				+ self.point_z(quad));
		let zlevel = self.z_to_zlevel(middle);
		self.cache[quad as usize] |= zlevel << 2;
	}

	/// `init_cache_grid` without a mask, for a single chunk.
	fn init_cache_grid(&mut self) {
		let (nx, ny) = (self.nx, self.ny);
		let mut quad = 0;
		for j in 0..ny {
			for i in 0..nx {
				let mut item = 0;
				if i > 0 && j > 0 {
					item |= MASK_EXISTS_QUAD;
				}
				if (i % (nx - 1) == 0 || i == nx - 1) && j > 0 {
					item |= MASK_BOUNDARY_E;
				}
				if (j % (ny - 1) == 0 || j == ny - 1) && i > 0 {
					item |= MASK_BOUNDARY_N;
				}
				self.cache[quad] = item;
				quad += 1;
			}
		}
	}

	/// `init_cache_levels_and_starts` for the whole domain, for lines.
	fn init_cache_levels_and_starts(&mut self) {
		let keep_mask = MASK_EXISTS_QUAD | MASK_BOUNDARY_N | MASK_BOUNDARY_E;
		let (nx, ny) = (self.nx, self.ny);
		let chunk_istart = 1;
		let (istart, iend, jstart, jend) = (0, nx - 1, 0, ny - 1);
		let mut j_final_start = jstart - 1;
		for j in jstart..=jend {
			let mut start_in_row = false;
			let mut z_nw = 0;
			let mut z_sw = 0;
			for quad in istart + j * nx..=iend + j * nx {
				let z_se = if j == 0 { 0 } else { self.z_level(quad - nx) };
				self.cache[quad as usize] &= keep_mask;
				let z_ne = self.z_to_zlevel(self.point_z(quad));
				self.cache[quad as usize] |= z_ne;
				if self.c(quad) & MASK_EXISTS_QUAD != 0 {
					let set = |g: &mut Self, mask: u32| g.cache[quad as usize] |= mask;
					match (z_nw << 3) | (z_ne << 2) | (z_sw << 1) | z_se {
						1 | 3 => {
							if self.boundary_e(quad) {
								set(self, MASK_START_BOUNDARY_E);
								start_in_row = true;
							}
						}
						2 | 10 | 14 => {
							if self.boundary_s(quad) {
								set(self, MASK_START_BOUNDARY_S);
								start_in_row = true;
							}
						}
						4 => {
							if self.boundary_n(quad) {
								set(self, MASK_START_BOUNDARY_N);
							} else if !self.boundary_e(quad) {
								set(self, MASK_START_N);
							}
							start_in_row |= self.c(quad) & MASK_ANY_START != 0;
						}
						5 | 7 => {
							if self.boundary_n(quad) {
								set(self, MASK_START_BOUNDARY_N);
								start_in_row = true;
							}
						}
						6 => {
							self.calc_and_set_middle_z_level(quad);
							if self.boundary_n(quad) {
								set(self, MASK_START_BOUNDARY_N);
							} else if !self.boundary_e(quad) && self.middle_z_level(quad) == 0 {
								set(self, MASK_START_N);
							}
							if self.boundary_s(quad) {
								set(self, MASK_START_BOUNDARY_S);
							}
							start_in_row |= self.c(quad) & MASK_ANY_START != 0;
						}
						8 | 12 | 13 => {
							if self.boundary_w(quad) {
								set(self, MASK_START_BOUNDARY_W);
								start_in_row = true;
							}
						}
						9 => {
							self.calc_and_set_middle_z_level(quad);
							if self.boundary_e(quad) {
								set(self, MASK_START_BOUNDARY_E);
							} else if !self.boundary_n(quad) && self.middle_z_level(quad) == 1 {
								set(self, MASK_START_E);
							}
							if self.boundary_w(quad) {
								set(self, MASK_START_BOUNDARY_W);
							}
							start_in_row |= self.c(quad) & MASK_ANY_START != 0;
						}
						11 => {
							if self.boundary_e(quad) {
								set(self, MASK_START_BOUNDARY_E);
							} else if !self.boundary_n(quad) {
								set(self, MASK_START_E);
							}
							start_in_row |= self.c(quad) & MASK_ANY_START != 0;
						}
						_ => {}
					}
				}
				z_nw = z_ne;
				z_sw = z_se;
			}
			if start_in_row {
				j_final_start = j;
			} else if j > 0 {
				self.cache[(chunk_istart + j * nx) as usize] |= MASK_NO_STARTS_IN_ROW;
			}
		}
		if j_final_start < jend {
			self.cache[(chunk_istart + (j_final_start + 1) * nx) as usize] |= MASK_NO_MORE_STARTS;
		}
	}

	fn interp(&mut self, point0: isize, point1: isize) {
		let (z0, z1) = (self.point_z(point0), self.point_z(point1));
		let frac = (z1 - self.level) / (z1 - z0);
		let x = self.point_x(point0) * frac + self.point_x(point1) * (1.0 - frac);
		let y = self.point_y(point0) * frac + self.point_y(point1) * (1.0 - frac);
		self.points.push([x, y]);
	}

	/// `get_interior_start_left_point` for a quad that exists.
	fn interior_start_left_point(&self, location: &Location) -> isize {
		let (quad, forward, nx) = (location.quad, location.forward, self.nx);
		if forward > 0 {
			if forward == nx {
				quad - nx - 1
			} else {
				quad - 1
			}
		} else if forward == -nx {
			quad
		} else {
			quad - nx
		}
	}

	/// `follow_interior` for lines, without corners or `quad_as_tri`.
	fn follow_interior(
		&mut self,
		location: &mut Location,
		start: &Location,
		point_count: &mut usize,
	) -> bool {
		let nx = self.nx;
		let mut quad = location.quad;
		let mut forward = location.forward;
		let mut left = location.left;
		let pass = self.pass;
		let mut left_point = self.interior_start_left_point(location);
		let mut right_point = left_point - left;
		let mut finished = false;
		loop {
			if pass > 0 {
				self.interp(left_point, right_point);
			}
			*point_count += 1;
			if quad == start.quad
				&& forward == start.forward
				&& left == start.left
				&& !start.on_boundary
				&& *point_count > 1
			{
				finished = true; // Polygon closed, exit immediately.
				break;
			}
			let opposite_left_point = left_point + forward;
			let opposite_right_point = right_point + forward;
			let z_opposite_left = self.z_level(opposite_left_point);
			let z_opposite_right = self.z_level(opposite_right_point);
			let mut direction = Direction::Right;
			let z_test = 0;
			if z_opposite_left == z_test {
				if z_opposite_right == z_test || self.middle_z_level(quad) == z_test {
					direction = Direction::Left;
				}
			} else if z_opposite_right == z_test {
				direction = Direction::Straight;
			}
			// Clear unwanted start locations.
			if pass == 0 && !(quad == start.quad && forward == start.forward && left == start.left)
			{
				let item = self.c(quad);
				if item & MASK_START_E != 0
					&& forward == -1
					&& left == -nx
					&& direction == Direction::Right
				{
					self.cache[quad as usize] &= !MASK_START_E;
					if quad < start.quad {
						// Already counted points from here onwards.
						break;
					}
				} else if item & MASK_START_N != 0
					&& forward == -nx
					&& left == 1
					&& direction == Direction::Left
				{
					self.cache[quad as usize] &= !MASK_START_N;
					if quad < start.quad {
						break;
					}
				}
			}
			match direction {
				Direction::Left => {
					let temp = forward;
					forward = left;
					left = -temp;
					right_point = opposite_left_point;
				}
				Direction::Right => {
					let temp = forward;
					forward = -left;
					left = temp;
					left_point = opposite_right_point;
				}
				Direction::Straight => {
					left_point = opposite_left_point;
					right_point = opposite_right_point;
				}
			}
			let reached_boundary = if forward > 0 {
				if forward == 1 {
					self.boundary_e(quad)
				} else {
					self.boundary_n(quad)
				}
			} else if forward == -1 {
				self.boundary_w(quad)
			} else {
				self.boundary_s(quad)
			};
			if reached_boundary {
				let temp = forward;
				forward = left;
				left = -temp;
				*point_count += 1;
				if pass > 0 {
					self.interp(left_point, right_point);
				}
				break;
			}
			quad += forward;
		}
		location.quad = quad;
		location.forward = forward;
		location.left = left;
		finished
	}

	/// `line`.
	fn line(&mut self, start: Location) {
		let mut location = start;
		let mut point_count = 0;
		let finished = self.follow_interior(&mut location, &start, &mut point_count);
		if self.pass > 0 {
			self.line_offsets.push(self.total_point_count);
		}
		if self.pass == 0 && !start.on_boundary && !finished {
			// An internal start that isn't a line loop is part of a line strip
			// that starts on a boundary and will be traced later.
			point_count -= 1;
		} else {
			self.line_count += 1;
		}
		self.total_point_count += point_count;
	}

	/// `march_chunk` for lines, over the single chunk.
	fn march(&mut self) {
		let nx = self.nx;
		let (istart, iend, jstart, jend) = (1, self.nx - 1, 1, self.ny - 1);
		self.pass = 0;
		while self.pass < 2 {
			let mut j_final_start = jstart;
			for j in jstart..=jend {
				let row = istart + j * nx;
				if self.c(row) & MASK_NO_MORE_STARTS != 0 {
					break;
				}
				if self.c(row) & MASK_NO_STARTS_IN_ROW != 0 {
					continue;
				}
				let prev_start_count = self.line_count;
				for quad in row..=iend + j * nx {
					let item = self.c(quad);
					if item & MASK_ANY_START != 0 {
						let starts = [
							(MASK_START_BOUNDARY_S, nx, -1, true),
							(MASK_START_BOUNDARY_W, 1, nx, true),
							(MASK_START_BOUNDARY_E, -1, -nx, true),
							(MASK_START_BOUNDARY_N, -nx, 1, true),
							(MASK_START_E, -1, -nx, false),
							(MASK_START_N, -nx, 1, false),
						];
						for (mask, forward, left, on_boundary) in starts {
							if self.c(quad) & mask != 0 {
								self.line(Location {
									quad,
									forward,
									left,
									on_boundary,
								});
							}
						}
					}
				}
				if self.line_count > prev_start_count {
					j_final_start = j;
				} else {
					self.cache[(istart + j * nx) as usize] |= MASK_NO_STARTS_IN_ROW;
				}
			}
			if j_final_start < jend {
				self.cache[(istart + (j_final_start + 1) * nx) as usize] |= MASK_NO_MORE_STARTS;
			}
			if self.pass == 0 {
				if self.total_point_count == 0 {
					break; // Do not need pass 1.
				}
				self.total_point_count = 0;
				self.line_count = 0;
			}
			self.pass += 1;
		}
		if self.line_count > 0 {
			self.line_offsets.push(self.total_point_count);
		}
	}
}

/// `contour_generator(x=x, y=y, z=z, line_type="Separate").lines(level)`:
/// the contour lines of `z` (one row per `y`, one column per `x`) at
/// `level`, each a list of points. `None` if the grid is smaller than 2x2 or
/// the shapes differ.
pub fn lines(x: &[f64], y: &[f64], z: &[Vec<f64>], level: f64) -> Option<Vec<Vec<[f64; 2]>>> {
	let (nx, ny) = (x.len(), y.len());
	if nx < 2 || ny < 2 || z.len() != ny || z.iter().any(|row| row.len() != nx) {
		return None;
	}
	let flat: Vec<f64> = z.iter().flatten().copied().collect();
	let mut generator = Generator {
		x,
		y,
		z: &flat,
		nx: nx as isize,
		ny: ny as isize,
		cache: vec![0; nx * ny],
		level,
		pass: 0,
		line_count: 0,
		total_point_count: 0,
		points: Vec::new(),
		line_offsets: Vec::new(),
	};
	generator.init_cache_grid();
	generator.init_cache_levels_and_starts();
	generator.march();
	let offsets = &generator.line_offsets;
	Some(
		offsets
			.windows(2)
			.map(|w| generator.points[w[0]..w[1]].to_vec())
			.collect(),
	)
}
