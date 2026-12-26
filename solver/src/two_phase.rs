//! Kociemba-style two-phase solver.
//!
//! Phase 1 reaches the subgroup `G1 = <U, D, R2, L2, F2, B2>` using all 18
//! moves and the phase-1 pruning tables. Phase 2 solves the resulting `G1`
//! state using only the 10 `G1` moves and the phase-2 pruning tables.
//!
//! The implementation enumerates phase-1 solutions in increasing length
//! (first-entry splits into `G1`) and runs a phase-2 IDA* from every candidate.
//! To keep the search fast it uses Kociemba's practical bounds:
//!
//! - phase 1 depth is capped at 12 (the diameter of the phase-1 coset space),
//! - phase 2 from a phase-1 split is capped at 10 moves by default,
//! - the solver targets a total length of 20 moves and, if that target cannot
//!   be met, retries with a larger target and a relaxed phase-2 cap up to
//!   `max_depth` (24 by default).
//!
//! Unlike the optimal solver mode of Cube Explorer, this solver does not
//! explore phase-1 paths that pass through `G1` and leave it again, and it
//! returns the first solution found for a target rather than proving global
//! optimality. That is the usual fast two-phase mode: random cubes are solved
//! in roughly 20 moves in milliseconds.

use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use cube_core::coords::{
    CornerPerm, Flip, MoveTable, SlicePerm, SlicePos, Twist, UdEdgePerm, corner_perm_move_table,
    flip_move_table, slice_perm_move_table, slice_pos_move_table, twist_move_table,
    ud_edge_perm_move_table,
};
use cube_core::{Coordinate, Cube, Move};

use crate::events::Reporter;
use crate::pruning::PruningTables;
use crate::search::is_allowed_after;
use crate::{PhaseSolution, SearchEvent, SearchStats, Solution, SolveError, Solver};

const PHASE1: u8 = 1;
const PHASE2: u8 = 2;
const PHASE1_NAME: &str = "Phase 1 (reach G1)";
const PHASE2_NAME: &str = "Phase 2 (solve G1)";
const MAX_PATH: usize = 64;
const MAX_LIMIT: u8 = MAX_PATH as u8 - 1;
/// The diameter of `G1` in the half-turn metric for phase-2 moves.
const MAX_PHASE2_DEPTH: u8 = 18;
/// `SlicePos` index of the solved cube.
const SLICE_SOLVED: usize = 494;

/// Two-phase (Kociemba-style) solver.
#[derive(Clone)]
pub struct TwoPhaseSolver {
    tables: &'static PruningTables,
    target_depth: u8,
    max_depth: u8,
    max_phase1_depth: u8,
    phase2_limit: u8,
    max_nodes: u64,
    sample_every: u64,
}

impl TwoPhaseSolver {
    /// Create a solver with the default configuration:
    ///
    /// - initial target length 20, hard maximum 24,
    /// - maximum phase-1 depth 12,
    /// - phase-2 cap 10 moves (relaxed when the target is escalated),
    /// - 200 million nodes,
    /// - every 1024th node reported as an event.
    pub fn new() -> Self {
        Self {
            tables: PruningTables::global(),
            target_depth: 20,
            max_depth: 24,
            max_phase1_depth: 12,
            phase2_limit: 10,
            max_nodes: 200_000_000,
            sample_every: 1024,
        }
    }

    /// Use a specific set of pruning tables.
    pub fn with_tables(mut self, tables: &'static PruningTables) -> Self {
        self.tables = tables;
        self
    }

    /// Initial total-length target. If no solution meets it, the solver
    /// escalates one move at a time up to [`Self::with_max_depth`].
    pub fn with_target_depth(mut self, depth: u8) -> Self {
        self.target_depth = depth.min(MAX_LIMIT);
        self
    }

    /// Hard maximum solution length and largest escalated target (capped at 63).
    pub fn with_max_depth(mut self, depth: u8) -> Self {
        self.max_depth = depth.min(MAX_LIMIT);
        self
    }

    /// Maximum phase-1 depth (capped at 63; values above 12 add paths that
    /// re-enter `G1` after leaving it, which this implementation prunes).
    pub fn with_max_phase1_depth(mut self, depth: u8) -> Self {
        self.max_phase1_depth = depth.min(MAX_LIMIT);
        self
    }

    /// Cap on the phase-2 search length from a phase-1 split. The target can
    /// relax this cap when escalating. A root already in `G1` is always
    /// solved up to the full phase-2 diameter, ignoring this cap.
    pub fn with_phase2_limit(mut self, limit: u8) -> Self {
        self.phase2_limit = limit.min(MAX_PHASE2_DEPTH);
        self
    }

