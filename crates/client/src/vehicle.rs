//! Машины на экране: кузов, колёса и люди внутри.
//!
//! Модель каждого вида машины лежит в `vehicles/<вид>.glb` (собирается локально
//! из набора Synty скриптом tools/convert_synty_vehicles.py, в репозиторий её не
//! кладём). Если файла нет, машина рисуется коробкой кузова и цилиндрами колёс.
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
use shared::vehicle::{MAX_WHEELS, PreviousVehicle, Vehicle, VehicleKind, VehicleState};

use crate::correction::VisualError;
use crate::player::LocalPlayer;

pub struct VehiclePlugin;

impl Plugin for VehiclePlugin {
    fn build(&self, app: &mut App) {
        app.add_observer(add_model)
            .add_observer(find_model_wheels)
            .add_systems(Update, predict_own_car)
            .add_systems(
                PostUpdate,
                sync_vehicles
                    .after(crate::correction::CorrectionSystems)
                    .before(TransformSystems::Propagate),
            );
    }
}

/// Модель машины этого вида, путь в assets.
pub fn model_path(kind: VehicleKind) -> String {
    format!("vehicles/{}.glb", kind.spec().id)
}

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

fn model_exists(path: &str) -> bool {
    let base = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::current_exe().ok()?.parent().map(Into::into))
        .unwrap_or_default();
    base.join(crate::assets_dir()).join(path).exists()
}

fn add_model(
    trigger: On<Add<Vehicle>>,
    vehicles: Query<&Vehicle>,
    asset_server: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut warned: Local<bevy::platform::collections::HashSet<VehicleKind>>,
    mut commands: Commands,
) {
    let car = trigger.entity;
    let Ok(&vehicle) = vehicles.get(car) else { return };
    let spec = vehicle.spec();
    let path = model_path(vehicle.kind);
    if model_exists(&path) {
        let scene = asset_server.load(GltfAssetLabel::Scene(0).from_asset(path));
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
    if warned.insert(vehicle.kind) {
        warn!("Нет {path}, машина будет коробкой (см. tools/convert_synty_vehicles.py).");
    }
    let body = meshes.add(Cuboid::from_size(spec.body));
    let paint = materials.add(StandardMaterial {
        base_color: Color::srgb(0.32, 0.42, 0.5),
        perceptual_roughness: 0.8,
        ..default()
    });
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
            for i in 0..spec.wheel_count() {
                let wheel = meshes.add(Cylinder::new(spec.wheel_radius(i), spec.wheel_width));
                parent.spawn((
                    Name::new("Wheel"),
                    Wheel {
                        car,
                        index: i,
                        // Цилиндр стоит вдоль Y: кладём его осью вбок.
                        base: Quat::from_rotation_z(FRAC_PI_2),
                        spin: 0.0,
                    },
                    Mesh3d(wheel),
                    MeshMaterial3d(rubber.clone()),
                    Transform::from_translation(spec.wheel_anchor(i)),
                ));
            }
        });
}

/// Модель загрузилась: узлы `Wheel_0`..`Wheel_N` становятся колёсами.
fn find_model_wheels(
    trigger: On<WorldInstanceReady>,
    scenes: Query<&CarScene>,
    vehicles: Query<&Vehicle>,
    children: Query<&Children>,
    names: Query<&Name>,
    mut commands: Commands,
) {
    let Ok(scene) = scenes.get(trigger.entity) else {
        return;
    };
    let wheels = vehicles.get(scene.0).map_or(0, |v| v.spec().wheel_count());
    for node in children.iter_descendants(trigger.entity) {
        let Some(index) = names
            .get(node)
            .ok()
            .and_then(|n| n.as_str().strip_prefix("Wheel_")?.parse::<usize>().ok())
            .filter(|i| *i < wheels)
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
) -> (Transform, f32, [f32; MAX_WHEELS]) {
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
            &Vehicle,
            &mut Transform,
            &VehicleState,
            &PreviousVehicle,
            Has<Interpolated>,
            Option<&VisualError>,
        ),
        (With<Vehicle>, Without<Player>, Without<Wheel>),
    >,
    mut wheels: Query<(&mut Wheel, &mut Transform), (Without<Vehicle>, Without<Player>)>,
    mut seated: Query<(&Seated, &mut Transform), (With<Player>, Without<Vehicle>, Without<Wheel>)>,
) {
    let alpha = fixed_time.overstep_fraction();
    let mut poses = Vec::new();
    for (entity, vehicle, mut transform, state, previous, interpolated, error) in &mut cars {
        let (mut pose, steer, suspension) = render_pose(state, previous, interpolated, alpha);
        // Своя машина после отката: плавно, а не скачком (см. `correction`).
        if let Some(error) = error.filter(|_| !interpolated) {
            error.apply(&mut pose);
        }
        *transform = pose;
        poses.push((entity, vehicle.spec(), pose, steer, suspension, state.forward_speed()));
    }
    for (mut wheel, mut tf) in &mut wheels {
        let Some(&(_, spec, _, steer, suspension, speed)) = poses.iter().find(|p| p.0 == wheel.car)
        else {
            continue;
        };
        let i = wheel.index;
        if i >= spec.wheel_count() {
            continue;
        }
        let turn = if spec.is_front(i) { steer } else { 0.0 };
        // Едет вперёд (к -Z): верх колеса уходит вперёд, это поворот вокруг X
        // в минус.
        wheel.spin = (wheel.spin - speed * time.delta_secs() / spec.wheel_radius(i))
            .rem_euclid(std::f32::consts::TAU);
        tf.translation = spec.wheel_anchor(i) - Vec3::Y * suspension[i];
        tf.rotation = Quat::from_rotation_y(turn) * Quat::from_rotation_x(wheel.spin) * wheel.base;
    }
    for (seat, mut transform) in &mut seated {
        let Some(&(_, spec, car, ..)) = poses.iter().find(|p| p.0 == seat.vehicle) else {
            continue;
        };
        transform.translation = car.transform_point(spec.seat_offset(seat.seat));
        transform.rotation = car.rotation;
    }
}
