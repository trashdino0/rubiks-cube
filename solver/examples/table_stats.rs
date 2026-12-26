//! Development helper: print pruning-table sizes, distances and build time.
//!
//! ```sh
//! cargo run --release -p cube-solver --example table_stats
//! ```

use std::time::Instant;

use cube_solver::{PruningTable, PruningTables};

fn print_table(name: &str, table: &PruningTable) {
    let histogram = table.histogram();
    println!(
        "{name:<22} states={:>9} bits/entry={} max={:>2} bytes={:>9}",
        table.len(),
        table.bits_per_entry(),
        table.max_distance(),
        table.memory_bytes()
    );
    println!("{:<22} histogram={histogram:?}", "");
}

fn main() {
    let started = Instant::now();
    let tables = PruningTables::build();
    let elapsed = started.elapsed();

    println!("build time: {elapsed:?}");
    println!("total packed size: {} bytes", tables.memory_bytes());
    println!();
    print_table("twist x slice", &tables.twist_slice);
    print_table("flip x slice", &tables.flip_slice);
    print_table("twist x flip", &tables.twist_flip);
    print_table("corner perm (full)", &tables.corner_perm);
    print_table("p2 corner x slice", &tables.phase2_corner_slice);
    print_table("p2 ud-edge x slice", &tables.phase2_ud_edge_slice);
}
