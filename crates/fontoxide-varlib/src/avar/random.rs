//! `numpy.random.default_rng(seed)`: NumPy's `SeedSequence` and its `PCG64`
//! bit generator, with `Generator.random` and `Generator.uniform`, which
//! `fontTools.varLib.avar.reverse` draws its random starting points from.

const INIT_A: u32 = 0x43b0_d7e5;
const MULT_A: u32 = 0x931e_8875;
const INIT_B: u32 = 0x8b51_f9dd;
const MULT_B: u32 = 0x58f3_8ded;
const MIX_MULT_L: u32 = 0xca01_f9dd;
const MIX_MULT_R: u32 = 0x4973_f715;
const XSHIFT: u32 = 16;
const POOL_SIZE: usize = 4;
const PCG_MULTIPLIER: u128 = 0x2360_ed05_1fc6_5da4_4385_df64_9fcc_f645;

fn hashmix(value: u32, hash_const: &mut u32) -> u32 {
	let mut value = value ^ *hash_const;
	*hash_const = hash_const.wrapping_mul(MULT_A);
	value = value.wrapping_mul(*hash_const);
	value ^ (value >> XSHIFT)
}

fn mix(x: u32, y: u32) -> u32 {
	let result = MIX_MULT_L
		.wrapping_mul(x)
		.wrapping_sub(MIX_MULT_R.wrapping_mul(y));
	result ^ (result >> XSHIFT)
}

/// `SeedSequence(entropy)` for a non-negative integer seed:
/// `generate_state(4, np.uint64)`.
fn seed_sequence_state(seed: u64) -> [u64; 4] {
	// `_int_to_uint32_array`: the 32-bit words of the seed, least significant
	// first; zero is one word.
	let mut entropy = vec![seed as u32];
	if seed >> 32 != 0 {
		entropy.push((seed >> 32) as u32);
	}
	let mut pool = [0u32; POOL_SIZE];
	let mut hash_const = INIT_A;
	for (i, slot) in pool.iter_mut().enumerate() {
		*slot = hashmix(entropy.get(i).copied().unwrap_or(0), &mut hash_const);
	}
	for i_src in 0..POOL_SIZE {
		for i_dst in 0..POOL_SIZE {
			if i_src != i_dst {
				let h = hashmix(pool[i_src], &mut hash_const);
				pool[i_dst] = mix(pool[i_dst], h);
			}
		}
	}
	for &word in entropy.iter().skip(POOL_SIZE) {
		for slot in &mut pool {
			let h = hashmix(word, &mut hash_const);
			*slot = mix(*slot, h);
		}
	}
	let mut words = [0u32; 8];
	let mut hash_const = INIT_B;
	for (i, word) in words.iter_mut().enumerate() {
		let mut value = pool[i % POOL_SIZE] ^ hash_const;
		hash_const = hash_const.wrapping_mul(MULT_B);
		value = value.wrapping_mul(hash_const);
		*word = value ^ (value >> XSHIFT);
	}
	let mut state = [0u64; 4];
	for (i, s) in state.iter_mut().enumerate() {
		*s = u64::from(words[2 * i]) | (u64::from(words[2 * i + 1]) << 32);
	}
	state
}

/// A `numpy.random.Generator` with a `PCG64` bit generator.
#[derive(Debug, Clone)]
pub struct Generator {
	state: u128,
	inc: u128,
}

impl Generator {
	/// `numpy.random.default_rng(seed)`.
	pub fn new(seed: u64) -> Self {
		let words = seed_sequence_state(seed);
		let initstate = (u128::from(words[0]) << 64) | u128::from(words[1]);
		let initseq = (u128::from(words[2]) << 64) | u128::from(words[3]);
		let mut generator = Generator {
			state: 0,
			inc: (initseq << 1) | 1,
		};
		generator.step();
		generator.state = generator.state.wrapping_add(initstate);
		generator.step();
		generator
	}

	fn step(&mut self) {
		self.state = self
			.state
			.wrapping_mul(PCG_MULTIPLIER)
			.wrapping_add(self.inc);
	}

	/// The next 64 random bits (XSL-RR output).
	pub fn next_u64(&mut self) -> u64 {
		self.step();
		let state = self.state;
		let xored = ((state >> 64) as u64) ^ (state as u64);
		xored.rotate_right((state >> 122) as u32)
	}

	/// `random()`: a double in `[0, 1)`.
	pub fn random(&mut self) -> f64 {
		(self.next_u64() >> 11) as f64 * (1.0 / 9_007_199_254_740_992.0)
	}

	/// `uniform(low, high)` of two arrays.
	pub fn uniform(&mut self, low: &[f64], high: &[f64]) -> Vec<f64> {
		low.iter()
			.zip(high)
			.map(|(&low, &high)| {
				let range = high - low;
				low + range * self.random()
			})
			.collect()
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn default_rng_zero() {
		// `np.random.default_rng(0).random(3)`.
		let mut rng = Generator::new(0);
		assert_eq!(rng.random(), 0.6369616873214543);
		assert_eq!(rng.random(), 0.2697867137638703);
		assert_eq!(rng.random(), 0.04097352393619469);
	}
}
