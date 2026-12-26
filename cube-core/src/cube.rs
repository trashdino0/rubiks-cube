//! Cubie-level cube state, validation, and random state generation.

use core::fmt;

use rand::{Rng, RngExt, seq::SliceRandom};

use crate::moves::{Move, MoveTransform};

pub const N_CORNERS: usize = 8;
pub const N_EDGES: usize = 12;

/// Cubie names in position order.
pub const CORNER_NAMES: [&str; N_CORNERS] =
    ["URF", "UFL", "ULB", "UBR", "DFR", "DLF", "DBL", "DRB"];
pub const EDGE_NAMES: [&str; N_EDGES] = [
    "UR", "UF", "UL", "UB", "DR", "DF", "DL", "DB", "FR", "FL", "BL", "BR",
];

/// A Rubik's Cube in Kociemba-style cubie coordinates.
///
/// Each array is indexed by *position*. For example, `cp[0]` is the corner
/// cubie currently in the URF position, and `co[0]` is that cubie's twist.
/// Cubie labels use the conventional order documented by [`CORNER_NAMES`] and
/// [`EDGE_NAMES`].
///
/// Corner orientation is 0, 1 or 2; edge orientation is 0 or 1. A state is
/// solvable exactly when both permutations are valid, the orientation sums are
/// zero modulo 3 and 2 respectively, and the two permutation parities match.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Cube {
    pub cp: [u8; N_CORNERS],
    pub co: [u8; N_CORNERS],
    pub ep: [u8; N_EDGES],
    pub eo: [u8; N_EDGES],
}

