//! Background solver job, progress events, and solve/UI state resources.

use std::time::Instant;

use bevy::prelude::*;
use crossbeam_channel::{Receiver, TryRecvError, bounded};
use cube_core::Cube;
use cube_solver::{
    BidirectionalSolver, IdaStarSolver, PruningTables, SearchEvent, Solution, SolveError, Solver,
    TwoPhaseSolver,
};

use crate::geometry::{Cubie, Palette};
use crate::insights::TableId;
use crate::model::CubeState;
use crate::playback::{PlaybackState, SolutionSession};
use crate::visuals::SearchVisuals;

/// Solver algorithm selectable in the UI.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SolverAlgorithm {
    #[default]
    TwoPhase,
    Bidirectional,
    IdaStar,
}

impl SolverAlgorithm {
    pub const ALL: [Self; 3] = [Self::TwoPhase, Self::Bidirectional, Self::IdaStar];

    pub const fn label(self) -> &'static str {
        match self {
            Self::TwoPhase => "Two-phase (fast)",
            Self::Bidirectional => "Bidirectional (G1 ball)",
            Self::IdaStar => "IDA* (optimal, shallow)",
        }
    }

    /// Stable identifier used in saved session files.
    pub const fn key(self) -> &'static str {
        match self {
            Self::TwoPhase => "two-phase",
            Self::Bidirectional => "bidirectional",
            Self::IdaStar => "ida",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|algorithm| algorithm.key() == key)
    }

    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|algorithm| algorithm.label() == label)
    }
}

/// Top-level tabs of the right-hand visuals panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VisualsTab {
    #[default]
    Search,
    Solution,
    Tables,
    Space,
    Compare,
}

impl VisualsTab {
    pub const ALL: [Self; 5] = [
        Self::Search,
        Self::Solution,
        Self::Tables,
        Self::Space,
        Self::Compare,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Search => "Search",
            Self::Solution => "Solution",
            Self::Tables => "Tables",
            Self::Space => "Space",
            Self::Compare => "Compare",
        }
    }
}

/// Persistent UI fields for typed scrambles and messages.
#[derive(Resource, Debug)]
pub struct UiState {
    pub solver: SolverAlgorithm,
    pub scramble_text: String,
    pub scramble_error: Option<String>,
    pub solve_error: Option<String>,
    /// Whether the visuals side panel is shown.
    pub show_visuals: bool,
    /// How many tree levels the search-tree view renders (1..=4).
    pub tree_depth: u8,
    /// Selected tab of the visuals panel.
    pub visuals_tab: VisualsTab,
    /// Selected pruning table in the Tables tab.
    pub table_view: TableId,
    /// Sticker color scheme for the 3D cube.
    pub palette: Palette,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            solver: SolverAlgorithm::TwoPhase,
            scramble_text: String::new(),
            scramble_error: None,
            solve_error: None,
            show_visuals: true,
            tree_depth: 3,
            visuals_tab: VisualsTab::Search,
            table_view: TableId::TwistSlice,
            palette: Palette::Standard,
        }
    }
}

/// Latest progress summary decoded from the solver's event stream.
#[derive(Clone, Debug)]
pub struct SolveProgress {
    pub phase: u8,
    pub phase_name: &'static str,
    pub depth: u8,
    pub bound: u8,
    pub nodes: u64,
}

impl SolveProgress {
    fn new() -> Self {
        Self {
            phase: 0,
            phase_name: "Starting",
            depth: 0,
            bound: 0,
            nodes: 0,
        }
    }

    fn apply(&mut self, event: &SearchEvent) {
        match event {
            SearchEvent::PhaseStarted { phase, name } => {
                self.phase = *phase;
                self.phase_name = name;
            }
            SearchEvent::DepthIncreased {
                phase,
                bound,
                nodes,
                ..
            } => {
                self.phase = *phase;
                self.bound = *bound;
                self.depth = 0;
                self.nodes = *nodes;
            }
            SearchEvent::NodeExpanded {
                phase,
                depth,
                bound,
                nodes,
                ..
            } => {
                self.phase = *phase;
                self.depth = *depth;
                self.bound = *bound;
                self.nodes = *nodes;
            }
            SearchEvent::SolutionFound { nodes, .. } => {
                self.nodes = *nodes;
            }
        }
    }
}

