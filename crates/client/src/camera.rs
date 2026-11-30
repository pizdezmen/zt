//! Камера. Два режима, переключаются на F5:
//! - из-за спины (по умолчанию): мышь крутит камеру, персонаж смотрит туда же, прицел в центре;
//! - сверху: камера над игроком, персонаж смотрит на курсор.
//! Колесо мыши = зум в обоих режимах. Пока открыто меню (пауза), камера стоит,
//! а курсор свободен.
//!
//! В машине камера смотрит на машину издалека и выше. Мышью её можно крутить;
//! если мышь не трогать, на ходу она сама заходит за машину.

use shared::weapon::AimPose;
use bevy::{
    input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll},
    prelude::*,
    window::{CursorGrabMode, CursorOptions},
};

use avian3d::prelude::{Collider, ShapeCastConfig, SpatialQuery, SpatialQueryFilter};
use shared::physics::GameLayer;
use shared::terrain::Terrain;

use crate::player::LocalPlayer;
use shared::seat::Seated;
use shared::vehicle::{Vehicle, VehicleState};
use crate::settings::{Control, Settings};

#[derive(Resource, Default, Clone, Copy, PartialEq, Eq, Debug)]
pub enum CameraMode {
    #[default]
    ThirdPerson,
    TopDown,
}

/// Вид из-за спины.
const SHOULDER_HEIGHT: f32 = 1.55;
/// Сдвиг вправо, чтобы персонаж был не по центру, а слева от прицела.
const SHOULDER_OFFSET: f32 = 0.6;
/// Целится: камера на таком расстоянии за плечом, м, и как быстро подходит.
const AIM_DISTANCE: f32 = 1.4;
const AIM_SHARPNESS: f32 = 12.0;
const TP_MIN_DISTANCE: f32 = 1.5;
const TP_MAX_DISTANCE: f32 = 7.0;
/// Камера не ближе этого к стене или потолку, в которые упёрлась, м: от
/// игрока к камере летит шар такого радиуса, поэтому край кадра тоже не
/// заходит за стену и сквозь перекрытие между этажами.
const WALL_GAP: f32 = 0.3;
const MIN_PITCH: f32 = -1.2;
const MAX_PITCH: f32 = 0.6;
const MOUSE_SENSITIVITY: f32 = 0.003;

/// Вид сверху: направление от игрока к камере.
const TOP_DOWN_DIR: Vec3 = Vec3::new(0.0, 1.0, 0.62);
const TD_MIN_DISTANCE: f32 = 6.0;
const TD_MAX_DISTANCE: f32 = 30.0;

const FOLLOW_SHARPNESS: f32 = 14.0;

/// В машине: куда смотрит камера (над центром машины) и как далеко.
const CAR_FOCUS_HEIGHT: f32 = 1.3;
const CAR_MIN_DISTANCE: f32 = 4.0;
const CAR_MAX_DISTANCE: f32 = 16.0;
/// Через сколько секунд без мыши камера сама заходит за машину, с.
const CAR_RECENTER_DELAY: f32 = 1.2;
/// Быстрее этого машина должна ехать, чтобы камера заходила за неё, м/с.
const CAR_RECENTER_SPEED: f32 = 2.0;
/// Как быстро камера заходит за машину.
const CAR_RECENTER_SHARPNESS: f32 = 2.5;

#[derive(Component)]
pub struct GameCamera {
    /// Поворот вокруг вертикали. 0 = смотрим в -Z.
    pub yaw: f32,
    /// Наклон: меньше нуля = смотрим вниз.
    pub pitch: f32,
    pub third_person_distance: f32,
    pub top_down_distance: f32,
    /// В машине, из-за спины.
    pub car_distance: f32,
    /// Сколько секунд мышь не двигалась.
    mouse_idle: f32,
    /// Сглаженная точка, за которой следим.
    focus: Vec3,
    /// Насколько камера подошла к плечу для прицеливания (0..1, плавно).
    aim: f32,
}

impl GameCamera {
    /// Направление взгляда камеры по земле (X, Z).
    pub fn forward_xz(&self) -> Vec2 {
        Vec2::new(-self.yaw.sin(), -self.yaw.cos())
    }

    pub fn right_xz(&self) -> Vec2 {
        let f = self.forward_xz();
        Vec2::new(-f.y, f.x)
    }
}

#[cfg(test)]
impl GameCamera {
    /// Камера для проверок без игры.
    pub fn for_tests() -> Self {
        Self {
            yaw: 0.0,
            pitch: 0.0,
            third_person_distance: 3.2,
            top_down_distance: 11.0,
            car_distance: 7.5,
            mouse_idle: 0.0,
            focus: Vec3::ZERO,
            aim: 0.0,
        }
    }
}

