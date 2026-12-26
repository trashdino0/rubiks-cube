//! Search-visualization data built from the solver's `SearchEvent` stream:
//! per-phase dashboards and sampled, depth-limited search trees.
//!
//! Everything here is plain data plus pure helpers so it can be unit-tested
//! without a window or an egui context.

use std::collections::BTreeMap;
use std::time::Duration;

use cube_core::Move;
use cube_solver::{SearchEvent, is_allowed_after, search_moves};

/// Deepest level stored in a search tree (the root is depth 0).
pub const TREE_STORE_DEPTH: usize = 4;
/// Maximum number of nodes stored per `(phase, root)` tree.
pub const MAX_TREE_NODES: usize = 6_000;
/// Maximum number of roots remembered per phase. Two-phase phase 2 creates a
/// fresh root for every phase-1 candidate it tries.
pub const MAX_ROOTS_PER_PHASE: usize = 32;
/// Number of depth buckets tracked in a phase dashboard.
pub const DASHBOARD_DEPTHS: usize = 64;

/// Aggregated progress statistics for one solver phase.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhaseDashboard {
    /// Latest depth bound reported for this phase.
    pub bound: u8,
    /// Depth of the latest sampled node.
    pub depth: u8,
    /// Deepest sampled node seen so far.
    pub max_depth_seen: u8,
    /// Number of sampled `NodeExpanded` events.
    pub sampled_events: u64,
    /// Sum of the sampling weights; an estimate of nodes seen in the phase.
    pub weighted_nodes: u64,
    /// Sampling-weighted node counts per depth.
    pub nodes_by_depth: [u64; DASHBOARD_DEPTHS],
    heuristic_sum: [u64; DASHBOARD_DEPTHS],
    heuristic_weight: [u64; DASHBOARD_DEPTHS],
}

impl Default for PhaseDashboard {
    fn default() -> Self {
        Self {
            bound: 0,
            depth: 0,
            max_depth_seen: 0,
            sampled_events: 0,
            weighted_nodes: 0,
            nodes_by_depth: [0; DASHBOARD_DEPTHS],
            heuristic_sum: [0; DASHBOARD_DEPTHS],
            heuristic_weight: [0; DASHBOARD_DEPTHS],
        }
    }
}

impl PhaseDashboard {
    fn record_depth_increase(&mut self, bound: u8) {
        self.bound = bound;
        self.depth = 0;
    }

    fn record_node(&mut self, depth: u8, bound: u8, heuristic: u8, weight: u64) {
        let bucket = (depth as usize).min(DASHBOARD_DEPTHS - 1);
        self.bound = bound;
        self.depth = depth;
        self.max_depth_seen = self.max_depth_seen.max(depth);
        self.sampled_events = self.sampled_events.saturating_add(1);
        self.weighted_nodes = self.weighted_nodes.saturating_add(weight);
        self.nodes_by_depth[bucket] = self.nodes_by_depth[bucket].saturating_add(weight);
        self.heuristic_sum[bucket] =
            self.heuristic_sum[bucket].saturating_add(u64::from(heuristic).saturating_mul(weight));
        self.heuristic_weight[bucket] = self.heuristic_weight[bucket].saturating_add(weight);
    }

    /// Sampling-weighted mean heuristic at `depth`, or `None` if no sampled
    /// node was seen at that depth.
    pub fn mean_heuristic(&self, depth: usize) -> Option<f32> {
        if depth >= DASHBOARD_DEPTHS {
            return None;
        }
        let weight = self.heuristic_weight[depth];
        if weight == 0 {
            None
        } else {
            Some(self.heuristic_sum[depth] as f32 / weight as f32)
        }
    }
}

/// One node of a sampled search tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeNode {
    /// Index of the parent node; `None` only for the root.
    pub parent: Option<usize>,
    /// Move that led to this node from its parent; `None` for the root.
    pub last_move: Option<Move>,
    pub depth: u8,
    /// Child node indices in insertion (search) order.
    pub children: Vec<usize>,
    /// Heuristic recorded when this node itself was sampled. `None` means the
    /// node is an implied prefix on the way to a sampled descendant.
    pub heuristic: Option<u8>,
    /// Number of sampled visits to this node.
    pub samples: u64,
    /// Latest depth bound under which this node was sampled.
    pub last_bound: u8,
}

