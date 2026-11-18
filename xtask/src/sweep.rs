//! `cargo xtask sweep`: removes stale build artifacts that Cargo never deletes.
//!
//! Every change to a crate gives its test binaries a new hash, and Cargo keeps
//! the old ones (with their PDBs, often 100–200 MB each here, because of the
//! generated OpenType code). Incremental caches pile up the same way. This
//! keeps, for each test or binary target, only the newest build, and drops
//! incremental caches that have not been used for a while. Libraries are left
//! alone, since different feature sets of a crate are legitimately built side
//! by side.
//!
//! The directories come from `cargo metadata`: the target directory, and the
//! build directory if `build.build-dir` puts the intermediate artifacts
//! elsewhere. Both the `deps` layout and the per-unit layout of Cargo 1.100's
//! build directory are handled. With a separate build directory, the libraries
//! left in the target directory from before are removed too.
//!
//! It also removes the parity reference outputs of older versions of
//! `reference.py` (see [`crate::parity::ref_root`]), a few GB each.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::Result;

#[derive(clap::Args)]
pub struct Args {
	/// Remove incremental caches not used for this many days.
	#[arg(long, default_value_t = 3)]
	days: u64,
	/// Only print what would be removed.
	#[arg(long)]
	dry_run: bool,
}

/// `name-0123456789abcdef.ext` → (`name`, `0123456789abcdef`).
fn split_hash(file_name: &str) -> Option<(&str, &str)> {
	let base = file_name.split('.').next()?;
	let (stem, hash) = base.rsplit_once('-')?;
	(hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit())).then_some((stem, hash))
}

fn modified(path: &Path) -> SystemTime {
	fs::metadata(path)
		.and_then(|m| m.modified())
		.unwrap_or(SystemTime::UNIX_EPOCH)
}

fn size(path: &Path) -> u64 {
	match fs::symlink_metadata(path) {
		Ok(m) if m.is_dir() => fs::read_dir(path)
			.into_iter()
			.flatten()
			.flatten()
			.map(|e| size(&e.path()))
			.sum(),
		Ok(m) => m.len(),
		Err(_) => 0,
	}
}

struct Sweeper {
	dry_run: bool,
	freed: u64,
	removed: usize,
}

impl Sweeper {
	fn remove(&mut self, path: &Path) {
		let bytes = size(path);
		if self.dry_run {
			println!("would remove {}", path.display());
		} else {
			let result = if path.is_dir() {
				fs::remove_dir_all(path)
			} else {
				fs::remove_file(path)
			};
			if let Err(e) = result {
				eprintln!("cannot remove {}: {e}", path.display());
				return;
			}
		}
		self.freed += bytes;
		self.removed += 1;
	}

