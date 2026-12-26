//! Egui control panel: typed scrambles, solver choice/progress, stats, and the
//! color-coded solution playback timeline.

use std::time::Duration;

use bevy::prelude::*;
use bevy_egui::{EguiContexts, egui};
use cube_core::{Face, Move, format_moves, parse_moves};
use cube_solver::Solution;

use crate::animation::MoveQueue;
use crate::compare::CompareJob;
use crate::cube_net::{CubeNetState, net_index};
use crate::geometry::Palette;
use crate::insights::SequenceAnalysis;
use crate::inspector_ui::InspectorCache;
use crate::model::{CubeState, SessionRequests};
use crate::playback::{PlaybackRequests, PlaybackState};
use crate::solve::{SolveJob, SolverAlgorithm, UiState};
use crate::storage::{HISTORY_LIMIT, SessionStore};
use crate::tracker::{PieceTracker, PieceTrajectory, TrackedPiece};
use crate::visuals_ui;

const ERROR_COLOR: egui::Color32 = egui::Color32::from_rgb(255, 120, 120);
const PHASE1_COLOR: egui::Color32 = egui::Color32::from_rgb(255, 190, 100);
const PHASE2_COLOR: egui::Color32 = egui::Color32::from_rgb(125, 200, 255);

#[allow(clippy::too_many_arguments)]
pub fn ui_panel(
    mut contexts: EguiContexts,
    mut queue: ResMut<MoveQueue>,
    mut requests: ResMut<SessionRequests>,
    mut net: ResMut<CubeNetState>,
    playback: Res<PlaybackState>,
    mut tracker: ResMut<PieceTracker>,
    mut playback_requests: ResMut<PlaybackRequests>,
    mut solve_job: ResMut<SolveJob>,
    mut compare_job: ResMut<CompareJob>,
    mut inspector: ResMut<InspectorCache>,
    session_store: Res<SessionStore>,
    mut ui_state: ResMut<UiState>,
    cube_state: Res<CubeState>,
) -> Result {
    let ctx = contexts.ctx_mut()?;

    egui::SidePanel::left("control_panel")
        .default_width(392.0)
        .min_width(340.0)
        .max_width(560.0)
        .resizable(true)
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(4.0);
                    ui.heading("Rubik's Cube");
                    ui.add_space(4.0);
                    draw_controls(
                        ui,
                        &mut queue,
                        &mut requests,
                        &mut ui_state,
                        &solve_job,
                        &cube_state,
                    );
                    draw_cube_net_section(ui, &mut net, &mut requests);
                    ui.separator();
                    draw_solver_section(ui, &mut ui_state, &mut requests, &queue, &solve_job);
                    ui.separator();
                    draw_solution_section(ui, &playback, &mut playback_requests, &queue);
                    draw_tracker_section(ui, &mut tracker, &cube_state, &playback);
                    draw_sessions_section(ui, &session_store, &mut requests, &queue, &solve_job);
                    ui.add_space(8.0);
                });
        });

    if ui_state.show_visuals {
        let solving = solve_job.is_solving();
        let failed = ui_state.solve_error.is_some();
        visuals_ui::draw_visuals_panel(
            ctx,
            &mut ui_state,
            &mut solve_job.visuals,
            &playback,
            &mut playback_requests,
            &cube_state.logical,
            &mut compare_job,
            &mut inspector,
            solving,
            failed,
        );
    }

    Ok(())
}

