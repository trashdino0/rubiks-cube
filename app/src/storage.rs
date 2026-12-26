//! Saving and loading scrambles and solutions as JSON, with a bounded on-disk
//! history of recent sessions.

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use bevy::prelude::*;
use cube_core::{Cube, ParseError, ValidationError, format_moves, parse_moves};
use cube_solver::{PhaseSolution, SearchStats, Solution};
use serde::{Deserialize, Serialize};

use crate::geometry::{Cubie, cubies_from_cube};
use crate::playback::SolutionSession;
use crate::solve::SolverAlgorithm;

/// Version written to (and required from) session history files.
pub const HISTORY_VERSION: u32 = 1;
/// Maximum number of sessions kept in the history file (newest first).
pub const HISTORY_LIMIT: usize = 12;

/// A logical cube state in a form that serializes cleanly.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedCube {
    pub cp: [u8; 8],
    pub co: [u8; 8],
    pub ep: [u8; 12],
    pub eo: [u8; 12],
}

impl SavedCube {
    pub fn from_cube(cube: &Cube) -> Self {
        Self {
            cp: cube.cp,
            co: cube.co,
            ep: cube.ep,
            eo: cube.eo,
        }
    }

    pub fn to_cube(&self) -> Result<Cube, StoreError> {
        Cube::new(self.cp, self.co, self.ep, self.eo).map_err(StoreError::InvalidCube)
    }
}

/// One solver phase stored as plain data.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedPhase {
    pub name: String,
    pub start: usize,
    pub end: usize,
    #[serde(default)]
    pub nodes: u64,
    #[serde(default)]
    pub elapsed_nanos: u64,
}

/// A saved solution together with the cube state it starts from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSolution {
    pub start_cube: SavedCube,
    pub moves: String,
    #[serde(default)]
    pub phases: Vec<SavedPhase>,
    #[serde(default)]
    pub nodes_expanded: u64,
    #[serde(default)]
    pub elapsed_nanos: u64,
    #[serde(default)]
    pub table_bytes: usize,
    #[serde(default)]
    pub algorithm_label: String,
}

impl SavedSolution {
    fn from_session(session: &SolutionSession) -> Self {
        let solution = &session.solution;
        Self {
            start_cube: SavedCube::from_cube(&session.start_cube),
            moves: format_moves(&solution.moves),
            phases: solution
                .phases
                .iter()
                .map(|phase| SavedPhase {
                    name: phase.name.to_owned(),
                    start: phase.range.start,
                    end: phase.range.end,
                    nodes: phase.nodes,
                    elapsed_nanos: duration_to_nanos(phase.elapsed),
                })
                .collect(),
            nodes_expanded: solution.stats.nodes_expanded,
            elapsed_nanos: duration_to_nanos(solution.stats.elapsed),
            table_bytes: session.table_bytes,
            algorithm_label: session.algorithm_label.to_owned(),
        }
    }
}

/// A scramble or solved session saved by the app.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSession {
    pub scramble: String,
    /// Stable [`SolverAlgorithm::key`] of the solver.
    pub algorithm: String,
    /// Cube state to display when the session is loaded (the solve's start
    /// state when a solution is attached, else the current state).
    pub cube: SavedCube,
    #[serde(default)]
    pub solution: Option<SavedSolution>,
}

/// Everything needed to put a loaded session back into the app.
#[derive(Clone, Debug)]
pub struct RestoredSession {
    pub scramble: String,
    pub algorithm: Option<SolverAlgorithm>,
    pub cube: Cube,
    pub cubies: Vec<Cubie>,
    pub session: Option<SolutionSession>,
}

impl SavedSession {
    /// Capture the current scramble/solution state for saving.
    pub fn capture(
        scramble: &str,
        algorithm: SolverAlgorithm,
        current_cube: Cube,
        session: Option<&SolutionSession>,
    ) -> Self {
        match session {
            Some(session) => {
                let algorithm_key = SolverAlgorithm::from_label(session.algorithm_label)
                    .unwrap_or(algorithm)
                    .key();
                Self {
                    scramble: scramble.to_owned(),
                    algorithm: algorithm_key.to_owned(),
                    cube: SavedCube::from_cube(&session.start_cube),
                    solution: Some(SavedSolution::from_session(session)),
                }
            }
            None => Self {
                scramble: scramble.to_owned(),
                algorithm: algorithm.key().to_owned(),
                cube: SavedCube::from_cube(&current_cube),
                solution: None,
            },
        }
    }

