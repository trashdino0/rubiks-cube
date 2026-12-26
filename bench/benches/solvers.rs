//! Solver benchmarks over deterministic random scrambles.
//!
//! Criterion reports per-solve wall time for each algorithm on the same pool
//! of random cubes. Run with `cargo bench -p cube-bench --bench solvers`; use
//! `cargo run --release --example compare_solvers -p cube-solver` for the
//! larger 1,000-cube comparison with move counts and nodes.

use std::hint::black_box;
use std::time::Duration;

use criterion::{Criterion, criterion_group, criterion_main};
use crossbeam_channel::bounded;
use cube_core::{Cube, parse_moves};
use cube_solver::{BidirectionalSolver, IdaStarSolver, SearchEvent, Solver, TwoPhaseSolver};
use rand::{SeedableRng, rngs::StdRng};

const RANDOM_CUBES: usize = 8;
const RANDOM_MOVES: usize = 25;
const SHALLOW_CUBES: usize = 8;
const SHALLOW_MOVES: usize = 4;

fn random_cubes(count: usize, length: usize, seed: u64) -> Vec<Cube> {
    let mut rng = StdRng::seed_from_u64(seed);
    (0..count)
        .map(|_| Cube::from_moves(&Cube::random_scramble(&mut rng, length)))
        .collect()
}

fn bench_phase_solvers(c: &mut Criterion) {
    let cubes = random_cubes(RANDOM_CUBES, RANDOM_MOVES, 0x5EED);
    // Build shared tables and the near-solved ball before any timed region.
    let warm = Cube::from_moves(&parse_moves("R U R' U' F2").expect("valid warm-up"));
    let (tx, _rx) = bounded::<SearchEvent>(64);
    TwoPhaseSolver::new()
        .solve(&warm, &tx)
        .expect("two-phase warm-up solve succeeds");
    BidirectionalSolver::new()
        .solve(&warm, &tx)
        .expect("bidirectional warm-up solve succeeds");

    let mut group = c.benchmark_group("solvers/random_25_moves");
    group
        .sample_size(10)
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(8));
    for (name, solver) in [
        ("two_phase", &TwoPhaseSolver::new() as &dyn Solver),
        ("bidirectional", &BidirectionalSolver::new() as &dyn Solver),
    ] {
        let (tx, _rx) = bounded::<SearchEvent>(64);
        let mut next = 0usize;
        group.bench_function(name, |b| {
            b.iter(|| {
                let cube = &cubes[next % cubes.len()];
                next += 1;
                let solution = solver
                    .solve(black_box(cube), &tx)
                    .expect("benchmark solve succeeds");
                let mut check = *cube;
                check.apply_moves(&solution.moves);
                assert!(check.is_solved(), "benchmark solution must solve the cube");
                black_box(solution.len())
            });
        });
    }
    group.finish();
}

fn bench_ida_star(c: &mut Criterion) {
    let cubes = random_cubes(SHALLOW_CUBES, SHALLOW_MOVES, 0x1DA);
    let solver = IdaStarSolver::new().with_max_depth(8);

    let mut group = c.benchmark_group("solvers/ida_star_shallow");
    group
        .sample_size(10)
        .warm_up_time(Duration::from_millis(500))
        .measurement_time(Duration::from_secs(4));
    let (tx, _rx) = bounded::<SearchEvent>(64);
    solver
        .solve(&cubes[0], &tx)
        .expect("IDA* warm-up solve succeeds");
    let mut next = 0usize;
    group.bench_function("depth_4", |b| {
        b.iter(|| {
            let cube = &cubes[next % cubes.len()];
            next += 1;
            let solution = solver
                .solve(black_box(cube), &tx)
                .expect("benchmark solve succeeds");
            let mut check = *cube;
            check.apply_moves(&solution.moves);
            assert!(check.is_solved(), "benchmark solution must solve the cube");
            black_box(solution.len())
        });
    });
    group.finish();
}

criterion_group!(benches, bench_phase_solvers, bench_ida_star);
criterion_main!(benches);
