//! Egui drawing for the search-visuals side panel: progress overview, depth
//! histogram, heuristic-vs-depth chart, and the live depth-limited search tree.

use bevy_egui::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, pos2, vec2,
};
use cube_core::{Cube, Move, format_moves};

use crate::compare::CompareJob;
use crate::inspector_ui::{self, InspectorCache};
use crate::playback::{PlaybackRequests, PlaybackState};
use crate::solve::{UiState, VisualsTab};
use crate::ui::format_duration;
use crate::visuals::{
    PhaseDashboard, PhaseVisuals, SearchTree, SearchVisuals, TREE_STORE_DEPTH, layout_tree,
};

pub(crate) const TEXT_DIM: Color32 = Color32::from_rgb(150, 160, 176);
pub(crate) const TEXT_FAINT: Color32 = Color32::from_rgb(108, 118, 136);
pub(crate) const EDGE_COLOR: Color32 = Color32::from_rgb(64, 73, 92);
const EDGE_ACTIVE: Color32 = Color32::from_rgb(232, 238, 248);
pub(crate) const NODE_BORDER: Color32 = Color32::from_rgb(17, 21, 29);
const PRUNED_DOT: Color32 = Color32::from_rgb(104, 114, 132);
pub(crate) const HIGHLIGHT: Color32 = Color32::from_rgb(255, 255, 255);
pub(crate) const ERROR_COLOR: Color32 = Color32::from_rgb(255, 120, 120);

const LEVEL_HEIGHT: f32 = 54.0;
const TOP_MARGIN: f32 = 22.0;
const BOTTOM_MARGIN: f32 = 22.0;

/// Draw the right-hand visuals panel when the user has it enabled.
#[allow(clippy::too_many_arguments)]
pub fn draw_visuals_panel(
    ctx: &egui::Context,
    ui_state: &mut UiState,
    visuals: &mut SearchVisuals,
    playback: &PlaybackState,
    playback_requests: &mut PlaybackRequests,
    cube: &Cube,
    compare_job: &mut CompareJob,
    cache: &mut InspectorCache,
    solving: bool,
    failed: bool,
) {
    egui::SidePanel::right("search_visuals_panel")
        .default_width(372.0)
        .min_width(320.0)
        .max_width(640.0)
        .resizable(true)
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(4.0);
                    ui.heading("Visuals");
                    ui.add_space(2.0);
                    ui.horizontal_wrapped(|ui| {
                        for tab in VisualsTab::ALL {
                            let selected = ui_state.visuals_tab == tab;
                            let response = ui.selectable_label(selected, tab.label());
                            if response.clicked() {
                                ui_state.visuals_tab = tab;
                            }
                        }
                    });
                    ui.separator();
                    match ui_state.visuals_tab {
                        VisualsTab::Search => {
                            draw_search_contents(
                                ui,
                                visuals,
                                &mut ui_state.tree_depth,
                                solving,
                                failed,
                            );
                        }
                        VisualsTab::Solution => {
                            inspector_ui::draw_solution_tab(
                                ui,
                                cube,
                                playback,
                                playback_requests,
                                cache,
                            );
                        }
                        VisualsTab::Tables => {
                            inspector_ui::draw_tables_tab(
                                ui,
                                &mut ui_state.table_view,
                                cube,
                                cache,
                            );
                        }
                        VisualsTab::Space => {
                            inspector_ui::draw_space_tab(ui, cube, cache);
                        }
                        VisualsTab::Compare => {
                            inspector_ui::draw_compare_tab(ui, cube, compare_job);
                        }
                    }
                    ui.add_space(8.0);
                });
        });
}