/// A search tree rooted at one search root, limited to [`TREE_STORE_DEPTH`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchTree {
    pub nodes: Vec<TreeNode>,
    /// True if recording stopped adding new nodes because [`MAX_TREE_NODES`]
    /// was reached.
    pub truncated: bool,
}

impl Default for SearchTree {
    fn default() -> Self {
        Self::new()
    }
}

impl SearchTree {
    /// A tree containing only the root node.
    pub fn new() -> Self {
        Self {
            nodes: vec![TreeNode {
                parent: None,
                last_move: None,
                depth: 0,
                children: Vec::new(),
                heuristic: None,
                samples: 0,
                last_bound: 0,
            }],
            truncated: false,
        }
    }

    /// Record a sampled visit at `path` (moves from the root).
    ///
    /// Missing prefixes along a sampled path are created as implied nodes with
    /// no heuristic until their own visit is sampled. Paths deeper than
    /// [`TREE_STORE_DEPTH`] are truncated to that depth.
    pub fn record(&mut self, path: &[Move], heuristic: u8, bound: u8) {
        let limit = path.len().min(TREE_STORE_DEPTH);
        let mut current = 0usize;
        for (position, &mv) in path[..limit].iter().enumerate() {
            let existing = self.nodes[current]
                .children
                .iter()
                .copied()
                .find(|&child| self.nodes[child].last_move == Some(mv));
            if let Some(child) = existing {
                current = child;
                continue;
            }
            if self.nodes.len() >= MAX_TREE_NODES {
                self.truncated = true;
                return;
            }
            let index = self.nodes.len();
            self.nodes.push(TreeNode {
                parent: Some(current),
                last_move: Some(mv),
                depth: (position + 1) as u8,
                children: Vec::new(),
                heuristic: None,
                samples: 0,
                last_bound: 0,
            });
            self.nodes[current].children.push(index);
            current = index;
        }
        let node = &mut self.nodes[current];
        node.heuristic = Some(heuristic);
        node.samples = node.samples.saturating_add(1);
        node.last_bound = bound;
    }

    /// Moves from node `index` that were searched but did not lead to any
    /// observed child (pruned by the heuristic cutoff, or simply not sampled
    /// when the stream is sampled).
    pub fn pruned_moves(&self, index: usize, g1_only: bool) -> Vec<Move> {
        let Some(node) = self.nodes.get(index) else {
            return Vec::new();
        };
        // Implied nodes were never actually observed as expanded, and a node
        // sampled only at its depth bound reached the horizon without trying
        // children.
        if node.heuristic.is_none() || node.depth >= node.last_bound {
            return Vec::new();
        }
        search_moves(g1_only)
            .iter()
            .copied()
            .filter(|&mv| is_allowed_after(node.last_move, mv) && !self.has_child(index, mv))
            .collect()
    }

    fn has_child(&self, index: usize, mv: Move) -> bool {
        self.nodes[index]
            .children
            .iter()
            .any(|&child| self.nodes[child].last_move == Some(mv))
    }

    /// Node indices along `path` starting at the root, stopping before the
    /// first move that is missing from the tree or beyond `max_depth`.
    pub fn path_indices(&self, path: &[Move], max_depth: u8) -> Vec<usize> {
        let mut indices = vec![0];
        let mut current = 0usize;
        for &mv in path.iter().take(max_depth as usize) {
            let Some(&child) = self.nodes[current]
                .children
                .iter()
                .find(|&&child| self.nodes[child].last_move == Some(mv))
            else {
                break;
            };
            indices.push(child);
            current = child;
        }
        indices
    }
}

/// A node placed in a tidy tree layout. `x` is in leaf units: leaves occupy
/// consecutive integers `0, 1, 2, ...` from left to right and every parent is
/// centered over its children.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TreeLayoutNode {
    pub index: usize,
    pub x: f32,
    pub depth: u8,
}

/// Tidy layout for the visible part of a [`SearchTree`].
#[derive(Clone, Debug, PartialEq)]
pub struct TreeLayout {
    /// Nodes in post-order (children before their parent).
    pub nodes: Vec<TreeLayoutNode>,
    pub leaf_count: usize,
    pub max_depth: u8,
}

