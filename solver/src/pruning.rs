//! Pattern-database pruning tables for the phase-1 and phase-2 coordinates.
//!
//! Every table is a BFS over a small abstract state space (one or two
//! coordinates) from the goal, so `table[state]` is the exact distance to the
//! goal in that abstraction and therefore an admissible heuristic for the full
//! cube. Distances are packed at 4 bits per entry when the table's maximum
//! distance fits in 15, otherwise at 8 bits per entry.

use std::fmt;
use std::path::Path;
use std::sync::OnceLock;

use cube_core::Move;
use cube_core::coords::{
    MoveTable, N_CORNER_PERM, N_FLIP, N_SLICE_PERM, N_SLICE_POS, N_TWIST, N_UD_EDGE_PERM,
    corner_perm_move_table, flip_move_table, slice_perm_move_table, slice_pos_move_table,
    twist_move_table, ud_edge_perm_move_table,
};

const UNVISITED: u8 = u8::MAX;
/// `SlicePos` index of the solved cube: C(8,1) + C(9,2) + C(10,3) + C(11,4) = 494.
const SLICE_SOLVED: usize = 494;

const CACHE_MAGIC: [u8; 4] = *b"RCPT";
const CACHE_VERSION: u32 = 1;
const CACHE_HEADER_LEN: usize = 16;
const CACHE_TABLE_HEADER_LEN: usize = 10;

/// Process-wide tables shared by solvers and analytics.
static GLOBAL: OnceLock<PruningTables> = OnceLock::new();

/// Why a pruning-table cache file could not be read or written.
#[derive(Debug)]
pub enum CacheError {
    Io(std::io::Error),
    Invalid(String),
}

impl fmt::Display for CacheError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "cache file error: {error}"),
            Self::Invalid(reason) => write!(f, "invalid pruning-table cache: {reason}"),
        }
    }
}

impl std::error::Error for CacheError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Invalid(_) => None,
        }
    }
}

fn cache_checksum(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn read_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
        bytes[offset + 4],
        bytes[offset + 5],
        bytes[offset + 6],
        bytes[offset + 7],
    ])
}

/// A distance table for a cube abstraction.
///
/// Values are stored at 4 bits per entry when possible, else 8 bits.
#[derive(Clone, Debug)]
pub struct PruningTable {
    len: usize,
    bits: u8,
    data: Vec<u8>,
    max_distance: u8,
}

