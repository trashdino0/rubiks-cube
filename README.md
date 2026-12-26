# Rubik's Cube Solver (Rust)

A native desktop Rubik's Cube solver and visualizer written in Rust. The project is built in stages: a headless, well-tested core first, then solver algorithms, then the Bevy + egui application. The core and solver stay free of UI dependencies so they can be tested, benchmarked, and later targeted at WASM.

## Status

**Milestones 1–8 are complete**, including the first round of polish: the cube core, solver crate (IDA*, two-phase, and the custom bidirectional solver, plus the event stream and CLI), the Bevy + egui 3D cube app, UI wiring (typed scrambles, background solving with live progress, playback timeline, and stats), the live search visuals (a depth-limited search tree and a progress dashboard with per-depth histograms and heuristic charts), the custom algorithm plugged into the library, CLI, and app and compared against both baselines, and a five-tab visuals panel (Search, Solution, Tables, Space, Compare) with a subgroup funnel, heuristic-along-solution chart, piece-cycle view, pruning-table histograms and distance heatmaps, a radial state-space neighborhood graph, and an in-app solver comparison. Polish added since Milestone 8: saved scrambles/solutions with a JSON history, an on-disk pruning-table cache, a colorblind-friendly 3D sticker palette, move-sequence analysis (order, inverse, affected pieces), a 3D piece tracker with a solution trail, and the Criterion `bench` crate. The workspace contains [`cube-core`](cube-core), [`solver`](solver), [`app`](app), and [`bench`](bench). Still optional for later: a WASM build, a replay/learn mode, and light/dark UI themes. See [PLAN.md](PLAN.md) for the full roadmap.

| Milestone | Status |
|---|---|
| 1. Cube core + tests | Done |
| 2. Baseline IDA* solver | Done |
| 3. Two-phase solver | Done |
| 4. 3D cube in Bevy | Done |
| 5. UI wiring | Done |
| 6. Event stream + first visuals | Done |
| 7. Custom algorithm | Done |
| 8. Remaining visuals + polish | Done (visuals, 3D piece tracker, save/load, table cache, palette, sequence analysis, bench) |

## Quick start

Solve a scramble from the command line (the default solver is two-phase):

```sh
cargo run --release -p cube-solver -- "R U R' U' F2"
cargo run --release -p cube-solver -- --algo ida --random 2 --length 8
cargo run --release -p cube-solver -- --algo bidirectional --random 1
cargo run --release -p cube-solver -- --random 1 --target-depth 20 --max-depth 20
```

The CLI verifies the returned moves against the cube before printing a report:

```text
Scramble: R U R' U' F2
Solver:   Two-phase
Solution: F2 U R U' R' (5 moves)
...
Verified: solved
```

Pass `--help` for all options: `--algo ida|two-phase|bidirectional`, `--max-depth`, `--target-depth`, `--phase1-depth`, `--phase2-limit`, `--random <SEED>`, and `--length`. The two-phase options apply to both phase-based solvers.

Launch the 3D app:

```sh
cargo run -p cube-app
```

Use the solver as a library:

```rust
use crossbeam_channel::unbounded;
use cube_core::{Cube, parse_moves};
use cube_solver::{BidirectionalSolver, SearchEvent, Solver};

let cube = Cube::from_moves(&parse_moves("R U R' U' F2").unwrap());
let (tx, rx) = unbounded::<SearchEvent>();
let solution = BidirectionalSolver::new().solve(&cube, &tx).unwrap();

let mut check = cube;
check.apply_moves(&solution.moves);
assert!(check.is_solved());
for event in rx.try_iter() {
    println!("{event:?}");
}
```

`TwoPhaseSolver` and `IdaStarSolver` implement the same `Solver` trait, so they are drop-in replacements.