fn draw_controls(
    ui: &mut egui::Ui,
    queue: &mut MoveQueue,
    requests: &mut SessionRequests,
    ui_state: &mut UiState,
    solve_job: &SolveJob,
    cube_state: &CubeState,
) {
    ui.label(egui::RichText::new("Bevy + cube-core + cube-solver").small());
    ui.label(
        egui::RichText::new("Keys: U R F D L B turn faces (Shift = inverse)")
            .small()
            .weak(),
    );
    ui.label(
        egui::RichText::new(
            "Space: random scramble   Backspace: reset   Enter: solve\nP: play/pause   Left/Right: step   Home: reset camera",
        )
        .small()
        .weak(),
    );
    ui.label(
        egui::RichText::new("Mouse: drag empty space to orbit, scroll to zoom")
            .small()
            .weak(),
    );
    ui.separator();

    ui.horizontal(|ui| {
        if ui.button("Random scramble").clicked() {
            requests.scramble = true;
        }
        if ui.button("Reset").clicked() {
            requests.reset = true;
        }
    });

    ui.horizontal(|ui| {
        let response = ui.add(
            egui::TextEdit::singleline(&mut ui_state.scramble_text)
                .desired_width(228.0)
                .hint_text("Scramble, e.g. R U R' U2 F'"),
        );
        let enter_pressed =
            response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        if ui.button("Apply").clicked() || enter_pressed {
            requests.apply_scramble = true;
        }
    });
    if let Some(error) = &ui_state.scramble_error {
        ui.colored_label(ERROR_COLOR, format!("Scramble error: {error}"));
    }
    draw_sequence_analysis(ui, &ui_state.scramble_text);

    ui.add(egui::Slider::new(&mut queue.speed, 0.25..=4.0).text("Animation speed"));
    ui.separator();

    let solving = solve_job.is_solving();
    ui.label("Queue a face turn:");
    for face in Face::ALL {
        ui.horizontal(|ui| {
            let clockwise = Move::new(face, 1);
            let enabled = !solving;
            if ui
                .add_enabled(enabled, egui::Button::new(format!("{face}")))
                .clicked()
            {
                requests.manual_moves.push(clockwise);
            }
            if ui
                .add_enabled(enabled, egui::Button::new(format!("{}'", face)))
                .clicked()
            {
                requests.manual_moves.push(clockwise.inverse());
            }
            if ui
                .add_enabled(enabled, egui::Button::new(format!("{face}2")))
                .clicked()
            {
                requests.manual_moves.push(Move::new(face, 2));
            }
        });
    }

    let status = if solving {
        "Solving...".to_owned()
    } else if cube_state.logical.is_solved() && queue.is_idle() {
        "Solved".to_owned()
    } else if let Some(mv) = queue.active_move() {
        format!("Turning {mv} ({} waiting)", queue.pending_len())
    } else if !queue.is_idle() {
        format!("{} moves waiting", queue.pending_len())
    } else {
        "Idle".to_owned()
    };
    ui.label(format!("Status: {status}"));
}

fn draw_cube_net_section(
    ui: &mut egui::Ui,
    net: &mut CubeNetState,
    requests: &mut SessionRequests,
) {
    ui.heading("Cube net");
    ui.label("Paint the 54 facelets, then press Check to load the cube.");
    ui.horizontal(|ui| {
        for face in Face::ALL {
            if ui.button(face.to_string()).clicked() {
                net.selected = face;
            }
        }
    });
    for face in Face::ALL {
        ui.label(format!("{face}"));
        for row in 0..3 {
            ui.horizontal(|ui| {
                for col in 0..3 {
                    let index = net_index(face, row, col);
                    let is_center = row == 1 && col == 1;
                    let current = net.colors[index];
                    let label = current
                        .map(|face| face.to_string())
                        .unwrap_or_else(|| "-".to_owned());
                    if ui.button(label).clicked() && !is_center {
                        net.colors[index] = Some(net.selected);
                    }
                }
            });
        }
    }
    if ui.button("Check").clicked() {
        requests.apply_net = true;
    }
}

/// Collapsible analysis of the move sequence currently typed in the scramble
/// box: its order, inverse, and the pieces it moves.
fn draw_sequence_analysis(ui: &mut egui::Ui, scramble_text: &str) {
    let text = scramble_text.trim();
    if text.is_empty() {
        return;
    }
    let Ok(moves) = parse_moves(text) else {
        return;
    };
    if moves.is_empty() {
        return;
    }
    let analysis = SequenceAnalysis::analyze(&moves);
    egui::CollapsingHeader::new(format!("Sequence analysis · order {}", analysis.order))
        .id_salt("sequence_analysis")
        .default_open(false)
        .show(ui, |ui| {
            ui.label(format!(
                "Repeating the sequence {} time{} returns to solved.",
                analysis.order,
                if analysis.order == 1 { "" } else { "s" }
            ));
            ui.label(format!("Inverse: {}", format_moves(&analysis.inverse)));
            ui.label(format!(
                "Corners moved ({}): {}",
                analysis.moved_corners.len(),
                join_piece_names(&analysis.moved_corners)
            ));
            ui.label(format!(
                "Edges moved ({}): {}",
                analysis.moved_edges.len(),
                join_piece_names(&analysis.moved_edges)
            ));
            ui.label(format!("Fixed pieces: {} of 20", analysis.fixed_pieces));
        });
}

