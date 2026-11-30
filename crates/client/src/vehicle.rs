//! Машины на экране: кузов, колёса и люди внутри.
//!
//! Модель легковой машины лежит в `vehicles/car.glb` (собирается локально из набора
//! Synty скриптом tools/convert_synty_car.py, в репозиторий её не кладём).
//! Если файла нет, машина рисуется коробкой кузова и четырьмя цилиндрами.
//! Колёса в обоих случаях отдельные: стоят там, где их держит подвеска,
//! передние поворачиваются рулём, все крутятся по ходу машины.
//!
//! Машину, которой рулит этот игрок, клиент предсказывает: она едет сразу по
//! его кнопкам. Для этого, когда он садится за руль, машина переводится с
//! интерполяции на предсказание, а когда выходит, обратно (см. [`TimelineSwitch`]).

use std::f32::consts::FRAC_PI_2;

use bevy::prelude::*;
use bevy::world_serialization::WorldInstanceReady;
use lightyear::prelude::*;
use shared::Player;
use shared::seat::Seated;
use shared::vehicle::{
    BODY_SIZE, PreviousVehicle, Vehicle, VehicleState, WHEEL_RADIUS, WHEEL_WIDTH,
    WHEELS, is_front, seat_offset, wheel_anchor,
};

use crate::player::LocalPlayer;

pub struct VehiclePlugin;

impl Plugin for VehiclePlugin {
    fn build(&self, app: &mut App) {
        app.add_observer(add_model)
            .add_observer(find_model_wheels)
            .add_systems(Update, predict_own_car)
            .add_systems(
                PostUpdate,
                sync_vehicles.before(TransformSystems::Propagate),
            );
    }
}

/// Модель машины, путь в assets.
pub const CAR_MODEL: &str = "vehicles/car.glb";

/// Колесо машины.
#[derive(Component)]
pub struct Wheel {
    car: Entity,
    index: usize,
    /// Поворот самого меша колеса, чтобы ось смотрела вбок.
    base: Quat,
    /// Сколько колесо провернулось, рад.
    spin: f32,
}

/// Сцена модели внутри машины: когда загрузится, в ней ищем колёса.
#[derive(Component)]
struct CarScene(Entity);

fn model_exists() -> bool {
    let base = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::current_exe().ok()?.parent().map(Into::into))
        .unwrap_or_default();
    base.join(crate::assets_dir()).join(CAR_MODEL).exists()
}

fn add_model(
    trigger: On<Add<Vehicle>>,
    asset_server: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut warned: Local<bool>,
    mut commands: Commands,
) {
    let car = trigger.entity;
    if model_exists() {
        let scene = asset_server.load(GltfAssetLabel::Scene(0).from_asset(CAR_MODEL));
        commands
            .entity(car)
            .insert(Visibility::default())
            .with_child((
                Name::new("VehicleModel"),
                CarScene(car),
                WorldAssetRoot(scene),
            ));
        return;
    }
    if !*warned {
        *warned = true;
        warn!("Нет {CAR_MODEL}, машина будет коробкой (см. tools/convert_synty_car.py).");
    }
    let body = meshes.add(Cuboid::from_size(BODY_SIZE));
    let paint = materials.add(StandardMaterial {
        base_color: Color::srgb(0.32, 0.42, 0.5),
        perceptual_roughness: 0.8,
        ..default()
    });
    let wheel = meshes.add(Cylinder::new(WHEEL_RADIUS, WHEEL_WIDTH));
    let rubber = materials.add(StandardMaterial {
        base_color: Color::srgb(0.08, 0.08, 0.08),
        perceptual_roughness: 0.95,
        ..default()
    });
    commands
        .entity(car)
        .insert(Visibility::default())
        .with_children(|parent| {
            parent.spawn((
                Name::new("VehicleBody"),
                Mesh3d(body),
                MeshMaterial3d(paint),
                Transform::default(),
            ));
            for i in 0..WHEELS {
                parent.spawn((
                    Name::new("Wheel"),
                    Wheel {
                        car,
                        index: i,
                        // Цилиндр стоит вдоль Y: кладём его осью вбок.
                        base: Quat::from_rotation_z(FRAC_PI_2),
                        spin: 0.0,
                    },
                    Mesh3d(wheel.clone()),
                    MeshMaterial3d(rubber.clone()),
                    Transform::from_translation(wheel_anchor(i)),
                ));
            }
        });
}