impl PruningTable {
    /// Pack a dense distance vector. Every entry must have been visited (no
    /// `u8::MAX` sentinel values).
    pub fn from_distances(distances: &[u8]) -> Self {
        assert!(!distances.is_empty(), "pruning table cannot be empty");

        let mut max_distance = 0u8;
        for &distance in distances {
            assert_ne!(
                distance, UNVISITED,
                "pruning table has unreachable states; the abstraction is not connected"
            );
            max_distance = max_distance.max(distance);
        }

        if max_distance <= 0x0f {
            let mut data = vec![0u8; distances.len().div_ceil(2)];
            for (index, &distance) in distances.iter().enumerate() {
                if index & 1 == 0 {
                    data[index >> 1] = distance;
                } else {
                    data[index >> 1] |= distance << 4;
                }
            }
            Self {
                len: distances.len(),
                bits: 4,
                data,
                max_distance,
            }
        } else {
            Self {
                len: distances.len(),
                bits: 8,
                data: distances.to_vec(),
                max_distance,
            }
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn bits_per_entry(&self) -> u8 {
        self.bits
    }

    pub fn memory_bytes(&self) -> usize {
        self.data.len()
    }

    pub fn max_distance(&self) -> u8 {
        self.max_distance
    }

    /// Look up a distance. Panics if `index` is out of range.
    #[inline]
    pub fn get(&self, index: usize) -> u8 {
        assert!(
            index < self.len,
            "pruning table index {index} out of range (len {})",
            self.len
        );
        if self.bits == 4 {
            let byte = self.data[index >> 1];
            (byte >> ((index & 1) * 4)) & 0x0f
        } else {
            self.data[index]
        }
    }

    /// Count how many states have each distance. The returned vector is
    /// indexed by distance (`0..=max_distance`).
    pub fn histogram(&self) -> Vec<usize> {
        let mut counts = vec![0usize; self.max_distance as usize + 1];
        for index in 0..self.len {
            counts[self.get(index) as usize] += 1;
        }
        counts
    }
}

/// All pruning tables needed by the IDA* and two-phase solvers.
///
/// Phase-1 tables:
/// - `twist_slice`: twist (2,187) x slice position (495), goal G1
/// - `flip_slice`: flip (2,048) x slice position (495), goal G1
/// - `twist_flip`: twist (2,187) x flip (2,048), goal G1
///
/// Full-solution corner table for IDA*:
/// - `corner_perm`: corner permutation (40,320) using all 18 moves, goal solved
///
/// Phase-2 tables (G1 moves only):
/// - `phase2_corner_slice`: corner perm (40,320) x slice perm (24), goal solved
/// - `phase2_ud_edge_slice`: U/D edge perm (40,320) x slice perm (24), goal solved
pub struct PruningTables {
    pub twist_slice: PruningTable,
    pub flip_slice: PruningTable,
    pub twist_flip: PruningTable,
    pub corner_perm: PruningTable,
    pub phase2_corner_slice: PruningTable,
    pub phase2_ud_edge_slice: PruningTable,
}

impl PruningTables {
    /// Build every table. Independent tables are built in parallel with Rayon.
    pub fn build() -> Self {
        let twist = twist_move_table();
        let flip = flip_move_table();
        let slice = slice_pos_move_table();
        let corner = corner_perm_move_table();
        let slice_perm = slice_perm_move_table();
        let ud_edges = ud_edge_perm_move_table();

        let all_moves = &Move::ALL;
        let g1_moves = &Move::G1_MOVES;

        let (
            (twist_slice, (flip_slice, twist_flip)),
            (corner_perm, (phase2_corner_slice, phase2_ud_edge_slice)),
        ) = rayon::join(
            || {
                rayon::join(
                    || build_pair_table(twist, N_SLICE_POS, 0, SLICE_SOLVED, slice, all_moves),
                    || {
                        rayon::join(
                            || {
                                build_pair_table(
                                    flip,
                                    N_SLICE_POS,
                                    0,
                                    SLICE_SOLVED,
                                    slice,
                                    all_moves,
                                )
                            },
                            || build_pair_table(twist, N_FLIP, 0, 0, flip, all_moves),
                        )
                    },
                )
            },
            || {
                rayon::join(
                    || build_single_table(corner, 0, all_moves),
                    || {
                        rayon::join(
                            || build_pair_table(corner, N_SLICE_PERM, 0, 0, slice_perm, g1_moves),
                            || build_pair_table(ud_edges, N_SLICE_PERM, 0, 0, slice_perm, g1_moves),
                        )
                    },
                )
            },
        );

        Self {
            twist_slice,
            flip_slice,
            twist_flip,
            corner_perm,
            phase2_corner_slice,
            phase2_ud_edge_slice,
        }
    }

    /// Process-wide lazily built tables, shared by solvers.
    pub fn global() -> &'static Self {
        GLOBAL.get_or_init(Self::build)
    }

    /// Initialize the process-wide tables from the on-disk cache at `path`.
    ///
    /// A valid cache loads in a few milliseconds; a missing or corrupt file is
    /// rebuilt (and the cache rewritten). Must be called before [`Self::global`]
    /// to have any effect; callers that never use a cache simply get
    /// [`Self::build`] through [`Self::global`].
    pub fn init_global_from_cache(path: &Path) -> &'static Self {
        GLOBAL.get_or_init(|| Self::load_or_build_cached(path))
    }

    /// Load the tables from `path`, or build them and try to write the cache.
    ///
    /// Cache I/O failures are ignored: building always succeeds, the cache is
    /// only an optimization.
    pub fn load_or_build_cached(path: &Path) -> Self {
        if let Ok(tables) = Self::load_from_cache(path) {
            return tables;
        }
        let tables = Self::build();
        let _ = tables.save_to_cache(path);
        tables
    }

    /// Read and validate serialized tables from `path`.
    pub fn load_from_cache(path: &Path) -> Result<Self, CacheError> {
        let bytes = std::fs::read(path).map_err(CacheError::Io)?;
        Self::decode_cache(&bytes)
    }