Run the checks:

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
cargo bench -p cube-bench
```

## What `cube-core` provides

- **Cubie model** — `Cube` stores corner permutation/orientation (8 corners, orientation 0–2) and edge permutation/orientation (12 edges, orientation 0–1), indexed by position.
- **Moves** — all 18 face turns as precomputed destination/twist/flip tables (`MoveTransform`), generated at compile time from exact integer geometry and composable with `MoveTransform::then`.
- **Notation** — `parse_moves` / `format_moves` / `invert_moves`. Supports `U R F D L B`, modifiers `2` and `'`/`’`, adjacency without spaces, and repeated groups such as `(R U R' U')6`. Errors carry a byte position.
- **Validation** — `Cube::validate` checks permutation validity, orientation ranges, twist sum (mod 3), flip sum (mod 2), and corner/edge parity linkage. `Cube::is_in_g1` checks membership in the two-phase subgroup.
- **Random states** — `Cube::random` produces a uniformly random solvable state; `Cube::random_scramble` produces a random-move sequence without consecutive same-face turns.
- **Coordinates and move tables** — cached move tables for twist (2,187), flip (2,048), corner permutation (40,320), slice position (495), slice permutation (24, G1 only), and U/D edge permutation (40,320, G1 only). A full edge permutation coordinate (12! states) is available for hashing without a dense move table. The cached tables use about 2.9 MiB.
- **Tests** — unit tests plus a proptest suite: `R^4 = I`, `(R U R' U')^6 = I`, `(R U)^105 = I`, move-then-inverse, parser round trips, random-state solvability, and coordinate round trips.

## What `solver` provides

- **Pruning tables** — six bit-packed BFS distance tables built in parallel with Rayon and cached globally in a `OnceLock`: `twist × slice`, `flip × slice`, `twist × flip`, full corner permutation, and the two phase-2 tables `corner × slice` and `U/D edge × slice`. Total packed size is about 4.3 MiB (4 bits per entry; all six tables fit in 15).
- **On-disk table cache** — `PruningTables::load_or_build_cached(path)` and `init_global_from_cache(path)` store the six packed tables with a magic/version header and an FNV-1a checksum; a missing, truncated, tampered, or version-mismatched file is rebuilt and rewritten, and cache I/O failures never prevent solving. The CLI and app share `pruning-tables.bin` (~4.28 MB) in the per-user data directory (`%APPDATA%\rubiks-cube-solver` on Windows, `$XDG_DATA_HOME`/`~/.local/share` elsewhere; `RUBIKS_CUBE_DATA_DIR` overrides it). On the development machine a cached CLI invocation (including process startup) took about 73 ms versus 283 ms for a first run that built and saved the tables.
- **`IdaStarSolver`** — optimal baseline IDA*. Heuristic is the maximum of the corner-permutation table and the three phase-1 tables; because edge permutation is not tracked, candidate solutions are replayed on the real cube before acceptance. Defaults to depth 10 and 50 million nodes; practical for shallow scrambles up to roughly 8 moves.
- **`TwoPhaseSolver`** — Kociemba-style two-phase search. Phase 1 reaches `G1 = <U, D, R2, L2, F2, B2>` with all 18 moves (depth cap 12); phase 2 solves the `G1` state with the 10 `G1` moves. Defaults: target length 20, hard maximum 24, phase-2 cap 10 with relaxation as the target escalates, and 200 million nodes. Same-face moves at the phase boundary are merged before returning the solution.
- **`BidirectionalSolver` (custom algorithm)** — phase 1 is the same `G1` reduction, but phase 2 searches *forward* inside `G1` and meets a precomputed **near-solved ball**: every `G1` state within 6 moves of solved, keyed by `(corner permutation, slice permutation, U/D edge permutation)` with a shortest path packed into 32 bits per entry. The ball has 146,635 states, is built lazily once per process in about 7 ms (roughly 4.5 MB with hash-table overhead), and uses a deterministic hasher so it needs no OS entropy. To test a phase-2 bound `B`, it is enough to search `B − 6` plies forward (0–6 plies for the usual phase-2 lengths up to 12); a node that lands in the ball gives a solution of `depth + ball distance` moves, which is then canonicalized (`canonicalize_moves` merges same-face moves and fixes commuting opposite faces). Defaults: target 21, hard maximum 24, phase-2 cap 12 relaxed up to 18 as the target escalates (the full `G1` diameter is 18), and 200 million nodes. `with_target_depth(20)` gives length parity with two-phase; `with_target_depth(22)` trades another ~0.7 moves for another ~3× speedup.
- **`Solver` trait and events** — all three algorithms implement `Solver` and emit `SearchEvent`s (`PhaseStarted`, `DepthIncreased`, sampled `NodeExpanded`, `SolutionFound`) through a non-blocking `try_send`; a full or disconnected channel never blocks or cancels a search. Each `NodeExpanded` event carries the node's `MovePath` from its search root, the node's `depth`, `bound`, `heuristic`, `last_move`, global `nodes` count, `sample_weight` (the reporter's `sample_every`, so consumers can weight samples), and a `root` id. IDA* and both phase solvers' phase 1 use root `0`; phase 2 opens a fresh root for every phase-1 candidate it tries, so consumers can tell separate `G1` searches apart. `cube_solver` also exports `MovePath`, `is_allowed_after`, `search_moves`, and `canonicalize_moves` so visualizations can reconstruct the canonical move tree.
- **Tests** — 17 unit tests cover pruning-table packing/descent, cache round trips, corruption/version/truncation rejection, cache repair, move-order rules, `MovePath`, the canonicalizer (with a proptest), and the near-solved ball (state counts at radii 0–6, path reconstruction for every entry, radius cutoffs, key round trips). `solver/tests/milestone2.rs` (15 tests) covers optimal IDA* solutions, BFS-checked optimality at depth 3, 8-move scrambles, 100 random cubes solved by two-phase, `G1` roots solved directly in phase 2, invalid states, search limits, event-stream ordering/paths/roots/weights, and the CLI. `solver/tests/milestone7.rs` (10 tests) covers the custom solver on 100 random cubes plus target-20 parity solves, `G1` roots beyond the ball radius, root-0 and sampled phase-2 event streams, invalid states, node/phase-2 limits, full/disconnected channels, the CLI, and a proptest over random short scrambles. A doc test exercises the public API.

### Measured comparison

Release-mode measurement on the development machine with `solver/examples/compare_solvers.rs` (1000 uniform random cubes, seed `0xC0FFEE00`, one warm-up solve excluded per solver). `compare_solvers` prints the full table, length histograms, and pairwise comparison; the summary is:

| Solver (defaults) | Solved | Length mean / median / range | Time mean / median / p95 / max | Nodes mean / median |
|---|---|---|---|---|
| `TwoPhaseSolver` (target 20) | 1000/1000 | 20.08 / 20 / 16–22 | 45.98 / 20.75 / 143.21 / 252.65 ms | 234,172 / 109,992 |
| `BidirectionalSolver` (target 21) | 1000/1000 | 20.79 / 21 / 18–22 | 5.66 / 1.52 / 29.84 / 103.11 ms | 41,060 / 16,138 |

On the same 1000 cubes the custom solver was faster on 833 cubes, used **8.1× less total time** and **5.7× fewer total nodes**, was shorter on 5 cubes and longer on 601 (mostly one move longer). On 10 random 7-move scrambles, both phase solvers matched IDA*'s optimal length on 9/10 (mean 6.90 vs IDA*'s 6.30 moves), showing the length/optimality cost of phase-based search.