impl Cube {
    /// The solved state.
    pub const SOLVED: Self = Self {
        cp: [0, 1, 2, 3, 4, 5, 6, 7],
        co: [0; N_CORNERS],
        ep: [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
        eo: [0; N_EDGES],
    };

    /// Construct and validate a cube from raw cubie arrays.
    pub fn new(
        cp: [u8; N_CORNERS],
        co: [u8; N_CORNERS],
        ep: [u8; N_EDGES],
        eo: [u8; N_EDGES],
    ) -> Result<Self, ValidationError> {
        let cube = Self { cp, co, ep, eo };
        cube.validate()?;
        Ok(cube)
    }

    /// Apply one face turn.
    pub fn apply(&mut self, m: Move) {
        self.apply_transform(m.transform());
    }

    /// Apply a precomputed transform.
    pub fn apply_transform(&mut self, t: &MoveTransform) {
        let mut cp = [0u8; N_CORNERS];
        let mut co = [0u8; N_CORNERS];
        let mut ep = [0u8; N_EDGES];
        let mut eo = [0u8; N_EDGES];

        for p in 0..N_CORNERS {
            let dest = t.corner_dest[p] as usize;
            cp[dest] = self.cp[p];
            co[dest] = (self.co[p] + t.corner_twist[p]) % 3;
        }
        for p in 0..N_EDGES {
            let dest = t.edge_dest[p] as usize;
            ep[dest] = self.ep[p];
            eo[dest] = self.eo[p] ^ t.edge_flip[p];
        }

        self.cp = cp;
        self.co = co;
        self.ep = ep;
        self.eo = eo;
    }

    /// Apply a sequence of face turns in order.
    pub fn apply_moves(&mut self, moves: &[Move]) {
        for &m in moves {
            self.apply(m);
        }
    }

    /// Build a cube by applying a sequence to the solved state.
    pub fn from_moves(moves: &[Move]) -> Self {
        let mut cube = Self::SOLVED;
        cube.apply_moves(moves);
        cube
    }

    pub fn is_solved(&self) -> bool {
        *self == Self::SOLVED
    }

    /// True when the state lies in the two-phase subgroup
    /// `G1 = <U, D, R2, L2, F2, B2>`: all orientations solved and all four
    /// middle-layer edges in the middle layer.
    pub fn is_in_g1(&self) -> bool {
        self.co.iter().all(|&o| o == 0)
            && self.eo.iter().all(|&o| o == 0)
            && (0..8).all(|p| self.ep[p] < 8)
            && (8..12).all(|p| self.ep[p] >= 8)
    }

    /// Check every solvability invariant.
    pub fn validate(&self) -> Result<(), ValidationError> {
        let mut seen = [false; N_CORNERS];
        for &cubie in &self.cp {
            let Some(slot) = seen.get_mut(cubie as usize) else {
                return Err(ValidationError::CornerPermutation);
            };
            if *slot {
                return Err(ValidationError::CornerPermutation);
            }
            *slot = true;
        }

        let mut seen = [false; N_EDGES];
        for &cubie in &self.ep {
            let Some(slot) = seen.get_mut(cubie as usize) else {
                return Err(ValidationError::EdgePermutation);
            };
            if *slot {
                return Err(ValidationError::EdgePermutation);
            }
            *slot = true;
        }

        for (position, &orientation) in self.co.iter().enumerate() {
            if orientation >= 3 {
                return Err(ValidationError::CornerOrientation {
                    position: position as u8,
                    value: orientation,
                });
            }
        }
        for (position, &orientation) in self.eo.iter().enumerate() {
            if orientation >= 2 {
                return Err(ValidationError::EdgeOrientation {
                    position: position as u8,
                    value: orientation,
                });
            }
        }

        let twist_sum = self.co.iter().copied().sum::<u8>();
        if twist_sum % 3 != 0 {
            return Err(ValidationError::CornerTwistSum(twist_sum));
        }

        let flip_sum = self.eo.iter().copied().sum::<u8>();
        if flip_sum % 2 != 0 {
            return Err(ValidationError::EdgeFlipSum(flip_sum));
        }

        let corners = permutation_parity(&self.cp);
        let edges = permutation_parity(&self.ep);
        if corners != edges {
            return Err(ValidationError::PermutationParity { corners, edges });
        }

        Ok(())
    }

    pub fn is_valid(&self) -> bool {
        self.validate().is_ok()
    }

    /// Generate a uniformly random solvable state.
    ///
    /// Corner and edge permutations are shuffled independently, then the edge
    /// permutation is adjusted to match the corner parity. Seven corner
    /// orientations and eleven edge orientations are chosen freely; the last
    /// one of each is forced by the orientation-sum invariant.
    pub fn random<R: Rng + ?Sized>(rng: &mut R) -> Self {
        let mut cp = [0, 1, 2, 3, 4, 5, 6, 7];
        cp.shuffle(rng);

        let mut ep = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
        ep.shuffle(rng);
        if permutation_parity(&cp) != permutation_parity(&ep) {
            ep.swap(0, 1);
        }

        let mut co = [0u8; N_CORNERS];
        let mut twist_sum = 0u8;
        for orientation in co.iter_mut().take(N_CORNERS - 1) {
            *orientation = rng.random_range(0..3);
            twist_sum += *orientation;
        }
        co[N_CORNERS - 1] = (3 - twist_sum % 3) % 3;

        let mut eo = [0u8; N_EDGES];
        let mut flip_sum = 0u8;
        for orientation in eo.iter_mut().take(N_EDGES - 1) {
            *orientation = rng.random_range(0..2);
            flip_sum ^= *orientation;
        }
        eo[N_EDGES - 1] = flip_sum;

        Self { cp, co, ep, eo }
    }

    /// Generate a random move sequence, avoiding two consecutive turns of the
    /// same face. This is a *random-move* scramble, not a uniformly random
    /// state; use [`Cube::random`] for the latter.
    pub fn random_scramble<R: Rng + ?Sized>(rng: &mut R, len: usize) -> Vec<Move> {
        let mut moves = Vec::with_capacity(len);
        let mut last_face = None;
        while moves.len() < len {
            let m =
                Move::from_index(rng.random_range(0..Move::COUNT)).expect("move index is in range");
            if Some(m.face()) == last_face {
                continue;
            }
            moves.push(m);
            last_face = Some(m.face());
        }
        moves
    }
}

impl Default for Cube {
    fn default() -> Self {
        Self::SOLVED
    }
}

/// The parity of a permutation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Parity {
    Even,
    Odd,
}

impl Parity {
    pub const fn flipped(self) -> Self {
        match self {
            Parity::Even => Parity::Odd,
            Parity::Odd => Parity::Even,
        }
    }
}

