//! Milestone 7 acceptance tests for the custom bidirectional solver.

use std::process::Command;

use crossbeam_channel::{bounded, unbounded};
use cube_core::{Cube, Move, ValidationError, parse_moves};
use cube_solver::{
    BidirectionalSolver, NEAR_SOLVED_RADIUS, SearchEvent, Solution, SolveError, Solver,
};
use proptest::prelude::*;
use rand::{RngExt, SeedableRng, rngs::StdRng};

fn verify_solution(cube: &Cube, solution: &Solution) {
    let mut check = *cube;
    check.apply_moves(&solution.moves);
    assert!(
        check.is_solved(),
        "solution does not solve the cube: {:?}",
        solution.moves
    );

    assert_eq!(solution.len(), solution.moves.len());
    assert_eq!(solution.is_empty(), solution.moves.is_empty());
    for (index, pair) in solution.moves.windows(2).enumerate() {
        assert_ne!(
            pair[0].face(),
            pair[1].face(),
            "moves {index} and {} share a face: {:?}",
            index + 1,
            solution.moves
        );
    }

    let mut next = 0usize;
    for phase in &solution.phases {
        assert_eq!(phase.range.start, next, "phase ranges must be contiguous");
        assert!(!phase.range.is_empty(), "empty phases should be omitted");
        assert!(phase.range.end <= solution.moves.len());
        assert!(!phase.name.is_empty());
        next = phase.range.end;
    }
    assert_eq!(
        next,
        solution.moves.len(),
        "phase ranges must cover all moves"
    );

    if solution.is_empty() {
        assert_eq!(solution.stats.nodes_expanded, 0);
    } else {
        assert!(solution.stats.nodes_expanded > 0);
    }
}

fn solve_checked(solver: &dyn Solver, cube: &Cube) -> Solution {
    let (tx, _rx) = bounded(64);
    let solution = solver
        .solve(cube, &tx)
        .unwrap_or_else(|error| panic!("{} failed: {error}", solver.name()));
    verify_solution(cube, &solution);
    solution
}

fn verify_event_stream(solution: &Solution, events: &[SearchEvent]) {
    assert!(
        matches!(events.first(), Some(SearchEvent::PhaseStarted { .. })),
        "first event should be PhaseStarted, got {:?}",
        events.first()
    );
    let solution_found = events
        .iter()
        .filter(|event| matches!(event, SearchEvent::SolutionFound { .. }))
        .count();
    assert_eq!(solution_found, 1, "expected exactly one SolutionFound");

    let Some(SearchEvent::SolutionFound { moves, nodes, .. }) = events.last() else {
        panic!(
            "last event should be SolutionFound, got {:?}",
            events.last()
        );
    };
    assert_eq!(moves, &solution.moves);
    assert_eq!(*nodes, solution.stats.nodes_expanded);
}

fn random_g1_cube(rng: &mut StdRng, length: usize) -> Cube {
    let scramble: Vec<Move> = (0..length)
        .map(|_| Move::G1_MOVES[rng.random_range(0..Move::G1_MOVES.len())])
        .collect();
    let cube = Cube::from_moves(&scramble);
    assert!(cube.is_in_g1());
    cube
}

#[test]
fn solved_cube_needs_no_moves() {
    let solver = BidirectionalSolver::new();
    let (tx, rx) = unbounded();
    let solution = solver.solve(&Cube::SOLVED, &tx).expect("solved cube");
    drop(tx);
    let events: Vec<_> = rx.try_iter().collect();

    verify_solution(&Cube::SOLVED, &solution);
    verify_event_stream(&solution, &events);
    assert!(solution.moves.is_empty());
    assert!(solution.phases.is_empty());
    assert_eq!(solution.stats.nodes_expanded, 0);
    assert!(matches!(
        &events[0],
        SearchEvent::PhaseStarted {
            phase: 1,
            name: "Phase 1 (reach G1)"
        }
    ));
}