    /// Parse and validate the session, rebuilding the playback snapshot.
    pub fn restore(&self) -> Result<RestoredSession, StoreError> {
        let algorithm = SolverAlgorithm::from_key(&self.algorithm);
        let current_cube = self.cube.to_cube()?;
        let Some(saved) = &self.solution else {
            return Ok(RestoredSession {
                scramble: self.scramble.clone(),
                algorithm,
                cube: current_cube,
                cubies: cubies_from_cube(&current_cube),
                session: None,
            });
        };

        let start_cube = saved.start_cube.to_cube()?;
        let moves = parse_moves(&saved.moves).map_err(StoreError::InvalidMoves)?;
        let mut check = start_cube;
        check.apply_moves(&moves);
        if !check.is_solved() {
            return Err(StoreError::UnsolvedSolution);
        }

        let mut phases = Vec::with_capacity(saved.phases.len());
        for (index, phase) in saved.phases.iter().enumerate() {
            if phase.start > phase.end || phase.end > moves.len() {
                return Err(StoreError::InvalidPhase { index });
            }
            phases.push(PhaseSolution {
                name: known_phase_name(&phase.name),
                range: phase.start..phase.end,
                nodes: phase.nodes,
                elapsed: nanos_to_duration(phase.elapsed_nanos),
            });
        }
        let label = SolverAlgorithm::from_label(&saved.algorithm_label)
            .map(SolverAlgorithm::label)
            .unwrap_or("Loaded solution");
        let solution = Solution {
            moves,
            phases,
            stats: SearchStats {
                nodes_expanded: saved.nodes_expanded,
                elapsed: nanos_to_duration(saved.elapsed_nanos),
            },
        };
        let cubies = cubies_from_cube(&start_cube);
        let session = SolutionSession {
            start_cube,
            start_cubies: cubies.clone(),
            solution,
            table_bytes: saved.table_bytes,
            algorithm_label: label,
        };
        Ok(RestoredSession {
            scramble: self.scramble.clone(),
            algorithm: algorithm.or_else(|| SolverAlgorithm::from_label(label)),
            cube: start_cube,
            cubies,
            session: Some(session),
        })
    }

    /// Short label of the solver that produced the saved solution.
    pub fn algorithm_label(&self) -> &str {
        self.solution
            .as_ref()
            .map(|solution| solution.algorithm_label.as_str())
            .filter(|label| !label.is_empty())
            .unwrap_or_else(|| {
                SolverAlgorithm::from_key(&self.algorithm)
                    .map(SolverAlgorithm::label)
                    .unwrap_or("Unknown algorithm")
            })
    }

    /// Number of saved solution moves (0 when no solution is attached).
    pub fn move_count(&self) -> usize {
        self.solution
            .as_ref()
            .map_or(0, |solution| solution.moves.split_whitespace().count())
    }

    /// One-line entry for the history list.
    pub fn summary(&self, scramble_chars: usize) -> String {
        let scramble = self.scramble.trim();
        let label = if scramble.is_empty() {
            "solved state".to_owned()
        } else if scramble.chars().count() > scramble_chars {
            let mut short: String = scramble.chars().take(scramble_chars).collect();
            short.push('…');
            short
        } else {
            scramble.to_owned()
        };
        match &self.solution {
            Some(_) => format!("{label} · {} moves", self.move_count()),
            None => format!("{label} · no solution"),
        }
    }

    /// Multi-line tooltip with the full scramble, solution, and stats.
    pub fn details(&self) -> String {
        let mut lines = Vec::new();
        let scramble = self.scramble.trim();
        lines.push(format!(
            "Scramble: {}",
            if scramble.is_empty() {
                "(none)"
            } else {
                scramble
            }
        ));
        lines.push(format!("Algorithm: {}", self.algorithm_label()));
        match &self.solution {
            Some(saved) => {
                lines.push(format!("Solution: {}", saved.moves));
                lines.push(format!(
                    "Length: {} moves · Nodes: {} · Time: {}",
                    self.move_count(),
                    saved.nodes_expanded,
                    format_nanos(saved.elapsed_nanos)
                ));
            }
            None => lines.push("No solution saved (cube state only).".to_owned()),
        }
        lines.join("\n")
    }
}

/// Bounded, newest-first list of saved sessions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionHistory {
    pub version: u32,
    #[serde(default)]
    pub sessions: Vec<SavedSession>,
}

impl Default for SessionHistory {
    fn default() -> Self {
        Self {
            version: HISTORY_VERSION,
            sessions: Vec::new(),
        }
    }
}