Pruning tables build in about 0.22 s and occupy about 4.3 MiB; once cached on disk they load in a few milliseconds of solver time (about 0.2 s saved per process). The near-solved ball adds about 4.5 MB and builds once in roughly 7 ms. The earlier two-phase benchmark via `solver/examples/batch_stats.rs` (300 random cubes, defaults) also solved all 300 in 17–22 moves, median/mean 20.

Development helpers:

```sh
cargo run --release -p cube-solver --example table_stats
cargo run --release -p cube-solver --example batch_stats -- 100 20 24
cargo run --release -p cube-solver --example compare_solvers -- 1000
```

### Benchmarks (`bench`)

The `bench` crate holds two Criterion targets (declared with `harness = false`):

- `cube` — notation parse/format of a 25-move scramble, single-move and 25-move application, validation, random scramble generation, and phase-1/phase-2 coordinate extraction. On the development machine: `apply/single_move` ≈ 17.6 ns, `apply/25_moves` ≈ 318 ns, `notation/parse_25` ≈ 285 ns, `notation/format_25` ≈ 971 ns, `apply/validate` ≈ 34 ns, `coordinates/*` ≈ 18.6 ns.
- `solvers` — per-solve wall time for `TwoPhaseSolver` and `BidirectionalSolver` over a deterministic pool of eight 25-move random cubes (shared tables/ball warmed outside the timed region), plus `IdaStarSolver` on 4-move scrambles. Every timed solution is replayed on its cube and asserted solved, so a broken solver can never post a fast time. Criterion uses 10 samples and an 8 s measurement for the phase solvers.

```sh
cargo bench -p cube-bench                        # both targets
cargo bench -p cube-bench --bench cube           # cube-core microbenchmarks
cargo bench -p cube-bench --bench solvers        # solver timings
cargo bench -p cube-bench --bench solvers -- --quick
```

## What `cube-app` provides