fn join_piece_names(names: &[&str]) -> String {
    if names.is_empty() {
        "none".to_owned()
    } else {
        names.join(" ")
    }
}

fn draw_solver_section(
    ui: &mut egui::Ui,
    ui_state: &mut UiState,
    requests: &mut SessionRequests,
    queue: &MoveQueue,
    solve_job: &SolveJob,
) {
    ui.heading("Solver");
    egui::ComboBox::from_label("Algorithm")
        .selected_text(ui_state.solver.label())
        .show_ui(ui, |ui| {
            for algorithm in SolverAlgorithm::ALL {
                ui.selectable_value(&mut ui_state.solver, algorithm, algorithm.label());
            }
        });

    ui.checkbox(&mut ui_state.show_visuals, "Show visuals panel");
    let mut colorblind = ui_state.palette == Palette::Colorblind;
    if ui
        .checkbox(&mut colorblind, "Colorblind-friendly cube colors")
        .on_hover_text(
            "Recolors the 3D stickers with the Okabe-Ito palette while keeping every adjacent face pair distinct",
        )
        .changed()
    {
        ui_state.palette = if colorblind {
            Palette::Colorblind
        } else {
            Palette::Standard
        };
    }
    ui.add_space(2.0);

    let solving = solve_job.is_solving();
    let can_solve = !solving && queue.is_idle();
    let solve_button = ui.add_enabled(can_solve, egui::Button::new("Solve current state (Enter)"));
    if solve_button.clicked() {
        requests.solve = true;
    }
    if !queue.is_idle() && !solving {
        ui.label(
            egui::RichText::new("Wait for pending animations to finish before solving.")
                .small()
                .weak(),
        );
    }

    if let Some(active) = &solve_job.active {
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new());
            ui.label(format!("Solving with {}...", active.algorithm.label()));
        });
        let progress = &active.progress;
        ui.label(format!(
            "Phase: {}   bound: {}   depth: {}",
            progress.phase_name, progress.bound, progress.depth
        ));
        ui.label(format!("Nodes explored: {}", progress.nodes));
    }

    if let Some(error) = &ui_state.solve_error {
        ui.colored_label(ERROR_COLOR, format!("Solve error: {error}"));
    }
}

