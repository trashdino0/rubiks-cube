//! Compare the custom bidirectional solver against the baseline solvers.
//!
//! ```sh
//! cargo run --release -p cube-solver --example compare_solvers -- 300
//! ```
//!
//! Arguments: `[count] [seed]`. The first section runs `TwoPhaseSolver` and
//! `BidirectionalSolver` on `count` uniform random cubes (default 300). The
//! second runs all three solvers on 10 random 7-move scrambles, where IDA* can
//! still prove optimality cheaply. One fixed warm-up solve per solver is
//! excluded from the timings so first-use pruning-table and ball construction
//! does not skew the batch.

use std::time::{Duration, Instant};

use crossbeam_channel::bounded;
use cube_core::{Cube, parse_moves};
use cube_solver::{
    BidirectionalSolver, IdaStarSolver, SearchEvent, Solution, Solver, TwoPhaseSolver,
};
use rand::{SeedableRng, rngs::StdRng};

#[derive(Clone, Copy)]
struct Run {
    length: usize,
    elapsed: Duration,
    nodes: u64,
}

fn measure(solver: &dyn Solver, cube: &Cube) -> Run {
    let (tx, _rx) = bounded::<SearchEvent>(16);
    let started = Instant::now();
    let solution: Solution = solver
        .solve(cube, &tx)
        .unwrap_or_else(|error| panic!("{} failed: {error}", solver.name()));
    let elapsed = started.elapsed();
    let mut check = *cube;
    check.apply_moves(&solution.moves);
    assert!(
        check.is_solved(),
        "{} returned an invalid solution: {:?}",
        solver.name(),
        solution.moves
    );
    Run {
        length: solution.len(),
        elapsed,
        nodes: solution.stats.nodes_expanded,
    }
}

fn warm_up(solver: &dyn Solver, scramble: &str) {
    let cube = Cube::from_moves(&parse_moves(scramble).unwrap());
    let (tx, _rx) = bounded::<SearchEvent>(16);
    solver
        .solve(&cube, &tx)
        .unwrap_or_else(|error| panic!("{} warm-up failed: {error}", solver.name()));
}

fn milliseconds(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1e3
}

fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len() as f64
}

fn median(sorted: &[f64]) -> f64 {
    let middle = sorted.len() / 2;
    if sorted.len().is_multiple_of(2) {
        (sorted[middle - 1] + sorted[middle]) / 2.0
    } else {
        sorted[middle]
    }
}

fn percentile(sorted: &[f64], fraction: f64) -> f64 {
    let index = ((sorted.len() as f64 - 1.0) * fraction).round() as usize;
    sorted[index.min(sorted.len() - 1)]
}

fn length_summary(runs: &[Run]) -> String {
    let mut lengths: Vec<usize> = runs.iter().map(|run| run.length).collect();
    lengths.sort_unstable();
    format!(
        "{:.2} / {} / {}-{}",
        lengths.iter().sum::<usize>() as f64 / lengths.len() as f64,
        lengths[lengths.len() / 2],
        lengths[0],
        lengths[lengths.len() - 1]
    )
}

fn time_summary(runs: &[Run]) -> String {
    let mut times: Vec<f64> = runs.iter().map(|run| milliseconds(run.elapsed)).collect();
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    format!(
        "{:.2} / {:.2} / {:.2} / {:.2}",
        mean(&times),
        median(&times),
        percentile(&times, 0.95),
        times[times.len() - 1]
    )
}

fn node_summary(runs: &[Run]) -> String {
    let mut nodes: Vec<u64> = runs.iter().map(|run| run.nodes).collect();
    nodes.sort_unstable();
    format!(
        "{:.0} / {} / {}",
        nodes.iter().sum::<u64>() as f64 / nodes.len() as f64,
        nodes[nodes.len() / 2],
        nodes[nodes.len() - 1]
    )
}

fn length_histogram(runs: &[Run]) -> String {
    let mut lengths: Vec<usize> = runs.iter().map(|run| run.length).collect();
    lengths.sort_unstable();
    let mut parts = Vec::new();
    let mut index = 0;
    while index < lengths.len() {
        let length = lengths[index];
        let mut end = index + 1;
        while end < lengths.len() && lengths[end] == length {
            end += 1;
        }
        parts.push(format!("{length}:{}", end - index));
        index = end;
    }
    parts.join("  ")
}

