//! Inspector tabs for the visuals panel: subgroup funnel and heuristic
//! profile (Solution), pruning-table analytics (Tables), state-space
//! neighborhood (Space), and side-by-side solver comparison (Compare).
//!
//! Per-frame analyses are cached in [`InspectorCache`] and keyed on the cube
//! state or solution they were derived from, so scrubbing playback or hovering
//! nodes never rebuilds the tables behind the views.

use std::f32::consts::{FRAC_PI_2, TAU};
use std::time::Duration;

use bevy::prelude::*;
use bevy_egui::egui::{
    self, Align2, Color32, FontId, Layout, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, pos2,
    vec2,
};
use cube_core::{Cube, Move, format_moves};
use cube_solver::{PruningTables, Solution};

use crate::compare::{COMPARE_IDA_MAX_DEPTH, COMPARE_IDA_MAX_NODES, CompareJob, CompareOutcome};
use crate::insights::{
    CORNER_NAMES, CubeMetrics, CycleInfo, EDGE_NAMES, FunnelStage, Heatmap, NeighborhoodGraph,
    SolutionProfile, TableAnalytics, TableId, TableSummary,
};
use crate::playback::{PlaybackRequests, PlaybackState};
use crate::solve::SolverAlgorithm;
use crate::ui::format_duration;
use crate::visuals_ui::{
    EDGE_COLOR, ERROR_COLOR, HIGHLIGHT, TEXT_DIM, TEXT_FAINT, format_count, heuristic_color,
};

const PHASE1_ACCENT: Color32 = Color32::from_rgb(255, 190, 100);
const PHASE2_ACCENT: Color32 = Color32::from_rgb(125, 200, 255);
const SOLVED_ACCENT: Color32 = Color32::from_rgb(120, 220, 150);
const IDA_ACCENT: Color32 = Color32::from_rgb(196, 160, 255);
const CARD_FILL: Color32 = Color32::from_rgb(27, 32, 43);

/// Cached analyses shared by the inspector tabs.
///
/// Each entry stores the input it was computed from and is rebuilt only when
/// that input changes.
#[derive(Resource, Default)]
pub struct InspectorCache {
    neighborhood: Option<(Cube, NeighborhoodGraph)>,
    cycles: Option<(Cube, CycleInfo)>,
    profile: Option<(Cube, Vec<Move>, SolutionProfile)>,
    heatmap: Option<(TableId, Heatmap)>,
    /// Pinned node in the Space tab (`None` shows the center state).
    pub selected_node: Option<usize>,
}

impl InspectorCache {
    fn ensure_neighborhood(&mut self, cube: &Cube) {
        let stale = self
            .neighborhood
            .as_ref()
            .is_none_or(|(cached, _)| cached != cube);
        if stale {
            self.neighborhood = Some((*cube, NeighborhoodGraph::analyze(cube)));
            self.selected_node = None;
        }
    }

    fn ensure_cycles(&mut self, cube: &Cube) {
        let stale = self
            .cycles
            .as_ref()
            .is_none_or(|(cached, _)| cached != cube);
        if stale {
            self.cycles = Some((*cube, CycleInfo::from_cube(cube)));
        }
    }

    fn ensure_profile(&mut self, start: &Cube, solution: &Solution) {
        let stale = self
            .profile
            .as_ref()
            .is_none_or(|(cached_start, cached_moves, _)| {
                cached_start != start || cached_moves.as_slice() != solution.moves.as_slice()
            });
        if stale {
            let profile = SolutionProfile::analyze(start, solution);
            self.profile = Some((*start, solution.moves.clone(), profile));
        }
    }

    fn ensure_heatmap(&mut self, id: TableId) {
        let stale = self
            .heatmap
            .as_ref()
            .is_none_or(|(cached, _)| *cached != id);
        if stale {
            let heatmap = Heatmap::build(id, PruningTables::global());
            self.heatmap = Some((id, heatmap));
        }
    }
}

// ---------------------------------------------------------------------------
// Solution tab: subgroup funnel, heuristic profile, piece cycles
// ---------------------------------------------------------------------------

/// Draw the Solution inspector tab for the cube at the playback cursor.
pub fn draw_solution_tab(
    ui: &mut egui::Ui,
    cube: &Cube,
    playback: &PlaybackState,
    playback_requests: &mut PlaybackRequests,
    cache: &mut InspectorCache,
) {
    let metrics = CubeMetrics::from_cube(cube);
    draw_funnel(ui, &metrics, playback);

    ui.add_space(8.0);
    ui.separator();
    if let Some(session) = playback.session.as_ref() {
        cache.ensure_profile(&session.start_cube, &session.solution);
        let profile = &cache.profile.as_ref().expect("profile ensured").2;
        draw_profile_chart(ui, &session.solution, profile, playback, playback_requests);
    } else {
        ui.strong("Pruning heuristic along the solution");
        ui.label(
            RichText::new(
                "No solution yet. After a solve, this chart shows the pruning heuristic at \
                 every step and where the path enters G1.",
            )
            .small()
            .weak(),
        );
    }

    ui.add_space(8.0);
    ui.separator();
    cache.ensure_cycles(cube);
    let cycles = &cache.cycles.as_ref().expect("cycles ensured").1;
    draw_cycles(ui, cycles);
}

fn draw_funnel(ui: &mut egui::Ui, metrics: &CubeMetrics, playback: &PlaybackState) {
    ui.strong("Subgroup funnel");
    ui.label(
        RichText::new(
            "Phase 1 drives the cube into G1 (corners un-twisted, edges un-flipped, slice \
             edges in place). Phase 2 finishes inside G1 using only G1 moves.",
        )
        .small()
        .weak(),
    );
    ui.add_space(4.0);

    let stage = metrics.stage();
    let width = ui.available_width();
    let row_height = 24.0;
    let gap = 5.0;
    let (response, painter) =
        ui.allocate_painter(vec2(width, row_height * 3.0 + gap * 2.0), Sense::hover());
    let rect = response.rect;

    let bands: [(&str, &str, f32, FunnelStage, Color32); 3] = [
        (
            "All cube states",
            "43.25 quintillion",
            1.0,
            FunnelStage::Phase1,
            PHASE1_ACCENT,
        ),
        (
            "G1 subgroup",
            "19.51 billion",
            0.68,
            FunnelStage::Phase2,
            PHASE2_ACCENT,
        ),
        (
            "Solved",
            "1 state",
            0.38,
            FunnelStage::Solved,
            SOLVED_ACCENT,
        ),
    ];

    for (index, (label, count, fraction, band_stage, accent)) in bands.iter().enumerate() {
        let top = rect.top() + index as f32 * (row_height + gap);
        let bar_width = (rect.width() * fraction).clamp(140.0, rect.width());
        let left = rect.center().x - bar_width * 0.5;
        let bar = Rect::from_min_max(pos2(left, top), pos2(left + bar_width, top + row_height));
        let active = *band_stage == stage;
        let fill = if active {
            with_alpha(*accent, 54)
        } else {
            Color32::from_rgb(32, 38, 51)
        };
        let border = if active {
            *accent
        } else {
            Color32::from_rgb(54, 62, 80)
        };
        painter.rect_filled(bar, 4.0, fill);
        painter.rect_stroke(bar, 4.0, Stroke::new(1.2_f32, border), StrokeKind::Inside);

        let label_x = if active {
            painter.circle_filled(pos2(bar.left() + 10.0, bar.center().y), 3.0, *accent);
            bar.left() + 18.0
        } else {
            bar.left() + 9.0
        };
        let label_color = if active {
            Color32::from_rgb(242, 246, 252)
        } else {
            TEXT_DIM
        };
        painter.text(
            pos2(label_x, bar.center().y),
            Align2::LEFT_CENTER,
            *label,
            FontId::proportional(11.0),
            label_color,
        );
        painter.text(
            pos2(bar.right() - 8.0, bar.center().y),
            Align2::RIGHT_CENTER,
            *count,
            FontId::monospace(8.5),
            if active { *accent } else { TEXT_FAINT },
        );
    }

    ui.add_space(4.0);
    let (stage_color, title, detail) = match stage {
        FunnelStage::Phase1 => (
            PHASE1_ACCENT,
            "Current state: outside G1 (phase 1)",
            format!("h1 = {} — lower bound on moves to reach G1", metrics.h1),
        ),
        FunnelStage::Phase2 => (
            PHASE2_ACCENT,
            "Current state: inside G1 (phase 2)",
            format!(
                "h2 = {} — lower bound on moves to solved",
                metrics.h2.unwrap_or(0)
            ),
        ),
        FunnelStage::Solved => (SOLVED_ACCENT, "Current state: solved", "h = 0".to_owned()),
    };
    ui.colored_label(stage_color, RichText::new(title).strong());
    ui.label(RichText::new(detail).small().weak());

    if let Some(session) = playback.session.as_ref() {
        let len = session.solution.len();
        let cursor = playback.cursor.min(len);
        ui.label(
            RichText::new(format!(
                "Playback: step {cursor} / {len} of the {} solution",
                session.algorithm_label
            ))
            .small()
            .weak(),
        );
    }
}