    /// Serialize the tables to `path`, creating parent directories as needed.
    pub fn save_to_cache(&self, path: &Path) -> Result<(), CacheError> {
        let bytes = self.encode_cache();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(CacheError::Io)?;
        }
        let temp = path.with_extension(format!("tmp-{}", std::process::id()));
        std::fs::write(&temp, &bytes).map_err(CacheError::Io)?;
        if std::fs::rename(&temp, path).is_ok() {
            return Ok(());
        }
        // Windows cannot rename over an existing file, so replace it.
        let _ = std::fs::remove_file(path);
        match std::fs::rename(&temp, path) {
            Ok(()) => Ok(()),
            Err(error) => {
                let _ = std::fs::remove_file(&temp);
                Err(CacheError::Io(error))
            }
        }
    }

    fn expected_lengths() -> [usize; 6] {
        [
            N_TWIST * N_SLICE_POS,
            N_FLIP * N_SLICE_POS,
            N_TWIST * N_FLIP,
            N_CORNER_PERM,
            N_CORNER_PERM * N_SLICE_PERM,
            N_UD_EDGE_PERM * N_SLICE_PERM,
        ]
    }

    fn tables_in_cache_order(&self) -> [&PruningTable; 6] {
        [
            &self.twist_slice,
            &self.flip_slice,
            &self.twist_flip,
            &self.corner_perm,
            &self.phase2_corner_slice,
            &self.phase2_ud_edge_slice,
        ]
    }

    fn encode_cache(&self) -> Vec<u8> {
        let tables = self.tables_in_cache_order();
        let payload_len: usize = tables
            .iter()
            .map(|table| CACHE_TABLE_HEADER_LEN + table.data.len())
            .sum();
        let mut bytes = Vec::with_capacity(CACHE_HEADER_LEN + payload_len);
        bytes.extend_from_slice(&CACHE_MAGIC);
        bytes.extend_from_slice(&CACHE_VERSION.to_le_bytes());
        bytes.extend_from_slice(&0u64.to_le_bytes());
        for table in tables {
            bytes.extend_from_slice(&(table.len as u32).to_le_bytes());
            bytes.push(table.bits);
            bytes.push(table.max_distance);
            bytes.extend_from_slice(&(table.data.len() as u32).to_le_bytes());
            bytes.extend_from_slice(&table.data);
        }
        let checksum = cache_checksum(&bytes[CACHE_HEADER_LEN..]);
        bytes[8..CACHE_HEADER_LEN].copy_from_slice(&checksum.to_le_bytes());
        bytes
    }

    fn decode_cache(bytes: &[u8]) -> Result<Self, CacheError> {
        if bytes.len() < CACHE_HEADER_LEN {
            return Err(CacheError::Invalid(
                "file is shorter than the cache header".into(),
            ));
        }
        if bytes[..4] != CACHE_MAGIC {
            return Err(CacheError::Invalid("not a pruning-table cache file".into()));
        }
        let version = read_u32(bytes, 4);
        if version != CACHE_VERSION {
            return Err(CacheError::Invalid(format!(
                "unsupported cache version {version}"
            )));
        }
        let expected_checksum = read_u64(bytes, 8);
        if cache_checksum(&bytes[CACHE_HEADER_LEN..]) != expected_checksum {
            return Err(CacheError::Invalid("checksum mismatch".into()));
        }

        let mut cursor = CACHE_HEADER_LEN;
        let mut tables = Vec::with_capacity(6);
        for (index, expected_len) in Self::expected_lengths().into_iter().enumerate() {
            if bytes.len() - cursor < CACHE_TABLE_HEADER_LEN {
                return Err(CacheError::Invalid(format!(
                    "truncated header for table {index}"
                )));
            }
            let len = read_u32(bytes, cursor) as usize;
            let bits = bytes[cursor + 4];
            let max_distance = bytes[cursor + 5];
            let data_len = read_u32(bytes, cursor + 6) as usize;
            cursor += CACHE_TABLE_HEADER_LEN;
            if len != expected_len {
                return Err(CacheError::Invalid(format!(
                    "table {index} has {len} states, expected {expected_len}"
                )));
            }
            let expected_data_len = match bits {
                4 => len.div_ceil(2),
                8 => len,
                other => {
                    return Err(CacheError::Invalid(format!(
                        "table {index} has invalid bits per entry {other}"
                    )));
                }
            };
            if data_len != expected_data_len {
                return Err(CacheError::Invalid(format!(
                    "table {index} stores {data_len} bytes, expected {expected_data_len}"
                )));
            }
            if bytes.len() - cursor < data_len {
                return Err(CacheError::Invalid(format!(
                    "truncated data for table {index}"
                )));
            }
            let data = &bytes[cursor..cursor + data_len];
            let valid = if bits == 4 {
                max_distance <= 15
                    && data
                        .iter()
                        .all(|&byte| (byte & 0x0f) <= max_distance && (byte >> 4) <= max_distance)
            } else {
                data.iter().all(|&value| value <= max_distance)
            };
            if !valid {
                return Err(CacheError::Invalid(format!(
                    "table {index} contains distances above its maximum"
                )));
            }
            tables.push(PruningTable {
                len,
                bits,
                data: data.to_vec(),
                max_distance,
            });
            cursor += data_len;
        }
        if cursor != bytes.len() {
            return Err(CacheError::Invalid(
                "trailing bytes after the last table".into(),
            ));
        }
        let tables: [PruningTable; 6] = tables
            .try_into()
            .map_err(|_| CacheError::Invalid("wrong number of tables".into()))?;
        let [
            twist_slice,
            flip_slice,
            twist_flip,
            corner_perm,
            phase2_corner_slice,
            phase2_ud_edge_slice,
        ] = tables;
        Ok(Self {
            twist_slice,
            flip_slice,
            twist_flip,
            corner_perm,
            phase2_corner_slice,
            phase2_ud_edge_slice,
        })
    }

    /// Total packed size of all tables in bytes.
    pub fn memory_bytes(&self) -> usize {
        self.twist_slice.memory_bytes()
            + self.flip_slice.memory_bytes()
            + self.twist_flip.memory_bytes()
            + self.corner_perm.memory_bytes()
            + self.phase2_corner_slice.memory_bytes()
            + self.phase2_ud_edge_slice.memory_bytes()
    }

    /// Phase-1 heuristic: max of the three tables that measure distance to G1.
    #[inline]
    pub fn h1(&self, twist: usize, flip: usize, slice: usize) -> u8 {
        self.twist_slice(twist, slice)
            .max(self.flip_slice(flip, slice))
            .max(self.twist_flip(twist, flip))
    }

    /// Phase-2 heuristic: max of the two tables that measure distance to solved.
    #[inline]
    pub fn h2(&self, corner_perm: usize, slice_perm: usize, ud_edge_perm: usize) -> u8 {
        self.phase2_corner_slice(corner_perm, slice_perm)
            .max(self.phase2_ud_edge_slice(ud_edge_perm, slice_perm))
    }

    #[inline]
    pub fn twist_slice(&self, twist: usize, slice: usize) -> u8 {
        debug_assert!(twist < N_TWIST && slice < N_SLICE_POS);
        self.twist_slice.get(twist * N_SLICE_POS + slice)
    }

    #[inline]
    pub fn flip_slice(&self, flip: usize, slice: usize) -> u8 {
        debug_assert!(flip < N_FLIP && slice < N_SLICE_POS);
        self.flip_slice.get(flip * N_SLICE_POS + slice)
    }

    #[inline]
    pub fn twist_flip(&self, twist: usize, flip: usize) -> u8 {
        debug_assert!(twist < N_TWIST && flip < N_FLIP);
        self.twist_flip.get(twist * N_FLIP + flip)
    }

    #[inline]
    pub fn corner_perm(&self, corner_perm: usize) -> u8 {
        debug_assert!(corner_perm < N_CORNER_PERM);
        self.corner_perm.get(corner_perm)
    }

    #[inline]
    pub fn phase2_corner_slice(&self, corner_perm: usize, slice_perm: usize) -> u8 {
        debug_assert!(corner_perm < N_CORNER_PERM && slice_perm < N_SLICE_PERM);
        self.phase2_corner_slice
            .get(corner_perm * N_SLICE_PERM + slice_perm)
    }

    #[inline]
    pub fn phase2_ud_edge_slice(&self, ud_edge_perm: usize, slice_perm: usize) -> u8 {
        debug_assert!(ud_edge_perm < N_UD_EDGE_PERM && slice_perm < N_SLICE_PERM);
        self.phase2_ud_edge_slice
            .get(ud_edge_perm * N_SLICE_PERM + slice_perm)
    }
}

