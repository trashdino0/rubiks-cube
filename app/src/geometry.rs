//! Pure geometry for the visual cube: face normals, layer membership, grid
//! rotations, sticker placement, and converting visual cubies back into the
//! logical [`Cube`] state for debug checks.

use std::f32::consts::FRAC_PI_2;
use std::sync::OnceLock;

use bevy::prelude::*;
use cube_core::{Cube, Face, Move};

/// Edge length of a cubie body, in world units.
pub const CUBIE_SIZE: f32 = 0.96;
/// Distance between the centers of adjacent cubies, in world units.
pub const CUBIE_SPACING: f32 = 1.0;
/// Edge length of a sticker slab.
pub const STICKER_SIZE: f32 = 0.82;
/// Thickness of a sticker slab.
pub const STICKER_THICKNESS: f32 = 0.035;

/// Corner grid positions in `cube-core` order:
/// `URF, UFL, ULB, UBR, DFR, DLF, DBL, DRB`.
pub const CORNER_POSITIONS: [IVec3; 8] = [
    IVec3::new(1, 1, 1),
    IVec3::new(-1, 1, 1),
    IVec3::new(-1, 1, -1),
    IVec3::new(1, 1, -1),
    IVec3::new(1, -1, 1),
    IVec3::new(-1, -1, 1),
    IVec3::new(-1, -1, -1),
    IVec3::new(1, -1, -1),
];

/// Edge grid positions in `cube-core` order:
/// `UR, UF, UL, UB, DR, DF, DL, DB, FR, FL, BL, BR`.
pub const EDGE_POSITIONS: [IVec3; 12] = [
    IVec3::new(1, 1, 0),
    IVec3::new(0, 1, 1),
    IVec3::new(-1, 1, 0),
    IVec3::new(0, 1, -1),
    IVec3::new(1, -1, 0),
    IVec3::new(0, -1, 1),
    IVec3::new(-1, -1, 0),
    IVec3::new(0, -1, -1),
    IVec3::new(1, 0, 1),
    IVec3::new(-1, 0, 1),
    IVec3::new(-1, 0, -1),
    IVec3::new(1, 0, -1),
];

/// Outward face normals for each corner position in the order used by the
/// cubie orientation convention: the U/D face first, then the other two faces
/// around the corner. The index of a corner's U/D sticker in this list is its
/// twist (`co`).
pub const CORNER_SLOT_NORMALS: [[IVec3; 3]; 8] = [
    // URF: U, R, F
    [
        IVec3::new(0, 1, 0),
        IVec3::new(1, 0, 0),
        IVec3::new(0, 0, 1),
    ],
    // UFL: U, F, L
    [
        IVec3::new(0, 1, 0),
        IVec3::new(0, 0, 1),
        IVec3::new(-1, 0, 0),
    ],
    // ULB: U, L, B
    [
        IVec3::new(0, 1, 0),
        IVec3::new(-1, 0, 0),
        IVec3::new(0, 0, -1),
    ],
    // UBR: U, B, R
    [
        IVec3::new(0, 1, 0),
        IVec3::new(0, 0, -1),
        IVec3::new(1, 0, 0),
    ],
    // DFR: D, F, R
    [
        IVec3::new(0, -1, 0),
        IVec3::new(0, 0, 1),
        IVec3::new(1, 0, 0),
    ],
    // DLF: D, L, F
    [
        IVec3::new(0, -1, 0),
        IVec3::new(-1, 0, 0),
        IVec3::new(0, 0, 1),
    ],
    // DBL: D, B, L
    [
        IVec3::new(0, -1, 0),
        IVec3::new(0, 0, -1),
        IVec3::new(-1, 0, 0),
    ],
    // DRB: D, R, B
    [
        IVec3::new(0, -1, 0),
        IVec3::new(1, 0, 0),
        IVec3::new(0, 0, -1),
    ],
];

/// A visible cubie and its current animated/settled placement.
#[derive(Component, Clone, Debug)]
pub struct Cubie {
    /// Grid position in the solved cube; identifies the physical cubie.
    pub home: IVec3,
    /// Current grid position at the last settled move.
    pub grid: IVec3,
    /// Settled world transform at the last completed move. While a turn is
    /// animating, the entity's `Transform` is interpolated from this.
    pub settled: Transform,
}

impl Cubie {
    pub fn new(home: IVec3) -> Self {
        Self {
            home,
            grid: home,
            settled: Transform::from_translation(grid_to_translation(home)),
        }
    }
}