- **Bevy + egui app** — Bevy 0.17.3 with `bevy_egui` 0.38.1, built with a minimal Bevy feature set. Both crates support Rust 1.88, matching the workspace MSRV.
- **3D cube visuals** — 26 cubie entities (8 corners, 12 edges, 6 moving face centers) with dark bodies and colored sticker slabs on the exposed faces; PBR materials lit by key/fill directional lights plus ambient light on a dark background. The "Colorblind-friendly cube colors" checkbox swaps the sticker materials at runtime to the Okabe-Ito palette (white U, vermillion R, bluish green F, yellow D, reddish purple L, blue B); every adjacent face pair stays distinct while opposite faces (which never touch) may share a hue family.
- **Orbit camera** — left-drag orbits, scroll wheel zooms (4.5–16.0 units), `Home` resets the view. Pointer input over the egui panel does not move the camera.
- **Control panel** — a resizable, scrollable left side panel. Shortcuts: `U R F D L B` turn a face clockwise (`Shift` = counter-clockwise), `Space` generates and applies a 25-move random scramble, `Backspace` resets to solved, `Enter` solves the current state, `P` toggles playback, `Left`/`Right` step through the solution one move at a time. The panel has Random scramble / Reset buttons, an animation speed slider (0.25×–4×), per-face buttons for clockwise, counter-clockwise, and half turns, and a live status/queue readout. Keyboard shortcuts are ignored while the scramble text box has focus.
- **Typed scrambles** — the text box accepts standard notation (`R U R' U2 F'`, `(R U R' U')6`, …) and applies it with Enter or Apply. Invalid input shows the parser error inline and leaves the cube unchanged; accepted input is normalized in the box. Scrambles apply instantly as a snapshot.
- **2D cube net** - a click-to-paint net with six 3×3 faces (54 facelets). Pick a face color, click cells to paint them, and press Check; the painted net is converted to a cube state and loaded. Centers are fixed.
- **Sequence analysis** - whenever the text box holds a parseable sequence, a compact "Sequence analysis · order N" header appears below it. Expanding it shows how many repetitions return to solved, the inverse sequence, the corner and edge pieces moved or twisted/flipped, and how many of the 20 pieces stay fixed (e.g. `R U R' U'` has order 6, inverse `U R U' R'`, moves 4 corners and 3 edges).
- **Background solving** — pick Two-phase, Bidirectional (the custom algorithm), or IDA* in the algorithm dropdown and press Solve. The selected `cube-solver` algorithm runs on a `std::thread`, sends sampled `SearchEvent`s over a bounded `crossbeam-channel`, and the panel shows the live phase, depth bound, current depth, and node count. The UI stays responsive while solving; scrambling or resetting cancels the active job, and manual turns are ignored until it finishes.
- **Playback timeline** — when a solution arrives, the panel shows algorithm, length, solve time, nodes expanded, packed pruning-table memory, and per-phase move count, nodes, and time. Moves appear as clickable buttons colored by phase (phase 1 orange, phase 2 blue; single-phase solvers use the phase-1 accent) with the current move highlighted. Play/Pause, Step back/forward, jump to start/end, a scrub slider, and clicking a move all keep the 3D cube and logical state in sync; the timeline reports the cursor position and switches to Replay at the end.
- **Move queue and animation** — manual turns and playback moves share one FIFO queue. The nine cubies of the active layer rotate around the cube center with smoothstep easing over 0.22–0.30 s per turn (scaled by the speed slider), then snap to exact grid positions. Pausing drops queued playback moves but lets the in-flight turn finish; stepping and scrubbing apply state snapshots directly. Manual turns cancel an existing solution session.
- **Visual/logical sync check** — debug builds reconstruct a full `Cube` (corner/edge permutations and orientations) from the visual cubie transforms every frame and `debug_assert_eq!` it against the logical state. Playback jumps and snapshots also verify the reconstructed cube against the expected state.
- **Visuals panel** — a resizable right-hand side panel (toggle with "Show visuals panel") with five tabs: Search, Solution, Tables, Space, and Compare. The Search tab consumes the live `SearchEvent` stream while the solver runs. The app configures both phase-based solvers to sample every 64th node (IDA* reports every node) over the bounded channel. The overview shows total nodes, average nodes per second, elapsed time, and the sampling ratio. Per-phase tabs (`Phase 1` / `Phase 2`) show the phase name, current iterative-deepening bound, current depth, and deepest sampled depth. For the custom solver the phase-2 tree shows the forward half of the bidirectional search and the phase name reads `Phase 2 (bidirectional)`.
- **Progress dashboard** — for the selected phase: a per-depth node histogram using sampling-weighted counts, and a heuristic-versus-depth chart with mean sampled heuristic bars colored on the same green→amber→red gradient and a `bound − depth` line showing the exact heuristic cutoff. Graph bounds adapt to the deepest sampled depth.
- **Live search tree** — a depth-limited tidy tree view (`Levels` 1–4) built from the sampled node paths. Visited nodes are colored by heuristic value (green low → red high, relative to the current bound), hollow circles are inferred prefixes leading to sampled descendants, dim dots hanging below expanded nodes are pruned or unseen children, and the current search path is outlined in white. Hovering a node shows its move path, heuristic, sampled visits, last bound, and pruned-child count. Phase-2 roots are tracked separately (up to 32 per phase) with the latest root shown. Storage is capped at 4 levels and 6,000 nodes per root.
- **Solution tab** — a subgroup funnel (all cube states → G1 subgroup → solved) with the band for the current logical state highlighted and the state's phase-1 distance (`h1`, to reach G1) or phase-2 distance (`h2`, to solved inside G1) shown; the funnel follows the playback cursor. When a solution exists, a heuristic-along-the-solution chart plots the pruning heuristic at every prefix, shades the phase 1 (amber) and phase 2 (blue) bands, marks where the path enters G1 with a dashed line, highlights the playback cursor, and supports hover tooltips and click-to-jump. A piece-cycle view lists corner and edge permutation cycles as chips with moved/fixed/twisted/flipped counts.
- **Tables tab** — switch between all six pruning tables. A summary card shows the phase goal, dimensions, state count, max/mean distance, bits per entry, and packed memory; the current cube's table coordinates and stored distance are highlighted in the distance histogram and ringed on the distance map. Each table has a distance histogram with compact counts and hover percentages, plus a downsampled distance heatmap (mean distance per cell, scaled dark → hot, with hover cell coordinate ranges).
- **Space tab** — a radial canonical neighborhood graph around the current state: the center, the 18 one-move neighbors, and the 243 allowed two-move descendants, colored by pruning heuristic with a blue ring for G1 states. The header reports the exact distinct-state counts by distance (1, 18, 243, 3,240 through depth 3). Hovering a node highlights its path and shows its move sequence, depth, and `h1`/`h2`; clicking pins it.
- **Compare tab** — runs two-phase, bidirectional, and IDA* (capped at depth 8 and 1,000,000 nodes) sequentially on the current cube state in a background worker after warming up the shared tables and near-solved ball. Result cards show moves, status, wall time, nodes, and a relative time bar with speed ratios among solved runs; results are marked stale when the cube changes.
- **3D piece tracker** — the "Piece tracker" section in the left panel tracks any of the 8 corners or 12 edges, selected with a Corner/Edge kind dropdown and a piece-name dropdown (default: the DFR corner). A glowing cyan cage of thin unlit bars surrounds that cubie in 3D and follows it every frame, including mid-turn during animations and after snapshot jumps or manual turns. Once a solution exists, the piece's route is drawn as a floating trail just outside the cube (scaled 1.65× from the cubie centers so segments parallel to the turned face stay visible): a pale start bead, a bead at every distinct stop, bright magenta segments already traversed, and muted purple segments still ahead, updating as the playback cursor moves. The panel reports the piece's current slot, home slot, how many solution moves it moves on, and the slot-by-slot path (e.g. `Visits 6 positions: UR -> UL -> ... -> UR`). "Draw trail along the solution" hides only the trail while keeping the cage. Pure trajectory logic lives in `app/src/tracker.rs` (`TrackedPiece`, `PieceTrajectory`, `TrailStop`); the halo and trail use unlit materials so they read clearly against every sticker palette.
- **Saved sessions** — "Save current" appends the current scramble (and solution, if one exists) to a JSON history stored in `sessions.json` next to the pruning-table cache; the newest 12 entries are kept, identical saves are moved to the front rather than duplicated, and each row offers Load and remove (`x`) buttons with a full tooltip (scramble, algorithm, solution moves, length, nodes, time). Loading cancels any active solve, restores the cube and visual cubies exactly (even for states reached only through manual turns), restores the solution session at step 0 with its stats and phase metadata, selects the Solution tab, and re-populates the scramble text and algorithm dropdown. Saved solutions are validated on load (cube state, move syntax, and that the moves actually solve the recorded start state; phase spans must be in range), and malformed files report an inline error instead of overwriting the in-memory state. Sessions can be loaded again after an app restart.
- **Tests** - 62 unit tests cover move geometry, visual/logical equivalence, layer membership, sticker orientation, palette distinctness, rebuilding visual cubies from a logical state, queue behavior, easing, the camera transform, playback snapshots at every solution prefix, worker-thread solves with event streaming for both phase-based solvers, the visuals data layer (weighted dashboard stats, implied prefixes, pruned-child inference, tree truncation, root eviction, tidy layout geometry, count/rate formatting, and the heuristic color gradient), and the inspector pieces: `insights` (subgroup funnel metrics, solution heuristic profiles, permutation cycles, canonical neighborhood tree and distinct distance counts, pruning-table summaries, coordinates, heatmap binning, and sequence order/inverse/moved-piece analysis), `compare` (sequential worker comparison, limits, cancellation, and outcome formatting), `inspector_ui` (profile chart geometry, radial layout, heat-ramp and formatting helpers, and a headless egui layout check that the Compare cards fit the side panel), `storage` (saved-cube round trips and validation, scramble/solution capture and restore, tampered-solution rejection, history persistence/dedup/bounds, missing/malformed/version-mismatched files, nested-directory creation, and solver key/label round trips), and `tracker` (unique home slots for all 20 pieces, the default DFR corner, piece positions matching cube states at every solution step, stop collapsing and path labels, trail points floating outside the cube surface, and single-turn adjacency). The full flow (random scramble, solve, live streaming progress, phase tabs, IDA* tree, typed scramble, invalid-input error, custom-solver selection/solve with both phases, playback, the visuals panel toggle, the Solution/Tables/Space/Compare tabs including chart hover and click-to-jump, all six pruning-table views, neighborhood hover/pinning, comparison runs with stale-state detection, saving and loading a session across an app restart, the colorblind palette, sequence analysis expansion, creation of the on-disk pruning-table cache, and the 3D piece tracker including timeline jumps, past/future trail coloring, corner and edge selection, and hiding the trail) was also verified interactively on Windows/Vulkan.

