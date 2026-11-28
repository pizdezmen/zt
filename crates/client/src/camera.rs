//! Камера. Два режима, переключаются на F5:
//! - из-за спины (по умолчанию): мышь крутит камеру, персонаж смотрит туда же, прицел в центре;
//! - сверху: камера над игроком, персонаж смотрит на курсор.
//! Колесо мыши = зум в обоих режимах. Пока открыто меню (пауза), камера стоит,
//! а курсор свободен.

use bevy::{
    input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll},
    prelude::*,
    window::{CursorGrabMode, CursorOptions},
};

use shared::terrain::Terrain;

use crate::net::GameState;
use crate::player::LocalPlayer;
use crate::settings::{Control, Settings};
use crate::ui::Screen;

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
const TP_MIN_DISTANCE: f32 = 1.5;
const TP_MAX_DISTANCE: f32 = 7.0;
const MIN_PITCH: f32 = -1.2;
const MAX_PITCH: f32 = 0.6;
const MOUSE_SENSITIVITY: f32 = 0.003;

/// Вид сверху: направление от игрока к камере.
const TOP_DOWN_DIR: Vec3 = Vec3::new(0.0, 1.0, 0.62);
const TD_MIN_DISTANCE: f32 = 6.0;
const TD_MAX_DISTANCE: f32 = 30.0;

const FOLLOW_SHARPNESS: f32 = 14.0;

#[derive(Component)]
pub struct GameCamera {
    /// Поворот вокруг вертикали. 0 = смотрим в -Z.
    pub yaw: f32,
    /// Наклон: меньше нуля = смотрим вниз.
    pub pitch: f32,
    pub third_person_distance: f32,
    pub top_down_distance: f32,
    /// Сглаженная точка, за которой следим.
    focus: Vec3,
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
            focus: Vec3::Y * SHOULDER_HEIGHT,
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

/// Курсор спрятан и захвачен только в игре, без меню, в виде из-за спины.
fn grab_cursor(
    mode: Res<CameraMode>,
    screen: Res<Screen>,
    state: Res<State<GameState>>,
    window: Single<&Window>,
    mut cursor: Single<&mut CursorOptions>,
) {
    let lock = *mode == CameraMode::ThirdPerson
        && *screen == Screen::None
        && *state.get() == GameState::InGame
        && window.focused;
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
    mode: Res<CameraMode>,
    settings: Res<Settings>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    cursor: Single<&CursorOptions>,
    mut camera: Single<&mut GameCamera>,
) {
    let zoom = -scroll.delta.y.signum() * 0.1;
    match *mode {
        CameraMode::ThirdPerson => {
            if cursor.grab_mode != CursorGrabMode::None {
                let speed = MOUSE_SENSITIVITY * settings.mouse_sensitivity;
                camera.yaw -= motion.delta.x * speed;
                camera.pitch = (camera.pitch - motion.delta.y * speed).clamp(MIN_PITCH, MAX_PITCH);
            }
            if scroll.delta.y != 0.0 {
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
    player: Single<&Transform, (With<LocalPlayer>, Without<GameCamera>)>,
    camera: Single<(&mut Transform, &mut GameCamera)>,
) {
    let (mut cam_tf, mut cam) = camera.into_inner();
    let blend = 1.0 - (-FOLLOW_SHARPNESS * time.delta_secs()).exp();

    match *mode {
        CameraMode::ThirdPerson => {
            let target = player.translation + Vec3::Y * SHOULDER_HEIGHT;
            cam.focus = cam.focus.lerp(target, blend);
            // Поворот камеры не сглаживаем, иначе прицел «плывёт».
            let rotation = Quat::from_euler(EulerRot::YXZ, cam.yaw, cam.pitch, 0.0);
            let offset = Vec3::new(SHOULDER_OFFSET, 0.0, cam.third_person_distance);
            cam_tf.translation = cam.focus + rotation * offset;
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
