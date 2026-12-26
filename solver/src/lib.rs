//! Pruning tables and search algorithms for the Rubik's Cube.
//!
//! The crate is headless and UI-independent. Solvers validate the input state,
//! return a [`Solution`] with phase information, and stream sampled progress as
//! [`SearchEvent`]s over a `crossbeam_channel::Sender`.
//!
//! Three algorithms are provided:
//!
//! - [`IdaStarSolver`]: an optimal IDA* search with corner and phase-1 pruning
//!   tables. Correct and simple, but only practical for shallow scrambles
//!   (roughly up to 8-10 moves).
//! - [`TwoPhaseSolver`]: a Kociemba-style two-phase solver. Phase 1 reaches the
//!   subgroup `G1 = <U, D, R2, L2, F2, B2>`; phase 2 solves inside `G1` with
//!   iterative-deepening A* using the phase-2 pruning tables. It handles random
//!   cubes, typically in about 20 moves.
//! - [`BidirectionalSolver`]: the custom algorithm. Phase 1 is the same `G1`
//!   reduction, but phase 2 searches forward from each split and meets a
//!   precomputed near-solved ball of [`NEAR_SOLVED_RADIUS`] (6) moves. Its
//!   default target of 21 moves trades about two thirds of a move of average
//!   length for several times fewer nodes and faster solves than two-phase.
//!
//! # Example
//!
//! ```
//! use crossbeam_channel::unbounded;
//! use cube_core::{Cube, parse_moves};
//! use cube_solver::{SearchEvent, Solver, TwoPhaseSolver};
//!
//! let cube = Cube::from_moves(&parse_moves("R U R' U' F2").unwrap());
//! let (tx, rx) = unbounded::<SearchEvent>();
//! let solution = TwoPhaseSolver::new().solve(&cube, &tx).unwrap();
//!
//! let mut check = cube;
//! check.apply_moves(&solution.moves);
//! assert!(check.is_solved());
//! assert!(!solution.moves.is_empty());
//! assert!(rx.try_iter().count() >= 2);
//! ```

pub mod bidirectional;
pub mod cache;
pub mod events;
pub mod ida_star;
pub mod pruning;
mod search;
pub mod two_phase;

pub use bidirectional::{BidirectionalSolver, NEAR_SOLVED_RADIUS};
pub use events::{MovePath, SearchEvent};
pub use ida_star::IdaStarSolver;
pub use pruning::{CacheError, PruningTable, PruningTables};
pub use search::{canonicalize_moves, is_allowed_after, search_moves};
pub use two_phase::TwoPhaseSolver;

use std::fmt;
use std::ops::Range;
use std::time::Duration;

use crossbeam_channel::Sender;
use cube_core::{Cube, Move, ValidationError};

/// A complete solution produced by a solver.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Solution {
    /// The solution moves in order. Applying them to the input state solves it.
    pub moves: Vec<Move>,
    /// How the moves split across solver phases. Empty for an already solved
    /// cube; otherwise the ranges are contiguous and cover `moves`.
    pub phases: Vec<PhaseSolution>,
    /// Aggregate search statistics.
    pub stats: SearchStats,
}

impl Solution {
    pub fn len(&self) -> usize {
        self.moves.len()
    }

    pub fn is_empty(&self) -> bool {
        self.moves.is_empty()
    }

    /// Find the phase containing `move_index`.
    pub fn phase_of(&self, move_index: usize) -> Option<&PhaseSolution> {
        self.phases
            .iter()
            .find(|phase| phase.range.contains(&move_index))
    }
}

/// One phase's contribution to a [`Solution`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhaseSolution {
    /// Human-readable phase name.
    pub name: &'static str,
    /// Index range into [`Solution::moves`].
    pub range: Range<usize>,
    /// Nodes visited during this phase (across the whole solve).
    pub nodes: u64,
    /// Time spent in this phase.
    pub elapsed: Duration,
}

/// Aggregate search statistics for a solve.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchStats {
    /// Total nodes visited, across all phases and iterative-deepening passes.
    pub nodes_expanded: u64,
    /// Wall-clock time for the solve.
    pub elapsed: Duration,
}

/// Why a solver did not return a solution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SolveError {
    /// The input cube violates a solvability invariant.
    InvalidState(ValidationError),
    /// No solution was found within the configured depth/node limits.
    LimitExceeded {
        /// The deepest bound that was attempted (or the hard maximum).
        depth: u8,
        /// Nodes visited before giving up.
        nodes: u64,
    },
}

impl fmt::Display for SolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SolveError::InvalidState(error) => write!(f, "invalid cube state: {error}"),
            SolveError::LimitExceeded { depth, nodes } => write!(
                f,
                "no solution found within the search limits (depth {depth}, {nodes} nodes)"
            ),
        }
    }
}

impl std::error::Error for SolveError {}

/// A swappable cube-solving algorithm.
///
/// Implementations validate the input state, never block on the event channel,
/// and return the moves needed to solve `state`.
pub trait Solver: Send + Sync {
    /// Short algorithm name for display in a UI.
    fn name(&self) -> &'static str;

    /// Solve `state`, streaming progress to `events`.
    fn solve(&self, state: &Cube, events: &Sender<SearchEvent>) -> Result<Solution, SolveError>;
}
