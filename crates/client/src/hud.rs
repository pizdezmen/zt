//! Подсказка по управлению и текущее состояние персонажа.

use bevy::prelude::*;
use shared::MotionState;

use crate::{camera::CameraMode, player::LocalPlayer};

pub struct HudPlugin;

impl Plugin for HudPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn_hud)
            .add_systems(Update, (update_state_text, toggle_crosshair));
    }
}

#[derive(Component)]
struct StateText;

#[derive(Component)]
struct Crosshair;

const HELP: &str = "\
WASD — идти, мышь — поворот камеры
F5 — вид из-за спины / сверху, Esc — отпустить мышь
Shift — спринт, Alt — шагом
C / Ctrl — присесть (на спринте — подкат)
Z — лечь / ползти
Пробел — прыжок, V — кувырок
ЛКМ / F — удар рукой, G — ногой, T — бросок
1 — помахать, 2 — палец вверх, 3 — показать, 4 — попить
Колесо — приблизить / отдалить";

fn spawn_hud(mut commands: Commands, asset_server: Res<AssetServer>) {
    spawn_crosshair(&mut commands);
    let font = TextFont {
        font: asset_server.load("fonts/DejaVuSans.ttf").into(),
        font_size: FontSize::Px(15.0),
        ..default()
    };
    commands.spawn((
        Text::new(HELP),
        font.clone(),
        TextColor(Color::WHITE),
        Node {
            position_type: PositionType::Absolute,
            top: px(12),
            left: px(12),
            padding: UiRect::all(px(8)),
            ..default()
        },
        BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.45)),
    ));
    commands.spawn((
        StateText,
        Text::new(""),
        font,
        TextColor(Color::srgb(1.0, 0.95, 0.6)),
        Node {
            position_type: PositionType::Absolute,
            bottom: px(12),
            left: px(12),
            padding: UiRect::all(px(6)),
            ..default()
        },
        BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.45)),
    ));
}

/// Прицел в центре экрана: точка и четыре чёрточки.
fn spawn_crosshair(commands: &mut Commands) {
    let color = BackgroundColor(Color::srgba(1.0, 1.0, 1.0, 0.85));
    let bar = |left: f32, top: f32, w: f32, h: f32| {
        (
            Node {
                position_type: PositionType::Absolute,
                left: px(left),
                top: px(top),
                width: px(w),
                height: px(h),
                ..default()
            },
            color,
        )
    };
    commands
        .spawn((
            Crosshair,
            Node {
                position_type: PositionType::Absolute,
                left: percent(50),
                top: percent(50),
                width: px(0),
                height: px(0),
                ..default()
            },
        ))
        .with_children(|c| {
            c.spawn(bar(-1.5, -1.5, 3.0, 3.0));
            c.spawn(bar(-16.0, -1.0, 8.0, 2.0));
            c.spawn(bar(8.0, -1.0, 8.0, 2.0));
            c.spawn(bar(-1.0, -16.0, 2.0, 8.0));
            c.spawn(bar(-1.0, 8.0, 2.0, 8.0));
        });
}

fn toggle_crosshair(
    mode: Res<CameraMode>,
    mut crosshair: Single<&mut Visibility, With<Crosshair>>,
) {
    if mode.is_changed() {
        **crosshair = if *mode == CameraMode::ThirdPerson {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
    }
}

fn update_state_text(
    player: Single<&MotionState, With<LocalPlayer>>,
    mut text: Single<&mut Text, With<StateText>>,
) {
    let state = *player;
    let what = match (state.action, state.moving) {
        (Some(action), _) => format!("{:?}", action.action),
        (None, Some((gait, dir))) => format!("{gait:?} {dir:?}"),
        (None, None) => "Idle".to_string(),
    };
    text.0 = format!("{:?} · {} · {:.1} м/с", state.stance, what, state.speed);
}
