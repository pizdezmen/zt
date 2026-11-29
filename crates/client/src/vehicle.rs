//! Машины на экране: кузов, колёса и люди внутри.
//!
//! Пока модели нет, машина это коробка кузова и четыре колеса. Колёса стоят
//! там, где их держит подвеска, передние поворачиваются рулём.
//!
//! Машину, которой рулит этот игрок, клиент предсказывает: она едет сразу по
//! его кнопкам. Для этого, когда он садится за руль, машина переводится с
//! интерполяции на предсказание, а когда выходит, обратно (см. [`TimelineSwitch`]).

use std::f32::consts::FRAC_PI_2;

use bevy::prelude::*;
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
            .add_systems(Update, predict_own_car)
            .add_systems(
                PostUpdate,
                sync_vehicles.before(TransformSystems::Propagate),
            );
    }
}

/// Колесо машины (дочерняя сущность).
#[derive(Component)]
pub struct Wheel(usize);

fn add_model(
    trigger: On<Add<Vehicle>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut commands: Commands,
) {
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
        .entity(trigger.entity)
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
                    Wheel(i),
                    Mesh3d(wheel.clone()),
                    MeshMaterial3d(rubber.clone()),
                    Transform::from_translation(wheel_anchor(i)),
                ));
            }
        });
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
            commands.entity(car).insert(TimelineSwitch::to_interpolated());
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
    fixed_time: Res<Time<Fixed>>,
    mut cars: Query<
        (
            Entity,
            &mut Transform,
            &VehicleState,
            &PreviousVehicle,
            Has<Interpolated>,
            &Children,
        ),
        (With<Vehicle>, Without<Player>, Without<Wheel>),
    >,
    mut wheels: Query<(&Wheel, &mut Transform), (Without<Vehicle>, Without<Player>)>,
    mut seated: Query<(&Seated, &mut Transform), (With<Player>, Without<Vehicle>, Without<Wheel>)>,
) {
    let alpha = fixed_time.overstep_fraction();
    let mut poses = Vec::new();
    for (entity, mut transform, state, previous, interpolated, children) in &mut cars {
        let (pose, steer, suspension) = render_pose(state, previous, interpolated, alpha);
        *transform = pose;
        poses.push((entity, pose));
        for child in children.iter() {
            let Ok((wheel, mut tf)) = wheels.get_mut(child) else {
                continue;
            };
            let i = wheel.0;
            let turn = if is_front(i) { steer } else { 0.0 };
            tf.translation = wheel_anchor(i) - Vec3::Y * suspension[i];
            // Цилиндр стоит вдоль Y: кладём его осью вбок.
            tf.rotation = Quat::from_rotation_y(turn) * Quat::from_rotation_z(FRAC_PI_2);
        }
    }
    for (seat, mut transform) in &mut seated {
        let Some((_, car)) = poses.iter().find(|(e, _)| *e == seat.vehicle) else {
            continue;
        };
        transform.translation = car.transform_point(seat_offset(seat.seat));
        transform.rotation = car.rotation;
    }
}
