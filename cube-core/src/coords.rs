//! Standard solver coordinates and their move tables.
//!
//! Coordinates are partial views of a cube state. Each coordinate has a
//! canonical representative: writing an index into a solved cube produces a
//! valid cube with that coordinate. The cached move tables map
//! `(coordinate, move) -> coordinate` and are the building blocks for pruning
//! tables in the solver crate.
//!
//! Phase-1 coordinates (`Twist`, `Flip`, `SlicePos`, `CornerPerm`) are closed
//! under all 18 moves. Phase-2 coordinates (`SlicePerm`, `UdEdgePerm`) are only
//! defined inside `G1`, so their tables leave unsupported moves as a sentinel
//! and [`MoveTable::apply`] panics if such an entry is used.

use core::fmt;
use std::sync::OnceLock;

use crate::cube::{Cube, permutation_parity};
use crate::moves::Move;

/// Number of corner-orientation states: `3^7`.
pub const N_TWIST: usize = 2_187;
/// Number of edge-orientation states: `2^11`.
pub const N_FLIP: usize = 2_048;
/// Number of corner permutations: `8!`.
pub const N_CORNER_PERM: usize = 40_320;
/// Number of ways to place the four middle-layer edges: `C(12, 4)`.
pub const N_SLICE_POS: usize = 495;
/// Number of orderings of the four middle-layer edges: `4!`.
pub const N_SLICE_PERM: usize = 24;
/// Number of orderings of the eight U/D edges: `8!`.
pub const N_UD_EDGE_PERM: usize = 40_320;
/// Number of full edge permutations: `12!`.
pub const N_EDGE_PERM: usize = 479_001_600;

/// A partial cube coordinate.
pub trait Coordinate: Copy + Eq + fmt::Debug {
    /// Number of values this coordinate can take.
    const SIZE: usize;

    fn from_index(index: usize) -> Self;
    fn index(self) -> usize;

    /// Encode from a cube. Returns `None` when a phase-2 coordinate is not
    /// defined because the state is outside `G1`.
    fn from_cube(cube: &Cube) -> Option<Self>;

    /// Write this coordinate into a cube. The parity of the opposite
    /// permutation is adjusted when needed, so writing into a solved cube
    /// yields a solvable state. Pieces shared with other coordinates may be
    /// overwritten; start from a solved cube for a canonical representative.
    fn write_to(self, cube: &mut Cube);

    /// Whether `m` keeps this coordinate well-defined. Phase-2 coordinates
    /// reject quarter turns of R, L, F and B.
    fn supports_move(m: Move) -> bool {
        let _ = m;
        true
    }
}

/// Corner orientation (twist), indexed by the first seven corners in base 3.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Twist(u16);

impl Twist {
    pub const SOLVED: Self = Self(0);
}

impl Coordinate for Twist {
    const SIZE: usize = N_TWIST;

    fn from_index(index: usize) -> Self {
        assert!(index < N_TWIST, "twist index out of range");
        Self(index as u16)
    }

    fn index(self) -> usize {
        self.0 as usize
    }

    fn from_cube(cube: &Cube) -> Option<Self> {
        let mut index = 0u16;
        for position in (0..7).rev() {
            debug_assert!(cube.co[position] < 3);
            index = index * 3 + cube.co[position] as u16;
        }
        Some(Self(index))
    }

    fn write_to(self, cube: &mut Cube) {
        let mut rest = self.0;
        let mut sum = 0u16;
        for orientation in cube.co.iter_mut().take(7) {
            let twist = rest % 3;
            rest /= 3;
            *orientation = twist as u8;
            sum += twist;
        }
        cube.co[7] = ((3 - sum % 3) % 3) as u8;
    }
}

/// Edge orientation (flip), indexed by the first eleven edges in base 2.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Flip(u16);

impl Flip {
    pub const SOLVED: Self = Self(0);
}

impl Coordinate for Flip {
    const SIZE: usize = N_FLIP;

    fn from_index(index: usize) -> Self {
        assert!(index < N_FLIP, "flip index out of range");
        Self(index as u16)
    }

    fn index(self) -> usize {
        self.0 as usize
    }

    fn from_cube(cube: &Cube) -> Option<Self> {
        let mut index = 0u16;
        for position in (0..11).rev() {
            debug_assert!(cube.eo[position] < 2);
            index = index * 2 + cube.eo[position] as u16;
        }
        Some(Self(index))
    }