fn draw_solution_section(
    ui: &mut egui::Ui,
    playback: &PlaybackState,
    playback_requests: &mut PlaybackRequests,
    queue: &MoveQueue,
) {
    let Some(session) = playback.session.as_ref() else {
        ui.heading("Solution");
        ui.label(
            egui::RichText::new("No solution yet. Scramble or type a scramble, then press Solve.")
                .small()
                .weak(),
        );
        return;
    };

    let solution = &session.solution;
    let len = solution.len();
    let cursor = playback.cursor.min(len);
    let playing = playback.playing;
    let idle = queue.is_idle();
    let can_jump = idle && !playing;
    let can_toggle = playing || idle;

    ui.heading("Solution");
    egui::Grid::new("solution_stats")
        .num_columns(2)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            ui.label("Algorithm");
            ui.label(session.algorithm_label);
            ui.end_row();
            ui.label("Length");
            ui.label(format!("{len} moves"));
            ui.end_row();
            ui.label("Solve time");
            ui.label(format_duration(solution.stats.elapsed));
            ui.end_row();
            ui.label("Nodes");
            ui.label(format!("{}", solution.stats.nodes_expanded));
            ui.end_row();
            ui.label("Pruning tables");
            ui.label(format!(
                "{:.2} MB packed",
                session.table_bytes as f64 / 1_000_000.0
            ));
            ui.end_row();
        });

    for phase in &solution.phases {
        let color = if phase.name.contains("Phase 2") {
            PHASE2_COLOR
        } else {
            PHASE1_COLOR
        };
        ui.colored_label(
            color,
            format!(
                "{}: {} moves, {} nodes, {}",
                phase.name,
                phase.range.len(),
                phase.nodes,
                format_duration(phase.elapsed)
            ),
        );
    }

    if len == 0 {
        ui.label("Cube is already solved (0 moves).");
        return;
    }

    ui.separator();
    ui.horizontal(|ui| {
        if ui
            .add_enabled(can_jump && cursor > 0, egui::Button::new("|<"))
            .on_hover_text("Jump to scrambled state")
            .clicked()
        {
            playback_requests.to_start = true;
        }
        if ui
            .add_enabled(can_jump && cursor > 0, egui::Button::new("Step <"))
            .clicked()
        {
            playback_requests.step_back = true;
        }
        let toggle_label = if playing {
            "Pause"
        } else if cursor >= len {
            "Replay"
        } else {
            "Play"
        };
        if ui
            .add_enabled(can_toggle, egui::Button::new(toggle_label))
            .clicked()
        {
            playback_requests.toggle_play = true;
        }
        if ui
            .add_enabled(can_jump && cursor < len, egui::Button::new("Step >"))
            .clicked()
        {
            playback_requests.step_forward = true;
        }
        if ui
            .add_enabled(can_jump && cursor < len, egui::Button::new(">|"))
            .on_hover_text("Jump to solved state")
            .clicked()
        {
            playback_requests.to_end = true;
        }
    });

    let mut slider_value = cursor as u32;
    let slider = ui.add_enabled(
        can_jump,
        egui::Slider::new(&mut slider_value, 0..=len as u32).text(format!("{cursor}/{len}")),
    );
    if slider.changed() {
        playback_requests.jump_to = Some(slider_value as usize);
    }

    ui.label("Timeline (click a move to jump to that point):");
    ui.horizontal_wrapped(|ui| {
        for (index, mv) in solution.moves.iter().enumerate() {
            let accent = phase_accent(solution, index);
            let played = index < cursor;
            let current = cursor > 0 && index + 1 == cursor;
            let (fill, text_color) = if current {
                (accent, egui::Color32::from_rgb(12, 15, 22))
            } else if played {
                (egui::Color32::from_rgb(42, 49, 62), accent)
            } else {
                (egui::Color32::from_rgb(24, 27, 34), accent)
            };
            let text = egui::RichText::new(format!("{mv}"))
                .monospace()
                .color(text_color);
            let button = egui::Button::new(text).fill(fill);
            if ui.add_enabled(can_jump, button).clicked() {
                playback_requests.jump_to = Some(index + 1);
            }
        }
    });

    let status = if playing {
        format!("Playing... step {cursor}/{len}")
    } else if cursor == 0 {
        format!("At scrambled state (0/{len})")
    } else if cursor == len {
        format!("Solved in {len} moves")
    } else {
        format!("Paused at step {cursor}/{len}")
    };
    ui.label(status);
}

fn draw_tracker_section(
    ui: &mut egui::Ui,
    tracker: &mut PieceTracker,
    cube_state: &CubeState,
    playback: &PlaybackState,
) {
    ui.separator();
    ui.heading("Piece tracker");
    ui.horizontal(|ui| {
        ui.label("Track");
        let mut corner = matches!(tracker.piece, TrackedPiece::Corner(_));
        egui::ComboBox::from_id_salt("tracker_kind")
            .selected_text(if corner { "Corner" } else { "Edge" })
            .width(72.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut corner, true, "Corner");
                ui.selectable_value(&mut corner, false, "Edge");
            });
        if corner != matches!(tracker.piece, TrackedPiece::Corner(_)) {
            tracker.piece = if corner {
                TrackedPiece::Corner(0)
            } else {
                TrackedPiece::Edge(0)
            };
        }
        egui::ComboBox::from_id_salt("tracker_piece")
            .selected_text(tracker.piece.piece_name())
            .width(64.0)
            .show_ui(ui, |ui| {
                for piece in TrackedPiece::ALL {
                    if matches!(piece, TrackedPiece::Corner(_)) == corner {
                        ui.selectable_value(&mut tracker.piece, piece, piece.piece_name());
                    }
                }
            });
    });
    ui.checkbox(&mut tracker.show_trail, "Draw trail along the solution");

    let current = tracker.piece.position_in(&cube_state.logical);
    let home = tracker.piece.home_grid();
    let current_name = TrackedPiece::slot_name(current);
    let home_name = TrackedPiece::slot_name(home);
    if current == home {
        ui.label(format!(
            "{} is at home ({current_name}).",
            tracker.piece.label()
        ));
    } else {
        ui.label(format!(
            "{} is at {current_name} (home {home_name}).",
            tracker.piece.label()
        ));
    }

    if let Some(session) = &playback.session {
        let len = session.solution.moves.len();
        let cursor = playback.cursor.min(len);
        if len == 0 {
            ui.label(
                egui::RichText::new("The cube was already solved (0 moves).")
                    .small()
                    .weak(),
            );
        } else {
            let trajectory =
                PieceTrajectory::trace(&session.start_cube, &session.solution.moves, tracker.piece);
            let at = TrackedPiece::slot_name(trajectory.position_at(cursor));
            ui.label(format!(
                "Step {cursor}/{len}: at {at} · moves on {} of {len} moves",
                trajectory.moved_steps.len()
            ));
            ui.label(
                egui::RichText::new(format!(
                    "Visits {} positions: {}",
                    trajectory.stops().len(),
                    trajectory.path_label()
                ))
                .small()
                .weak(),
            );
        }
    } else if tracker.show_trail {
        ui.label(
            egui::RichText::new("Solve the cube to draw this piece's trail.")
                .small()
                .weak(),
        );
    }
}

