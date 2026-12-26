# Rubik's Cube Solver in Rust: Project Plan

Manual input only (no webcam), native desktop first, with a WASM build as a bonus.

> **Status:** Milestones 1–8 are complete, plus the first round of polish. `cube-core` covers the cube model, notation, validation, and coordinates; `solver` provides the pruning tables (with an optional checksummed on-disk cache, `pruning-tables.bin`), optimal IDA* baseline, two-phase (Kociemba-style) solver, the custom `BidirectionalSolver` (phase 1 reaches `G1`; phase 2 searches forward and meets a precomputed 146,635-state near-solved ball), the path-aware sampled `SearchEvent` stream, and the `cube-solver` CLI; `app` renders the 3D cube in Bevy + egui with an orbit camera, queued eased face-turn animations, keyboard/panel controls, a debug visual/logical sync check, typed scramble input with inline errors and sequence analysis (order, inverse, affected pieces), a colorblind-friendly sticker palette, a background solver job for all three algorithms, a color-coded solution playback timeline with stats, a JSON-backed saved-session history (save/load/remove, up to 12 entries with validation on load), and a five-tab visuals panel: Search (per-phase progress dashboard with depth histogram and heuristic-vs-depth chart, plus a depth-limited search tree colored by heuristic with pruned branches dimmed), Solution (subgroup funnel with `h1`/`h2`, heuristic-along-solution chart with phase bands, G1 boundary, hover and click-to-jump, and piece-cycle view), Tables (all six pruning tables with stats, distance histograms, and downsampled distance heatmaps with current-cube marker), Space (radial canonical neighborhood graph with heuristic coloring, G1 rings, hover/click inspection, and distinct state counts through depth 3), and Compare (sequential in-app timing/nodes/moves comparison of all three solvers with stale-state detection). The `bench` crate adds Criterion benchmarks for `cube-core` and the solvers, and the 3D piece tracker follows any corner or edge with a glowing cyan cage and a solution trail (past segments bright magenta, future segments muted purple, start bead pale) that updates with playback. In the measured 1000-cube comparison the custom solver used about 8.1× less total time and 5.7× fewer nodes than two-phase at +0.71 moves average length. Still optional for later: WASM build, solver replay, learn mode, and light/dark UI themes. See [README.md](README.md) for usage and measured results.

## Tech stack

- **Bevy** for 3D rendering, animation, and input. It's ECS-based and has a good ecosystem.
- **bevy_egui** for the UI panels, plots, and tree views. egui makes plots and widgets quick to build.
- **egui_plot** for charts and **petgraph** for graph layout, if needed.
- **std::thread + crossbeam channels** to run the solver off the render thread and stream progress events back to the UI.
- **Rayon** to parallelize pruning-table generation.
- **Criterion** for benchmarks and **proptest** for property tests.

Bevy compiles to WASM, so the app can also run in the browser later.

## Workspace layout

```
cube-solver/
├── cube-core/     # cubie model, moves, coordinates, scramble parsing (no UI deps)
├── solver/        # pruning tables, search algorithms, event emitting
├── app/           # Bevy + egui application
└── bench/         # benchmarks and comparison against reference solvers
```

Keeping `cube-core` and `solver` free of UI code lets you test and benchmark them headlessly.

## Phase 1: Core cube model (`cube-core`)

1. Cubie representation: corner permutation (8) and orientation (0-2), edge permutation (12) and orientation (0-1).
2. The 18 moves as precomputed permutation and orientation tables, plus move composition.
3. Notation parser (`R U R' U2 F'`) and random-state scramble generator.
4. State validator (orientation sums, permutation parity, edge/corner parity linkage).
5. Coordinate conversions (corner orientation 2187, edge orientation 2048, slice position 495, corner permutation 40320, and so on) with move tables.
6. Tests: `R` x4 = identity, `(R U R' U')` x6 = identity, move-then-inverse = identity, and a round-trip through coordinates.

## Phase 2: Solver (`solver`)

Build this in stages so you always have something working:

1. **IDA\* with a corner pruning table.** This is slow but correct, and it's your baseline.
2. **Two-phase solver** (Kociemba-style) with move tables and pruning tables per phase.
3. **Your own algorithm.** Ideas to try:
   - A different phase decomposition, such as orientations first, then corners, then edges.
   - Custom pattern databases with different piece groupings, combined with `max()`.
   - Bidirectional search using a precomputed "near-solved" set.
4. A `Solver` trait so algorithms are swappable and comparable in the UI:

```rust
trait Solver {
    fn solve(&self, state: &Cube, events: &Sender<SearchEvent>) -> Solution;
}
```

