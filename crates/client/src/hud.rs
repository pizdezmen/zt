//! Прицел в центре экрана (только в виде из-за спины) и счётчик FPS.
//! Что показывать, решают настройки (вкладки «Игра» и «Графика»).

use bevy::diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin};
use bevy::prelude::*;

use crate::camera::CameraMode;
use crate::net::GameState;
use crate::settings::Settings;
use crate::ui::{Screen, UiFont};

pub struct HudPlugin;

impl Plugin for HudPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, (spawn_crosshair, spawn_fps))
            .add_systems(Update, (toggle_crosshair, update_fps));
    }
}

#[derive(Component)]
struct Crosshair;

/// Точка и четыре чёрточки.
fn spawn_crosshair(mut commands: Commands) {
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
    screen: Res<Screen>,
    state: Res<State<GameState>>,
    settings: Res<Settings>,
    mut crosshair: Single<&mut Visibility, With<Crosshair>>,
) {
    let show = *mode == CameraMode::ThirdPerson
        && *screen == Screen::None
        && *state.get() == GameState::InGame
        && settings.show_hud
        && settings.show_crosshair;
    let visibility = if show {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
    if **crosshair != visibility {
        **crosshair = visibility;
    }
}

#[derive(Component)]
struct FpsText;

fn spawn_fps(mut commands: Commands, font: Res<UiFont>) {
    commands.spawn((
        FpsText,
        Text::new(""),
        font.text(16.0),
        TextColor(Color::srgba(1.0, 1.0, 1.0, 0.9)),
        Node {
            position_type: PositionType::Absolute,
            left: px(8),
            top: px(6),
            ..default()
        },
        // Поверх меню.
        GlobalZIndex(100),
        Visibility::Hidden,
    ));
}

fn update_fps(
    settings: Res<Settings>,
    diagnostics: Res<DiagnosticsStore>,
    fps: Single<(&mut Text, &mut Visibility), With<FpsText>>,
    mut timer: Local<f32>,
    time: Res<Time>,
) {
    let (mut text, mut visibility) = fps.into_inner();
    let wanted = if settings.show_fps {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
    if *visibility != wanted {
        *visibility = wanted;
    }
    if !settings.show_fps {
        return;
    }
    // Обновляем 4 раза в секунду, иначе цифры не прочитать.
    *timer -= time.delta_secs();
    if *timer > 0.0 {
        return;
    }
    *timer = 0.25;
    if let Some(value) = diagnostics
        .get(&FrameTimeDiagnosticsPlugin::FPS)
        .and_then(|d| d.smoothed())
    {
        text.0 = format!("FPS {value:.0}");
    }
}
