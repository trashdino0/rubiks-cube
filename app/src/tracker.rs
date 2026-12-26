//! 3D piece tracker: follows one corner or edge piece through playback with a
//! glowing cage around the cubie and a trail of its visited positions drawn
//! just outside the cube surface.

use bevy::prelude::*;
use cube_core::{Cube, Move};

use crate::geometry::{CORNER_POSITIONS, Cubie, EDGE_POSITIONS};
use crate::insights::{CORNER_NAMES, EDGE_NAMES};
use crate::playback::PlaybackState;

/// World-space scale applied to trail points so the path floats just outside
/// the cube surface (cubie outer faces sit at about 1.48).
pub const TRAIL_SCALE: f32 = 1.65;
const TRAIL_SEGMENT_RADIUS: f32 = 0.032;
const TRAIL_BEAD_RADIUS: f32 = 0.075;
const TRAIL_START_RADIUS: f32 = 0.105;
const HALO_HALF_EXTENT: f32 = 0.59;
const HALO_BAR_THICKNESS: f32 = 0.075;

/// A physical corner or edge piece, identified by its home slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrackedPiece {
    Corner(usize),
    Edge(usize),
}

impl TrackedPiece {
    /// Every corner piece followed by every edge piece.
    pub const ALL: [Self; 20] = [
        Self::Corner(0),
        Self::Corner(1),
        Self::Corner(2),
        Self::Corner(3),
        Self::Corner(4),
        Self::Corner(5),
        Self::Corner(6),
        Self::Corner(7),
        Self::Edge(0),
        Self::Edge(1),
        Self::Edge(2),
        Self::Edge(3),
        Self::Edge(4),
        Self::Edge(5),
        Self::Edge(6),
        Self::Edge(7),
        Self::Edge(8),
        Self::Edge(9),
        Self::Edge(10),
        Self::Edge(11),
    ];

    pub const fn piece_name(self) -> &'static str {
        match self {
            Self::Corner(index) => CORNER_NAMES[index],
            Self::Edge(index) => EDGE_NAMES[index],
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::Corner(_) => format!("{} corner", self.piece_name()),
            Self::Edge(_) => format!("{} edge", self.piece_name()),
        }
    }

    /// Home grid position of the piece.
    pub const fn home_grid(self) -> IVec3 {
        match self {
            Self::Corner(index) => CORNER_POSITIONS[index],
            Self::Edge(index) => EDGE_POSITIONS[index],
        }
    }

    /// Current grid position of the piece in a valid cube state.
    pub fn position_in(self, cube: &Cube) -> IVec3 {
        match self {
            Self::Corner(piece) => {
                let slot = cube
                    .cp
                    .iter()
                    .position(|&label| label as usize == piece)
                    .expect("every corner piece occupies a corner slot");
                CORNER_POSITIONS[slot]
            }
            Self::Edge(piece) => {
                let slot = cube
                    .ep
                    .iter()
                    .position(|&label| label as usize == piece)
                    .expect("every edge piece occupies an edge slot");
                EDGE_POSITIONS[slot]
            }
        }
    }

    /// Name of the corner or edge slot at `grid` ("URF", "UR", ...).
    pub fn slot_name(grid: IVec3) -> &'static str {
        if let Some(slot) = CORNER_POSITIONS.iter().position(|&slot| slot == grid) {
            CORNER_NAMES[slot]
        } else if let Some(slot) = EDGE_POSITIONS.iter().position(|&slot| slot == grid) {
            EDGE_NAMES[slot]
        } else {
            "?"
        }
    }
}

/// One distinct stop along a piece's path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrailStop {
    /// Playback step at which the piece first arrives at this position.
    pub step: usize,
    pub grid: IVec3,
}

/// Position of a tracked piece after every prefix of a solution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PieceTrajectory {
    pub piece: TrackedPiece,
    /// Index `step` is the piece's grid position after `step` solution moves.
    pub positions: Vec<IVec3>,
    /// Steps (1-based) on which the piece changed position.
    pub moved_steps: Vec<usize>,
}

impl PieceTrajectory {
    /// Trace `piece` starting from `start_cube` through `moves`.
    pub fn trace(start_cube: &Cube, moves: &[Move], piece: TrackedPiece) -> Self {
        let mut cube = *start_cube;
        let mut positions = Vec::with_capacity(moves.len() + 1);
        positions.push(piece.position_in(&cube));
        for &mv in moves {
            cube.apply(mv);
            positions.push(piece.position_in(&cube));
        }
        let moved_steps = (1..positions.len())
            .filter(|&step| positions[step] != positions[step - 1])
            .collect();
        Self {
            piece,
            positions,
            moved_steps,
        }
    }