#[test]
fn bidirectional_solves_random_cubes() {
    let solver = BidirectionalSolver::new();
    let parity_solver = BidirectionalSolver::new().with_target_depth(20);
    let mut rng = StdRng::seed_from_u64(0xB1D1_2026);
    let count = 100;
    let limit = 24;
    let mut total_len = 0usize;
    let mut parity_total_len = 0usize;

    for index in 0..count {
        let cube = Cube::random(&mut rng);

        let solution = solve_checked(&solver, &cube);
        let len = solution.len();
        assert!(
            len <= limit,
            "cube {index} took {len} moves (max {limit}): {:?}",
            solution.moves
        );
        assert!(solution.phases.len() <= 2);
        for phase in &solution.phases {
            assert!(
                phase.name == "Phase 1 (reach G1)" || phase.name == "Phase 2 (bidirectional)",
                "unexpected phase name {:?}",
                phase.name
            );
        }
        total_len += len;

        // The target-20 configuration should match two-phase's solution-length
        // profile on the same cube.
        let parity_solution = solve_checked(&parity_solver, &cube);
        assert!(parity_solution.len() <= limit);
        parity_total_len += parity_solution.len();
    }

    let mean = total_len as f64 / count as f64;
    let parity_mean = parity_total_len as f64 / count as f64;
    assert!(
        mean <= 22.0,
        "mean solution length {mean:.2} is too high (target is 21)"
    );
    assert!(
        parity_mean <= 21.5,
        "target-20 mean solution length {parity_mean:.2} is too high"
    );
}

#[test]
fn bidirectional_solves_g1_states_directly_in_phase_two() {
    let solver = BidirectionalSolver::new();
    let mut rng = StdRng::seed_from_u64(0x61B1_2026);
    let mut tested = 0;
    let mut beyond_ball = 0;

    while tested < 20 {
        let cube = random_g1_cube(&mut rng, 40);
        if cube.is_solved() {
            continue;
        }

        let solution = solve_checked(&solver, &cube);
        assert_eq!(
            solution.phases.len(),
            1,
            "a G1 root should only need phase 2: {:?}",
            solution.phases
        );
        assert_eq!(solution.phases[0].name, "Phase 2 (bidirectional)");
        assert_eq!(solution.phases[0].range, 0..solution.len());
        assert!(
            solution.len() <= 18,
            "the G1 diameter is 18, got {}: {:?}",
            solution.len(),
            solution.moves
        );
        if solution.len() > NEAR_SOLVED_RADIUS as usize {
            beyond_ball += 1;
        }
        tested += 1;
    }
    assert_eq!(
        beyond_ball, tested,
        "these random G1 states should need a forward search beyond the root lookup"
    );
}

#[test]
fn g1_root_event_stream_uses_root_zero() {
    let mut rng = StdRng::seed_from_u64(0x6100_2026);
    let cube = random_g1_cube(&mut rng, 40);
    assert!(!cube.is_solved());
    let solver = BidirectionalSolver::new().with_sample_every(8);
    let (tx, rx) = unbounded();
    let solution = solver.solve(&cube, &tx).expect("solve G1 root");
    drop(tx);
    let events: Vec<_> = rx.try_iter().collect();

    verify_solution(&cube, &solution);
    verify_event_stream(&solution, &events);
    assert!(events.len() > 2, "expected sampled node events");
    assert!(matches!(
        &events[0],
        SearchEvent::PhaseStarted {
            phase: 2,
            name: "Phase 2 (bidirectional)"
        }
    ));
    let mut node_events = 0;
    for event in &events {
        match event {
            SearchEvent::PhaseStarted { phase, name } => {
                assert_eq!(*phase, 2);
                assert_eq!(*name, "Phase 2 (bidirectional)");
            }
            SearchEvent::DepthIncreased { phase, root, .. } => {
                assert_eq!(*phase, 2);
                assert_eq!(*root, 0);
            }
            SearchEvent::NodeExpanded {
                phase,
                root,
                depth,
                last_move,
                path,
                sample_weight,
                ..
            } => {
                assert_eq!(*phase, 2);
                assert_eq!(*root, 0);
                assert_eq!(*sample_weight, 8);
                assert_eq!(path.len(), *depth as usize);
                assert_eq!(*last_move, path.as_slice().last().copied());
                node_events += 1;
            }
            SearchEvent::SolutionFound { .. } => {}
        }
    }
    assert!(node_events > 0);
}