/// Screen position of one profile point inside `plot`.
fn profile_point_pos(
    plot: Rect,
    step: usize,
    last_step: usize,
    heuristic: u8,
    max_heuristic: u8,
) -> Pos2 {
    let t = if last_step == 0 {
        0.0
    } else {
        (step as f32 / last_step as f32).clamp(0.0, 1.0)
    };
    let height = (f32::from(heuristic) / f32::from(max_heuristic.max(1))).clamp(0.0, 1.0);
    pos2(
        plot.left() + plot.width() * t,
        plot.bottom() - plot.height() * height,
    )
}

fn draw_profile_chart(
    ui: &mut egui::Ui,
    solution: &Solution,
    profile: &SolutionProfile,
    playback: &PlaybackState,
    requests: &mut PlaybackRequests,
) {
    let len = solution.len();
    ui.strong("Pruning heuristic along the solution");
    let g1_text = match profile.first_g1_step {
        Some(step) => format!("G1 at step {step}"),
        None => "G1 never reached".to_owned(),
    };
    ui.label(
        RichText::new(format!(
            "{len} moves · {g1_text} · max h {}",
            profile.max_heuristic
        ))
        .small()
        .weak(),
    );
    if len == 0 {
        ui.label(
            RichText::new("The cube is already solved (0 moves).")
                .small()
                .weak(),
        );
        return;
    }

    let cursor = playback.cursor.min(len);
    let max_h = profile.max_heuristic.max(1);
    let (response, painter) =
        ui.allocate_painter(vec2(ui.available_width(), 148.0), Sense::click());
    let rect = response.rect;
    let plot = Rect::from_min_max(
        pos2(rect.left() + 22.0, rect.top() + 8.0),
        pos2(rect.right() - 6.0, rect.bottom() - 18.0),
    );
    let x_of = |step: usize| plot.left() + plot.width() * (step as f32 / len as f32);

    let hovered = response.hover_pos().and_then(|pointer| {
        if pointer.y < rect.top() - 2.0 || pointer.y > rect.bottom() + 2.0 {
            return None;
        }
        if pointer.x < plot.left() - 8.0 || pointer.x > plot.right() + 8.0 {
            return None;
        }
        let t = ((pointer.x - plot.left()) / plot.width()).clamp(0.0, 1.0);
        Some((t * len as f32).round() as usize)
    });

    // Phase bands: amber before G1 is reached, blue afterwards.
    let first_g1 = profile.first_g1_step.unwrap_or(len + 1);
    let split = first_g1.min(len);
    if split > 0 {
        let band = Rect::from_min_max(plot.min, pos2(x_of(split), plot.bottom()));
        painter.rect_filled(band, 0.0, with_alpha(PHASE1_ACCENT, 18));
    }
    if first_g1 <= len {
        let band = Rect::from_min_max(pos2(x_of(split), plot.top()), plot.max);
        painter.rect_filled(band, 0.0, with_alpha(PHASE2_ACCENT, 22));
    }

    // Horizontal heuristic grid with integer labels.
    let label_every = if max_h <= 13 { 1 } else { 2 };
    for value in 0..=max_h {
        let y = plot.bottom() - plot.height() * f32::from(value) / f32::from(max_h);
        let line_color = if value == 0 || value == max_h {
            EDGE_COLOR
        } else {
            Color32::from_rgb(36, 42, 55)
        };
        painter.line_segment(
            [pos2(plot.left(), y), pos2(plot.right(), y)],
            Stroke::new(1.0_f32, line_color),
        );
        if value % label_every == 0 {
            painter.text(
                pos2(plot.left() - 4.0, y),
                Align2::RIGHT_CENTER,
                value.to_string(),
                FontId::monospace(8.5),
                TEXT_FAINT,
            );
        }
    }

    // Step axis.
    let x_tick = if len <= 10 {
        1
    } else if len <= 30 {
        5
    } else {
        10
    };
    let end_label = !len.is_multiple_of(x_tick);
    for step in (0..=len).step_by(x_tick) {
        // Leave room for the right-aligned final-step label.
        if end_label && (len - step) * 2 < x_tick {
            continue;
        }
        painter.text(
            pos2(x_of(step), plot.bottom() + 4.0),
            Align2::CENTER_TOP,
            step.to_string(),
            FontId::monospace(8.0),
            TEXT_DIM,
        );
    }
    if end_label {
        painter.text(
            pos2(x_of(len), plot.bottom() + 4.0),
            Align2::RIGHT_TOP,
            len.to_string(),
            FontId::monospace(8.0),
            TEXT_DIM,
        );
    }

    // Dashed boundary where the path first enters G1.
    if let Some(g1_step) = profile.first_g1_step
        && g1_step > 0
        && g1_step <= len
    {
        let x = x_of(g1_step);
        let dashes = egui::Shape::dashed_line(
            &[pos2(x, plot.top()), pos2(x, plot.bottom())],
            Stroke::new(1.2_f32, with_alpha(PHASE2_ACCENT, 200)),
            4.0,
            3.0,
        );
        for shape in dashes {
            painter.add(shape);
        }
        if g1_step < len {
            painter.text(
                pos2(x + 4.0, plot.top() + 1.0),
                Align2::LEFT_TOP,
                "G1",
                FontId::proportional(9.0),
                PHASE2_ACCENT,
            );
        }
    }

    // Segments are colored by the phase they belong to.
    for step in 0..len {
        let from = profile_point_pos(plot, step, len, profile.points[step].heuristic, max_h);
        let to = profile_point_pos(
            plot,
            step + 1,
            len,
            profile.points[step + 1].heuristic,
            max_h,
        );
        let color = if profile.points[step].in_g1 {
            with_alpha(PHASE2_ACCENT, 210)
        } else {
            with_alpha(PHASE1_ACCENT, 210)
        };
        painter.line_segment([from, to], Stroke::new(1.8_f32, color));
    }

    // Playback cursor line behind the points.
    let cursor_x = x_of(cursor);
    painter.line_segment(
        [pos2(cursor_x, plot.top()), pos2(cursor_x, plot.bottom())],
        Stroke::new(1.0_f32, with_alpha(HIGHLIGHT, 105)),
    );

    for (step, point) in profile.points.iter().enumerate() {
        let pos = profile_point_pos(plot, step, len, point.heuristic, max_h);
        let color = heuristic_color(point.heuristic, max_h);
        let radius = if step == cursor { 4.4 } else { 2.6 };
        painter.circle_filled(pos, radius, color);
        if step == cursor {
            painter.circle_stroke(pos, radius + 0.8, Stroke::new(1.6_f32, HIGHLIGHT));
        }
        if hovered == Some(step) {
            painter.circle_stroke(pos, 5.4, Stroke::new(1.2_f32, HIGHLIGHT));
        }
    }

    let response = if let Some(step) = hovered {
        response.on_hover_ui_at_pointer(|ui| {
            let point = profile.points[step];
            ui.label(RichText::new(format!("Step {step} of {len}")).strong());
            let move_text = if step == 0 {
                "scrambled state".to_owned()
            } else {
                format!("after move {} ({})", step, solution.moves[step - 1])
            };
            ui.label(move_text);
            ui.label(format!(
                "h = {} · {}",
                point.heuristic,
                if point.in_g1 {
                    "inside G1"
                } else {
                    "outside G1"
                }
            ));
            if !playback.playing {
                ui.label(RichText::new("Click to jump here").small().weak());
            }
        })
    } else {
        response
    };
    if response.clicked()
        && !playback.playing
        && let Some(step) = hovered
    {
        requests.jump_to = Some(step);
    }

    ui.horizontal_wrapped(|ui| {
        ui.colored_label(PHASE1_ACCENT, "■");
        ui.label(RichText::new("phase 1").small().weak());
        ui.colored_label(PHASE2_ACCENT, "■");
        ui.label(RichText::new("phase 2 (G1)").small().weak());
        ui.colored_label(HIGHLIGHT, "○");
        ui.label(RichText::new("cursor · dot color = h").small().weak());
    });
}

