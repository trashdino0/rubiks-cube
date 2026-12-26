//! Bevy + egui application for the Rubik's Cube project.

pub mod animation;
pub mod camera;
pub mod compare;
pub mod cube_net;
pub mod geometry;
pub mod insights;
pub mod inspector_ui;
pub mod model;
pub mod playback;
pub mod scene;
pub mod solve;
pub mod storage;
pub mod tracker;
pub mod ui;
pub mod visuals;
pub mod visuals_ui;

use bevy::prelude::*;
use bevy_egui::input::EguiWantsInput;
use bevy_egui::{EguiPlugin, EguiPrimaryContextPass};
use cube_core::{Face, Move};

use animation::{MoveQueue, animate_turns};
use camera::{OrbitCamera, orbit_camera};
use compare::{CompareJob, poll_compare};
use cube_net::CubeNetState;
use geometry::face_color;
use insights::TableAnalytics;
use inspector_ui::InspectorCache;
use model::{CubeState, ScrambleRng, SessionRequests, debug_check_sync, handle_requests};
use playback::{PlaybackRequests, PlaybackState, handle_playback_requests};
use scene::{StickerMaterials, setup_scene};
use solve::{SolveJob, UiState, poll_solve};
use storage::SessionStore;
use tracker::{PieceTracker, TrackerVisualState, setup_tracker_visuals, sync_piece_tracker};
use ui::ui_panel;

/// Build the Bevy application with the default window and plugins.
pub fn build_app() -> App {
    let mut app = App::new();
    app.add_plugins((
        DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "Rubik's Cube - Bevy".to_owned(),
                ..default()
            }),
            ..default()
        }),
        EguiPlugin::default(),
    ))
    .init_resource::<OrbitCamera>()
    .init_resource::<MoveQueue>()
    .init_resource::<CubeState>()
    .init_resource::<SessionRequests>()
    .init_resource::<ScrambleRng>()
    .init_resource::<PlaybackState>()
    .init_resource::<PlaybackRequests>()
    .init_resource::<SolveJob>()
    .init_resource::<CompareJob>()
    .init_resource::<InspectorCache>()
    .init_resource::<SessionStore>()
    .init_resource::<CubeNetState>()
    .init_resource::<PieceTracker>()
    .init_resource::<TrackerVisualState>()
    .init_resource::<UiState>()
    .add_systems(
        Startup,
        (setup_scene, setup_tracker_visuals, prewarm_insights),
    )
    .add_systems(
        Update,
        (
            keyboard_input,
            handle_requests,
            apply_palette,
            poll_solve,
            poll_compare,
            handle_playback_requests,
            animate_turns,
            sync_piece_tracker,
            debug_check_sync,
            orbit_camera,
        )
            .chain(),
    )
    .add_systems(EguiPrimaryContextPass, ui_panel);
    app
}

/// Run the application until the window is closed.
pub fn run() -> AppExit {
    build_app().run()
}

/// Build (or load from the on-disk cache) the shared pruning tables, their
/// analytics, and the depth-3 neighborhood counts on a background thread
/// shortly after launch, so the inspector tabs and the first solve do not pay
/// for them on the UI thread.
fn prewarm_insights() {
    std::thread::spawn(|| {
        cube_solver::PruningTables::init_global_from_cache(
            &cube_solver::cache::pruning_cache_path(),
        );
        let _ = TableAnalytics::global();
        let _ = insights::space_counts();
    });
}

/// Recolor the 3D sticker materials when the palette setting changes.
fn apply_palette(
    ui_state: Res<UiState>,
    sticker_materials: Res<StickerMaterials>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    if !ui_state.is_changed() {
        return;
    }
    for face in Face::ALL {
        if let Some(material) = materials.get_mut(&sticker_materials.0[face as usize]) {
            material.base_color = face_color(face, ui_state.palette);
        }
    }
}

fn keyboard_input(
    keys: Res<ButtonInput<KeyCode>>,
    wants_input: Res<EguiWantsInput>,
    mut requests: ResMut<SessionRequests>,
    mut playback_requests: ResMut<PlaybackRequests>,
) {
    if wants_input.wants_any_keyboard_input() {
        return;
    }

    let inverse = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
    let face_keys = [
        (KeyCode::KeyU, Face::U),
        (KeyCode::KeyR, Face::R),
        (KeyCode::KeyF, Face::F),
        (KeyCode::KeyD, Face::D),
        (KeyCode::KeyL, Face::L),
        (KeyCode::KeyB, Face::B),
    ];
    for (key, face) in face_keys {
        if keys.just_pressed(key) {
            let mv = Move::new(face, 1);
            requests
                .manual_moves
                .push(if inverse { mv.inverse() } else { mv });
        }
    }

    if keys.just_pressed(KeyCode::Space) {
        requests.scramble = true;
    }
    if keys.just_pressed(KeyCode::Backspace) {
        requests.reset = true;
    }
    if keys.just_pressed(KeyCode::Enter) {
        requests.solve = true;
    }
    if keys.just_pressed(KeyCode::KeyP) {
        playback_requests.toggle_play = true;
    }
    if keys.just_pressed(KeyCode::ArrowLeft) {
        playback_requests.step_back = true;
    }
    if keys.just_pressed(KeyCode::ArrowRight) {
        playback_requests.step_forward = true;
    }
}
