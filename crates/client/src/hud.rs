//! Прицел в центре экрана (только в виде из-за спины).

use bevy::prelude::*;

use crate::camera::CameraMode;

pub struct HudPlugin;

impl Plugin for HudPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn_crosshair)
            .add_systems(Update, toggle_crosshair);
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