struct CyclePalette {
    fill: Color32,
    text: Color32,
}

#[allow(clippy::too_many_arguments)]
fn draw_cycle_group(
    ui: &mut egui::Ui,
    title: &str,
    cycles: &[Vec<usize>],
    names: &[&str],
    total: usize,
    orientation_label: &str,
    orientation_errors: usize,
    palette: &CyclePalette,
) {
    let nontrivial: Vec<&Vec<usize>> = cycles.iter().filter(|cycle| cycle.len() > 1).collect();
    let moved: usize = nontrivial.iter().map(|cycle| cycle.len()).sum();
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).strong().small());
        ui.label(
            RichText::new(format!(
                "{} moved · {} fixed · {orientation_errors} {orientation_label}",
                moved,
                total - moved
            ))
            .small()
            .weak(),
        );
    });
    if nontrivial.is_empty() {
        ui.label(
            RichText::new("all pieces are in their home positions")
                .small()
                .weak(),
        );
        return;
    }
    ui.horizontal_wrapped(|ui| {
        for cycle in nontrivial {
            let text = cycle
                .iter()
                .map(|&index| names[index])
                .collect::<Vec<_>>()
                .join("→");
            egui::Frame::new()
                .fill(palette.fill)
                .corner_radius(3)
                .inner_margin(egui::Margin::symmetric(5, 2))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(text)
                            .monospace()
                            .size(10.5)
                            .color(palette.text),
                    );
                });
        }
    });
}

fn draw_cycles(ui: &mut egui::Ui, cycles: &CycleInfo) {
    ui.strong("Piece cycles (current state)");
    ui.label(
        RichText::new("Permutation cycles and orientation errors of the corners and edges.")
            .small()
            .weak(),
    );
    ui.add_space(3.0);
    let corners = CyclePalette {
        fill: Color32::from_rgb(78, 58, 30),
        text: Color32::from_rgb(255, 214, 150),
    };
    draw_cycle_group(
        ui,
        "Corners",
        &cycles.corner_cycles,
        &CORNER_NAMES,
        8,
        "twisted",
        cycles.twisted_corners,
        &corners,
    );
    ui.add_space(4.0);
    let edges = CyclePalette {
        fill: Color32::from_rgb(30, 56, 82),
        text: Color32::from_rgb(160, 214, 255),
    };
    draw_cycle_group(
        ui,
        "Edges",
        &cycles.edge_cycles,
        &EDGE_NAMES,
        12,
        "flipped",
        cycles.flipped_edges,
        &edges,
    );
}

// ---------------------------------------------------------------------------
// Tables tab: pruning-table statistics, histogram, distance heatmap
// ---------------------------------------------------------------------------