fn draw_search_contents(
    ui: &mut egui::Ui,
    visuals: &mut SearchVisuals,
    tree_depth: &mut u8,
    solving: bool,
    failed: bool,
) {
    draw_overview(ui, visuals, solving, failed);

    if visuals.phases.is_empty() {
        ui.add_space(8.0);
        let hint = if solving {
            "Waiting for solver events... The first solve may need to build the pruning tables \
             or the near-solved ball before nodes start streaming."
        } else {
            "Run a solve to stream search events. While the solver works, this panel shows \
             live progress, per-depth statistics, and a sample of the search tree."
        };
        ui.label(RichText::new(hint).small().weak());
        return;
    }

    draw_phase_tabs(ui, visuals);

    let Some(selected) = visuals.selected() else {
        return;
    };
    let accent = phase_color(selected.phase);

    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.colored_label(accent, "●");
        ui.label(RichText::new(selected.name).strong());
        if selected.phase == 2 {
            ui.label(RichText::new("· G1 moves").small().weak());
        }
    });
    ui.label(
        RichText::new(format!(
            "Bound {}   ·   depth {}   ·   deepest sampled depth {}",
            selected.dashboard.bound, selected.dashboard.depth, selected.dashboard.max_depth_seen
        ))
        .small()
        .weak(),
    );

    ui.add_space(6.0);
    ui.strong("Progress dashboard");
    ui.add_space(2.0);
    draw_depth_histogram(ui, &selected.dashboard, accent);
    ui.add_space(4.0);
    draw_heuristic_chart(ui, &selected.dashboard);

    ui.add_space(6.0);
    ui.separator();
    draw_tree_section(ui, selected, tree_depth);
}

fn draw_overview(ui: &mut egui::Ui, visuals: &SearchVisuals, solving: bool, failed: bool) {
    let (dot, status) = if solving {
        (Color32::from_rgb(255, 200, 100), "Solving...")
    } else if failed {
        (ERROR_COLOR, "Stopped")
    } else if visuals.finished {
        (Color32::from_rgb(120, 220, 150), "Finished")
    } else {
        (TEXT_DIM, "Idle")
    };
    ui.horizontal(|ui| {
        ui.colored_label(dot, "●");
        ui.label(RichText::new(status).strong());
    });
    ui.add_space(2.0);

    let sample_text = if visuals.sample_every > 1 {
        format!("1 / {}", format_count(visuals.sample_every))
    } else {
        "every node".to_owned()
    };
    egui::Grid::new("visual_overview")
        .num_columns(4)
        .spacing([10.0, 3.0])
        .show(ui, |ui| {
            ui.label(RichText::new("Nodes").small().weak());
            ui.label(RichText::new(format_count(visuals.total_nodes)).monospace());
            ui.label(RichText::new("Speed").small().weak());
            ui.label(RichText::new(format_rate(visuals.nodes_per_second())).monospace());
            ui.end_row();
            ui.label(RichText::new("Elapsed").small().weak());
            ui.label(
                RichText::new(format_duration(visuals.elapsed))
                    .monospace()
                    .small(),
            );
            ui.label(RichText::new("Sampling").small().weak());
            ui.label(RichText::new(sample_text).monospace().small());
            ui.end_row();
        });
}

fn draw_phase_tabs(ui: &mut egui::Ui, visuals: &mut SearchVisuals) {
    let mut clicked = None;
    ui.horizontal(|ui| {
        ui.label(RichText::new("Show").small().weak());
        for entry in &visuals.phases {
            let selected = visuals.selected_phase == Some(entry.phase);
            let response = ui
                .selectable_label(selected, format!("Phase {}", entry.phase))
                .on_hover_text(entry.name);
            if response.clicked() {
                clicked = Some(entry.phase);
            }
        }
    });
    if let Some(phase) = clicked {
        visuals.select_phase(phase);
    }
}

fn phase_color(phase: u8) -> Color32 {
    if phase == 2 {
        Color32::from_rgb(125, 200, 255)
    } else {
        Color32::from_rgb(255, 190, 100)
    }
}

