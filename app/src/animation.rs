//! Move queue and eased layer-turn animation.

use std::collections::VecDeque;

use bevy::prelude::*;
use cube_core::Move;

use crate::geometry::{Cubie, in_layer, rotate_grid, rotation_for_turn, turn_axis_angle};
use crate::model::CubeState;
use crate::playback::PlaybackState;

const QUARTER_TURN_SECONDS: f32 = 0.22;
const HALF_TURN_SECONDS: f32 = 0.30;
const THREE_QUARTER_TURN_SECONDS: f32 = 0.26;
const MIN_DURATION: f32 = 0.02;

/// What completing a queued move means for the rest of the application.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveEffect {
    /// A manual turn; playback state is unaffected.
    Plain,
    /// A solution move played forward; advances the playback cursor.
    PlaybackForward,
    /// An inverse solution move used to step back; rewinds the cursor.
    PlaybackBackward,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct QueuedMove {
    mv: Move,
    effect: MoveEffect,
}

#[derive(Clone, Copy, Debug)]
struct ActiveTurn {
    entry: QueuedMove,
    elapsed: f32,
    duration: f32,
}

/// Pending and currently animating moves.
#[derive(Resource, Debug)]
pub struct MoveQueue {
    pending: VecDeque<QueuedMove>,
    active: Option<ActiveTurn>,
    /// Animation speed multiplier (1.0 is the default speed).
    pub speed: f32,
}

impl Default for MoveQueue {
    fn default() -> Self {
        Self {
            pending: VecDeque::new(),
            active: None,
            speed: 1.0,
        }
    }
}

impl MoveQueue {
    pub fn push_manual(&mut self, mv: Move) {
        self.pending.push_back(QueuedMove {
            mv,
            effect: MoveEffect::Plain,
        });
    }

    pub fn push_playback_forward(&mut self, mv: Move) {
        self.pending.push_back(QueuedMove {
            mv,
            effect: MoveEffect::PlaybackForward,
        });
    }

    pub fn push_playback_backward(&mut self, mv: Move) {
        self.pending.push_back(QueuedMove {
            mv,
            effect: MoveEffect::PlaybackBackward,
        });
    }

    pub fn extend_playback(&mut self, moves: impl IntoIterator<Item = Move>) {
        for mv in moves {
            self.push_playback_forward(mv);
        }
    }

    /// Drop queued solution moves after a pause. A manual move or the turn
    /// already in progress (if any) is kept.
    pub fn remove_pending_playback(&mut self) {
        self.pending
            .retain(|entry| entry.effect == MoveEffect::Plain);
    }

    pub fn clear(&mut self) {
        self.pending.clear();
        self.active = None;
    }

    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    pub fn active_move(&self) -> Option<Move> {
        self.active.map(|turn| turn.entry.mv)
    }

    pub fn is_idle(&self) -> bool {
        self.active.is_none() && self.pending.is_empty()
    }

    pub fn pending_moves(&self) -> impl Iterator<Item = Move> + '_ {
        self.pending.iter().map(|entry| entry.mv)
    }

    fn duration_for(&self, mv: Move) -> f32 {
        let base = match mv.turns() {
            1 => QUARTER_TURN_SECONDS,
            2 => HALF_TURN_SECONDS,
            _ => THREE_QUARTER_TURN_SECONDS,
        };
        (base / self.speed.max(0.05)).max(MIN_DURATION)
    }
}