/// The two-phase solver samples every 1024th node by default, which is too
/// sparse for live visuals on quick solves. The app samples every 64th node so
/// the dashboard and tree stay lively; the bounded event channel still drops
/// excess events without slowing the search.
const VISUAL_SAMPLE_EVERY: u64 = 64;

/// A solver running on a worker thread, with bounded event and result channels.
pub struct ActiveSolve {
    pub algorithm: SolverAlgorithm,
    pub start_cube: Cube,
    pub start_cubies: Vec<Cubie>,
    pub event_rx: Receiver<SearchEvent>,
    pub result_rx: Receiver<Result<Solution, SolveError>>,
    pub progress: SolveProgress,
    /// When the worker was started; used for live nodes-per-second figures.
    pub started: Instant,
}

/// Solver job state: the currently running solve (if any) and the visual data
/// captured from the active or most recent solve.
#[derive(Resource, Default)]
pub struct SolveJob {
    pub active: Option<ActiveSolve>,
    pub visuals: SearchVisuals,
}

impl SolveJob {
    pub fn is_solving(&self) -> bool {
        self.active.is_some()
    }

    /// Stop the active job and clear its captured visuals.
    pub fn cancel(&mut self) {
        self.active = None;
        self.visuals.reset();
    }
}

/// Spawn a worker thread for `algorithm` on `start_cube`.
///
/// The event channel is bounded and the solver uses non-blocking `try_send`, so
/// a slow UI never blocks the search and simply misses excess node samples.
pub fn begin_solve(
    algorithm: SolverAlgorithm,
    start_cube: Cube,
    start_cubies: Vec<Cubie>,
) -> ActiveSolve {
    let (event_tx, event_rx) = bounded::<SearchEvent>(256);
    let (result_tx, result_rx) = bounded::<Result<Solution, SolveError>>(1);

    std::thread::spawn(move || {
        let result = match algorithm {
            SolverAlgorithm::TwoPhase => TwoPhaseSolver::new()
                .with_sample_every(VISUAL_SAMPLE_EVERY)
                .solve(&start_cube, &event_tx),
            SolverAlgorithm::Bidirectional => BidirectionalSolver::new()
                .with_sample_every(VISUAL_SAMPLE_EVERY)
                .solve(&start_cube, &event_tx),
            SolverAlgorithm::IdaStar => IdaStarSolver::new().solve(&start_cube, &event_tx),
        };
        let _ = result_tx.send(result);
    });

    ActiveSolve {
        algorithm,
        start_cube,
        start_cubies,
        event_rx,
        result_rx,
        progress: SolveProgress::new(),
        started: Instant::now(),
    }
}

