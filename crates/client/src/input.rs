//! Клавиатура и мышь -> ввод игрока по тикам.
//!
//! Каждый кадр (`Update`) собираем, что зажато и куда смотрит камера, а разовые
//! нажатия добавляем к счётчикам ([`shared::Presses`]). Каждый тик
//! (`FixedPreUpdate`) кладём этот снимок в `ActionState<PlayerInput>` своего
//! персонажа. Дальше lightyear сам запоминает его под номером тика и шлёт на сервер.

use bevy::prelude::*;
use lightyear::prelude::input::client::InputSystems;
use lightyear::prelude::input::native::{ActionState, InputMarker};
use shared::{Action, PlayerInput};

use crate::{
    camera::{CameraMode, GameCamera},
    player::LocalPlayer,
};

pub struct InputPlugin;

impl Plugin for InputPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<LocalInput>()
            .add_systems(Update, read_input)
            .add_systems(
                FixedPreUpdate,
                write_tick_input.in_set(InputSystems::WriteClientInputs),
            );
    }
}

/// Последний снимок ввода с клавиатуры и мыши.
#[derive(Resource, Default)]
struct LocalInput(PlayerInput);

fn write_tick_input(
    local: Res<LocalInput>,
    mut player: Query<&mut ActionState<PlayerInput>, With<InputMarker<PlayerInput>>>,
) {
    if let Ok(mut state) = player.single_mut() {
        state.0 = local.0.clone();
    }
}

fn read_input(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    window: Single<&Window>,
    mode: Res<CameraMode>,
    camera: Single<(&Camera, &GlobalTransform, &GameCamera)>,
    player: Single<&GlobalTransform, With<LocalPlayer>>,
    mut local: ResMut<LocalInput>,
) {
    let input = &mut local.0;
    let (camera, camera_tf, game_camera) = *camera;

    // dir.x: вправо, dir.y: вперёд (от камеры).
    let mut dir = Vec2::ZERO;
    if keys.pressed(KeyCode::KeyW) {
        dir.y += 1.0;
    }
    if keys.pressed(KeyCode::KeyS) {
        dir.y -= 1.0;
    }
    if keys.pressed(KeyCode::KeyA) {
        dir.x -= 1.0;
    }
    if keys.pressed(KeyCode::KeyD) {
        dir.x += 1.0;
    }
    let dir = dir.normalize_or_zero();
    input.move_dir = match *mode {
        CameraMode::ThirdPerson => {
            game_camera.forward_xz() * dir.y + game_camera.right_xz() * dir.x
        }
        // Камера сверху не вращается: W = вверх по экрану = -Z в мире.
        CameraMode::TopDown => Vec2::new(dir.x, -dir.y),
    };
    input.sprint = keys.pressed(KeyCode::ShiftLeft);
    input.walk = keys.pressed(KeyCode::AltLeft);

    if keys.just_pressed(KeyCode::KeyC) || keys.just_pressed(KeyCode::ControlLeft) {
        input.presses.press_crouch();
    }
    if keys.just_pressed(KeyCode::KeyZ) {
        input.presses.press_prone();
    }

    let action = [
        (KeyCode::Space, Action::Jump),
        (KeyCode::KeyV, Action::Roll),
        (KeyCode::KeyF, Action::Punch),
        (KeyCode::KeyG, Action::Kick),
        (KeyCode::KeyT, Action::Throw),
        (KeyCode::Digit1, Action::Wave),
        (KeyCode::Digit2, Action::ThumbsUp),
        (KeyCode::Digit3, Action::Point),
        (KeyCode::Digit4, Action::Drink),
    ]
    .into_iter()
    .find(|(key, _)| keys.just_pressed(*key))
    .map(|(_, action)| action)
    .or_else(|| {
        mouse
            .just_pressed(MouseButton::Left)
            .then_some(Action::Punch)
    });
    if let Some(action) = action {
        input.presses.press_action(action);
    }

    if *mode == CameraMode::ThirdPerson {
        // Из-за спины персонаж смотрит туда же, куда камера.
        input.aim = Some(game_camera.forward_xz());
        return;
    }

    // Сверху: смотрим на точку земли под курсором.
    input.aim = window
        .cursor_position()
        .and_then(|cursor| camera.viewport_to_world(camera_tf, cursor).ok())
        .and_then(|ray| ray.plane_intersection_point(Vec3::ZERO, InfinitePlane3d::new(Vec3::Y)))
        .map(|point| (point - player.translation()).xz());
}