/// Draw the pruning-table inspector tab.
pub fn draw_tables_tab(
    ui: &mut egui::Ui,
    selected: &mut TableId,
    cube: &Cube,
    cache: &mut InspectorCache,
) {
    let analytics = TableAnalytics::global();
    ui.strong("Pruning tables");
    ui.label(
        RichText::new(format!(
            "Six packed lookups · {} states · {:.2} MB total",
            format_count(analytics.total_states),
            analytics.total_bytes as f64 / 1_000_000.0
        ))
        .small()
        .weak(),
    );
    ui.add_space(4.0);

    ui.horizontal_wrapped(|ui| {
        for id in TableId::ALL {
            let response = ui
                .selectable_label(*selected == id, id.short_name())
                .on_hover_text(format!("{} · {}", id.name(), id.phase()));
            if response.clicked() {
                *selected = id;
            }
        }
    });
    ui.add_space(4.0);

    let id = *selected;
    let summary = analytics.summary(id);
    let phase_color = match id {
        TableId::TwistSlice | TableId::FlipSlice | TableId::TwistFlip => PHASE1_ACCENT,
        TableId::CornerPerm => IDA_ACCENT,
        TableId::Phase2CornerSlice | TableId::Phase2UdEdgeSlice => PHASE2_ACCENT,
    };

    egui::Frame::new()
        .fill(CARD_FILL)
        .corner_radius(4)
        .inner_margin(8.0)
        .show(ui, |ui| {
            ui.label(RichText::new(id.phase()).small().color(phase_color));
            ui.add_space(2.0);
            egui::Grid::new("table_summary_grid")
                .num_columns(4)
                .spacing([10.0, 3.0])
                .show(ui, |ui| {
                    stat_cell(
                        ui,
                        "Size",
                        &format!(
                            "{} × {}",
                            format_count(summary.rows as u64),
                            format_count(summary.cols as u64)
                        ),
                    );
                    stat_cell(ui, "States", &format_count(summary.states as u64));
                    ui.end_row();
                    stat_cell(
                        ui,
                        "Max / mean",
                        &format!("{} / {:.2}", summary.max_distance, summary.mean_distance),
                    );
                    stat_cell(
                        ui,
                        "Memory",
                        &format!(
                            "{} · {}-bit",
                            format_bytes(summary.memory_bytes),
                            summary.bits_per_entry
                        ),
                    );
                    ui.end_row();
                });
        });

    let tables = PruningTables::global();
    let current = id.coordinates(cube);
    let current_distance = current.map(|(row, col)| id.distance(tables, row, col));
    ui.add_space(3.0);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Current cube:").small().weak());
        match (current, current_distance) {
            (Some((row, col)), Some(distance)) => {
                let coordinate = if id == TableId::CornerPerm {
                    format!("corner index {}", format_count(row as u64))
                } else {
                    format!(
                        "{} {} · {} {}",
                        id.row_label(),
                        format_count(row as u64),
                        id.col_label(),
                        format_count(col as u64)
                    )
                };
                ui.label(
                    RichText::new(format!("{coordinate} → h = {distance}"))
                        .small()
                        .monospace(),
                );
            }
            _ => {
                ui.label(
                    RichText::new("outside G1, so this phase-2 table is undefined")
                        .small()
                        .weak(),
                );
            }
        }
    });

    ui.add_space(6.0);
    ui.strong("Distance distribution");
    ui.label(
        RichText::new(format!(
            "{} states by stored distance 0–{}",
            format_count(summary.states as u64),
            summary.max_distance
        ))
        .small()
        .weak(),
    );
    draw_table_histogram(ui, summary, current_distance);

    ui.add_space(6.0);
    ui.strong("Distance map");
    let caption = if summary.cols == 1 {
        "Mean distance across state indices, scaled from dark (low) to hot (high). \
         White ring marks the current cube."
            .to_owned()
    } else {
        format!(
            "Rows ↓ {} ({}) · cols → {} ({}). Mean distance per cell, scaled from dark (low) \
             to hot (high); white ring marks the current cube.",
            id.row_label(),
            format_count(summary.rows as u64),
            id.col_label(),
            format_count(summary.cols as u64)
        )
    };
    ui.label(RichText::new(caption).small().weak());
    cache.ensure_heatmap(id);
    let heatmap = &cache.heatmap.as_ref().expect("heatmap ensured").1;
    draw_heatmap(ui, heatmap, current, id);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("{:.1}", heatmap.min_value))
                .small()
                .monospace()
                .weak(),
        );
        let (response, painter) = ui.allocate_painter(vec2(84.0, 8.0), Sense::hover());
        let rect = response.rect;
        let segments = 42;
        for index in 0..segments {
            let t = index as f32 / (segments - 1) as f32;
            let left = rect.left() + rect.width() * index as f32 / segments as f32;
            let right = rect.left() + rect.width() * (index + 1) as f32 / segments as f32;
            painter.rect_filled(
                Rect::from_min_max(pos2(left, rect.top()), pos2(right, rect.bottom())),
                0.0,
                heat_color(t),
            );
        }
        ui.label(
            RichText::new(format!("{:.1} · mean cell distance", heatmap.max_value))
                .small()
                .monospace()
                .weak(),
        );
    });
}

fn stat_cell(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.label(RichText::new(label).small().weak());
    ui.label(RichText::new(value).small().monospace());
}

fn draw_table_histogram(ui: &mut egui::Ui, summary: &TableSummary, current_distance: Option<u8>) {
    let max_distance = usize::from(summary.max_distance);
    let bars = max_distance + 1;
    let (response, painter) =
        ui.allocate_painter(vec2(ui.available_width(), 104.0), Sense::hover());
    let rect = response.rect;
    let plot = Rect::from_min_max(
        pos2(rect.left() + 3.0, rect.top() + 15.0),
        pos2(rect.right() - 3.0, rect.bottom() - 17.0),
    );
    let slot = plot.width() / bars as f32;
    let max_count = summary.histogram.iter().copied().max().unwrap_or(1).max(1) as f32;

    painter.line_segment(
        [
            pos2(plot.left(), plot.bottom()),
            pos2(plot.right(), plot.bottom()),
        ],
        Stroke::new(1.0_f32, EDGE_COLOR),
    );

    for distance in 0..bars {
        let count = summary.histogram[distance];
        let center_x = plot.left() + (distance as f32 + 0.5) * slot;
        let is_current = current_distance == Some(distance as u8);
        if count > 0 {
            let height = (plot.height() * (count as f32 / max_count)).max(1.5);
            let bar_width = (slot * 0.7).clamp(1.5, 24.0);
            let bar = Rect::from_min_max(
                pos2(center_x - bar_width * 0.5, plot.bottom() - height),
                pos2(center_x + bar_width * 0.5, plot.bottom()),
            );
            let color = heuristic_color(distance as u8, summary.max_distance);
            let fill = if is_current {
                color
            } else {
                with_alpha(color, 175)
            };
            painter.rect_filled(bar, 1.5, fill);
            if is_current {
                painter.rect_stroke(
                    bar.expand(1.2),
                    2.0,
                    Stroke::new(1.4_f32, HIGHLIGHT),
                    StrokeKind::Outside,
                );
            }
            painter.text(
                pos2(center_x, bar.top() - 2.0),
                Align2::CENTER_BOTTOM,
                compact_count(count as u64),
                FontId::monospace(7.5),
                if is_current { HIGHLIGHT } else { TEXT_FAINT },
            );
        }
        painter.text(
            pos2(center_x, plot.bottom() + 3.0),
            Align2::CENTER_TOP,
            distance.to_string(),
            FontId::monospace(8.5),
            if is_current { HIGHLIGHT } else { TEXT_DIM },
        );
    }

    let hovered = response.hover_pos().and_then(|pointer| {
        if pointer.y < rect.top() || pointer.y > rect.bottom() {
            return None;
        }
        if pointer.x < plot.left() || pointer.x > plot.right() {
            return None;
        }
        let index = ((pointer.x - plot.left()) / slot).floor() as usize;
        (index < bars).then_some(index)
    });
    if let Some(distance) = hovered {
        let count = summary.histogram[distance];
        let percent = count as f64 * 100.0 / summary.states as f64;
        let _ = response.on_hover_ui_at_pointer(|ui| {
            ui.label(RichText::new(format!("Distance {distance}")).strong());
            ui.label(format!(
                "{} states ({percent:.2}%)",
                format_count(count as u64)
            ));
        });
    }
}

