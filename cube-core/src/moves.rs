//! Faces, moves, and the 18 precomputed cubie-level move transforms.

use core::fmt;

/// A face of the cube, in the conventional order used by Kociemba-style solvers.
///
/// The order `U, R, F, D, L, B` fixes the move numbering: face index `f`
/// contributes moves `3f` (quarter turn), `3f + 1` (half turn) and `3f + 2`
/// (inverse quarter turn).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Face {
    U = 0,
    R = 1,
    F = 2,
    D = 3,
    L = 4,
    B = 5,
}

impl Face {
    pub const ALL: [Face; 6] = [Face::U, Face::R, Face::F, Face::D, Face::L, Face::B];

    /// The uppercase letter for this face, as used in move notation.
    pub const fn letter(self) -> char {
        match self {
            Face::U => 'U',
            Face::R => 'R',
            Face::F => 'F',
            Face::D => 'D',
            Face::L => 'L',
            Face::B => 'B',
        }
    }
}

impl fmt::Display for Face {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Face::U => "U",
            Face::R => "R",
            Face::F => "F",
            Face::D => "D",
            Face::L => "L",
            Face::B => "B",
        })
    }
}

/// One of the 18 face turns.
///
/// A turn is clockwise when looking directly at the named face. The compact
/// index is `face as usize * 3 + (turns - 1)`, where `turns` is 1, 2 or 3
/// quarter turns (3 is the inverse of 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Move(u8);

impl Move {
    pub const COUNT: usize = 18;

    pub const U: Self = Self(0);
    pub const U2: Self = Self(1);
    pub const U3: Self = Self(2);
    pub const R: Self = Self(3);
    pub const R2: Self = Self(4);
    pub const R3: Self = Self(5);
    pub const F: Self = Self(6);
    pub const F2: Self = Self(7);
    pub const F3: Self = Self(8);
    pub const D: Self = Self(9);
    pub const D2: Self = Self(10);
    pub const D3: Self = Self(11);
    pub const L: Self = Self(12);
    pub const L2: Self = Self(13);
    pub const L3: Self = Self(14);
    pub const B: Self = Self(15);
    pub const B2: Self = Self(16);
    pub const B3: Self = Self(17);

    pub const ALL: [Move; 18] = [
        Move::U,
        Move::U2,
        Move::U3,
        Move::R,
        Move::R2,
        Move::R3,
        Move::F,
        Move::F2,
        Move::F3,
        Move::D,
        Move::D2,
        Move::D3,
        Move::L,
        Move::L2,
        Move::L3,
        Move::B,
        Move::B2,
        Move::B3,
    ];

    /// The ten moves that preserve the two-phase subgroup `G1 = <U, D, R2, L2, F2, B2>`.
    pub const G1_MOVES: [Move; 10] = [
        Move::U,
        Move::U2,
        Move::U3,
        Move::D,
        Move::D2,
        Move::D3,
        Move::R2,
        Move::L2,
        Move::F2,
        Move::B2,
    ];

    /// Build a move from a face and a number of clockwise quarter turns (1..=3).
    pub const fn new(face: Face, turns: u8) -> Self {
        assert!(
            turns >= 1 && turns <= 3,
            "a move has 1, 2 or 3 quarter turns"
        );
        Self(face as u8 * 3 + (turns - 1))
    }

    pub const fn from_index(index: usize) -> Option<Self> {
        if index < Self::COUNT {
            Some(Self(index as u8))
        } else {
            None
        }
    }

    pub const fn index(self) -> usize {
        self.0 as usize
    }

    pub const fn face(self) -> Face {
        Face::ALL[(self.0 / 3) as usize]
    }

    /// Number of clockwise quarter turns: 1, 2 or 3.
    pub const fn turns(self) -> u8 {
        self.0 % 3 + 1
    }

    pub const fn inverse(self) -> Self {
        Self(self.0 / 3 * 3 + (2 - self.0 % 3))
    }

    /// True for U and D quarter turns and for all half turns.
    pub const fn preserves_g1(self) -> bool {
        matches!(self.face(), Face::U | Face::D) || self.turns() == 2
    }

    pub const fn transform(self) -> &'static MoveTransform {
        &MOVE_TRANSFORMS[self.index()]
    }
}

impl fmt::Display for Move {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.face() {
            Face::U => "U",
            Face::R => "R",
            Face::F => "F",
            Face::D => "D",
            Face::L => "L",
            Face::B => "B",
        })?;
        match self.turns() {
            1 => Ok(()),
            2 => f.write_str("2"),
            _ => f.write_str("'"),
        }
    }
}