	/// Keeps only the newest build of each executable target in `deps`.
	fn sweep_deps(&mut self, deps: &Path) -> Result<()> {
		// (stem, hash) → files; stems with an executable are tests or binaries.
		let mut groups: HashMap<(String, String), Vec<PathBuf>> = HashMap::new();
		for entry in fs::read_dir(deps)? {
			let path = entry?.path();
			let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
				continue;
			};
			if let Some((stem, hash)) = split_hash(name) {
				groups
					.entry((stem.to_owned(), hash.to_owned()))
					.or_default()
					.push(path);
			}
		}
		let is_exe = |files: &[PathBuf]| {
			files
				.iter()
				.any(|f| f.extension().is_some_and(|e| e == "exe") || f.extension().is_none())
		};
		let mut by_stem: HashMap<&str, Vec<(&String, SystemTime)>> = HashMap::new();
		for ((stem, hash), files) in &groups {
			if is_exe(files) {
				let newest = files
					.iter()
					.map(|f| modified(f))
					.max()
					.unwrap_or(SystemTime::UNIX_EPOCH);
				by_stem.entry(stem).or_default().push((hash, newest));
			}
		}
		let mut stale = Vec::new();
		for (stem, mut builds) in by_stem {
			builds.sort_by_key(|(_, t)| std::cmp::Reverse(*t));
			for (hash, _) in builds.into_iter().skip(1) {
				stale.push((stem.to_owned(), hash.clone()));
			}
		}
		for key in stale {
			for f in &groups[&key] {
				self.remove(f);
			}
		}
		Ok(())
	}

	/// Keeps only the newest build of each executable target in the layout where
	/// every unit has a directory of its own, `build/<package>/<hash>/out`
	/// (Cargo 1.100 and later, in the build directory). Build scripts and
	/// libraries are left alone, as in [`Sweeper::sweep_deps`]. The older layout
	/// of `build`, `<package>-<hash>` directories of build scripts, is skipped.
	fn sweep_units(&mut self, build: &Path) -> Result<()> {
		let is_hash = |name: &str| name.len() == 16 && name.bytes().all(|b| b.is_ascii_hexdigit());
		// (package, executable stem) → (built, unit directory)
		let mut by_target: HashMap<(String, String), Vec<(SystemTime, PathBuf)>> = HashMap::new();
		for package in fs::read_dir(build)? {
			let package = package?.path();
			let Some(package_name) = package.file_name().and_then(|n| n.to_str()) else {
				continue;
			};
			for unit in fs::read_dir(&package).into_iter().flatten().flatten() {
				let unit = unit.path();
				let out = unit.join("out");
				if !unit
					.file_name()
					.and_then(|n| n.to_str())
					.is_some_and(is_hash)
					|| !out.is_dir()
				{
					continue;
				}
				for file in fs::read_dir(&out).into_iter().flatten().flatten() {
					let file = file.path();
					let is_exe = file.extension().is_none_or(|e| e == "exe");
					let Some(name) = file.file_name().and_then(|n| n.to_str()) else {
						continue;
					};
					if let Some((stem, _)) = split_hash(name)
						&& is_exe
						&& file.is_file()
						&& stem != "build_script_build"
					{
						by_target
							.entry((package_name.to_owned(), stem.to_owned()))
							.or_default()
							.push((modified(&file), unit.clone()));
						break;
					}
				}
			}
		}
		for (_, mut units) in by_target {
			units.sort_by_key(|(t, _)| std::cmp::Reverse(*t));
			for (_, unit) in units.into_iter().skip(1) {
				self.remove(&unit);
			}
		}
		Ok(())
	}

	/// Removes the libraries left in a profile of the target directory
	/// (`lib<name>.rlib`, `.rmeta` and `.d`) when the intermediate artifacts are
	/// built elsewhere (`build.build-dir`). Cargo only keeps libraries in the
	/// build directory then, so these are left over from before, and nothing
	/// reads them.
	fn sweep_uplifted_libs(&mut self, profile: &Path) -> Result<()> {
		for entry in fs::read_dir(profile)? {
			let path = entry?.path();
			let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
				continue;
			};
			let is_lib = name.starts_with("lib")
				&& path
					.extension()
					.is_some_and(|e| e == "rlib" || e == "rmeta" || e == "d");
			if is_lib && path.is_file() {
				self.remove(&path);
			}
		}
		Ok(())
	}

	/// Removes the parity reference outputs of older states of the reference
	/// (`target/parity/ref/<version>-r<hash>`): those whose hash is not that of
	/// the current `reference.py`, and, if several have the current hash (another
	/// fontTools version), all but the newest. Running the reference again
	/// regenerates whatever is needed.
	fn sweep_parity_refs(&mut self) -> Result<()> {
		let refs = crate::parity::ref_root();
		if !refs.is_dir() {
			return Ok(());
		}
		let suffix = format!("-r{}", crate::parity::reference_script_hash()?);
		let mut current = Vec::new();
		for entry in fs::read_dir(&refs)? {
			let path = entry?.path();
			let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
				continue;
			};
			if !path.is_dir() || !name.contains("-r") {
				continue;
			}
			if name.ends_with(&suffix) {
				current.push((modified(&path), path));
			} else {
				self.remove(&path);
			}
		}
		current.sort_by_key(|(t, _)| std::cmp::Reverse(*t));
		for (_, path) in current.into_iter().skip(1) {
			self.remove(&path);
		}
		Ok(())
	}

	/// Removes incremental caches not used for `days` days.
	fn sweep_incremental(&mut self, incremental: &Path, days: u64) -> Result<()> {
		let cutoff = SystemTime::now() - Duration::from_secs(days * 24 * 60 * 60);
		for entry in fs::read_dir(incremental)? {
			let path = entry?.path();
			// A cache is used when Cargo writes a new session into it.
			let last_used = fs::read_dir(&path)
				.into_iter()
				.flatten()
				.flatten()
				.map(|e| modified(&e.path()))
				.max()
				.unwrap_or_else(|| modified(&path));
			if last_used < cutoff {
				self.remove(&path);
			}
		}
		Ok(())
	}
}

