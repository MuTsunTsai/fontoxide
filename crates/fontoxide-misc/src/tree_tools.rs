//! Port of `fontTools.misc.treeTools`: generic tools for working with trees.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::hash::Hash;

/// A node of a tree built by [`build_n_ary_tree`]: a leaf, or a list of nodes
/// (fontTools uses plain nested lists).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tree<T> {
	/// A leaf node.
	Leaf(T),
	/// A non-leaf node, with at most `n` children.
	Node(Vec<Tree<T>>),
}

/// The error of [`build_n_ary_tree`] when `n` is less than 2 (an
/// `AssertionError` in fontTools).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("n > 1")]
pub struct InvalidArity;

/// Builds an N-ary tree from a sequence of leaf nodes (`build_n_ary_tree`).
///
/// Returns the children of the root, where each non-leaf node is a list of at
/// most `n` nodes.
///
/// ```
/// use fontoxide_misc::tree_tools::{Tree, build_n_ary_tree};
/// let tree = build_n_ary_tree(vec![0, 1, 2], 2)?;
/// let pair = Tree::Node(vec![Tree::Leaf(0), Tree::Leaf(1)]);
/// assert_eq!(tree, [pair, Tree::Leaf(2)]);
/// # Ok::<(), fontoxide_misc::tree_tools::InvalidArity>(())
/// ```
pub fn build_n_ary_tree<T>(leaves: Vec<T>, n: usize) -> Result<Vec<Tree<T>>, InvalidArity> {
	if leaves.is_empty() {
		return Ok(Vec::new());
	}
	if n <= 1 {
		return Err(InvalidArity);
	}
	Ok(build(leaves.into_iter().map(Tree::Leaf).collect(), n))
}

fn build<T>(mut leaves: Vec<Tree<T>>, n: usize) -> Vec<Tree<T>> {
	if leaves.is_empty() {
		return leaves;
	}
	// `ceil(log(len(leaves), n))`; Python computes `log(x) / log(n)`.
	let depth = ((leaves.len() as f64).ln() / (n as f64).ln()).ceil();
	if depth <= 1.0 {
		return leaves;
	}
	let depth = depth as u32;

	// Fully populate complete subtrees of root until we have enough leaves left.
	let mut root = Vec::new();
	let mut unassigned = None;
	let full_step = n.saturating_pow(depth - 1);
	while !leaves.is_empty() {
		let rest = leaves.split_off(full_step.min(leaves.len()));
		let mut subtree = std::mem::replace(&mut leaves, rest);
		if subtree.len() < full_step {
			unassigned = Some(subtree);
			break;
		}
		while subtree.len() > n {
			let mut nodes = Vec::with_capacity(subtree.len().div_ceil(n));
			while !subtree.is_empty() {
				let rest = subtree.split_off(n.min(subtree.len()));
				nodes.push(Tree::Node(std::mem::replace(&mut subtree, rest)));
			}
			subtree = nodes;
		}
		root.push(Tree::Node(subtree));
	}

	if let Some(unassigned) = unassigned {
		// Recurse to fill the last subtree, which is the only partially populated
		// one.
		let subtree = build(unassigned, n);
		if subtree.len() <= n - root.len() {
			// Replace the last subtree with its children if they can still fit.
			root.extend(subtree);
		} else {
			root.push(Tree::Node(subtree));
		}
	}
	root
}