/// A cubie-level description of one face turn.
///
/// For a corner at position `p`, `corner_dest[p]` is the position it moves to,
/// and `corner_twist[p]` is added to its orientation (modulo 3). Edges work the
/// same way, with orientations modulo 2. This is a destination-indexed action:
///
/// ```text
/// new[dest[p]] = old[p] (+ delta[p] mod 3 or xor delta[p])
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MoveTransform {
    pub corner_dest: [u8; 8],
    pub corner_twist: [u8; 8],
    pub edge_dest: [u8; 12],
    pub edge_flip: [u8; 12],
}

impl MoveTransform {
    pub const IDENTITY: Self = Self {
        corner_dest: [0, 1, 2, 3, 4, 5, 6, 7],
        corner_twist: [0; 8],
        edge_dest: [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
        edge_flip: [0; 12],
    };

    /// Compose two transforms: apply `self` first, then `next`.
    pub const fn then(self, next: Self) -> Self {
        let mut out = Self::IDENTITY;
        let mut p = 0;
        while p < 8 {
            let mid = self.corner_dest[p] as usize;
            out.corner_dest[p] = next.corner_dest[mid];
            out.corner_twist[p] = (self.corner_twist[p] + next.corner_twist[mid]) % 3;
            p += 1;
        }
        let mut p = 0;
        while p < 12 {
            let mid = self.edge_dest[p] as usize;
            out.edge_dest[p] = next.edge_dest[mid];
            out.edge_flip[p] = self.edge_flip[p] ^ next.edge_flip[mid];
            p += 1;
        }
        out
    }
}

/// The 18 move transforms, indexed by [`Move::index`].
pub static MOVE_TRANSFORMS: [MoveTransform; 18] = build_transforms();

const fn build_transforms() -> [MoveTransform; 18] {
    let mut out = [MoveTransform::IDENTITY; 18];
    let mut f = 0;
    while f < 6 {
        let quarter = quarter_turn(Face::ALL[f]);
        let half = quarter.then(quarter);
        out[f * 3] = quarter;
        out[f * 3 + 1] = half;
        out[f * 3 + 2] = half.then(quarter);
        f += 1;
    }
    out
}

// Corner positions, in cubie order URF, UFL, ULB, UBR, DFR, DLF, DBL, DRB.
const CORNER_POS: [[i8; 3]; 8] = [
    [1, 1, 1],
    [-1, 1, 1],
    [-1, 1, -1],
    [1, 1, -1],
    [1, -1, 1],
    [-1, -1, 1],
    [-1, -1, -1],
    [1, -1, -1],
];

// Ordered sticker normals for each corner position: U/D face, then the other two.
const CORNER_NORMALS: [[[i8; 3]; 3]; 8] = [
    [[0, 1, 0], [1, 0, 0], [0, 0, 1]],    // URF: U, R, F
    [[0, 1, 0], [0, 0, 1], [-1, 0, 0]],   // UFL: U, F, L
    [[0, 1, 0], [-1, 0, 0], [0, 0, -1]],  // ULB: U, L, B
    [[0, 1, 0], [0, 0, -1], [1, 0, 0]],   // UBR: U, B, R
    [[0, -1, 0], [0, 0, 1], [1, 0, 0]],   // DFR: D, F, R
    [[0, -1, 0], [-1, 0, 0], [0, 0, 1]],  // DLF: D, L, F
    [[0, -1, 0], [0, 0, -1], [-1, 0, 0]], // DBL: D, B, L
    [[0, -1, 0], [1, 0, 0], [0, 0, -1]],  // DRB: D, R, B
];

// Edge positions, in cubie order UR, UF, UL, UB, DR, DF, DL, DB, FR, FL, BL, BR.
const EDGE_POS: [[i8; 3]; 12] = [
    [1, 1, 0],
    [0, 1, 1],
    [-1, 1, 0],
    [0, 1, -1],
    [1, -1, 0],
    [0, -1, 1],
    [-1, -1, 0],
    [0, -1, -1],
    [1, 0, 1],
    [-1, 0, 1],
    [-1, 0, -1],
    [1, 0, -1],
];

// Ordered sticker normals for each edge position: reference face first (U/D,
// or F/B for the four middle-layer edges), then the other face.
const EDGE_NORMALS: [[[i8; 3]; 2]; 12] = [
    [[0, 1, 0], [1, 0, 0]],   // UR: U, R
    [[0, 1, 0], [0, 0, 1]],   // UF: U, F
    [[0, 1, 0], [-1, 0, 0]],  // UL: U, L
    [[0, 1, 0], [0, 0, -1]],  // UB: U, B
    [[0, -1, 0], [1, 0, 0]],  // DR: D, R
    [[0, -1, 0], [0, 0, 1]],  // DF: D, F
    [[0, -1, 0], [-1, 0, 0]], // DL: D, L
    [[0, -1, 0], [0, 0, -1]], // DB: D, B
    [[0, 0, 1], [1, 0, 0]],   // FR: F, R
    [[0, 0, 1], [-1, 0, 0]],  // FL: F, L
    [[0, 0, -1], [-1, 0, 0]], // BL: B, L
    [[0, 0, -1], [1, 0, 0]],  // BR: B, R
];

/// A clockwise quarter turn about the outward normal of `face`.
///
/// The integer rotation is exact, which keeps the table construction in const
/// context and removes any floating-point ambiguity.
const fn rotate(face: Face, v: [i8; 3]) -> [i8; 3] {
    let [x, y, z] = v;
    match face {
        Face::U => [-z, y, x],
        Face::D => [z, y, -x],
        Face::R => [x, z, -y],
        Face::F => [y, -x, z],
        Face::L => [x, -z, y],
        Face::B => [-y, x, z],
    }
}

const fn eq3(a: [i8; 3], b: [i8; 3]) -> bool {
    a[0] == b[0] && a[1] == b[1] && a[2] == b[2]
}

/// Whether a cubie position lies in the layer turned by `face`.
const fn in_layer(face: Face, position: [i8; 3]) -> bool {
    match face {
        Face::U => position[1] == 1,
        Face::R => position[0] == 1,
        Face::F => position[2] == 1,
        Face::D => position[1] == -1,
        Face::L => position[0] == -1,
        Face::B => position[2] == -1,
    }
}

const fn quarter_turn(face: Face) -> MoveTransform {
    let mut t = MoveTransform::IDENTITY;

    let mut p = 0;
    while p < 8 {
        if !in_layer(face, CORNER_POS[p]) {
            t.corner_dest[p] = p as u8;
            p += 1;
            continue;
        }

        let moved = rotate(face, CORNER_POS[p]);

        let mut d = 0;
        while d < 8 && !eq3(CORNER_POS[d], moved) {
            d += 1;
        }
        t.corner_dest[p] = d as u8;

        let reference = rotate(face, CORNER_NORMALS[p][0]);
        let mut twist = 0;
        while twist < 3 && !eq3(CORNER_NORMALS[d][twist], reference) {
            twist += 1;
        }
        t.corner_twist[p] = twist as u8;

        p += 1;
    }

    let mut p = 0;
    while p < 12 {
        if !in_layer(face, EDGE_POS[p]) {
            t.edge_dest[p] = p as u8;
            p += 1;
            continue;
        }

        let moved = rotate(face, EDGE_POS[p]);

        let mut d = 0;
        while d < 12 && !eq3(EDGE_POS[d], moved) {
            d += 1;
        }
        t.edge_dest[p] = d as u8;

        let reference = rotate(face, EDGE_NORMALS[p][0]);
        let mut flip = 0;
        while flip < 2 && !eq3(EDGE_NORMALS[d][flip], reference) {
            flip += 1;
        }
        t.edge_flip[p] = flip as u8;

        p += 1;
    }

    t
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply_transform(t: MoveTransform, cp: &mut [u8; 8], ep: &mut [u8; 12]) {
        let old_cp = *cp;
        let old_ep = *ep;
        for p in 0..8 {
            cp[t.corner_dest[p] as usize] = old_cp[p];
        }
        for p in 0..12 {
            ep[t.edge_dest[p] as usize] = old_ep[p];
        }
    }

    #[test]
    fn quarter_turn_four_times_is_identity() {
        for face in Face::ALL {
            let q = quarter_turn(face);
            let mut t = MoveTransform::IDENTITY;
            for _ in 0..4 {
                t = t.then(q);
            }
            assert_eq!(t, MoveTransform::IDENTITY, "face {face}");
        }
    }

    #[test]
    fn r_turn_matches_known_cubie_cycle() {
        let r = Move::R.transform();

        // Corners: URF -> UBR -> DRB -> DFR -> URF.
        assert_eq!(r.corner_dest[0], 3); // URF -> UBR
        assert_eq!(r.corner_dest[3], 7); // UBR -> DRB
        assert_eq!(r.corner_dest[7], 4); // DRB -> DFR
        assert_eq!(r.corner_dest[4], 0); // DFR -> URF
        assert_eq!(r.corner_twist[0], 1);
        assert_eq!(r.corner_twist[4], 2);

        // Edges: UR -> BR, BR -> DR, DR -> FR, FR -> UR.
        assert_eq!(r.edge_dest[0], 11);
        assert_eq!(r.edge_dest[11], 4);
        assert_eq!(r.edge_dest[4], 8);
        assert_eq!(r.edge_dest[8], 0);
        assert_eq!(r.edge_flip, [0; 12]);
    }

    #[test]
    fn move_indices_and_inverses_are_consistent() {
        for (i, m) in Move::ALL.into_iter().enumerate() {
            assert_eq!(m.index(), i);
            assert_eq!(Move::from_index(i), Some(m));
            assert_eq!(m.inverse().inverse(), m);
            assert_eq!(m.turns(), (i % 3 + 1) as u8);
        }
        assert_eq!(Move::from_index(18), None);
    }

    #[test]
    fn transforms_match_move_indices() {
        for m in Move::ALL {
            assert_eq!(&MOVE_TRANSFORMS[m.index()], m.transform());
        }
    }

    #[test]
    fn quarter_turns_cycle_the_expected_layer() {
        // (face, corner cycle, edge cycle), all in clockwise order.
        let cases: [(Face, [u8; 4], [u8; 4]); 6] = [
            (Face::U, [0, 1, 2, 3], [0, 1, 2, 3]),
            (Face::R, [0, 3, 7, 4], [0, 11, 4, 8]),
            (Face::F, [0, 4, 5, 1], [1, 8, 5, 9]),
            (Face::D, [4, 7, 6, 5], [4, 7, 6, 5]),
            (Face::L, [1, 5, 6, 2], [2, 9, 6, 10]),
            (Face::B, [3, 2, 6, 7], [3, 10, 7, 11]),
        ];

        for (face, corners, edges) in cases {
            let t = Move::new(face, 1).transform();
            for i in 0..4 {
                assert_eq!(
                    t.corner_dest[corners[i] as usize],
                    corners[(i + 1) % 4],
                    "{face}: corner cycle"
                );
                assert_eq!(
                    t.edge_dest[edges[i] as usize],
                    edges[(i + 1) % 4],
                    "{face}: edge cycle"
                );
            }

            // Everything outside the four-corner, four-edge layer stays put
            // and unrotated.
            for p in 0..8 {
                if !corners.contains(&(p as u8)) {
                    assert_eq!(t.corner_dest[p], p as u8, "{face}: corner {p} moved");
                    assert_eq!(t.corner_twist[p], 0, "{face}: corner {p} twisted");
                }
            }
            for p in 0..12 {
                if !edges.contains(&(p as u8)) {
                    assert_eq!(t.edge_dest[p], p as u8, "{face}: edge {p} moved");
                    assert_eq!(t.edge_flip[p], 0, "{face}: edge {p} flipped");
                }
            }
        }
    }

    #[test]
    fn f_turn_twists_corners_and_flips_edges() {
        let f = Move::F.transform();

        // URF -> DFR (+2), DFR -> DLF (+1), DLF -> UFL (+2), UFL -> URF (+1).
        assert_eq!(f.corner_twist[0], 2);
        assert_eq!(f.corner_twist[4], 1);
        assert_eq!(f.corner_twist[5], 2);
        assert_eq!(f.corner_twist[1], 1);

        // All four F-layer edges flip; no others do.
        let mut expected_flips = [0u8; 12];
        for edge in [1usize, 8, 5, 9] {
            expected_flips[edge] = 1;
        }
        assert_eq!(f.edge_flip, expected_flips);
    }

    #[test]
    fn apply_and_compose_agree() {
        let q = quarter_turn(Face::R);
        let h = q.then(q);

        let mut cp1 = [0, 1, 2, 3, 4, 5, 6, 7];
        let mut ep1 = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
        apply_transform(q, &mut cp1, &mut ep1);
        apply_transform(q, &mut cp1, &mut ep1);

        let mut cp2 = [0, 1, 2, 3, 4, 5, 6, 7];
        let mut ep2 = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
        apply_transform(h, &mut cp2, &mut ep2);

        assert_eq!(cp1, cp2);
        assert_eq!(ep1, ep2);
    }
}
