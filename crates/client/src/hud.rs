//! Подсказка по управлению и текущее состояние персонажа.

use bevy::prelude::*;
use shared::MotionState;

use crate::player::LocalPlayer;

pub struct HudPlugin;

impl Plugin for HudPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn_hud)
            .add_systems(Update, update_state_text);
    }
}

#[derive(Component)]
struct StateText;

const HELP: &str = "\
WASD — идти, мышь — куда смотреть
Shift — спринт, Alt — шагом
C / Ctrl — присесть (на спринте — подкат)
Z — лечь / ползти
Пробел — прыжок, V — кувырок
ЛКМ / F — удар рукой, G — ногой, T — бросок
1 — помахать, 2 — палец вверх, 3 — показать, 4 — попить
Колесо — приблизить / отдалить";

fn spawn_hud(mut commands: Commands, asset_server: Res<AssetServer>) {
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