    fn write_to(self, cube: &mut Cube) {
        let mut rest = self.0;
        let mut sum = 0u8;
        for orientation in cube.eo.iter_mut().take(11) {
            let flip = (rest & 1) as u8;
            rest >>= 1;
            *orientation = flip;
            sum ^= flip;
        }
        cube.eo[11] = sum;
    }
}

/// Corner permutation (`8!` states).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CornerPerm(u16);

impl CornerPerm {
    pub const SOLVED: Self = Self(0);
}

impl Coordinate for CornerPerm {
    const SIZE: usize = N_CORNER_PERM;

    fn from_index(index: usize) -> Self {
        assert!(
            index < N_CORNER_PERM,
            "corner permutation index out of range"
        );
        Self(index as u16)
    }

    fn index(self) -> usize {
        self.0 as usize
    }

    fn from_cube(cube: &Cube) -> Option<Self> {
        Some(Self(rank_perm(&cube.cp) as u16))
    }

    fn write_to(self, cube: &mut Cube) {
        unrank_perm(self.0 as u32, &mut cube.cp);
        if permutation_parity(&cube.cp) != permutation_parity(&cube.ep) {
            cube.ep.swap(0, 1);
        }
    }
}

/// Positions of the four middle-layer edges, ignoring their order (`C(12, 4)` states).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SlicePos(u16);

impl SlicePos {
    pub const SOLVED: Self = Self(494);
}

impl Coordinate for SlicePos {
    const SIZE: usize = N_SLICE_POS;

    fn from_index(index: usize) -> Self {
        assert!(index < N_SLICE_POS, "slice position index out of range");
        Self(index as u16)
    }

    fn index(self) -> usize {
        self.0 as usize
    }

    fn from_cube(cube: &Cube) -> Option<Self> {
        let mut rank = 0usize;
        let mut found = 0usize;
        for (position, &cubie) in cube.ep.iter().enumerate() {
            if cubie >= 8 {
                found += 1;
                rank += binom(position, found);
            }
        }
        if found != 4 {
            return None;
        }
        Some(Self(rank as u16))
    }

    fn write_to(self, cube: &mut Cube) {
        let slice_positions = unrank_slice_positions(self.0 as usize);
        let mut next_slice = 8u8;
        let mut next_ud = 0u8;
        let mut ud_positions = [0usize; 8];
        let mut ud_count = 0;
        for (position, slot) in cube.ep.iter_mut().enumerate() {
            if slice_positions.contains(&position) {
                *slot = next_slice;
                next_slice += 1;
            } else {
                *slot = next_ud;
                ud_positions[ud_count] = position;
                ud_count += 1;
                next_ud += 1;
            }
        }
        debug_assert_eq!(ud_count, 8);

        if permutation_parity(&cube.cp) != permutation_parity(&cube.ep) {
            cube.ep.swap(ud_positions[0], ud_positions[1]);
        }
    }
}

/// Ordering of the four middle-layer edges inside the middle layer (`4!` states).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SlicePerm(u8);

impl SlicePerm {
    pub const SOLVED: Self = Self(0);
}

impl Coordinate for SlicePerm {
    const SIZE: usize = N_SLICE_PERM;

    fn from_index(index: usize) -> Self {
        assert!(index < N_SLICE_PERM, "slice permutation index out of range");
        Self(index as u8)
    }

    fn index(self) -> usize {
        self.0 as usize
    }

    fn from_cube(cube: &Cube) -> Option<Self> {
        let mut local = [0u8; 4];
        let mut seen = [false; 4];
        for (i, slot) in local.iter_mut().enumerate() {
            let cubie = cube.ep[8 + i];
            if cubie < 8 {
                return None;
            }
            let value = cubie - 8;
            if value >= 4 || seen[value as usize] {
                return None;
            }
            seen[value as usize] = true;
            *slot = value;
        }
        Some(Self(rank_perm(&local) as u8))
    }

    fn write_to(self, cube: &mut Cube) {
        let mut local = [0u8; 4];
        unrank_perm(self.0 as u32, &mut local);
        for (i, value) in local.into_iter().enumerate() {
            cube.ep[8 + i] = value + 8;
        }
        if permutation_parity(&cube.cp) != permutation_parity(&cube.ep) {
            let mut positions = [0usize; 2];
            let mut found = 0;
            for (position, &cubie) in cube.ep.iter().enumerate().take(8) {
                if cubie < 8 {
                    positions[found] = position;
                    found += 1;
                    if found == 2 {
                        break;
                    }
                }
            }
            debug_assert_eq!(found, 2, "slice permutation needs a G1 base");
            if found == 2 {
                cube.ep.swap(positions[0], positions[1]);
            }
        }
    }

