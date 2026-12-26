//! Optimal IDA* baseline solver.
//!
//! The heuristic is the maximum of four admissible pattern databases:
//!
//! - corner permutation distance to solved corners (all 18 moves),
//! - twist x slice-position distance to `G1`,
//! - flip x slice-position distance to `G1`,
//! - twist x flip distance to orientation-solved states.
//!
//! The coordinates tracked during the search do not include the edge
//! permutation, so a node where every coordinate is at its goal is not
//! necessarily solved (only "in `G1` with corners solved"). Whenever the
//! heuristic reaches zero, the path is replayed on the real cube to confirm
//! that the state is actually solved before accepting it.

use crossbeam_channel::Sender;
use cube_core::coords::{
    CornerPerm, Flip, MoveTable, SlicePos, Twist, corner_perm_move_table, flip_move_table,
    slice_pos_move_table, twist_move_table,
};
use cube_core::{Coordinate, Cube, Move};

use crate::events::Reporter;
use crate::pruning::PruningTables;
use crate::search::is_allowed_after;
use crate::{PhaseSolution, SearchEvent, SearchStats, Solution, SolveError, Solver};

const PHASE: u8 = 1;
const PHASE_NAME: &str = "IDA*";
const MAX_PATH: usize = 64;

/// Baseline iterative-deepening A* solver.
///
/// IDA* is complete and returns a shortest solution (in the quarter-turn
/// metric) when it finishes within its depth and node limits. Because its
/// heuristic does not track the edge permutation, it is only practical for
/// shallow scrambles; use [`crate::TwoPhaseSolver`] for random cubes.
#[derive(Clone)]
pub struct IdaStarSolver {
    tables: &'static PruningTables,
    max_depth: u8,
    max_nodes: u64,
    sample_every: u64,
}

impl IdaStarSolver {
    /// Create a solver with default limits: depth 10, 50 million nodes, and
    /// every node reported as an event.
    pub fn new() -> Self {
        Self {
            tables: PruningTables::global(),
            max_depth: 10,
            max_nodes: 50_000_000,
            sample_every: 1,
        }
    }

    /// Use a specific set of pruning tables.
    pub fn with_tables(mut self, tables: &'static PruningTables) -> Self {
        self.tables = tables;
        self
    }

    /// Maximum solution length to search (capped at 63).
    pub fn with_max_depth(mut self, max_depth: u8) -> Self {
        self.max_depth = max_depth.min(MAX_PATH as u8 - 1);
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

    pub fn max_depth(&self) -> u8 {
        self.max_depth
    }

    pub fn max_nodes(&self) -> u64 {
        self.max_nodes
    }
}

impl Default for IdaStarSolver {
    fn default() -> Self {
        Self::new()
    }
}

impl Solver for IdaStarSolver {
    fn name(&self) -> &'static str {
        "IDA*"
    }

    fn solve(&self, state: &Cube, events: &Sender<SearchEvent>) -> Result<Solution, SolveError> {
        state.validate().map_err(SolveError::InvalidState)?;

        let reporter = Reporter::new(events, self.sample_every);
        reporter.phase_started(PHASE, PHASE_NAME);

        if state.is_solved() {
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

        let twist0 = Twist::from_cube(state)
            .expect("twist is always defined")
            .index();
        let flip0 = Flip::from_cube(state)
            .expect("flip is always defined")
            .index();
        let slice0 = SlicePos::from_cube(state)
            .expect("slice is always defined")
            .index();
        let corner0 = CornerPerm::from_cube(state)
            .expect("corner permutation is always defined")
            .index();

        let mut search = Search {
            tables: self.tables,
            twist_moves: twist_move_table(),
            flip_moves: flip_move_table(),
            slice_moves: slice_pos_move_table(),
            corner_moves: corner_perm_move_table(),
            input: *state,
            reporter,
            max_nodes: self.max_nodes,
            path: [Move::U; MAX_PATH],
            solution_len: None,
            limit_hit: false,
        };

        let mut bound = search.heuristic(corner0, twist0, flip0, slice0);
        while bound <= self.max_depth {
            search.reporter.depth_increased(PHASE, 0, bound);
            search.solution_len = None;

            let stopped = search.dfs(0, bound, corner0, twist0, flip0, slice0, None);
            if stopped {
                if let Some(length) = search.solution_len {
                    let length = length as usize;
                    let moves = search.path[..length].to_vec();
                    let total_elapsed = search.reporter.elapsed();
                    let solution = Solution {
                        moves,
                        phases: vec![PhaseSolution {
                            name: PHASE_NAME,
                            range: 0..length,
                            nodes: search.reporter.nodes(),
                            elapsed: total_elapsed,
                        }],
                        stats: SearchStats {
                            nodes_expanded: search.reporter.nodes(),
                            elapsed: total_elapsed,
                        },
                    };
                    search.reporter.solution_found(&solution.moves);
                    return Ok(solution);
                }
                // Stopped without a solution: the node limit was hit.
                return Err(SolveError::LimitExceeded {
                    depth: bound,
                    nodes: search.reporter.nodes(),
                });
            }
            bound += 1;
        }

        Err(SolveError::LimitExceeded {
            depth: self.max_depth,
            nodes: search.reporter.nodes(),
        })
    }
}

struct Search<'a> {
    tables: &'static PruningTables,
    twist_moves: &'static MoveTable,
    flip_moves: &'static MoveTable,
    slice_moves: &'static MoveTable,
    corner_moves: &'static MoveTable,
    input: Cube,
    reporter: Reporter<'a>,
    max_nodes: u64,
    path: [Move; MAX_PATH],
    solution_len: Option<u8>,
    limit_hit: bool,
}

impl Search<'_> {
    #[inline]
    fn heuristic(&self, corner: usize, twist: usize, flip: usize, slice: usize) -> u8 {
        self.tables
            .corner_perm(corner)
            .max(self.tables.h1(twist, flip, slice))
    }

    #[allow(clippy::too_many_arguments)]
    fn dfs(
        &mut self,
        depth: u8,
        bound: u8,
        corner: usize,
        twist: usize,
        flip: usize,
        slice: usize,
        last_move: Option<Move>,
    ) -> bool {
        let heuristic = self.heuristic(corner, twist, flip, slice);
        let nodes = self.reporter.visit(
            PHASE,
            0,
            depth,
            bound,
            heuristic,
            last_move,
            &self.path[..depth as usize],
        );
        if nodes > self.max_nodes {
            self.limit_hit = true;
            return true;
        }

        if heuristic == 0 {
            // Every pattern database is at its goal, but the edge permutation
            // is not tracked. Confirm on the real cube before accepting.
            let mut cube = self.input;
            cube.apply_moves(&self.path[..depth as usize]);
            if cube.is_solved() {
                self.solution_len = Some(depth);
                return true;
            }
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
            let next_corner = self.corner_moves.apply(corner, m);

            if next_depth.saturating_add(self.heuristic(
                next_corner,
                next_twist,
                next_flip,
                next_slice,
            )) > bound
            {
                continue;
            }

            self.path[depth as usize] = m;
            if self.dfs(
                next_depth,
                bound,
                next_corner,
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
}