/// Outward unit normal of a face, as a unit-axis integer vector.
pub const fn face_normal_int(face: Face) -> IVec3 {
    match face {
        Face::U => IVec3::new(0, 1, 0),
        Face::R => IVec3::new(1, 0, 0),
        Face::F => IVec3::new(0, 0, 1),
        Face::D => IVec3::new(0, -1, 0),
        Face::L => IVec3::new(-1, 0, 0),
        Face::B => IVec3::new(0, 0, -1),
    }
}

/// Outward unit normal of a face in world space.
pub fn face_normal(face: Face) -> Vec3 {
    let normal = face_normal_int(face);
    Vec3::new(normal.x as f32, normal.y as f32, normal.z as f32)
}

/// Whether the cubie at `grid` belongs to the layer turned by `face`.
pub fn in_layer(grid: IVec3, face: Face) -> bool {
    let normal = face_normal_int(face);
    grid.dot(normal) == 1
}

/// Axis and signed sweep angle of a complete turn, using the right-hand rule:
/// a clockwise face turn is a negative rotation about the outward normal.
pub fn turn_axis_angle(mv: Move) -> (Vec3, f32) {
    (face_normal(mv.face()), -(mv.turns() as f32) * FRAC_PI_2)
}

/// Complete rotation of a move with `turns` clockwise quarter turns.
pub fn rotation_for_turn(face: Face, turns: u8) -> Quat {
    Quat::from_axis_angle(face_normal(face), -(turns as f32) * FRAC_PI_2)
}

fn rotate_grid_once(grid: IVec3, face: Face) -> IVec3 {
    match face {
        Face::U => IVec3::new(-grid.z, grid.y, grid.x),
        Face::D => IVec3::new(grid.z, grid.y, -grid.x),
        Face::R => IVec3::new(grid.x, grid.z, -grid.y),
        Face::L => IVec3::new(grid.x, -grid.z, grid.y),
        Face::F => IVec3::new(grid.y, -grid.x, grid.z),
        Face::B => IVec3::new(-grid.y, grid.x, grid.z),
    }
}

/// Rotate a cubie grid coordinate by `turns` clockwise quarter turns of
/// `face`, exactly using integers.
pub fn rotate_grid(mut grid: IVec3, face: Face, turns: u8) -> IVec3 {
    for _ in 0..turns {
        grid = rotate_grid_once(grid, face);
    }
    grid
}

/// World translation of a cubie at `grid` when settled.
pub fn grid_to_translation(grid: IVec3) -> Vec3 {
    grid.as_vec3() * CUBIE_SPACING
}

/// Rotation that maps the sticker slab's local +Z axis onto `face`.
pub fn sticker_rotation(face: Face) -> Quat {
    match face {
        Face::U => Quat::from_rotation_x(-FRAC_PI_2),
        Face::R => Quat::from_rotation_y(FRAC_PI_2),
        Face::F => Quat::IDENTITY,
        Face::D => Quat::from_rotation_x(FRAC_PI_2),
        Face::L => Quat::from_rotation_y(-FRAC_PI_2),
        Face::B => Quat::from_rotation_y(std::f32::consts::PI),
    }
}

/// Sticker color scheme for the 3D cube.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Palette {
    /// Conventional cube colors: white U, red R, green F, yellow D, orange L,
    /// blue B.
    #[default]
    Standard,
    /// Okabe-Ito colorblind-friendly colors: white U, vermillion R, bluish
    /// green F, yellow D, reddish purple L, blue B. Opposite faces (which
    /// never touch) may share a hue family, while every adjacent pair stays
    /// distinct under the common forms of color vision deficiency.
    Colorblind,
}

impl Palette {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Standard => "Standard colors",
            Self::Colorblind => "Colorblind-friendly",
        }
    }
}

/// Sticker color for a face under the chosen palette.
pub fn face_color(face: Face, palette: Palette) -> Color {
    match palette {
        Palette::Standard => match face {
            Face::U => Color::srgb(0.95, 0.95, 0.92),
            Face::R => Color::srgb(0.82, 0.07, 0.08),
            Face::F => Color::srgb(0.02, 0.58, 0.22),
            Face::D => Color::srgb(1.0, 0.78, 0.04),
            Face::L => Color::srgb(1.0, 0.36, 0.02),
            Face::B => Color::srgb(0.04, 0.26, 0.82),
        },
        Palette::Colorblind => match face {
            Face::U => Color::srgb(0.94, 0.94, 0.94),
            Face::R => Color::srgb(0.835, 0.369, 0.0),
            Face::F => Color::srgb(0.0, 0.620, 0.451),
            Face::D => Color::srgb(0.941, 0.894, 0.259),
            Face::L => Color::srgb(0.800, 0.475, 0.655),
            Face::B => Color::srgb(0.0, 0.447, 0.698),
        },
    }
}

