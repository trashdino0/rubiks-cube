//! Pure analysis data for the Milestone 8 visuals: the subgroup funnel,
//! heuristic profile along a solution, permutation cycles, the state-space
//! neighborhood, and pruning-table analytics.
//!
//! Everything here is plain data plus pure functions so it can be unit-tested
//! without a window or an egui context.

use std::collections::HashSet;
use std::sync::OnceLock;

use cube_core::coords::{
    CornerPerm, Flip, N_CORNER_PERM, N_FLIP, N_SLICE_PERM, N_SLICE_POS, N_TWIST, N_UD_EDGE_PERM,
    SlicePerm, SlicePos, Twist, UdEdgePerm,
};
use cube_core::{Coordinate, Cube, Move, invert_moves};
use cube_solver::{PruningTable, PruningTables, Solution, is_allowed_after};

/// `SlicePos` index of the solved cube: C(8,1) + C(9,2) + C(10,3) + C(11,4).
const SLICE_SOLVED: usize = 494;

/// Corner position names in `cube-core` order.
pub const CORNER_NAMES: [&str; 8] = ["URF", "UFL", "ULB", "UBR", "DFR", "DLF", "DBL", "DRB"];
/// Edge position names in `cube-core` order.
pub const EDGE_NAMES: [&str; 12] = [
    "UR", "UF", "UL", "UB", "DR", "DF", "DL", "DB", "FR", "FL", "BL", "BR",
];

/// Which part of the subgroup chain a cube state is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FunnelStage {
    /// Outside `G1`: phase 1 (or IDA*'s full search) is still needed.
    Phase1,
    /// Inside `G1` but not solved: only phase-2 moves are needed.
    Phase2,
    /// Solved.
    Solved,
}

/// Membership and pruning-heuristic distances for one cube state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CubeMetrics {
    pub in_g1: bool,
    pub solved: bool,
    /// Phase-1 heuristic: lower bound on the distance to `G1` (0 inside `G1`).
    pub h1: u8,
    /// Phase-2 heuristic: lower bound on the distance to solved, defined only
    /// inside `G1`.
    pub h2: Option<u8>,
}

impl CubeMetrics {
    pub fn from_cube(cube: &Cube) -> Self {
        let tables = PruningTables::global();
        let twist = Twist::from_cube(cube)
            .expect("twist is always defined")
            .index();
        let flip = Flip::from_cube(cube)
            .expect("flip is always defined")
            .index();
        let slice = SlicePos::from_cube(cube)
            .expect("slice position is always defined")
            .index();
        let h1 = tables.h1(twist, flip, slice);
        let in_g1 = twist == 0 && flip == 0 && slice == SLICE_SOLVED;
        let h2 = in_g1.then(|| {
            let corner = CornerPerm::from_cube(cube)
                .expect("corner perm is always defined")
                .index();
            let slice_perm = SlicePerm::from_cube(cube)
                .expect("G1 state has a slice permutation")
                .index();
            let ud_edges = UdEdgePerm::from_cube(cube)
                .expect("G1 state has a UD-edge permutation")
                .index();
            tables.h2(corner, slice_perm, ud_edges)
        });
        Self {
            in_g1,
            solved: cube.is_solved(),
            h1,
            h2,
        }
    }

    /// The heuristic used at this state: phase-2 inside `G1`, else phase-1.
    pub fn heuristic(&self) -> u8 {
        match self.h2 {
            Some(h2) => h2,
            None => self.h1,
        }
    }

    pub fn stage(&self) -> FunnelStage {
        if self.solved {
            FunnelStage::Solved
        } else if self.in_g1 {
            FunnelStage::Phase2
        } else {
            FunnelStage::Phase1
        }
    }
}

/// Group-theoretic analysis of a typed move sequence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SequenceAnalysis {
    /// How many times the sequence must be applied to return to solved. An
    /// empty or already-solved sequence has order 1.
    pub order: u32,
    /// Moves that undo the sequence.
    pub inverse: Vec<Move>,
    /// Corner pieces that leave their home position or change twist, named in
    /// `cube-core` piece order.
    pub moved_corners: Vec<&'static str>,
    /// Edge pieces that leave their home position or flip, named in
    /// `cube-core` piece order.
    pub moved_edges: Vec<&'static str>,
    /// Pieces left in their home position with orientation 0.
    pub fixed_pieces: usize,
}

impl SequenceAnalysis {
    pub fn analyze(moves: &[Move]) -> Self {
        let state = Cube::from_moves(moves);
        // The maximum order of any element of the Rubik's Cube group is 1260.
        let mut order = 1u32;
        let mut repeated = state;
        while !repeated.is_solved() {
            repeated.apply_moves(moves);
            order += 1;
            debug_assert!(
                order <= 1260,
                "sequence order exceeds the cube group exponent"
            );
        }

        let moved_corners: Vec<&'static str> = (0..8)
            .filter(|&piece| state.cp[piece] as usize != piece || state.co[piece] != 0)
            .map(|piece| CORNER_NAMES[piece])
            .collect();
        let moved_edges: Vec<&'static str> = (0..12)
            .filter(|&piece| state.ep[piece] as usize != piece || state.eo[piece] != 0)
            .map(|piece| EDGE_NAMES[piece])
            .collect();
        let fixed_pieces = (8 - moved_corners.len()) + (12 - moved_edges.len());
        Self {
            order,
            inverse: invert_moves(moves),
            moved_corners,
            moved_edges,
            fixed_pieces,
        }
    }
}

/// Heuristic value at one step of a solution (step 0 is the scrambled state).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeuristicPoint {
    pub heuristic: u8,
    pub in_g1: bool,
}

/// Pruning-heuristic profile along every prefix of a solution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SolutionProfile {
    /// One point per cube state: index `i` is after the first `i` moves.
    pub points: Vec<HeuristicPoint>,
    /// First step whose state lies in `G1`, if any.
    pub first_g1_step: Option<usize>,
    pub max_heuristic: u8,
}

