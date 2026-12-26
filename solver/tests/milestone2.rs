//! Milestone 2 acceptance tests for the solver crate: pruning tables (unit
//! tested in the crate) and the public solver/CLI behavior end to end.

use std::collections::HashSet;
use std::process::Command;

use crossbeam_channel::{bounded, unbounded};
use cube_core::{Cube, Move, ValidationError, parse_moves};
use cube_solver::{IdaStarSolver, SearchEvent, Solution, SolveError, Solver, TwoPhaseSolver};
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

    for index in 0..solution.moves.len() {
        let phase = solution
            .phase_of(index)
            .expect("every move should belong to a phase");
        assert!(phase.range.contains(&index));
    }
    assert!(solution.phase_of(solution.moves.len()).is_none());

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

#[test]
fn solved_cube_needs_no_moves() {
    let ida = IdaStarSolver::new();
    let two_phase = TwoPhaseSolver::new();
    let solvers: [&dyn Solver; 2] = [&ida, &two_phase];

    for solver in solvers {
        let (tx, rx) = unbounded();
        let solution = solver.solve(&Cube::SOLVED, &tx).expect("solved cube");
        drop(tx);
        let events: Vec<_> = rx.try_iter().collect();

        verify_solution(&Cube::SOLVED, &solution);
        verify_event_stream(&solution, &events);
        assert!(solution.moves.is_empty());
        assert!(solution.phases.is_empty());
        assert_eq!(solution.stats.nodes_expanded, 0);
    }
}

#[test]
fn ida_star_finds_known_optimal_solutions() {
    let solver = IdaStarSolver::new();
    let cases = [
        ("R", 1usize),
        ("R2", 1),
        ("R U", 2),
        ("R U R' U'", 4),
        ("R U R' U' F2", 5),
    ];

    for (scramble, expected_len) in cases {
        let cube = Cube::from_moves(&parse_moves(scramble).unwrap());
        let solution = solve_checked(&solver, &cube);
        assert_eq!(
            solution.len(),
            expected_len,
            "scramble {scramble:?} was solved by {:?}",
            solution.moves
        );
        assert_eq!(solution.phases.len(), 1);
        assert_eq!(solution.phases[0].name, "IDA*");
        assert_eq!(solution.phases[0].range, 0..expected_len);
    }
}

#[test]
fn ida_star_is_optimal_on_depth_three_states() {
    // Breadth-first search from solved gives the true distance of every state
    // up to depth three.
    let mut seen = HashSet::new();
    seen.insert(Cube::SOLVED);
    let mut frontier = vec![Cube::SOLVED];
    let mut depth_three = Vec::new();

    for depth in 1..=3u8 {
        let mut next = Vec::new();
        for cube in &frontier {
            for m in Move::ALL {
                let mut neighbour = *cube;
                neighbour.apply(m);
                if seen.insert(neighbour) {
                    next.push(neighbour);
                    if depth == 3 {
                        depth_three.push(neighbour);
                    }
                }
            }
        }
        frontier = next;
    }

    assert!(depth_three.len() > 100);
    let step = (depth_three.len() / 8).max(1);
    let solver = IdaStarSolver::new();
    for &cube in depth_three.iter().step_by(step).take(8) {
        let solution = solve_checked(&solver, &cube);
        assert_eq!(
            solution.len(),
            3,
            "depth-three state was solved by {:?}",
            solution.moves
        );
    }
}

#[test]
fn ida_star_solves_random_scrambles_up_to_eight_moves() {
    let solver = IdaStarSolver::new();
    let mut rng = StdRng::seed_from_u64(0x1DA_57A2);

    for case in 0..25 {
        let scramble = Cube::random_scramble(&mut rng, 8);
        let cube = Cube::from_moves(&scramble);
        let solution = solve_checked(&solver, &cube);
        assert!(
            solution.len() <= 8,
            "case {case}: scramble of 8 moves needed {} moves",
            solution.len()
        );
    }
}

#[test]
fn two_phase_solves_random_cubes_in_about_twenty_moves() {
    let solver = TwoPhaseSolver::new();
    let mut rng = StdRng::seed_from_u64(0xC0BE_2026);
    let count = 100;
    let limit = 24;
    let mut total_len = 0usize;
    let mut max_len = 0usize;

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
            assert!(phase.name.starts_with("Phase "));
        }
        total_len += len;
        max_len = max_len.max(len);
    }

    let mean = total_len as f64 / count as f64;
    assert!(
        mean <= 22.0,
        "mean solution length {mean:.2} is too high (max {max_len})"
    );
}

