//! Milestone 1 acceptance tests: known move identities, parser round trips,
//! random-state generation and coordinate round trips.

use cube_core::{
    Coordinate, CornerPerm, Cube, EdgePerm, Flip, Move, SlicePerm, SlicePos, Twist, UdEdgePerm,
    format_moves, invert_moves, parse_moves,
};
use proptest::prelude::*;
use rand::{RngExt, SeedableRng, rngs::StdRng};

#[test]
fn r_turn_matches_reference_state() {
    let cube = Cube::from_moves(&[Move::R]);
    assert_eq!(cube.cp, [4, 1, 2, 0, 7, 5, 6, 3]);
    assert_eq!(cube.co, [2, 0, 0, 1, 1, 0, 0, 2]);
    assert_eq!(cube.ep, [8, 1, 2, 3, 11, 5, 6, 7, 4, 9, 10, 0]);
    assert_eq!(cube.eo, [0; 12]);
    assert!(cube.is_valid());
}

#[test]
fn u_turn_matches_reference_state() {
    let cube = Cube::from_moves(&[Move::U]);
    assert_eq!(cube.cp, [3, 0, 1, 2, 4, 5, 6, 7]);
    assert_eq!(cube.co, [0; 8]);
    assert_eq!(cube.ep, [3, 0, 1, 2, 4, 5, 6, 7, 8, 9, 10, 11]);
    assert_eq!(cube.eo, [0; 12]);
}

#[test]
fn every_move_has_order_four() {
    for m in Move::ALL {
        let mut cube = Cube::SOLVED;
        for _ in 0..4 {
            cube.apply(m);
        }
        assert!(cube.is_solved(), "move {m} did not have order 4");
    }
}

#[test]
fn r_four_times_is_identity() {
    let mut cube = Cube::SOLVED;
    for _ in 0..4 {
        cube.apply(Move::R);
    }
    assert!(cube.is_solved());
}

#[test]
fn sexy_move_has_order_six() {
    let sexy = parse_moves("R U R' U'").unwrap();
    let mut cube = Cube::SOLVED;
    for repeat in 1..=6 {
        cube.apply_moves(&sexy);
        if repeat < 6 {
            assert!(
                !cube.is_solved(),
                "sexy move unexpectedly solved at {repeat}"
            );
        }
    }
    assert!(cube.is_solved());
}

#[test]
fn r_u_has_order_105() {
    let mut cube = Cube::SOLVED;
    for repeat in 1..=105 {
        cube.apply(Move::R);
        cube.apply(Move::U);
        if repeat < 105 {
            assert!(!cube.is_solved(), "R U unexpectedly solved at {repeat}");
        }
    }
    assert!(cube.is_solved());
}

#[test]
fn move_then_inverse_is_identity() {
    for m in Move::ALL {
        let mut cube = Cube::from_moves(&[m]);
        cube.apply(m.inverse());
        assert!(cube.is_solved(), "move {m} followed by its inverse");
    }
}

#[test]
fn random_scramble_is_valid_and_invertible() {
    let mut rng = StdRng::seed_from_u64(99);
    for _ in 0..100 {
        let scramble = Cube::random_scramble(&mut rng, 30);
        let mut cube = Cube::from_moves(&scramble);
        assert!(cube.is_valid());
        cube.apply_moves(&invert_moves(&scramble));
        assert!(cube.is_solved());
    }
}

#[test]
fn g1_coordinates_round_trip() {
    let mut rng = StdRng::seed_from_u64(3);
    for _ in 0..200 {
        let mut cube = Cube::SOLVED;
        for _ in 0..40 {
            let m = Move::G1_MOVES[rng.random_range(0..Move::G1_MOVES.len())];
            cube.apply(m);
        }
        assert!(cube.is_in_g1());

        let slice_perm = SlicePerm::from_cube(&cube).unwrap();
        let mut rebuilt = Cube::SOLVED;
        slice_perm.write_to(&mut rebuilt);
        assert_eq!(SlicePerm::from_cube(&rebuilt), Some(slice_perm));

        let ud_edges = UdEdgePerm::from_cube(&cube).unwrap();
        let mut rebuilt = Cube::SOLVED;
        ud_edges.write_to(&mut rebuilt);
        assert_eq!(UdEdgePerm::from_cube(&rebuilt), Some(ud_edges));
    }
}

proptest! {
    #[test]
    fn inverse_undoes_any_sequence(moves in prop::collection::vec((0usize..Move::COUNT).prop_map(|i| Move::from_index(i).unwrap()), 0..80)) {
        let mut cube = Cube::from_moves(&moves);
        prop_assert!(cube.is_valid());
        cube.apply_moves(&invert_moves(&moves));
        prop_assert!(cube.is_solved());
    }

    #[test]
    fn format_parse_round_trip(moves in prop::collection::vec((0usize..Move::COUNT).prop_map(|i| Move::from_index(i).unwrap()), 0..80)) {
        let text = format_moves(&moves);
        prop_assert_eq!(parse_moves(&text).unwrap(), moves);
    }

    #[test]
    fn random_states_are_solvable(seed in any::<u64>()) {
        let mut rng = StdRng::seed_from_u64(seed);
        let cube = Cube::random(&mut rng);
        prop_assert!(cube.is_valid());
        prop_assert_eq!(cube.validate(), Ok(()));
    }

    #[test]
    fn phase_one_coordinates_round_trip(seed in any::<u64>()) {
        let mut rng = StdRng::seed_from_u64(seed);
        let cube = Cube::random(&mut rng);

        let twist = Twist::from_cube(&cube).unwrap();
        let mut rebuilt = Cube::SOLVED;
        twist.write_to(&mut rebuilt);
        prop_assert_eq!(Twist::from_cube(&rebuilt), Some(twist));

        let flip = Flip::from_cube(&cube).unwrap();
        let mut rebuilt = Cube::SOLVED;
        flip.write_to(&mut rebuilt);
        prop_assert_eq!(Flip::from_cube(&rebuilt), Some(flip));

        let corners = CornerPerm::from_cube(&cube).unwrap();
        let mut rebuilt = Cube::SOLVED;
        corners.write_to(&mut rebuilt);
        prop_assert_eq!(CornerPerm::from_cube(&rebuilt), Some(corners));

        let slice = SlicePos::from_cube(&cube).unwrap();
        let mut rebuilt = Cube::SOLVED;
        slice.write_to(&mut rebuilt);
        prop_assert_eq!(SlicePos::from_cube(&rebuilt), Some(slice));

        let edges = EdgePerm::from_cube(&cube);
        let mut rebuilt = Cube::SOLVED;
        edges.write_to(&mut rebuilt);
        prop_assert_eq!(EdgePerm::from_cube(&rebuilt), edges);
    }
}