/// The directories Cargo builds into, as `cargo metadata` reports them: the
/// target directory and, if it is configured elsewhere (`build.build-dir`), the
/// build directory, which holds the intermediate artifacts.
fn cargo_dirs() -> Result<(PathBuf, Option<PathBuf>)> {
	#[derive(serde::Deserialize)]
	struct Metadata {
		target_directory: PathBuf,
		build_directory: Option<PathBuf>,
	}
	let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
	let output = std::process::Command::new(cargo)
		.args(["metadata", "--format-version", "1", "--no-deps"])
		.current_dir(crate::root())
		.stderr(std::process::Stdio::inherit())
		.output()?;
	anyhow::ensure!(output.status.success(), "cargo metadata failed");
	let metadata: Metadata = serde_json::from_slice(&output.stdout)?;
	let target = metadata.target_directory;
	let build = metadata
		.build_directory
		.filter(|build| !same_dir(&target, build));
	Ok((target, build))
}

fn same_dir(a: &Path, b: &Path) -> bool {
	match (fs::canonicalize(a), fs::canonicalize(b)) {
		(Ok(a), Ok(b)) => a == b,
		_ => a == b,
	}
}

/// Whether `path` is a profile directory (`debug`, `release`, …).
fn is_profile(path: &Path) -> bool {
	["deps", "incremental", "build"]
		.iter()
		.any(|d| path.join(d).is_dir())
}

pub fn run(args: &Args) -> Result<()> {
	let mut sweeper = Sweeper {
		dry_run: args.dry_run,
		freed: 0,
		removed: 0,
	};
	let (target, build_dir) = cargo_dirs()?;
	// <dir>/<profile> and <dir>/<triple>/<profile>.
	let subdirs = |dir: &Path| {
		let mut dirs = Vec::new();
		for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
			let path = entry.path();
			for sub in fs::read_dir(&path).into_iter().flatten().flatten() {
				dirs.push(sub.path());
			}
			dirs.push(path);
		}
		dirs.retain(|d| d.is_dir());
		dirs
	};
	let mut profiles = Vec::new();
	for dir in std::iter::once(&target).chain(&build_dir) {
		println!("sweeping {}", dir.display());
		profiles.extend(subdirs(dir).into_iter().filter(|d| is_profile(d)));
	}
	if build_dir.is_some() {
		for dir in subdirs(&target) {
			sweeper.sweep_uplifted_libs(&dir)?;
		}
	}
	for profile in profiles {
		let deps = profile.join("deps");
		if deps.is_dir() {
			sweeper.sweep_deps(&deps)?;
		}
		let build = profile.join("build");
		if build.is_dir() {
			sweeper.sweep_units(&build)?;
		}
		let incremental = profile.join("incremental");
		if incremental.is_dir() {
			sweeper.sweep_incremental(&incremental, args.days)?;
		}
	}
	sweeper.sweep_parity_refs()?;
	println!(
		"{} {} items, {:.1} GB",
		if args.dry_run {
			"would remove"
		} else {
			"removed"
		},
		sweeper.removed,
		sweeper.freed as f64 / 1e9
	);
	Ok(())
}