fn draw_heatmap(
    ui: &mut egui::Ui,
    heatmap: &Heatmap,
    current: Option<(usize, usize)>,
    id: TableId,
) {
    let height = if heatmap.one_dimensional { 58.0 } else { 132.0 };
    let (response, painter) =
        ui.allocate_painter(vec2(ui.available_width(), height), Sense::hover());
    let rect = response.rect;
    let cell_w = rect.width() / heatmap.cols as f32;
    let cell_h = rect.height() / heatmap.rows as f32;

    for row in 0..heatmap.rows {
        let top = rect.top() + row as f32 * cell_h;
        let bottom = rect.top() + (row + 1) as f32 * cell_h;
        for col in 0..heatmap.cols {
            let left = rect.left() + col as f32 * cell_w;
            let right = rect.left() + (col + 1) as f32 * cell_w;
            let value = heatmap.value(col, row);
            let color = heat_color(heatmap.intensity(value));
            painter.rect_filled(
                Rect::from_min_max(pos2(left, top), pos2(right, bottom)),
                0.0,
                color,
            );
        }
    }
    painter.rect_stroke(
        rect.expand(0.5),
        1.0,
        Stroke::new(1.0_f32, EDGE_COLOR),
        StrokeKind::Outside,
    );

    let hovered_cell = response.hover_pos().and_then(|pointer| {
        if !rect.contains(pointer) {
            return None;
        }
        let col = (((pointer.x - rect.left()) / cell_w).floor() as usize).min(heatmap.cols - 1);
        let row = (((pointer.y - rect.top()) / cell_h).floor() as usize).min(heatmap.rows - 1);
        Some((col, row))
    });
    if let Some((col, row)) = hovered_cell {
        let left = rect.left() + col as f32 * cell_w;
        let top = rect.top() + row as f32 * cell_h;
        let cell = Rect::from_min_max(pos2(left, top), pos2(left + cell_w, top + cell_h));
        painter.rect_stroke(
            cell.expand(0.5),
            0.0,
            Stroke::new(1.0_f32, HIGHLIGHT),
            StrokeKind::Outside,
        );
    }
    if let Some((col, row)) = hovered_cell {
        response.on_hover_ui_at_pointer(|ui| {
            ui.label(
                RichText::new(format!("Mean distance {:.2}", heatmap.value(col, row))).strong(),
            );
            if heatmap.one_dimensional {
                let (start, end) = heatmap.col_range(col);
                ui.label(format!(
                    "state indices {}–{}",
                    format_count(start as u64),
                    format_count((end - 1) as u64)
                ));
            } else {
                let (row_start, row_end) = heatmap.row_range(row);
                let (col_start, col_end) = heatmap.col_range(col);
                ui.label(format!(
                    "{} {}–{} · {} {}–{}",
                    id.row_label(),
                    format_count(row_start as u64),
                    format_count((row_end - 1) as u64),
                    id.col_label(),
                    format_count(col_start as u64),
                    format_count((col_end - 1) as u64)
                ));
            }
        });
    }

    if let Some((row, col)) = current {
        let (col_cell, row_cell) = heatmap.cell_for(row, col);
        let left = rect.left() + col_cell as f32 * cell_w;
        let top = rect.top() + row_cell as f32 * cell_h;
        let cell = Rect::from_min_max(pos2(left, top), pos2(left + cell_w, top + cell_h));
        let ring = if cell.width() < 9.0 || cell.height() < 9.0 {
            cell.expand(1.5)
        } else {
            cell
        };
        painter.rect_stroke(
            ring,
            1.0,
            Stroke::new(1.6_f32, HIGHLIGHT),
            StrokeKind::Outside,
        );
        painter.circle_filled(cell.center(), 1.6, HIGHLIGHT);
    }
}

/// Sequential color ramp for mean distances: dark navy near the goal through
/// blue and teal to amber and hot red-orange.
fn heat_color(t: f32) -> Color32 {
    const STOPS: [(f32, (u8, u8, u8)); 5] = [
        (0.0, (24, 32, 50)),
        (0.28, (38, 80, 138)),
        (0.52, (52, 160, 154)),
        (0.76, (238, 190, 84)),
        (1.0, (250, 108, 86)),
    ];
    let t = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    for pair in STOPS.windows(2) {
        let (t0, c0) = pair[0];
        let (t1, c1) = pair[1];
        if t <= t1 {
            let local = if (t1 - t0).abs() < f32::EPSILON {
                0.0
            } else {
                (t - t0) / (t1 - t0)
            };
            let mix = |a: u8, b: u8| {
                (f32::from(a) + (f32::from(b) - f32::from(a)) * local)
                    .round()
                    .clamp(0.0, 255.0) as u8
            };
            return Color32::from_rgb(mix(c0.0, c1.0), mix(c0.1, c1.1), mix(c0.2, c1.2));
        }
    }
    Color32::from_rgb(STOPS[4].1.0, STOPS[4].1.1, STOPS[4].1.2)
}

// ---------------------------------------------------------------------------
// Space tab: radial neighborhood graph
// ---------------------------------------------------------------------------

/// Draw the state-space neighborhood tab.
pub fn draw_space_tab(ui: &mut egui::Ui, cube: &Cube, cache: &mut InspectorCache) {
    cache.ensure_neighborhood(cube);
    ui.strong("State-space neighborhood");
    ui.label(
        RichText::new(
            "Canonical move tree around the current state. Inner ring: 18 face turns. \
             Outer ring: every allowed second turn. Dot color: pruning heuristic; \
             blue ring: state lies in G1.",
        )
        .small()
        .weak(),
    );
    ui.add_space(3.0);

    {
        let graph = &cache.neighborhood.as_ref().expect("neighborhood ensured").1;
        ui.label(
            RichText::new(format!(
                "Distinct states by exact distance — d0 {} · d1 {} · d2 {} · d3 {}",
                format_count(graph.counts[0]),
                format_count(graph.counts[1]),
                format_count(graph.counts[2]),
                format_count(graph.counts[3]),
            ))
            .small()
            .monospace()
            .weak(),
        );
    }
    ui.add_space(2.0);

    let (hovered, clicked) = {
        let graph = &cache.neighborhood.as_ref().expect("neighborhood ensured").1;
        draw_space_canvas(ui, graph, cache.selected_node)
    };
    if clicked {
        cache.selected_node = match hovered {
            Some(index) if cache.selected_node == Some(index) => None,
            other => other,
        };
    }
    let focus = hovered.or(cache.selected_node);
    let graph = &cache.neighborhood.as_ref().expect("neighborhood ensured").1;
    let index = focus.unwrap_or(0);
    let node = &graph.nodes[index];
    let path = graph.path_to(index);
    let path_text = if path.is_empty() {
        "center state".to_owned()
    } else {
        format_moves(&path)
    };
    let state_text = if node.in_g1 {
        if node.heuristic == 0 {
            "solved · h = 0".to_owned()
        } else {
            format!("inside G1 · h2 = {}", node.heuristic)
        }
    } else {
        format!("outside G1 · h1 = {}", node.heuristic)
    };
    let max_h = graph.max_heuristic.max(1);

    egui::Frame::new()
        .fill(CARD_FILL)
        .corner_radius(4)
        .inner_margin(8.0)
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("Depth {}", node.depth))
                        .small()
                        .weak(),
                );
                ui.label(RichText::new(path_text).monospace().strong());
            });
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(heuristic_color(node.heuristic, max_h), "●");
                ui.label(RichText::new(state_text).small());
                ui.label(
                    RichText::new("· hover to inspect, click to pin, click the center to clear")
                        .small()
                        .weak(),
                );
            });
        });

    ui.add_space(4.0);
    ui.horizontal(|ui| {
        draw_heuristic_scale(ui, graph.max_heuristic, 86.0);
        ui.colored_label(PHASE2_ACCENT, "○");
        ui.label(RichText::new("inside G1").small().weak());
    });
}

/// Deterministic radial layout: the center, 18 depth-1 nodes on the inner
/// ring, and every depth-2 child fanned out on the outer ring around its
/// parent's angle.
fn radial_positions(
    graph: &NeighborhoodGraph,
    center: Pos2,
    inner_radius: f32,
    outer_radius: f32,
) -> Vec<Pos2> {
    let mut positions = vec![center; graph.nodes.len()];
    let primary = &graph.nodes[0].children;
    let sectors = primary.len().max(1);
    let sector_angle = TAU / sectors as f32;
    for (sector, &index) in primary.iter().enumerate() {
        let angle = -FRAC_PI_2 + (sector as f32 + 0.5) * sector_angle;
        positions[index] = center + vec2(angle.cos() * inner_radius, angle.sin() * inner_radius);
    }
    for &index in primary {
        let siblings = &graph.nodes[index].children;
        if siblings.is_empty() {
            continue;
        }
        let offset = positions[index] - center;
        let parent_angle = offset.y.atan2(offset.x);
        let span = sector_angle * 0.82;
        let count = siblings.len() as f32;
        for (slot, &child) in siblings.iter().enumerate() {
            let fraction = (slot as f32 + 0.5) / count - 0.5;
            let angle = parent_angle + fraction * span;
            positions[child] =
                center + vec2(angle.cos() * outer_radius, angle.sin() * outer_radius);
        }
    }
    positions
}

