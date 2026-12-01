//! Замеры производительности: на что уходит время кадра (у выделенного
//! сервера кадр = тик) и сколько байт идёт по сети.
//!
//! Как меряем. Bevy выполняет кадр по расписаниям одно за другим:
//! `PreUpdate`, потом тики симуляции (`FixedUpdate`, `FixedPostUpdate`),
//! `Update`, `PostUpdate`. Между ними мы вставили крошечные расписания-метки,
//! которые только записывают время. Разница между метками = время части.
//! Ничего внутри игры не перестраивается, метки почти ничего не стоят.
//!
//! Части ([`Part`]):
//! - приём: lightyear принимает пакеты и ввод, клиент принимает рельеф;
//! - движение персонажей: [`crate::simulate_characters`] в `FixedUpdate`;
//! - физика: шаг Avian в `FixedPostUpdate`;
//! - откаты: клиент пересчитывает свои тики после ответа сервера
//!   (предсказание lightyear), это движение и физика, выполненные повторно;
//! - логика игры: `Update` (у клиента анимации, камера, меню);
//! - отправка: lightyear собирает и шлёт состояние, Bevy считает положения.
//!
//! Раз в секунду собирается [`PerfReport`]. Клиент показывает его на экране
//! (F3), сервер пишет в лог и шлёт игрокам по сети.

use core::time::Duration;
use std::time::Instant;

use bevy::app::{FixedMainScheduleOrder, MainScheduleOrder};
use bevy::diagnostic::{DiagnosticPath, DiagnosticsPlugin, DiagnosticsStore, SystemInformationDiagnosticsPlugin};
use bevy::ecs::schedule::{ScheduleLabel, SingleThreadedExecutor};
use bevy::prelude::*;
use lightyear::connection::ConnectionSystems;
use lightyear::link::{Link, LinkSystems};
use serde::{Deserialize, Serialize};

use crate::movement::Player;

/// Как часто собирается отчёт.
pub const REPORT_INTERVAL: Duration = Duration::from_secs(1);

/// Часть кадра, время которой меряем отдельно.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Part {
    Receive,
    Movement,
    Physics,
    Rollback,
    Update,
    Send,
}

impl Part {
    pub const ALL: [Part; 6] = [
        Part::Receive,
        Part::Movement,
        Part::Physics,
        Part::Rollback,
        Part::Update,
        Part::Send,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Part::Receive => "Приём (сеть, ввод)",
            Part::Movement => "Движение игроков",
            Part::Physics => "Физика",
            Part::Rollback => "Откаты предсказания",
            Part::Update => "Логика игры",
            Part::Send => "Отправка (сеть, положения)",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

const PARTS: usize = Part::ALL.len();

/// Время одной части за секунду отчёта.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PartTime {
    /// В среднем за кадр, мс.
    pub avg_ms: f32,
    /// Самый долгий кадр, мс.
    pub max_ms: f32,
}

/// Отчёт за последнюю секунду. Сервер шлёт его игрокам ([`PerfChannel`]).
#[derive(Resource, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PerfReport {
    /// Кадров в секунду (у выделенного сервера = обновлений в секунду).
    pub frames_per_sec: f32,
    /// Промежуток между кадрами: средний и самый долгий, мс.
    /// Вместе с ожиданием видеокарты и паузой до следующего тика.
    pub interval_avg_ms: f32,
    pub interval_max_ms: f32,
    /// Работа кадра (все расписания от `First` до `Last`), мс.
    /// У выделенного сервера это и есть время тика.
    pub work: PartTime,
    /// По частям, в порядке [`Part::ALL`].
    pub parts: Vec<PartTime>,
    /// Тиков симуляции в секунду (без повторных при откатах).
    pub ticks_per_sec: f32,
    /// Движение и физика на один тик, мс.
    pub tick_avg_ms: f32,
    pub tick_max_ms: f32,
    /// Персонажей игроков в этом процессе.
    pub players: u32,
    /// Зомби в этом процессе.
    pub zombies: u32,
    /// Всех сущностей в этом процессе.
    pub entities: u32,
    /// Сеть этого процесса по UDP, байт в секунду.
    pub sent_bytes_per_sec: f32,
    pub received_bytes_per_sec: f32,
    pub sent_packets_per_sec: f32,
    pub received_packets_per_sec: f32,
    /// Память процесса, МБ, и загрузка процессора процессом, %
    /// (100 % = одно ядро целиком). Появляются через пару секунд после запуска.
    pub memory_mb: Option<f32>,
    pub cpu_percent: Option<f32>,
}