fn draw_sessions_section(
    ui: &mut egui::Ui,
    store: &SessionStore,
    requests: &mut SessionRequests,
    queue: &MoveQueue,
    solve_job: &SolveJob,
) {
    ui.separator();
    ui.heading("Saved sessions");
    let path_text = store.path.display().to_string();
    if let Some(error) = &store.load_error {
        ui.colored_label(ERROR_COLOR, error)
            .on_hover_text(&path_text);
    }
    ui.horizontal(|ui| {
        let can_save = !solve_job.is_solving() && queue.is_idle();
        if ui
            .add_enabled(can_save, egui::Button::new("Save current"))
            .on_hover_text(format!(
                "Save the current scramble and solution to the history (max {HISTORY_LIMIT} entries)\n{path_text}"
            ))
            .clicked()
        {
            requests.save_session = true;
        }
        if ui
            .add_enabled(!store.history.is_empty(), egui::Button::new("Clear all"))
            .on_hover_text("Remove every saved session from the history file")
            .clicked()
        {
            requests.clear_history = true;
        }
    });
    if let Some(message) = &store.message {
        if message.is_error {
            ui.colored_label(ERROR_COLOR, &message.text)
                .on_hover_text(&path_text);
        } else {
            ui.label(
                egui::RichText::new(&message.text)
                    .small()
                    .color(egui::Color32::from_rgb(140, 220, 150)),
            )
            .on_hover_text(&path_text);
        }
    }

    if store.history.is_empty() {
        ui.label(
            egui::RichText::new(
                "No saved sessions yet. Save the current scramble or solved cube, then load it later to replay.",
            )
            .small()
            .weak(),
        );
        return;
    }

    for (index, saved) in store.history.sessions.iter().enumerate() {
        ui.horizontal(|ui| {
            if ui
                .small_button("Load")
                .on_hover_text("Restore this scramble, cube state, and saved solution")
                .clicked()
            {
                requests.load_session = Some(index);
            }
            if ui
                .small_button("x")
                .on_hover_text("Remove this entry from the history")
                .clicked()
            {
                requests.delete_session = Some(index);
            }
            ui.label(egui::RichText::new(saved.summary(24)).small())
                .on_hover_text(saved.details());
        });
    }
}

fn phase_accent(solution: &Solution, index: usize) -> egui::Color32 {
    match solution.phase_of(index) {
        Some(phase) if phase.name.contains("Phase 2") => PHASE2_COLOR,
        _ => PHASE1_COLOR,
    }
}

pub(crate) fn format_duration(duration: Duration) -> String {
    let seconds = duration.as_secs_f64();
    if seconds >= 1.0 {
        format!("{seconds:.2} s")
    } else if seconds >= 0.001 {
        format!("{:.2} ms", seconds * 1e3)
    } else {
        format!("{:.0} us", seconds * 1e6)
    }
}