impl SessionHistory {
    /// Add a session at the front, replacing an identical earlier entry and
    /// trimming the list to [`HISTORY_LIMIT`].
    pub fn push(&mut self, session: SavedSession) {
        self.sessions.retain(|existing| *existing != session);
        self.sessions.insert(0, session);
        self.sessions.truncate(HISTORY_LIMIT);
    }

    pub fn remove(&mut self, index: usize) -> Option<SavedSession> {
        (index < self.sessions.len()).then(|| self.sessions.remove(index))
    }

    pub fn get(&self, index: usize) -> Option<&SavedSession> {
        self.sessions.get(index)
    }

    pub fn clear(&mut self) {
        self.sessions.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    pub fn len(&self) -> usize {
        self.sessions.len()
    }
}

/// Why a saved session could not be read, parsed, validated, or written.
#[derive(Debug)]
pub enum StoreError {
    Io(std::io::Error),
    Json(serde_json::Error),
    UnsupportedVersion(u32),
    InvalidCube(ValidationError),
    InvalidMoves(ParseError),
    UnsolvedSolution,
    InvalidPhase { index: usize },
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "file error: {error}"),
            Self::Json(error) => write!(f, "invalid session JSON: {error}"),
            Self::UnsupportedVersion(version) => {
                write!(f, "unsupported session file version {version}")
            }
            Self::InvalidCube(error) => write!(f, "invalid cube state: {error}"),
            Self::InvalidMoves(error) => write!(f, "invalid solution moves: {error}"),
            Self::UnsolvedSolution => {
                write!(f, "saved solution does not solve its start state")
            }
            Self::InvalidPhase { index } => {
                write!(f, "saved phase {index} has an out-of-range move span")
            }
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Json(error) => Some(error),
            Self::InvalidCube(error) => Some(error),
            Self::InvalidMoves(error) => Some(error),
            Self::UnsupportedVersion(_) | Self::UnsolvedSolution | Self::InvalidPhase { .. } => {
                None
            }
        }
    }
}

/// Path of the session history file, next to the pruning-table cache in the
/// shared per-user data directory (override with `RUBIKS_CUBE_DATA_DIR`).
pub fn default_history_path() -> PathBuf {
    cube_solver::cache::default_data_dir().join("sessions.json")
}

/// Load the session history, treating a missing file as an empty history.
pub fn load_history(path: &Path) -> Result<SessionHistory, StoreError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(SessionHistory::default());
        }
        Err(error) => return Err(StoreError::Io(error)),
    };
    let history: SessionHistory = serde_json::from_str(&text).map_err(StoreError::Json)?;
    if history.version != HISTORY_VERSION {
        return Err(StoreError::UnsupportedVersion(history.version));
    }
    Ok(history)
}

/// Write the session history as pretty-printed JSON, creating parent folders.
pub fn save_history(path: &Path, history: &SessionHistory) -> Result<(), StoreError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(StoreError::Io)?;
    }
    let text = serde_json::to_string_pretty(history).map_err(StoreError::Json)?;
    std::fs::write(path, text).map_err(StoreError::Io)
}

/// Result message shown below the saved-sessions controls.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionMessage {
    pub text: String,
    pub is_error: bool,
}

/// Bevy resource holding the loaded history and its file path.
#[derive(Resource, Debug)]
pub struct SessionStore {
    pub path: PathBuf,
    pub history: SessionHistory,
    pub message: Option<SessionMessage>,
    /// Problem encountered while reading the history file on startup.
    pub load_error: Option<String>,
}

impl SessionStore {
    /// Load the history from `path`; missing files start empty.
    pub fn load_from(path: PathBuf) -> Self {
        let mut store = Self {
            path,
            history: SessionHistory::default(),
            message: None,
            load_error: None,
        };
        match load_history(&store.path) {
            Ok(history) => store.history = history,
            Err(error) => {
                store.load_error = Some(format!("Could not read saved sessions: {error}"));
            }
        }
        store
    }

    pub fn set_message(&mut self, text: impl Into<String>, is_error: bool) {
        self.message = Some(SessionMessage {
            text: text.into(),
            is_error,
        });
    }
}

impl Default for SessionStore {
    fn default() -> Self {
        Self::load_from(default_history_path())
    }
}

fn known_phase_name(name: &str) -> &'static str {
    match name {
        "Phase 1 (reach G1)" => "Phase 1 (reach G1)",
        "Phase 2 (solve G1)" => "Phase 2 (solve G1)",
        "Phase 2 (bidirectional)" => "Phase 2 (bidirectional)",
        "IDA*" => "IDA*",
        _ => "Phase",
    }
}

