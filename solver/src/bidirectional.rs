//! Bidirectional two-phase solver: the custom algorithm for this project.
//!
//! Like the Kociemba-style [`TwoPhaseSolver`](crate::TwoPhaseSolver), phase 1
//! reduces the cube to `G1 = <U, D, R2, L2, F2, B2>` using all 18 moves. Phase
//! 2 is different: instead of iterative-deepening A* guided by the phase-2
//! pruning tables, it searches *forward* inside `G1` and meets a precomputed
//! **near-solved ball** around the solved cube.
//!
//! The ball is a breadth-first table of every `G1` state within
//! [`NEAR_SOLVED_RADIUS`] (6) moves of solved, with the coordinates
//! `(corner permutation, slice permutation, U/D edge permutation)` as the key
//! and the shortest solving path packed into the value. It contains 146,635
//! states and is built lazily once per process in a few milliseconds.
//!
//! To decide whether a `G1` state is solvable in at most `B` moves, it is
//! enough to search the forward tree to depth `B - 6`: any solution of length
//! at most `B` has a state at that depth whose remaining distance is at most
//! 6, so its coordinates are in the ball. When a forward node hits the ball,
//! the forward path is concatenated with the inverse of the ball's solving
//! path and canonicalized. For the usual phase-2 lengths (up to 12) the
//! forward search only goes 0–6 plies deep, so it visits far fewer nodes than
//! plain phase-2 IDA* on many splits.
//!
//! The phase-1 enumeration, target escalation, and event protocol match the
//! two-phase solver, so the two can be compared directly in the CLI, the app,
//! and benchmarks.
//!
//! The default initial target is 21 rather than two-phase's 20: cheap phase-2
//! checks let phase 1 stop earlier, trading about two thirds of a move of
//! average solution length for roughly 8x less total time and 5.7x fewer nodes
//! in the 1000-cube comparison. Use `with_target_depth(20)` for length parity.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use cube_core::coords::{
    CornerPerm, Flip, MoveTable, N_CORNER_PERM, N_SLICE_PERM, N_UD_EDGE_PERM, SlicePerm, SlicePos,
    Twist, UdEdgePerm, corner_perm_move_table, flip_move_table, slice_perm_move_table,
    slice_pos_move_table, twist_move_table, ud_edge_perm_move_table,
};
use cube_core::{Coordinate, Cube, Move};

use crate::events::Reporter;
use crate::pruning::PruningTables;
use crate::search::{canonicalize_moves, is_allowed_after};
use crate::{PhaseSolution, SearchEvent, SearchStats, Solution, SolveError, Solver};

const PHASE1: u8 = 1;
const PHASE2: u8 = 2;
const PHASE1_NAME: &str = "Phase 1 (reach G1)";
const PHASE2_NAME: &str = "Phase 2 (bidirectional)";
const MAX_PATH: usize = 64;
const MAX_LIMIT: u8 = MAX_PATH as u8 - 1;
/// The diameter of `G1` in the half-turn metric for phase-2 moves.
const MAX_PHASE2_DEPTH: u8 = 18;
/// `SlicePos` index of the solved cube.
const SLICE_SOLVED: usize = 494;

/// Radius of the precomputed near-solved `G1` ball, in `G1` moves.
pub const NEAR_SOLVED_RADIUS: u8 = 6;
/// Largest radius the packed ball entries can store (7 moves × 4 bits).
const MAX_BALL_RADIUS: u8 = 7;
/// Bits 0..28 of a packed ball entry hold up to seven 4-bit move indices;
/// bits 28..31 hold the distance from solved (0..=7).
const RADIUS_SHIFT: u32 = 28;
const PATH_MASK: u32 = (1 << RADIUS_SHIFT) - 1;
const N_SLICE_PERM_U64: u64 = N_SLICE_PERM as u64;
const N_UD_EDGE_PERM_U64: u64 = N_UD_EDGE_PERM as u64;

/// Deterministic, fast hasher for the single `u64` keys in the ball map.
///
/// Avoiding `RandomState` keeps ball construction reproducible and avoids
/// needing OS entropy on restricted targets such as WASM.
#[derive(Default)]
struct BallHasher(u64);

impl BallHasher {
    #[inline]
    fn mix(value: u64) -> u64 {
        let mut z = value;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

impl Hasher for BallHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut buffer = [0u8; 8];
            buffer[..chunk.len()].copy_from_slice(chunk);
            self.write_u64(u64::from_le_bytes(buffer));
        }
    }

    #[inline]
    fn write_u64(&mut self, value: u64) {
        self.0 = Self::mix(self.0 ^ value);
    }

    #[inline]
    fn write_usize(&mut self, value: usize) {
        self.write_u64(value as u64);
    }
}