    fn supports_move(m: Move) -> bool {
        m.preserves_g1()
    }
}

/// Ordering of the eight U/D edges in the U/D layer (`8!` states).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct UdEdgePerm(u16);

impl UdEdgePerm {
    pub const SOLVED: Self = Self(0);
}

impl Coordinate for UdEdgePerm {
    const SIZE: usize = N_UD_EDGE_PERM;

    fn from_index(index: usize) -> Self {
        assert!(
            index < N_UD_EDGE_PERM,
            "UD edge permutation index out of range"
        );
        Self(index as u16)
    }

    fn index(self) -> usize {
        self.0 as usize
    }

    fn from_cube(cube: &Cube) -> Option<Self> {
        let mut seen = [false; 8];
        for &cubie in &cube.ep[..8] {
            if cubie >= 8 || seen[cubie as usize] {
                return None;
            }
            seen[cubie as usize] = true;
        }
        Some(Self(rank_perm(&cube.ep[..8]) as u16))
    }

    fn write_to(self, cube: &mut Cube) {
        unrank_perm(self.0 as u32, &mut cube.ep[..8]);
        if permutation_parity(&cube.cp) != permutation_parity(&cube.ep) {
            let mut positions = [0usize; 2];
            let mut found = 0;
            for (position, &cubie) in cube.ep.iter().enumerate().skip(8) {
                if cubie >= 8 {
                    positions[found] = position;
                    found += 1;
                    if found == 2 {
                        break;
                    }
                }
            }
            debug_assert_eq!(found, 2, "UD edge permutation needs a G1 base");
            if found == 2 {
                cube.ep.swap(positions[0], positions[1]);
            }
        }
    }

    fn supports_move(m: Move) -> bool {
        m.preserves_g1()
    }
}

/// Full edge permutation (`12!` states).
///
/// This is useful for hashing and serialization, but no move table is provided:
/// a dense `12! * 18` table of 32-bit entries would need roughly 34 GB.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EdgePerm(u32);

impl EdgePerm {
    pub const SIZE: usize = N_EDGE_PERM;
    pub const SOLVED: Self = Self(0);

    pub const fn from_index(index: usize) -> Self {
        assert!(index < N_EDGE_PERM, "edge permutation index out of range");
        Self(index as u32)
    }

    pub const fn index(self) -> usize {
        self.0 as usize
    }

    pub fn from_cube(cube: &Cube) -> Self {
        Self(rank_perm(&cube.ep))
    }

    pub fn write_to(self, cube: &mut Cube) {
        unrank_perm(self.0, &mut cube.ep);
        if permutation_parity(&cube.cp) != permutation_parity(&cube.ep) {
            cube.cp.swap(0, 1);
        }
    }
}

/// A dense move table for one coordinate.
///
/// Rows are coordinate indices and columns are move indices (`0..18`). Entries
/// for moves a coordinate does not support are `u16::MAX`.
#[derive(Clone, Debug)]
pub struct MoveTable {
    entries: Vec<[u16; 18]>,
}

impl MoveTable {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Look up the result of a move, panicking if the move is unsupported.
    pub fn apply(&self, index: usize, m: Move) -> usize {
        let value = self.entries[index][m.index()];
        assert_ne!(
            value,
            u16::MAX,
            "move {m} is not supported by this coordinate"
        );
        value as usize
    }

    /// Look up the result of a move, returning `None` for unsupported moves.
    pub fn get(&self, index: usize, m: Move) -> Option<usize> {
        match *self.entries.get(index)?.get(m.index())? {
            u16::MAX => None,
            value => Some(value as usize),
        }
    }

    pub fn row(&self, index: usize) -> &[u16; 18] {
        &self.entries[index]
    }
}

/// Build a dense move table by decoding each coordinate, applying each
/// supported move, and re-encoding.
pub fn build_move_table<C: Coordinate>() -> MoveTable {
    let mut entries = vec![[u16::MAX; 18]; C::SIZE];
    for (index, row) in entries.iter_mut().enumerate() {
        let coordinate = C::from_index(index);
        let mut cube = Cube::SOLVED;
        coordinate.write_to(&mut cube);

        for m in Move::ALL {
            if !C::supports_move(m) {
                continue;
            }
            let mut moved = cube;
            moved.apply(m);
            let next =
                C::from_cube(&moved).expect("a supported move must keep the coordinate defined");
            row[m.index()] = next.index() as u16;
        }
    }
    MoveTable { entries }
}

