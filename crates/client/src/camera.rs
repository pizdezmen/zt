//! Камера сверху под углом, плавно следует за игроком. Колесо мыши = зум.

use bevy::{input::mouse::AccumulatedMouseScroll, prelude::*};

use crate::player::LocalPlayer;

/// Направление от игрока к камере (не нормализовано): сверху и чуть сзади.
const CAMERA_OFFSET_DIR: Vec3 = Vec3::new(0.0, 1.0, 0.62);
const MIN_DISTANCE: f32 = 6.0;
const MAX_DISTANCE: f32 = 30.0;
const FOLLOW_SHARPNESS: f32 = 8.0;

#[derive(Component)]
pub struct TopDownCamera {
    pub distance: f32,
}

pub struct TopDownCameraPlugin;

impl Plugin for TopDownCameraPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn_camera).add_systems(
            PostUpdate,
            follow_player.before(TransformSystems::Propagate),
        );
    }
}

fn spawn_camera(mut commands: Commands) {
    let distance = 11.0;
    commands.spawn((
        Name::new("Camera"),
        Camera3d::default(),
        TopDownCamera { distance },
        Transform::from_translation(CAMERA_OFFSET_DIR.normalize() * distance)
            .looking_at(Vec3::ZERO, Vec3::Y),
    ));
}

fn follow_player(
    time: Res<Time>,
    scroll: Res<AccumulatedMouseScroll>,
    player: Single<&Transform, (With<LocalPlayer>, Without<TopDownCamera>)>,
    camera: Single<(&mut Transform, &mut TopDownCamera)>,
) {
    let (mut cam_tf, mut cam) = camera.into_inner();
    if scroll.delta.y != 0.0 {
        cam.distance = (cam.distance * (1.0 - scroll.delta.y.signum() * 0.1))
            .clamp(MIN_DISTANCE, MAX_DISTANCE);
    }

    let focus = player.translation + Vec3::Y * 1.0;
    let target = focus + CAMERA_OFFSET_DIR.normalize() * cam.distance;
    let blend = 1.0 - (-FOLLOW_SHARPNESS * time.delta_secs()).exp();
    cam_tf.translation = cam_tf.translation.lerp(target, blend);
    let look_at = cam_tf.translation - CAMERA_OFFSET_DIR.normalize() * cam.distance;
    cam_tf.look_at(look_at, Vec3::Y);
}
