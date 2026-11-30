//! Патроны на экране: сколько в оружии и сколько с собой.

use super::*;

#[derive(Component)]
pub(super) struct AmmoText;

pub(super) fn spawn_ammo_text(mut commands: Commands, font: Res<UiFont>) {
    commands.spawn((
        AmmoText,
        Text::new(""),
        font.text(26.0),
        TextColor(Color::srgba(1.0, 1.0, 1.0, 0.92)),
        TextShadow::default(),
        Node {
            position_type: PositionType::Absolute,
            right: px(28),
            bottom: px(24),
            ..default()
        },
        Visibility::Hidden,
    ));
}

/// «12 / 30»: в оружии / с собой. Во время перезарядки «Перезарядка».
pub(super) fn update_ammo_text(
    time: Res<Time<Real>>,
    settings: Res<Settings>,
    focus: Focus,
    mine: Res<MyInventory>,
    catalog: Res<ItemCatalog>,
    gun: Res<MyGun>,
    text: Single<(&mut Text, &mut Visibility), With<AmmoText>>,
) {
    let (mut text, mut visibility) = text.into_inner();
    let in_game = focus.playing() && settings.show_hud;
    let shown = gun_in_hands(&mine, &catalog).filter(|_| in_game);
    let wanted = if shown.is_some() {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
    if *visibility != wanted {
        *visibility = wanted;
    }
    let Some((stack, def)) = shown else { return };
    let carried = catalog
        .by_key(&def.ammo)
        .zip(mine.0.as_ref())
        .map_or(0, |(ammo, inv)| inv.count_item(ammo.id));
    let reloading = gun
        .reload_until
        .is_some_and(|t| t > time.elapsed_secs_f64());
    let line = if reloading {
        format!("Перезарядка… / {carried}")
    } else {
        format!("{} / {carried}", gun.loaded(stack))
    };
    if text.0 != line {
        text.0 = line;
    }
}