/// Lay out the tree down to `max_depth`, ignoring deeper nodes.
pub fn layout_tree(tree: &SearchTree, max_depth: u8) -> TreeLayout {
    let mut layout = TreeLayout {
        nodes: Vec::new(),
        leaf_count: 0,
        max_depth: 0,
    };
    if tree.nodes.is_empty() {
        return layout;
    }
    let mut next_leaf = 0.0f32;
    place_node(tree, 0, max_depth, &mut next_leaf, &mut layout);
    layout.leaf_count = next_leaf.round() as usize;
    layout
}

fn place_node(
    tree: &SearchTree,
    index: usize,
    max_depth: u8,
    next_leaf: &mut f32,
    layout: &mut TreeLayout,
) -> f32 {
    let node = &tree.nodes[index];
    layout.max_depth = layout.max_depth.max(node.depth);
    let children: Vec<usize> = if node.depth < max_depth {
        node.children
            .iter()
            .copied()
            .filter(|&child| tree.nodes[child].depth <= max_depth)
            .collect()
    } else {
        Vec::new()
    };
    let x = if children.is_empty() {
        let x = *next_leaf;
        *next_leaf += 1.0;
        x
    } else {
        let mut total = 0.0;
        for &child in &children {
            total += place_node(tree, child, max_depth, next_leaf, layout);
        }
        total / children.len() as f32
    };
    layout.nodes.push(TreeLayoutNode {
        index,
        x,
        depth: node.depth,
    });
    x
}

/// Dashboard and sampled trees for one solver phase.
#[derive(Clone, Debug)]
pub struct PhaseVisuals {
    pub phase: u8,
    pub name: &'static str,
    pub dashboard: PhaseDashboard,
    pub trees: BTreeMap<u32, SearchTree>,
    /// Most recently active search root within this phase.
    pub latest_root: u32,
    /// Path of the latest sampled node (relative to its root).
    pub current_path: Vec<Move>,
}

impl PhaseVisuals {
    fn new(phase: u8, name: &'static str) -> Self {
        Self {
            phase,
            name,
            dashboard: PhaseDashboard::default(),
            trees: BTreeMap::new(),
            latest_root: 0,
            current_path: Vec::new(),
        }
    }

    /// Tree for the most recently active root, if any event has created one.
    pub fn latest_tree(&self) -> Option<&SearchTree> {
        self.trees.get(&self.latest_root)
    }

    /// Whether phase-2-style `G1`-only moves apply to this phase's tree.
    pub fn g1_only(&self) -> bool {
        self.phase == 2
    }

    fn ensure_tree(&mut self, root: u32) -> &mut SearchTree {
        if !self.trees.contains_key(&root) {
            if self.trees.len() >= MAX_ROOTS_PER_PHASE
                && let Some(&oldest) = self.trees.keys().next()
                && oldest != root
            {
                self.trees.remove(&oldest);
            }
            self.trees.insert(root, SearchTree::new());
        }
        self.trees
            .get_mut(&root)
            .expect("tree was just inserted or already present")
    }

    fn on_depth_increased(&mut self, root: u32, bound: u8) {
        self.dashboard.record_depth_increase(bound);
        self.ensure_tree(root);
        if self.latest_root != root {
            self.current_path.clear();
        }
        self.latest_root = root;
    }

    fn on_node(&mut self, root: u32, path: &[Move], heuristic: u8, bound: u8, weight: u64) {
        let depth = path.len().min(u8::MAX as usize) as u8;
        self.dashboard.record_node(depth, bound, heuristic, weight);
        self.ensure_tree(root).record(path, heuristic, bound);
        self.latest_root = root;
        self.current_path.clear();
        self.current_path.extend_from_slice(path);
    }
}

/// All visualization data captured from one solve attempt.
#[derive(Clone, Debug, Default)]
pub struct SearchVisuals {
    /// Phases in the order they started.
    pub phases: Vec<PhaseVisuals>,
    /// Phase currently shown in the visuals panel.
    pub selected_phase: Option<u8>,
    /// Latest global node count reported by any event.
    pub total_nodes: u64,
    /// Solve time so far (or the final solve time once finished).
    pub elapsed: Duration,
    /// True once the worker has returned a result or an error.
    pub finished: bool,
    /// Sampling interval reported by the latest node event (1 = every node).
    pub sample_every: u64,
}