`SearchEvent` is the key design decision. The solver emits events like `NodeExpanded { depth, heuristic, move }`, `PhaseStarted`, `DepthIncreased`, and `SolutionFound`. Almost every visual below feeds off this stream. Make it sampled or throttled, since you can explore millions of nodes per second.

## Phase 3: 3D cube rendering (`app`)

- 26 cubie meshes (or 27 with the hidden core) with colored sticker quads.
- Face turns animated by temporarily parenting the 9 affected cubies to a pivot entity, rotating it with easing, then snapping positions and re-parenting.
- Orbit camera (drag to rotate, scroll to zoom).
- Click-and-drag on faces to turn them, plus keyboard shortcuts for moves.
- A queue of pending moves so fast scrambles and solutions animate smoothly, with adjustable speed.
- Sync: the visual cube always mirrors the logical `Cube` state, with a debug check that they agree.

## Phase 4: UI panels (egui)

- **Input:** scramble text box, random scramble button, and a click-to-paint 2D cube net for entering a real cube's state manually (with validation errors shown inline).
- **Controls:** solve button, algorithm dropdown, animation speed, and a playback bar.
- **Solution timeline:** the move list as a scrubbable timeline with play, pause, step forward, and step back. Highlight the current move and color-code by phase.
- **Stats:** solution length, solve time, nodes explored, and table memory.

## Phase 5: Visualizations

This is where it gets fun. Roughly ordered by effort versus payoff:

1. **Search tree view.** Live visualization of IDA* exploration: nodes colored by heuristic value, pruned branches dimmed, with the current iterative-deepening depth shown. Render a depth-limited slice of the tree (the first 3-4 levels), since the full tree is astronomically large.
2. **Search progress dashboard.** Nodes per second, current depth bound, a per-depth node-count histogram, and the heuristic estimate versus actual depth.
3. **Phase funnel.** A diagram of the subgroup chain (full cube, then G1, then solved) showing which phase you're in, with the state's "distance to goal" in each.
4. **Heuristic along the solution.** A line chart of the pruning-table value at each step of the solution. In a good solution it trends down, and dips or plateaus show where the heuristic was uninformative.
5. **Pruning table heatmaps and histograms.** The distribution of distances in each table (a nice bell-ish curve), and a view of how full the tables are.
6. **State-space neighborhood graph.** A force-directed graph of states reachable within 2-3 moves of the current state, with edges labeled by move. It gives an intuitive sense of how fast the space explodes (18, then 243, then ~3,000).
7. **Algorithm comparison panel.** Run your solver and a reference solver on the same scramble and show side-by-side bars for length, time, and nodes. A batch mode over 1,000 random scrambles can plot a solution-length histogram per algorithm.
8. **Piece tracker.** Highlight where one chosen piece (say, the DRF corner) travels over the course of the solution, with a trail drawn in 3D.
9. **Cycle structure view.** Show the permutation as cycle diagrams (which pieces swap with which), so you can see what a move or algorithm does as a group action.
10. **Move-sequence analysis.** For a typed algorithm like `R U R' U'`, show its order (how many repeats until identity), the pieces it affects, and its inverse.
11. **Solver "replay":** scramble backwards through the solution to show the solve as the reverse of building the scramble.

## Phase 6: Polish and extras

- Save and load scrambles and solutions (serde + JSON), with a history list.
- Themes and colorblind-friendly palettes.
- Cache pruning tables to disk so startup is instant after the first run.
- WASM build with the tables fetched or generated in a worker.
- Optional: a "learn" mode that walks through a beginner method with the algorithm names highlighted.

## Suggested milestones

| # | Milestone | Done when |
|---|-----------|-----------|
| 1 | Cube core + tests | Moves and coordinates pass all property tests |
| 2 | Baseline IDA* solver | Solves scrambles up to ~8 moves from the CLI |
| 3 | 3D cube in Bevy | You can scramble and turn faces with animation |
| 4 | UI wiring | Typed scramble, solve, and playback timeline work end to end |
| 5 | Two-phase solver | Solves random cubes in ~20 moves quickly |
| 6 | Event stream + first visuals | Search tree view and stats dashboard are live |
| 7 | Your custom algorithm | Plugged in and compared against the baselines |
| 8 | Remaining visuals + polish | Done: visualization tabs (graph view, heatmaps, compare), 3D piece tracker, save/load history, on-disk table cache, colorblind palette, sequence analysis, Criterion `bench` crate; optional ideas left (WASM, replay/learn mode, light/dark themes) |

## Main risks

- **Pruning table build time and memory.** Use Rayon, bit-pack the entries (4 bits per state), and cache to disk.
- **Event flood.** Throttle or sample so the UI thread isn't swamped.
- **Visual and logical state drifting apart** during animations. Keep one source of truth and have the visuals follow it.