/// Модель загрузилась: узлы `Wheel_0`..`Wheel_3` становятся колёсами.
fn find_model_wheels(
    trigger: On<WorldInstanceReady>,
    scenes: Query<&CarScene>,
    children: Query<&Children>,
    names: Query<&Name>,
    mut commands: Commands,
) {
    let Ok(scene) = scenes.get(trigger.entity) else {
        return;
    };
    for node in children.iter_descendants(trigger.entity) {
        let Some(index) = names
            .get(node)
            .ok()
            .and_then(|n| n.as_str().strip_prefix("Wheel_")?.parse::<usize>().ok())
            .filter(|i| *i < WHEELS)
        else {
            continue;
        };
        commands.entity(node).insert(Wheel {
            car: scene.0,
            index,
            base: Quat::IDENTITY,
            spin: 0.0,
        });
    }
}

/// Сел за руль: эта машина предсказывается. Вышел или пересел: интерполируется.
/// В одиночной игре машина та же, что на сервере, переключать нечего.
fn predict_own_car(
    local: Query<Option<&Seated>, With<LocalPlayer>>,
    cars: Query<(Entity, Has<Predicted>, Has<Interpolated>, Has<SwitchBlend>), With<Vehicle>>,
    mut commands: Commands,
) {
    let driving = local
        .iter()
        .flatten()
        .find(|s| s.is_driver())
        .map(|s| s.vehicle);
    for (car, predicted, interpolated, blending) in &cars {
        if blending {
            continue;
        }
        let mine = driving == Some(car);
        if mine && interpolated {
            commands.entity(car).insert(TimelineSwitch::to_predicted());
        } else if !mine && predicted {
            commands
                .entity(car)
                .insert(TimelineSwitch::to_interpolated());
        }
    }
}

/// Где машина на этом кадре: предсказанную (и в одиночной игре) рисуем между
/// прошлым и текущим тиком, интерполированную lightyear уже ведёт плавно.
fn render_pose(
    state: &VehicleState,
    previous: &PreviousVehicle,
    interpolated: bool,
    alpha: f32,
) -> (Transform, f32, [f32; WHEELS]) {
    if interpolated {
        let tf = Transform::from_translation(state.position).with_rotation(state.rotation);
        return (tf, state.steer, state.suspension);
    }
    let tf = Transform::from_translation(previous.position.lerp(state.position, alpha))
        .with_rotation(previous.rotation.slerp(state.rotation, alpha));
    let steer = previous.steer + (state.steer - previous.steer) * alpha;
    let mut suspension = previous.suspension;
    for (s, e) in suspension.iter_mut().zip(state.suspension) {
        *s += (e - *s) * alpha;
    }
    (tf, steer, suspension)
}

/// Кузов, колёса и сидящие на своих местах.
pub fn sync_vehicles(
    time: Res<Time>,
    fixed_time: Res<Time<Fixed>>,
    mut cars: Query<
        (
            Entity,
            &mut Transform,
            &VehicleState,
            &PreviousVehicle,
            Has<Interpolated>,
        ),
        (With<Vehicle>, Without<Player>, Without<Wheel>),
    >,
    mut wheels: Query<(&mut Wheel, &mut Transform), (Without<Vehicle>, Without<Player>)>,
    mut seated: Query<(&Seated, &mut Transform), (With<Player>, Without<Vehicle>, Without<Wheel>)>,
) {
    let alpha = fixed_time.overstep_fraction();
    let mut poses = Vec::new();
    for (entity, mut transform, state, previous, interpolated) in &mut cars {
        let (pose, steer, suspension) = render_pose(state, previous, interpolated, alpha);
        *transform = pose;
        poses.push((entity, pose, steer, suspension, state.forward_speed()));
    }
    for (mut wheel, mut tf) in &mut wheels {
        let Some(&(_, _, steer, suspension, speed)) = poses.iter().find(|p| p.0 == wheel.car)
        else {
            continue;
        };
        let i = wheel.index;
        let turn = if is_front(i) { steer } else { 0.0 };
        // Едет вперёд (к -Z): верх колеса уходит вперёд, это поворот вокруг X
        // в минус.
        wheel.spin = (wheel.spin - speed * time.delta_secs() / WHEEL_RADIUS)
            .rem_euclid(std::f32::consts::TAU);
        tf.translation = wheel_anchor(i) - Vec3::Y * suspension[i];
        tf.rotation = Quat::from_rotation_y(turn) * Quat::from_rotation_x(wheel.spin) * wheel.base;
    }
    for (seat, mut transform) in &mut seated {
        let Some(&(_, car, ..)) = poses.iter().find(|p| p.0 == seat.vehicle) else {
            continue;
        };
        transform.translation = car.transform_point(seat_offset(seat.seat));
        transform.rotation = car.rotation;
    }
}