impl SearchVisuals {
    /// Clear all captured data, e.g. when a new solve starts or the cube is
    /// scrambled/reset.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Select a phase tab. The default is the first phase that starts.
    pub fn select_phase(&mut self, phase: u8) {
        self.selected_phase = Some(phase);
    }

    pub fn phase(&self, phase: u8) -> Option<&PhaseVisuals> {
        self.phases.iter().find(|entry| entry.phase == phase)
    }

    pub fn selected(&self) -> Option<&PhaseVisuals> {
        self.selected_phase.and_then(|phase| self.phase(phase))
    }

    /// Average nodes per second over the elapsed solve time.
    pub fn nodes_per_second(&self) -> f64 {
        let seconds = self.elapsed.as_secs_f64();
        if seconds <= 0.0 {
            0.0
        } else {
            self.total_nodes as f64 / seconds
        }
    }

    fn phase_entry(&mut self, phase: u8, name: &'static str) -> &mut PhaseVisuals {
        if let Some(position) = self.phases.iter().position(|entry| entry.phase == phase) {
            if self.phases[position].name == "Search" && name != "Search" {
                self.phases[position].name = name;
            }
            return &mut self.phases[position];
        }
        self.phases.push(PhaseVisuals::new(phase, name));
        if self.selected_phase.is_none() {
            self.selected_phase = Some(phase);
        }
        self.phases.last_mut().expect("just pushed a phase")
    }

    fn phase_mut(&mut self, phase: u8) -> &mut PhaseVisuals {
        self.phase_entry(phase, "Search")
    }

    /// Fold one solver event into the captured visuals.
    pub fn on_event(&mut self, event: &SearchEvent) {
        match event {
            SearchEvent::PhaseStarted { phase, name } => {
                self.phase_entry(*phase, name);
            }
            SearchEvent::DepthIncreased {
                phase,
                root,
                bound,
                nodes,
            } => {
                self.total_nodes = *nodes;
                self.phase_mut(*phase).on_depth_increased(*root, *bound);
            }
            SearchEvent::NodeExpanded {
                phase,
                root,
                bound,
                heuristic,
                path,
                nodes,
                sample_weight,
                ..
            } => {
                self.total_nodes = *nodes;
                self.sample_every = *sample_weight;
                self.phase_mut(*phase).on_node(
                    *root,
                    path.as_slice(),
                    *heuristic,
                    *bound,
                    *sample_weight,
                );
            }
            SearchEvent::SolutionFound { nodes, .. } => {
                self.total_nodes = *nodes;
            }
        }
    }

    /// Mark the solve as successfully finished with its final stats.
    pub fn finish_success(&mut self, nodes: u64, elapsed: Duration) {
        self.total_nodes = nodes;
        self.elapsed = elapsed;
        self.finished = true;
    }