pub struct GameCameraPlugin;

impl Plugin for GameCameraPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<CameraMode>()
            .add_systems(Startup, spawn_camera)
            .add_systems(Update, grab_cursor)
            .add_systems(
                Update,
                (switch_mode, rotate_camera).run_if(crate::ui::playing),
            )
            .add_systems(
                PostUpdate,
                follow_player
                    .after(crate::player::sync_transforms)
                    .after(crate::vehicle::sync_vehicles)
                    .before(TransformSystems::Propagate),
            );
    }
}

fn spawn_camera(mut commands: Commands) {
    commands.spawn((
        Name::new("Camera"),
        Camera3d::default(),
        Projection::Perspective(PerspectiveProjection {
            fov: 60f32.to_radians(),
            ..default()
        }),
        GameCamera {
            yaw: 0.0,
            pitch: -0.25,
            third_person_distance: 3.2,
            top_down_distance: 11.0,
            car_distance: 7.5,
            mouse_idle: 0.0,
            focus: Vec3::Y * SHOULDER_HEIGHT,
            aim: 0.0,
        },
        Transform::from_xyz(0.0, 2.5, 4.0).looking_at(Vec3::Y, Vec3::Y),
    ));
}

fn switch_mode(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    settings: Res<Settings>,
    mut mode: ResMut<CameraMode>,
) {
    if settings
        .bindings
        .just_pressed(Control::SwitchCamera, &keys, &mouse)
    {
        *mode = match *mode {
            CameraMode::ThirdPerson => CameraMode::TopDown,
            CameraMode::TopDown => CameraMode::ThirdPerson,
        };
    }
}

/// Курсор спрятан и захвачен только в игре, без меню и окон, в виде из-за спины.
fn grab_cursor(
    mode: Res<CameraMode>,
    focus: crate::focus::Focus,
    window: Single<&Window>,
    mut cursor: Single<&mut CursorOptions>,
) {
    let lock = *mode == CameraMode::ThirdPerson && focus.playing() && window.focused;
    let grab_mode = if lock {
        CursorGrabMode::Locked
    } else {
        CursorGrabMode::None
    };
    if cursor.grab_mode != grab_mode || cursor.visible == lock {
        cursor.grab_mode = grab_mode;
        cursor.visible = !lock;
    }
}

fn rotate_camera(
    time: Res<Time>,
    mode: Res<CameraMode>,
    seated: Query<(), (With<LocalPlayer>, With<Seated>)>,
    settings: Res<Settings>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    cursor: Single<&CursorOptions>,
    mut camera: Single<&mut GameCamera>,
) {
    let zoom = -scroll.delta.y.signum() * 0.1;
    if motion.delta == Vec2::ZERO {
        camera.mouse_idle += time.delta_secs();
    } else {
        camera.mouse_idle = 0.0;
    }
    let in_car = !seated.is_empty();
    match *mode {
        CameraMode::ThirdPerson => {
            if cursor.grab_mode != CursorGrabMode::None {
                let speed = MOUSE_SENSITIVITY * settings.mouse_sensitivity;
                camera.yaw -= motion.delta.x * speed;
                camera.pitch = (camera.pitch - motion.delta.y * speed).clamp(MIN_PITCH, MAX_PITCH);
            }
            if scroll.delta.y != 0.0 && in_car {
                camera.car_distance = (camera.car_distance * (1.0 + zoom))
                    .clamp(CAR_MIN_DISTANCE, CAR_MAX_DISTANCE);
            } else if scroll.delta.y != 0.0 {
                camera.third_person_distance = (camera.third_person_distance * (1.0 + zoom))
                    .clamp(TP_MIN_DISTANCE, TP_MAX_DISTANCE);
            }
        }
        CameraMode::TopDown => {
            if scroll.delta.y != 0.0 {
                camera.top_down_distance = (camera.top_down_distance * (1.0 + zoom))
                    .clamp(TD_MIN_DISTANCE, TD_MAX_DISTANCE);
            }
        }
    }
}

