//! Здоровье своего игрока на экране: полоса слева внизу (макет А) и надпись
//! «Вы погибли» на несколько секунд после смерти.
//!
//! Здоровье решает сервер и присылает вместе с персонажем
//! ([`PlayerHealth`]). Полоса видна там же, где быстрые слоты: в игре, без
//! меню и открытых окон, если интерфейс включён в настройках.
//!
//! Полоса стоит верхней строкой в общей панели с выносливостью, едой и
//! водой (см. `vitals`).

use bevy::prelude::*;
use shared::player_health::PlayerHealth;

use crate::player::LocalPlayer;
use crate::ui::UiFont;
use crate::vitals::{HEALTH_COLOR, HealthRow, VitalIcons, bar_row};

/// Сколько секунд видна надпись «Вы погибли».
const DEATH_NOTICE_SECS: f32 = 3.0;

pub struct HealthBarPlugin;

impl Plugin for HealthBarPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn.after(crate::vitals::spawn_panel))
            .add_systems(Update, (show_health, notice_death));
    }
}

/// Заполненная часть полосы: ширина = доля здоровья.
#[derive(Component)]
pub struct HealthFill;

/// Число здоровья рядом с полосой.
#[derive(Component)]
struct HealthNumber;

/// Надпись «Вы погибли» и сколько ей ещё висеть.
#[derive(Component)]
struct DeathNotice(f32);

fn spawn(
    mut commands: Commands,
    font: Res<UiFont>,
    icons: Res<VitalIcons>,
    row: Single<Entity, With<HealthRow>>,
) {
    // Верхняя строка общей панели (выносливость, еда, вода): сердце,
    // полоса, число. Панель сама прячется в меню и окнах.
    commands.entity(*row).with_children(|row| {
        bar_row(row, &font, icons.heart.clone(), HEALTH_COLOR, HealthFill, HealthNumber);
    });

    commands.spawn((
        DeathNotice(0.0),
        Text::new("Вы погибли"),
        font.bold(42.0),
        TextColor(Color::srgb(0.85, 0.2, 0.18)),
        TextShadow::default(),
        Node {
            position_type: PositionType::Absolute,
            top: percent(38),
            left: px(0),
            right: px(0),
            justify_content: JustifyContent::Center,
            ..default()
        },
        TextLayout::justify(Justify::Center),
        Visibility::Hidden,
    ));
}

fn show_health(
    me: Option<Single<&PlayerHealth, With<LocalPlayer>>>,
    mut fill: Single<&mut Node, With<HealthFill>>,
    mut number: Single<&mut Text, With<HealthNumber>>,
) {
    let Some(health) = me.map(|h| **h) else { return };
    let width = percent(health.fraction() * 100.0);
    if fill.width != width {
        fill.width = width;
    }
    let shown = format!("{:.0}", health.current.ceil());
    if number.0 != shown {
        number.0 = shown;
    }
}

/// Счётчик смертей вырос: игрок погиб и уже появился заново. Показываем
/// надпись на [`DEATH_NOTICE_SECS`].
fn notice_death(
    time: Res<Time>,
    me: Option<Single<&PlayerHealth, With<LocalPlayer>>>,
    mut seen: Local<Option<u32>>,
    notice: Single<(&mut DeathNotice, &mut Visibility)>,
) {
    let (mut notice, mut visibility) = notice.into_inner();
    match me.map(|h| h.deaths) {
        Some(deaths) => {
            if seen.is_some_and(|s| s != deaths) {
                notice.0 = DEATH_NOTICE_SECS;
            }
            *seen = Some(deaths);
        }
        // Вышли в меню: новый мир начнём с чистого листа.
        None => *seen = None,
    }
    notice.0 = (notice.0 - time.delta_secs()).max(0.0);
    let wanted = if notice.0 > 0.0 { Visibility::Inherited } else { Visibility::Hidden };
    if *visibility != wanted {
        *visibility = wanted;
    }
}