impl fmt::Display for Parity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Parity::Even => "even",
            Parity::Odd => "odd",
        })
    }
}

/// Compute permutation parity by counting inversions.
pub fn permutation_parity(perm: &[u8]) -> Parity {
    let mut inversions = 0usize;
    for i in 0..perm.len() {
        for j in (i + 1)..perm.len() {
            if perm[i] > perm[j] {
                inversions += 1;
            }
        }
    }
    if inversions.is_multiple_of(2) {
        Parity::Even
    } else {
        Parity::Odd
    }
}

/// A violated solvability invariant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValidationError {
    CornerPermutation,
    EdgePermutation,
    CornerOrientation { position: u8, value: u8 },
    EdgeOrientation { position: u8, value: u8 },
    CornerTwistSum(u8),
    EdgeFlipSum(u8),
    PermutationParity { corners: Parity, edges: Parity },
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ValidationError::CornerPermutation => {
                f.write_str("corner cubies are not a permutation of 0..8")
            }
            ValidationError::EdgePermutation => {
                f.write_str("edge cubies are not a permutation of 0..12")
            }
            ValidationError::CornerOrientation { position, value } => write!(
                f,
                "corner at position {position} has orientation {value}; expected 0..2"
            ),
            ValidationError::EdgeOrientation { position, value } => write!(
                f,
                "edge at position {position} has orientation {value}; expected 0..1"
            ),
            ValidationError::CornerTwistSum(sum) => write!(
                f,
                "corner twists sum to {sum}; a valid cube needs a multiple of 3"
            ),
            ValidationError::EdgeFlipSum(sum) => write!(
                f,
                "edge flips sum to {sum}; a valid cube needs an even total"
            ),
            ValidationError::PermutationParity { corners, edges } => write!(
                f,
                "corner permutation is {corners} but edge permutation is {edges}"
            ),
        }
    }
}

impl std::error::Error for ValidationError {}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{SeedableRng, rngs::StdRng};

    #[test]
    fn solved_is_valid() {
        assert_eq!(Cube::SOLVED.validate(), Ok(()));
        assert!(Cube::SOLVED.is_solved());
        assert!(Cube::SOLVED.is_in_g1());
    }

    #[test]
    fn moves_preserve_validity() {
        let mut rng = StdRng::seed_from_u64(1);
        for _ in 0..100 {
            let mut cube = Cube::random(&mut rng);
            for _ in 0..50 {
                let m = Move::from_index(rng.random_range(0..Move::COUNT)).unwrap();
                cube.apply(m);
                assert!(cube.is_valid());
            }
        }
    }

    #[test]
    fn random_states_are_valid_and_varied() {
        let mut rng = StdRng::seed_from_u64(7);
        let mut states = std::collections::HashSet::new();
        for _ in 0..1_000 {
            let cube = Cube::random(&mut rng);
            assert!(cube.is_valid());
            states.insert(cube);
        }
        assert!(states.len() > 990);
    }

    #[test]
    fn invalid_states_are_rejected() {
        let mut cube = Cube::SOLVED;
        cube.cp[0] = 1;
        assert_eq!(cube.validate(), Err(ValidationError::CornerPermutation));

        let mut cube = Cube::SOLVED;
        cube.co[0] = 1;
        assert_eq!(cube.validate(), Err(ValidationError::CornerTwistSum(1)));

        let mut cube = Cube::SOLVED;
        cube.eo[0] = 1;
        assert_eq!(cube.validate(), Err(ValidationError::EdgeFlipSum(1)));

        let mut cube = Cube::SOLVED;
        cube.cp.swap(0, 1);
        assert!(matches!(
            cube.validate(),
            Err(ValidationError::PermutationParity { .. })
        ));
    }

    #[test]
    fn parity_works() {
        assert_eq!(permutation_parity(&[0, 1, 2, 3]), Parity::Even);
        assert_eq!(permutation_parity(&[1, 0, 2, 3]), Parity::Odd);
        assert_eq!(permutation_parity(&[1, 2, 3, 0]), Parity::Odd);
        assert_eq!(permutation_parity(&[3, 2, 1, 0]), Parity::Even);
        assert_eq!(Parity::Even.flipped(), Parity::Odd);
    }
}