fn with_alpha(color: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

/// Green for low heuristic values, moving through amber to red for values near
/// `scale`.
pub(crate) fn heuristic_color(heuristic: u8, scale: u8) -> Color32 {
    fn lerp_channel(from: u8, to: u8, t: f32) -> u8 {
        (f32::from(from) + (f32::from(to) - f32::from(from)) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    }
    let t = if scale == 0 {
        0.0
    } else {
        (f32::from(heuristic) / f32::from(scale)).clamp(0.0, 1.0)
    };
    let low = (96u8, 220u8, 140u8);
    let mid = (250u8, 205u8, 90u8);
    let high = (255u8, 108u8, 96u8);
    let (from, to, local) = if t <= 0.5 {
        (low, mid, t * 2.0)
    } else {
        (mid, high, (t - 0.5) * 2.0)
    };
    Color32::from_rgb(
        lerp_channel(from.0, to.0, local),
        lerp_channel(from.1, to.1, local),
        lerp_channel(from.2, to.2, local),
    )
}

fn chart_geometry(rect: Rect, max_depth: usize, left_margin: f32) -> (Rect, f32, usize) {
    let plot = Rect::from_min_max(
        pos2(rect.left() + left_margin, rect.top() + 13.0),
        pos2(rect.right() - 5.0, rect.bottom() - 16.0),
    );
    let bars = max_depth + 1;
    let slot = plot.width() / bars as f32;
    (plot, slot, bars)
}

fn draw_depth_histogram(ui: &mut egui::Ui, dashboard: &PhaseDashboard, accent: Color32) {
    ui.label(
        RichText::new(format!(
            "Nodes by depth (weighted samples ≈ {})",
            format_count(dashboard.weighted_nodes)
        ))
        .small()
        .weak(),
    );
    let (response, painter) = ui.allocate_painter(vec2(ui.available_width(), 82.0), Sense::hover());
    let rect = response.rect;
    let max_depth = usize::from(dashboard.max_depth_seen).min(23);
    let (plot, slot, bars) = chart_geometry(rect, max_depth, 7.0);
    let max_count = (0..=max_depth)
        .map(|depth| dashboard.nodes_by_depth[depth])
        .max()
        .unwrap_or(0)
        .max(1);

    painter.text(
        pos2(rect.right() - 2.0, rect.top()),
        Align2::RIGHT_TOP,
        format!("max {}", format_count(max_count)),
        FontId::monospace(9.0),
        TEXT_FAINT,
    );
    painter.line_segment(
        [
            pos2(plot.left(), plot.bottom()),
            pos2(plot.right(), plot.bottom()),
        ],
        Stroke::new(1.0_f32, EDGE_COLOR),
    );

    let show_all_labels = bars <= 14;
    for depth in 0..=max_depth {
        let count = dashboard.nodes_by_depth[depth];
        let center_x = plot.left() + (depth as f32 + 0.5) * slot;
        if count > 0 {
            let height = (plot.height() * (count as f32 / max_count as f32)).max(1.5);
            let bar_width = (slot * 0.68).clamp(1.0, 22.0);
            let bar = Rect::from_min_max(
                pos2(center_x - bar_width * 0.5, plot.bottom() - height),
                pos2(center_x + bar_width * 0.5, plot.bottom()),
            );
            let current = depth == usize::from(dashboard.depth);
            let color = if current {
                accent
            } else {
                with_alpha(accent, 165)
            };
            painter.rect_filled(bar, 1.5, color);
        }
        if show_all_labels || depth.is_multiple_of(2) {
            painter.text(
                pos2(center_x, plot.bottom() + 3.0),
                Align2::CENTER_TOP,
                depth.to_string(),
                FontId::monospace(8.5),
                TEXT_DIM,
            );
        }
    }
}

fn draw_heuristic_chart(ui: &mut egui::Ui, dashboard: &PhaseDashboard) {
    ui.label(
        RichText::new("Heuristic vs depth   bars: mean h   line: bound − depth")
            .small()
            .weak(),
    );
    let (response, painter) =
        ui.allocate_painter(vec2(ui.available_width(), 102.0), Sense::hover());
    let rect = response.rect;
    let max_depth = usize::from(dashboard.max_depth_seen).min(23);
    let (plot, slot, bars) = chart_geometry(rect, max_depth, 24.0);
    let bound = dashboard.bound.max(1);
    let max_mean = (0..=max_depth)
        .filter_map(|depth| dashboard.mean_heuristic(depth))
        .fold(0.0f32, f32::max);
    let y_max = f32::from(bound).max(max_mean.ceil()).max(1.0);

    painter.line_segment(
        [
            pos2(plot.left(), plot.bottom()),
            pos2(plot.right(), plot.bottom()),
        ],
        Stroke::new(1.0_f32, EDGE_COLOR),
    );
    painter.text(
        pos2(plot.left() - 4.0, plot.top()),
        Align2::RIGHT_TOP,
        format!("{y_max:.0}"),
        FontId::monospace(8.5),
        TEXT_DIM,
    );
    painter.text(
        pos2(plot.left() - 4.0, plot.bottom()),
        Align2::RIGHT_BOTTOM,
        "0",
        FontId::monospace(8.5),
        TEXT_DIM,
    );

    let show_all_labels = bars <= 14;
    for depth in 0..=max_depth {
        let center_x = plot.left() + (depth as f32 + 0.5) * slot;
        if let Some(mean) = dashboard.mean_heuristic(depth) {
            let height = (plot.height() * (mean / y_max)).clamp(1.0, plot.height());
            let bar_width = (slot * 0.5).clamp(1.0, 16.0);
            let bar = Rect::from_min_max(
                pos2(center_x - bar_width * 0.5, plot.bottom() - height),
                pos2(center_x + bar_width * 0.5, plot.bottom()),
            );
            let color = heuristic_color(mean.round().clamp(0.0, 255.0) as u8, bound);
            painter.rect_filled(bar, 1.5, color);
        }
        if show_all_labels || depth.is_multiple_of(2) {
            painter.text(
                pos2(center_x, plot.bottom() + 3.0),
                Align2::CENTER_TOP,
                depth.to_string(),
                FontId::monospace(8.5),
                TEXT_DIM,
            );
        }
    }

    // Remaining budget `bound - depth`: nodes at this line are exactly at the
    // heuristic cutoff.
    let line_color = Color32::from_rgb(210, 218, 232);
    let mut previous: Option<Pos2> = None;
    for depth in 0..=max_depth {
        let remaining = f32::from(bound.saturating_sub(depth as u8));
        let center_x = plot.left() + (depth as f32 + 0.5) * slot;
        let point = pos2(
            center_x,
            plot.bottom() - plot.height() * (remaining / y_max).clamp(0.0, 1.0),
        );
        if let Some(from) = previous {
            painter.line_segment([from, point], Stroke::new(1.6_f32, line_color));
        }
        painter.circle_filled(point, 2.1, line_color);
        previous = Some(point);
    }
}

fn draw_tree_section(ui: &mut egui::Ui, phase: &PhaseVisuals, tree_depth: &mut u8) {
    let dashboard = &phase.dashboard;
    ui.horizontal(|ui| {
        ui.strong("Search tree");
        ui.add_space(10.0);
        ui.label(RichText::new("Levels").small().weak());
        for depth in 1..=TREE_STORE_DEPTH as u8 {
            ui.selectable_value(tree_depth, depth, depth.to_string());
        }
    });

    let view_depth = (*tree_depth).clamp(1, TREE_STORE_DEPTH as u8);
    let path_text = if phase.current_path.is_empty() {
        "(root)".to_owned()
    } else {
        format_moves(&phase.current_path)
    };
    ui.label(
        RichText::new(format!(
            "Current bound {}  ·  depth {}  ·  path {}",
            dashboard.bound, dashboard.depth, path_text
        ))
        .small()
        .weak(),
    );

    let Some(tree) = phase.latest_tree() else {
        ui.label(
            RichText::new("Waiting for the first sampled search node...")
                .small()
                .weak(),
        );
        return;
    };

    if phase.phase == 2 || phase.latest_root != 0 {
        ui.label(
            RichText::new(format!(
                "Root #{} (latest root; the phase-2 search restarts for each phase-1 candidate)",
                phase.latest_root
            ))
            .small()
            .weak(),
        );
    }
    if tree.truncated {
        ui.colored_label(
            Color32::from_rgb(255, 190, 100),
            RichText::new("Tree storage limit reached; only the first paths are shown.").small(),
        );
    }

    draw_tree_legend(ui, dashboard.bound);
    draw_tree_canvas(ui, tree, phase, view_depth);
}

fn draw_tree_legend(ui: &mut egui::Ui, bound: u8) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("Heuristic").small().weak());
        let (response, painter) = ui.allocate_painter(vec2(84.0, 10.0), Sense::hover());
        let rect = response.rect;
        let scale = bound.max(1);
        let steps = 16;
        for step in 0..steps {
            let from = step as f32 / steps as f32;
            let to = (step + 1) as f32 / steps as f32;
            let color = heuristic_color(
                (((from + to) * 0.5) * f32::from(scale)).round() as u8,
                scale,
            );
            let x0 = rect.left() + rect.width() * from;
            let x1 = rect.left() + rect.width() * to + 0.5;
            painter.rect_filled(
                Rect::from_min_max(pos2(x0, rect.top()), pos2(x1, rect.bottom())),
                0.0,
                color,
            );
        }
        ui.label(RichText::new(format!("0 → {scale}")).small().weak());
    });
    ui.label(
        RichText::new(
            "White outline: current path · hollow: inferred prefix · dim dots: pruned / unseen children",
        )
        .small()
        .weak(),
    );
}

