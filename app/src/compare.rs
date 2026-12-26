//! In-app side-by-side solver comparison on the current cube state.
//!
//! A worker thread runs two-phase, bidirectional, and (bounded) IDA* one after
//! another, so timings do not compete for CPU. Shared tables and the
//! near-solved ball are warmed up once before any timed solve.

use std::time::{Duration, Instant};

use bevy::prelude::*;
use crossbeam_channel::{Receiver, TryRecvError, bounded};
use cube_core::{Cube, Move};
use cube_solver::{
    BidirectionalSolver, IdaStarSolver, SearchEvent, SolveError, Solver, TwoPhaseSolver,
};

use crate::solve::SolverAlgorithm;

/// Depth limit for IDA* inside the comparison panel.
pub const COMPARE_IDA_MAX_DEPTH: u8 = 8;
/// Node limit for IDA* inside the comparison panel.
pub const COMPARE_IDA_MAX_NODES: u64 = 1_000_000;

/// Measured cost of one solve.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompareMetrics {
    pub moves: usize,
    pub elapsed: Duration,
    pub nodes: u64,
}

/// Result of one solver in a comparison run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompareOutcome {
    Solved(CompareMetrics),
    LimitExceeded {
        depth: u8,
        nodes: u64,
        elapsed: Duration,
    },
    Failed(String),
}

impl CompareOutcome {
    pub fn metrics(&self) -> Option<&CompareMetrics> {
        match self {
            Self::Solved(metrics) => Some(metrics),
            _ => None,
        }
    }

    /// Wall time spent before the solver succeeded or hit its limit.
    pub fn elapsed(&self) -> Option<Duration> {
        match self {
            Self::Solved(metrics) => Some(metrics.elapsed),
            Self::LimitExceeded { elapsed, .. } => Some(*elapsed),
            Self::Failed(_) => None,
        }
    }

    /// Nodes expanded before the solver succeeded or hit its limit.
    pub fn nodes(&self) -> Option<u64> {
        match self {
            Self::Solved(metrics) => Some(metrics.nodes),
            Self::LimitExceeded { nodes, .. } => Some(*nodes),
            Self::Failed(_) => None,
        }
    }

    /// Short status line for the result card.
    pub fn status_text(&self) -> String {
        match self {
            Self::Solved(metrics) => format!("solved in {} moves", metrics.moves),
            Self::LimitExceeded { depth, nodes, .. } => {
                format!(
                    "limit exceeded (depth {depth}, {} nodes)",
                    format_thousands(*nodes)
                )
            }
            Self::Failed(message) => format!("failed: {message}"),
        }
    }
}

/// One algorithm's outcome in a comparison run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompareEntry {
    pub algorithm: SolverAlgorithm,
    pub outcome: CompareOutcome,
}

/// State and background worker for the comparison panel.
#[derive(Resource, Default)]
pub struct CompareJob {
    /// State the current (or most recent) comparison ran on.
    pub cube: Option<Cube>,
    pending: Option<Receiver<CompareEntry>>,
    pub results: Vec<CompareEntry>,
    pub running: bool,
    pub started: Option<Instant>,
}

impl CompareJob {
    /// Start a new comparison on `cube`, replacing any previous job/results.
    pub fn begin(&mut self, cube: Cube) {
        self.pending = None;
        self.results.clear();
        self.cube = Some(cube);
        self.running = true;
        self.started = Some(Instant::now());

        let (tx, rx) = bounded::<CompareEntry>(SolverAlgorithm::ALL.len());
        std::thread::spawn(move || {
            warm_up();
            for algorithm in SolverAlgorithm::ALL {
                let outcome = run_one(algorithm, &cube);
                let entry = CompareEntry { algorithm, outcome };
                if tx.send(entry).is_err() {
                    break;
                }
            }
        });
        self.pending = Some(rx);
    }

    /// Stop waiting for the active comparison. The worker exits after its
    /// current solve; partial results stay visible.
    pub fn cancel(&mut self) {
        self.pending = None;
        self.running = false;
    }

    /// Drain finished entries without blocking. Call every frame (and in tests).
    pub fn poll(&mut self) {
        loop {
            let message = match self.pending.as_ref() {
                Some(rx) => rx.try_recv(),
                None => {
                    self.running = false;
                    break;
                }
            };
            match message {
                Ok(entry) => self.results.push(entry),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.running = false;
                    self.pending = None;
                    break;
                }
            }
        }
    }

    pub fn result(&self, algorithm: SolverAlgorithm) -> Option<&CompareEntry> {
        self.results
            .iter()
            .find(|entry| entry.algorithm == algorithm)
    }

    /// True when the cube has changed since the comparison was started.
    pub fn is_stale(&self, cube: &Cube) -> bool {
        self.cube.is_some_and(|saved| saved != *cube)
    }

    /// Wall time since the comparison was started.
    pub fn elapsed(&self) -> Duration {
        self.started.map_or(Duration::ZERO, |start| start.elapsed())
    }
}

/// Bevy system that folds worker results into [`CompareJob`].
pub fn poll_compare(mut compare: ResMut<CompareJob>) {
    compare.poll();
}

/// Build the shared tables and near-solved ball before any timed solve.
fn warm_up() {
    let warm_cube = Cube::from_moves(&[Move::R2]);
    let (tx, rx) = bounded::<SearchEvent>(1);
    drop(rx);
    let _ = TwoPhaseSolver::new().solve(&warm_cube, &tx);
    let _ = BidirectionalSolver::new().solve(&warm_cube, &tx);
    let _ = IdaStarSolver::new().solve(&warm_cube, &tx);
}