/// Apply a settled move to a slice of visual cubies.
pub fn apply_visual_move(cubies: &mut [Cubie], mv: Move) {
    let face = mv.face();
    let turns = mv.turns();
    let rotation = rotation_for_turn(face, turns);
    for cubie in cubies.iter_mut() {
        if in_layer(cubie.grid, face) {
            cubie.grid = rotate_grid(cubie.grid, face, turns);
            cubie.settled.translation = rotation * cubie.settled.translation;
            cubie.settled.rotation = rotation * cubie.settled.rotation;
        }
    }
}

/// The 24 proper rotations of the cube, each with the images of the X, Y and Z
/// axes for integer matching.
fn cube_rotations() -> &'static [(Quat, [IVec3; 3])] {
    static ROTATIONS: OnceLock<Vec<(Quat, [IVec3; 3])>> = OnceLock::new();
    ROTATIONS.get_or_init(|| {
        let mut rotations = vec![(Quat::IDENTITY, [IVec3::X, IVec3::Y, IVec3::Z])];
        let mut index = 0;
        while index < rotations.len() {
            let (quat, axes) = rotations[index];
            index += 1;
            for face in Face::ALL {
                let turn = rotation_for_turn(face, 1);
                let candidate = turn * quat;
                let signature = [
                    snap_axis(turn * axes[0].as_vec3()),
                    snap_axis(turn * axes[1].as_vec3()),
                    snap_axis(turn * axes[2].as_vec3()),
                ];
                if rotations.iter().all(|(_, existing)| *existing != signature) {
                    rotations.push((candidate, signature));
                }
            }
        }
        assert_eq!(
            rotations.len(),
            24,
            "the cube rotation group has 24 elements"
        );
        rotations
    })
}

/// Find the unique cube rotation mapping `home` and `home_normal` onto `grid`
/// and `target_normal`. A piece's position vector and one sticker normal are
/// perpendicular, so they pin down the rotation completely.
fn find_rotation(home: IVec3, grid: IVec3, home_normal: IVec3, target_normal: IVec3) -> Quat {
    cube_rotations()
        .iter()
        .find(|(_, axes)| {
            let map = |vector: IVec3| axes[0] * vector.x + axes[1] * vector.y + axes[2] * vector.z;
            map(home) == grid && map(home_normal) == target_normal
        })
        .map(|(rotation, _)| *rotation)
        .unwrap_or_else(|| {
            panic!(
                "no cube rotation maps home {home} ({home_normal}) to grid {grid} ({target_normal})"
            )
        })
}

fn settled_cubie(home: IVec3, grid: IVec3, rotation: Quat) -> Cubie {
    Cubie {
        home,
        grid,
        settled: Transform::from_translation(grid_to_translation(grid)).with_rotation(rotation),
    }
}

/// The other face normal of an edge slot, perpendicular to `reference`.
fn other_edge_normal(grid: IVec3, reference: IVec3) -> IVec3 {
    let candidates = [
        (grid.x != 0).then(|| IVec3::new(grid.x.signum(), 0, 0)),
        (grid.y != 0).then(|| IVec3::new(0, grid.y.signum(), 0)),
        (grid.z != 0).then(|| IVec3::new(0, 0, grid.z.signum())),
    ];
    candidates
        .into_iter()
        .flatten()
        .find(|&normal| normal != reference)
        .expect("an edge slot has two face normals")
}