macro_rules! cached_move_table {
    ($(#[$meta:meta])* $name:ident, $coordinate:ty) => {
        $(#[$meta])*
        pub fn $name() -> &'static MoveTable {
            static TABLE: OnceLock<MoveTable> = OnceLock::new();
            TABLE.get_or_init(build_move_table::<$coordinate>)
        }
    };
}

cached_move_table!(
    /// Cached move table for [`Twist`].
    twist_move_table,
    Twist
);
cached_move_table!(
    /// Cached move table for [`Flip`].
    flip_move_table,
    Flip
);
cached_move_table!(
    /// Cached move table for [`CornerPerm`].
    corner_perm_move_table,
    CornerPerm
);
cached_move_table!(
    /// Cached move table for [`SlicePos`].
    slice_pos_move_table,
    SlicePos
);
cached_move_table!(
    /// Cached move table for [`SlicePerm`] (G1 moves only).
    slice_perm_move_table,
    SlicePerm
);
cached_move_table!(
    /// Cached move table for [`UdEdgePerm`] (G1 moves only).
    ud_edge_perm_move_table,
    UdEdgePerm
);

const FACTORIAL: [u32; 13] = [
    1,
    1,
    2,
    6,
    24,
    120,
    720,
    5_040,
    40_320,
    362_880,
    3_628_800,
    39_916_800,
    479_001_600,
];

/// Rank a permutation into `0..n!` using its Lehmer code.
///
/// `perm` must have at most 12 elements (otherwise `12!` does not fit in a
/// `u32`).
pub fn rank_perm(perm: &[u8]) -> u32 {
    let n = perm.len();
    assert!(n <= 12, "permutations longer than 12 are not supported");
    let mut rank = 0u32;
    for i in 0..n {
        let mut smaller = 0u32;
        for j in (i + 1)..n {
            if perm[j] < perm[i] {
                smaller += 1;
            }
        }
        rank += smaller * FACTORIAL[n - 1 - i];
    }
    rank
}

/// Inverse of [`rank_perm`]. The length of `out` determines `n`.
pub fn unrank_perm(rank: u32, out: &mut [u8]) {
    let n = out.len();
    assert!(n <= 12, "permutations longer than 12 are not supported");
    assert!(
        (rank as usize) < FACTORIAL[n] as usize,
        "permutation rank out of range"
    );

    let mut available = [0u8, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
    let mut remaining = n;
    let mut rank = rank;
    for slot in out.iter_mut() {
        let block = FACTORIAL[remaining - 1];
        let choice = (rank / block) as usize;
        rank %= block;
        *slot = available[choice];
        for i in choice..remaining - 1 {
            available[i] = available[i + 1];
        }
        remaining -= 1;
    }
}

fn binom(n: usize, k: usize) -> usize {
    if k > n {
        return 0;
    }
    let mut result = 1usize;
    for i in 0..k {
        result = result * (n - i) / (i + 1);
    }
    result
}

fn unrank_slice_positions(mut rank: usize) -> [usize; 4] {
    debug_assert!(rank < N_SLICE_POS);
    let mut positions = [0usize; 4];
    for k in (1..=4).rev() {
        let mut position = 11;
        while binom(position, k) > rank {
            position -= 1;
        }
        positions[k - 1] = position;
        rank -= binom(position, k);
    }
    positions
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::moves::Face;
    use rand::{RngExt, SeedableRng, rngs::StdRng, seq::SliceRandom};

    fn solved_with<C: Coordinate>(coordinate: C) -> Cube {
        let mut cube = Cube::SOLVED;
        coordinate.write_to(&mut cube);
        cube
    }

    #[test]
    fn permutation_rank_round_trips() {
        let mut rng = StdRng::seed_from_u64(11);
        for n in 0..=12 {
            for _ in 0..100 {
                let mut perm = [0u8; 12];
                for (i, value) in perm[..n].iter_mut().enumerate() {
                    *value = i as u8;
                }
                perm[..n].shuffle(&mut rng);
                let rank = rank_perm(&perm[..n]);
                let mut out = [0u8; 12];
                unrank_perm(rank, &mut out[..n]);
                assert_eq!(out[..n], perm[..n], "n = {n}, rank = {rank}");
            }
        }
    }

    #[test]
    fn slice_position_round_trips() {
        for index in 0..N_SLICE_POS {
            let coordinate = SlicePos::from_index(index);
            let cube = solved_with(coordinate);
            assert!(cube.is_valid());
            assert_eq!(SlicePos::from_cube(&cube), Some(coordinate));
        }
    }

    #[test]
    fn every_coordinate_round_trips() {
        fn check<C: Coordinate>() {
            for index in 0..C::SIZE {
                let coordinate = C::from_index(index);
                let cube = solved_with(coordinate);
                assert!(cube.is_valid(), "index {index}");
                assert_eq!(C::from_cube(&cube), Some(coordinate), "index {index}");
            }
        }
        check::<Twist>();
        check::<Flip>();
        check::<CornerPerm>();
        check::<SlicePos>();
        check::<SlicePerm>();
        check::<UdEdgePerm>();
    }

    #[test]
    fn full_edge_permutation_round_trips() {
        let mut rng = StdRng::seed_from_u64(5);
        for _ in 0..1_000 {
            let cube = Cube::random(&mut rng);
            let coordinate = EdgePerm::from_cube(&cube);
            let mut rebuilt = Cube::SOLVED;
            coordinate.write_to(&mut rebuilt);
            assert!(rebuilt.is_valid());
            assert_eq!(EdgePerm::from_cube(&rebuilt), coordinate);
        }
    }

    #[test]
    fn move_tables_match_direct_application() {
        fn check<C: Coordinate>(table: &MoveTable, moves: &[Move], rng: &mut StdRng) {
            for _ in 0..200 {
                let mut cube = Cube::random(rng);
                if !C::supports_move(Move::R) {
                    // Build a G1 representative instead.
                    cube = Cube::SOLVED;
                    for _ in 0..30 {
                        let m = Move::G1_MOVES[rng.random_range(0..Move::G1_MOVES.len())];
                        cube.apply(m);
                    }
                }
                let before = C::from_cube(&cube).expect("coordinate defined");
                for &m in moves {
                    let mut moved = cube;
                    moved.apply(m);
                    let direct = C::from_cube(&moved).expect("coordinate stays defined");
                    assert_eq!(
                        table.apply(before.index(), m),
                        direct.index(),
                        "coordinate {:?}, move {m}",
                        before
                    );
                }
            }
        }

        let mut rng = StdRng::seed_from_u64(21);
        check::<Twist>(twist_move_table(), &Move::ALL, &mut rng);
        check::<Flip>(flip_move_table(), &Move::ALL, &mut rng);
        check::<CornerPerm>(corner_perm_move_table(), &Move::ALL, &mut rng);
        check::<SlicePos>(slice_pos_move_table(), &Move::ALL, &mut rng);
        check::<SlicePerm>(slice_perm_move_table(), &Move::G1_MOVES, &mut rng);
        check::<UdEdgePerm>(ud_edge_perm_move_table(), &Move::G1_MOVES, &mut rng);
    }

    #[test]
    fn phase_two_tables_reject_quarter_side_turns() {
        let table = slice_perm_move_table();
        assert_eq!(table.get(0, Move::R), None);
        assert!(table.get(0, Move::R2).is_some());
        let table = ud_edge_perm_move_table();
        assert_eq!(table.get(0, Move::F), None);
        assert!(table.get(0, Move::F2).is_some());
    }

    #[test]
    fn slice_position_solved_index_is_494() {
        assert_eq!(SlicePos::from_cube(&Cube::SOLVED), Some(SlicePos::SOLVED));
        let mut cube = Cube::SOLVED;
        cube.apply(Move::R);
        assert_ne!(
            SlicePos::from_cube(&cube).unwrap().index(),
            SlicePos::SOLVED.index()
        );
    }

    #[test]
    fn g1_coordinates_reject_states_outside_g1() {
        let mut cube = Cube::SOLVED;
        cube.apply(Move::R);
        assert_eq!(SlicePerm::from_cube(&cube), None);
        assert_eq!(UdEdgePerm::from_cube(&cube), None);
        assert!(!cube.is_in_g1());

        let mut cube = Cube::SOLVED;
        cube.apply(Move::R2);
        assert!(cube.is_in_g1());
        assert!(SlicePerm::from_cube(&cube).is_some());
        assert!(UdEdgePerm::from_cube(&cube).is_some());
    }

    #[test]
    fn face_move_tables_have_expected_orders() {
        for face in Face::ALL {
            let quarter = Move::new(face, 1);
            let mut cube = Cube::SOLVED;
            for _ in 0..4 {
                cube.apply(quarter);
            }
            assert!(cube.is_solved(), "face {face}");
        }
    }
}