type BallMap = HashMap<u64, u32, BuildHasherDefault<BallHasher>>;

/// A state inside the near-solved ball and one shortest path from solved to
/// it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BallPath {
    depth: u8,
    moves: [Move; MAX_BALL_RADIUS as usize],
}

impl BallPath {
    /// Number of moves from solved to this state.
    pub(crate) fn depth(&self) -> u8 {
        self.depth
    }

    /// The moves that take the solved cube to this state.
    pub(crate) fn moves(&self) -> &[Move] {
        &self.moves[..self.depth as usize]
    }
}

/// Precomputed table of the `G1` states near solved.
pub(crate) struct NearSolvedBall {
    radius: u8,
    entries: BallMap,
}

impl NearSolvedBall {
    /// Build the ball for a given radius (capped by the packed entry format).
    pub(crate) fn build(radius: u8) -> Self {
        assert!(
            radius <= MAX_BALL_RADIUS,
            "ball radius {radius} exceeds packed maximum {MAX_BALL_RADIUS}"
        );
        let corner_moves = corner_perm_move_table();
        let slice_moves = slice_perm_move_table();
        let ud_edge_moves = ud_edge_perm_move_table();

        let mut entries: BallMap = BallMap::default();
        // Radius 6 ends with 146,635 states, which fits (at a 56% load) in
        // the 262,144-bucket table allocated for 131,072 entries without a
        // single rehash.
        let reserve = match radius {
            0..=4 => 4_096,
            5 => 16_384,
            6 => 131_072,
            _ => 1_048_576,
        };
        entries.reserve(reserve);

        let start = pack_key(
            CornerPerm::SOLVED.index(),
            SlicePerm::SOLVED.index(),
            UdEdgePerm::SOLVED.index(),
        );
        entries.insert(start, 0);

        // Each frontier item is (key, packed entry, move that reached it).
        let mut frontier: Vec<(u64, u32, Option<Move>)> = vec![(start, 0, None)];
        for depth in 1..=radius {
            let mut next = Vec::new();
            for &(key, entry, last_move) in &frontier {
                let (corner, slice, ud_edges) = unpack_key(key);
                for (move_index, &m) in Move::G1_MOVES.iter().enumerate() {
                    if !is_allowed_after(last_move, m) {
                        continue;
                    }
                    let next_corner = corner_moves.apply(corner, m);
                    let next_slice = slice_moves.apply(slice, m);
                    let next_ud_edges = ud_edge_moves.apply(ud_edges, m);
                    let next_key = pack_key(next_corner, next_slice, next_ud_edges);
                    if let std::collections::hash_map::Entry::Vacant(slot) = entries.entry(next_key)
                    {
                        let shift = 4 * (depth as usize - 1);
                        let path = (entry & PATH_MASK) | ((move_index as u32) << shift);
                        let packed = (u32::from(depth) << RADIUS_SHIFT) | path;
                        slot.insert(packed);
                        next.push((next_key, packed, Some(m)));
                    }
                }
            }
            frontier = next;
        }

        Self { radius, entries }
    }

    /// Process-wide ball with radius [`NEAR_SOLVED_RADIUS`], built once.
    pub(crate) fn global() -> &'static Self {
        static GLOBAL: OnceLock<NearSolvedBall> = OnceLock::new();
        GLOBAL.get_or_init(|| Self::build(NEAR_SOLVED_RADIUS))
    }

    /// Radius of this ball in `G1` moves.
    pub(crate) fn radius(&self) -> u8 {
        self.radius
    }

    /// Number of states in the ball, including solved.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// Look up a `G1` coordinate triple. Returns its distance from solved and
    /// one shortest path from solved to it when it is inside the ball.
    #[inline]
    pub(crate) fn lookup(&self, corner: usize, slice: usize, ud_edges: usize) -> Option<BallPath> {
        let packed = *self.entries.get(&pack_key(corner, slice, ud_edges))?;
        let depth = (packed >> RADIUS_SHIFT) as u8;
        debug_assert!(depth <= self.radius);
        let mut moves = [Move::U; MAX_BALL_RADIUS as usize];
        for (offset, slot) in moves.iter_mut().enumerate().take(depth as usize) {
            let index = ((packed >> (4 * offset)) & 0xF) as usize;
            *slot = Move::G1_MOVES[index];
        }
        Some(BallPath { depth, moves })
    }
}

#[inline]
fn pack_key(corner: usize, slice: usize, ud_edges: usize) -> u64 {
    debug_assert!(corner < N_CORNER_PERM);
    debug_assert!(slice < N_SLICE_PERM);
    debug_assert!(ud_edges < N_UD_EDGE_PERM);
    ((corner as u64 * N_SLICE_PERM_U64 + slice as u64) * N_UD_EDGE_PERM_U64) + ud_edges as u64
}

