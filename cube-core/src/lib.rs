//! A headless, cubie-level model of the 3x3x3 Rubik's Cube.
//!
//! This crate is the foundation for the solver workspace. It has no UI
//! dependencies and is deterministic except where an RNG is passed in.
//!
//! # Conventions
//!
//! - Faces are ordered `U, R, F, D, L, B`; a move index is
//!   `face * 3 + (turns - 1)`.
//! - Corners are `URF, UFL, ULB, UBR, DFR, DLF, DBL, DRB`.
//! - Edges are `UR, UF, UL, UB, DR, DF, DL, DB, FR, FL, BL, BR`.
//! - Arrays are indexed by *position*; the value is the cubie at that position.
//! - A face turn is clockwise when looking directly at that face.
//! - Corner orientations are 0..2 and edge orientations are 0..1.
//!
//! # Example
//!
//! ```
//! use cube_core::{Cube, invert_moves, parse_moves};
//!
//! let scramble = parse_moves("R U R' U2 F'").unwrap();
//! let mut cube = Cube::from_moves(&scramble);
//! assert!(cube.is_valid());
//! assert!(!cube.is_solved());
//!
//! cube.apply_moves(&invert_moves(&scramble));
//! assert!(cube.is_solved());
//! ```

pub mod coords;
pub mod cube;
pub mod moves;
pub mod notation;

pub use coords::{
    Coordinate, CornerPerm, EdgePerm, Flip, MoveTable, SlicePerm, SlicePos, Twist, UdEdgePerm,
};
pub use cube::{Cube, Parity, ValidationError, permutation_parity};
pub use moves::{Face, Move, MoveTransform};
pub use notation::{
    MAX_SEQUENCE_LEN, ParseError, ParseErrorKind, format_moves, invert_moves, parse_moves,
};