fn draw_tree_canvas(ui: &mut egui::Ui, tree: &SearchTree, phase: &PhaseVisuals, view_depth: u8) {
    let width = ui.available_width().max(240.0);
    let height = TOP_MARGIN + LEVEL_HEIGHT * f32::from(view_depth) + BOTTOM_MARGIN;
    let (response, painter) = ui.allocate_painter(vec2(width, height), Sense::hover());
    let canvas = response.rect;
    let canvas_id = response.id;

    let layout = layout_tree(tree, view_depth);
    let margin = 18.0f32;
    let usable = (canvas.width() - 2.0 * margin).max(1.0);
    let leaf_count = layout.leaf_count;
    let spacing = if leaf_count <= 1 {
        usable
    } else {
        usable / (leaf_count - 1) as f32
    };
    let radius = (spacing * 0.36).clamp(3.0, 8.0);
    let root_radius = radius.max(9.0);

    let x_for = |slot: f32| -> f32 {
        if leaf_count <= 1 {
            canvas.center().x
        } else {
            canvas.left() + margin + slot / (leaf_count - 1) as f32 * usable
        }
    };
    let y_for = |depth: u8| -> f32 { canvas.top() + TOP_MARGIN + f32::from(depth) * LEVEL_HEIGHT };

    let mut positions: Vec<Option<Pos2>> = vec![None; tree.nodes.len()];
    for placed in &layout.nodes {
        positions[placed.index] = Some(pos2(x_for(placed.x), y_for(placed.depth)));
    }

    let active_indices = tree.path_indices(&phase.current_path, view_depth);
    let mut active = vec![false; tree.nodes.len()];
    for &index in &active_indices {
        active[index] = true;
    }
    let active_tip = active_indices.last().copied();
    let scale = phase.dashboard.bound.max(1);
    let g1_only = phase.g1_only();

    // Edges first so nodes sit on top.
    for placed in &layout.nodes {
        let index = placed.index;
        let Some(position) = positions[index] else {
            continue;
        };
        let Some(parent) = tree.nodes[index].parent else {
            continue;
        };
        let Some(parent_position) = positions[parent] else {
            continue;
        };
        let on_path = active[index] && active[parent];
        let stroke = if on_path {
            Stroke::new(1.8_f32, with_alpha(EDGE_ACTIVE, 215))
        } else {
            Stroke::new(1.0_f32, EDGE_COLOR)
        };
        painter.line_segment([parent_position, position], stroke);
    }

    // Pruned / unseen children as dim dots hanging below expanded nodes.
    for placed in &layout.nodes {
        let index = placed.index;
        let Some(position) = positions[index] else {
            continue;
        };
        let pruned = tree.pruned_moves(index, g1_only);
        if pruned.is_empty() {
            continue;
        }
        let node_radius = node_radius(tree, index, radius, root_radius);
        let y = position.y + node_radius + 5.0;
        let count = pruned.len() as f32;
        for dot in 0..pruned.len() {
            let x = position.x + (dot as f32 - (count - 1.0) * 0.5) * 3.1;
            painter.circle_filled(pos2(x, y), 1.05, PRUNED_DOT);
        }
    }

    // Nodes, labels, and hover details.
    let label_font = FontId::monospace((radius * 1.12).clamp(7.0, 9.5));
    for placed in &layout.nodes {
        let index = placed.index;
        let Some(position) = positions[index] else {
            continue;
        };
        let node = &tree.nodes[index];
        let node_radius = node_radius(tree, index, radius, root_radius);

        match node.heuristic {
            Some(heuristic) => {
                let color = heuristic_color(heuristic.min(scale), scale);
                painter.circle_filled(position, node_radius, color);
                if active[index] {
                    painter.circle_stroke(
                        position,
                        node_radius + 1.4,
                        Stroke::new(1.7_f32, HIGHLIGHT),
                    );
                } else {
                    painter.circle_stroke(position, node_radius, Stroke::new(1.0_f32, NODE_BORDER));
                }
                if index == 0 {
                    painter.text(
                        position,
                        Align2::CENTER_CENTER,
                        format!("h{heuristic}"),
                        FontId::monospace(8.0),
                        color_text_on(color),
                    );
                } else if radius >= 6.3
                    && let Some(mv) = node.last_move
                {
                    painter.text(
                        position,
                        Align2::CENTER_CENTER,
                        mv.to_string(),
                        label_font.clone(),
                        color_text_on(color),
                    );
                }
            }
            None => {
                // Inferred prefix that was never sampled directly.
                painter.circle_filled(position, node_radius, Color32::from_rgb(25, 29, 38));
                let stroke_color = if active[index] {
                    HIGHLIGHT
                } else {
                    Color32::from_rgb(108, 118, 136)
                };
                painter.circle_stroke(
                    position,
                    node_radius,
                    Stroke::new(if active[index] { 1.5_f32 } else { 1.0_f32 }, stroke_color),
                );
            }
        }

        if active_tip == Some(index) {
            painter.circle_stroke(
                position,
                node_radius + 4.0,
                Stroke::new(1.2_f32, with_alpha(HIGHLIGHT, 150)),
            );
        }

        // Hover target slightly larger than the node for easy pointing.
        let hover_radius = (node_radius + 4.0).max(7.0);
        let hover = ui.interact(
            Rect::from_center_size(position, vec2(hover_radius * 2.0, hover_radius * 2.0)),
            canvas_id.with(("tree_node", index)),
            Sense::hover(),
        );
        let path = node_path(tree, index);
        let path_label = if path.is_empty() {
            "(root)".to_owned()
        } else {
            format_moves(&path)
        };
        let pruned = tree.pruned_moves(index, g1_only).len();
        hover.on_hover_ui_at_pointer(|ui| {
            ui.label(
                RichText::new(format!("Path: {path_label}"))
                    .strong()
                    .monospace(),
            );
            match node.heuristic {
                Some(heuristic) => {
                    ui.label(format!("Heuristic: {heuristic}"));
                }
                None => {
                    ui.label("Heuristic: not sampled (inferred prefix)");
                }
            }
            if node.samples > 0 {
                ui.label(format!(
                    "Sampled visits: {}   ·   last bound: {}",
                    format_count(node.samples),
                    node.last_bound
                ));
            }
            if pruned > 0 {
                ui.label(format!("Pruned / unseen children: {pruned}"));
            }
        });
    }
}

