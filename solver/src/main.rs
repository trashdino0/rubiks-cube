//! Command-line front end for the cube solvers.

use std::process::ExitCode;
use std::str::FromStr;
use std::time::Duration;

use crossbeam_channel::bounded;
use cube_core::{Cube, format_moves, parse_moves};
use cube_solver::{
    BidirectionalSolver, IdaStarSolver, PruningTables, SearchEvent, Solution, Solver,
    TwoPhaseSolver, cache,
};
use rand::{SeedableRng, rngs::StdRng};

const USAGE: &str = "\
cube-solver - solve Rubik's Cube scrambles from the command line

USAGE:
    cube-solver [OPTIONS] <scramble...>
    cube-solver [OPTIONS] --random <SEED>

OPTIONS:
    -a, --algo <ALGO>            Solver to use: ida, two-phase, or bidirectional
                                 (default: two-phase)
    -d, --max-depth <N>          Maximum solution length
                                 (default: 10 for ida, 24 for phase solvers)
        --target-depth <N>       Initial target length for phase solvers (default: 20)
        --phase1-depth <N>       Maximum phase-1 depth for phase solvers (default: 12)
        --phase2-limit <N>       Phase-2 cap per split (default: 10 two-phase,
                                 12 bidirectional)
        --random <SEED>          Solve a random 25-move scramble from SEED
        --length <N>             Length of the --random scramble (default: 25)
    -h, --help                   Show this help

Scramble moves may be passed as one quoted argument or as separate arguments.
";

