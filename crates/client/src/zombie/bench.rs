//! Замер анимации толпы без окна и видеокарты:
//! `cargo test --release -p client zombie_anim_bench -- --ignored --nocapture`.
//! Нужен `assets/characters/zombies.glb`.

use std::time::Instant;

use avian3d::prelude::*;
use bevy::prelude::*;
use bevy::render::{RenderPlugin, settings::WgpuSettings};
use bevy::winit::WinitPlugin;
use shared::Gait;
use shared::physics::GameLayer;
use shared::zombie::Zombie;

use super::{ZombieAnimLod, ZombieAnimator, ZombieAssets, ZombiePlugin, model_exists};
use crate::camera::GameCamera;
use crate::foot_ik::{FootIk, FootIkPlugin};
use crate::net::GameState;

fn app() -> App {
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(RenderPlugin {
                render_creation: WgpuSettings {
                    backends: None,
                    ..default()
                }
                .into(),
                ..default()
            })
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: bevy::window::ExitCondition::DontExit,
                ..default()
            })
            .set(AssetPlugin {
                file_path: crate::assets_dir(),
                ..default()
            })
            .disable::<WinitPlugin>()
            .disable::<bevy::audio::AudioPlugin>()
            .disable::<bevy::gilrs::GilrsPlugin>(),
    )
    .add_plugins((PhysicsPlugins::default(), ZombiePlugin, FootIkPlugin))
    .init_state::<GameState>();
    app.finish();
    app.cleanup();
    // Земля под всеми, чтобы IK было куда ставить ноги.
    app.world_mut().spawn((
        RigidBody::Static,
        Collider::cuboid(2000.0, 1.0, 2000.0),
        CollisionLayers::new(GameLayer::World, LayerMask::ALL),
        Transform::from_xyz(0.0, -0.5, 0.0),
    ));
    // Камера в центре на высоте глаз смотрит в -Z: видна примерно
    // треть толпы, остальные сбоку и за спиной.
    app.world_mut().spawn((
        Camera3d::default(),
        GameCamera::for_tests(),
        Transform::from_xyz(0.0, 1.7, 0.0).looking_to(Vec3::NEG_Z, Vec3::Y),
    ));
    app
}

/// Зомби квадратом через 2 м, все идут: вокруг камеры или (`ahead`)
/// перед ней, клином в поле зрения.
fn spawn_crowd(app: &mut App, count: usize, ahead: bool) {
    let side = (count as f32).sqrt().ceil() as i32;
    let mut n = 0;
    'outer: for x in 0..side {
        for z in 0..side {
            if n == count {
                break 'outer;
            }
            let mut p = Vec3::new((x - side / 2) as f32 * 2.0 + 1.0, 0.0, (z - side / 2) as f32 * 2.0 + 1.0);
            if ahead {
                // Ряд z отходит от камеры, ширина ряда растёт с
                // расстоянием, чтобы все попали в кадр.
                let depth = 3.0 + z as f32 * 2.0;
                p = Vec3::new((x as f32 / side as f32 - 0.5) * depth * 0.7, 0.0, -depth);
            }
            let mut zombie = Zombie::standing(p, (n as f32) * 0.7, n as u8);
            zombie.gait = Some(Gait::Walk);
            zombie.speed = 1.4;
            app.world_mut().spawn((Name::new("Zombie"), zombie));
            n += 1;
        }
    }
}

