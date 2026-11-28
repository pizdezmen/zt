//! Тестовая площадка: земля, свет и простые low-poly препятствия.

use std::f32::consts::PI;

use bevy::{light::CascadeShadowConfigBuilder, prelude::*};
use shared::Obstacle;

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

/// Простой детерминированный генератор, чтобы площадка была одинаковой.
struct Lcg(u32);

impl Lcg {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 >> 8) as f32 / (1u32 << 24) as f32
    }
    fn range(&mut self, min: f32, max: f32) -> f32 {
        min + (max - min) * self.next()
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

    // Дорога через площадку.
    commands.spawn((
        Mesh3d(
            meshes.add(
                Plane3d::default()
                    .mesh()
                    .size(8.0, tiles as f32 * tile * 2.0),
            ),
        ),
        MeshMaterial3d(flat(&mut materials, Color::srgb(0.3, 0.3, 0.32))),
        Transform::from_xyz(-12.0, 0.01, 0.0),
    ));

    let wall = flat(&mut materials, Color::srgb(0.75, 0.68, 0.55));
    let roof = flat(&mut materials, Color::srgb(0.55, 0.25, 0.2));
    let crate_mat = flat(&mut materials, Color::srgb(0.55, 0.4, 0.22));
    let trunk = flat(&mut materials, Color::srgb(0.4, 0.28, 0.18));
    let leaves = flat(&mut materials, Color::srgb(0.2, 0.42, 0.2));

    // Домики.
    for (pos, size) in [
        (Vec2::new(8.0, -10.0), Vec2::new(6.0, 5.0)),
        (Vec2::new(18.0, 4.0), Vec2::new(5.0, 7.0)),
        (Vec2::new(-24.0, -14.0), Vec2::new(7.0, 6.0)),
        (Vec2::new(4.0, 16.0), Vec2::new(8.0, 4.0)),
    ] {
        let height = 3.0;
        commands.spawn((
            Mesh3d(meshes.add(Cuboid::new(size.x, height, size.y))),
            MeshMaterial3d(wall.clone()),
            Transform::from_xyz(pos.x, height / 2.0, pos.y),
            Obstacle {
                half_extents: size / 2.0,
            },
        ));
        commands.spawn((
            Mesh3d(meshes.add(Cuboid::new(size.x + 0.4, 0.4, size.y + 0.4))),
            MeshMaterial3d(roof.clone()),
            Transform::from_xyz(pos.x, height + 0.2, pos.y),
        ));
    }

    let mut rng = Lcg(7);

    // Ящики.
    let crate_mesh = meshes.add(Cuboid::new(1.0, 1.0, 1.0));
    for _ in 0..25 {
        let pos = Vec2::new(rng.range(-50.0, 50.0), rng.range(-50.0, 50.0));
        if pos.length() < 4.0 {
            continue;
        }
        commands.spawn((
            Mesh3d(crate_mesh.clone()),
            MeshMaterial3d(crate_mat.clone()),
            Transform::from_xyz(pos.x, 0.5, pos.y),
            Obstacle {
                half_extents: Vec2::splat(0.5),
            },
        ));
    }

    // Деревья: ствол + конус кроны, столкновение по стволу.
    let trunk_mesh = meshes.add(Cylinder::new(0.2, 1.6));
    let crown_mesh = meshes.add(Cone {
        radius: 1.4,
        height: 3.2,
    });
    for _ in 0..60 {
        let pos = Vec2::new(rng.range(-60.0, 60.0), rng.range(-60.0, 60.0));
        if pos.length() < 6.0 || (pos.x + 12.0).abs() < 5.0 {
            continue;
        }
        let scale = rng.range(0.8, 1.4);
        commands
            .spawn((
                Mesh3d(trunk_mesh.clone()),
                MeshMaterial3d(trunk.clone()),
                Transform::from_xyz(pos.x, 0.8 * scale, pos.y).with_scale(Vec3::splat(scale)),
                Obstacle {
                    half_extents: Vec2::splat(0.25 * scale),
                },
            ))
            .with_child((
                Mesh3d(crown_mesh.clone()),
                MeshMaterial3d(leaves.clone()),
                Transform::from_xyz(0.0, 2.2, 0.0),
            ));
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
