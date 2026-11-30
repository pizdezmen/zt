//! Персонажи игроков на экране: свой и чужие.
//!
//! Персонажей создаёт сервер. Когда персонаж появляется у клиента, ему
//! добавляется модель. Свой персонаж помечается [`LocalPlayer`]: за ним следит
//! камера, и в него идёт ввод с клавиатуры.

use std::f32::consts::PI;

use bevy::prelude::*;
use lightyear::prelude::input::native::InputMarker;
use lightyear::prelude::*;
use shared::seat::Seated;
use shared::{Facing, Player, PlayerInput, PreviousSim, SimPosition};

use crate::correction::VisualError;

use crate::foot_ik::{FootIkRig, Skeleton};

pub const PLAYER_MODEL: &str = "characters/player.glb";

/// Персонаж, которым управляет этот клиент.
#[derive(Component)]
pub struct LocalPlayer;

pub struct PlayerPlugin;

impl Plugin for PlayerPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, check_model)
            .add_observer(add_model)
            .add_observer(mark_local_player)
            .add_systems(
                PostUpdate,
                sync_transforms
                    .after(crate::correction::CorrectionSystems)
                    .before(TransformSystems::Propagate),
            );
    }
}

fn check_model() {
    let base = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::current_exe().ok()?.parent().map(Into::into))
        .unwrap_or_default();
    let model_path = base.join(crate::assets_dir()).join(PLAYER_MODEL);
    if !model_path.exists() {
        error!(
            "Нет файла {}. Положи player.glb в assets/characters/ (см. README).",
            model_path.display()
        );
    }
}

/// Любой персонаж (свой или чужой) получает модель.
fn add_model(trigger: On<Add<Player>>, mut commands: Commands, asset_server: Res<AssetServer>) {
    commands
        .entity(trigger.entity)
        .insert((
            Transform::default(),
            Visibility::default(),
            FootIkRig {
                model: "PlayerModel",
                skeleton: Skeleton::Mixamo,
            },
        ))
        .with_children(|parent| {
            // Модель Mixamo смотрит в +Z, а «вперёд» в Bevy это -Z: разворачиваем.
            parent.spawn((
                Name::new("PlayerModel"),
                WorldAssetRoot(
                    asset_server.load(GltfAssetLabel::Scene(0).from_asset(PLAYER_MODEL)),
                ),
                Transform::from_rotation(Quat::from_rotation_y(PI)),
            ));
        });
}

/// Сервер отдал нам управление персонажем: это мы.
fn mark_local_player(
    trigger: On<Add<(Player, Controlled)>>,
    mut commands: Commands,
    new_local: Query<(), (With<Player>, With<Controlled>, Without<LocalPlayer>)>,
) {
    if new_local.contains(trigger.entity) {
        info!("Свой персонаж: {:?}", trigger.entity);
        commands
            .entity(trigger.entity)
            .insert((LocalPlayer, InputMarker::<PlayerInput>::default()));
    }
}

/// Симуляция идёт тиками (30 в секунду), а кадров больше. Своего персонажа
/// рисуем между прошлым и текущим тиком, чтобы движение было плавным.
/// Чужих lightyear уже плавно ведёт между пакетами с сервера.
/// Высоту (земля, прыжок, падение) считает физика, она уже в позиции.
pub fn sync_transforms(
    fixed_time: Res<Time<Fixed>>,
    mut players: Query<
        (
            &mut Transform,
            &SimPosition,
            &PreviousSim,
            &Facing,
            Has<Interpolated>,
            Option<&VisualError>,
        ),
        // Сидящих в машине ставит на место `vehicle`.
        (With<Player>, Without<Seated>),
    >,
) {
    let alpha = fixed_time.overstep_fraction();
    for (mut transform, position, previous, facing, interpolated, error) in &mut players {
        if interpolated {
            transform.translation = position.0;
            transform.rotation = facing_rotation(facing.0);
        } else {
            transform.translation = previous.position.lerp(position.0, alpha);
            transform.rotation =
                facing_rotation(previous.facing).slerp(facing_rotation(facing.0), alpha);
            // После отката: плавно, а не скачком (см. `correction`).
            if let Some(error) = error {
                transform.translation += error.position;
            }
        }
    }
}

/// (X, Z) -> Vec3 на земле.
pub fn to_xz(v: Vec2) -> Vec3 {
    Vec3::new(v.x, 0.0, v.y)
}

/// Поворот, при котором персонаж (взгляд в -Z) смотрит в `facing`.
pub fn facing_rotation(facing: Vec2) -> Quat {
    Transform::IDENTITY
        .looking_to(to_xz(facing), Vec3::Y)
        .rotation
}