#[derive(Default)]
struct Options {
    algo: Option<String>,
    max_depth: Option<u8>,
    target_depth: Option<u8>,
    phase1_depth: Option<u8>,
    phase2_limit: Option<u8>,
    random_seed: Option<u64>,
    random_length: Option<usize>,
    scramble_parts: Vec<String>,
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(message) => {
            eprintln!("error: {message}\n");
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<ExitCode, String> {
    let Some(options) = parse_args()? else {
        print!("{USAGE}");
        return Ok(ExitCode::SUCCESS);
    };

    let (scramble_text, cube) = if let Some(seed) = options.random_seed {
        if !options.scramble_parts.is_empty() {
            return Err("pass either a scramble or --random, not both".into());
        }
        let length = options.random_length.unwrap_or(25);
        let mut rng = StdRng::seed_from_u64(seed);
        let moves = Cube::random_scramble(&mut rng, length);
        let cube = Cube::from_moves(&moves);
        (format_moves(&moves), cube)
    } else {
        if options.scramble_parts.is_empty() {
            return Err("missing scramble (or use --random <SEED>)".into());
        }
        let text = options.scramble_parts.join(" ");
        let moves = parse_moves(&text).map_err(|error| format!("invalid scramble: {error}"))?;
        let cube = Cube::from_moves(&moves);
        (format_moves(&moves), cube)
    };

    // Load the pruning tables from the on-disk cache when possible; the first
    // run builds them and writes the cache for later runs. This must happen
    // before any solver constructor grabs the process-wide tables.
    let _ = PruningTables::init_global_from_cache(&cache::pruning_cache_path());

    let algo = options.algo.as_deref().unwrap_or("two-phase");
    let solver: Box<dyn Solver> = match algo {
        "ida" | "ida*" | "idastar" => {
            if options.target_depth.is_some()
                || options.phase1_depth.is_some()
                || options.phase2_limit.is_some()
            {
                return Err("two-phase options were given with --algo ida".into());
            }
            let mut solver = IdaStarSolver::new();
            if let Some(depth) = options.max_depth {
                solver = solver.with_max_depth(depth);
            }
            Box::new(solver)
        }
        "two-phase" | "twophase" | "2phase" => {
            let mut solver = TwoPhaseSolver::new();
            if let Some(depth) = options.max_depth {
                solver = solver.with_max_depth(depth);
            }
            if let Some(depth) = options.target_depth {
                solver = solver.with_target_depth(depth);
            }
            if let Some(depth) = options.phase1_depth {
                solver = solver.with_max_phase1_depth(depth);
            }
            if let Some(limit) = options.phase2_limit {
                solver = solver.with_phase2_limit(limit);
            }
            Box::new(solver)
        }
        "bidirectional" | "bidi" => {
            let mut solver = BidirectionalSolver::new();
            if let Some(depth) = options.max_depth {
                solver = solver.with_max_depth(depth);
            }
            if let Some(depth) = options.target_depth {
                solver = solver.with_target_depth(depth);
            }
            if let Some(depth) = options.phase1_depth {
                solver = solver.with_max_phase1_depth(depth);
            }
            if let Some(limit) = options.phase2_limit {
                solver = solver.with_phase2_limit(limit);
            }
            Box::new(solver)
        }
        other => {
            return Err(format!(
                "unknown algorithm {other:?} (expected \"ida\", \"two-phase\", or \"bidirectional\")"
            ));
        }
    };

    // A bounded channel: the CLI does not consume events, so the solver's
    // try_send calls drop them once the buffer is full and never block.
    let (tx, _rx) = bounded::<SearchEvent>(64);
    let solution = match solver.solve(&cube, &tx) {
        Ok(solution) => solution,
        Err(error) => {
            eprintln!("error: {error}");
            return Ok(ExitCode::from(1));
        }
    };

    let mut check = cube;
    check.apply_moves(&solution.moves);
    if !check.is_solved() {
        eprintln!(
            "error: internal error: the solver returned a solution that does not solve the cube"
        );
        return Ok(ExitCode::from(1));
    }

    print_report(&scramble_text, solver.name(), &solution);
    Ok(ExitCode::SUCCESS)
}

fn print_report(scramble: &str, solver_name: &str, solution: &Solution) {
    println!("Scramble: {scramble}");
    println!("Solver:   {solver_name}");
    if solution.is_empty() {
        println!("Solution: (already solved)");
    } else {
        println!(
            "Solution: {} ({} moves)",
            format_moves(&solution.moves),
            solution.len()
        );
    }
    if !solution.phases.is_empty() {
        println!("Phases:");
        for phase in &solution.phases {
            println!(
                "  {:<26} {:>2} moves, {:>10} nodes, {:>10}",
                phase.name,
                phase.range.len(),
                phase.nodes,
                format_duration(phase.elapsed)
            );
        }
    }
    println!("Nodes:    {}", solution.stats.nodes_expanded);
    println!("Time:     {}", format_duration(solution.stats.elapsed));
    println!("Verified: solved");
}

fn format_duration(duration: Duration) -> String {
    let seconds = duration.as_secs_f64();
    if seconds >= 1.0 {
        format!("{seconds:.3}s")
    } else if seconds >= 0.001 {
        format!("{:.3}ms", seconds * 1e3)
    } else {
        format!("{:.1}us", seconds * 1e6)
    }
}

fn parse_args() -> Result<Option<Options>, String> {
    let mut options = Options::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(None),
            "-a" | "--algo" => options.algo = Some(next_value(&mut args, &arg)?),
            "-d" | "--max-depth" => {
                options.max_depth = Some(parse_number(&next_value(&mut args, &arg)?, &arg)?)
            }
            "--target-depth" => {
                options.target_depth = Some(parse_number(&next_value(&mut args, &arg)?, &arg)?)
            }
            "--phase1-depth" => {
                options.phase1_depth = Some(parse_number(&next_value(&mut args, &arg)?, &arg)?)
            }
            "--phase2-limit" => {
                options.phase2_limit = Some(parse_number(&next_value(&mut args, &arg)?, &arg)?)
            }
            "--random" => {
                options.random_seed = Some(parse_number(&next_value(&mut args, &arg)?, &arg)?)
            }
            "--length" => {
                options.random_length = Some(parse_number(&next_value(&mut args, &arg)?, &arg)?)
            }
            _ if arg.starts_with('-') && arg.len() > 1 => {
                return Err(format!("unknown option {arg:?}"));
            }
            _ => options.scramble_parts.push(arg),
        }
    }
    Ok(Some(options))
}

fn next_value(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, String> {
    args.next()
        .ok_or_else(|| format!("option {flag} expects a value"))
}

fn parse_number<T: FromStr>(value: &str, flag: &str) -> Result<T, String> {
    value
        .parse::<T>()
        .map_err(|_| format!("invalid value {value:?} for {flag}"))
}
