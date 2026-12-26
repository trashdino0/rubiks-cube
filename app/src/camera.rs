//! Mouse-driven orbit camera.

use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll};
use bevy::prelude::*;
use bevy_egui::input::EguiWantsInput;

const DEFAULT_YAW: f32 = 0.62;
const DEFAULT_PITCH: f32 = 0.42;
const DEFAULT_DISTANCE: f32 = 8.2;
const MIN_DISTANCE: f32 = 4.5;
const MAX_DISTANCE: f32 = 16.0;
const PITCH_LIMIT: f32 = 1.45;
const ORBIT_SENSITIVITY: f32 = 0.008;
const ZOOM_SENSITIVITY: f32 = 0.12;

/// Orbit camera parameters around the cube at the origin.
#[derive(Resource, Debug, Clone, Copy)]
pub struct OrbitCamera {
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            yaw: DEFAULT_YAW,
            pitch: DEFAULT_PITCH,
            distance: DEFAULT_DISTANCE,
        }
    }
}

impl OrbitCamera {
    /// Camera transform looking at the cube center.
    pub fn camera_transform(&self) -> Transform {
        let horizontal = self.distance * self.pitch.cos();
        let position = Vec3::new(
            horizontal * self.yaw.sin(),
            self.distance * self.pitch.sin(),
            horizontal * self.yaw.cos(),
        );
        Transform::from_translation(position).looking_at(Vec3::ZERO, Vec3::Y)
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Rotate the camera by dragging with the left mouse button and zoom with the
/// scroll wheel. Input over an egui area is ignored. `Home` resets the view.
pub fn orbit_camera(
    keys: Res<ButtonInput<KeyCode>>,
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    wants_input: Res<EguiWantsInput>,
    mut orbit: ResMut<OrbitCamera>,
    mut camera: Query<&mut Transform, With<Camera3d>>,
) {
    if keys.just_pressed(KeyCode::Home) && !wants_input.wants_any_keyboard_input() {
        orbit.reset();
    }

    let pointer_free = !wants_input.wants_any_pointer_input();
    if pointer_free && mouse_buttons.pressed(MouseButton::Left) {
        orbit.yaw -= motion.delta.x * ORBIT_SENSITIVITY;
        orbit.pitch =
            (orbit.pitch + motion.delta.y * ORBIT_SENSITIVITY).clamp(-PITCH_LIMIT, PITCH_LIMIT);
    }
    if pointer_free && scroll.delta.y != 0.0 {
        orbit.distance = (orbit.distance * (-scroll.delta.y * ZOOM_SENSITIVITY).exp())
            .clamp(MIN_DISTANCE, MAX_DISTANCE);
    }

    if let Ok(mut transform) = camera.single_mut() {
        *transform = orbit.camera_transform();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_camera_looks_at_the_origin_from_the_expected_distance() {
        let orbit = OrbitCamera::default();
        let transform = orbit.camera_transform();
        assert!((transform.translation.length() - DEFAULT_DISTANCE).abs() < 1e-4);
        let direction = transform.translation.normalize();
        assert!((direction.x - 0.62_f32.sin() * 0.42_f32.cos()).abs() < 1e-4);
        assert!((direction.y - 0.42_f32.sin()).abs() < 1e-4);
        assert!((direction.z - 0.62_f32.cos() * 0.42_f32.cos()).abs() < 1e-4);

        let target = transform.translation + transform.forward() * DEFAULT_DISTANCE;
        assert!(target.abs_diff_eq(Vec3::ZERO, 1e-4), "target was {target}");
    }

    #[test]
    fn reset_restores_defaults() {
        let mut orbit = OrbitCamera {
            yaw: 1.0,
            pitch: -0.5,
            distance: 12.0,
        };
        orbit.reset();
        assert_eq!(orbit.yaw, DEFAULT_YAW);
        assert_eq!(orbit.pitch, DEFAULT_PITCH);
        assert_eq!(orbit.distance, DEFAULT_DISTANCE);
    }
}