    /// Abort after visiting more than `max_nodes` nodes.
    pub fn with_max_nodes(mut self, max_nodes: u64) -> Self {
        self.max_nodes = max_nodes;
        self
    }

    /// Emit every `sample_every`-th visited node as a `NodeExpanded` event.
    pub fn with_sample_every(mut self, sample_every: u64) -> Self {
        self.sample_every = sample_every.max(1);
        self
    }
}

impl Default for TwoPhaseSolver {
    fn default() -> Self {
        Self::new()
    }
}

impl Solver for TwoPhaseSolver {
    fn name(&self) -> &'static str {
        "Two-phase"
    }

    fn solve(&self, state: &Cube, events: &Sender<SearchEvent>) -> Result<Solution, SolveError> {
        state.validate().map_err(SolveError::InvalidState)?;

        let reporter = Reporter::new(events, self.sample_every);
        if state.is_solved() {
            reporter.phase_started(PHASE1, PHASE1_NAME);
            let solution = Solution {
                moves: Vec::new(),
                phases: Vec::new(),
                stats: SearchStats {
                    nodes_expanded: 0,
                    elapsed: reporter.elapsed(),
                },
            };
            reporter.solution_found(&solution.moves);
            return Ok(solution);
        }

        let twist0 = Twist::from_cube(state).expect("twist").index();
        let flip0 = Flip::from_cube(state).expect("flip").index();
        let slice0 = SlicePos::from_cube(state).expect("slice").index();
        let corner0 = CornerPerm::from_cube(state).expect("corner perm").index();
        let root_in_g1 = twist0 == 0 && flip0 == 0 && slice0 == SLICE_SOLVED;

        let mut search = Search {
            reporter,
            tables: self.tables,
            twist_moves: twist_move_table(),
            flip_moves: flip_move_table(),
            slice_moves: slice_pos_move_table(),
            corner_moves: corner_perm_move_table(),
            slice_perm_moves: slice_perm_move_table(),
            ud_edge_moves: ud_edge_perm_move_table(),
            input: *state,
            max_nodes: self.max_nodes,
            limit_hit: false,
            phase2_started: false,
            target: 0,
            phase2_cap: 0,
            path1: [Move::U; MAX_PATH],
            path2: [Move::U; MAX_PATH],
            phase2_solution_len: None,
            found: None,
            phase1_nodes: 0,
            phase2_nodes: 0,
            phase2_elapsed: Duration::ZERO,
            next_phase2_root: 0,
        };

        if root_in_g1 {
            let slice_perm = SlicePerm::from_cube(state)
                .expect("G1 state has a slice permutation")
                .index();
            let ud_edges = UdEdgePerm::from_cube(state)
                .expect("G1 state has a UD-edge permutation")
                .index();

            search.reporter.phase_started(PHASE2, PHASE2_NAME);
            search.phase2_started = true;
            let limit = MAX_PHASE2_DEPTH.min(self.max_depth);
            let phase2_len = search.phase2_ida(0, corner0, slice_perm, ud_edges, limit);
            if search.limit_hit {
                return Err(SolveError::LimitExceeded {
                    depth: limit,
                    nodes: search.reporter.nodes(),
                });
            }
            if let Some(phase2_len) = phase2_len {
                search.found = Some(FoundLengths {
                    phase1_len: 0,
                    phase2_len,
                });
                return Ok(search.finish());
            }
            return Err(SolveError::LimitExceeded {
                depth: limit,
                nodes: search.reporter.nodes(),
            });
        }

        search.reporter.phase_started(PHASE1, PHASE1_NAME);
        let h1_root = self.tables.h1(twist0, flip0, slice0);
        let start_target = self.target_depth.min(self.max_depth);
        let mut target = start_target;
        while target <= self.max_depth {
            let extra = target - start_target;
            let phase2_cap = self
                .phase2_limit
                .saturating_add(extra)
                .min(MAX_PHASE2_DEPTH);
            search.target = target;
            search.phase2_cap = phase2_cap;

            let max_bound = target.min(self.max_phase1_depth).min(MAX_LIMIT);
            let mut bound = h1_root;
            while bound <= max_bound {
                search.reporter.depth_increased(PHASE1, 0, bound);
                let stopped = search.phase1_dfs(0, bound, twist0, flip0, slice0, None);
                if stopped {
                    if search.limit_hit {
                        return Err(SolveError::LimitExceeded {
                            depth: target,
                            nodes: search.reporter.nodes(),
                        });
                    }
                    if search.found.is_some() {
                        return Ok(search.finish());
                    }
                }
                bound += 1;
            }
            target += 1;
        }

        Err(SolveError::LimitExceeded {
            depth: self.max_depth,
            nodes: search.reporter.nodes(),
        })
    }
}