/// Draw the radial neighborhood and return `(hovered node, clicked)`.
fn draw_space_canvas(
    ui: &mut egui::Ui,
    graph: &NeighborhoodGraph,
    selected: Option<usize>,
) -> (Option<usize>, bool) {
    let width = ui.available_width();
    let height = 292.0_f32.min(width);
    let (response, painter) = ui.allocate_painter(vec2(width, height), Sense::click());
    let rect = response.rect;
    let center = rect.center();
    let outer = (width.min(height) * 0.5 - 26.0).max(40.0);
    let inner = outer * 0.45;
    let positions = radial_positions(graph, center, inner, outer);
    let max_h = graph.max_heuristic.max(1);

    painter.circle_stroke(
        center,
        inner,
        Stroke::new(1.0_f32, Color32::from_rgb(43, 50, 66)),
    );
    painter.circle_stroke(
        center,
        outer,
        Stroke::new(1.0_f32, Color32::from_rgb(36, 42, 56)),
    );

    let pointer = response.hover_pos();
    let hovered = pointer.and_then(|pointer| {
        let mut best: Option<(usize, f32)> = None;
        for (index, &pos) in positions.iter().enumerate() {
            let threshold = match graph.nodes[index].depth {
                0 => 11.0,
                1 => 10.0,
                _ => 6.5,
            };
            let distance = pos.distance(pointer);
            if distance <= threshold
                && best.is_none_or(|(_, best_distance)| distance < best_distance)
            {
                best = Some((index, distance));
            }
        }
        best.map(|(index, _)| index)
    });
    let focus = hovered.or(selected);

    // Dim edges for the whole tree, then bright edges along the focus path.
    for &first in &graph.nodes[0].children {
        painter.line_segment(
            [center, positions[first]],
            Stroke::new(1.0_f32, Color32::from_rgb(50, 58, 76)),
        );
        for &child in &graph.nodes[first].children {
            painter.line_segment(
                [positions[first], positions[child]],
                Stroke::new(1.0_f32, Color32::from_rgb(36, 43, 58)),
            );
        }
    }
    if let Some(focus) = focus {
        let mut current = focus;
        while let Some(parent) = graph.nodes[current].parent {
            painter.line_segment(
                [positions[parent], positions[current]],
                Stroke::new(1.8_f32, with_alpha(HIGHLIGHT, 215)),
            );
            current = parent;
        }
    }

    // Outer ring first so inner nodes stay on top.
    for (index, node) in graph.nodes.iter().enumerate().skip(1).rev() {
        let pos = positions[index];
        let color = heuristic_color(node.heuristic, max_h);
        let radius = if node.depth == 1 { 4.0 } else { 2.2 };
        if focus == Some(index) {
            painter.circle_filled(pos, radius + 3.6, with_alpha(HIGHLIGHT, 44));
        }
        painter.circle_filled(pos, radius, color);
        if node.in_g1 {
            painter.circle_stroke(
                pos,
                radius + 1.2,
                Stroke::new(0.9_f32, with_alpha(PHASE2_ACCENT, 230)),
            );
        }
        if hovered == Some(index) {
            painter.circle_stroke(pos, radius + 3.8, Stroke::new(1.4_f32, HIGHLIGHT));
        } else if selected == Some(index) {
            painter.circle_stroke(
                pos,
                radius + 3.2,
                Stroke::new(1.2_f32, with_alpha(HIGHLIGHT, 195)),
            );
        }
    }

    if focus == Some(0) {
        painter.circle_filled(center, 14.5, with_alpha(HIGHLIGHT, 40));
    }
    painter.circle_filled(center, 7.5, heuristic_color(graph.root.heuristic(), max_h));
    painter.circle_stroke(center, 7.5, Stroke::new(1.6_f32, HIGHLIGHT));
    if graph.root.in_g1 {
        painter.circle_stroke(center, 9.8, Stroke::new(1.0_f32, PHASE2_ACCENT));
    }

    painter.text(
        pos2(rect.left() + 3.0, rect.top() + 1.0),
        Align2::LEFT_TOP,
        "1 move",
        FontId::proportional(8.5),
        TEXT_FAINT,
    );
    painter.text(
        pos2(rect.left() + 3.0, rect.bottom() - 1.0),
        Align2::LEFT_BOTTOM,
        "2 moves",
        FontId::proportional(8.5),
        TEXT_FAINT,
    );

    (hovered, response.clicked())
}

fn draw_heuristic_scale(ui: &mut egui::Ui, max_heuristic: u8, width: f32) {
    ui.label(RichText::new("h 0").small().monospace().weak());
    let (response, painter) = ui.allocate_painter(vec2(width, 8.0), Sense::hover());
    let rect = response.rect;
    let segments = 40;
    for index in 0..segments {
        let t = index as f32 / (segments - 1) as f32;
        let value = (t * f32::from(max_heuristic)).round() as u8;
        let left = rect.left() + rect.width() * index as f32 / segments as f32;
        let right = rect.left() + rect.width() * (index + 1) as f32 / segments as f32;
        painter.rect_filled(
            Rect::from_min_max(pos2(left, rect.top()), pos2(right, rect.bottom())),
            0.0,
            heuristic_color(value, max_heuristic.max(1)),
        );
    }
    ui.label(
        RichText::new(max_heuristic.to_string())
            .small()
            .monospace()
            .weak(),
    );
}

// ---------------------------------------------------------------------------
// Compare tab: side-by-side solver benchmark on the current cube
// ---------------------------------------------------------------------------

