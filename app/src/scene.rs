//! Startup scene: camera, lights, and the 26 cubie entities with stickers.

use bevy::prelude::*;
use cube_core::Face;

use crate::camera::OrbitCamera;
use crate::geometry::{
    CUBIE_SIZE, Cubie, Palette, STICKER_SIZE, STICKER_THICKNESS, face_color, face_normal_int,
    grid_to_translation, sticker_rotation,
};

/// Material handles for the six sticker colors, kept so the palette can be
/// switched at runtime without rebuilding the cube.
#[derive(Resource, Clone, Debug)]
pub struct StickerMaterials(pub [Handle<StandardMaterial>; 6]);

pub fn setup_scene(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    commands.insert_resource(ClearColor(Color::srgb(0.045, 0.05, 0.075)));

    let orbit = OrbitCamera::default();
    commands.spawn((
        Name::new("Main Camera"),
        Camera3d::default(),
        orbit.camera_transform(),
    ));

    commands.insert_resource(AmbientLight {
        brightness: 240.0,
        ..default()
    });

    commands.spawn((
        Name::new("Key Light"),
        DirectionalLight {
            illuminance: 8_500.0,
            ..default()
        },
        Transform::from_xyz(5.0, 8.0, 6.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));

    commands.spawn((
        Name::new("Fill Light"),
        DirectionalLight {
            illuminance: 2_600.0,
            color: Color::srgb(0.72, 0.82, 1.0),
            ..default()
        },
        Transform::from_xyz(-6.0, 2.0, -5.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));

    spawn_cube(&mut commands, &mut meshes, &mut materials);
}

fn spawn_cube(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
) {
    let body_mesh = meshes.add(Cuboid::new(CUBIE_SIZE, CUBIE_SIZE, CUBIE_SIZE));
    let sticker_mesh = meshes.add(Cuboid::new(STICKER_SIZE, STICKER_SIZE, STICKER_THICKNESS));
    let body_material = materials.add(StandardMaterial {
        base_color: Color::srgb(0.022, 0.022, 0.028),
        perceptual_roughness: 0.55,
        metallic: 0.05,
        ..default()
    });
    let sticker_materials: [Handle<StandardMaterial>; 6] = Face::ALL.map(|face| {
        materials.add(StandardMaterial {
            base_color: face_color(face, Palette::Standard),
            perceptual_roughness: 0.28,
            metallic: 0.05,
            ..default()
        })
    });
    commands.insert_resource(StickerMaterials(sticker_materials.clone()));
    let sticker_offset = CUBIE_SIZE * 0.5 + STICKER_THICKNESS * 0.5 - 0.006;

    for x in -1..=1 {
        for y in -1..=1 {
            for z in -1..=1 {
                let grid = IVec3::new(x, y, z);
                if grid == IVec3::ZERO {
                    continue;
                }

                let mut entity = commands.spawn((
                    Name::new(format!("Cubie {x},{y},{z}")),
                    Mesh3d(body_mesh.clone()),
                    MeshMaterial3d(body_material.clone()),
                    Transform::from_translation(grid_to_translation(grid)),
                    Cubie::new(grid),
                ));

                entity.with_children(|parent| {
                    for face in Face::ALL {
                        let normal = face_normal_int(face);
                        if grid.dot(normal) != 1 {
                            continue;
                        }
                        parent.spawn((
                            Name::new(format!("Sticker {face}")),
                            Mesh3d(sticker_mesh.clone()),
                            MeshMaterial3d(sticker_materials[face as usize].clone()),
                            Transform::from_translation(normal.as_vec3() * sticker_offset)
                                .with_rotation(sticker_rotation(face)),
                        ));
                    }
                });
            }
        }
    }
}
