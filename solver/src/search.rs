//! Move-ordering rules shared by the search algorithms.

use cube_core::{Face, Move};

/// Whether `next` may follow `previous` in a canonical move sequence.
///
/// Two rules:
///
/// 1. No two consecutive turns of the same face. They always combine into a
///    single one of the 18 moves, possibly shortening the sequence.
/// 2. Opposite faces commute, so adjacent turns of opposite faces are kept in
///    one fixed order: `U` before `D`, `R` before `L`, `F` before `B`.
///
/// Repeatedly applying these rules turns any move sequence into a canonical one
/// with the same result and no greater length, so searching only canonical
/// sequences preserves completeness for optimal search.
#[inline]
pub fn is_allowed_after(previous: Option<Move>, next: Move) -> bool {
    let Some(previous) = previous else {
        return true;
    };
    if previous.face() == next.face() {
        return false;
    }
    !matches!(
        (previous.face(), next.face()),
        (Face::D, Face::U) | (Face::L, Face::R) | (Face::B, Face::F)
    )
}

/// The move list searched at each node: all 18 moves, or the 10 moves that
/// preserve `G1` when `g1_only` is true.
#[inline]
pub fn search_moves(g1_only: bool) -> &'static [Move] {
    if g1_only { &Move::G1_MOVES } else { &Move::ALL }
}

/// Rewrite `moves` into canonical form without changing the resulting cube.
///
/// Adjacent turns of the same face are merged (and cancelled if they sum to a
/// full turn), and adjacent turns of opposite faces are put in the canonical
/// order enforced by [`is_allowed_after`]. The result is never longer than the
/// input and every adjacent pair satisfies [`is_allowed_after`].
pub fn canonicalize_moves(moves: &[Move]) -> Vec<Move> {
    let mut out = Vec::with_capacity(moves.len());
    for &mv in moves {
        push_canonical(&mut out, mv);
    }
    out
}

/// Insert `mv` at the end of a canonical sequence, fixing any same-face merge
/// or commuting-opposite swap that it creates.
fn push_canonical(out: &mut Vec<Move>, mut mv: Move) {
    loop {
        let Some(&last) = out.last() else {
            out.push(mv);
            return;
        };
        if last.face() == mv.face() {
            out.pop();
            let turns = (last.turns() + mv.turns()) % 4;
            if turns == 0 {
                return;
            }
            mv = Move::new(last.face(), turns);
            continue;
        }
        if !is_allowed_after(Some(last), mv) {
            // Two commuting opposite faces in the non-canonical order: place
            // `mv` first (it may merge with what precedes it), then re-insert
            // the move that was displaced.
            out.pop();
            push_canonical(out, mv);
            mv = last;
            continue;
        }
        out.push(mv);
        return;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cube_core::Cube;
    use proptest::prelude::*;

    #[test]
    fn rules() {
        assert!(is_allowed_after(None, Move::R));
        assert!(!is_allowed_after(Some(Move::R), Move::R));
        assert!(!is_allowed_after(Some(Move::R), Move::R2));
        assert!(!is_allowed_after(Some(Move::R), Move::R3));
        assert!(is_allowed_after(Some(Move::R), Move::L));
        assert!(is_allowed_after(Some(Move::R), Move::L2));
        assert!(is_allowed_after(Some(Move::R), Move::U));
        // Canonical order: U before D, R before L, F before B.
        assert!(is_allowed_after(Some(Move::U), Move::D));
        assert!(!is_allowed_after(Some(Move::D), Move::U));
        assert!(is_allowed_after(Some(Move::R), Move::L));
        assert!(!is_allowed_after(Some(Move::L), Move::R));
        assert!(is_allowed_after(Some(Move::F), Move::B));
        assert!(!is_allowed_after(Some(Move::B), Move::F));
    }

    #[test]
    fn commuting_swap_preserves_cube() {
        let pairs = [
            (Move::U, Move::D2),
            (Move::R3, Move::L),
            (Move::F2, Move::B3),
        ];
        for (a, b) in pairs {
            let ab = Cube::from_moves(&[a, b]);
            let ba = Cube::from_moves(&[b, a]);
            assert_eq!(ab, ba, "{a} and {b} must commute");
        }
    }

    #[test]
    fn canonicalize_merges_and_reorders() {
        let (u, u2, u3, r, r2, r3, d, l) = (
            Move::U,
            Move::U2,
            Move::U3,
            Move::R,
            Move::R2,
            Move::R3,
            Move::D,
            Move::L,
        );

        assert_eq!(canonicalize_moves(&[]), Vec::<Move>::new());
        assert_eq!(canonicalize_moves(&[r]), vec![r]);
        assert_eq!(canonicalize_moves(&[r, r2]), vec![r3]);
        assert_eq!(canonicalize_moves(&[r, r3]), Vec::<Move>::new());
        assert_eq!(canonicalize_moves(&[u, u]), vec![u2]);
        assert_eq!(canonicalize_moves(&[u2, u2]), Vec::<Move>::new());
        assert_eq!(canonicalize_moves(&[r, u, u3, r3]), Vec::<Move>::new());
        // D then U is out of order; move U left and merge with the first U.
        assert_eq!(canonicalize_moves(&[u, d, u]), vec![u2, d]);
        assert_eq!(canonicalize_moves(&[u, d, u3]), vec![d]);
        // Displacing a move must not leave a same-face pair behind.
        let input = [r, d, r3, l, r];
        let normalized = canonicalize_moves(&input);
        for pair in normalized.windows(2) {
            assert!(is_allowed_after(Some(pair[0]), pair[1]));
        }
        assert_eq!(Cube::from_moves(&input), Cube::from_moves(&normalized));
    }

    proptest! {
        #[test]
        fn canonicalize_preserves_cube_and_canonical_order(indices in prop::collection::vec(0usize..18, 0..24)) {
            let moves: Vec<Move> = indices.into_iter().map(|index| Move::ALL[index]).collect();
            let normalized = canonicalize_moves(&moves);
            prop_assert_eq!(Cube::from_moves(&moves), Cube::from_moves(&normalized));
            prop_assert!(normalized.len() <= moves.len());
            for (index, pair) in normalized.windows(2).enumerate() {
                prop_assert!(
                    is_allowed_after(Some(pair[0]), pair[1]),
                    "pair {} ({}, {}) is not canonical in {:?}",
                    index,
                    pair[0],
                    pair[1],
                    normalized
                );
            }
        }
    }
}
