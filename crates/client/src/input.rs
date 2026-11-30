//! Клавиатура и мышь -> ввод игрока по тикам.
//!
//! Каждый кадр (`Update`) собираем, что зажато и куда смотрит камера, а разовые
//! нажатия добавляем к счётчикам ([`shared::Presses`]). Каждый тик
//! (`FixedPreUpdate`) кладём этот снимок в `ActionState<PlayerInput>` своего
//! персонажа. Дальше lightyear сам запоминает его под номером тика и шлёт на сервер.
//! Клавиши берутся из настроек ([`Settings::bindings`]). Пока открыто меню,
//! персонаж стоит: зажатые клавиши не считаются. В машине те же клавиши
//! ходьбы это руль и газ, а прыжок это ручной тормоз.
//! С оружием в руках «удар рукой» не бьёт: эта кнопка стреляет (см. `weapon`).
//! С едой, водой, бинтом или аптечкой в руках эта кнопка их использует (см. `vitals`).
//! С битой, ножом или топором бьёт ими (см. `shared::melee`).

use bevy::prelude::*;
use lightyear::prelude::input::client::InputSystems;
use lightyear::prelude::input::native::{ActionState, InputMarker};
use shared::seat::Seated;
use shared::{Action, PlayerInput};

use crate::{
    camera::{CameraMode, GameCamera},
    player::LocalPlayer,
    settings::{Control, Settings},
    focus::Focus,
};

pub struct InputPlugin;

impl Plugin for InputPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<LocalInput>()
            .init_resource::<crate::vitals::ConsumePressed>()
            .add_systems(Update, read_input.before(crate::vitals::send_consume))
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
    settings: Res<Settings>,
    focus: Focus,
    window: Single<&Window>,
    mode: Res<CameraMode>,
    camera: Single<(&Camera, &GlobalTransform, &GameCamera)>,
    player: Single<
        (
            &GlobalTransform,
            Has<Seated>,
            Option<&shared::player_health::PlayerHealth>,
            Option<&shared::injuries::Injuries>,
        ),
        With<LocalPlayer>,
    >,
    (mine, catalog, needs, container_target): (
        Res<shared::inventory_net::MyInventory>,
        Res<shared::inventory::ItemCatalog>,
        Res<shared::needs::MyNeeds>,
        Res<crate::loot::ContainerTarget>,
    ),
    mut local: ResMut<LocalInput>,
    mut consume: ResMut<crate::vitals::ConsumePressed>,
) {
    let input = &mut local.0;
    let (camera, camera_tf, game_camera) = *camera;
    let (player, seated, health, injuries) = *player;

    // Меню открыто или только что закрыто кликом (этот клик не удар).
    if !focus.takes_input() {
        // Стоим на месте. Счётчики нажатий не трогаем.
        input.move_dir = Vec2::ZERO;
        input.sprint = false;
        input.walk = false;
        input.drive = Vec2::ZERO;
        input.handbrake = false;
        input.aiming = false;
        return;
    }
    let b = &settings.bindings;
    let pressed = |c| b.pressed(c, &keys, &mouse);
    // С открытым инвентарём можно ходить, но мышь и разовые действия
    // (удар, прыжок, сесть в машину) заняты экраном.
    let hands_free = focus.hands_free();
    let just = |c| hands_free && b.just_pressed(c, &keys, &mouse);

    // dir.x: вправо, dir.y: вперёд (от камеры).
    let mut dir = Vec2::ZERO;
    if pressed(Control::Forward) {
        dir.y += 1.0;
    }
    if pressed(Control::Back) {
        dir.y -= 1.0;
    }
    if pressed(Control::Left) {
        dir.x -= 1.0;
    }
    if pressed(Control::Right) {
        dir.x += 1.0;
    }
    let dir = dir.normalize_or_zero();

    // Рядом хранилище в доме: E открывает его (см. `loot`), а не машину.
    if just(Control::UseVehicle) && container_target.0.is_none() {
        input.presses.press_use_vehicle();
    }
    // В машине: те же клавиши это руль и газ, прыжок это ручник.
    // Ходьбы и действий нет.
    if seated {
        input.move_dir = Vec2::ZERO;
        input.sprint = false;
        input.walk = false;
        input.drive = Vec2::new(
            pressed(Control::Right) as i32 as f32 - pressed(Control::Left) as i32 as f32,
            pressed(Control::Forward) as i32 as f32 - pressed(Control::Back) as i32 as f32,
        );
        input.handbrake = pressed(Control::Jump);
        input.aim = Some(game_camera.forward_xz());
        input.aiming = false;
        return;
    }
    input.drive = Vec2::ZERO;
    input.handbrake = false;
    input.move_dir = match *mode {
        CameraMode::ThirdPerson => {
            game_camera.forward_xz() * dir.y + game_camera.right_xz() * dir.x
        }
        // Камера сверху не вращается: W = вверх по экрану = -Z в мире.
        CameraMode::TopDown => Vec2::new(dir.x, -dir.y),
    };
    input.sprint = pressed(Control::Sprint);
    input.walk = pressed(Control::Walk);
    // Прицеливание: зажата кнопка и в руках оружие. По высоте смотрим туда же,
    // куда камера (сверху ровно).
    input.aiming = hands_free
        && pressed(Control::Aim)
        && crate::weapon::gun_in_hands(&mine, &catalog).is_some();
    input.pitch = match *mode {
        CameraMode::ThirdPerson => camera_tf.forward().y.clamp(-1.0, 1.0).asin(),
        CameraMode::TopDown => 0.0,
    };

    if just(Control::Crouch) {
        input.presses.press_crouch();
    }
    if just(Control::Prone) {
        input.presses.press_prone();
    }

    // Еда, вода, бинт или аптечка в руках: «удар» = использовать одну
    // штуку. Еда и вода с жестом «пить», если персонаж ничего другого не делает.
    let food_in_hands = crate::vitals::food_in_hands(&mine, &catalog);
    if just(Control::Punch)
        && let Some(def) = food_in_hands
        && crate::vitals::wants(&needs, health, injuries, def)
    {
        if def.food > 0.0 || def.water > 0.0 {
            input.presses.press_action(Action::Drink);
        }
        consume.0 = true;
    }

    // Холодное оружие в руках: эта кнопка бьёт им.
    let melee = crate::weapon::melee_in_hands(&mine, &catalog);
    if just(Control::Punch)
        && let Some(def) = melee
    {
        input.presses.press_action(def.style.action());
    }

    let action = [
        (Control::Jump, Action::Jump),
        (Control::Roll, Action::Roll),
        (Control::Punch, Action::Punch),
        (Control::Kick, Action::Kick),
        (Control::Throw, Action::Throw),
        (Control::Wave, Action::Wave),
        (Control::ThumbsUp, Action::ThumbsUp),
        (Control::Point, Action::Point),
        (Control::Drink, Action::Drink),
    ]
    .into_iter()
    // С оружием в руках эта кнопка стреляет, с едой ест (выше).
    .filter(|(control, _)| {
        *control != Control::Punch
            || (crate::weapon::gun_in_hands(&mine, &catalog).is_none()
                && food_in_hands.is_none()
                && melee.is_none())
    })
    .find(|(control, _)| just(*control))
    .map(|(_, action)| action);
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