/// Returns a minimum spanning forest using Kruskal's algorithm
/// (`minimum_spanning_tree`).
///
/// The undirected graph's edges are `(weight, node1, node2)` tuples. Weights
/// only need to be partially ordered (tuple weights work); equal or
/// incomparable weights are considered in input order, as Python's stable
/// `sorted` does with `<`. The selected edges are returned in increasing
/// weight order. Disconnected components get separate trees.
///
/// ```
/// use fontoxide_misc::tree_tools::minimum_spanning_tree;
/// let tree = minimum_spanning_tree([(3, "a", "b"), (1, "b", "c"), (2, "a", "c")]);
/// assert_eq!(tree, [(1, "b", "c"), (2, "a", "c")]);
/// ```
pub fn minimum_spanning_tree<W, N>(edges: impl IntoIterator<Item = (W, N, N)>) -> Vec<(W, N, N)>
where
	W: PartialOrd,
	N: Hash + Eq + Clone,
{
	let mut parents: HashMap<N, N> = HashMap::new();
	let mut sizes: HashMap<N, usize> = HashMap::new();

	fn find<N: Hash + Eq + Clone>(
		parents: &mut HashMap<N, N>,
		sizes: &mut HashMap<N, usize>,
		node: &N,
	) -> N {
		if !parents.contains_key(node) {
			parents.insert(node.clone(), node.clone());
			sizes.insert(node.clone(), 1);
		}
		let mut node = node.clone();
		loop {
			let parent = parents[&node].clone();
			if parent == node {
				return node;
			}
			let grandparent = parents[&parent].clone();
			parents.insert(node, grandparent.clone());
			node = grandparent;
		}
	}

	let mut edges: Vec<(W, N, N)> = edges.into_iter().collect();
	// A stable sort on `<` only, like `sorted(edges, key=lambda edge: edge[0])`.
	edges.sort_by(|a, b| {
		if a.0 < b.0 {
			Ordering::Less
		} else if b.0 < a.0 {
			Ordering::Greater
		} else {
			Ordering::Equal
		}
	});

	let mut tree = Vec::new();
	for edge in edges {
		let mut root1 = find(&mut parents, &mut sizes, &edge.1);
		let mut root2 = find(&mut parents, &mut sizes, &edge.2);
		if root1 == root2 {
			continue;
		}
		// Union by size, with path compression in find().
		if sizes[&root1] < sizes[&root2] {
			std::mem::swap(&mut root1, &mut root2);
		}
		let size2 = sizes[&root2];
		*sizes.entry(root1.clone()).or_insert(0) += size2;
		parents.insert(root2, root1);
		tree.push(edge);
	}
	tree
}

#[cfg(test)]
mod tests {
	use super::*;

	/// `Tests/misc/treeTools_test.py::test_minimum_spanning_tree`.
	#[test]
	fn test_minimum_spanning_tree() {
		type Edges = Vec<(i32, &'static str, &'static str)>;
		let cases: Vec<(Edges, Edges)> = vec![
			(vec![], vec![]),
			(
				vec![(3, "a", "b"), (1, "b", "c"), (2, "a", "c")],
				vec![(1, "b", "c"), (2, "a", "c")],
			),
			(
				vec![(1, "a", "b"), (2, "b", "c"), (3, "a", "c"), (4, "c", "d")],
				vec![(1, "a", "b"), (2, "b", "c"), (4, "c", "d")],
			),
			(
				vec![(3, "c", "d"), (1, "a", "b"), (2, "d", "c")],
				vec![(1, "a", "b"), (2, "d", "c")],
			),
			(
				vec![(-2, "a", "a"), (0, "a", "b"), (-1, "b", "c"), (1, "a", "c")],
				vec![(-1, "b", "c"), (0, "a", "b")],
			),
		];
		for (edges, expected) in cases {
			assert_eq!(minimum_spanning_tree(edges.clone()), expected, "{edges:?}");
		}
		// Tuple weights.
		let edges = vec![
			((1, 100.0), "a", "b"),
			((2, 0.01), "a", "c"),
			((1, 200.0), "b", "c"),
		];
		assert_eq!(
			minimum_spanning_tree(edges),
			[((1, 100.0), "a", "b"), ((1, 200.0), "b", "c")]
		);
	}

	/// `Tests/misc/treeTools_test.py::test_equal_weights_keep_input_order`.
	#[test]
	fn test_equal_weights_keep_input_order() {
		// Nodes need not be orderable, even when edge weights compare equal.
		#[derive(Debug, Clone, PartialEq, Eq, Hash)]
		struct Node(u8);
		let (a, b, c) = (Node(0), Node(1), Node(2));
		let edges = vec![(1, b.clone(), c.clone()), (1, a.clone(), c), (1, a, b)];
		assert_eq!(minimum_spanning_tree(edges.clone()), edges[..2]);
	}

	/// A tree of integers written as nested lists, like fontTools' tests.
	fn show(nodes: &[Tree<usize>]) -> String {
		let items: Vec<String> = nodes
			.iter()
			.map(|node| match node {
				Tree::Leaf(v) => v.to_string(),
				Tree::Node(children) => show(children),
			})
			.collect();
		format!("[{}]", items.join(", "))
	}

