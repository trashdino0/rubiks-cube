//! Microbenchmarks for the cube model, notation, and coordinates.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use cube_core::{
    Coordinate, CornerPerm, Cube, Flip, SlicePerm, SlicePos, Twist, UdEdgePerm, format_moves,
    parse_moves,
};
use rand::{SeedableRng, rngs::StdRng};

const SCRAMBLE: &str = "R U2 R' D' F2 L B' U' R2 F D2 L' B2 U2 R' F' D L2 U B' R2 D' F2";

fn bench_notation(c: &mut Criterion) {
    let moves = parse_moves(SCRAMBLE).expect("valid benchmark scramble");
    let mut group = c.benchmark_group("cube/notation");
    group.bench_function("parse_25", |b| {
        b.iter(|| parse_moves(black_box(SCRAMBLE)).expect("valid benchmark scramble"));
    });
    group.bench_function("format_25", |b| {
        b.iter(|| format_moves(black_box(&moves)));
    });
    group.finish();
}

fn bench_apply(c: &mut Criterion) {
    let moves = parse_moves(SCRAMBLE).expect("valid benchmark scramble");
    let scrambled = Cube::from_moves(&moves);
    let mut group = c.benchmark_group("cube/apply");
    group.bench_function("single_move", |b| {
        b.iter(|| {
            let mut cube = Cube::SOLVED;
            cube.apply(black_box(moves[0]));
            cube
        });
    });
    group.bench_function("25_moves", |b| {
        b.iter(|| {
            let mut cube = Cube::SOLVED;
            cube.apply_moves(black_box(&moves));
            cube
        });
    });
    group.bench_function("validate", |b| {
        b.iter(|| black_box(scrambled).validate());
    });
    group.bench_function("random_scramble_25", |b| {
        let mut rng = StdRng::seed_from_u64(0x5EED);
        b.iter(|| {
            let moves = Cube::random_scramble(black_box(&mut rng), 25);
            black_box(moves)
        });
    });
    group.finish();
}

fn bench_coordinates(c: &mut Criterion) {
    let mut rng = StdRng::seed_from_u64(0xC0DE);
    let cube = Cube::from_moves(&Cube::random_scramble(&mut rng, 25));
    let g1_cube = Cube::from_moves(
        &parse_moves("U R2 D' F2 L2 B2 U2 R2 F2 D L2").expect("valid G1 sequence"),
    );
    assert!(g1_cube.is_in_g1());

    let mut group = c.benchmark_group("cube/coordinates");
    group.bench_function("phase1", |b| {
        b.iter(|| {
            let cube = black_box(cube);
            (
                Twist::from_cube(&cube),
                Flip::from_cube(&cube),
                SlicePos::from_cube(&cube),
                CornerPerm::from_cube(&cube),
            )
        });
    });
    group.bench_function("phase2_in_g1", |b| {
        b.iter(|| {
            let cube = black_box(g1_cube);
            (
                SlicePerm::from_cube(&cube),
                UdEdgePerm::from_cube(&cube),
                CornerPerm::from_cube(&cube),
            )
        });
    });
    group.finish();
}

criterion_group!(benches, bench_notation, bench_apply, bench_coordinates);
criterion_main!(benches);
