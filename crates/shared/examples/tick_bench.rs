//! Замер тика сервера с толпой идущих зомби, без сети и графики.
//!
//! Ставит N зомби кругом (плотность как у F6–F9), даёт им ввод «иди» и
//! гоняет тики. Пишет, сколько в среднем за тик заняли части: подгрузка земли
//! в физику, движение тел, толкание тел, шаг физики Avian.
//!
//! ```text
//! cargo run --release -p shared --example tick_bench -- [N] [march|horde] [ядер] [тиков] [dump.txt]
//! ```
//!
//! - `march`: все идут в одну сторону (толпа идёт, плотность та же);
//! - `horde`: все идут к точке, которая ходит по кругу (толпа сбивается
//!   вокруг игрока, толкания много);
//! - `mixed`: каждый второй стоит (спит), остальные толпой идут к точке
//!   и расталкивают спящих;
//! - `ядер`: сколько потоков у Bevy (0 = все);
//! - `dump.txt`: записать состояние всех тел каждый тик, чтобы сравнить
//!   результат двух версий кода побитово (`cmp`);
//! - `cars=K` (в любом месте): поставить K стоящих машин среди толпы, как
//!   машины мира рядом с игроком (для замера физики Avian с машинами).

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use bevy::app::{FixedMainScheduleOrder, MainScheduleOrder};
use bevy::ecs::schedule::{ScheduleLabel, SingleThreadedExecutor};
use bevy::prelude::*;
use bevy::tasks::available_parallelism;
use bevy::time::TimeUpdateStrategy;
use shared::crowd::push_bodies;
use shared::physics::WorldPhysicsPlugin;
use shared::vehicle::{Vehicle, VehicleKind, VehiclePlugin, VehicleState};
use shared::terrain::{Terrain, TerrainSettings, generate};
use shared::zombie::{Rng, ZombieBody, crowd_radius, random_in_circle};
use shared::{BotInput, Facing, MotionState, PlayerInput, Rest, SimPosition, Velocity, simulate_characters};

const PARTS: [&str; 5] = ["земля в физику", "движение тел", "толкание тел", "физика Avian", "весь кадр"];

#[derive(Resource, Default)]
struct Clock {
    started: [Option<Instant>; 5],
    total: [Duration; 5],
    measuring: bool,
}

#[derive(ScheduleLabel, Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Mark {
    Begin(usize),
    End(usize),
}

#[derive(Resource, Clone, Copy, PartialEq)]
enum Mode {
    March,
    Horde,
    Mixed,
}

#[derive(Resource)]
struct Tick(u32);

fn main() {
    let mut cars: u32 = 0;
    let args: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| match a.strip_prefix("cars=") {
            Some(k) => {
                cars = k.parse().unwrap();
                false
            }
            None => true,
        })
        .collect();
    let count: u32 = args.first().map_or(1000, |a| a.parse().unwrap());
    let mode = match args.get(1).map(String::as_str) {
        Some("horde") => Mode::Horde,
        Some("mixed") => Mode::Mixed,
        _ => Mode::March,
    };
    let threads: usize = args.get(2).map_or(0, |a| a.parse().unwrap());
    // 0 = как у выделенного сервера (все ядра на расчёт), иначе как Bevy по
    // умолчанию на столько ядер.
    let pools = if threads == 0 {
        shared::server_task_pools()
    } else {
        TaskPoolPlugin {
            task_pool_options: TaskPoolOptions::with_num_threads(threads),
        }
    };
    let ticks: u32 = args.get(3).map_or(150, |a| a.parse().unwrap());
    let dump_path = args.get(4).cloned();

    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins.set(pools),
        WorldPhysicsPlugin,
        VehiclePlugin,
    ))
    .insert_resource(Time::<Fixed>::from_hz(shared::TICK_HZ))
    .insert_resource(TimeUpdateStrategy::ManualDuration(shared::TICK_DURATION))
    .insert_resource(Terrain::new(generate(&TerrainSettings::new(31337, 2048))))
    .insert_resource(mode)
    .insert_resource(Tick(0))
    .init_resource::<Clock>()
    .add_systems(FixedPreUpdate, steer)
    .add_systems(FixedUpdate, (simulate_characters, mark_split, push_bodies).chain());

    add_marks(&mut app);
    app.finish();
    app.cleanup();

    // Зомби кругом вокруг середины карты.
    let radius = crowd_radius(count);
    let mut rng = Rng(7);
    let terrain = app.world().resource::<Terrain>().clone();
    for id in 0..count {
        let p = random_in_circle(&mut rng, Vec2::ZERO, radius);
        let y = terrain.height(p.x, p.y);
        app.world_mut().spawn((
            ZombieBody { id: shared::zombie::ZombieId(id), variant: 0 },
            SimPosition(Vec3::new(p.x, y, p.y)),
            Facing(Vec2::NEG_Y),
        ));
    }

    // Стоящие машины мира среди толпы.
    for i in 0..cars {
        let p = random_in_circle(&mut rng, Vec2::ZERO, radius.max(20.0));
        let y = terrain.height(p.x, p.y);
        let kind = VehicleKind::ALL[i as usize % VehicleKind::ALL.len()];
        let rotation = Quat::from_rotation_y(i as f32 * 1.3);
        // Нетронутая машина мира: мир вокруг себя не грузит.
        app.world_mut()
            .spawn((Vehicle::new(kind), VehicleState::parked(Vec3::new(p.x, y + 1.0, p.y), rotation)))
            .remove::<shared::stream::LoadsWorld>();
    }

    let mut dump = dump_path.map(|p| std::io::BufWriter::new(std::fs::File::create(p).unwrap()));
    let warmup = 30;
    let mut frame = Duration::ZERO;
    for tick in 0..warmup + ticks {
        app.world_mut().resource_mut::<Clock>().measuring = tick >= warmup;
        let t = Instant::now();
        app.update();
        if tick >= warmup {
            frame += t.elapsed();
        }
        if let Some(out) = &mut dump {
            write_state(app.world_mut(), out);
        }
    }

    let clock = app.world().resource::<Clock>();
    let mut totals = clock.total;
    totals[4] = frame;
    let compute = bevy::tasks::ComputeTaskPool::get().thread_num();
    println!(
        "{count} зомби, машин {cars}, {}, потоков расчёта {compute} (ядер {}), тиков {ticks}",
        match mode {
            Mode::March => "идут строем",
            Mode::Horde => "толпа к точке",
            Mode::Mixed => "половина спит, половина к точке",
        },
        if threads == 0 { available_parallelism() } else { threads }
    );
    for (name, total) in PARTS.iter().zip(totals) {
        println!("  {name:<16} {:>8.2} мс/тик", total.as_secs_f64() * 1000.0 / ticks as f64);
    }
}