fn wait_ready(app: &mut App, count: usize) {
    for _ in 0..3000 {
        app.update();
        let world = app.world_mut();
        let animators = world.query::<&ZombieAnimator>().iter(world).count();
        let rigs = world.query::<&FootIk>().iter(world).count();
        if world.contains_resource::<ZombieAssets>() && animators >= count && rigs >= count {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("модели зомби не загрузились");
}

/// Среднее время кадра, мс.
fn measure(app: &mut App, frames: u32) -> f64 {
    for _ in 0..30 {
        app.update();
    }
    let start = Instant::now();
    for _ in 0..frames {
        app.update();
    }
    start.elapsed().as_secs_f64() * 1000.0 / frames as f64
}

/// Толпа как в городе: `count` зомби по кругу радиусом 1 км вокруг
/// камеры (плотнее не нужно, дальность видимости 1 км), каждый десятый
/// идёт. Замер кадра без отрисовки: все полными моделями и дальние
/// простыми (`zombie_far.rs`).
#[test]
#[ignore]
fn zombie_far_bench() {
    if !model_exists() {
        eprintln!("нет zombies.glb, замер пропущен");
        return;
    }
    for count in [1000usize, 4000] {
        let mut app = app();
        for n in 0..count {
            // Равномерно по площади круга (золотой угол).
            let r = 1000.0 * ((n as f32 + 0.5) / count as f32).sqrt();
            let a = n as f32 * 2.399_963;
            let p = Vec3::new(r * a.cos(), 0.0, r * a.sin());
            let mut zombie = Zombie::standing(p, a, n as u8);
            if n % 10 == 0 {
                zombie.gait = Some(Gait::Walk);
                zombie.speed = 1.4;
            }
            app.world_mut().spawn((Name::new("Zombie"), zombie));
        }
        let entities = |app: &mut App| app.world().entities().count_spawned();
        let settle = |app: &mut App, far: bool| {
            app.world_mut().resource_mut::<ZombieAnimLod>().far_models = far;
            for _ in 0..3000 {
                app.update();
                let world = app.world_mut();
                let ready = world.get_resource::<super::bake::FarMeshes>().is_some_and(|f| f.ready());
                let near = world.query_filtered::<(), With<FootIk>>().iter(world).count();
                let far_n = world.query_filtered::<(), With<super::far::FarModel>>().iter(world).count();
                if ready && near + far_n >= count && (far || far_n == 0) {
                    return (near, far_n);
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            panic!("модели зомби не загрузились");
        };
        let (near, far_n) = settle(&mut app, true);
        let with_far = measure(&mut app, 120);
        let ents_far = entities(&mut app);
        settle(&mut app, false);
        let all_full = measure(&mut app, 120);
        let ents_full = entities(&mut app);
        println!(
            "зомби {count:>5}: все полными {all_full:6.1} мс ({ents_full} сущностей), дальние простыми {with_far:6.1} мс ({ents_far} сущностей, полных {near}, простых {far_n})"
        );
    }
}

/// Толпа бежит на игрока (как F8): `count` зомби по кругу радиусом
/// 80 м, все бегут. Замер кадра без отрисовки.
#[test]
#[ignore]
fn zombie_horde_bench() {
    if !model_exists() {
        eprintln!("нет zombies.glb, замер пропущен");
        return;
    }
    for count in [2000usize, 5000, 10000] {
        let mut app = app();
        for n in 0..count {
            let r = 80.0 * ((n as f32 + 0.5) / count as f32).sqrt();
            let a = n as f32 * 2.399_963;
            let p = Vec3::new(r * a.cos(), 0.0, r * a.sin());
            let mut zombie = Zombie::standing(p, a + core::f32::consts::PI, n as u8);
            zombie.gait = Some(Gait::Run);
            zombie.speed = 3.5;
            app.world_mut().spawn((Name::new("Zombie"), zombie));
        }
        for _ in 0..3000 {
            app.update();
            let world = app.world_mut();
            let ready = world.get_resource::<super::bake::FarMeshes>().is_some_and(|f| f.ready());
            let near = world.query_filtered::<(), With<FootIk>>().iter(world).count();
            let far_n = world.query_filtered::<(), With<super::far::FarModel>>().iter(world).count();
            if ready && near + far_n >= count {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let ms = measure(&mut app, 60);
        let world = app.world_mut();
        let near = world.query_filtered::<(), With<FootIk>>().iter(world).count();
        let far_n = world.query_filtered::<(), With<super::far::FarModel>>().iter(world).count();
        println!(
            "орда {count:>5}: кадр {ms:6.1} мс, сущностей {}, полных {near}, простых {far_n}",
            world.entities().count_spawned()
        );
    }
}

#[test]
#[ignore]
fn zombie_anim_bench() {
    if !model_exists() {
        eprintln!("нет zombies.glb, замер пропущен");
        return;
    }
    for (count, ahead) in [(1000usize, false), (3000, false), (5000, false), (1000, true), (3000, true), (5000, true)] {
        let mut app = app();
        // Здесь меряем только полные модели, простые выключены.
        app.world_mut().resource_mut::<ZombieAnimLod>().far_models = false;
        spawn_crowd(&mut app, count, ahead);
        wait_ready(&mut app, count);
        let world = app.world_mut();
        let visible = world
            .query::<(&ZombieAnimator,)>()
            .iter(world)
            .map(|(a,)| a.meshes.clone())
            .collect::<Vec<_>>();
        let mut on_screen = 0;
        for meshes in visible {
            if meshes
                .iter()
                .any(|m| world.get::<ViewVisibility>(*m).is_some_and(|v| v.get()))
            {
                on_screen += 1;
            }
        }
        app.world_mut().resource_mut::<ZombieAnimLod>().enabled = false;
        let before = measure(&mut app, 120);
        app.world_mut().resource_mut::<ZombieAnimLod>().enabled = true;
        let after = measure(&mut app, 120);
        println!(
            "зомби {count:>5} (на экране {on_screen:>5}): все каждый кадр {before:6.1} мс, по расстоянию {after:6.1} мс, в {:.1} раза быстрее",
            before / after
        );
    }
}