/// Drain solver events while a job is running and attach its solution when it
/// finishes.
pub fn poll_solve(
    mut solve_job: ResMut<SolveJob>,
    mut playback: ResMut<PlaybackState>,
    cube_state: Res<CubeState>,
    mut ui_state: ResMut<UiState>,
) {
    let SolveJob {
        active: slot,
        visuals,
    } = &mut *solve_job;
    let Some(active) = slot.as_mut() else {
        return;
    };

    visuals.elapsed = active.started.elapsed();
    while let Ok(event) = active.event_rx.try_recv() {
        active.progress.apply(&event);
        visuals.on_event(&event);
    }

    match active.result_rx.try_recv() {
        Ok(Ok(solution)) => {
            let finished = slot.take().expect("active job checked above");
            if cfg!(debug_assertions) {
                debug_assert_eq!(
                    cube_state.logical, finished.start_cube,
                    "cube changed while the solver was running"
                );
            }
            visuals.finish_success(solution.stats.nodes_expanded, solution.stats.elapsed);
            let table_bytes = PruningTables::global().memory_bytes();
            playback.session = Some(SolutionSession {
                start_cube: finished.start_cube,
                start_cubies: finished.start_cubies,
                solution,
                table_bytes,
                algorithm_label: finished.algorithm.label(),
            });
            playback.cursor = 0;
            playback.playing = false;
            ui_state.solve_error = None;
        }
        Ok(Err(error)) => {
            let nodes = active.progress.nodes;
            let elapsed = active.started.elapsed();
            *slot = None;
            visuals.finish_stopped(nodes, elapsed);
            ui_state.solve_error = Some(error.to_string());
        }
        Err(TryRecvError::Empty) => {}
        Err(TryRecvError::Disconnected) => {
            let nodes = active.progress.nodes;
            let elapsed = active.started.elapsed();
            *slot = None;
            visuals.finish_stopped(nodes, elapsed);
            ui_state.solve_error =
                Some("solver thread stopped without returning a solution".to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cube_core::parse_moves;
    use std::time::{Duration, Instant};

    fn run_worker(
        algorithm: SolverAlgorithm,
        cube: Cube,
    ) -> (Vec<SearchEvent>, SolveProgress, SearchVisuals, Solution) {
        let mut active = begin_solve(algorithm, cube, Vec::new());
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut events = Vec::new();
        let mut visuals = SearchVisuals::default();
        let result = loop {
            while let Ok(event) = active.event_rx.try_recv() {
                active.progress.apply(&event);
                visuals.on_event(&event);
                events.push(event);
            }
            match active.result_rx.try_recv() {
                Ok(result) => break result,
                Err(TryRecvError::Empty) => {
                    assert!(Instant::now() < deadline, "solver worker timed out");
                    // Yield instead of sleeping so the bounded event channel is
                    // drained promptly; the solver reports events with
                    // `try_send`, so a full channel can drop the final event.
                    std::thread::yield_now();
                }
                Err(TryRecvError::Disconnected) => panic!("solver worker disconnected"),
            }
        };

        // Drain any events that arrived just before the result.
        while let Ok(event) = active.event_rx.try_recv() {
            active.progress.apply(&event);
            visuals.on_event(&event);
            events.push(event);
        }

        let solution = result.unwrap_or_else(|error| {
            panic!("{} worker failed: {error}", algorithm.label());
        });
        (events, active.progress, visuals, solution)
    }

    #[test]
    fn worker_thread_solves_and_streams_events() {
        let scramble = parse_moves("R U R' U' F2").unwrap();
        let cube = Cube::from_moves(&scramble);
        let (events, progress, visuals, solution) = run_worker(SolverAlgorithm::TwoPhase, cube);

        let mut check = cube;
        check.apply_moves(&solution.moves);
        assert!(check.is_solved());
        assert!(matches!(
            events.first(),
            Some(SearchEvent::PhaseStarted { phase: 1, .. })
        ));
        assert!(matches!(
            events.last(),
            Some(SearchEvent::SolutionFound { .. })
        ));
        assert!(progress.nodes > 0);

        let phase1 = visuals.phase(1).expect("phase 1 events were captured");
        assert!(phase1.dashboard.sampled_events > 0);
        assert!(phase1.latest_tree().is_some());
        assert_eq!(visuals.total_nodes, solution.stats.nodes_expanded);
    }

    #[test]
    fn bidirectional_worker_streams_both_phases() {
        // A 25-move scramble whose solve needs phase 1 and phase 2.
        let scramble =
            parse_moves("L' B' L' R F2 R L2 R2 D B' L' F B' L U' D U' F D R F2 U2 L' B2 L'")
                .unwrap();
        let cube = Cube::from_moves(&scramble);
        let (events, progress, visuals, solution) =
            run_worker(SolverAlgorithm::Bidirectional, cube);

        let mut check = cube;
        check.apply_moves(&solution.moves);
        assert!(check.is_solved());
        assert_eq!(solution.phases.len(), 2);
        assert_eq!(solution.phases[0].name, "Phase 1 (reach G1)");
        assert_eq!(solution.phases[1].name, "Phase 2 (bidirectional)");
        assert!(matches!(
            events.first(),
            Some(SearchEvent::PhaseStarted {
                phase: 1,
                name: "Phase 1 (reach G1)"
            })
        ));
        assert!(matches!(
            events.last(),
            Some(SearchEvent::SolutionFound { .. })
        ));
        assert!(progress.nodes > 0);
        assert_eq!(visuals.total_nodes, solution.stats.nodes_expanded);
        assert_eq!(visuals.sample_every, VISUAL_SAMPLE_EVERY);

        for phase_id in [1u8, 2] {
            let phase = visuals
                .phase(phase_id)
                .unwrap_or_else(|| panic!("phase {phase_id} events were captured"));
            assert!(phase.dashboard.sampled_events > 0);
            assert!(phase.latest_tree().is_some());
        }
        assert_eq!(visuals.phase(2).unwrap().name, "Phase 2 (bidirectional)");
    }

    #[test]
    fn solver_algorithm_choices_have_distinct_labels() {
        let labels: Vec<&str> = SolverAlgorithm::ALL.iter().map(|a| a.label()).collect();
        assert_eq!(labels.len(), 3);
        let mut unique = labels.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), labels.len());
    }
}