#[inline]
fn unpack_key(key: u64) -> (usize, usize, usize) {
    let ud_edges = (key % N_UD_EDGE_PERM_U64) as usize;
    let rest = key / N_UD_EDGE_PERM_U64;
    let slice = (rest % N_SLICE_PERM_U64) as usize;
    let corner = (rest / N_SLICE_PERM_U64) as usize;
    (corner, slice, ud_edges)
}

/// Bidirectional two-phase solver.
///
/// Phase 1 mirrors [`TwoPhaseSolver`](crate::TwoPhaseSolver): enumerate
/// first-entry `G1` splits at increasing depth and escalate the total target
/// until a solution fits. Phase 2 meets the precomputed near-solved ball.
#[derive(Clone)]
pub struct BidirectionalSolver {
    tables: &'static PruningTables,
    target_depth: u8,
    max_depth: u8,
    max_phase1_depth: u8,
    phase2_limit: u8,
    max_nodes: u64,
    sample_every: u64,
}

impl BidirectionalSolver {
    /// Create a solver with the default configuration:
    ///
    /// - initial target length 21, hard maximum 24,
    /// - maximum phase-1 depth 12,
    /// - phase-2 cap 12 moves (relaxed as the target escalates, up to 18),
    /// - 200 million nodes,
    /// - every 1024th node reported as an event.
    ///
    /// The initial target is one move above the two-phase solver's default.
    /// Cheaper bidirectional phase-2 checks make phase 1 stop much earlier, so
    /// this trades about two thirds of a move of average solution length for
    /// roughly an order of magnitude fewer search nodes. Use
    /// [`Self::with_target_depth`]`(20)` for length parity with two-phase.
    pub fn new() -> Self {
        Self {
            tables: PruningTables::global(),
            target_depth: 21,
            max_depth: 24,
            max_phase1_depth: 12,
            phase2_limit: 12,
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
    /// relax this cap when escalating. A root already in `G1` is always solved
    /// up to the full phase-2 diameter, ignoring this cap.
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

impl Default for BidirectionalSolver {
    fn default() -> Self {
        Self::new()
    }
}

impl Solver for BidirectionalSolver {
    fn name(&self) -> &'static str {
        "Bidirectional"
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
            let phase2_len = search.phase2_bidirectional(0, corner0, slice_perm, ud_edges, limit);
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

        // The two phase paths are each canonical. Merge same-face turns across
        // the phase boundary (assigning a merged move to phase 1) and repeat so
        // cancellation cannot expose a new same-face pair.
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

    /// Try to solve the G1 state at the current phase-1 leaf with the
    /// bidirectional phase-2 search.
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
        let Some(phase2_len) = self.phase2_bidirectional(root, corner, slice_perm, ud_edges, limit)
        else {
            return self.limit_hit;
        };
        self.found = Some(FoundLengths {
            phase1_len,
            phase2_len,
        });
        true
    }

    /// Iterative-deepening bidirectional search inside `G1` up to `limit`
    /// moves. Returns the phase-2 solution length, or `None` if none exists
    /// within the limit (or the node limit was hit).
    fn phase2_bidirectional(
        &mut self,
        root: u32,
        corner: usize,
        slice_perm: usize,
        ud_edges: usize,
        limit: u8,
    ) -> Option<u8> {
        let heuristic = self.tables.h2(corner, slice_perm, ud_edges);
        let limit = limit.min(MAX_PHASE2_DEPTH);
        if heuristic > limit {
            return None;
        }

        let started = Instant::now();
        let ball = NearSolvedBall::global();
        let radius = ball.radius();
        let mut result = None;
        let mut bound = heuristic;
        loop {
            self.reporter.depth_increased(PHASE2, root, bound);
            self.phase2_solution_len = None;

            // Any solution of length at most `bound` reaches a state within
            // `radius` moves of solved after at most `bound - radius` forward
            // moves (if `bound <= radius`, the root itself is in the ball).
            // Searching forward only to that depth is complete for this bound.
            let max_forward = bound.saturating_sub(radius);
            let stopped = self.phase2_dfs(
                root,
                0,
                bound,
                max_forward,
                corner,
                slice_perm,
                ud_edges,
                None,
                ball,
            );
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

    /// Bidirectional phase-2 node (moves restricted to `G1`). Returns `true`
    /// to stop the phase-2 search (meeting found or node limit hit).
    #[allow(clippy::too_many_arguments)]
    fn phase2_dfs(
        &mut self,
        root: u32,
        depth: u8,
        bound: u8,
        max_forward: u8,
        corner: usize,
        slice_perm: usize,
        ud_edges: usize,
        last_move: Option<Move>,
        ball: &NearSolvedBall,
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

        if let Some(meet) = ball.lookup(corner, slice_perm, ud_edges) {
            let total = u16::from(depth) + u16::from(meet.depth());
            if total <= u16::from(bound) {
                // Forward path from the root to the meeting state, followed
                // by the inverse of the ball's solved -> meeting path.
                let mut combined = Vec::with_capacity(total as usize);
                combined.extend_from_slice(&self.path2[..depth as usize]);
                for &m in meet.moves().iter().rev() {
                    combined.push(m.inverse());
                }
                let combined = canonicalize_moves(&combined);
                debug_assert!(combined.len() <= total as usize);
                self.path2[..combined.len()].copy_from_slice(&combined);
                self.phase2_solution_len = Some(combined.len() as u8);
                return true;
            }
        }
        if depth >= max_forward || depth == bound {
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
                max_forward,
                next_corner,
                next_slice_perm,
                next_ud_edges,
                Some(m),
                ball,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ball_sizes_match_breadth_first_frontiers() {
        let expected = [
            (0u8, 1usize),
            (2, 78),
            (4, 3_613),
            (5, 23_561),
            (6, 146_635),
        ];
        for (radius, count) in expected {
            let ball = NearSolvedBall::build(radius);
            assert_eq!(
                ball.len(),
                count,
                "unexpected state count at radius {radius}"
            );
            assert_eq!(ball.radius(), radius);
        }
        assert_eq!(NearSolvedBall::global().len(), 146_635);
        assert_eq!(NearSolvedBall::global().radius(), NEAR_SOLVED_RADIUS);
    }

    #[test]
    fn ball_paths_reconstruct_their_states() {
        let ball = NearSolvedBall::build(4);
        let corner_moves = corner_perm_move_table();
        let slice_moves = slice_perm_move_table();
        let ud_edge_moves = ud_edge_perm_move_table();

        for (&key, &packed) in &ball.entries {
            let (corner, slice, ud_edges) = unpack_key(key);
            let path = ball.lookup(corner, slice, ud_edges).expect("entry in ball");
            let depth = (packed >> RADIUS_SHIFT) as u8;
            assert_eq!(path.depth(), depth);
            assert_eq!(path.moves().len(), depth as usize);
            assert!(depth <= ball.radius());

            // Walk the stored path using the move tables and land on `key`.
            let mut walk_corner = CornerPerm::SOLVED.index();
            let mut walk_slice = SlicePerm::SOLVED.index();
            let mut walk_ud_edges = UdEdgePerm::SOLVED.index();
            for pair in path.moves().windows(2) {
                assert!(
                    is_allowed_after(Some(pair[0]), pair[1]),
                    "ball path {:?} is not canonical",
                    path.moves()
                );
            }
            for &m in path.moves() {
                walk_corner = corner_moves.apply(walk_corner, m);
                walk_slice = slice_moves.apply(walk_slice, m);
                walk_ud_edges = ud_edge_moves.apply(walk_ud_edges, m);
            }
            assert_eq!(
                (walk_corner, walk_slice, walk_ud_edges),
                (corner, slice, ud_edges),
                "ball path {:?} does not reach its key",
                path.moves()
            );

            // The same moves applied to a real cube solve it from the state.
            let mut cube = Cube::SOLVED;
            cube.apply_moves(path.moves());
            let rebuilt = pack_key(
                CornerPerm::from_cube(&cube).expect("corner").index(),
                SlicePerm::from_cube(&cube).expect("slice").index(),
                UdEdgePerm::from_cube(&cube).expect("ud edges").index(),
            );
            assert_eq!(rebuilt, key);
            cube.apply_moves(&cube_core::invert_moves(path.moves()));
            assert!(cube.is_solved());
        }
    }

    #[test]
    fn ball_lookup_rejects_states_outside_the_radius() {
        let ball3 = NearSolvedBall::build(3);
        let ball2 = NearSolvedBall::build(2);
        assert!(ball2.lookup(0, 0, 0).is_some());
        let mut checked = 0;
        for (&key, &entry) in &ball3.entries {
            if (entry >> RADIUS_SHIFT) as u8 == 3 {
                let (corner, slice, ud_edges) = unpack_key(key);
                assert!(ball2.lookup(corner, slice, ud_edges).is_none());
                checked += 1;
                if checked == 20 {
                    break;
                }
            }
        }
        assert_eq!(checked, 20);
    }

    #[test]
    fn key_round_trip_covers_corner_cases() {
        let cases = [
            (0usize, 0usize, 0usize),
            (N_CORNER_PERM - 1, N_SLICE_PERM - 1, N_UD_EDGE_PERM - 1),
            (12_345, 17, 39_999),
        ];
        for (corner, slice, ud_edges) in cases {
            let key = pack_key(corner, slice, ud_edges);
            assert_eq!(unpack_key(key), (corner, slice, ud_edges));
        }
    }
}
