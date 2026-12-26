//! Search progress events and a non-blocking, sampled reporter.

use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use cube_core::Move;

/// Maximum number of moves an event's [`MovePath`] can carry. This matches the
/// solvers' maximum search depth.
pub const MAX_EVENT_PATH: usize = 64;

/// A compact move sequence stored inline, used to report a search path without
/// allocating per event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MovePath {
    moves: [Move; MAX_EVENT_PATH],
    len: u8,
}

impl MovePath {
    /// An empty path.
    pub const fn new() -> Self {
        Self {
            moves: [Move::U; MAX_EVENT_PATH],
            len: 0,
        }
    }

    /// Copy up to [`MAX_EVENT_PATH`] moves into a new path.
    ///
    /// Solver searches never exceed this capacity, so paths are not truncated
    /// in practice.
    pub fn from_moves(moves: &[Move]) -> Self {
        let len = moves.len().min(MAX_EVENT_PATH);
        let mut path = Self::new();
        path.moves[..len].copy_from_slice(&moves[..len]);
        path.len = len as u8;
        path
    }

    pub fn as_slice(&self) -> &[Move] {
        &self.moves[..self.len as usize]
    }

    pub fn len(&self) -> usize {
        self.len as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Default for MovePath {
    fn default() -> Self {
        Self::new()
    }
}

/// Progress events emitted by solvers while they search.
///
/// Events are advisory: solvers use `try_send`, so a slow or disconnected
/// receiver never blocks or cancels a search. `NodeExpanded` is sampled (see
/// each solver's `sample_every` setting); the other events are always sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchEvent {
    /// A phase has begun producing work. In the two-phase solver this is sent
    /// once for phase 1 and once when the first phase-2 attempt starts.
    PhaseStarted { phase: u8, name: &'static str },
    /// Iterative deepening moved to a new depth bound for one search root.
    ///
    /// `root` identifies the tree the bound applies to. IDA* and two-phase
    /// phase 1 always use root `0`; two-phase phase 2 uses a fresh root for
    /// each phase-1 candidate it tries.
    DepthIncreased {
        phase: u8,
        root: u32,
        /// Current depth bound for the phase.
        bound: u8,
        /// Total nodes visited so far.
        nodes: u64,
    },
    /// A search node was visited. Sampled: the first node and then every
    /// `sample_every` nodes.
    NodeExpanded {
        phase: u8,
        /// Search root (see [`SearchEvent::DepthIncreased`]).
        root: u32,
        /// Depth of this node within the current phase.
        depth: u8,
        /// Current depth bound for the phase.
        bound: u8,
        /// Heuristic value at this node.
        heuristic: u8,
        /// Move that led to this node, or `None` for a search root.
        last_move: Option<Move>,
        /// Moves from the search root to this node. Always `depth` moves long.
        path: MovePath,
        /// Total nodes visited so far, including this one.
        nodes: u64,
        /// Number of visited nodes this sampled event stands for (the
        /// reporter's `sample_every`; `1` when every node is reported).
        sample_weight: u64,
    },
    /// A solution was found. This is the last event of a successful solve.
    SolutionFound {
        moves: Vec<Move>,
        nodes: u64,
        elapsed: Duration,
    },
}

/// Non-blocking event emitter with node sampling.
pub(crate) struct Reporter<'a> {
    tx: &'a Sender<SearchEvent>,
    sample_every: u64,
    nodes: u64,
    start: Instant,
}

impl<'a> Reporter<'a> {
    pub(crate) fn new(tx: &'a Sender<SearchEvent>, sample_every: u64) -> Self {
        Self {
            tx,
            sample_every: sample_every.max(1),
            nodes: 0,
            start: Instant::now(),
        }
    }

    pub(crate) fn nodes(&self) -> u64 {
        self.nodes
    }

    pub(crate) fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }

    pub(crate) fn send(&self, event: SearchEvent) {
        let _ = self.tx.try_send(event);
    }

    pub(crate) fn phase_started(&self, phase: u8, name: &'static str) {
        self.send(SearchEvent::PhaseStarted { phase, name });
    }

    pub(crate) fn depth_increased(&self, phase: u8, root: u32, bound: u8) {
        self.send(SearchEvent::DepthIncreased {
            phase,
            root,
            bound,
            nodes: self.nodes,
        });
    }

    /// Record a visited node and emit `NodeExpanded` when it is sampled.
    /// Returns the new total node count.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn visit(
        &mut self,
        phase: u8,
        root: u32,
        depth: u8,
        bound: u8,
        heuristic: u8,
        last_move: Option<Move>,
        path: &[Move],
    ) -> u64 {
        self.nodes += 1;
        if (self.nodes - 1).is_multiple_of(self.sample_every) {
            self.send(SearchEvent::NodeExpanded {
                phase,
                root,
                depth,
                bound,
                heuristic,
                last_move,
                path: MovePath::from_moves(path),
                nodes: self.nodes,
                sample_weight: self.sample_every,
            });
        }
        self.nodes
    }

    pub(crate) fn solution_found(&self, moves: &[Move]) {
        self.send(SearchEvent::SolutionFound {
            moves: moves.to_vec(),
            nodes: self.nodes,
            elapsed: self.start.elapsed(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn move_path_round_trips_and_handles_empty_paths() {
        let empty = MovePath::new();
        assert!(empty.is_empty());
        assert_eq!(empty.len(), 0);
        assert!(empty.as_slice().is_empty());
        assert_eq!(MovePath::default(), empty);

        let moves = [Move::R, Move::U2, Move::F3];
        let path = MovePath::from_moves(&moves);
        assert_eq!(path.len(), 3);
        assert_eq!(path.as_slice(), &moves);
        assert_eq!(path.as_slice().last(), Some(&Move::F3));
    }

    #[test]
    fn move_path_caps_oversized_slices() {
        let long = vec![Move::R; MAX_EVENT_PATH + 5];
        let path = MovePath::from_moves(&long);
        assert_eq!(path.len(), MAX_EVENT_PATH);
        assert_eq!(path.as_slice(), &long[..MAX_EVENT_PATH]);
    }
}