Face turns currently come from the keyboard and egui buttons; direct click-and-drag on cube faces is left for the visuals/polish milestones.

## Conventions

- Face order (and move index order): `U, R, F, D, L, B`; a move index is `face * 3 + (turns - 1)` for 1–3 clockwise quarter turns.
- Corner order: `URF, UFL, ULB, UBR, DFR, DLF, DBL, DRB`.
- Edge order: `UR, UF, UL, UB, DR, DF, DL, DB, FR, FL, BL, BR`.
- Arrays are indexed by **position**; at each position the value is the cubie there.
- A face turn is clockwise when looking directly at that face.
- Coordinate encodings and `write_to` behavior are documented in [`cube-core/src/coords.rs`](cube-core/src/coords.rs).

## Notes for the next milestones

- `rand` is pulled into `cube-core` with `default-features = false` and only the `std` feature, so the library does not depend on OS entropy and stays WASM-friendly. Tests enable `std_rng` for `StdRng`.
- The solver crate uses `std::thread`-friendly channels (`crossbeam-channel`) and Rayon for pruning-table construction; neither `cube-core` nor `solver` depends on Bevy or egui. The custom solver's near-solved ball is built in a `OnceLock` with a deterministic hasher and no dependencies.
- The app crate uses Bevy 0.17.3 and bevy_egui 0.38.1 because newer Bevy releases raise the MSRV above the workspace's Rust 1.88. Bevy default features are trimmed to the 3D rendering, winit, asset, log, and PBR features the app needs.
- The app starts a background thread at launch that loads the pruning tables from the on-disk cache (or builds and caches them on the first run), then builds table analytics and neighborhood counts so the inspector tabs and first solve do not pay for them on the UI thread. Per-frame inspector analyses (solution profile, cycles, neighborhood graph, selected heatmap) are cached in an `InspectorCache` resource keyed on the cube state or solution, and the static table analytics/heatmap grids are built lazily once.
- `bench` depends on `criterion` 0.8.2 and is a normal workspace member, so `cargo clippy --workspace --all-targets -- -D warnings` covers the benchmark targets too. `solver/tests/*` command-line tests set `RUBIKS_CUBE_DATA_DIR` to a temp directory so they never read or write the real per-user cache.
- `[profile.test] opt-level = 2` keeps search-heavy tests fast while retaining debug assertions; Bevy's 3D stack, the UI wiring, the search visuals, the custom solver selection, the Milestone 8 inspector tabs, and the polish features (saved sessions, colorblind palette, sequence analysis, table cache, 3D piece tracker) were compile-checked, tested, and launched interactively on Windows/Vulkan (AMD Radeon) during Milestone 3, 4, 6, 7, and 8 verification.