impl SolutionProfile {
    pub fn analyze(start: &Cube, solution: &Solution) -> Self {
        let mut cube = *start;
        let mut points = Vec::with_capacity(solution.moves.len() + 1);
        let mut first_g1_step = None;
        let mut max_heuristic = 0u8;

        let record = |step: usize,
                      cube: &Cube,
                      points: &mut Vec<HeuristicPoint>,
                      first_g1_step: &mut Option<usize>,
                      max_heuristic: &mut u8| {
            let metrics = CubeMetrics::from_cube(cube);
            if metrics.in_g1 && first_g1_step.is_none() {
                *first_g1_step = Some(step);
            }
            let heuristic = metrics.heuristic();
            *max_heuristic = (*max_heuristic).max(heuristic);
            points.push(HeuristicPoint {
                heuristic,
                in_g1: metrics.in_g1,
            });
        };

        record(
            0,
            &cube,
            &mut points,
            &mut first_g1_step,
            &mut max_heuristic,
        );
        for (index, &mv) in solution.moves.iter().enumerate() {
            cube.apply(mv);
            record(
                index + 1,
                &cube,
                &mut points,
                &mut first_g1_step,
                &mut max_heuristic,
            );
        }

        Self {
            points,
            first_g1_step,
            max_heuristic,
        }
    }

    pub fn point(&self, step: usize) -> Option<&HeuristicPoint> {
        self.points.get(step)
    }

    /// Number of steps in the profile (solution length).
    pub fn last_step(&self) -> usize {
        self.points.len().saturating_sub(1)
    }
}

/// Permutation cycle decomposition of one cube state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CycleInfo {
    /// Cycles of the corner permutation, using position indices. Fixed points
    /// appear as one-element cycles.
    pub corner_cycles: Vec<Vec<usize>>,
    /// Cycles of the edge permutation, using position indices.
    pub edge_cycles: Vec<Vec<usize>>,
    /// Number of corners with non-zero twist.
    pub twisted_corners: usize,
    /// Number of edges with non-zero flip.
    pub flipped_edges: usize,
}

impl CycleInfo {
    pub fn from_cube(cube: &Cube) -> Self {
        Self {
            corner_cycles: permutation_cycles(&cube.cp),
            edge_cycles: permutation_cycles(&cube.ep),
            twisted_corners: cube.co.iter().filter(|&&twist| twist != 0).count(),
            flipped_edges: cube.eo.iter().filter(|&&flip| flip != 0).count(),
        }
    }

    pub fn moved_corners(&self) -> usize {
        self.corner_cycles
            .iter()
            .filter(|cycle| cycle.len() > 1)
            .map(Vec::len)
            .sum()
    }

    pub fn moved_edges(&self) -> usize {
        self.edge_cycles
            .iter()
            .filter(|cycle| cycle.len() > 1)
            .map(Vec::len)
            .sum()
    }

    pub fn fixed_corners(&self) -> usize {
        8 - self.moved_corners()
    }

    pub fn fixed_edges(&self) -> usize {
        12 - self.moved_edges()
    }
}

fn permutation_cycles(perm: &[u8]) -> Vec<Vec<usize>> {
    let mut visited = vec![false; perm.len()];
    let mut cycles = Vec::new();
    for start in 0..perm.len() {
        if visited[start] {
            continue;
        }
        let mut cycle = Vec::new();
        let mut current = start;
        while !visited[current] {
            visited[current] = true;
            cycle.push(current);
            current = perm[current] as usize;
        }
        cycles.push(cycle);
    }
    cycles
}

/// One node of the canonical neighborhood tree (center + one-move + two-move
/// states).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NeighborhoodNode {
    pub depth: u8,
    pub parent: Option<usize>,
    /// Move that led to this node from its parent.
    pub last_move: Option<Move>,
    pub heuristic: u8,
    pub in_g1: bool,
    /// Indices of the node's children in [`NeighborhoodGraph::nodes`].
    pub children: Vec<usize>,
}

/// The state-space neighborhood around the current cube state.
#[derive(Clone, Debug)]
pub struct NeighborhoodGraph {
    /// Metrics of the center state.
    pub root: CubeMetrics,
    /// Index 0 is the center; then the 18 one-move neighbors in `Move::ALL`
    /// order; then the 243 canonical two-move descendants grouped by parent.
    pub nodes: Vec<NeighborhoodNode>,
    /// Distinct states at exact distances 0..=3 from the center.
    pub counts: [u64; 4],
    pub max_heuristic: u8,
}

impl NeighborhoodGraph {
    /// Build the depth-2 canonical tree around `cube` and compute the distinct
    /// state counts through depth 3.
    pub fn analyze(cube: &Cube) -> Self {
        let root = CubeMetrics::from_cube(cube);
        let mut cubes: Vec<Cube> = Vec::with_capacity(1 + 18 + 243);
        let mut nodes: Vec<NeighborhoodNode> = Vec::with_capacity(1 + 18 + 243);

        cubes.push(*cube);
        nodes.push(NeighborhoodNode {
            depth: 0,
            parent: None,
            last_move: None,
            heuristic: root.heuristic(),
            in_g1: root.in_g1,
            children: Vec::new(),
        });
        let mut max_heuristic = root.heuristic();

        for &mv in &Move::ALL {
            let mut child = *cube;
            child.apply(mv);
            let metrics = CubeMetrics::from_cube(&child);
            let heuristic = metrics.heuristic();
            max_heuristic = max_heuristic.max(heuristic);
            let index = nodes.len();
            cubes.push(child);
            nodes.push(NeighborhoodNode {
                depth: 1,
                parent: Some(0),
                last_move: Some(mv),
                heuristic,
                in_g1: metrics.in_g1,
                children: Vec::new(),
            });
            nodes[0].children.push(index);
        }

        let primary = nodes[0].children.clone();
        for parent in primary {
            let parent_cube = cubes[parent];
            let parent_move = nodes[parent].last_move;
            for &mv in &Move::ALL {
                if !is_allowed_after(parent_move, mv) {
                    continue;
                }
                let mut child = parent_cube;
                child.apply(mv);
                let metrics = CubeMetrics::from_cube(&child);
                let heuristic = metrics.heuristic();
                max_heuristic = max_heuristic.max(heuristic);
                let index = nodes.len();
                cubes.push(child);
                nodes.push(NeighborhoodNode {
                    depth: 2,
                    parent: Some(parent),
                    last_move: Some(mv),
                    heuristic,
                    in_g1: metrics.in_g1,
                    children: Vec::new(),
                });
                nodes[parent].children.push(index);
            }
        }

        Self {
            root,
            nodes,
            counts: *space_counts(),
            max_heuristic,
        }
    }

