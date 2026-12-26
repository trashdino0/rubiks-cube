//! Move notation parsing and formatting.
//!
//! Supported syntax:
//!
//! - Face turns `U R F D L B`, optionally followed by `2` or `'`/`’`.
//! - Whitespace and commas between turns are ignored, so `RUR'U'` also parses.
//! - Groups with repetition, such as `(R U R' U')6`.
//! - Lowercase face letters are accepted as their uppercase equivalents.
//!
//! Wide moves, slice moves and whole-cube rotations are intentionally not
//! supported; expand them into face turns before parsing.

use core::fmt;

use crate::moves::{Face, Move};

/// Maximum number of moves a single parsed sequence may expand to.
pub const MAX_SEQUENCE_LEN: usize = 100_000;

/// Maximum nesting depth of parenthesised groups.
pub const MAX_GROUP_DEPTH: usize = 32;

/// Parse a move sequence.
pub fn parse_moves(input: &str) -> Result<Vec<Move>, ParseError> {
    let mut parser = Parser {
        input,
        pos: 0,
        depth: 0,
    };
    let moves = parser.parse_sequence(false)?;
    Ok(moves)
}

/// Format a move sequence in standard notation, separated by spaces.
pub fn format_moves(moves: &[Move]) -> String {
    let mut out = String::new();
    for (i, m) in moves.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&m.to_string());
    }
    out
}

/// The inverse of a sequence: reverse the order and invert each move.
pub fn invert_moves(moves: &[Move]) -> Vec<Move> {
    moves.iter().rev().map(|m| m.inverse()).collect()
}

/// An error produced while parsing notation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParseError {
    /// Byte offset into the input where the problem was detected.
    pub position: usize,
    pub kind: ParseErrorKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseErrorKind {
    UnexpectedCharacter(char),
    UnterminatedGroup,
    UnmatchedCloseParen,
    EmptyGroup,
    InvalidRepeat,
    GroupsTooDeep,
    SequenceTooLong,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            ParseErrorKind::UnexpectedCharacter(c) => {
                write!(f, "unexpected character {c:?} at byte {}", self.position)
            }
            ParseErrorKind::UnterminatedGroup => {
                write!(f, "unclosed '(' at byte {}", self.position)
            }
            ParseErrorKind::UnmatchedCloseParen => {
                write!(f, "unmatched ')' at byte {}", self.position)
            }
            ParseErrorKind::EmptyGroup => {
                write!(f, "empty group at byte {}", self.position)
            }
            ParseErrorKind::InvalidRepeat => {
                write!(f, "invalid group repeat count at byte {}", self.position)
            }
            ParseErrorKind::GroupsTooDeep => write!(
                f,
                "groups nested deeper than {MAX_GROUP_DEPTH} levels at byte {}",
                self.position
            ),
            ParseErrorKind::SequenceTooLong => write!(
                f,
                "sequence expands past the {MAX_SEQUENCE_LEN}-move limit at byte {}",
                self.position
            ),
        }
    }
}

impl std::error::Error for ParseError {}