/// Draw the algorithm-comparison tab.
pub fn draw_compare_tab(ui: &mut egui::Ui, cube: &Cube, compare_job: &mut CompareJob) {
    ui.strong("Algorithm comparison");
    ui.label(
        RichText::new(
            "Runs all three solvers back to back on the current state. The pruning tables \
             and near-solved ball are built before timing starts.",
        )
        .small()
        .weak(),
    );
    ui.add_space(2.0);

    let metrics = CubeMetrics::from_cube(cube);
    let (stage_color, stage_text) = match metrics.stage() {
        FunnelStage::Phase1 => (PHASE1_ACCENT, format!("outside G1 · h1 = {}", metrics.h1)),
        FunnelStage::Phase2 => (
            PHASE2_ACCENT,
            format!("inside G1 · h2 = {}", metrics.h2.unwrap_or(0)),
        ),
        FunnelStage::Solved => (SOLVED_ACCENT, "solved".to_owned()),
    };
    ui.horizontal(|ui| {
        ui.label(RichText::new("Current state:").small().weak());
        ui.colored_label(stage_color, RichText::new(stage_text).small().monospace());
    });

    let stale = compare_job.cube.is_some() && compare_job.is_stale(cube);
    ui.horizontal(|ui| {
        let label = if compare_job.running {
            "Running..."
        } else if compare_job.cube.is_none() {
            "Run comparison"
        } else {
            "Run again"
        };
        if ui
            .add_enabled(!compare_job.running, egui::Button::new(label))
            .clicked()
        {
            compare_job.begin(*cube);
        }
        if compare_job.running {
            ui.add(egui::Spinner::new());
            ui.label(
                RichText::new(format!("{:.1} s", compare_job.elapsed().as_secs_f32()))
                    .small()
                    .monospace(),
            );
        }
    });
    if stale {
        let note = if compare_job.running {
            "Cube changed while the comparison is running; results below are for the state \
             when it started."
        } else {
            "Cube changed since this run; results below are for the previous state. Press \
             Run again to refresh."
        };
        ui.colored_label(PHASE1_ACCENT, RichText::new(note).small());
    }
    ui.add_space(4.0);

    if compare_job.cube.is_none() && !compare_job.running {
        ui.label(
            RichText::new(
                "No comparison yet. Press Run comparison to time two-phase, bidirectional, \
                 and IDA* on this cube.",
            )
            .small()
            .weak(),
        );
        draw_compare_footnote(ui);
        return;
    }

    // Speed ratios only compare solvers that actually found a solution;
    // an IDA* run that hit its limit is not "faster" than a solve.
    let solved_elapsed: Vec<Duration> = compare_job
        .results
        .iter()
        .filter(|entry| entry.outcome.metrics().is_some())
        .filter_map(|entry| entry.outcome.elapsed())
        .filter(|duration| !duration.is_zero())
        .collect();
    let fastest = solved_elapsed.iter().copied().min();
    let slowest = solved_elapsed.iter().copied().max();

    if compare_job.results.is_empty() && compare_job.running {
        ui.label(
            RichText::new("Warming up pruning tables and the near-solved ball...")
                .small()
                .weak(),
        );
    }

    for algorithm in SolverAlgorithm::ALL {
        let outcome = compare_job.result(algorithm).map(|entry| &entry.outcome);
        draw_compare_card(
            ui,
            algorithm,
            outcome,
            fastest,
            slowest,
            compare_job.running,
        );
        ui.add_space(4.0);
    }
    draw_compare_footnote(ui);
}

fn algorithm_color(algorithm: SolverAlgorithm) -> Color32 {
    match algorithm {
        SolverAlgorithm::TwoPhase => PHASE1_ACCENT,
        SolverAlgorithm::Bidirectional => PHASE2_ACCENT,
        SolverAlgorithm::IdaStar => IDA_ACCENT,
    }
}

fn draw_compare_card(
    ui: &mut egui::Ui,
    algorithm: SolverAlgorithm,
    outcome: Option<&CompareOutcome>,
    fastest: Option<Duration>,
    slowest: Option<Duration>,
    running: bool,
) {
    let full_width = ui.available_width();
    let accent = algorithm_color(algorithm);
    egui::Frame::new()
        .fill(CARD_FILL)
        .corner_radius(4)
        .inner_margin(8.0)
        .show(ui, |ui| {
            ui.set_min_width(full_width - 18.0);
            ui.horizontal(|ui| {
                ui.colored_label(accent, "●");
                ui.label(RichText::new(algorithm.label()).strong());
                ui.with_layout(
                    Layout::right_to_left(egui::Align::Center),
                    |ui| match outcome {
                        Some(CompareOutcome::Solved(metrics)) => {
                            ui.colored_label(SOLVED_ACCENT, format!("{} moves", metrics.moves));
                        }
                        Some(CompareOutcome::LimitExceeded { .. }) => {
                            ui.colored_label(PHASE1_ACCENT, "limit reached");
                        }
                        Some(CompareOutcome::Failed(_)) => {
                            ui.colored_label(ERROR_COLOR, "failed");
                        }
                        None if running => {
                            ui.label(RichText::new("pending...").small().weak());
                        }
                        None => {
                            ui.label(RichText::new("not run").small().weak());
                        }
                    },
                );
            });
            let Some(outcome) = outcome else {
                return;
            };
            let status_color = match outcome {
                CompareOutcome::Solved(_) => TEXT_DIM,
                CompareOutcome::LimitExceeded { .. } => PHASE1_ACCENT,
                CompareOutcome::Failed(_) => ERROR_COLOR,
            };
            ui.label(
                RichText::new(outcome.status_text())
                    .small()
                    .color(status_color),
            );

            let (Some(elapsed), Some(nodes)) = (outcome.elapsed(), outcome.nodes()) else {
                return;
            };
            let solved = outcome.metrics().is_some();
            ui.horizontal(|ui| {
                ui.label(RichText::new(format_duration(elapsed)).small().monospace());
                ui.label(RichText::new("·").small().weak());
                ui.label(
                    RichText::new(format!("{} nodes", format_count(nodes)))
                        .small()
                        .monospace(),
                );
                if solved && let Some(fastest) = fastest {
                    let ratio = elapsed.as_secs_f64() / fastest.as_secs_f64();
                    let is_fastest = ratio < 1.005;
                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        let text = if is_fastest {
                            "fastest".to_owned()
                        } else {
                            format!("×{ratio:.2} slower")
                        };
                        ui.label(RichText::new(text).small().color(if is_fastest {
                            SOLVED_ACCENT
                        } else {
                            TEXT_DIM
                        }));
                    });
                }
            });
            if solved && let (Some(_), Some(slowest)) = (fastest, slowest) {
                let fraction =
                    (elapsed.as_secs_f64() / slowest.as_secs_f64()).clamp(0.0, 1.0) as f32;
                let (response, painter) =
                    ui.allocate_painter(vec2(ui.available_width(), 5.0), Sense::hover());
                let rect = response.rect;
                painter.rect_filled(rect, 2.5, Color32::from_rgb(39, 46, 61));
                let width = (rect.width() * fraction).max(3.0);
                let fill = Rect::from_min_max(rect.min, pos2(rect.left() + width, rect.bottom()));
                let fill_color = if outcome.metrics().is_some() {
                    accent
                } else {
                    with_alpha(accent, 170)
                };
                painter.rect_filled(fill, 2.5, fill_color);
            }
        });
}

fn draw_compare_footnote(ui: &mut egui::Ui) {
    ui.add_space(2.0);
    ui.label(
        RichText::new(format!(
            "IDA* is capped at depth {COMPARE_IDA_MAX_DEPTH} and {} nodes, so typical \
             scrambled cubes exceed its limit; both phase solvers solve every state. \
             Timings are one run each.",
            format_count(COMPARE_IDA_MAX_NODES)
        ))
        .small()
        .weak(),
    );
}

// ---------------------------------------------------------------------------
// Formatting helpers
// ---------------------------------------------------------------------------

/// Compact count for narrow chart labels: `842`, `12.3k`, `4.29M`.
fn compact_count(value: u64) -> String {
    if value < 1_000 {
        value.to_string()
    } else if value < 1_000_000 {
        let thousands = value as f64 / 1_000.0;
        if thousands < 100.0 {
            format!("{thousands:.1}k")
        } else {
            format!("{thousands:.0}k")
        }
    } else {
        let millions = value as f64 / 1_000_000.0;
        if millions < 100.0 {
            format!("{millions:.2}M")
        } else {
            format!("{millions:.1}M")
        }
    }
}

