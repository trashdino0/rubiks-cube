//! Application state resources and request processing for scrambles, manual
//! turns, and starting solver jobs.

use std::time::{SystemTime, UNIX_EPOCH};

use bevy::prelude::*;
use cube_core::{Cube, Move, format_moves, parse_moves};
use rand::{SeedableRng, rngs::StdRng};

use crate::animation::MoveQueue;
use crate::cube_net::{CubeNetState, cube_from_net};
use crate::geometry::{Cubie, apply_visual_move, cubies_from_cube, derive_logical_cube};
use crate::playback::{PlaybackRequests, PlaybackState, apply_snapshot, snap_to_settled};
use crate::solve::{SolveJob, UiState, VisualsTab, begin_solve};
use crate::storage::{RestoredSession, SavedSession, SessionStore, save_history};

/// Length of a generated scramble, in moves.
pub const SCRAMBLE_LENGTH: usize = 25;

/// The logical cube state, kept in sync with the visual cubies.
#[derive(Resource, Debug, Default)]
pub struct CubeState {
    pub logical: Cube,
}

/// One-shot requests from keyboard/UI, processed once per frame.
#[derive(Resource, Debug, Default)]
pub struct SessionRequests {
    pub scramble: bool,
    pub reset: bool,
    pub apply_scramble: bool,
    pub apply_net: bool,
    pub solve: bool,
    pub manual_moves: Vec<Move>,
    /// Append the current scramble/solution to the saved-session history.
    pub save_session: bool,
    /// Load the history entry at this index.
    pub load_session: Option<usize>,
    /// Remove the history entry at this index.
    pub delete_session: Option<usize>,
    /// Clear the whole saved-session history.
    pub clear_history: bool,
}

/// Deterministic RNG resource used for scrambles.
#[derive(Resource)]
pub struct ScrambleRng {
    rng: StdRng,
}

impl Default for ScrambleRng {
    fn default() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0x5EED_5EED_5EED_5EED, |duration| duration.as_nanos() as u64);
        let seed = nanos ^ (u64::from(std::process::id())).rotate_left(32);
        Self {
            rng: StdRng::seed_from_u64(seed),
        }
    }
}

/// Replace the whole cube state instantly with `moves` applied to solved.
#[allow(clippy::too_many_arguments)]
fn apply_scramble_state(
    moves: &[Move],
    queue: &mut MoveQueue,
    cube_state: &mut CubeState,
    playback: &mut PlaybackState,
    playback_requests: &mut PlaybackRequests,
    solve_job: &mut SolveJob,
    cubies: &mut Query<(&mut Cubie, &mut Transform)>,
) {
    solve_job.cancel();
    playback.clear();
    playback_requests.clear();
    queue.clear();

    let mut snapshot: Vec<Cubie> = cubies
        .iter_mut()
        .map(|(cubie, _)| Cubie::new(cubie.home))
        .collect();
    for &mv in moves {
        apply_visual_move(&mut snapshot, mv);
    }
    apply_snapshot(&snapshot, cubies);
    cube_state.logical = Cube::from_moves(moves);
}

/// Replace the cube and playback state with a cube built from a 2D net.
#[allow(clippy::too_many_arguments)]
fn apply_cube_state(
    cube: Cube,
    queue: &mut MoveQueue,
    cube_state: &mut CubeState,
    playback: &mut PlaybackState,
    playback_requests: &mut PlaybackRequests,
    solve_job: &mut SolveJob,
    cubies: &mut Query<(&mut Cubie, &mut Transform)>,
) {
    solve_job.cancel();
    playback.clear();
    playback_requests.clear();
    queue.clear();
    let new_cubies = cubies_from_cube(&cube);
    apply_snapshot(&new_cubies, cubies);
    cube_state.logical = cube;
}