#[test]
fn bidirectional_event_stream_is_sampled_and_ordered() {
    let sample_every = 32;
    let solver = BidirectionalSolver::new().with_sample_every(sample_every);
    let mut rng = StdRng::seed_from_u64(0xB1D1_E7E7);
    let cube = Cube::random(&mut rng);
    let (tx, rx) = unbounded();
    let solution = solver.solve(&cube, &tx).expect("solve");
    drop(tx);
    let events: Vec<_> = rx.try_iter().collect();

    verify_solution(&cube, &solution);
    verify_event_stream(&solution, &events);

    let phase_starts: Vec<(u8, &'static str)> = events
        .iter()
        .filter_map(|event| match event {
            SearchEvent::PhaseStarted { phase, name } => Some((*phase, *name)),
            _ => None,
        })
        .collect();
    assert_eq!(
        phase_starts,
        vec![(1, "Phase 1 (reach G1)"), (2, "Phase 2 (bidirectional)")]
    );

    let mut previous_nodes = 0u64;
    let mut node_events = 0usize;
    let mut sampled_phases = [false; 3];
    let mut depth_phases = [false; 3];
    let mut last_phase2_depth_root: Option<u32> = None;
    let mut last_phase2_node_root: Option<u32> = None;
    for event in &events {
        match event {
            SearchEvent::NodeExpanded {
                phase,
                root,
                depth,
                last_move,
                path,
                nodes,
                sample_weight,
                ..
            } => {
                assert_eq!((nodes - 1) % sample_every, 0, "unsampled node event");
                assert!(nodes > &previous_nodes);
                previous_nodes = *nodes;
                node_events += 1;
                sampled_phases[*phase as usize] = true;

                assert_eq!(*sample_weight, sample_every);
                assert_eq!(path.len(), *depth as usize);
                assert_eq!(*last_move, path.as_slice().last().copied());
                match *phase {
                    1 => assert_eq!(*root, 0, "phase 1 uses a single root"),
                    2 => {
                        if let Some(previous) = last_phase2_node_root {
                            assert!(*root >= previous, "phase 2 roots must not move backwards");
                        }
                        last_phase2_node_root = Some(*root);
                    }
                    other => panic!("unexpected phase {other}"),
                }
            }
            SearchEvent::DepthIncreased { phase, root, .. } => {
                depth_phases[*phase as usize] = true;
                match *phase {
                    1 => assert_eq!(*root, 0, "phase 1 uses a single root"),
                    2 => {
                        if let Some(previous) = last_phase2_depth_root {
                            assert!(*root >= previous, "phase 2 roots must not move backwards");
                        }
                        last_phase2_depth_root = Some(*root);
                    }
                    other => panic!("unexpected phase {other}"),
                }
            }
            _ => {}
        }
    }

    assert!(node_events > 1);
    let total = solution.stats.nodes_expanded;
    assert_eq!(
        previous_nodes,
        1 + ((total - 1) / sample_every) * sample_every
    );
    assert!(
        sampled_phases[1] && sampled_phases[2],
        "both phases should expand sampled nodes: {sampled_phases:?}"
    );
    assert!(
        depth_phases[1] && depth_phases[2],
        "both phases should report depth bounds: {depth_phases:?}"
    );
}

#[test]
fn bidirectional_rejects_invalid_states() {
    let solver = BidirectionalSolver::new();
    let swapped = Cube {
        cp: [1, 0, 2, 3, 4, 5, 6, 7],
        ..Cube::SOLVED
    };
    assert_eq!(
        swapped.validate(),
        Err(ValidationError::PermutationParity {
            corners: cube_core::Parity::Odd,
            edges: cube_core::Parity::Even,
        })
    );
    let twisted = Cube {
        co: [1, 0, 0, 0, 0, 0, 0, 0],
        ..Cube::SOLVED
    };

    for cube in [swapped, twisted] {
        let expected = cube.validate().unwrap_err();
        let (tx, rx) = unbounded();
        let error = solver.solve(&cube, &tx).unwrap_err();
        drop(tx);
        assert_eq!(error, SolveError::InvalidState(expected));
        assert!(error.to_string().contains("invalid cube state"));
        assert!(
            rx.try_iter().next().is_none(),
            "invalid input must not emit events"
        );
    }
}

#[test]
fn bidirectional_search_limits_return_limit_exceeded() {
    let mut rng = StdRng::seed_from_u64(11);
    let cube = Cube::random(&mut rng);

    let node_limited = BidirectionalSolver::new().with_max_nodes(1);
    let (tx, rx) = unbounded();
    match node_limited.solve(&cube, &tx) {
        Err(SolveError::LimitExceeded { depth, nodes }) => {
            assert!(depth <= 24);
            assert!(nodes >= 2);
        }
        other => panic!("expected LimitExceeded, got {other:?}"),
    }
    drop(tx);
    assert!(
        !rx.try_iter()
            .any(|event| matches!(event, SearchEvent::SolutionFound { .. }))
    );

    // A zero phase-2 cap means a non-G1 root can only succeed if phase 1
    // itself reaches solved; a random cube should not, within 21 moves.
    let phase2_limited = BidirectionalSolver::new()
        .with_target_depth(21)
        .with_max_depth(21)
        .with_phase2_limit(0);
    let (tx, _rx) = bounded(16);
    match phase2_limited.solve(&cube, &tx) {
        Err(SolveError::LimitExceeded { depth, nodes }) => {
            assert_eq!(depth, 21);
            assert!(nodes > 0);
        }
        other => panic!("expected LimitExceeded, got {other:?}"),
    }
}

#[test]
fn full_or_disconnected_event_channels_never_block_the_solver() {
    let cube = Cube::from_moves(&parse_moves("R U R' U' F2").unwrap());
    let solver = BidirectionalSolver::new();

    // Disconnected receiver: try_send fails immediately.
    let (tx, rx) = bounded(1);
    drop(rx);
    verify_solution(&cube, &solver.solve(&cube, &tx).expect("no receiver"));

    // Receiver alive but never read: the channel fills after one event and
    // all later events are dropped instead of blocking the search.
    let (tx, _rx) = bounded(1);
    verify_solution(&cube, &solver.solve(&cube, &tx).expect("full channel"));
}

fn cli_command() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_cube-solver"));
    // Keep CLI test runs from touching the real per-user pruning-table cache.
    command.env(
        "RUBIKS_CUBE_DATA_DIR",
        std::env::temp_dir().join(format!("cube-solver-cli-tests-{}", std::process::id())),
    );
    command
}

