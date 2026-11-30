//! Здоровье своего игрока на экране: полоса слева внизу (макет А) и надпись
//! «Вы погибли» на несколько секунд после смерти.
//!
//! Здоровье решает сервер и присылает вместе с персонажем
//! ([`PlayerHealth`]). Полоса видна там же, где быстрые слоты: в игре, без
//! меню и открытых окон, если интерфейс включён в настройках.
//!
//! Пока полоса одна в своей панели. Когда появятся выносливость, голод и
//! жажда, она встанет в их общую панель верхней строкой.

use bevy::prelude::*;
use shared::player_health::PlayerHealth;

use crate::focus::Focus;
use crate::player::LocalPlayer;
use crate::settings::Settings;
use crate::ui::UiFont;

const PANEL: Color = Color::srgba(0.055, 0.067, 0.063, 0.72);
const LINE: Color = Color::srgba(1.0, 1.0, 1.0, 0.12);
const TEXT: Color = Color::srgb(0.89, 0.91, 0.88);
const TRACK: Color = Color::srgba(0.0, 0.0, 0.0, 0.45);
const RED: Color = Color::srgb(0.78, 0.22, 0.2);
/// Ширина полосы, пикс.
const BAR_WIDTH: f32 = 180.0;
/// Сколько секунд видна надпись «Вы погибли».
const DEATH_NOTICE_SECS: f32 = 3.0;

pub struct HealthBarPlugin;

impl Plugin for HealthBarPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn)
            .add_systems(Update, (show_health, notice_death));
    }
}

/// Панель с полосой здоровья.
#[derive(Component)]
struct HealthPanel;

/// Заполненная часть полосы: ширина = доля здоровья.
#[derive(Component)]
pub struct HealthFill;

/// Число здоровья рядом с полосой.
#[derive(Component)]
struct HealthNumber;

/// Надпись «Вы погибли» и сколько ей ещё висеть.
#[derive(Component)]
struct DeathNotice(f32);

fn spawn(mut commands: Commands, font: Res<UiFont>) {
    commands
        .spawn((
            HealthPanel,
            Node {
                position_type: PositionType::Absolute,
                left: px(16),
                bottom: px(14),
                padding: UiRect::axes(px(14), px(10)),
                column_gap: px(12),
                align_items: AlignItems::Center,
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(px(6)),
                ..default()
            },
            BackgroundColor(PANEL),
            BorderColor::all(LINE),
            Visibility::Hidden,
        ))
        .with_children(|panel| {
            // Значок: красный крест.
            panel
                .spawn(Node {
                    width: px(16),
                    height: px(16),
                    ..default()
                })
                .with_children(|icon| {
                    let bar = |left: f32, top: f32, w: f32, h: f32| {
                        (
                            Node {
                                position_type: PositionType::Absolute,
                                left: px(left),
                                top: px(top),
                                width: px(w),
                                height: px(h),
                                border_radius: BorderRadius::all(px(1)),
                                ..default()
                            },
                            BackgroundColor(RED),
                        )
                    };
                    icon.spawn(bar(5.0, 0.0, 6.0, 16.0));
                    icon.spawn(bar(0.0, 5.0, 16.0, 6.0));
                });
            panel
                .spawn((
                    Node {
                        width: px(BAR_WIDTH),
                        height: px(12),
                        border_radius: BorderRadius::all(px(2)),
                        overflow: Overflow::clip(),
                        ..default()
                    },
                    BackgroundColor(TRACK),
                ))
                .with_children(|track| {
                    track.spawn((
                        HealthFill,
                        Node {
                            width: percent(100),
                            height: percent(100),
                            ..default()
                        },
                        BackgroundColor(RED),
                    ));
                });
            panel.spawn((
                HealthNumber,
                Text::new(""),
                font.bold(16.0),
                TextColor(TEXT),
                Node {
                    min_width: px(30),
                    ..default()
                },
            ));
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
    focus: Focus,
    settings: Res<Settings>,
    me: Option<Single<&PlayerHealth, With<LocalPlayer>>>,
    mut panel: Single<&mut Visibility, With<HealthPanel>>,
    mut fill: Single<&mut Node, With<HealthFill>>,
    mut number: Single<&mut Text, With<HealthNumber>>,
) {
    let health = me.map(|h| **h);
    let show = health.is_some() && focus.playing() && settings.show_hud;
    let visibility = if show { Visibility::Inherited } else { Visibility::Hidden };
    if **panel != visibility {
        **panel = visibility;
    }
    let Some(health) = health else { return };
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