impl PerfReport {
    pub fn part(&self, part: Part) -> PartTime {
        self.parts.get(part.index()).copied().unwrap_or_default()
    }

    /// Работа кадра, не попавшая ни в одну часть, мс.
    pub fn other_avg_ms(&self) -> f32 {
        (self.work.avg_ms - self.parts.iter().map(|p| p.avg_ms).sum::<f32>()).max(0.0)
    }
}

/// Канал для отчёта сервера: без гарантии доставки, следующий придёт через секунду.
pub struct PerfChannel;

/// Замеры сервера по сети: раз в секунду всем игрокам.
pub fn register(app: &mut App) {
    use lightyear::prelude::*;
    app.add_channel::<PerfChannel>(ChannelSettings {
        mode: ChannelMode::UnorderedUnreliable,
        ..default()
    })
    .add_direction(NetworkDirection::ServerToClient);
    app.register_message::<PerfReport>()
        .add_direction(NetworkDirection::ServerToClient);
}

pub struct PerfPlugin;

impl Plugin for PerfPlugin {
    fn build(&self, app: &mut App) {
        // Память и процессор. У выделенного сервера нет DefaultPlugins.
        if !app.is_plugin_added::<DiagnosticsPlugin>() {
            app.add_plugins(DiagnosticsPlugin);
        }
        if !app.is_plugin_added::<SystemInformationDiagnosticsPlugin>() {
            app.add_plugins(SystemInformationDiagnosticsPlugin);
        }

        app.init_resource::<PerfClock>()
            .init_resource::<PerfReport>()
            .add_systems(
                PreUpdate,
                count_received
                    .after(LinkSystems::Receive)
                    .before(ConnectionSystems::Receive),
            )
            .add_systems(
                PostUpdate,
                count_sent
                    .after(ConnectionSystems::Send)
                    .before(LinkSystems::Send),
            );

        add_mark(app, Mark::FrameBegin, |clock, now| clock.frame_begin(now));
        // Конец кадра и отчёт: тут нужен весь мир (счёт сущностей).
        app.edit_schedule(Mark::FrameEnd, |schedule| {
            schedule.set_executor(SingleThreadedExecutor::new());
        });
        app.add_systems(Mark::FrameEnd, frame_end);
        for part in [Part::Receive, Part::Movement, Part::Physics, Part::Update, Part::Send] {
            add_mark(app, Mark::Begin(part), move |clock, now| clock.begin(part, now));
            add_mark(app, Mark::End(part), move |clock, now| clock.end(part, now));
        }

        let mut order = app.world_mut().resource_mut::<MainScheduleOrder>();
        order.insert_before(First, Mark::FrameBegin);
        order.insert_after(Last, Mark::FrameEnd);
        order.insert_before(PreUpdate, Mark::Begin(Part::Receive));
        order.insert_after(PreUpdate, Mark::End(Part::Receive));
        order.insert_before(Update, Mark::Begin(Part::Update));
        order.insert_after(Update, Mark::End(Part::Update));
        order.insert_before(PostUpdate, Mark::Begin(Part::Send));
        order.insert_after(PostUpdate, Mark::End(Part::Send));
        let mut fixed = app.world_mut().resource_mut::<FixedMainScheduleOrder>();
        fixed.insert_before(FixedUpdate, Mark::Begin(Part::Movement));
        fixed.insert_after(FixedUpdate, Mark::End(Part::Movement));
        fixed.insert_before(FixedPostUpdate, Mark::Begin(Part::Physics));
        fixed.insert_after(FixedPostUpdate, Mark::End(Part::Physics));
    }
}