fn duration_to_nanos(duration: Duration) -> u64 {
    u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
}

fn nanos_to_duration(nanos: u64) -> Duration {
    Duration::from_nanos(nanos)
}

fn format_nanos(nanos: u64) -> String {
    let seconds = nanos as f64 / 1e9;
    if seconds >= 1.0 {
        format!("{seconds:.2} s")
    } else if seconds >= 0.001 {
        format!("{:.2} ms", seconds * 1e3)
    } else {
        format!("{:.0} us", seconds * 1e6)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    use crossbeam_channel::bounded;
    use cube_solver::{Solver, TwoPhaseSolver};

    fn temp_history_path(tag: &str) -> PathBuf {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "rubiks-session-test-{}-{tag}-{id}.json",
            std::process::id()
        ))
    }

    fn solved_session() -> (Cube, SolutionSession) {
        let scramble = parse_moves("R U R' U' F2").unwrap();
        let start_cube = Cube::from_moves(&scramble);
        let (tx, _rx) = bounded(64);
        let solution = TwoPhaseSolver::new()
            .solve(&start_cube, &tx)
            .expect("two-phase solves the scramble");
        let mut check = start_cube;
        check.apply_moves(&solution.moves);
        assert!(check.is_solved());
        let session = SolutionSession {
            start_cube,
            start_cubies: cubies_from_cube(&start_cube),
            solution,
            table_bytes: 1234,
            algorithm_label: SolverAlgorithm::TwoPhase.label(),
        };
        (start_cube, session)
    }

    #[test]
    fn saved_cube_round_trips_and_rejects_invalid_states() {
        let scramble = parse_moves("R U2 F' L D B2").unwrap();
        let cube = Cube::from_moves(&scramble);
        let saved = SavedCube::from_cube(&cube);
        assert_eq!(saved.to_cube().unwrap(), cube);

        let mut bad = saved;
        bad.ep[0] = bad.ep[1];
        assert!(matches!(bad.to_cube(), Err(StoreError::InvalidCube(_))));
    }

    #[test]
    fn saved_session_round_trips_scramble_and_solution() {
        let (_, session) = solved_session();
        let scramble = "R U R' U' F2";
        let saved = SavedSession::capture(
            scramble,
            SolverAlgorithm::Bidirectional,
            Cube::SOLVED,
            Some(&session),
        );
        assert_eq!(saved.move_count(), session.solution.len());
        assert_eq!(saved.algorithm_label(), SolverAlgorithm::TwoPhase.label());
        assert_eq!(saved.algorithm, SolverAlgorithm::TwoPhase.key());
        assert!(saved.summary(40).contains("moves"));
        assert!(saved.details().contains("R U R' U' F2"));

        let restored = saved.restore().expect("saved session is valid");
        assert_eq!(restored.scramble, scramble);
        assert_eq!(restored.algorithm, Some(SolverAlgorithm::TwoPhase));
        assert_eq!(restored.cube, session.start_cube);
        assert_eq!(restored.cubies.len(), 26);
        let loaded = restored.session.expect("solution restored");
        assert_eq!(loaded.start_cube, session.start_cube);
        assert_eq!(loaded.solution.moves, session.solution.moves);
        assert_eq!(loaded.solution.stats, session.solution.stats);
        assert_eq!(loaded.solution.phases.len(), session.solution.phases.len());
        for (loaded_phase, original) in loaded.solution.phases.iter().zip(&session.solution.phases)
        {
            assert_eq!(loaded_phase.name, original.name);
            assert_eq!(loaded_phase.range, original.range);
            assert_eq!(loaded_phase.nodes, original.nodes);
            assert_eq!(loaded_phase.elapsed, original.elapsed);
        }
        assert_eq!(loaded.table_bytes, session.table_bytes);
        assert_eq!(loaded.algorithm_label, session.algorithm_label);
    }

    #[test]
    fn saved_session_can_store_a_bare_cube() {
        let cube = Cube::from_moves(&parse_moves("R U F").unwrap());
        let saved = SavedSession::capture("R U F", SolverAlgorithm::IdaStar, cube, None);
        assert_eq!(saved.move_count(), 0);
        assert!(saved.summary(40).contains("no solution"));
        let restored = saved.restore().unwrap();
        assert_eq!(restored.cube, cube);
        assert_eq!(restored.cubies.len(), 26);
        assert!(restored.session.is_none());
        assert_eq!(restored.algorithm, Some(SolverAlgorithm::IdaStar));
    }

    #[test]
    fn restore_rejects_tampered_solutions() {
        let (_, session) = solved_session();
        let saved = SavedSession::capture(
            "R U R' U' F2",
            SolverAlgorithm::TwoPhase,
            Cube::SOLVED,
            Some(&session),
        );

        let mut wrong_moves = saved.clone();
        wrong_moves.solution.as_mut().unwrap().moves = "U".to_owned();
        assert!(matches!(
            wrong_moves.restore(),
            Err(StoreError::UnsolvedSolution)
        ));

        let mut bad_moves = saved.clone();
        bad_moves.solution.as_mut().unwrap().moves = "R X".to_owned();
        assert!(matches!(
            bad_moves.restore(),
            Err(StoreError::InvalidMoves(_))
        ));

        let mut bad_phase = saved.clone();
        bad_phase.solution.as_mut().unwrap().phases[0].end = 999;
        assert!(matches!(
            bad_phase.restore(),
            Err(StoreError::InvalidPhase { index: 0 })
        ));

        let mut bad_cube = saved;
        bad_cube.cube.cp[0] = 99;
        assert!(matches!(
            bad_cube.restore(),
            Err(StoreError::InvalidCube(_))
        ));
    }

    #[test]
    fn history_persists_round_trips_and_is_bounded() {
        let path = temp_history_path("round-trip");
        let (_, session) = solved_session();
        let mut history = SessionHistory::default();
        for index in 0..(HISTORY_LIMIT + 3) {
            let saved = SavedSession::capture(
                &format!("R U R' U' F2 {index}"),
                SolverAlgorithm::TwoPhase,
                session.start_cube,
                Some(&session),
            );
            history.push(saved);
        }
        assert_eq!(history.len(), HISTORY_LIMIT);

        // Pushing an existing entry moves it to the front without duplicating.
        let duplicate = history.sessions[HISTORY_LIMIT - 1].clone();
        history.push(duplicate.clone());
        assert_eq!(history.len(), HISTORY_LIMIT);
        assert_eq!(history.sessions[0], duplicate);

        save_history(&path, &history).expect("write history");
        let loaded = load_history(&path).expect("read history");
        assert_eq!(loaded, history);

        let mut loaded = loaded;
        let removed = loaded.remove(0).expect("remove first");
        assert_eq!(removed, duplicate);
        assert_eq!(loaded.len(), HISTORY_LIMIT - 1);
        loaded.clear();
        assert!(loaded.is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn missing_history_starts_empty_and_bad_versions_are_rejected() {
        let path = temp_history_path("missing");
        let history = load_history(&path).expect("missing file is an empty history");
        assert!(history.is_empty());

        let bad_path = temp_history_path("version");
        std::fs::write(&bad_path, r#"{"version": 99, "sessions": []}"#).unwrap();
        assert!(matches!(
            load_history(&bad_path),
            Err(StoreError::UnsupportedVersion(99))
        ));
        let _ = std::fs::remove_file(&bad_path);

        let malformed_path = temp_history_path("malformed");
        std::fs::write(&malformed_path, "{ not json").unwrap();
        assert!(matches!(
            load_history(&malformed_path),
            Err(StoreError::Json(_))
        ));
        let _ = std::fs::remove_file(&malformed_path);
    }

    #[test]
    fn history_file_creates_parent_folders() {
        let dir = std::env::temp_dir().join(format!(
            "rubiks-session-dir-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        ));
        let path = dir.join("nested").join("sessions.json");
        let mut history = SessionHistory::default();
        history.push(SavedSession::capture(
            "",
            SolverAlgorithm::TwoPhase,
            Cube::SOLVED,
            None,
        ));
        save_history(&path, &history).expect("create folders and write");
        assert!(path.is_file());
        assert_eq!(load_history(&path).unwrap(), history);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_history_path_ends_with_sessions_json() {
        let path = default_history_path();
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some("sessions.json")
        );
    }

    #[test]
    fn solver_keys_and_labels_round_trip() {
        for algorithm in SolverAlgorithm::ALL {
            assert_eq!(SolverAlgorithm::from_key(algorithm.key()), Some(algorithm));
            assert_eq!(
                SolverAlgorithm::from_label(algorithm.label()),
                Some(algorithm)
            );
        }
        assert_eq!(SolverAlgorithm::from_key("unknown"), None);
        assert_eq!(SolverAlgorithm::from_label("unknown"), None);
    }
}