/// Replace the cube and playback state with a restored saved session.
#[allow(clippy::too_many_arguments)]
fn apply_loaded_session(
    restored: RestoredSession,
    queue: &mut MoveQueue,
    cube_state: &mut CubeState,
    playback: &mut PlaybackState,
    playback_requests: &mut PlaybackRequests,
    solve_job: &mut SolveJob,
    ui_state: &mut UiState,
    cubies: &mut Query<(&mut Cubie, &mut Transform)>,
) {
    solve_job.cancel();
    playback.clear();
    playback_requests.clear();
    queue.clear();

    apply_snapshot(&restored.cubies, cubies);
    cube_state.logical = restored.cube;
    ui_state.scramble_text = restored.scramble;
    ui_state.scramble_error = None;
    ui_state.solve_error = None;
    if let Some(algorithm) = restored.algorithm {
        ui_state.solver = algorithm;
    }
    if let Some(session) = restored.session {
        playback.session = Some(session);
        playback.cursor = 0;
        playback.playing = false;
        ui_state.visuals_tab = VisualsTab::Solution;
    }
}

/// Handle scramble/reset/typed-scramble/manual/solve and saved-session
/// requests for this frame.
#[allow(clippy::too_many_arguments)]
pub fn handle_requests(
    mut requests: ResMut<SessionRequests>,
    mut queue: ResMut<MoveQueue>,
    mut cube_state: ResMut<CubeState>,
    mut rng: ResMut<ScrambleRng>,
    mut playback: ResMut<PlaybackState>,
    mut playback_requests: ResMut<PlaybackRequests>,
    mut solve_job: ResMut<SolveJob>,
    mut store: ResMut<SessionStore>,
    mut ui_state: ResMut<UiState>,
    net: Res<CubeNetState>,
    mut cubies: Query<(&mut Cubie, &mut Transform)>,
) {
    let manual_moves = std::mem::take(&mut requests.manual_moves);
    let request_scramble = requests.scramble;
    let request_reset = requests.reset;
    let request_apply = requests.apply_scramble;
    let request_apply_net = requests.apply_net;
    let request_solve = requests.solve;
    let request_save_session = requests.save_session;
    let request_load_session = requests.load_session.take();
    let request_delete_session = requests.delete_session.take();
    let request_clear_history = requests.clear_history;
    requests.scramble = false;
    requests.reset = false;
    requests.apply_scramble = false;
    requests.apply_net = false;
    requests.solve = false;
    requests.save_session = false;
    requests.clear_history = false;

    let mut state_changed = false;

    if request_apply_net {
        match cube_from_net(&net.colors) {
            Ok(cube) => {
                apply_cube_state(
                    cube,
                    &mut queue,
                    &mut cube_state,
                    &mut playback,
                    &mut playback_requests,
                    &mut solve_job,
                    &mut cubies,
                );
                state_changed = true;
            }
            Err(error) => {
                ui_state.scramble_error = Some(error);
            }
        }
    }

    if request_scramble {
        let moves = Cube::random_scramble(&mut rng.rng, SCRAMBLE_LENGTH);
        ui_state.scramble_text = format_moves(&moves);
        ui_state.scramble_error = None;
        ui_state.solve_error = None;
        apply_scramble_state(
            &moves,
            &mut queue,
            &mut cube_state,
            &mut playback,
            &mut playback_requests,
            &mut solve_job,
            &mut cubies,
        );
        state_changed = true;
    } else if request_apply {
        match parse_moves(&ui_state.scramble_text) {
            Ok(moves) => {
                ui_state.scramble_text = format_moves(&moves);
                ui_state.scramble_error = None;
                ui_state.solve_error = None;
                apply_scramble_state(
                    &moves,
                    &mut queue,
                    &mut cube_state,
                    &mut playback,
                    &mut playback_requests,
                    &mut solve_job,
                    &mut cubies,
                );
                state_changed = true;
            }
            Err(error) => {
                ui_state.scramble_error = Some(error.to_string());
            }
        }
    } else if request_reset {
        ui_state.scramble_error = None;
        ui_state.solve_error = None;
        apply_scramble_state(
            &[],
            &mut queue,
            &mut cube_state,
            &mut playback,
            &mut playback_requests,
            &mut solve_job,
            &mut cubies,
        );
        state_changed = true;
    }

    // Manual face turns are ignored while the solver is running. A manual turn
    // after a solution has been found starts a fresh manual exploration.
    if !state_changed && !manual_moves.is_empty() && !solve_job.is_solving() {
        for mv in manual_moves {
            if playback.session.is_some() {
                playback.clear();
                playback_requests.clear();
                queue.clear();
                snap_to_settled(&mut cubies);
            }
            queue.push_manual(mv);
        }
    }

    if request_save_session {
        let saved = SavedSession::capture(
            &ui_state.scramble_text,
            ui_state.solver,
            cube_state.logical,
            playback.session.as_ref(),
        );
        match saved.restore() {
            Ok(_) => {
                store.history.push(saved);
                let written = save_history(&store.path, &store.history);
                match written {
                    Ok(()) => {
                        let count = store.history.len();
                        store.load_error = None;
                        store.set_message(format!("Saved session ({count} in history)"), false);
                    }
                    Err(error) => {
                        store.set_message(format!("Could not write session file: {error}"), true);
                    }
                }
            }
            Err(error) => {
                store.set_message(format!("Could not save session: {error}"), true);
            }
        }
    }

    if request_clear_history {
        store.history.clear();
        match save_history(&store.path, &store.history) {
            Ok(()) => {
                store.load_error = None;
                store.set_message("Cleared saved sessions", false);
            }
            Err(error) => {
                store.set_message(format!("Could not write session file: {error}"), true);
            }
        }
    }

    if let Some(index) = request_delete_session {
        match store.history.remove(index) {
            Some(_) => match save_history(&store.path, &store.history) {
                Ok(()) => {
                    store.load_error = None;
                    store.set_message("Removed saved session", false);
                }
                Err(error) => {
                    store.set_message(format!("Could not write session file: {error}"), true);
                }
            },
            None => {
                store.set_message(
                    format!("Session #{} is no longer in history", index + 1),
                    true,
                );
            }
        }
    }

    if let Some(index) = request_load_session {
        match store
            .history
            .get(index)
            .cloned()
            .map(|saved| saved.restore())
        {
            None => {
                store.set_message(
                    format!("Session #{} is no longer in history", index + 1),
                    true,
                );
            }
            Some(Err(error)) => {
                store.set_message(format!("Could not load session: {error}"), true);
            }
            Some(Ok(restored)) => {
                apply_loaded_session(
                    restored,
                    &mut queue,
                    &mut cube_state,
                    &mut playback,
                    &mut playback_requests,
                    &mut solve_job,
                    &mut ui_state,
                    &mut cubies,
                );
                store.set_message("Loaded saved session", false);
                state_changed = true;
            }
        }
    }

    if request_solve && !state_changed && !solve_job.is_solving() && queue.is_idle() {
        playback.clear();
        playback_requests.clear();
        ui_state.solve_error = None;
        ui_state.visuals_tab = VisualsTab::Search;
        solve_job.visuals.reset();
        let start_cube = cube_state.logical;
        let start_cubies: Vec<Cubie> = cubies.iter_mut().map(|(cubie, _)| cubie.clone()).collect();
        solve_job.active = Some(begin_solve(ui_state.solver, start_cube, start_cubies));
    }
}

/// Debug-build check that the visual cubies and logical state agree.
pub fn debug_check_sync(cube_state: Res<CubeState>, cubies: Query<&Cubie>) {
    if cubies.is_empty() {
        return;
    }
    let derived = derive_logical_cube(cubies.iter());
    if cfg!(debug_assertions) {
        debug_assert_eq!(
            derived, cube_state.logical,
            "visual cube diverged from logical state"
        );
    }
}