fn follow_player(
    time: Res<Time>,
    mode: Res<CameraMode>,
    terrain: Option<Res<Terrain>>,
    player: Single<
        (&Transform, Option<&Seated>, Option<&AimPose>),
        (With<LocalPlayer>, Without<GameCamera>),
    >,
    cars: Query<(&Transform, &Vehicle, &VehicleState), Without<GameCamera>>,
    camera: Single<(&mut Transform, &mut GameCamera)>,
    spatial: SpatialQuery,
) {
    let (mut cam_tf, mut cam) = camera.into_inner();
    let blend = 1.0 - (-FOLLOW_SHARPNESS * time.delta_secs()).exp();
    let (player, seated, pose) = *player;
    let aiming = pose.is_some_and(|p| p.raised) as i32 as f32;
    cam.aim += (aiming - cam.aim) * (1.0 - (-AIM_SHARPNESS * time.delta_secs()).exp());
    let car = seated.and_then(|s| cars.get(s.vehicle).ok());

    if let Some((car_tf, vehicle, state)) = car {
        // Длинные машины (автобус, тягач) камера видит издальше.
        let extra = (vehicle.spec().body.z - 5.0).max(0.0) * 0.8;
        // На ходу без мыши камера заходит за машину (по ходу движения).
        let forward = state.forward();
        let speed = state.forward_speed();
        if *mode == CameraMode::ThirdPerson
            && cam.mouse_idle > CAR_RECENTER_DELAY
            && speed.abs() > CAR_RECENTER_SPEED
        {
            let ahead = if speed >= 0.0 { forward } else { -forward };
            let wanted = (-ahead.x).atan2(-ahead.z);
            let diff = (wanted - cam.yaw + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
                - std::f32::consts::PI;
            let k = 1.0 - (-CAR_RECENTER_SHARPNESS * time.delta_secs()).exp();
            cam.yaw += diff * k;
        }
        let target = car_tf.translation + Vec3::Y * CAR_FOCUS_HEIGHT;
        cam.focus = cam.focus.lerp(target, blend);
        match *mode {
            CameraMode::ThirdPerson => {
                let rotation = Quat::from_euler(EulerRot::YXZ, cam.yaw, cam.pitch, 0.0);
                cam_tf.translation = cam.focus + rotation * Vec3::new(0.0, 0.0, cam.car_distance + extra);
                let ground = terrain
                    .as_ref()
                    .map_or(0.0, |t| t.height(cam_tf.translation.x, cam_tf.translation.z));
                cam_tf.translation.y = cam_tf.translation.y.max(ground + 0.5);
                cam_tf.rotation = rotation;
            }
            CameraMode::TopDown => {
                cam_tf.translation =
                    cam.focus + TOP_DOWN_DIR.normalize() * cam.top_down_distance * 1.6;
                cam_tf.look_at(cam.focus, Vec3::Y);
            }
        }
        return;
    }

    match *mode {
        CameraMode::ThirdPerson => {
            let target = player.translation + Vec3::Y * SHOULDER_HEIGHT;
            cam.focus = cam.focus.lerp(target, blend);
            // Поворот камеры не сглаживаем, иначе прицел «плывёт».
            let rotation = Quat::from_euler(EulerRot::YXZ, cam.yaw, cam.pitch, 0.0);
            // Целится: камера ближе, над правым плечом.
            let distance = cam.third_person_distance.min(AIM_DISTANCE.lerp(cam.third_person_distance, 1.0 - cam.aim));
            let offset = Vec3::new(SHOULDER_OFFSET, 0.0, distance);
            cam_tf.translation = cam.focus + rotation * offset;
            // Стена, потолок (дома и т. п.) между игроком и камерой: камера
            // ближе к игроку.
            let to_cam = cam_tf.translation - cam.focus;
            if let Ok(dir) = Dir3::new(to_cam) {
                let filter = SpatialQueryFilter::from_mask(GameLayer::World);
                let config = ShapeCastConfig {
                    max_distance: to_cam.length(),
                    ignore_origin_penetration: true,
                    ..ShapeCastConfig::DEFAULT
                };
                let ball = Collider::sphere(WALL_GAP);
                if let Some(hit) = spatial.cast_shape(&ball, cam.focus, Quat::IDENTITY, dir, &config, &filter) {
                    cam_tf.translation = cam.focus + dir * hit.distance;
                }
            }
            // Не уходим под землю, когда смотрим снизу вверх.
            let ground = terrain
                .as_ref()
                .map_or(0.0, |t| t.height(cam_tf.translation.x, cam_tf.translation.z));
            cam_tf.translation.y = cam_tf.translation.y.max(ground + 0.3);
            cam_tf.rotation = rotation;
        }
        CameraMode::TopDown => {
            let target = player.translation + Vec3::Y;
            cam.focus = cam.focus.lerp(target, blend);
            cam_tf.translation = cam.focus + TOP_DOWN_DIR.normalize() * cam.top_down_distance;
            cam_tf.look_at(cam.focus, Vec3::Y);
        }
    }
}