    /// Reconstruct the move path from the center to `index`.
    pub fn path_to(&self, index: usize) -> Vec<Move> {
        let mut path = Vec::new();
        let mut current = Some(index);
        while let Some(position) = current {
            let Some(node) = self.nodes.get(position) else {
                break;
            };
            if let Some(mv) = node.last_move {
                path.push(mv);
            }
            current = node.parent;
        }
        path.reverse();
        path
    }
}

/// Distinct states at exact distances 0..=3 from any state.
///
/// The cube's Cayley graph is vertex-transitive, so the counts do not depend
/// on the center state; they are computed once from the solved cube.
pub fn space_counts() -> &'static [u64; 4] {
    static COUNTS: OnceLock<[u64; 4]> = OnceLock::new();
    COUNTS.get_or_init(|| {
        let mut seen = HashSet::new();
        seen.insert(Cube::SOLVED);
        let mut frontier = vec![Cube::SOLVED];
        let mut counts = [1u64, 0, 0, 0];
        for slot in counts.iter_mut().skip(1) {
            let mut next = Vec::new();
            for cube in &frontier {
                for mv in Move::ALL {
                    let mut neighbor = *cube;
                    neighbor.apply(mv);
                    if seen.insert(neighbor) {
                        next.push(neighbor);
                    }
                }
            }
            *slot = next.len() as u64;
            frontier = next;
        }
        counts
    })
}

/// The six pruning tables available to the solvers.
#[repr(usize)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TableId {
    #[default]
    TwistSlice,
    FlipSlice,
    TwistFlip,
    CornerPerm,
    Phase2CornerSlice,
    Phase2UdEdgeSlice,
}

impl TableId {
    pub const ALL: [Self; 6] = [
        Self::TwistSlice,
        Self::FlipSlice,
        Self::TwistFlip,
        Self::CornerPerm,
        Self::Phase2CornerSlice,
        Self::Phase2UdEdgeSlice,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::TwistSlice => "twist × slice",
            Self::FlipSlice => "flip × slice",
            Self::TwistFlip => "twist × flip",
            Self::CornerPerm => "corner perm (full)",
            Self::Phase2CornerSlice => "p2 corner × slice",
            Self::Phase2UdEdgeSlice => "p2 U/D edge × slice",
        }
    }

    pub const fn short_name(self) -> &'static str {
        match self {
            Self::TwistSlice => "twist×slice",
            Self::FlipSlice => "flip×slice",
            Self::TwistFlip => "twist×flip",
            Self::CornerPerm => "corner perm",
            Self::Phase2CornerSlice => "p2 corner×slice",
            Self::Phase2UdEdgeSlice => "p2 UD-edge×slice",
        }
    }

    pub const fn phase(self) -> &'static str {
        match self {
            Self::TwistSlice | Self::FlipSlice | Self::TwistFlip => "Phase 1 · goal G1",
            Self::CornerPerm => "IDA* · goal solved",
            Self::Phase2CornerSlice | Self::Phase2UdEdgeSlice => "Phase 2 · goal solved",
        }
    }

    pub const fn row_label(self) -> &'static str {
        match self {
            Self::TwistSlice | Self::TwistFlip => "twist",
            Self::FlipSlice => "flip",
            Self::CornerPerm | Self::Phase2CornerSlice => "corner perm",
            Self::Phase2UdEdgeSlice => "U/D edge perm",
        }
    }

    pub const fn col_label(self) -> &'static str {
        match self {
            Self::TwistSlice | Self::FlipSlice => "slice pos",
            Self::TwistFlip => "flip",
            Self::CornerPerm => "",
            Self::Phase2CornerSlice | Self::Phase2UdEdgeSlice => "slice perm",
        }
    }

    pub const fn dimensions(self) -> (usize, usize) {
        match self {
            Self::TwistSlice => (N_TWIST, N_SLICE_POS),
            Self::FlipSlice => (N_FLIP, N_SLICE_POS),
            Self::TwistFlip => (N_TWIST, N_FLIP),
            Self::CornerPerm => (N_CORNER_PERM, 1),
            Self::Phase2CornerSlice => (N_CORNER_PERM, N_SLICE_PERM),
            Self::Phase2UdEdgeSlice => (N_UD_EDGE_PERM, N_SLICE_PERM),
        }
    }

    /// Coordinates of the goal state in `(row, col)` form.
    pub const fn goal(self) -> (usize, usize) {
        match self {
            Self::TwistSlice | Self::FlipSlice => (0, SLICE_SOLVED),
            Self::TwistFlip
            | Self::CornerPerm
            | Self::Phase2CornerSlice
            | Self::Phase2UdEdgeSlice => (0, 0),
        }
    }

    pub fn table(self, tables: &PruningTables) -> &PruningTable {
        match self {
            Self::TwistSlice => &tables.twist_slice,
            Self::FlipSlice => &tables.flip_slice,
            Self::TwistFlip => &tables.twist_flip,
            Self::CornerPerm => &tables.corner_perm,
            Self::Phase2CornerSlice => &tables.phase2_corner_slice,
            Self::Phase2UdEdgeSlice => &tables.phase2_ud_edge_slice,
        }
    }

    /// Distance stored at `(row, col)`, or `(row, 0)` for the 1-D table.
    pub fn distance(self, tables: &PruningTables, row: usize, col: usize) -> u8 {
        let (rows, cols) = self.dimensions();
        let col = col.min(cols - 1);
        assert!(row < rows, "pruning table row {row} out of range");
        self.table(tables).get(row * cols + col)
    }

    /// The table's `(row, col)` coordinates for `cube`, or `None` when the
    /// table is undefined outside `G1` (the two phase-2 tables).
    pub fn coordinates(self, cube: &Cube) -> Option<(usize, usize)> {
        match self {
            Self::TwistSlice => Some((
                Twist::from_cube(cube)?.index(),
                SlicePos::from_cube(cube)?.index(),
            )),
            Self::FlipSlice => Some((
                Flip::from_cube(cube)?.index(),
                SlicePos::from_cube(cube)?.index(),
            )),
            Self::TwistFlip => Some((
                Twist::from_cube(cube)?.index(),
                Flip::from_cube(cube)?.index(),
            )),
            Self::CornerPerm => Some((CornerPerm::from_cube(cube)?.index(), 0)),
            Self::Phase2CornerSlice => Some((
                CornerPerm::from_cube(cube)?.index(),
                SlicePerm::from_cube(cube)?.index(),
            )),
            Self::Phase2UdEdgeSlice => Some((
                UdEdgePerm::from_cube(cube)?.index(),
                SlicePerm::from_cube(cube)?.index(),
            )),
        }
    }
}