	fn range(start: usize, end: usize) -> String {
		let items: Vec<String> = (start..end).map(|i| i.to_string()).collect();
		format!("[{}]", items.join(", "))
	}

	fn tree(len: usize, n: usize) -> Result<String, InvalidArity> {
		Ok(show(&build_n_ary_tree((0..len).collect(), n)?))
	}

	/// `Tests/misc/treeTools_test.py::test_build_n_ary_tree`.
	#[test]
	fn test_build_n_ary_tree() -> Result<(), InvalidArity> {
		let cases: &[(usize, usize, &str)] = &[
			(1, 2, "[0]"),
			(2, 2, "[0, 1]"),
			(3, 2, "[[0, 1], 2]"),
			(3, 3, "[0, 1, 2]"),
			(4, 2, "[[0, 1], [2, 3]]"),
			(4, 3, "[[0, 1, 2], 3]"),
			(5, 3, "[[0, 1, 2], 3, 4]"),
			(6, 3, "[[0, 1, 2], [3, 4, 5]]"),
			(7, 3, "[[0, 1, 2], [3, 4, 5], 6]"),
			(8, 3, "[[0, 1, 2], [3, 4, 5], [6, 7]]"),
			(9, 3, "[[0, 1, 2], [3, 4, 5], [6, 7, 8]]"),
			(10, 3, "[[[0, 1, 2], [3, 4, 5], [6, 7, 8]], 9]"),
			(11, 3, "[[[0, 1, 2], [3, 4, 5], [6, 7, 8]], 9, 10]"),
			(12, 3, "[[[0, 1, 2], [3, 4, 5], [6, 7, 8]], [9, 10, 11]]"),
			(
				13,
				3,
				"[[[0, 1, 2], [3, 4, 5], [6, 7, 8]], [9, 10, 11], 12]",
			),
			(
				14,
				3,
				"[[[0, 1, 2], [3, 4, 5], [6, 7, 8]], [[9, 10, 11], 12, 13]]",
			),
			(
				15,
				3,
				"[[[0, 1, 2], [3, 4, 5], [6, 7, 8]], [9, 10, 11], [12, 13, 14]]",
			),
			(
				16,
				3,
				"[[[0, 1, 2], [3, 4, 5], [6, 7, 8]], [[9, 10, 11], [12, 13, 14], 15]]",
			),
			(
				23,
				3,
				"[[[0, 1, 2], [3, 4, 5], [6, 7, 8]], [[9, 10, 11], [12, 13, 14], [15, 16, 17]], [[18, 19, 20], 21, 22]]",
			),
			(
				27,
				3,
				"[[[0, 1, 2], [3, 4, 5], [6, 7, 8]], [[9, 10, 11], [12, 13, 14], [15, 16, 17]], [[18, 19, 20], [21, 22, 23], [24, 25, 26]]]",
			),
			(
				28,
				3,
				"[[[[0, 1, 2], [3, 4, 5], [6, 7, 8]], [[9, 10, 11], [12, 13, 14], [15, 16, 17]], [[18, 19, 20], [21, 22, 23], [24, 25, 26]]], 27]",
			),
		];
		for &(len, n, expected) in cases {
			assert_eq!(tree(len, n)?, expected, "{len} leaves, n = {n}");
		}

		let r = range;
		assert_eq!(tree(257, 256)?, format!("[{}, 256]", r(0, 256)));
		assert_eq!(tree(258, 256)?, format!("[{}, 256, 257]", r(0, 256)));
		assert_eq!(tree(512, 256)?, format!("[{}, {}]", r(0, 256), r(256, 512)));
		assert_eq!(
			tree(513, 256)?,
			format!("[{}, {}, 512]", r(0, 256), r(256, 512))
		);
		let blocks: Vec<String> = (0..256).map(|k| r(k * 256, k * 256 + 256)).collect();
		assert_eq!(tree(256 * 256, 256)?, format!("[{}]", blocks.join(", ")));
		Ok(())
	}

	#[test]
	fn empty_and_invalid_arity() {
		assert_eq!(build_n_ary_tree(Vec::<u8>::new(), 0), Ok(Vec::new()));
		assert_eq!(build_n_ary_tree(vec![1], 1), Err(InvalidArity));
	}
}