/// Ввод зомби: строем на восток или к точке, которая ходит по кругу.
fn steer(mode: Res<Mode>, mut tick: ResMut<Tick>, mut zombies: Query<(&ZombieBody, &SimPosition, &mut BotInput)>) {
    tick.0 += 1;
    let angle = tick.0 as f32 / shared::TICK_HZ as f32 * 0.2;
    let target = Vec2::from_angle(angle) * 30.0;
    for (zombie, position, mut input) in &mut zombies {
        let move_dir = match *mode {
            Mode::March => Vec2::X,
            Mode::Mixed if zombie.id.0 % 2 == 0 => Vec2::ZERO,
            Mode::Horde | Mode::Mixed => (target - position.0.xz()).normalize_or_zero(),
        };
        input.0 = PlayerInput {
            move_dir,
            walk: true,
            ..default()
        };
    }
}

fn mark_split(mut clock: ResMut<Clock>) {
    let now = Instant::now();
    clock.stop(1, now);
    clock.start(2, now);
}

impl Clock {
    fn start(&mut self, part: usize, now: Instant) {
        self.started[part] = Some(now);
    }
    fn stop(&mut self, part: usize, now: Instant) {
        if let Some(start) = self.started[part].take()
            && self.measuring
        {
            self.total[part] += now - start;
        }
    }
}

fn add_marks(app: &mut App) {
    for part in 0..4 {
        for mark in [Mark::Begin(part), Mark::End(part)] {
            app.edit_schedule(mark, |s| {
                s.set_executor(SingleThreadedExecutor::new());
            });
            app.add_systems(mark, move |mut clock: ResMut<Clock>| {
                let now = Instant::now();
                match mark {
                    Mark::Begin(p) => clock.start(p, now),
                    Mark::End(p) => clock.stop(p, now),
                }
            });
        }
    }
    let mut order = app.world_mut().resource_mut::<MainScheduleOrder>();
    order.insert_before(PreUpdate, Mark::Begin(0));
    order.insert_after(PreUpdate, Mark::End(0));
    let mut fixed = app.world_mut().resource_mut::<FixedMainScheduleOrder>();
    fixed.insert_before(FixedUpdate, Mark::Begin(1));
    fixed.insert_after(FixedUpdate, Mark::End(2));
    fixed.insert_before(FixedPostUpdate, Mark::Begin(3));
    fixed.insert_after(FixedPostUpdate, Mark::End(3));
}

/// Состояние всех тел одной строкой на тело, по номеру зомби.
fn write_state(world: &mut World, out: &mut impl std::io::Write) {
    let mut q = world.query::<(&ZombieBody, &SimPosition, &Velocity, &Facing, &MotionState, &Rest)>();
    let mut rows: Vec<_> = q.iter(world).collect();
    rows.sort_by_key(|r| r.0.id);
    let mut s = String::new();
    for (z, p, v, f, m, r) in rows {
        // `{:?}` у f32 печатает число точно (кратчайшая запись без потерь).
        let _ = writeln!(s, "{} {:?} {:?} {:?} {:?} {:?}", z.id.0, p.0, v.0, f.0, m, r);
    }
    out.write_all(s.as_bytes()).unwrap();
}