    /// Mark the solve as stopped (error, node limit, or cancelled worker) with
    /// the latest progress it reported.
    pub fn finish_stopped(&mut self, nodes: u64, elapsed: Duration) {
        self.total_nodes = nodes.max(self.total_nodes);
        self.elapsed = elapsed;
        self.finished = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cube_solver::MovePath;

    fn node_event(
        phase: u8,
        root: u32,
        path: &[Move],
        heuristic: u8,
        bound: u8,
        nodes: u64,
        weight: u64,
    ) -> SearchEvent {
        SearchEvent::NodeExpanded {
            phase,
            root,
            depth: path.len() as u8,
            bound,
            heuristic,
            last_move: path.last().copied(),
            path: MovePath::from_moves(path),
            nodes,
            sample_weight: weight,
        }
    }

    #[test]
    fn tree_records_paths_with_implied_prefixes() {
        let mut tree = SearchTree::new();
        assert_eq!(tree.nodes.len(), 1);
        assert_eq!(tree.nodes[0].heuristic, None);

        tree.record(&[Move::R, Move::U], 4, 6);
        assert_eq!(tree.nodes.len(), 3);
        let r = &tree.nodes[1];
        let u = &tree.nodes[2];
        assert_eq!(r.last_move, Some(Move::R));
        assert_eq!(r.depth, 1);
        assert_eq!(r.parent, Some(0));
        assert_eq!(r.children, vec![2]);
        assert_eq!(r.heuristic, None, "R was never sampled directly");
        assert_eq!(u.parent, Some(1));
        assert_eq!(u.last_move, Some(Move::U));
        assert_eq!(u.heuristic, Some(4));
        assert_eq!(u.samples, 1);
        assert_eq!(u.last_bound, 6);

        // A second visit updates counters and bound without duplicating nodes.
        tree.record(&[Move::R, Move::U], 4, 7);
        assert_eq!(tree.nodes.len(), 3);
        assert_eq!(tree.nodes[2].samples, 2);
        assert_eq!(tree.nodes[2].last_bound, 7);

        // A root visit attaches data to node 0.
        tree.record(&[], 6, 7);
        assert_eq!(tree.nodes[0].heuristic, Some(6));
        assert_eq!(tree.nodes[0].samples, 1);
        assert_eq!(tree.nodes[0].last_bound, 7);

        // Paths deeper than TREE_STORE_DEPTH are cut at the stored depth.
        let deep = [Move::F, Move::D, Move::L, Move::B, Move::U, Move::R];
        tree.record(&deep, 3, 9);
        assert!(
            tree.nodes
                .iter()
                .all(|node| node.depth <= TREE_STORE_DEPTH as u8)
        );
        let stored: Vec<Move> = tree.nodes[tree.nodes.len() - 1]
            .last_move
            .into_iter()
            .collect();
        assert_eq!(stored, vec![Move::B]);
        assert_eq!(tree.path_indices(&deep, TREE_STORE_DEPTH as u8).len(), 5);
    }

    #[test]
    fn tree_truncates_when_node_cap_is_reached() {
        let mut tree = SearchTree::new();
        let mut recorded = 0usize;
        'outer: for a in Move::ALL {
            for b in Move::ALL {
                for c in Move::ALL {
                    for d in Move::ALL {
                        tree.record(&[a, b, c, d], 3, 8);
                        recorded += 1;
                        if tree.truncated {
                            break 'outer;
                        }
                    }
                }
            }
        }
        assert!(
            tree.truncated,
            "expected the cap to be hit ({recorded} records)"
        );
        assert_eq!(tree.nodes.len(), MAX_TREE_NODES);
    }

    #[test]
    fn pruned_moves_exclude_observed_children_and_horizon_nodes() {
        let mut tree = SearchTree::new();
        tree.record(&[], 6, 7);
        assert_eq!(tree.pruned_moves(0, false).len(), 18);
        assert_eq!(tree.pruned_moves(0, true).len(), 10);

        tree.record(&[Move::R], 5, 7);
        let pruned_root = tree.pruned_moves(0, false);
        assert_eq!(pruned_root.len(), 17);
        assert!(!pruned_root.contains(&Move::R));

        // After R, same-face moves and R -> L are not allowed.
        let allowed_after_r = Move::ALL
            .into_iter()
            .filter(|&mv| is_allowed_after(Some(Move::R), mv))
            .count();
        assert_eq!(tree.pruned_moves(1, false).len(), allowed_after_r);

        tree.record(&[Move::R, Move::U], 4, 7);
        assert_eq!(tree.pruned_moves(1, false).len(), allowed_after_r - 1);

        // A node sampled only at its depth bound has no tried children.
        tree.record(&[Move::F], 2, 1);
        let f_index = tree.nodes[0]
            .children
            .iter()
            .copied()
            .find(|&child| tree.nodes[child].last_move == Some(Move::F))
            .unwrap();
        assert!(tree.pruned_moves(f_index, false).is_empty());

        // Implied nodes never had their own visit, so nothing is inferred.
        tree.record(&[Move::D, Move::B], 1, 7);
        let d_index = tree.nodes[0]
            .children
            .iter()
            .copied()
            .find(|&child| tree.nodes[child].last_move == Some(Move::D))
            .unwrap();
        assert_eq!(tree.nodes[d_index].heuristic, None);
        assert!(tree.pruned_moves(d_index, false).is_empty());

        assert!(tree.pruned_moves(999, false).is_empty());
    }