/// Summary statistics for one pruning table.
#[derive(Clone, Debug, PartialEq)]
pub struct TableSummary {
    pub id: TableId,
    pub rows: usize,
    pub cols: usize,
    pub states: usize,
    pub max_distance: u8,
    pub bits_per_entry: u8,
    pub memory_bytes: usize,
    /// Number of states at each distance `0..=max_distance`.
    pub histogram: Vec<usize>,
    pub mean_distance: f32,
}

/// Lazily computed summaries and histograms for all six pruning tables.
#[derive(Clone, Debug)]
pub struct TableAnalytics {
    tables: [TableSummary; 6],
    pub total_states: u64,
    pub total_bytes: usize,
}

impl TableAnalytics {
    pub fn global() -> &'static Self {
        static GLOBAL: OnceLock<TableAnalytics> = OnceLock::new();
        GLOBAL.get_or_init(Self::build)
    }

    pub fn build() -> Self {
        let tables = PruningTables::global();
        let summaries = std::array::from_fn(|index| {
            let id = TableId::ALL[index];
            let (rows, cols) = id.dimensions();
            let table = id.table(tables);
            let histogram = table.histogram();
            let states = table.len();
            let weighted: u64 = histogram
                .iter()
                .enumerate()
                .map(|(distance, &count)| distance as u64 * count as u64)
                .sum();
            TableSummary {
                id,
                rows,
                cols,
                states,
                max_distance: table.max_distance(),
                bits_per_entry: table.bits_per_entry(),
                memory_bytes: table.memory_bytes(),
                histogram,
                mean_distance: weighted as f32 / states as f32,
            }
        });
        let total_states = summaries.iter().map(|summary| summary.states as u64).sum();
        let total_bytes = summaries.iter().map(|summary| summary.memory_bytes).sum();
        Self {
            tables: summaries,
            total_states,
            total_bytes,
        }
    }

    pub fn summary(&self, id: TableId) -> &TableSummary {
        &self.tables[id as usize]
    }
}

/// Target cell counts for the downsampled pruning-table heatmap.
pub const HEATMAP_COLUMNS: usize = 96;
/// Target row count for the downsampled pruning-table heatmap.
pub const HEATMAP_ROWS: usize = 32;

/// A downsampled distance map of one pruning table. Each cell holds the mean
/// distance of the table states that fall into its bin.
#[derive(Clone, Debug, PartialEq)]
pub struct Heatmap {
    pub id: TableId,
    /// Number of cells along the column (second coordinate) axis.
    pub cols: usize,
    /// Number of cells along the row (first coordinate) axis.
    pub rows: usize,
    /// Mean distance per cell, stored row-major (`row * cols + col`).
    pub values: Vec<f32>,
    /// Smallest mean distance in the grid.
    pub min_value: f32,
    /// Largest mean distance in the grid.
    pub max_value: f32,
    /// True for the 1-D corner-permutation table: the row axis is binned
    /// across the single row of cells.
    pub one_dimensional: bool,
}

impl Heatmap {
    /// Build the default-resolution heatmap for `id`.
    pub fn build(id: TableId, tables: &PruningTables) -> Self {
        let (rows, cols) = id.dimensions();
        if cols == 1 {
            Self::build_grid(id, tables, HEATMAP_COLUMNS, 1)
        } else {
            Self::build_grid(
                id,
                tables,
                cols.min(HEATMAP_COLUMNS),
                rows.min(HEATMAP_ROWS),
            )
        }
    }

    /// Build a heatmap with at most `cols × rows` cells.
    pub fn build_grid(
        id: TableId,
        tables: &PruningTables,
        cols_cells: usize,
        rows_cells: usize,
    ) -> Self {
        let (rows, cols) = id.dimensions();
        let one_dimensional = cols == 1;
        let (cols_cells, rows_cells) = if one_dimensional {
            (cols_cells.clamp(1, rows), 1)
        } else {
            (cols_cells.clamp(1, cols), rows_cells.clamp(1, rows))
        };
        let table = id.table(tables);
        let mut sums = vec![0u64; cols_cells * rows_cells];
        let mut counts = vec![0u64; cols_cells * rows_cells];
        for row in 0..rows {
            if one_dimensional {
                // The single column means the state index is the row axis; bin
                // it along the heatmap's columns.
                let cell = (row * cols_cells / rows).min(cols_cells - 1);
                sums[cell] += u64::from(table.get(row * cols));
                counts[cell] += 1;
                continue;
            }
            let row_cell = row * rows_cells / rows;
            for col in 0..cols {
                let col_cell = col * cols_cells / cols;
                let cell = row_cell * cols_cells + col_cell;
                sums[cell] += u64::from(table.get(row * cols + col));
                counts[cell] += 1;
            }
        }
        let values: Vec<f32> = sums
            .iter()
            .zip(&counts)
            .map(|(&sum, &count)| {
                if count == 0 {
                    0.0
                } else {
                    sum as f32 / count as f32
                }
            })
            .collect();
        let max_value = values.iter().copied().fold(0.0f32, f32::max);
        let min_value = values
            .iter()
            .copied()
            .fold(f32::INFINITY, f32::min)
            .min(max_value);
        Self {
            id,
            cols: cols_cells,
            rows: rows_cells,
            values,
            min_value,
            max_value,
            one_dimensional,
        }
    }