fn print_uniform_section(count: usize, seed: u64, two_phase: &[Run], bidirectional: &[Run]) {
    println!("== Uniform random cubes (count={count}, seed=0x{seed:016X}) ==");
    println!("(mean / median / min-max for length; mean / median / p95 / max in ms for time)");
    println!(
        "{:<14} {:>7}  {:<20}  {:<28}  {:<22}",
        "solver", "length", "time (ms)", "nodes (mean/med/max)", "solved"
    );
    for (name, runs) in [("Two-phase", two_phase), ("Bidirectional", bidirectional)] {
        println!(
            "{:<14} {:<20}  {:<28}  {:<22}  {}/{}",
            name,
            length_summary(runs),
            time_summary(runs),
            node_summary(runs),
            runs.len(),
            count
        );
    }

    println!();
    println!("Length histograms (moves:count):");
    println!("  Two-phase:     {}", length_histogram(two_phase));
    println!("  Bidirectional: {}", length_histogram(bidirectional));

    let shorter = two_phase
        .iter()
        .zip(bidirectional)
        .filter(|(a, b)| b.length < a.length)
        .count();
    let equal = two_phase
        .iter()
        .zip(bidirectional)
        .filter(|(a, b)| b.length == a.length)
        .count();
    let longer = count - shorter - equal;
    let faster = two_phase
        .iter()
        .zip(bidirectional)
        .filter(|(a, b)| b.elapsed < a.elapsed)
        .count();
    let total_two: Duration = two_phase.iter().map(|run| run.elapsed).sum();
    let total_bidi: Duration = bidirectional.iter().map(|run| run.elapsed).sum();
    let total_nodes_two: u64 = two_phase.iter().map(|run| run.nodes).sum();
    let total_nodes_bidi: u64 = bidirectional.iter().map(|run| run.nodes).sum();
    println!();
    println!("Bidirectional vs two-phase on the same cubes:");
    println!("  length: shorter {shorter}, equal {equal}, longer {longer} (out of {count})");
    println!(
        "  total time: bidirectional {:.1} ms vs two-phase {:.1} ms ({:.2}x), faster on {faster}/{count} cubes",
        milliseconds(total_bidi),
        milliseconds(total_two),
        milliseconds(total_two) / milliseconds(total_bidi),
    );
    println!(
        "  total nodes: bidirectional {total_nodes_bidi} vs two-phase {total_nodes_two} ({:.2}x)",
        total_nodes_two as f64 / total_nodes_bidi as f64,
    );
}

fn print_shallow_section(two_phase: &[Run], bidirectional: &[Run], ida: &[Run]) {
    let count = two_phase.len();
    println!();
    println!("== Shallow random 7-move scrambles (count={count}) ==");
    println!(
        "{:<22} {:<20} {:<28} {:<22}",
        "solver", "length (mean/med/range)", "time (ms mean/med/p95/max)", "nodes (mean/med/max)"
    );
    for (name, runs) in [
        ("IDA* (optimal)", ida),
        ("Two-phase", two_phase),
        ("Bidirectional", bidirectional),
    ] {
        println!(
            "{:<22} {:<20} {:<28} {:<22}",
            name,
            length_summary(runs),
            time_summary(runs),
            node_summary(runs)
        );
    }
    let optimal_two = two_phase
        .iter()
        .zip(ida)
        .filter(|(run, base)| run.length == base.length)
        .count();
    let optimal_bidi = bidirectional
        .iter()
        .zip(ida)
        .filter(|(run, base)| run.length == base.length)
        .count();
    println!();
    println!(
        "IDA* optimal length matched: two-phase {optimal_two}/{count}, bidirectional {optimal_bidi}/{count}"
    );
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let count: usize = args.first().and_then(|s| s.parse().ok()).unwrap_or(300);
    let seed: u64 = args
        .get(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0xC0FF_EE00);
    assert!(count > 0, "count must be positive");

    let two_phase_solver = TwoPhaseSolver::new();
    let bidirectional_solver = BidirectionalSolver::new();
    let ida_solver = IdaStarSolver::new();
    // This scramble needs both phases for the two-phase-family solvers, so it
    // also forces the bidirectional solver's near-solved ball to be built.
    let long_warm_up = "L' B' L' R F2 R L2 R2 D B' L' F B' L U' D U' F D R F2 U2 L' B2 L'";
    warm_up(&two_phase_solver, long_warm_up);
    warm_up(&bidirectional_solver, long_warm_up);
    warm_up(&ida_solver, "R U R' U' F2");

    let mut rng = StdRng::seed_from_u64(seed);
    let cubes: Vec<Cube> = (0..count).map(|_| Cube::random(&mut rng)).collect();
    let two_phase: Vec<Run> = cubes
        .iter()
        .map(|cube| measure(&two_phase_solver, cube))
        .collect();
    let bidirectional: Vec<Run> = cubes
        .iter()
        .map(|cube| measure(&bidirectional_solver, cube))
        .collect();
    print_uniform_section(count, seed, &two_phase, &bidirectional);

    let shallow_count = 10;
    let mut shallow_rng = StdRng::seed_from_u64(seed ^ 0x5A11_0A11_5A11_0A11);
    let shallow: Vec<Cube> = (0..shallow_count)
        .map(|_| Cube::from_moves(&Cube::random_scramble(&mut shallow_rng, 7)))
        .collect();
    let shallow_two_phase: Vec<Run> = shallow
        .iter()
        .map(|cube| measure(&two_phase_solver, cube))
        .collect();
    let shallow_bidirectional: Vec<Run> = shallow
        .iter()
        .map(|cube| measure(&bidirectional_solver, cube))
        .collect();
    let shallow_ida: Vec<Run> = shallow
        .iter()
        .map(|cube| measure(&ida_solver, cube))
        .collect();
    print_shallow_section(&shallow_two_phase, &shallow_bidirectional, &shallow_ida);
}