    #[test]
    fn dashboard_accumulates_weighted_depth_stats() {
        let mut dashboard = PhaseDashboard::default();
        dashboard.record_node(0, 9, 6, 1024);
        dashboard.record_node(2, 9, 4, 1024);
        dashboard.record_node(2, 10, 2, 1024);
        dashboard.record_depth_increase(11);

        assert_eq!(dashboard.bound, 11);
        assert_eq!(dashboard.depth, 0);
        assert_eq!(dashboard.sampled_events, 3);
        assert_eq!(dashboard.weighted_nodes, 3072);
        assert_eq!(dashboard.max_depth_seen, 2);
        assert_eq!(dashboard.nodes_by_depth[0], 1024);
        assert_eq!(dashboard.nodes_by_depth[2], 2048);
        assert_eq!(dashboard.mean_heuristic(0), Some(6.0));
        assert_eq!(dashboard.mean_heuristic(1), None);
        assert_eq!(dashboard.mean_heuristic(2), Some(3.0));
        assert_eq!(dashboard.mean_heuristic(DASHBOARD_DEPTHS), None);
    }

    #[test]
    fn visuals_fold_events_and_keep_the_first_phase_selected() {
        let mut visuals = SearchVisuals::default();
        visuals.on_event(&SearchEvent::PhaseStarted {
            phase: 1,
            name: "Phase 1",
        });
        assert_eq!(visuals.selected_phase, Some(1));

        visuals.on_event(&SearchEvent::DepthIncreased {
            phase: 1,
            root: 0,
            bound: 8,
            nodes: 0,
        });
        visuals.on_event(&node_event(1, 0, &[], 6, 8, 1, 64));
        visuals.on_event(&node_event(1, 0, &[Move::R, Move::U], 4, 8, 65, 64));
        assert_eq!(visuals.total_nodes, 65);
        assert_eq!(visuals.sample_every, 64);
        let phase1 = visuals.selected().expect("phase 1 selected");
        assert_eq!(phase1.name, "Phase 1");
        assert_eq!(phase1.dashboard.bound, 8);
        assert_eq!(phase1.dashboard.depth, 2);
        assert_eq!(phase1.current_path, vec![Move::R, Move::U]);
        assert_eq!(phase1.trees.len(), 1);
        assert_eq!(phase1.latest_tree().unwrap().nodes.len(), 3);

        // Phase 2 starts, but the first phase stays selected until the user
        // picks another tab.
        visuals.on_event(&SearchEvent::PhaseStarted {
            phase: 2,
            name: "Phase 2",
        });
        visuals.on_event(&SearchEvent::DepthIncreased {
            phase: 2,
            root: 3,
            bound: 5,
            nodes: 65,
        });
        visuals.on_event(&node_event(2, 3, &[Move::R2], 4, 5, 66, 64));
        visuals.on_event(&SearchEvent::DepthIncreased {
            phase: 2,
            root: 4,
            bound: 3,
            nodes: 66,
        });
        visuals.on_event(&node_event(2, 4, &[Move::U, Move::R2], 2, 3, 67, 64));
        assert_eq!(visuals.selected_phase, Some(1));
        assert_eq!(visuals.phases.len(), 2);

        visuals.select_phase(2);
        let phase2 = visuals.selected().expect("phase 2 selected");
        assert_eq!(phase2.latest_root, 4);
        assert_eq!(phase2.current_path, vec![Move::U, Move::R2]);
        assert_eq!(phase2.dashboard.bound, 3);
        assert_eq!(phase2.trees.len(), 2);
        assert_eq!(phase2.latest_tree().unwrap().nodes.len(), 3);
        assert!(phase2.g1_only());
        assert!(!visuals.phase(1).unwrap().g1_only());

        visuals.on_event(&SearchEvent::SolutionFound {
            moves: vec![Move::R2],
            nodes: 70,
            elapsed: Duration::from_secs(2),
        });
        visuals.finish_success(70, Duration::from_secs(2));
        assert_eq!(visuals.total_nodes, 70);
        assert_eq!(visuals.elapsed, Duration::from_secs(2));
        assert_eq!(visuals.nodes_per_second(), 35.0);
        assert!(visuals.finished);

        visuals.reset();
        assert!(visuals.phases.is_empty());
        assert_eq!(visuals.selected_phase, None);
        assert_eq!(visuals.total_nodes, 0);
        assert!(!visuals.finished);
    }