    pub fn value(&self, col: usize, row: usize) -> f32 {
        self.values[row * self.cols + col]
    }

    /// Position of a cell mean inside `[min_value, max_value]`, scaled to
    /// `0.0..=1.0` for the heat color ramp. A flat grid maps to `1.0`.
    pub fn intensity(&self, value: f32) -> f32 {
        let span = self.max_value - self.min_value;
        if span <= f32::EPSILON {
            1.0
        } else {
            ((value - self.min_value) / span).clamp(0.0, 1.0)
        }
    }

    /// Grid cell `(col, row)` that contains table coordinates `(row, col)`.
    /// For the 1-D table the row index is binned along the heatmap's columns,
    /// so the result always has row cell `0`.
    pub fn cell_for(&self, row: usize, col: usize) -> (usize, usize) {
        let (rows, cols) = self.id.dimensions();
        let row = row.min(rows - 1);
        if self.one_dimensional {
            let col_cell = (row * self.cols / rows).min(self.cols - 1);
            (col_cell, 0)
        } else {
            let col = col.min(cols - 1);
            let row_cell = (row * self.rows / rows).min(self.rows - 1);
            let col_cell = (col * self.cols / cols).min(self.cols - 1);
            (col_cell, row_cell)
        }
    }

    /// Table row range `[start, end)` folded into row cell `row_cell`.
    /// For the 1-D table every state lives in the single heatmap row, so this
    /// returns `(0, rows)`.
    pub fn row_range(&self, row_cell: usize) -> (usize, usize) {
        let (rows, _) = self.id.dimensions();
        if self.one_dimensional {
            return (0, rows);
        }
        let start = row_cell * rows / self.rows;
        let end = ((row_cell + 1) * rows / self.rows).max(start + 1).min(rows);
        (start, end)
    }