/// Binary-prefix size for table memory figures.
fn format_bytes(bytes: usize) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    let value = bytes as f64;
    if value >= MIB {
        format!("{:.2} MiB", value / MIB)
    } else if value >= KIB {
        format!("{:.1} KiB", value / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn with_alpha(color: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube_of(moves: &str) -> Cube {
        Cube::from_moves(&cube_core::parse_moves(moves).unwrap())
    }

    #[test]
    fn profile_point_maps_steps_to_plot_edges() {
        let plot = Rect::from_min_max(pos2(10.0, 20.0), pos2(110.0, 70.0));
        let start = profile_point_pos(plot, 0, 4, 0, 10);
        assert!((start.x - plot.left()).abs() < 1e-4);
        assert!((start.y - plot.bottom()).abs() < 1e-4);

        let end = profile_point_pos(plot, 4, 4, 10, 10);
        assert!((end.x - plot.right()).abs() < 1e-4);
        assert!((end.y - plot.top()).abs() < 1e-4);

        let middle = profile_point_pos(plot, 2, 4, 5, 10);
        assert!((middle.x - plot.center().x).abs() < 1e-4);
        assert!((middle.y - plot.center().y).abs() < 1e-4);

        // Degenerate inputs stay inside the plot.
        let only = profile_point_pos(plot, 0, 0, 7, 0);
        assert_eq!(only, pos2(plot.left(), plot.top()));
        let over = profile_point_pos(plot, 9, 4, 99, 5);
        assert_eq!(over, pos2(plot.right(), plot.top()));
    }

    #[test]
    fn radial_layout_places_nodes_on_their_rings() {
        let graph = NeighborhoodGraph::analyze(&cube_of("R U F"));
        let center = pos2(150.0, 150.0);
        let positions = radial_positions(&graph, center, 60.0, 130.0);
        assert_eq!(positions.len(), graph.nodes.len());
        assert_eq!(positions[0], center);

        let mut ring_two = 0usize;
        for (index, node) in graph.nodes.iter().enumerate().skip(1) {
            let distance = positions[index].distance(center);
            match node.depth {
                1 => assert!((distance - 60.0).abs() < 0.05, "depth-1 radius {distance}"),
                2 => {
                    assert!((distance - 130.0).abs() < 0.05, "depth-2 radius {distance}");
                    ring_two += 1;
                }
                other => panic!("unexpected depth {other}"),
            }
            // Children sit closer to their own ring-1 parent than to any other.
            if node.depth == 2 {
                let parent = node.parent.expect("depth-2 node has a parent");
                let own = positions[index].distance(positions[parent]);
                for &other in &graph.nodes[0].children {
                    if other != parent {
                        let candidate = positions[index].distance(positions[other]);
                        assert!(
                            own <= candidate + 1e-3,
                            "node {index} is nearer another parent"
                        );
                    }
                }
            }
        }
        assert_eq!(ring_two, 243);

        // Siblings occupy distinct positions, fanned around their parent angle.
        for &first in &graph.nodes[0].children {
            let parent_offset = positions[first] - center;
            let parent_angle = parent_offset.y.atan2(parent_offset.x);
            let siblings = &graph.nodes[first].children;
            let mut offsets: Vec<f32> = siblings
                .iter()
                .map(|&child| {
                    let offset = positions[child] - center;
                    let mut delta = offset.y.atan2(offset.x) - parent_angle;
                    while delta > std::f32::consts::PI {
                        delta -= TAU;
                    }
                    while delta < -std::f32::consts::PI {
                        delta += TAU;
                    }
                    delta
                })
                .collect();
            offsets.sort_by(|a, b| a.partial_cmp(b).unwrap());
            for pair in offsets.windows(2) {
                assert!(pair[1] - pair[0] > 1e-4, "sibling nodes overlap");
            }
            let spread = offsets.last().unwrap() - offsets.first().unwrap();
            assert!(
                spread < TAU / 18.0,
                "siblings spill out of their sector (spread {spread})"
            );
            assert!(offsets.iter().all(|&delta| delta.abs() <= TAU / 18.0));
        }
    }

    #[test]
    fn compare_tab_stays_within_the_panel_width() {
        use crate::compare::{CompareEntry, CompareMetrics};
        let cube = cube_of("R U F");
        let mut job = CompareJob::default();
        job.cube = Some(cube);
        job.results.push(CompareEntry {
            algorithm: SolverAlgorithm::TwoPhase,
            outcome: CompareOutcome::Solved(CompareMetrics {
                moves: 20,
                elapsed: Duration::from_millis(10),
                nodes: 6_849,
            }),
        });
        job.results.push(CompareEntry {
            algorithm: SolverAlgorithm::Bidirectional,
            outcome: CompareOutcome::Solved(CompareMetrics {
                moves: 21,
                elapsed: Duration::from_millis(20),
                nodes: 30_502,
            }),
        });
        job.results.push(CompareEntry {
            algorithm: SolverAlgorithm::IdaStar,
            outcome: CompareOutcome::LimitExceeded {
                depth: 8,
                nodes: 1_000_000,
                elapsed: Duration::from_millis(50),
            },
        });

        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1296.0, 759.0));
        for frame in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            let output = ctx.run(input, |ctx| {
                egui::SidePanel::right("search_visuals_panel")
                    .default_width(372.0)
                    .min_width(320.0)
                    .max_width(640.0)
                    .resizable(true)
                    .show(ctx, |ui| {
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                draw_compare_tab(ui, &cube, &mut job);
                            });
                    });
            });
            let mut min_x = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            for clipped in &output.shapes {
                let bounds = clipped.shape.visual_bounding_rect();
                if bounds.is_finite() && bounds.width() < 1000.0 {
                    min_x = min_x.min(bounds.min.x);
                    max_x = max_x.max(bounds.max.x);
                }
            }
            // The panel starts at 1296 - 372 = 924 and must keep its width.
            assert!(
                min_x >= 922.0,
                "frame {frame}: panel widened (left edge at {min_x})"
            );
            assert!(
                max_x <= 1297.0,
                "frame {frame}: content overflowed to {max_x}"
            );
        }
    }

    #[test]
    fn compact_formatting_helpers() {
        assert_eq!(compact_count(0), "0");
        assert_eq!(compact_count(842), "842");
        assert_eq!(compact_count(1_000), "1.0k");
        assert_eq!(compact_count(12_345), "12.3k");
        assert_eq!(compact_count(312_000), "312k");
        assert_eq!(compact_count(999_499), "999k");
        assert_eq!(compact_count(1_000_000), "1.00M");
        assert_eq!(compact_count(4_290_000), "4.29M");
        assert_eq!(compact_count(150_000_000), "150.0M");

        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1024), "1.0 KiB");
        assert_eq!(format_bytes(541_283), "528.6 KiB");
        assert_eq!(format_bytes(3 * 1024 * 1024), "3.00 MiB");
    }

    #[test]
    fn heat_ramp_clamps_and_interpolates() {
        assert_eq!(heat_color(0.0), Color32::from_rgb(24, 32, 50));
        assert_eq!(heat_color(1.0), Color32::from_rgb(250, 108, 86));
        assert_eq!(heat_color(-2.0), heat_color(0.0));
        assert_eq!(heat_color(5.0), heat_color(1.0));
        assert_eq!(heat_color(f32::NAN), heat_color(0.0));
        assert_eq!(heat_color(0.28), Color32::from_rgb(38, 80, 138));
        let mid = heat_color(0.14);
        assert!(mid.r() > 24 && mid.r() < 38);
        assert!(mid.g() > 32 && mid.g() < 80);
        // Brightness grows overall as distance grows.
        let low = heat_color(0.8);
        let high = heat_color(0.95);
        let lum = |c: Color32| {
            0.299 * f32::from(c.r()) + 0.587 * f32::from(c.g()) + 0.114 * f32::from(c.b())
        };
        assert!(lum(high) > lum(low) * 0.75);
        assert!(lum(heat_color(0.6)) > lum(heat_color(0.1)));
    }
}