#[test]
fn two_phase_merges_same_face_moves_across_the_phase_boundary() {
    let solver = TwoPhaseSolver::new();
    let cube = Cube::from_moves(&parse_moves("R U R' U'").unwrap());
    let solution = solve_checked(&solver, &cube);
    assert_eq!(solution.len(), 4, "moves: {:?}", solution.moves);
    assert_eq!(solution.phases.len(), 1);
    assert_eq!(solution.phases[0].name, "Phase 1 (reach G1)");
}

#[test]
fn two_phase_solves_g1_states_directly_in_phase_two() {
    let solver = TwoPhaseSolver::new();
    let mut rng = StdRng::seed_from_u64(0x61_2026);
    let mut tested = 0;

    while tested < 20 {
        let scramble: Vec<Move> = (0..40)
            .map(|_| Move::G1_MOVES[rng.random_range(0..Move::G1_MOVES.len())])
            .collect();
        let cube = Cube::from_moves(&scramble);
        assert!(cube.is_in_g1());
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
        assert_eq!(solution.phases[0].name, "Phase 2 (solve G1)");
        assert_eq!(solution.phases[0].range, 0..solution.len());
        assert!(
            solution.len() <= 18,
            "the G1 diameter is 18, got {}: {:?}",
            solution.len(),
            solution.moves
        );
        tested += 1;
    }
}

#[test]
fn both_solvers_reject_invalid_states() {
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

    let ida = IdaStarSolver::new();
    let two_phase = TwoPhaseSolver::new();
    let solvers: [&dyn Solver; 2] = [&ida, &two_phase];

    for cube in [swapped, twisted] {
        let expected = cube.validate().unwrap_err();
        for solver in solvers {
            let (tx, rx) = unbounded();
            let error = solver.solve(&cube, &tx).unwrap_err();
            drop(tx);
            assert_eq!(
                error,
                SolveError::InvalidState(expected),
                "solver {}",
                solver.name()
            );
            assert!(error.to_string().contains("invalid cube state"));
            assert!(
                rx.try_iter().next().is_none(),
                "invalid input must not emit events"
            );
        }
    }
}

#[test]
fn search_limits_return_limit_exceeded() {
    let ida = IdaStarSolver::new().with_max_depth(2);
    let cube = Cube::from_moves(&parse_moves("R U F").unwrap());
    let (tx, _rx) = bounded(16);
    match ida.solve(&cube, &tx) {
        Err(SolveError::LimitExceeded { depth, nodes }) => {
            assert_eq!(depth, 2);
            // The heuristic may already exceed the depth cap, in which case no
            // node needs to be visited; it is still a limit error.
            assert!(nodes <= 100);
        }
        other => panic!("expected LimitExceeded, got {other:?}"),
    }

    let mut rng = StdRng::seed_from_u64(11);
    let cube = Cube::random(&mut rng);
    let two_phase = TwoPhaseSolver::new().with_max_nodes(1);
    let (tx, _rx) = bounded(16);
    match two_phase.solve(&cube, &tx) {
        Err(SolveError::LimitExceeded { depth, nodes }) => {
            assert!(depth <= 24);
            assert!(nodes >= 2);
        }
        other => panic!("expected LimitExceeded, got {other:?}"),
    }
}

#[test]
fn ida_star_event_stream_reports_every_node() {
    let solver = IdaStarSolver::new();
    let cube = Cube::from_moves(&parse_moves("R U R' U'").unwrap());
    let (tx, rx) = unbounded();
    let solution = solver.solve(&cube, &tx).expect("solve");
    drop(tx);
    let events: Vec<_> = rx.try_iter().collect();

    verify_solution(&cube, &solution);
    verify_event_stream(&solution, &events);

    let SearchEvent::PhaseStarted { phase, name } = &events[0] else {
        panic!("first event should be PhaseStarted");
    };
    assert_eq!(*phase, 1);
    assert_eq!(*name, "IDA*");

    let mut node_counts = Vec::new();
    let mut saw_root = None;
    for event in &events {
        if let SearchEvent::NodeExpanded {
            nodes,
            root,
            depth,
            last_move,
            path,
            sample_weight,
            ..
        } = event
        {
            node_counts.push(*nodes);
            assert_eq!(*root, 0, "IDA* uses a single search root");
            assert_eq!(*sample_weight, 1, "IDA* reports every node");
            assert_eq!(path.len(), *depth as usize);
            assert_eq!(*last_move, path.as_slice().last().copied());
            if saw_root.is_none() {
                assert_eq!(*depth, 0);
                assert!(path.is_empty());
                assert_eq!(*last_move, None);
                saw_root = Some(*nodes);
            }
        }
    }
    assert_eq!(saw_root, Some(1));
    let expected: Vec<u64> = (1..=solution.stats.nodes_expanded).collect();
    assert_eq!(node_counts, expected);
    assert!(events.iter().any(|event| matches!(
        event,
        SearchEvent::DepthIncreased {
            phase: 1,
            root: 0,
            bound: 4,
            ..
        }
    )));
}