struct Parser<'a> {
    input: &'a str,
    pos: usize,
    depth: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.input[self.pos..].chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn skip_separators(&mut self) {
        while matches!(self.peek(), Some(c) if c.is_whitespace() || c == ',') {
            self.bump();
        }
    }

    fn error(&self, kind: ParseErrorKind) -> ParseError {
        ParseError {
            position: self.pos,
            kind,
        }
    }

    fn parse_sequence(&mut self, in_group: bool) -> Result<Vec<Move>, ParseError> {
        let mut moves = Vec::new();

        loop {
            self.skip_separators();
            match self.peek() {
                None => break,
                Some(')') if in_group => break,
                Some(')') => return Err(self.error(ParseErrorKind::UnmatchedCloseParen)),
                Some('(') => {
                    let open = self.pos;
                    if self.depth >= MAX_GROUP_DEPTH {
                        return Err(self.error(ParseErrorKind::GroupsTooDeep));
                    }
                    self.bump();
                    self.depth += 1;
                    let inner = self.parse_sequence(true)?;
                    self.depth -= 1;

                    if self.peek() != Some(')') {
                        return Err(ParseError {
                            position: open,
                            kind: ParseErrorKind::UnterminatedGroup,
                        });
                    }
                    self.bump();

                    if inner.is_empty() {
                        return Err(ParseError {
                            position: open,
                            kind: ParseErrorKind::EmptyGroup,
                        });
                    }

                    self.skip_separators();
                    let repeat = self.parse_repeat()?;
                    let total = inner
                        .len()
                        .checked_mul(repeat)
                        .ok_or_else(|| self.error(ParseErrorKind::SequenceTooLong))?;
                    if moves.len().saturating_add(total) > MAX_SEQUENCE_LEN {
                        return Err(self.error(ParseErrorKind::SequenceTooLong));
                    }
                    for _ in 0..repeat {
                        moves.extend_from_slice(&inner);
                    }
                }
                Some(_) => {
                    let m = self.parse_move()?;
                    if moves.len() >= MAX_SEQUENCE_LEN {
                        return Err(self.error(ParseErrorKind::SequenceTooLong));
                    }
                    moves.push(m);
                }
            }
        }

        Ok(moves)
    }

    fn parse_move(&mut self) -> Result<Move, ParseError> {
        let start = self.pos;
        let Some(c) = self.bump() else {
            return Err(ParseError {
                position: start,
                kind: ParseErrorKind::UnexpectedCharacter('\0'),
            });
        };
        let face = match c.to_ascii_uppercase() {
            'U' => Face::U,
            'R' => Face::R,
            'F' => Face::F,
            'D' => Face::D,
            'L' => Face::L,
            'B' => Face::B,
            _ => {
                return Err(ParseError {
                    position: start,
                    kind: ParseErrorKind::UnexpectedCharacter(c),
                });
            }
        };

        let turns = match self.peek() {
            Some('2') => {
                self.bump();
                2
            }
            Some('\'') | Some('’') => {
                self.bump();
                3
            }
            _ => 1,
        };
        Ok(Move::new(face, turns))
    }

    fn parse_repeat(&mut self) -> Result<usize, ParseError> {
        let start = self.pos;
        let mut value = 0usize;
        let mut any = false;
        while let Some(digit) = self.peek().and_then(|c| c.to_digit(10)) {
            any = true;
            value = value
                .checked_mul(10)
                .and_then(|v| v.checked_add(digit as usize))
                .ok_or(ParseError {
                    position: start,
                    kind: ParseErrorKind::InvalidRepeat,
                })?;
            self.bump();
        }
        if !any {
            return Ok(1);
        }
        if value == 0 {
            return Err(ParseError {
                position: start,
                kind: ParseErrorKind::InvalidRepeat,
            });
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Cube;

    #[test]
    fn parses_basic_notation() {
        assert_eq!(
            parse_moves("R U R' U2 F'").unwrap(),
            vec![Move::R, Move::U, Move::R3, Move::U2, Move::F3]
        );
        assert_eq!(parse_moves("r2 u'").unwrap(), vec![Move::R2, Move::U3]);
        assert_eq!(
            parse_moves("RUR'U'").unwrap(),
            vec![Move::R, Move::U, Move::R3, Move::U3]
        );
        assert_eq!(
            parse_moves(" R, U ,  F2 ").unwrap(),
            vec![Move::R, Move::U, Move::F2]
        );
        assert_eq!(
            parse_moves("R U R’").unwrap(),
            vec![Move::R, Move::U, Move::R3]
        );
        assert!(parse_moves("").unwrap().is_empty());
    }

    #[test]
    fn parses_groups() {
        assert_eq!(parse_moves("(R U R' U')6").unwrap().len(), 24);
        assert_eq!(
            parse_moves("(R U)2 (F)3").unwrap(),
            vec![
                Move::R,
                Move::U,
                Move::R,
                Move::U,
                Move::F,
                Move::F,
                Move::F
            ]
        );
        assert_eq!(parse_moves("((R U)2 F')2").unwrap().len(), 10);
    }

    #[test]
    fn formats_round_trip() {
        let input = "R U R' U2 F' D L2 B'";
        let moves = parse_moves(input).unwrap();
        assert_eq!(format_moves(&moves), "R U R' U2 F' D L2 B'");
        assert_eq!(parse_moves(&format_moves(&moves)).unwrap(), moves);
    }

    #[test]
    fn inverse_sequence_undoes_moves() {
        let moves = parse_moves("R U R' U' F2 D' L B'").unwrap();
        let inverse = invert_moves(&moves);
        let mut cube = Cube::SOLVED;
        cube.apply_moves(&moves);
        cube.apply_moves(&inverse);
        assert!(cube.is_solved());
    }

    #[test]
    fn reports_errors_with_positions() {
        assert_eq!(
            parse_moves("R X").unwrap_err(),
            ParseError {
                position: 2,
                kind: ParseErrorKind::UnexpectedCharacter('X')
            }
        );
        assert_eq!(
            parse_moves("R2'").unwrap_err(),
            ParseError {
                position: 2,
                kind: ParseErrorKind::UnexpectedCharacter('\'')
            }
        );
        assert_eq!(
            parse_moves("(R U").unwrap_err(),
            ParseError {
                position: 0,
                kind: ParseErrorKind::UnterminatedGroup
            }
        );
        assert_eq!(
            parse_moves("R)").unwrap_err(),
            ParseError {
                position: 1,
                kind: ParseErrorKind::UnmatchedCloseParen
            }
        );
        assert_eq!(
            parse_moves("()").unwrap_err(),
            ParseError {
                position: 0,
                kind: ParseErrorKind::EmptyGroup
            }
        );
        assert_eq!(
            parse_moves("(R)0").unwrap_err().kind,
            ParseErrorKind::InvalidRepeat
        );
        assert_eq!(
            parse_moves("(R)100001").unwrap_err().kind,
            ParseErrorKind::SequenceTooLong
        );
    }
}