    /// Position after `step` moves (clamped to the ends of the solution).
    pub fn position_at(&self, step: usize) -> IVec3 {
        let index = step.min(self.positions.len().saturating_sub(1));
        self.positions.get(index).copied().unwrap_or(IVec3::ZERO)
    }

    /// Collapse consecutive equal positions into the path's distinct stops.
    pub fn stops(&self) -> Vec<TrailStop> {
        let mut stops: Vec<TrailStop> = Vec::new();
        for (step, &grid) in self.positions.iter().enumerate() {
            if stops.last().is_none_or(|last| last.grid != grid) {
                stops.push(TrailStop { step, grid });
            }
        }
        stops
    }

    /// Slot names along the path, e.g. `"DFR -> UBR -> ..."`.
    pub fn path_label(&self) -> String {
        self.stops()
            .into_iter()
            .map(|stop| TrackedPiece::slot_name(stop.grid))
            .collect::<Vec<_>>()
            .join(" -> ")
    }
}

/// World-space position of a trail point, floating just outside the cube.
pub fn trail_world_point(grid: IVec3) -> Vec3 {
    grid.as_vec3() * TRAIL_SCALE
}

/// UI/behaviour state for the piece tracker.
#[derive(Resource, Debug)]
pub struct PieceTracker {
    pub piece: TrackedPiece,
    pub show_trail: bool,
}

impl Default for PieceTracker {
    fn default() -> Self {
        Self {
            // The example from the plan: the DFR (down-front-right) corner.
            piece: TrackedPiece::Corner(4),
            show_trail: true,
        }
    }
}

#[derive(Resource)]
pub(crate) struct TrackerAssets {
    bead_mesh: Handle<Mesh>,
    segment_mesh: Handle<Mesh>,
    trail_past_material: Handle<StandardMaterial>,
    trail_future_material: Handle<StandardMaterial>,
    trail_start_material: Handle<StandardMaterial>,
}

#[derive(Component)]
pub(crate) struct TrackerHalo;

#[derive(Component)]
pub(crate) struct TrackerTrailEntity;

#[derive(Clone, PartialEq, Eq)]
struct TrailKey {
    piece: TrackedPiece,
    start_cube: Cube,
    moves: Vec<Move>,
    cursor: usize,
}

/// Remembers which trail is currently spawned so it is rebuilt only when the
/// piece, solution, or playback cursor changes.
#[derive(Resource, Default)]
pub struct TrackerVisualState {
    trail_key: Option<TrailKey>,
}

/// Create the shared meshes/materials and spawn the halo cage entity.
pub(crate) fn setup_tracker_visuals(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let cube_mesh = meshes.add(Cuboid::new(1.0, 1.0, 1.0));
    let bead_mesh = meshes.add(Sphere::new(1.0));
    let segment_mesh = meshes.add(Cylinder::new(1.0, 1.0));

    let unlit = |color: Color| StandardMaterial {
        base_color: color,
        unlit: true,
        ..default()
    };
    let halo_material = materials.add(unlit(Color::srgb(0.15, 0.88, 1.0)));
    let trail_past_material = materials.add(unlit(Color::srgb(1.0, 0.28, 0.88)));
    let trail_future_material = materials.add(unlit(Color::srgb(0.58, 0.38, 0.66)));
    let trail_start_material = materials.add(unlit(Color::srgb(1.0, 0.94, 0.72)));

    commands.insert_resource(TrackerAssets {
        bead_mesh,
        segment_mesh,
        trail_past_material,
        trail_future_material,
        trail_start_material,
    });

    let length = HALO_HALF_EXTENT * 2.0 + HALO_BAR_THICKNESS;
    let thickness = HALO_BAR_THICKNESS;
    commands
        .spawn((
            Name::new("Tracker halo"),
            TrackerHalo,
            Transform::default(),
            Visibility::Visible,
        ))
        .with_children(|parent| {
            for a in [-HALO_HALF_EXTENT, HALO_HALF_EXTENT] {
                for b in [-HALO_HALF_EXTENT, HALO_HALF_EXTENT] {
                    for (translation, scale) in [
                        (
                            Vec3::new(0.0, a, b),
                            Vec3::new(length, thickness, thickness),
                        ),
                        (
                            Vec3::new(a, 0.0, b),
                            Vec3::new(thickness, length, thickness),
                        ),
                        (
                            Vec3::new(a, b, 0.0),
                            Vec3::new(thickness, thickness, length),
                        ),
                    ] {
                        parent.spawn((
                            Mesh3d(cube_mesh.clone()),
                            MeshMaterial3d(halo_material.clone()),
                            Transform::from_translation(translation).with_scale(scale),
                        ));
                    }
                }
            }
        });
}