/// BFS over the product of two coordinates. `index = a * size_b + b`.
fn build_pair_table(
    table_a: &MoveTable,
    size_b: usize,
    goal_a: usize,
    goal_b: usize,
    table_b: &MoveTable,
    moves: &[Move],
) -> PruningTable {
    assert_eq!(table_b.len(), size_b, "coordinate B size mismatch");
    let total = table_a.len() * size_b;
    let goal = goal_a * size_b + goal_b;
    assert!(goal < total, "goal index out of range");

    let mut distances = vec![UNVISITED; total];
    distances[goal] = 0;

    let mut frontier = vec![goal as u32];
    let mut next = Vec::new();
    let mut depth = 0u8;

    while !frontier.is_empty() {
        depth += 1;
        next.clear();
        for &state in &frontier {
            let state = state as usize;
            let a = state / size_b;
            let b = state % size_b;
            let row_a = table_a.row(a);
            let row_b = table_b.row(b);
            for m in moves {
                let column = m.index();
                let next_a = row_a[column];
                let next_b = row_b[column];
                debug_assert!(
                    next_a != u16::MAX && next_b != u16::MAX,
                    "unsupported move {m} in pruning table"
                );
                let next_state = next_a as usize * size_b + next_b as usize;
                if distances[next_state] == UNVISITED {
                    distances[next_state] = depth;
                    next.push(next_state as u32);
                }
            }
        }
        std::mem::swap(&mut frontier, &mut next);
    }

    PruningTable::from_distances(&distances)
}