#[test]
fn cli_solves_bidirectional_scrambles() {
    let output = cli_command()
        .args(["--algo", "bidirectional", "R", "U", "R'", "U'"])
        .output()
        .expect("run cube-solver");
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("utf-8 stdout");
    assert!(stdout.contains("Solver:   Bidirectional"), "{stdout}");
    assert!(stdout.contains("Verified: solved"), "{stdout}");

    let output = cli_command()
        .args([
            "--algo",
            "bidi",
            "--random",
            "1",
            "--target-depth",
            "21",
            "--max-depth",
            "24",
        ])
        .output()
        .expect("run cube-solver");
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("utf-8 stdout");
    assert!(stdout.contains("Solver:   Bidirectional"), "{stdout}");
    assert!(stdout.contains("Phases:"), "{stdout}");
    assert!(stdout.contains("Phase 2 (bidirectional)"), "{stdout}");
    assert!(stdout.contains("Verified: solved"), "{stdout}");

    let output = cli_command()
        .args(["--help"])
        .output()
        .expect("run cube-solver --help");
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("utf-8 stdout");
    assert!(stdout.contains("bidirectional"), "{stdout}");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(16))]
    #[test]
    fn bidirectional_solves_random_short_scrambles(
        seed in any::<u64>(),
        length in 0usize..=12,
    ) {
        let mut rng = StdRng::seed_from_u64(seed);
        let scramble = Cube::random_scramble(&mut rng, length);
        let cube = Cube::from_moves(&scramble);
        let solver = BidirectionalSolver::new();
        let (tx, _rx) = bounded(16);
        let result = solver.solve(&cube, &tx);
        prop_assert!(result.is_ok(), "bidirectional failed: {:?}", result.err());
        let solution = result.unwrap();
        let mut check = cube;
        check.apply_moves(&solution.moves);
        prop_assert!(check.is_solved());
        prop_assert!(solution.len() <= 24);
    }
}