/// Расписание-метка: записывает время.
#[derive(ScheduleLabel, Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Mark {
    FrameBegin,
    FrameEnd,
    Begin(Part),
    End(Part),
}

fn add_mark(app: &mut App, mark: Mark, f: impl Fn(&mut PerfClock, Instant) + Send + Sync + 'static) {
    app.edit_schedule(mark, |schedule| {
        schedule.set_executor(SingleThreadedExecutor::new());
    });
    app.add_systems(mark, move |mut clock: ResMut<PerfClock>| f(&mut clock, Instant::now()));
}

/// Время частей в текущем кадре и суммы за секунду отчёта.
#[derive(Resource)]
struct PerfClock {
    // --- Текущий кадр ---
    frame_start: Option<Instant>,
    previous_start: Option<Instant>,
    started: [Option<Instant>; PARTS],
    frame: [Duration; PARTS],
    /// Сейчас идёт приём (`PreUpdate`). Тики внутри него = откаты.
    in_receive: bool,
    /// Сколько откатов было внутри текущего приёма.
    nested: Duration,
    /// Движение и физика текущего тика.
    tick: Duration,

    // --- Секунда отчёта ---
    window_start: Instant,
    frames: u32,
    interval_sum: Duration,
    interval_max: Duration,
    work_sum: Duration,
    work_max: Duration,
    sums: [Duration; PARTS],
    maxs: [Duration; PARTS],
    ticks: u32,
    tick_sum: Duration,
    tick_max: Duration,
    sent_bytes: u64,
    received_bytes: u64,
    sent_packets: u64,
    received_packets: u64,
}

impl Default for PerfClock {
    fn default() -> Self {
        Self {
            frame_start: None,
            previous_start: None,
            started: [None; PARTS],
            frame: [Duration::ZERO; PARTS],
            in_receive: false,
            nested: Duration::ZERO,
            tick: Duration::ZERO,
            window_start: Instant::now(),
            frames: 0,
            interval_sum: Duration::ZERO,
            interval_max: Duration::ZERO,
            work_sum: Duration::ZERO,
            work_max: Duration::ZERO,
            sums: [Duration::ZERO; PARTS],
            maxs: [Duration::ZERO; PARTS],
            ticks: 0,
            tick_sum: Duration::ZERO,
            tick_max: Duration::ZERO,
            sent_bytes: 0,
            received_bytes: 0,
            sent_packets: 0,
            received_packets: 0,
        }
    }
}

impl PerfClock {
    fn frame_begin(&mut self, now: Instant) {
        self.previous_start = self.frame_start;
        self.frame_start = Some(now);
        self.frame = [Duration::ZERO; PARTS];
    }

    fn begin(&mut self, part: Part, now: Instant) {
        self.started[part.index()] = Some(now);
        if part == Part::Receive {
            self.in_receive = true;
            self.nested = Duration::ZERO;
        }
    }

    fn end(&mut self, part: Part, now: Instant) {
        let Some(start) = self.started[part.index()].take() else {
            return;
        };
        let spent = now - start;
        match part {
            Part::Movement | Part::Physics if self.in_receive => {
                self.frame[Part::Rollback.index()] += spent;
                self.nested += spent;
            }
            Part::Movement => {
                self.frame[part.index()] += spent;
                self.tick = spent;
            }
            Part::Physics => {
                self.frame[part.index()] += spent;
                let tick = self.tick + spent;
                self.tick = Duration::ZERO;
                self.ticks += 1;
                self.tick_sum += tick;
                self.tick_max = self.tick_max.max(tick);
            }
            Part::Receive => {
                self.frame[part.index()] += spent.saturating_sub(self.nested);
                self.in_receive = false;
            }
            _ => self.frame[part.index()] += spent,
        }
    }
}