/// Rebuild visual cubies matching a valid logical cube state.
///
/// This is the inverse of [`derive_logical_cube`] for settled states, used
/// when restoring a saved session from its logical state.
pub fn cubies_from_cube(cube: &Cube) -> Vec<Cubie> {
    let mut cubies = Vec::with_capacity(26);
    for position in 0..8 {
        let home = cube.cp[position] as usize;
        let home_grid = CORNER_POSITIONS[home];
        let grid = CORNER_POSITIONS[position];
        let twist = cube.co[position] as usize;
        let home_normal = IVec3::new(0, home_grid.y, 0);
        let target_normal = CORNER_SLOT_NORMALS[position][twist];
        let rotation = find_rotation(home_grid, grid, home_normal, target_normal);
        cubies.push(settled_cubie(home_grid, grid, rotation));
    }
    for position in 0..12 {
        let home = cube.ep[position] as usize;
        let home_grid = EDGE_POSITIONS[home];
        let grid = EDGE_POSITIONS[position];
        let home_normal = edge_reference_normal(home_grid);
        let slot_normal = edge_reference_normal(grid);
        let target_normal = if cube.eo[position] == 0 {
            slot_normal
        } else {
            other_edge_normal(grid, slot_normal)
        };
        let rotation = find_rotation(home_grid, grid, home_normal, target_normal);
        cubies.push(settled_cubie(home_grid, grid, rotation));
    }
    for face in Face::ALL {
        let home = face_normal_int(face);
        cubies.push(settled_cubie(home, home, Quat::IDENTITY));
    }
    cubies
}

/// Reconstruct the logical cube state from the settled visual cubies.
///
/// This is deliberately independent of the incremental `Cube::apply` updates
/// so it can be used as a debug check that the visuals and logical state agree.
pub fn derive_logical_cube<'a>(cubies: impl IntoIterator<Item = &'a Cubie>) -> Cube {
    let mut cp = [u8::MAX; 8];
    let mut co = [0u8; 8];
    let mut ep = [u8::MAX; 12];
    let mut eo = [0u8; 12];
    let mut count = 0usize;

    for cubie in cubies {
        count += 1;

        let corner_pos = position_index(&CORNER_POSITIONS, cubie.grid);
        let corner_home = position_index(&CORNER_POSITIONS, cubie.home);
        if let (Some(pos), Some(label)) = (corner_pos, corner_home) {
            cp[pos] = label as u8;

            // The corner's U/D sticker is the reference sticker for twist.
            let home_reference = IVec3::new(0, cubie.home.y, 0);
            let world_normal = snap_axis(cubie.settled.rotation * home_reference.as_vec3());
            co[pos] = CORNER_SLOT_NORMALS[pos]
                .iter()
                .position(|&normal| normal == world_normal)
                .expect("corner U/D sticker must align with a face at its position")
                as u8;
            continue;
        }

        let edge_pos = position_index(&EDGE_POSITIONS, cubie.grid);
        let edge_home = position_index(&EDGE_POSITIONS, cubie.home);
        if let (Some(pos), Some(label)) = (edge_pos, edge_home) {
            ep[pos] = label as u8;

            // U/D edges use the U/D sticker as reference; middle edges use
            // the F/B sticker. Orientation is 0 when it matches its slot.
            let world_normal =
                snap_axis(cubie.settled.rotation * edge_reference_normal(cubie.home).as_vec3());
            eo[pos] = u8::from(world_normal != edge_reference_normal(cubie.grid));
            continue;
        }

        // Face-center cubies stay on their own face; rotating a face spins
        // them in place, so they do not affect permutation/orientation arrays.
        let is_center = cubie.home.x.abs() + cubie.home.y.abs() + cubie.home.z.abs() == 1;
        assert!(
            is_center,
            "visual cubie must be a corner, edge or face center, got home {}",
            cubie.home
        );
        assert_eq!(
            cubie.grid, cubie.home,
            "a face-center cubie left its home position"
        );
    }

    assert_eq!(count, 26, "the visual cube should contain 26 cubies");
    assert!(
        cp.iter().all(|&value| value != u8::MAX),
        "missing corner position in visual cube"
    );
    assert!(
        ep.iter().all(|&value| value != u8::MAX),
        "missing edge position in visual cube"
    );

    Cube { cp, co, ep, eo }
}

fn position_index(positions: &[IVec3], target: IVec3) -> Option<usize> {
    positions.iter().position(|&position| position == target)
}

fn edge_reference_normal(grid: IVec3) -> IVec3 {
    if grid.y != 0 {
        IVec3::new(0, grid.y, 0)
    } else {
        IVec3::new(0, 0, grid.z)
    }
}