/// Smooth ease-in/ease-out curve on `[0, 1]`.
#[inline]
pub fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Advance the active turn, interpolating the nine affected cubies around the
/// cube center, and settle it into `CubeState` when the turn completes.
/// Completed playback moves also advance or rewind the playback cursor.
pub fn animate_turns(
    time: Res<Time>,
    mut queue: ResMut<MoveQueue>,
    mut cube_state: ResMut<CubeState>,
    mut playback: ResMut<PlaybackState>,
    mut cubies: Query<(&mut Cubie, &mut Transform)>,
) {
    if queue.active.is_none() {
        let Some(next) = queue.pending.pop_front() else {
            return;
        };
        let duration = queue.duration_for(next.mv);
        queue.active = Some(ActiveTurn {
            entry: next,
            elapsed: 0.0,
            duration,
        });
    }

    let Some(active) = queue.active.as_mut() else {
        return;
    };
    active.elapsed = (active.elapsed + time.delta_secs()).min(active.duration);
    let progress = if active.duration > 0.0 {
        active.elapsed / active.duration
    } else {
        1.0
    };
    let entry = active.entry;
    let mv = entry.mv;
    let face = mv.face();
    let finished = progress >= 1.0;

    if finished {
        let turns = mv.turns();
        let rotation = rotation_for_turn(face, turns);
        for (mut cubie, mut transform) in &mut cubies {
            if in_layer(cubie.grid, face) {
                cubie.grid = rotate_grid(cubie.grid, face, turns);
                cubie.settled.translation = rotation * cubie.settled.translation;
                cubie.settled.rotation = rotation * cubie.settled.rotation;
                *transform = cubie.settled;
            }
        }
        cube_state.logical.apply(mv);
        queue.active = None;

        match entry.effect {
            MoveEffect::Plain => {}
            MoveEffect::PlaybackForward => {
                let len = playback
                    .session
                    .as_ref()
                    .map(|session| session.solution.moves.len());
                if let Some(len) = len {
                    playback.cursor = (playback.cursor + 1).min(len);
                    if playback.cursor >= len {
                        playback.playing = false;
                    }
                }
            }
            MoveEffect::PlaybackBackward => {
                if playback.session.is_some() {
                    playback.cursor = playback.cursor.saturating_sub(1);
                }
                playback.playing = false;
            }
        }
    } else {
        let eased = ease_in_out(progress);
        let (axis, total_angle) = turn_axis_angle(mv);
        let rotation = Quat::from_axis_angle(axis, total_angle * eased);
        for (cubie, mut transform) in &mut cubies {
            if in_layer(cubie.grid, face) {
                transform.translation = rotation * cubie.settled.translation;
                transform.rotation = rotation * cubie.settled.rotation;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cube_core::Move;

    #[test]
    fn queue_tracks_pending_moves() {
        let mut queue = MoveQueue::default();
        assert!(queue.is_idle());
        queue.push_manual(Move::R);
        queue.push_manual(Move::U);
        queue.push_playback_forward(Move::F2);
        assert!(!queue.is_idle());
        assert_eq!(queue.pending_len(), 3);
        assert_eq!(queue.active_move(), None);
        assert_eq!(
            queue.pending_moves().collect::<Vec<_>>(),
            vec![Move::R, Move::U, Move::F2]
        );
        queue.clear();
        assert!(queue.is_idle());
    }

    #[test]
    fn pausing_drops_only_pending_playback_moves() {
        let mut queue = MoveQueue::default();
        queue.push_playback_forward(Move::R);
        queue.push_manual(Move::U);
        queue.push_playback_forward(Move::F);
        queue.push_playback_backward(Move::F3);
        queue.remove_pending_playback();
        assert_eq!(queue.pending_moves().collect::<Vec<_>>(), vec![Move::U]);
        queue.clear();
        assert!(queue.is_idle());
    }

    #[test]
    fn duration_scales_with_speed_and_turns() {
        let mut queue = MoveQueue::default();
        let quarter = queue.duration_for(Move::R);
        let half = queue.duration_for(Move::R2);
        queue.speed = 2.0;
        assert!((queue.duration_for(Move::R) - quarter / 2.0).abs() < 1e-6);
        assert!(half > quarter);
    }

    #[test]
    fn easing_endpoints_and_monotonicity() {
        assert_eq!(ease_in_out(0.0), 0.0);
        assert_eq!(ease_in_out(1.0), 1.0);
        assert_eq!(ease_in_out(0.5), 0.5);
        let mut previous = 0.0;
        for step in 0..=20 {
            let value = ease_in_out(step as f32 / 20.0);
            assert!(value >= previous);
            previous = value;
        }
    }
}