fn node_radius(tree: &SearchTree, index: usize, radius: f32, root_radius: f32) -> f32 {
    if index == 0 {
        return root_radius;
    }
    if tree.nodes[index].heuristic.is_some() {
        radius
    } else {
        (radius * 0.62).max(2.6)
    }
}

fn node_path(tree: &SearchTree, index: usize) -> Vec<Move> {
    let mut path = Vec::new();
    let mut current = Some(index);
    while let Some(position) = current {
        let node = &tree.nodes[position];
        if let Some(mv) = node.last_move {
            path.push(mv);
        }
        current = node.parent;
    }
    path.reverse();
    path
}

/// Use dark text on bright node fills.
fn color_text_on(background: Color32) -> Color32 {
    let luminance = 0.299 * f32::from(background.r())
        + 0.587 * f32::from(background.g())
        + 0.114 * f32::from(background.b());
    if luminance > 140.0 {
        Color32::from_rgb(18, 22, 30)
    } else {
        Color32::from_rgb(248, 250, 252)
    }
}

/// Format an integer with comma thousands separators.
pub(crate) fn format_count(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Format a node-expansion rate compactly.
pub(crate) fn format_rate(nodes_per_second: f64) -> String {
    if !nodes_per_second.is_finite() || nodes_per_second <= 0.0 {
        return "0 nodes/s".to_owned();
    }
    if nodes_per_second >= 1_000_000.0 {
        format!("{:.2}M nodes/s", nodes_per_second / 1_000_000.0)
    } else if nodes_per_second >= 1_000.0 {
        format!("{:.1}k nodes/s", nodes_per_second / 1_000.0)
    } else {
        format!("{:.0} nodes/s", nodes_per_second)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn count_formatting_inserts_thousands_separators() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1_000), "1,000");
        assert_eq!(format_count(12_345), "12,345");
        assert_eq!(format_count(396_403), "396,403");
        assert_eq!(format_count(1_234_567_890), "1,234,567,890");
    }

    #[test]
    fn rate_formatting_switches_units() {
        assert_eq!(format_rate(0.0), "0 nodes/s");
        assert_eq!(format_rate(-5.0), "0 nodes/s");
        assert_eq!(format_rate(42.4), "42 nodes/s");
        assert_eq!(format_rate(12_345.0), "12.3k nodes/s");
        assert_eq!(format_rate(2_500_000.0), "2.50M nodes/s");
    }

    #[test]
    fn heuristic_gradient_runs_from_green_through_amber_to_red() {
        let low = heuristic_color(0, 10);
        let mid = heuristic_color(5, 10);
        let high = heuristic_color(10, 10);
        assert!(low.g() > low.r(), "low heuristic should be green");
        assert!(mid.r() > 200 && mid.g() > 150 && mid.b() < 140);
        assert!(
            high.r() > high.g() && high.r() > high.b(),
            "high heuristic should be red"
        );
        assert_eq!(heuristic_color(10, 10), heuristic_color(20, 10));
        // Text contrast flips on bright fills.
        assert!(color_text_on(low).r() < 60);
        let dark = Color32::from_rgb(20, 20, 20);
        assert!(color_text_on(dark).r() > 200);
    }
}