fn frame_end(world: &mut World) {
    let now = Instant::now();
    let report = {
        let mut clock = world.resource_mut::<PerfClock>();
        let clock = &mut *clock;
        let Some(start) = clock.frame_start else {
            return;
        };
        let work = now - start;
        clock.frames += 1;
        clock.work_sum += work;
        clock.work_max = clock.work_max.max(work);
        if let Some(previous) = clock.previous_start {
            let interval = start - previous;
            clock.interval_sum += interval;
            clock.interval_max = clock.interval_max.max(interval);
        }
        for i in 0..PARTS {
            clock.sums[i] += clock.frame[i];
            clock.maxs[i] = clock.maxs[i].max(clock.frame[i]);
        }

        let elapsed = now - clock.window_start;
        if elapsed < REPORT_INTERVAL {
            return;
        }
        let secs = elapsed.as_secs_f32();
        let ms = |d: Duration| d.as_secs_f32() * 1000.0;
        let frames = clock.frames.max(1) as f32;
        let ticks = clock.ticks.max(1) as f32;
        let report = PerfReport {
            frames_per_sec: clock.frames as f32 / secs,
            interval_avg_ms: ms(clock.interval_sum) / frames,
            interval_max_ms: ms(clock.interval_max),
            work: PartTime {
                avg_ms: ms(clock.work_sum) / frames,
                max_ms: ms(clock.work_max),
            },
            parts: (0..PARTS)
                .map(|i| PartTime {
                    avg_ms: ms(clock.sums[i]) / frames,
                    max_ms: ms(clock.maxs[i]),
                })
                .collect(),
            ticks_per_sec: clock.ticks as f32 / secs,
            tick_avg_ms: ms(clock.tick_sum) / ticks,
            tick_max_ms: ms(clock.tick_max),
            players: 0,
            zombies: 0,
            entities: 0,
            sent_bytes_per_sec: clock.sent_bytes as f32 / secs,
            received_bytes_per_sec: clock.received_bytes as f32 / secs,
            sent_packets_per_sec: clock.sent_packets as f32 / secs,
            received_packets_per_sec: clock.received_packets as f32 / secs,
            memory_mb: None,
            cpu_percent: None,
        };
        *clock = PerfClock {
            frame_start: clock.frame_start,
            previous_start: clock.previous_start,
            window_start: now,
            ..default()
        };
        report
    };

    let players = world.query_filtered::<(), With<Player>>().iter(world).count();
    // На сервере (и в одиночной игре) считаем тела зомби, у клиента то, что
    // он показывает.
    let bodies = world
        .query_filtered::<(), With<crate::zombie::ZombieBody>>()
        .iter(world)
        .count();
    let zombies = if bodies > 0 {
        bodies
    } else {
        world
            .query_filtered::<(), With<crate::zombie::Zombie>>()
            .iter(world)
            .count()
    };
    let entities = world.query::<()>().iter(world).count();
    let diagnostics = world.resource::<DiagnosticsStore>();
    let value = |path: DiagnosticPath| diagnostics.get(&path).and_then(|d| d.value());
    let memory_mb = value(SystemInformationDiagnosticsPlugin::PROCESS_MEM_USAGE)
        .map(|gib| (gib * 1024.0) as f32);
    let cpu_percent =
        value(SystemInformationDiagnosticsPlugin::PROCESS_CPU_USAGE).map(|p| p as f32);
    world.insert_resource(PerfReport {
        players: players as u32,
        zombies: zombies as u32,
        entities: entities as u32,
        memory_mb,
        cpu_percent,
        ..report
    });
}

/// Считает пришедшие пакеты, пока их ещё не разобрал netcode.
fn count_received(mut links: Query<&mut Link>, mut clock: ResMut<PerfClock>) {
    for mut link in &mut links {
        // Посмотреть очередь можно только вынимая пакеты: вынимаем и
        // кладём обратно в том же порядке.
        for _ in 0..link.recv.len() {
            let Some(payload) = link.recv.pop() else { break };
            clock.received_bytes += payload.len() as u64;
            clock.received_packets += 1;
            link.recv.push_raw(payload);
        }
    }
}

/// Считает уходящие пакеты перед отправкой в сокет.
fn count_sent(mut links: Query<&mut Link>, mut clock: ResMut<PerfClock>) {
    for mut link in &mut links {
        for _ in 0..link.send.len() {
            let Some(payload) = link.send.pop() else { break };
            clock.sent_bytes += payload.len() as u64;
            clock.sent_packets += 1;
            link.send.push(payload);
        }
    }
}