/// Follow the tracked cubie with the halo cage and keep the solution trail in
/// sync with the selected piece, solution, and playback cursor.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_piece_tracker(
    mut commands: Commands,
    tracker: Res<PieceTracker>,
    playback: Res<PlaybackState>,
    assets: Res<TrackerAssets>,
    mut visual_state: ResMut<TrackerVisualState>,
    mut halo: Query<&mut Transform, (With<TrackerHalo>, Without<Cubie>)>,
    cubies: Query<(&Cubie, &Transform), Without<TrackerHalo>>,
    trail_entities: Query<Entity, With<TrackerTrailEntity>>,
) {
    let home = tracker.piece.home_grid();
    if let Ok(mut halo_transform) = halo.single_mut()
        && let Some((_, cubie_transform)) = cubies.iter().find(|(cubie, _)| cubie.home == home)
    {
        *halo_transform = *cubie_transform;
    }

    let new_key = match (&playback.session, tracker.show_trail) {
        (Some(session), true) if !session.solution.moves.is_empty() => {
            let len = session.solution.moves.len();
            Some(TrailKey {
                piece: tracker.piece,
                start_cube: session.start_cube,
                moves: session.solution.moves.clone(),
                cursor: playback.cursor.min(len),
            })
        }
        _ => None,
    };
    if visual_state.trail_key == new_key {
        return;
    }
    visual_state.trail_key = new_key;

    for entity in &trail_entities {
        commands.entity(entity).despawn();
    }
    let Some(key) = visual_state.trail_key.as_ref() else {
        return;
    };

    let trajectory = PieceTrajectory::trace(&key.start_cube, &key.moves, key.piece);
    let stops = trajectory.stops();
    for (index, stop) in stops.iter().enumerate() {
        let material = if index == 0 {
            &assets.trail_start_material
        } else if stop.step <= key.cursor {
            &assets.trail_past_material
        } else {
            &assets.trail_future_material
        };
        let radius = if index == 0 {
            TRAIL_START_RADIUS
        } else {
            TRAIL_BEAD_RADIUS
        };
        commands.spawn((
            Mesh3d(assets.bead_mesh.clone()),
            MeshMaterial3d(material.clone()),
            Transform::from_translation(trail_world_point(stop.grid))
                .with_scale(Vec3::splat(radius)),
            TrackerTrailEntity,
        ));
    }

    for pair in stops.windows(2) {
        let from = trail_world_point(pair[0].grid);
        let to = trail_world_point(pair[1].grid);
        let delta = to - from;
        let length = delta.length();
        if length <= f32::EPSILON {
            continue;
        }
        let rotation = Quat::from_rotation_arc(Vec3::Y, delta / length);
        let material = if pair[1].step <= key.cursor {
            &assets.trail_past_material
        } else {
            &assets.trail_future_material
        };
        commands.spawn((
            Mesh3d(assets.segment_mesh.clone()),
            MeshMaterial3d(material.clone()),
            Transform::from_translation((from + to) * 0.5)
                .with_rotation(rotation)
                .with_scale(Vec3::new(
                    TRAIL_SEGMENT_RADIUS,
                    length,
                    TRAIL_SEGMENT_RADIUS,
                )),
            TrackerTrailEntity,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    use crossbeam_channel::bounded;
    use cube_core::parse_moves;
    use cube_solver::{Solver, TwoPhaseSolver};

    #[test]
    fn every_piece_has_a_unique_home_slot() {
        let mut homes = HashSet::new();
        for piece in TrackedPiece::ALL {
            let home = piece.home_grid();
            assert!(homes.insert(home), "duplicate home slot for {piece:?}");
            assert_eq!(TrackedPiece::slot_name(home), piece.piece_name());
            assert_eq!(piece.position_in(&Cube::SOLVED), home);
            match piece {
                TrackedPiece::Corner(index) => {
                    assert_eq!(home, CORNER_POSITIONS[index]);
                    assert!(piece.label().ends_with("corner"));
                }
                TrackedPiece::Edge(index) => {
                    assert_eq!(home, EDGE_POSITIONS[index]);
                    assert!(piece.label().ends_with("edge"));
                }
            }
        }
        assert_eq!(homes.len(), 20);
        let default = PieceTracker::default();
        assert_eq!(default.piece, TrackedPiece::Corner(4));
        assert_eq!(default.piece.label(), "DFR corner");
        assert!(default.show_trail);
    }

    #[test]
    fn trajectory_matches_cube_states_at_every_step() {
        let scramble = parse_moves("R U R' U' F2").unwrap();
        let start = Cube::from_moves(&scramble);
        let (tx, _rx) = bounded(64);
        let solution = TwoPhaseSolver::new()
            .solve(&start, &tx)
            .expect("two-phase solves the scramble");
        for piece in [
            TrackedPiece::Corner(4),
            TrackedPiece::Corner(0),
            TrackedPiece::Edge(0),
            TrackedPiece::Edge(8),
        ] {
            let trajectory = PieceTrajectory::trace(&start, &solution.moves, piece);
            assert_eq!(trajectory.positions.len(), solution.moves.len() + 1);
            assert_eq!(trajectory.positions[0], piece.position_in(&start));
            assert_eq!(
                *trajectory.positions.last().unwrap(),
                piece.home_grid(),
                "solved cube should leave {} at home",
                piece.label()
            );

            let mut cube = start;
            for (step, &mv) in solution.moves.iter().enumerate() {
                cube.apply(mv);
                assert_eq!(
                    trajectory.position_at(step + 1),
                    piece.position_in(&cube),
                    "mismatch at step {} for {}",
                    step + 1,
                    piece.label()
                );
            }
            assert_eq!(trajectory.position_at(999), piece.home_grid());
            assert_eq!(trajectory.position_at(0), trajectory.positions[0]);

            let stops = trajectory.stops();
            assert_eq!(stops[0].step, 0);
            assert_eq!(stops[0].grid, trajectory.positions[0]);
            assert_eq!(
                stops.last().unwrap().grid,
                *trajectory.positions.last().unwrap()
            );
            assert!(
                stops
                    .windows(2)
                    .all(|pair| pair[0].grid != pair[1].grid && pair[0].step < pair[1].step)
            );
            assert_eq!(trajectory.moved_steps.len() + 1, stops.len());
            let expected_moved: Vec<usize> = (1..trajectory.positions.len())
                .filter(|&step| trajectory.positions[step] != trajectory.positions[step - 1])
                .collect();
            assert_eq!(trajectory.moved_steps, expected_moved);

            let label = trajectory.path_label();
            assert_eq!(
                label.matches("->").count() + 1,
                stops.len(),
                "path label should list every stop: {label}"
            );
        }
    }

    #[test]
    fn trail_points_float_outside_the_cube_surface() {
        // Outer cubie and sticker faces sit at 1.0 + 0.48 = 1.48.
        for piece in TrackedPiece::ALL {
            let point = trail_world_point(piece.home_grid());
            let extent = point.x.abs().max(point.y.abs()).max(point.z.abs());
            assert!(
                extent > 1.5,
                "{} trail point {point} is inside the cube",
                piece.label()
            );
        }

        // A face turn moves a piece between slots on the same outer face, so
        // the segment lies in a plane just outside that face.
        let a = trail_world_point(IVec3::new(1, 1, 1));
        let b = trail_world_point(IVec3::new(1, -1, 1));
        let c = trail_world_point(IVec3::new(1, 1, -1));
        assert!((a.x - TRAIL_SCALE).abs() < 1e-6);
        assert!((b.x - TRAIL_SCALE).abs() < 1e-6);
        assert!((c.x - TRAIL_SCALE).abs() < 1e-6);
    }

    #[test]
    fn single_turn_moves_the_piece_to_an_adjacent_slot() {
        let piece = TrackedPiece::Corner(4);
        let moves = parse_moves("R").unwrap();
        let trajectory = PieceTrajectory::trace(&Cube::SOLVED, &moves, piece);
        let stops = trajectory.stops();
        assert_eq!(stops.len(), 2);
        assert_eq!(stops[0].step, 0);
        assert_eq!(stops[1].step, 1);
        let mut cube = Cube::SOLVED;
        cube.apply(moves[0]);
        assert_eq!(stops[1].grid, piece.position_in(&cube));
        assert_eq!(trajectory.moved_steps, vec![1]);
        assert_eq!(
            trajectory.path_label(),
            format!(
                "{} -> {}",
                piece.piece_name(),
                TrackedPiece::slot_name(stops[1].grid)
            )
        );
    }
}
