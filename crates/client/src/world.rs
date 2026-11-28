//! Свет. Землю строит [`crate::terrain`].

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

fn spawn_world(mut commands: Commands) {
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
