//! Тестовая площадка: земля и свет.

use std::f32::consts::PI;

use bevy::{light::CascadeShadowConfigBuilder, prelude::*};

pub struct WorldPlugin;

impl Plugin for WorldPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(GlobalAmbientLight {
            color: Color::srgb(0.85, 0.9, 1.0),
            brightness: 400.0,
            ..default()
        })
        .add_systems(Startup, spawn_world);
    }
}

fn spawn_world(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let flat = |materials: &mut Assets<StandardMaterial>, color: Color| {
        materials.add(StandardMaterial {
            base_color: color,
            perceptual_roughness: 0.95,
            ..default()
        })
    };

    // Земля: крупные плитки двух оттенков, чтобы было видно движение.
    let tile = 4.0;
    let tiles = 30;
    let tile_mesh = meshes.add(Plane3d::default().mesh().size(tile, tile));
    let grass_a = flat(&mut materials, Color::srgb(0.36, 0.46, 0.28));
    let grass_b = flat(&mut materials, Color::srgb(0.33, 0.43, 0.26));
    for x in -tiles..tiles {
        for z in -tiles..tiles {
            let material = if (x + z) % 2 == 0 { &grass_a } else { &grass_b };
            commands.spawn((
                Mesh3d(tile_mesh.clone()),
                MeshMaterial3d(material.clone()),
                Transform::from_xyz((x as f32 + 0.5) * tile, 0.0, (z as f32 + 0.5) * tile),
            ));
        }
    }

    // Солнце.
    commands.spawn((
        DirectionalLight {
            illuminance: 9000.0,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_rotation(Quat::from_euler(EulerRot::YXZ, -PI / 5.0, -PI / 3.2, 0.0)),
        CascadeShadowConfigBuilder {
            first_cascade_far_bound: 15.0,
            maximum_distance: 80.0,
            ..default()
        }
        .build(),
    ));
}