/// BFS over a single coordinate.
fn build_single_table(table: &MoveTable, goal: usize, moves: &[Move]) -> PruningTable {
    let total = table.len();
    assert!(goal < total, "goal index out of range");

    let mut distances = vec![UNVISITED; total];
    distances[goal] = 0;

    let mut frontier = vec![goal as u32];
    let mut next = Vec::new();
    let mut depth = 0u8;

    while !frontier.is_empty() {
        depth += 1;
        next.clear();
        for &state in &frontier {
            let row = table.row(state as usize);
            for m in moves {
                let next_state = row[m.index()];
                debug_assert!(
                    next_state != u16::MAX,
                    "unsupported move {m} in pruning table"
                );
                let next_state = next_state as usize;
                if distances[next_state] == UNVISITED {
                    distances[next_state] = depth;
                    next.push(next_state as u32);
                }
            }
        }
        std::mem::swap(&mut frontier, &mut next);
    }

    PruningTable::from_distances(&distances)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_descent(
        table: &PruningTable,
        neighbors: impl Fn(usize) -> Vec<usize>,
        indices: &[usize],
    ) {
        for &index in indices {
            let distance = table.get(index);
            if distance == 0 {
                continue;
            }
            let has_step_down = neighbors(index)
                .into_iter()
                .any(|next| table.get(next) == distance - 1);
            assert!(
                has_step_down,
                "state {index} at distance {distance} has no move to distance {}",
                distance - 1
            );
        }
    }

    #[test]
    fn packing_round_trips_4_and_8_bits() {
        let distances_4: Vec<u8> = (0..1001).map(|i| (i % 16) as u8).collect();
        let table = PruningTable::from_distances(&distances_4);
        assert_eq!(table.bits_per_entry(), 4);
        assert_eq!(table.max_distance(), 15);
        assert_eq!(table.memory_bytes(), 501);
        for (index, &distance) in distances_4.iter().enumerate() {
            assert_eq!(table.get(index), distance);
        }
        let histogram = table.histogram();
        assert_eq!(histogram.len(), 16);
        assert_eq!(histogram.iter().sum::<usize>(), 1001);

        let distances_8: Vec<u8> = (0..1000).map(|i| (i % 21) as u8).collect();
        let table = PruningTable::from_distances(&distances_8);
        assert_eq!(table.bits_per_entry(), 8);
        assert_eq!(table.max_distance(), 20);
        assert_eq!(table.memory_bytes(), 1000);
        for (index, &distance) in distances_8.iter().enumerate() {
            assert_eq!(table.get(index), distance);
        }
    }

    #[test]
    fn global_tables_have_expected_goals() {
        let tables = PruningTables::global();
        assert_eq!(tables.twist_slice(0, SLICE_SOLVED), 0);
        assert_eq!(tables.flip_slice(0, SLICE_SOLVED), 0);
        assert_eq!(tables.twist_flip(0, 0), 0);
        assert_eq!(tables.corner_perm(0), 0);
        assert_eq!(tables.phase2_corner_slice(0, 0), 0);
        assert_eq!(tables.phase2_ud_edge_slice(0, 0), 0);
        assert_eq!(tables.twist_slice.len(), N_TWIST * N_SLICE_POS);
        assert_eq!(tables.flip_slice.len(), N_FLIP * N_SLICE_POS);
        assert_eq!(tables.twist_flip.len(), N_TWIST * N_FLIP);
        assert_eq!(tables.corner_perm.len(), N_CORNER_PERM);
        assert_eq!(
            tables.phase2_corner_slice.len(),
            N_CORNER_PERM * N_SLICE_PERM
        );
        assert_eq!(
            tables.phase2_ud_edge_slice.len(),
            N_UD_EDGE_PERM * N_SLICE_PERM
        );
        assert!(tables.memory_bytes() > 1_000_000);
    }

    #[test]
    fn every_table_has_a_greedy_step_towards_its_goal() {
        use rand::{RngExt, SeedableRng, rngs::StdRng};
        let tables = PruningTables::global();
        let mut rng = StdRng::seed_from_u64(17);
        let slice_moves = slice_pos_move_table();
        let twist_moves = twist_move_table();
        let flip_moves = flip_move_table();
        let corner_moves = corner_perm_move_table();
        let slice_perm_moves = slice_perm_move_table();
        let ud_moves = ud_edge_perm_move_table();

        // Sampled for the large tables; exhaustive for the smallest.
        let twist_slice_indices: Vec<usize> = (0..20_000)
            .map(|_| rng.random_range(0..N_TWIST * N_SLICE_POS))
            .collect();
        assert_descent(
            &tables.twist_slice,
            |index| {
                Move::ALL
                    .iter()
                    .map(|&m| {
                        twist_moves.apply(index / N_SLICE_POS, m) * N_SLICE_POS
                            + slice_moves.apply(index % N_SLICE_POS, m)
                    })
                    .collect()
            },
            &twist_slice_indices,
        );

        let flip_slice_indices: Vec<usize> = (0..20_000)
            .map(|_| rng.random_range(0..N_FLIP * N_SLICE_POS))
            .collect();
        assert_descent(
            &tables.flip_slice,
            |index| {
                Move::ALL
                    .iter()
                    .map(|&m| {
                        flip_moves.apply(index / N_SLICE_POS, m) * N_SLICE_POS
                            + slice_moves.apply(index % N_SLICE_POS, m)
                    })
                    .collect()
            },
            &flip_slice_indices,
        );

        let twist_flip_indices: Vec<usize> = (0..3000)
            .map(|_| rng.random_range(0..N_TWIST * N_FLIP))
            .collect();
        assert_descent(
            &tables.twist_flip,
            |index| {
                Move::ALL
                    .iter()
                    .map(|&m| {
                        twist_moves.apply(index / N_FLIP, m) * N_FLIP
                            + flip_moves.apply(index % N_FLIP, m)
                    })
                    .collect()
            },
            &twist_flip_indices,
        );

        let corner_indices: Vec<usize> = (0..N_CORNER_PERM).collect();
        assert_descent(
            &tables.corner_perm,
            |index| {
                Move::ALL
                    .iter()
                    .map(|&m| corner_moves.apply(index, m))
                    .collect()
            },
            &corner_indices,
        );

        let phase2_corner_indices: Vec<usize> = (0..3000)
            .map(|_| rng.random_range(0..N_CORNER_PERM * N_SLICE_PERM))
            .collect();
        assert_descent(
            &tables.phase2_corner_slice,
            |index| {
                Move::G1_MOVES
                    .iter()
                    .map(|&m| {
                        corner_moves.apply(index / N_SLICE_PERM, m) * N_SLICE_PERM
                            + slice_perm_moves.apply(index % N_SLICE_PERM, m)
                    })
                    .collect()
            },
            &phase2_corner_indices,
        );

        let phase2_ud_indices: Vec<usize> = (0..3000)
            .map(|_| rng.random_range(0..N_UD_EDGE_PERM * N_SLICE_PERM))
            .collect();
        assert_descent(
            &tables.phase2_ud_edge_slice,
            |index| {
                Move::G1_MOVES
                    .iter()
                    .map(|&m| {
                        ud_moves.apply(index / N_SLICE_PERM, m) * N_SLICE_PERM
                            + slice_perm_moves.apply(index % N_SLICE_PERM, m)
                    })
                    .collect()
            },
            &phase2_ud_indices,
        );
    }

    fn temp_cache_path(tag: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "rubiks-pruning-cache-{}-{tag}-{id}.bin",
            std::process::id()
        ))
    }

    #[test]
    fn cache_round_trips_all_tables() {
        let tables = PruningTables::global();
        let path = temp_cache_path("round-trip");
        tables.save_to_cache(&path).expect("save cache");
        let loaded = PruningTables::load_from_cache(&path).expect("load cache");
        for (original, restored) in tables
            .tables_in_cache_order()
            .iter()
            .zip(loaded.tables_in_cache_order())
        {
            assert_eq!(restored.len, original.len);
            assert_eq!(restored.bits, original.bits);
            assert_eq!(restored.max_distance, original.max_distance);
            assert_eq!(restored.data, original.data);
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn cache_rejects_corruption_and_bad_versions() {
        let tables = PruningTables::global();
        let valid = tables.encode_cache();

        // Payload corruption is caught by the checksum.
        let mut corrupted = valid.clone();
        let last = corrupted.len() - 1;
        corrupted[last] ^= 0x01;
        assert!(matches!(
            PruningTables::decode_cache(&corrupted),
            Err(CacheError::Invalid(_))
        ));

        // A wrong version is rejected even with a matching checksum.
        let mut wrong_version = valid.clone();
        wrong_version[4..8].copy_from_slice(&(CACHE_VERSION + 1).to_le_bytes());
        let digest = cache_checksum(&wrong_version[CACHE_HEADER_LEN..]);
        wrong_version[8..CACHE_HEADER_LEN].copy_from_slice(&digest.to_le_bytes());
        assert!(matches!(
            PruningTables::decode_cache(&wrong_version),
            Err(CacheError::Invalid(_))
        ));

        // Truncation, trailing bytes, and a bad magic are invalid.
        assert!(PruningTables::decode_cache(&valid[..CACHE_HEADER_LEN - 1]).is_err());
        assert!(PruningTables::decode_cache(&valid[..valid.len() - 1]).is_err());
        let mut extended = valid;
        extended.push(0);
        let digest = cache_checksum(&extended[CACHE_HEADER_LEN..]);
        extended[8..CACHE_HEADER_LEN].copy_from_slice(&digest.to_le_bytes());
        assert!(matches!(
            PruningTables::decode_cache(&extended),
            Err(CacheError::Invalid(_))
        ));
        let mut bad_magic = tables.encode_cache();
        bad_magic[0] = b'X';
        assert!(matches!(
            PruningTables::decode_cache(&bad_magic),
            Err(CacheError::Invalid(_))
        ));

        assert!(matches!(
            PruningTables::load_from_cache(&temp_cache_path("missing")),
            Err(CacheError::Io(_))
        ));
    }

    #[test]
    fn load_or_build_cached_writes_and_repairs_the_cache() {
        let path = temp_cache_path("repair");
        let built = PruningTables::load_or_build_cached(&path);
        assert!(path.is_file());
        let cached = PruningTables::load_or_build_cached(&path);
        for (original, restored) in built
            .tables_in_cache_order()
            .iter()
            .zip(cached.tables_in_cache_order())
        {
            assert_eq!(restored.data, original.data);
        }

        // A corrupt file falls back to building and writes a valid cache again.
        std::fs::write(&path, b"garbage").unwrap();
        let repaired = PruningTables::load_or_build_cached(&path);
        assert_eq!(repaired.twist_slice.data, built.twist_slice.data);
        assert!(PruningTables::load_from_cache(&path).is_ok());
        let _ = std::fs::remove_file(&path);
    }
}