    #[test]
    fn visuals_evict_old_roots_but_keep_the_latest() {
        let mut visuals = SearchVisuals::default();
        visuals.on_event(&SearchEvent::PhaseStarted {
            phase: 2,
            name: "Phase 2",
        });
        for root in 0..(MAX_ROOTS_PER_PHASE as u32 + 10) {
            visuals.on_event(&SearchEvent::DepthIncreased {
                phase: 2,
                root,
                bound: 5,
                nodes: u64::from(root),
            });
        }
        let phase = visuals.selected().unwrap();
        assert_eq!(phase.trees.len(), MAX_ROOTS_PER_PHASE);
        assert_eq!(phase.latest_root, MAX_ROOTS_PER_PHASE as u32 + 9);
        assert!(phase.trees.contains_key(&phase.latest_root));
        assert_eq!(
            phase.latest_tree().unwrap().nodes.len(),
            1,
            "latest root tree should exist"
        );
    }

    #[test]
    fn finish_stopped_keeps_the_best_node_count() {
        let mut visuals = SearchVisuals::default();
        visuals.on_event(&SearchEvent::PhaseStarted {
            phase: 1,
            name: "IDA*",
        });
        visuals.on_event(&node_event(1, 0, &[], 5, 5, 100, 1));
        visuals.finish_stopped(42, Duration::from_millis(10));
        assert_eq!(visuals.total_nodes, 100);
        assert!(visuals.finished);
        assert_eq!(visuals.elapsed, Duration::from_millis(10));
    }

    #[test]
    fn layout_centers_parents_and_counts_leaves() {
        let mut tree = SearchTree::new();
        tree.record(&[Move::U], 5, 6);
        tree.record(&[Move::R], 5, 6);
        tree.record(&[Move::U, Move::F], 4, 6);
        tree.record(&[Move::U, Move::B], 4, 6);
        tree.record(&[Move::R, Move::U], 4, 6);
        tree.record(&[Move::R, Move::D], 4, 6);
        tree.record(&[Move::R, Move::F], 4, 6);

        let layout = layout_tree(&tree, 2);
        assert_eq!(layout.leaf_count, 5);
        assert_eq!(layout.max_depth, 2);
        assert_eq!(layout.nodes.len(), tree.nodes.len());

        let find = |tree: &SearchTree, path: &[Move]| -> TreeLayoutNode {
            let index = *tree.path_indices(path, 2).last().unwrap();
            *layout
                .nodes
                .iter()
                .find(|node| node.index == index)
                .unwrap()
        };
        assert_eq!(find(&tree, &[Move::U, Move::F]).x, 0.0);
        assert_eq!(find(&tree, &[Move::U, Move::B]).x, 1.0);
        assert_eq!(find(&tree, &[Move::U]).x, 0.5);
        assert_eq!(find(&tree, &[Move::R, Move::U]).x, 2.0);
        assert_eq!(find(&tree, &[Move::R, Move::D]).x, 3.0);
        assert_eq!(find(&tree, &[Move::R, Move::F]).x, 4.0);
        assert_eq!(find(&tree, &[Move::R]).x, 3.0);
        assert_eq!(find(&tree, &[]).x, (0.5 + 3.0) / 2.0);

        // At depth 1 the children are leaves; the root is the midpoint.
        let shallow = layout_tree(&tree, 1);
        assert_eq!(shallow.leaf_count, 2);
        assert_eq!(shallow.max_depth, 1);
        assert_eq!(shallow.nodes.len(), 3);
        let root = shallow.nodes.iter().find(|node| node.depth == 0).unwrap();
        assert_eq!(root.x, 0.5);

        // Depth 0 sees only the root.
        let root_only = layout_tree(&tree, 0);
        assert_eq!(root_only.leaf_count, 1);
        assert_eq!(root_only.nodes.len(), 1);

        // Path lookup stops at the first missing move.
        assert_eq!(tree.path_indices(&[Move::U, Move::R], 2).len(), 2);
        assert_eq!(tree.path_indices(&[Move::F], 2), vec![0]);
    }
}