#[test]
fn two_phase_event_stream_is_sampled_and_ordered() {
    let sample_every = 64;
    let solver = TwoPhaseSolver::new().with_sample_every(sample_every);
    let mut rng = StdRng::seed_from_u64(42);
    let cube = Cube::random(&mut rng);
    let (tx, rx) = unbounded();
    let solution = solver.solve(&cube, &tx).expect("solve");
    drop(tx);
    let events: Vec<_> = rx.try_iter().collect();

    verify_solution(&cube, &solution);
    verify_event_stream(&solution, &events);

    let phase_starts: Vec<u8> = events
        .iter()
        .filter_map(|event| match event {
            SearchEvent::PhaseStarted { phase, .. } => Some(*phase),
            _ => None,
        })
        .collect();
    assert_eq!(phase_starts, vec![1, 2]);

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
                    // Phase-2 events come from one phase-1 candidate root at a
                    // time, with increasing root ids.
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
fn full_or_disconnected_event_channels_never_block_the_solver() {
    let cube = Cube::from_moves(&parse_moves("R U R' U' F2").unwrap());
    let ida = IdaStarSolver::new();
    let two_phase = TwoPhaseSolver::new();

    // Disconnected receiver: try_send fails immediately.
    let (tx, rx) = bounded(1);
    drop(rx);
    verify_solution(
        &cube,
        &ida.solve(&cube, &tx).expect("IDA* with no receiver"),
    );
    let (tx, rx) = bounded(1);
    drop(rx);
    verify_solution(
        &cube,
        &two_phase
            .solve(&cube, &tx)
            .expect("two-phase with no receiver"),
    );

    // Receiver alive but never read: the channel fills after one event and
    // all later events are dropped instead of blocking the search.
    let (tx, _rx) = bounded(1);
    verify_solution(
        &cube,
        &ida.solve(&cube, &tx).expect("IDA* with full channel"),
    );
    let (tx, _rx) = bounded(1);
    verify_solution(
        &cube,
        &two_phase
            .solve(&cube, &tx)
            .expect("two-phase with full channel"),
    );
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
fn cli_solves_ida_and_two_phase_scrambles() {
    let output = cli_command()
        .args(["--algo", "ida", "R", "U", "R'", "U'"])
        .output()
        .expect("run cube-solver");
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("utf-8 stdout");
    assert!(stdout.contains("Solver:   IDA*"), "{stdout}");
    assert!(stdout.contains("(4 moves)"), "{stdout}");
    assert!(stdout.contains("Verified: solved"), "{stdout}");

    let output = cli_command()
        .args(["--random", "1", "--target-depth", "20", "--max-depth", "20"])
        .output()
        .expect("run cube-solver");
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("utf-8 stdout");
    assert!(stdout.contains("Solver:   Two-phase"), "{stdout}");
    assert!(stdout.contains("Phases:"), "{stdout}");
    assert!(stdout.contains("Verified: solved"), "{stdout}");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn ida_star_solves_random_short_scrambles(
        seed in any::<u64>(),
        length in 0usize..=6,
    ) {
        let mut rng = StdRng::seed_from_u64(seed);
        let scramble = Cube::random_scramble(&mut rng, length);
        let cube = Cube::from_moves(&scramble);
        let (tx, _rx) = bounded(16);
        let result = IdaStarSolver::new().solve(&cube, &tx);
        prop_assert!(result.is_ok(), "IDA* failed: {:?}", result.err());
        let solution = result.unwrap();
        let mut check = cube;
        check.apply_moves(&solution.moves);
        prop_assert!(check.is_solved());
        prop_assert!(solution.len() <= length);
        prop_assert!(solution.len() <= 6);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(12))]
    #[test]
    fn two_phase_solves_random_states(seed in any::<u64>()) {
        let mut rng = StdRng::seed_from_u64(seed);
        let cube = Cube::random(&mut rng);
        let (tx, _rx) = bounded(16);
        let result = TwoPhaseSolver::new().solve(&cube, &tx);
        prop_assert!(result.is_ok(), "two-phase failed: {:?}", result.err());
        let solution = result.unwrap();
        let mut check = cube;
        check.apply_moves(&solution.moves);
        prop_assert!(check.is_solved());
        prop_assert!(solution.len() <= 24);
    }
}