fn run_one(algorithm: SolverAlgorithm, cube: &Cube) -> CompareOutcome {
    let (tx, rx) = bounded::<SearchEvent>(1);
    drop(rx);

    let solver: Box<dyn Solver> = match algorithm {
        SolverAlgorithm::TwoPhase => Box::new(TwoPhaseSolver::new()),
        SolverAlgorithm::Bidirectional => Box::new(BidirectionalSolver::new()),
        SolverAlgorithm::IdaStar => Box::new(
            IdaStarSolver::new()
                .with_max_depth(COMPARE_IDA_MAX_DEPTH)
                .with_max_nodes(COMPARE_IDA_MAX_NODES),
        ),
    };

    let started = Instant::now();
    let result = solver.solve(cube, &tx);
    let elapsed = started.elapsed();

    match result {
        Ok(solution) => {
            let mut check = *cube;
            check.apply_moves(&solution.moves);
            if !check.is_solved() {
                return CompareOutcome::Failed("solver returned an invalid solution".to_owned());
            }
            CompareOutcome::Solved(CompareMetrics {
                moves: solution.len(),
                elapsed,
                nodes: solution.stats.nodes_expanded,
            })
        }
        Err(SolveError::LimitExceeded { depth, nodes }) => CompareOutcome::LimitExceeded {
            depth,
            nodes,
            elapsed,
        },
        Err(SolveError::InvalidState(error)) => CompareOutcome::Failed(error.to_string()),
    }
}

fn format_thousands(value: u64) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;
    use cube_core::parse_moves;
    use rand::{SeedableRng, rngs::StdRng};

    fn wait_for(compare: &mut CompareJob) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while compare.running {
            compare.poll();
            if !compare.running {
                break;
            }
            assert!(Instant::now() < deadline, "comparison worker timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
        compare.poll();
    }

    #[test]
    fn compares_all_three_solvers_on_a_shallow_scramble() {
        let cube = Cube::from_moves(&parse_moves("R U R' U'").unwrap());
        let mut compare = CompareJob::default();
        compare.begin(cube);
        assert!(compare.running);
        assert!(compare.results.is_empty());
        wait_for(&mut compare);

        assert!(!compare.running);
        assert_eq!(compare.results.len(), SolverAlgorithm::ALL.len());
        for algorithm in SolverAlgorithm::ALL {
            let entry = compare
                .result(algorithm)
                .unwrap_or_else(|| panic!("missing result for {}", algorithm.label()));
            let metrics = entry.outcome.metrics().unwrap_or_else(|| {
                panic!("{} did not solve: {:?}", algorithm.label(), entry.outcome)
            });
            assert!(metrics.moves > 0);
            assert!(metrics.nodes > 0);
        }
        let ida = compare
            .result(SolverAlgorithm::IdaStar)
            .unwrap()
            .outcome
            .metrics()
            .unwrap();
        assert_eq!(ida.moves, 4, "IDA* should find the 4-move optimum");
        assert!(!compare.is_stale(&cube));
        assert!(compare.is_stale(&Cube::SOLVED));
    }

    #[test]
    fn random_cube_hits_the_ida_limit_but_phase_solvers_succeed() {
        let mut rng = StdRng::seed_from_u64(0xC0FF_EE00);
        let cube = Cube::random(&mut rng);
        let mut compare = CompareJob::default();
        compare.begin(cube);
        wait_for(&mut compare);

        for algorithm in [SolverAlgorithm::TwoPhase, SolverAlgorithm::Bidirectional] {
            let outcome = &compare.result(algorithm).unwrap().outcome;
            let metrics = outcome
                .metrics()
                .unwrap_or_else(|| panic!("{} failed: {outcome:?}", algorithm.label()));
            assert!(metrics.moves <= 24);
            assert!(metrics.nodes > 0);
        }
        let ida = &compare.result(SolverAlgorithm::IdaStar).unwrap().outcome;
        assert!(
            matches!(ida, CompareOutcome::LimitExceeded { .. }),
            "random cube should hit IDA* limits, got {ida:?}"
        );
        assert!(ida.status_text().contains("limit exceeded"));
    }

    #[test]
    fn cancel_and_restart_reset_the_job() {
        let cube = Cube::from_moves(&parse_moves("R2").unwrap());
        let mut compare = CompareJob::default();
        compare.begin(cube);
        compare.cancel();
        assert!(!compare.running);
        compare.poll();
        assert!(!compare.running);

        compare.begin(cube);
        wait_for(&mut compare);
        assert_eq!(compare.results.len(), SolverAlgorithm::ALL.len());
        assert!(compare.result(SolverAlgorithm::TwoPhase).is_some());
    }

    #[test]
    fn outcome_status_text_is_compact() {
        let solved = CompareOutcome::Solved(CompareMetrics {
            moves: 7,
            elapsed: Duration::from_millis(3),
            nodes: 1_234,
        });
        assert_eq!(solved.status_text(), "solved in 7 moves");
        assert_eq!(solved.elapsed(), Some(Duration::from_millis(3)));
        assert_eq!(solved.nodes(), Some(1_234));
        let limited = CompareOutcome::LimitExceeded {
            depth: 8,
            nodes: 1_000_000,
            elapsed: Duration::from_millis(250),
        };
        assert_eq!(
            limited.status_text(),
            "limit exceeded (depth 8, 1,000,000 nodes)"
        );
        assert_eq!(limited.elapsed(), Some(Duration::from_millis(250)));
        assert_eq!(limited.nodes(), Some(1_000_000));
        assert_eq!(
            CompareOutcome::Failed("boom".to_owned()).status_text(),
            "failed: boom"
        );
        assert!(limited.metrics().is_none());
        assert!(
            CompareOutcome::Failed("boom".to_owned())
                .elapsed()
                .is_none()
        );
        assert!(CompareOutcome::Failed("boom".to_owned()).nodes().is_none());
    }
}