    /// Table column range `[start, end)` folded into column cell `col_cell`.
    /// For the 1-D table, which has no column axis, this returns the range of
    /// state indices (table rows) folded into column cell `col_cell`.
    pub fn col_range(&self, col_cell: usize) -> (usize, usize) {
        let (rows, cols) = self.id.dimensions();
        let (len, cells) = if self.one_dimensional {
            (rows, self.cols)
        } else {
            (cols, self.cols)
        };
        if cells == len {
            let col_cell = col_cell.min(cells - 1);
            return (col_cell, col_cell + 1);
        }
        let start = col_cell * len / cells;
        let end = ((col_cell + 1) * len / cells).max(start + 1).min(len);
        (start, end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::bounded;
    use cube_core::parse_moves;
    use cube_solver::{SearchEvent, Solver, TwoPhaseSolver};

    fn cube_of(moves: &str) -> Cube {
        Cube::from_moves(&parse_moves(moves).unwrap())
    }

    #[test]
    fn sequence_analysis_reports_order_inverse_and_pieces() {
        let empty = SequenceAnalysis::analyze(&[]);
        assert_eq!(empty.order, 1);
        assert!(empty.inverse.is_empty());
        assert!(empty.moved_corners.is_empty() && empty.moved_edges.is_empty());
        assert_eq!(empty.fixed_pieces, 20);

        let quarter = parse_moves("R").unwrap();
        let analysis = SequenceAnalysis::analyze(&quarter);
        assert_eq!(analysis.order, 4);
        assert_eq!(analysis.inverse, parse_moves("R'").unwrap());
        assert_eq!(analysis.moved_corners, ["URF", "UBR", "DFR", "DRB"]);
        assert_eq!(analysis.moved_edges, ["UR", "DR", "FR", "BR"]);
        assert_eq!(analysis.fixed_pieces, 12);
        assert_eq!(
            SequenceAnalysis::analyze(&parse_moves("R2").unwrap()).order,
            2
        );

        let sexy = parse_moves("R U R' U'").unwrap();
        let sexy_analysis = SequenceAnalysis::analyze(&sexy);
        assert_eq!(sexy_analysis.order, 6);
        assert_eq!(sexy_analysis.inverse, parse_moves("U R U' R'").unwrap());
        assert_eq!(
            sexy_analysis.fixed_pieces,
            20 - sexy_analysis.moved_corners.len() - sexy_analysis.moved_edges.len()
        );

        let some = parse_moves("R U2 F'").unwrap();
        let some_analysis = SequenceAnalysis::analyze(&some);
        let mut state = Cube::from_moves(&some);
        state.apply_moves(&some_analysis.inverse);
        assert!(state.is_solved());
        let mut repeated = Cube::SOLVED;
        for _ in 0..some_analysis.order {
            repeated.apply_moves(&some);
        }
        assert!(repeated.is_solved());
    }

    #[test]
    fn funnel_metrics_track_the_g1_boundary() {
        let solved = CubeMetrics::from_cube(&Cube::SOLVED);
        assert!(solved.in_g1 && solved.solved);
        assert_eq!(solved.h1, 0);
        assert_eq!(solved.h2, Some(0));
        assert_eq!(solved.heuristic(), 0);
        assert_eq!(solved.stage(), FunnelStage::Solved);

        let scrambled = cube_of("R U F");
        let outside = CubeMetrics::from_cube(&scrambled);
        assert!(!outside.in_g1 && !outside.solved);
        assert!(outside.h1 > 0);
        assert_eq!(outside.h2, None);
        assert_eq!(outside.heuristic(), outside.h1);
        assert_eq!(outside.stage(), FunnelStage::Phase1);

        // R2 is a G1 move, so the state is in G1 but not solved.
        let in_g1 = CubeMetrics::from_cube(&cube_of("R2"));
        assert!(in_g1.in_g1 && !in_g1.solved);
        assert_eq!(in_g1.h1, 0);
        assert_eq!(in_g1.h2, Some(1));
        assert_eq!(in_g1.heuristic(), 1);
        assert_eq!(in_g1.stage(), FunnelStage::Phase2);

        // A phase-1 scramble may take several moves to enter G1.
        let two_phase_move = cube_of("U");
        let metrics = CubeMetrics::from_cube(&two_phase_move);
        assert!(metrics.in_g1, "U and D preserve G1");
        assert_eq!(metrics.h2, Some(1));
    }

    #[test]
    fn solution_profile_matches_prefix_states() {
        let start = cube_of("L' D L2 U L D2 B R2");
        let (tx, _rx) = bounded::<SearchEvent>(16);
        let solution = TwoPhaseSolver::new().solve(&start, &tx).expect("solve");
        let profile = SolutionProfile::analyze(&start, &solution);

        assert_eq!(profile.points.len(), solution.len() + 1);
        assert_eq!(profile.last_step(), solution.len());

        let mut cube = start;
        for (step, point) in profile.points.iter().enumerate() {
            let metrics = CubeMetrics::from_cube(&cube);
            assert_eq!(point.heuristic, metrics.heuristic(), "step {step}");
            assert_eq!(point.in_g1, metrics.in_g1, "step {step}");
            assert_eq!(profile.point(step), Some(point));
            if step < solution.len() {
                cube.apply(solution.moves[step]);
            }
        }
        let last = profile.points.last().unwrap();
        assert!(last.in_g1);
        assert_eq!(last.heuristic, 0);
        assert!(profile.max_heuristic >= profile.points[0].heuristic);
        assert_eq!(
            profile.first_g1_step,
            profile.points.iter().position(|point| point.in_g1)
        );
        assert!(profile.first_g1_step.is_some());
        assert_eq!(profile.point(profile.points.len()), None);
    }

    #[test]
    fn cycle_info_reports_permutation_and_orientation() {
        let solved = CycleInfo::from_cube(&Cube::SOLVED);
        assert_eq!(solved.corner_cycles.len(), 8);
        assert_eq!(solved.edge_cycles.len(), 12);
        assert!(solved.corner_cycles.iter().all(|cycle| cycle.len() == 1));
        assert!(solved.edge_cycles.iter().all(|cycle| cycle.len() == 1));
        assert_eq!(solved.moved_corners(), 0);
        assert_eq!(solved.moved_edges(), 0);
        assert_eq!(solved.fixed_corners(), 8);
        assert_eq!(solved.fixed_edges(), 12);
        assert_eq!(solved.twisted_corners, 0);
        assert_eq!(solved.flipped_edges, 0);

        // R cycles four corners and four edges on the R layer.
        let r = CycleInfo::from_cube(&cube_of("R"));
        assert_eq!(r.corner_cycles.iter().filter(|c| c.len() > 1).count(), 1);
        assert_eq!(r.edge_cycles.iter().filter(|c| c.len() > 1).count(), 1);
        let mut moved_corners: Vec<usize> = r
            .corner_cycles
            .iter()
            .filter(|c| c.len() > 1)
            .flatten()
            .copied()
            .collect();
        moved_corners.sort_unstable();
        assert_eq!(moved_corners, vec![0, 3, 4, 7]);
        let mut moved_edges: Vec<usize> = r
            .edge_cycles
            .iter()
            .filter(|c| c.len() > 1)
            .flatten()
            .copied()
            .collect();
        moved_edges.sort_unstable();
        assert_eq!(moved_edges, vec![0, 4, 8, 11]);
        assert_eq!(r.moved_corners(), 4);
        assert_eq!(r.moved_edges(), 4);
        assert_eq!(r.fixed_corners(), 4);
        assert_eq!(r.fixed_edges(), 8);
        assert!(r.twisted_corners > 0, "R twists corners");
    }

    #[test]
    fn neighborhood_tree_and_distinct_state_counts() {
        let counts = *space_counts();
        assert_eq!(counts[0], 1);
        assert_eq!(counts[1], 18);
        assert_eq!(counts[2], 243);
        assert!(
            (2_500..=4_000).contains(&counts[3]),
            "unexpected depth-3 neighborhood size {}",
            counts[3]
        );
        assert!(counts[0] < counts[1] && counts[1] < counts[2] && counts[2] < counts[3]);

        let cube = cube_of("R U F");
        let graph = NeighborhoodGraph::analyze(&cube);
        assert_eq!(graph.nodes.len(), 1 + 18 + 243);
        assert_eq!(graph.nodes[0].depth, 0);
        assert_eq!(graph.nodes[0].parent, None);
        assert_eq!(graph.nodes[0].children.len(), 18);
        assert_eq!(graph.root, CubeMetrics::from_cube(&cube));
        assert_eq!(graph.counts, counts);

        let primary_moves: Vec<Move> = graph.nodes[0]
            .children
            .iter()
            .map(|&index| graph.nodes[index].last_move.unwrap())
            .collect();
        assert_eq!(primary_moves, Move::ALL.to_vec());

        let mut depth_two = 0usize;
        for &primary in &graph.nodes[0].children {
            let node = &graph.nodes[primary];
            assert_eq!(node.depth, 1);
            assert_eq!(node.parent, Some(0));
            let mut expected_children = 0usize;
            for mv in Move::ALL {
                if is_allowed_after(node.last_move, mv) {
                    expected_children += 1;
                }
            }
            assert_eq!(node.children.len(), expected_children);
            let mut child_moves: Vec<Move> = node
                .children
                .iter()
                .map(|&index| graph.nodes[index].last_move.unwrap())
                .collect();
            child_moves.sort_by_key(|mv| mv.index());
            child_moves.dedup();
            assert_eq!(child_moves.len(), expected_children);

            for &child in &node.children {
                let child_node = &graph.nodes[child];
                assert_eq!(child_node.depth, 2);
                assert_eq!(child_node.parent, Some(primary));
                assert!(child_node.children.is_empty());
                let path = graph.path_to(child);
                assert_eq!(path.len(), 2);
                assert_eq!(path[0], node.last_move.unwrap());
                assert_eq!(path[1], child_node.last_move.unwrap());

                let mut state = cube;
                state.apply_moves(&path);
                let metrics = CubeMetrics::from_cube(&state);
                assert_eq!(child_node.heuristic, metrics.heuristic());
                assert_eq!(child_node.in_g1, metrics.in_g1);
                assert!(child_node.heuristic <= graph.max_heuristic);
                depth_two += 1;
            }
        }
        assert_eq!(depth_two, 243);

        // Vertex transitivity: a different center has the same layer sizes.
        let graph_solved = NeighborhoodGraph::analyze(&Cube::SOLVED);
        assert_eq!(graph_solved.counts, counts);
        assert_eq!(graph_solved.nodes.len(), 1 + 18 + 243);
        let graph_trivial = NeighborhoodGraph::analyze(&cube_of("R2"));
        assert!(graph_trivial.root.in_g1);
        assert_eq!(graph_trivial.counts, counts);
    }

    #[test]
    fn table_analytics_cover_all_six_tables() {
        let analytics = TableAnalytics::global();
        assert_eq!(analytics.total_states, 8_550_981);
        assert_eq!(
            analytics.total_bytes,
            PruningTables::global().memory_bytes()
        );
        assert_eq!(analytics.tables.len(), TableId::ALL.len());

        let mut states = 0u64;
        let mut bytes = 0usize;
        for id in TableId::ALL {
            let summary = analytics.summary(id);
            assert_eq!(summary.id, id);
            let (rows, cols) = id.dimensions();
            assert_eq!((summary.rows, summary.cols), (rows, cols));
            assert_eq!(summary.states, rows * cols);
            assert_eq!(summary.histogram.len(), summary.max_distance as usize + 1);
            assert_eq!(
                summary.histogram.iter().sum::<usize>(),
                summary.states,
                "{id:?} histogram should cover every state"
            );
            assert_eq!(summary.histogram[0], 1, "only the goal has distance 0");
            assert!(summary.bits_per_entry == 4 || summary.bits_per_entry == 8);
            let entries_per_byte = 8 / summary.bits_per_entry as usize;
            assert_eq!(
                summary.memory_bytes,
                summary.states.div_ceil(entries_per_byte)
            );
            assert!(summary.mean_distance > 0.0);
            assert!(summary.mean_distance < f32::from(summary.max_distance));
            states += summary.states as u64;
            bytes += summary.memory_bytes;
        }
        assert_eq!(states, analytics.total_states);
        assert_eq!(bytes, analytics.total_bytes);

        // Tables are built at consistent sizes, and the goal cell always has
        // distance zero.
        let tables = PruningTables::global();
        assert_eq!(TableId::TwistSlice.dimensions(), (2_187, 495));
        assert_eq!(TableId::CornerPerm.dimensions(), (40_320, 1));
        assert_eq!(TableId::Phase2CornerSlice.dimensions(), (40_320, 24));
        for id in TableId::ALL {
            let (row, col) = id.goal();
            assert_eq!(id.distance(tables, row, col), 0, "{id:?} goal");
            let max = id.table(tables).max_distance();
            assert!(id.distance(tables, 1, 1) <= max);
        }
        // A solved-coordinate lookup is zero for each coordinate's goal.
        assert_eq!(TableId::TwistSlice.distance(tables, 0, SLICE_SOLVED), 0);
        assert_eq!(TableId::TwistFlip.distance(tables, 0, 0), 0);
        assert_eq!(TableId::CornerPerm.distance(tables, 0, 0), 0);
    }

    #[test]
    fn table_coordinates_follow_the_cube_state() {
        let solved = Cube::SOLVED;
        let outside = cube_of("R U F");
        let in_g1 = cube_of("U R2");
        let tables = PruningTables::global();

        for id in TableId::ALL {
            let (row, col) = id
                .coordinates(&solved)
                .expect("solved cube has coordinates");
            assert_eq!((row, col), id.goal(), "{id:?} solved coordinates");
            assert_eq!(id.distance(tables, row, col), 0, "{id:?}");
        }

        // Phase-1 and IDA* tables are defined on every state.
        for id in [
            TableId::TwistSlice,
            TableId::FlipSlice,
            TableId::TwistFlip,
            TableId::CornerPerm,
        ] {
            assert!(id.coordinates(&outside).is_some(), "{id:?}");
        }
        // Phase-2 tables are only defined inside G1.
        assert!(TableId::Phase2CornerSlice.coordinates(&outside).is_none());
        assert!(TableId::Phase2UdEdgeSlice.coordinates(&outside).is_none());
        for id in [TableId::Phase2CornerSlice, TableId::Phase2UdEdgeSlice] {
            let (row, col) = id.coordinates(&in_g1).expect("in G1");
            assert!(
                id.distance(tables, row, col) > 0,
                "{id:?} should not be solved"
            );
        }

        // Matches the direct metrics lookup.
        let slice = SlicePos::from_cube(&in_g1).unwrap().index();
        let twist = Twist::from_cube(&in_g1).unwrap().index();
        assert_eq!(
            TableId::TwistSlice.coordinates(&in_g1),
            Some((twist, slice))
        );
    }

    #[test]
    fn heatmaps_bin_every_table_state() {
        let analytics = TableAnalytics::global();
        let tables = PruningTables::global();
        for id in TableId::ALL {
            let summary = analytics.summary(id);
            let heatmap = Heatmap::build(id, tables);
            assert_eq!(heatmap.id, id);
            assert_eq!(heatmap.values.len(), heatmap.cols * heatmap.rows);
            assert!(heatmap.cols >= 1 && heatmap.rows >= 1);
            assert_eq!(heatmap.one_dimensional, id == TableId::CornerPerm);
            if heatmap.one_dimensional {
                assert_eq!(heatmap.rows, 1);
                assert!(heatmap.cols > 1);
            }
            // Every cell covers at least one state, so no cell mean is zero
            // (the goal state never fills a whole default-resolution cell).
            assert!(heatmap.min_value > 0.0);
            assert!(heatmap.max_value > heatmap.min_value);
            assert!(heatmap.max_value <= f32::from(summary.max_distance));
            assert_eq!(heatmap.intensity(heatmap.min_value), 0.0);
            assert_eq!(heatmap.intensity(heatmap.max_value), 1.0);
            assert_eq!(heatmap.intensity(-5.0), 0.0);
            assert_eq!(heatmap.intensity(1e6), 1.0);
            for value in &heatmap.values {
                assert!(value.is_finite());
                assert!((0.0..=f32::from(summary.max_distance)).contains(value));
                assert!((0.0..=1.0).contains(&heatmap.intensity(*value)));
            }
            if id != TableId::CornerPerm {
                // Columns that fit under the target resolution stay 1:1.
                let (_, cols) = id.dimensions();
                assert_eq!(heatmap.cols, cols.min(HEATMAP_COLUMNS));
            }

            let (rows, cols) = id.dimensions();
            if heatmap.one_dimensional {
                // The state index is binned along the heatmap columns.
                assert_eq!(heatmap.cell_for(0, 0), (0, 0));
                assert_eq!(
                    heatmap.cell_for(rows - 1, 0),
                    (heatmap.cols - 1, 0),
                    "last state index lands in the last column cell"
                );
                assert_eq!(
                    heatmap.cell_for(usize::MAX, usize::MAX),
                    (heatmap.cols - 1, 0)
                );
                assert_eq!(heatmap.row_range(0), (0, rows));
                // Column cells partition the state-index axis.
                let mut next = 0usize;
                for col_cell in 0..heatmap.cols {
                    let (start, end) = heatmap.col_range(col_cell);
                    assert_eq!(start, next, "{id:?} index range");
                    assert!(end > start && end <= rows);
                    next = end;
                }
                assert_eq!(next, rows);
            } else {
                // Corners of the grid: the goal state sits in the first row.
                let (goal_row, goal_col) = id.goal();
                assert_eq!(
                    heatmap.cell_for(goal_row, goal_col),
                    (
                        goal_col * heatmap.cols / cols,
                        goal_row * heatmap.rows / rows
                    )
                );
                assert_eq!(
                    heatmap.cell_for(rows - 1, cols - 1),
                    (heatmap.cols - 1, heatmap.rows - 1)
                );
                assert_eq!(
                    heatmap.cell_for(usize::MAX, usize::MAX),
                    (heatmap.cols - 1, heatmap.rows - 1)
                );

                // Ranges partition the table axes.
                let mut next = 0usize;
                for row_cell in 0..heatmap.rows {
                    let (start, end) = heatmap.row_range(row_cell);
                    assert_eq!(start, next, "{id:?} row range");
                    assert!(end > start && end <= rows);
                    next = end;
                }
                assert_eq!(next, rows);
                let mut next = 0usize;
                for col_cell in 0..heatmap.cols {
                    let (start, end) = heatmap.col_range(col_cell);
                    assert_eq!(start, next, "{id:?} col range");
                    assert!(end > start && end <= cols);
                    next = end;
                }
                assert_eq!(next, cols);
            }
        }

        // A tiny grid averages whole slices of the table.
        let small = Heatmap::build_grid(TableId::TwistSlice, tables, 5, 3);
        assert_eq!((small.cols, small.rows), (5, 3));
        let (_, cols) = TableId::TwistSlice.dimensions();
        let (row_start, row_end) = small.row_range(1);
        let (col_start, col_end) = small.col_range(2);
        let mut sum = 0u32;
        let mut count = 0u32;
        let table = TableId::TwistSlice.table(tables);
        for r in row_start..row_end {
            for c in col_start..col_end {
                sum += u32::from(table.get(r * cols + c));
                count += 1;
            }
        }
        let expected = sum as f32 / count as f32;
        assert!((small.value(2, 1) - expected).abs() < 1e-4);
        assert_eq!(small.cell_for(row_end - 1, col_end - 1), (2, 1));
        assert_eq!(small.cell_for(row_end, col_end), (3, 2));

        // The 1-D table bins its row (state) axis along the heatmap columns,
        // so every cell mean matches the average of its index range.
        let strip = Heatmap::build_grid(TableId::CornerPerm, tables, 8, 1);
        assert_eq!((strip.cols, strip.rows), (8, 1));
        assert!(strip.one_dimensional);
        assert!(
            (strip.min_value - strip.values.iter().copied().fold(f32::INFINITY, f32::min)).abs()
                < f32::EPSILON
        );
        let corner_table = TableId::CornerPerm.table(tables);
        for cell in 0..8 {
            let (start, end) = strip.col_range(cell);
            let expected: f32 = (start..end)
                .map(|r| f32::from(corner_table.get(r)))
                .sum::<f32>()
                / (end - start) as f32;
            assert!(
                (strip.value(cell, 0) - expected).abs() < 1e-4,
                "cell {cell}"
            );
            assert!(expected > 0.0);
        }
        assert_eq!(strip.cell_for(strip.col_range(3).0, 0), (3, 0));
        assert_eq!(strip.cell_for(strip.col_range(3).1 - 1, 0), (3, 0));
        assert!(strip.values.iter().all(|&value| value > 0.0));
    }
}
