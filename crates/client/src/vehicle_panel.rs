//! Показатели машины на экране: справа внизу, над счётчиком патронов
//! (на макете А это место свободно). Видны, пока сидишь в машине или стоишь
//! рядом с ней (чтобы видеть, сколько в баке, до того как сесть и долить).
//!
//! Строки: название, бензин «32 / 40 л», состояние «85 %», у сидящего ещё
//! скорость. Пустой бак и сломанная машина подсвечены красным.

use bevy::prelude::*;
use shared::SimPosition;
use shared::seat::Seated;
use shared::vehicle::{ENTER_DISTANCE, Vehicle, VehicleState, VehicleWear, distance_to_body};

use crate::focus::Focus;
use crate::player::LocalPlayer;
use crate::settings::Settings;
use crate::ui::UiFont;

const PANEL: Color = Color::srgba(0.055, 0.067, 0.063, 0.72);
const LINE: Color = Color::srgba(1.0, 1.0, 1.0, 0.12);
const TEXT: Color = Color::srgb(0.89, 0.91, 0.88);
const DIM: Color = Color::srgb(0.62, 0.65, 0.62);
const RED: Color = Color::srgb(0.9, 0.3, 0.26);

pub struct VehiclePanelPlugin;

impl Plugin for VehiclePanelPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn).add_systems(Update, show);
    }
}

#[derive(Component)]
struct Panel;

/// Строка панели: 0 название, 1 бензин, 2 состояние, 3 скорость.
#[derive(Component)]
struct Row(u8);

fn spawn(mut commands: Commands, font: Res<UiFont>) {
    commands
        .spawn((
            Panel,
            Node {
                position_type: PositionType::Absolute,
                right: px(28),
                bottom: px(72),
                padding: UiRect::axes(px(14), px(10)),
                flex_direction: FlexDirection::Column,
                row_gap: px(2),
                min_width: px(170),
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(px(6)),
                ..default()
            },
            BackgroundColor(PANEL),
            BorderColor::all(LINE),
            Visibility::Hidden,
        ))
        .with_children(|panel| {
            panel.spawn((Row(0), Text::new(""), font.bold(16.0), TextColor(TEXT)));
            for row in 1..=3 {
                panel.spawn((Row(row), Text::new(""), font.text(15.0), TextColor(TEXT)));
            }
        });
}

fn show(
    focus: Focus,
    settings: Res<Settings>,
    me: Option<Single<(&SimPosition, Option<&Seated>), With<LocalPlayer>>>,
    vehicles: Query<(Entity, &Vehicle, &VehicleState, Option<&VehicleWear>)>,
    mut panel: Single<&mut Visibility, With<Panel>>,
    mut rows: Query<(&Row, &mut Text, &mut TextColor, &mut Node)>,
) {
    // Какая машина: в которой сидим, иначе ближайшая рядом.
    let target = me.and_then(|me| {
        let (feet, seated) = *me;
        if let Some(seated) = seated {
            return vehicles.get(seated.vehicle).ok().map(|v| (v, true));
        }
        let chest = feet.0 + Vec3::Y;
        vehicles
            .iter()
            .map(|v| (v, distance_to_body(v.1.spec(), v.2, chest)))
            .filter(|(_, d)| *d <= ENTER_DISTANCE)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(v, _)| (v, false))
    });
    let show = target.is_some() && focus.playing() && settings.show_hud;
    let visibility = if show { Visibility::Inherited } else { Visibility::Hidden };
    if **panel != visibility {
        **panel = visibility;
    }
    let Some(((_, vehicle, state, wear), seated)) = target.filter(|_| show) else {
        return;
    };
    let spec = vehicle.spec();
    let wear = wear.copied().unwrap_or(VehicleWear::full(spec));
    let fuel = if wear.empty() {
        ("Бак пуст".to_string(), RED)
    } else {
        (format!("Бензин {:.0} / {:.0} л", wear.fuel.ceil(), spec.fuel_tank), TEXT)
    };
    let condition = if wear.broken() {
        ("Сломана".to_string(), RED)
    } else {
        let share = wear.condition_share(spec);
        let color = if share < 0.25 { RED } else { TEXT };
        (format!("Состояние {:.0} %", (share * 100.0).ceil()), color)
    };
    let speed = (format!("{:.0} км/ч", state.forward_speed().abs() * 3.6), DIM);
    for (row, mut text, mut color, mut node) in &mut rows {
        let (line, tint) = match row.0 {
            0 => (spec.name.to_string(), TEXT),
            1 => fuel.clone(),
            2 => condition.clone(),
            _ => speed.clone(),
        };
        if text.0 != line {
            text.0 = line;
        }
        if color.0 != tint {
            color.0 = tint;
        }
        let display = if row.0 == 3 && !seated { Display::None } else { Display::Flex };
        if node.display != display {
            node.display = display;
        }
    }
}
