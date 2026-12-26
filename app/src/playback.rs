//! Solution playback state, timeline scrubbing, and play/step controls.

use bevy::prelude::*;
use cube_core::{Cube, Move};
use cube_solver::Solution;

use crate::animation::MoveQueue;
use crate::geometry::{Cubie, apply_visual_move, derive_logical_cube};
use crate::model::CubeState;

/// A solved cube session ready for playback.
#[derive(Clone, Debug)]
pub struct SolutionSession {
    /// Cube state the solution was computed for.
    pub start_cube: Cube,
    /// Settled visual cubies matching `start_cube`, captured when solving began.
    pub start_cubies: Vec<Cubie>,
    /// Solver output and statistics.
    pub solution: Solution,
    /// Packed pruning-table memory reported with the stats.
    pub table_bytes: usize,
    /// Human-readable name of the algorithm that produced the solution.
    pub algorithm_label: &'static str,
}

/// Playback cursor over the active solution.
#[derive(Resource, Default, Debug)]
pub struct PlaybackState {
    pub session: Option<SolutionSession>,
    /// Number of solution moves currently applied to the cube (`0..=len`).
    pub cursor: usize,
    /// True while queued solution moves are being played.
    pub playing: bool,
}

impl PlaybackState {
    pub fn clear(&mut self) {
        self.session = None;
        self.cursor = 0;
        self.playing = false;
    }

    pub fn len(&self) -> usize {
        self.session
            .as_ref()
            .map_or(0, |session| session.solution.len())
    }

    pub fn is_empty(&self) -> bool {
        self.session.is_none() || self.len() == 0
    }
}

/// One-shot playback actions requested by the UI or keyboard.
#[derive(Resource, Default, Debug)]
pub struct PlaybackRequests {
    pub toggle_play: bool,
    pub step_forward: bool,
    pub step_back: bool,
    pub to_start: bool,
    pub to_end: bool,
    pub jump_to: Option<usize>,
}

impl PlaybackRequests {
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Overwrite the visual cubies with a snapshot, matching by home position.
pub fn apply_snapshot(snapshot: &[Cubie], cubies: &mut Query<(&mut Cubie, &mut Transform)>) {
    for (mut cubie, mut transform) in cubies.iter_mut() {
        if let Some(source) = snapshot
            .iter()
            .find(|candidate| candidate.home == cubie.home)
        {
            *cubie = source.clone();
            *transform = source.settled;
        }
    }
}

/// Restore every cubie's transform to its settled transform, cancelling any
/// partially interpolated turn without changing the logical cube state.
pub fn snap_to_settled(cubies: &mut Query<(&mut Cubie, &mut Transform)>) {
    for (cubie, mut transform) in cubies.iter_mut() {
        *transform = cubie.settled;
    }
}

/// Restore the cube to `target` moves into the active solution.
fn jump_playback_to(
    target: usize,
    playback: &mut PlaybackState,
    cube_state: &mut CubeState,
    cubies: &mut Query<(&mut Cubie, &mut Transform)>,
) {
    let Some(session) = playback.session.as_ref() else {
        return;
    };
    let target = target.min(session.solution.moves.len());
    let mut snapshot = session.start_cubies.clone();
    for &mv in &session.solution.moves[..target] {
        apply_visual_move(&mut snapshot, mv);
    }
    let derived = derive_logical_cube(&snapshot);
    let mut expected = session.start_cube;
    expected.apply_moves(&session.solution.moves[..target]);
    debug_assert_eq!(derived, expected, "playback jump state mismatch");

    apply_snapshot(&snapshot, cubies);
    cube_state.logical = derived;
    playback.cursor = target;
    playback.playing = false;
}

/// Process play, pause, step, and timeline-jump requests.
pub fn handle_playback_requests(
    mut requests: ResMut<PlaybackRequests>,
    mut playback: ResMut<PlaybackState>,
    mut queue: ResMut<MoveQueue>,
    mut cube_state: ResMut<CubeState>,
    mut cubies: Query<(&mut Cubie, &mut Transform)>,
) {
    let toggle_play = requests.toggle_play;
    let step_forward = requests.step_forward;
    let step_back = requests.step_back;
    let to_start = requests.to_start;
    let to_end = requests.to_end;
    let jump_to = requests.jump_to;
    requests.clear();

    if playback.session.is_none() {
        playback.playing = false;
        return;
    }

    if toggle_play {
        if playback.playing {
            // Pause: finish a turn already in flight, but drop queued ones.
            playback.playing = false;
            queue.remove_pending_playback();
        } else if queue.is_idle() {
            let len = playback.len();
            if len == 0 {
                playback.playing = false;
            } else {
                if playback.cursor >= len {
                    jump_playback_to(0, &mut playback, &mut cube_state, &mut cubies);
                }
                let remaining: Vec<Move> = playback
                    .session
                    .as_ref()
                    .map(|session| session.solution.moves[playback.cursor..].to_vec())
                    .unwrap_or_default();
                playback.playing = true;
                queue.extend_playback(remaining);
            }
        }
    }

    if step_forward && !playback.playing && queue.is_idle() {
        let next = playback
            .session
            .as_ref()
            .and_then(|session| session.solution.moves.get(playback.cursor).copied());
        if let Some(mv) = next {
            queue.push_playback_forward(mv);
        }
    }

    if step_back && !playback.playing && queue.is_idle() && playback.cursor > 0 {
        let previous = playback
            .session
            .as_ref()
            .and_then(|session| session.solution.moves.get(playback.cursor - 1).copied());
        if let Some(mv) = previous {
            queue.push_playback_backward(mv.inverse());
        }
    }

    if !playback.playing && queue.is_idle() {
        if to_start {
            jump_playback_to(0, &mut playback, &mut cube_state, &mut cubies);
        } else if to_end {
            let len = playback.len();
            jump_playback_to(len, &mut playback, &mut cube_state, &mut cubies);
        } else if let Some(target) = jump_to {
            jump_playback_to(target, &mut playback, &mut cube_state, &mut cubies);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Cubie;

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
    fn playback_snapshots_cover_every_prefix() {
        let scramble = cube_core::parse_moves("R U R' U' F2").unwrap();
        let solution = cube_core::invert_moves(&scramble);
        let mut start_cube = Cube::SOLVED;
        start_cube.apply_moves(&scramble);

        let mut start_cubies = solved_cubies();
        for &mv in &scramble {
            apply_visual_move(&mut start_cubies, mv);
        }
        assert_eq!(derive_logical_cube(&start_cubies), start_cube);

        for cursor in 0..=solution.len() {
            let mut snapshot = start_cubies.clone();
            for &mv in &solution[..cursor] {
                apply_visual_move(&mut snapshot, mv);
            }
            let mut expected = start_cube;
            expected.apply_moves(&solution[..cursor]);
            assert_eq!(
                derive_logical_cube(&snapshot),
                expected,
                "mismatch at cursor {cursor}"
            );
        }
    }
}
