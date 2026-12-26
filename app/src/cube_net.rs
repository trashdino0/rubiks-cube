//! 2D cube net: paint the 54 facelets and convert them to a cube state.

use bevy::prelude::*;
use cube_core::{Cube, Face};

const N_FACELETS: usize = 54;

fn face_index(face: Face) -> usize {
    match face {
        Face::U => 0,
        Face::R => 1,
        Face::F => 2,
        Face::D => 3,
        Face::L => 4,
        Face::B => 5,
    }
}

/// Flat facelet index for a net cell (`face`, `row`, `col`).
pub fn net_index(face: Face, row: usize, col: usize) -> usize {
    face_index(face) * 9 + row * 3 + col
}

/// Corner position -> the three facelet indices of its stickers.
const CORNER_FACELETS: [[usize; 3]; 8] = [
    [8, 9, 20],
    [6, 18, 38],
    [0, 36, 47],
    [2, 45, 11],
    [29, 26, 15],
    [27, 44, 24],
    [33, 53, 42],
    [35, 17, 51],
];

/// Edge position -> the two facelet indices of its stickers.
const EDGE_FACELETS: [[usize; 2]; 12] = [
    [5, 10],
    [7, 19],
    [3, 37],
    [1, 46],
    [32, 16],
    [28, 25],
    [30, 43],
    [34, 52],
    [23, 12],
    [21, 41],
    [50, 39],
    [48, 14],
];

/// The three face colors that identify each corner piece.
const CORNER_COLORS: [[Face; 3]; 8] = [
    [Face::U, Face::R, Face::F],
    [Face::U, Face::F, Face::L],
    [Face::U, Face::L, Face::B],
    [Face::U, Face::B, Face::R],
    [Face::D, Face::F, Face::R],
    [Face::D, Face::L, Face::F],
    [Face::D, Face::B, Face::L],
    [Face::D, Face::R, Face::B],
];

/// The two face colors that identify each edge piece.
const EDGE_COLORS: [[Face; 2]; 12] = [
    [Face::U, Face::R],
    [Face::U, Face::F],
    [Face::U, Face::L],
    [Face::U, Face::B],
    [Face::D, Face::R],
    [Face::D, Face::F],
    [Face::D, Face::L],
    [Face::D, Face::B],
    [Face::F, Face::R],
    [Face::F, Face::L],
    [Face::B, Face::L],
    [Face::B, Face::R],
];

/// Build the 54 facelet colors of a cube state.
pub fn net_from_cube(cube: &Cube) -> Vec<Option<Face>> {
    let mut colors = vec![None; N_FACELETS];
    for face in Face::ALL {
        let index = face_index(face) * 9 + 4;
        colors[index] = Some(face);
    }
    for i in 0..8 {
        let cubie = cube.cp[i] as usize;
        let ori = cube.co[i];
        for (k, &idx) in CORNER_FACELETS[i].iter().enumerate() {
            let offset = ((k as i8 - ori as i8).rem_euclid(3)) as usize;
            colors[idx] = Some(CORNER_COLORS[cubie][offset]);
        }
    }
    for i in 0..12 {
        let cubie = cube.ep[i] as usize;
        let ori = cube.eo[i];
        for (k, &idx) in EDGE_FACELETS[i].iter().enumerate() {
            let offset = ((k as i8 - ori as i8).rem_euclid(2)) as usize;
            colors[idx] = Some(EDGE_COLORS[cubie][offset]);
        }
    }
    colors
}

/// UI state for the 2D cube net: the painted facelet colors and the
/// currently selected paint color.
#[derive(Resource, Debug)]
pub struct CubeNetState {
    pub colors: Vec<Option<Face>>,
    pub selected: Face,
}

impl Default for CubeNetState {
    fn default() -> Self {
        let colors = net_from_cube(&Cube::SOLVED);
        Self {
            colors,
            selected: Face::U,
        }
    }
}

/// Convert a painted net into a cube state.
pub fn cube_from_net(colors: &[Option<Face>]) -> Result<Cube, String> {
    if colors.len() != N_FACELETS {
        return Err(format!(
            "a cube net has {N_FACELETS} facelets, got {}",
            colors.len()
        ));
    }
    for face in Face::ALL {
        let idx = face_index(face) * 9 + 4;
        if colors[idx] != Some(face) {
            return Err(format!(
                "center of face {face} must be {face}, got {:?}",
                colors[idx]
            ));
        }
    }

    let mut cp = [0u8; 8];
    let mut co = [0u8; 8];
    for i in 0..8 {
        let idxs = CORNER_FACELETS[i];
        let mut ori = None;
        for (k, &idx) in idxs.iter().enumerate() {
            if matches!(colors[idx], Some(f) if matches!(f, Face::U | Face::D)) {
                ori = Some(k);
                break;
            }
        }
        let ori = ori.ok_or_else(|| format!("corner {i} has no U/D sticker"))?;
        let col1 = colors[idxs[(ori + 1) % 3]]
            .ok_or_else(|| format!("corner {i} is missing a sticker"))?;
        let col2 = colors[idxs[(ori + 2) % 3]]
            .ok_or_else(|| format!("corner {i} is missing a sticker"))?;
        let mut found = None;
        for (j, expected) in CORNER_COLORS.iter().enumerate() {
            if *expected.get(1).unwrap() == col1 && *expected.get(2).unwrap() == col2 {
                found = Some(j);
                break;
            }
        }
        let j = found.ok_or_else(|| format!("corner {i} colors do not match any corner cubie"))?;
        cp[i] = j as u8;
        co[i] = ori as u8;
    }

    let mut ep = [0u8; 12];
    let mut eo = [0u8; 12];
    for i in 0..12 {
        let idxs = EDGE_FACELETS[i];
        let c0 = colors[idxs[0]];
        let c1 = colors[idxs[1]];
        let mut found = None;
        for (j, expected) in EDGE_COLORS.iter().enumerate() {
            if c0 == Some(expected[0]) && c1 == Some(expected[1]) {
                found = Some((j, 0));
                break;
            }
            if c0 == Some(expected[1]) && c1 == Some(expected[0]) {
                found = Some((j, 1));
                break;
            }
        }
        let (j, ori) =
            found.ok_or_else(|| format!("edge {i} colors do not match any edge cubie"))?;
        ep[i] = j as u8;
        eo[i] = ori;
    }

    Cube::new(cp, co, ep, eo).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cube_core::parse_moves;

    #[test]
    fn solved_net_round_trips() {
        let cube = Cube::SOLVED;
        let net = net_from_cube(&cube);
        let restored = cube_from_net(&net).unwrap();
        assert_eq!(cube, restored);
    }

    #[test]
    fn scrambled_net_round_trips() {
        let scramble = parse_moves("R U R' U' F2").unwrap();
        let cube = Cube::from_moves(&scramble);
        let net = net_from_cube(&cube);
        let restored = cube_from_net(&net).unwrap();
        assert_eq!(cube, restored);
    }

    #[test]
    fn wrong_center_is_rejected() {
        let mut net = net_from_cube(&Cube::SOLVED);
        net[4] = Some(Face::R);
        assert!(cube_from_net(&net).is_err());
    }
}
