//! Development helper: solve a batch of uniformly random cubes and print
//! summary statistics. Run with:
//!
//! ```sh
//! cargo run --release -p cube-solver --example batch_stats -- 200 20 24
//! ```
//!
//! Arguments: `<count> <target_depth> <max_depth>`.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use crossbeam_channel::bounded;
use cube_core::Cube;
use cube_solver::{SearchEvent, Solver, TwoPhaseSolver};
use rand::{SeedableRng, rngs::StdRng};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let count: usize = args.first().and_then(|s| s.parse().ok()).unwrap_or(100);
    let target: u8 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(20);
    let max_depth: u8 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(24);
    let seed: u64 = args
        .get(3)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0xC0FF_EE00);

    let solver = TwoPhaseSolver::new()
        .with_target_depth(target)
        .with_max_depth(max_depth);
    let (tx, _rx) = bounded::<SearchEvent>(16);
    let mut rng = StdRng::seed_from_u64(seed);

    let mut lengths = Vec::new();
    let mut failures = 0usize;
    let mut total = Duration::ZERO;
    let mut max_time = Duration::ZERO;
    let mut max_nodes = 0u64;

    for index in 0..count {
        let cube = Cube::random(&mut rng);
        let started = Instant::now();
        match solver.solve(&cube, &tx) {
            Ok(solution) => {
                let elapsed = started.elapsed();
                let mut check = cube;
                check.apply_moves(&solution.moves);
                assert!(check.is_solved(), "solver returned an invalid solution");
                lengths.push(solution.len());
                total += elapsed;
                max_time = max_time.max(elapsed);
                max_nodes = max_nodes.max(solution.stats.nodes_expanded);
                if index < 5 {
                    println!(
                        "cube {index:>4}: len {:>2} nodes {:>9} time {:?}",
                        solution.len(),
                        solution.stats.nodes_expanded,
                        elapsed
                    );
                }
            }
            Err(error) => {
                failures += 1;
                println!("cube {index:>4}: FAILED {error}");
            }
        }
    }

    lengths.sort_unstable();
    println!("count={count} target={target} max_depth={max_depth} failures={failures}");
    if !lengths.is_empty() {
        let average = lengths.iter().sum::<usize>() as f64 / lengths.len() as f64;
        println!(
            "length: min={} median={} mean={:.2} max={}",
            lengths[0],
            lengths[lengths.len() / 2],
            average,
            lengths[lengths.len() - 1]
        );
        println!(
            "time: mean={:?} max={:?} total={:?}",
            total / lengths.len() as u32,
            max_time,
            total
        );
        println!("max nodes: {max_nodes}");
        let mut histogram = BTreeMap::new();
        for &length in &lengths {
            *histogram.entry(length).or_insert(0usize) += 1;
        }
        println!("length histogram: {histogram:?}");
    }
}