struct FoundLengths {
    phase1_len: u8,
    phase2_len: u8,
}

struct Search<'a> {
    reporter: Reporter<'a>,
    tables: &'static PruningTables,
    twist_moves: &'static MoveTable,
    flip_moves: &'static MoveTable,
    slice_moves: &'static MoveTable,
    corner_moves: &'static MoveTable,
    slice_perm_moves: &'static MoveTable,
    ud_edge_moves: &'static MoveTable,
    input: Cube,
    max_nodes: u64,
    limit_hit: bool,
    phase2_started: bool,
    target: u8,
    phase2_cap: u8,
    path1: [Move; MAX_PATH],
    path2: [Move; MAX_PATH],
    phase2_solution_len: Option<u8>,
    found: Option<FoundLengths>,
    phase1_nodes: u64,
    phase2_nodes: u64,
    phase2_elapsed: Duration,
    next_phase2_root: u32,
}

impl Search<'_> {
    fn finish(self) -> Solution {
        let lengths = self.found.expect("finish called without a solution");
        let raw_phase1_len = lengths.phase1_len as usize;
        let raw_phase2_len = lengths.phase2_len as usize;

        // Phase 1 and phase 2 each produce canonical moves, but the move at
        // the boundary between them can share a face with the other side's
        // boundary move. Merge such moves (assigning a merged move to phase 1)
        // so the final solution has no consecutive same-face turns. This can
        // also cancel both boundary moves and expose another pair, so repeat
        // until the boundary is stable.
        let mut merged: Vec<(Move, bool)> = Vec::with_capacity(raw_phase1_len + raw_phase2_len);
        merged.extend(self.path1[..raw_phase1_len].iter().map(|&m| (m, true)));
        for &m in &self.path2[..raw_phase2_len] {
            if let Some((last, _)) = merged.last_mut()
                && last.face() == m.face()
            {
                let turns = last.turns() + m.turns();
                if turns.is_multiple_of(4) {
                    merged.pop();
                } else {
                    *last = Move::new(last.face(), turns % 4);
                }
                continue;
            }
            merged.push((m, false));
        }

        let phase1_len = merged
            .iter()
            .take_while(|(_, in_phase1)| *in_phase1)
            .count();
        let moves: Vec<Move> = merged.into_iter().map(|(m, _)| m).collect();
        let phase2_len = moves.len() - phase1_len;

        let total_elapsed = self.reporter.elapsed();
        self.reporter.solution_found(&moves);

        let phase2_elapsed = self.phase2_elapsed.min(total_elapsed);
        let phase1_elapsed = total_elapsed.saturating_sub(phase2_elapsed);

        let mut phases = Vec::new();
        if phase1_len > 0 {
            phases.push(PhaseSolution {
                name: PHASE1_NAME,
                range: 0..phase1_len,
                nodes: self.phase1_nodes,
                elapsed: phase1_elapsed,
            });
        }
        if phase2_len > 0 {
            phases.push(PhaseSolution {
                name: PHASE2_NAME,
                range: phase1_len..phase1_len + phase2_len,
                nodes: self.phase2_nodes,
                elapsed: phase2_elapsed,
            });
        }

        Solution {
            moves,
            phases,
            stats: SearchStats {
                nodes_expanded: self.reporter.nodes(),
                elapsed: total_elapsed,
            },
        }
    }

    /// Phase-1 IDA* node. Returns `true` to stop the whole search (solution
    /// found or node limit hit).
    #[allow(clippy::too_many_arguments)]
    fn phase1_dfs(
        &mut self,
        depth: u8,
        bound: u8,
        twist: usize,
        flip: usize,
        slice: usize,
        last_move: Option<Move>,
    ) -> bool {
        let heuristic = self.tables.h1(twist, flip, slice);
        self.phase1_nodes += 1;
        let nodes = self.reporter.visit(
            PHASE1,
            0,
            depth,
            bound,
            heuristic,
            last_move,
            &self.path1[..depth as usize],
        );
        if nodes > self.max_nodes {
            self.limit_hit = true;
            return true;
        }

        let in_g1 = twist == 0 && flip == 0 && slice == SLICE_SOLVED;
        if in_g1 {
            // Only split at the depth where this G1 state is first reached.
            // Shallower G1 nodes were already offered to phase 2 during the
            // iterative-deepening pass for their own depth.
            if depth == bound {
                return self.try_phase2(depth);
            }
            return false;
        }
        if depth == bound {
            return false;
        }

        let next_depth = depth + 1;
        for m in Move::ALL {
            if !is_allowed_after(last_move, m) {
                continue;
            }
            let next_twist = self.twist_moves.apply(twist, m);
            let next_flip = self.flip_moves.apply(flip, m);
            let next_slice = self.slice_moves.apply(slice, m);
            if next_depth.saturating_add(self.tables.h1(next_twist, next_flip, next_slice)) > bound
            {
                continue;
            }
            self.path1[depth as usize] = m;
            if self.phase1_dfs(
                next_depth,
                bound,
                next_twist,
                next_flip,
                next_slice,
                Some(m),
            ) {
                return true;
            }
            if self.limit_hit {
                return true;
            }
        }
        false
    }

    /// Try to solve the G1 state at the current phase-1 leaf with phase 2.
    fn try_phase2(&mut self, phase1_len: u8) -> bool {
        let mut cube = self.input;
        cube.apply_moves(&self.path1[..phase1_len as usize]);
        let corner = CornerPerm::from_cube(&cube).expect("corner perm").index();
        let slice_perm = SlicePerm::from_cube(&cube)
            .expect("phase-1 leaf must lie in G1")
            .index();
        let ud_edges = UdEdgePerm::from_cube(&cube)
            .expect("phase-1 leaf must lie in G1")
            .index();

        if !self.phase2_started {
            self.phase2_started = true;
            self.reporter.phase_started(PHASE2, PHASE2_NAME);
        }

        let root = self.next_phase2_root;
        self.next_phase2_root = self.next_phase2_root.wrapping_add(1);

        let limit = self.phase2_cap.min(self.target.saturating_sub(phase1_len));
        let Some(phase2_len) = self.phase2_ida(root, corner, slice_perm, ud_edges, limit) else {
            return self.limit_hit;
        };
        self.found = Some(FoundLengths {
            phase1_len,
            phase2_len,
        });
        true
    }

    /// Iterative-deepening phase-2 search up to `limit` moves. Returns the
    /// shortest phase-2 solution length, or `None` if none exists within the
    /// limit (or the node limit was hit).
    fn phase2_ida(
        &mut self,
        root: u32,
        corner: usize,
        slice_perm: usize,
        ud_edges: usize,
        limit: u8,
    ) -> Option<u8> {
        let heuristic = self.tables.h2(corner, slice_perm, ud_edges);
        if heuristic > limit {
            return None;
        }

        let started = Instant::now();
        let mut result = None;
        let mut bound = heuristic;
        loop {
            self.reporter.depth_increased(PHASE2, root, bound);
            self.phase2_solution_len = None;
            let stopped = self.phase2_dfs(root, 0, bound, corner, slice_perm, ud_edges, None);
            if stopped {
                if !self.limit_hit {
                    result = self.phase2_solution_len;
                }
                break;
            }
            if bound >= limit {
                break;
            }
            bound += 1;
        }
        self.phase2_elapsed += started.elapsed();
        result
    }

    /// Phase-2 IDA* node (moves restricted to `G1`). Returns `true` to stop.
    #[allow(clippy::too_many_arguments)]
    fn phase2_dfs(
        &mut self,
        root: u32,
        depth: u8,
        bound: u8,
        corner: usize,
        slice_perm: usize,
        ud_edges: usize,
        last_move: Option<Move>,
    ) -> bool {
        let heuristic = self.tables.h2(corner, slice_perm, ud_edges);
        self.phase2_nodes += 1;
        let nodes = self.reporter.visit(
            PHASE2,
            root,
            depth,
            bound,
            heuristic,
            last_move,
            &self.path2[..depth as usize],
        );
        if nodes > self.max_nodes {
            self.limit_hit = true;
            return true;
        }

        if heuristic == 0 {
            self.phase2_solution_len = Some(depth);
            return true;
        }
        if depth == bound {
            return false;
        }

        let next_depth = depth + 1;
        for &m in &Move::G1_MOVES {
            if !is_allowed_after(last_move, m) {
                continue;
            }
            let next_corner = self.corner_moves.apply(corner, m);
            let next_slice_perm = self.slice_perm_moves.apply(slice_perm, m);
            let next_ud_edges = self.ud_edge_moves.apply(ud_edges, m);
            if next_depth.saturating_add(self.tables.h2(
                next_corner,
                next_slice_perm,
                next_ud_edges,
            )) > bound
            {
                continue;
            }
            self.path2[depth as usize] = m;
            if self.phase2_dfs(
                root,
                next_depth,
                bound,
                next_corner,
                next_slice_perm,
                next_ud_edges,
                Some(m),
            ) {
                return true;
            }
            if self.limit_hit {
                return true;
            }
        }
        false
    }
}