fn snap_axis(vector: Vec3) -> IVec3 {
    let snapped = IVec3::new(
        vector.x.round() as i32,
        vector.y.round() as i32,
        vector.z.round() as i32,
    );
    let magnitude = snapped.x.abs() + snapped.y.abs() + snapped.z.abs();
    assert_eq!(
        magnitude, 1,
        "expected a signed unit axis, got {snapped} (from {vector})"
    );
    snapped
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{RngExt, SeedableRng, rngs::StdRng};

    fn solved_cubies() -> Vec<Cubie> {
        let mut cubies = Vec::with_capacity(26);
        for x in -1..=1 {
            for y in -1..=1 {
                for z in -1..=1 {
                    let grid = IVec3::new(x, y, z);
                    if grid != IVec3::ZERO {
                        cubies.push(Cubie::new(grid));
                    }
                }
            }
        }
        cubies
    }

    #[test]
    fn solved_visual_cube_matches_logical_solved_state() {
        let cubies = solved_cubies();
        assert_eq!(cubies.len(), 26);
        assert_eq!(derive_logical_cube(&cubies), Cube::SOLVED);
    }

    #[test]
    fn each_move_matches_core_state() {
        for mv in Move::ALL {
            let mut cubies = solved_cubies();
            apply_visual_move(&mut cubies, mv);
            let derived = derive_logical_cube(&cubies);
            let expected = Cube::from_moves(&[mv]);
            assert_eq!(
                derived, expected,
                "visual move {mv} diverged from cube-core"
            );
        }
    }

    #[test]
    fn quaternion_turns_agree_with_integer_grid_rotation() {
        for mv in Move::ALL {
            let (axis, angle) = turn_axis_angle(mv);
            let rotation = Quat::from_axis_angle(axis, angle);
            for x in -1..=1 {
                for y in -1..=1 {
                    for z in -1..=1 {
                        let grid = IVec3::new(x, y, z);
                        let expected = rotate_grid(grid, mv.face(), mv.turns());
                        let rotated = rotation * grid.as_vec3();
                        assert_eq!(snap_axis_with_zero(rotated), expected, "move {mv}");
                    }
                }
            }
        }
    }

    fn snap_axis_with_zero(vector: Vec3) -> IVec3 {
        IVec3::new(
            vector.x.round() as i32,
            vector.y.round() as i32,
            vector.z.round() as i32,
        )
    }

    #[test]
    fn long_random_sequence_matches_core_state() {
        let mut rng = StdRng::seed_from_u64(0x5EED);
        let mut cubies = solved_cubies();
        let mut cube = Cube::SOLVED;
        for step in 0..500 {
            let mv = Move::ALL[rng.random_range(0..Move::ALL.len())];
            apply_visual_move(&mut cubies, mv);
            cube.apply(mv);
            assert_eq!(
                derive_logical_cube(&cubies),
                cube,
                "diverged after move {step} ({mv})"
            );
        }
    }

    #[test]
    fn palettes_color_every_face_distinctly() {
        for palette in [Palette::Standard, Palette::Colorblind] {
            for (index, &face) in Face::ALL.iter().enumerate() {
                for &other in &Face::ALL[index + 1..] {
                    assert_ne!(
                        face_color(face, palette),
                        face_color(other, palette),
                        "{palette:?} palette reuses a color for {face} and {other}"
                    );
                }
            }
        }
        assert_ne!(Palette::Standard.label(), Palette::Colorblind.label());
    }

    #[test]
    fn cubies_from_cube_round_trips_logical_states() {
        let mut rng = StdRng::seed_from_u64(0xC0B1E);
        for _ in 0..25 {
            let moves: Vec<Move> = (0..30)
                .map(|_| Move::ALL[rng.random_range(0..Move::ALL.len())])
                .collect();
            let cube = Cube::from_moves(&moves);
            let mut cubies = cubies_from_cube(&cube);
            assert_eq!(derive_logical_cube(&cubies), cube);

            // Rebuilt cubies respond to further turns exactly like the cube.
            let next = Move::ALL[rng.random_range(0..Move::ALL.len())];
            apply_visual_move(&mut cubies, next);
            let mut expected = cube;
            expected.apply(next);
            assert_eq!(derive_logical_cube(&cubies), expected);
        }
    }

    #[test]
    fn each_face_layer_contains_nine_cubies() {
        let cubies = solved_cubies();
        for face in Face::ALL {
            let count = cubies
                .iter()
                .filter(|cubie| in_layer(cubie.grid, face))
                .count();
            assert_eq!(count, 9, "face {face} layer should have 9 cubies");
        }
    }

    #[test]
    fn sticker_rotations_point_along_face_normals() {
        for face in Face::ALL {
            let mapped = sticker_rotation(face) * Vec3::Z;
            let expected = face_normal(face);
            assert!(
                mapped.abs_diff_eq(expected, 1e-5),
                "sticker for {face} points {mapped}, expected {expected}"
            );
        }
    }
}
