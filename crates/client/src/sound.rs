//! Звук: выстрелы, перезарядка, попадания, шаги, зомби, машина и меню.
//!
//! Другие части клиента просят звук сообщением [`PlaySfx`] (точка в мире или
//! без точки для интерфейса), остальное этот модуль слушает сам: шаги по
//! движению персонажей, двигатель по водителю в машине, смерть зомби по
//! появлению трупа, замах зомби по его состоянию, удар по игроку по
//! убыванию здоровья, щелчок по нажатию кнопки меню. От сервера приходит
//! только то, что иначе не узнать ([`SoundAt`], например чужая перезарядка).
//!
//! 3D-звук: слушает камера ([`SpatialListener`]), звук слева слышен левее.
//! Громкость падает с расстоянием как `(ref / d)²`, где `ref` у каждого
//! звука свой (ближе `ref` звук звучит в полную силу), а дальше `max` звук
//! не играется вовсе. Общая громкость из настроек (`GlobalVolume`, см.
//! `settings.rs`) действует на всё, в том числе на уже играющий двигатель.
//!
//! Файлы лежат в `assets/sounds`, откуда они и под какой лицензией, см.
//! `assets/sounds/SOURCES.md`.

use bevy::audio::{
    AudioSinkPlayback, GlobalVolume, SpatialAudioSink, SpatialListener, SpatialScale, Volume,
};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use lightyear::prelude::{Client, MessageReceiver};
use shared::player_health::PlayerHealth;
use shared::seat::Seated;
use shared::sound::{SoundAt, SoundKind};
use shared::vehicle::{Vehicle, VehicleState};
use shared::zombie::{Rng, Zombie, ZombieId};
use shared::{Gait, MotionState, Player, Stance};

use crate::camera::GameCamera;
use crate::net::GameState;
use crate::zombie_net::Corpse;

/// Сколько разовых звуков может играть одновременно. Лишние не играются.
const MAX_VOICES: usize = 48;
/// Расстояние между ушами слушателя, м (только для стороны звука).
const EAR_GAP: f32 = 0.4;
/// Дальше этого от слушателя выстрел звучит «издалека», м.
const SHOT_FAR: f32 = 60.0;
/// Зомби рычат, если ближе этого к слушателю, м.
const GROAN_RANGE: f32 = 30.0;
/// В среднем раз во столько секунд рычит каждый зомби рядом.
const GROAN_EVERY: f32 = 9.0;
/// Больше стольких рыков одновременно не бывает.
const MAX_GROANS: usize = 4;

pub struct SoundPlugin;

impl Plugin for SoundPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<PlaySfx>()
            .init_resource::<SoundRng>()
            .add_systems(Startup, load_sounds)
            .add_systems(
                Update,
                (
                    attach_listener,
                    click_buttons,
                    (
                        receive_sounds,
                        footsteps,
                        player_hurt,
                        zombie_deaths,
                        zombie_attacks,
                        zombie_groans,
                        engines,
                    )
                        .run_if(in_state(GameState::InGame)),
                    play_requested,
                )
                    .chain(),
            )
            .add_systems(OnEnter(GameState::Menu), stop_world_sounds);
    }
}

/// Какой звук.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Sfx {
    Shot,
    Reload,
    DryFire,
    HitFlesh,
    HitGround,
    Step,
    ZombieGroan,
    ZombieDeath,
    EngineStart,
    EngineStop,
    Click,
}

impl Sfx {
    /// Громкость вблизи, на каком расстоянии звук ещё в полную силу и
    /// дальше какого не слышен, м.
    fn falloff(self) -> (f32, f32, f32) {
        match self {
            Sfx::Shot => (1.0, 20.0, 500.0),
            Sfx::Reload => (0.7, 4.0, 40.0),
            Sfx::DryFire => (0.6, 4.0, 20.0),
            Sfx::HitFlesh => (0.8, 5.0, 50.0),
            Sfx::HitGround => (0.5, 5.0, 50.0),
            Sfx::Step => (0.45, 4.0, 30.0),
            Sfx::ZombieGroan => (0.7, 5.0, 40.0),
            Sfx::ZombieDeath => (0.9, 6.0, 50.0),
            Sfx::EngineStart | Sfx::EngineStop => (0.8, 8.0, 80.0),
            Sfx::Click => (0.5, 1.0, 1.0),
        }
    }
}

/// Просьба сыграть звук. `at` = точка в мире, `None` = без места (меню).
/// `volume` умножается на обычную громкость звука.
#[derive(Message, Clone, Copy, Debug)]
pub struct PlaySfx {
    pub sfx: Sfx,
    pub at: Option<Vec3>,
    pub volume: f32,
}

impl PlaySfx {
    pub fn at(sfx: Sfx, at: Vec3) -> Self {
        Self {
            sfx,
            at: Some(at),
            volume: 1.0,
        }
    }

    pub fn ui(sfx: Sfx) -> Self {
        Self {
            sfx,
            at: None,
            volume: 1.0,
        }
    }

    fn louder(mut self, k: f32) -> Self {
        self.volume *= k;
        self
    }
}

/// Загруженные звуки: у каждого несколько вариантов, берётся случайный.
#[derive(Resource)]
struct Sounds {
    clips: HashMap<Sfx, Vec<Handle<AudioSource>>>,
    shot_far: Handle<AudioSource>,
    engine_loop: Handle<AudioSource>,
}

#[derive(Resource)]
struct SoundRng(Rng);

impl Default for SoundRng {
    fn default() -> Self {
        Self(Rng(0x5eed_50d0))
    }
}

impl SoundRng {
    fn pick<'a, T>(&mut self, list: &'a [T]) -> Option<&'a T> {
        if list.is_empty() {
            return None;
        }
        let i = ((self.0.unit() * list.len() as f32) as usize).min(list.len() - 1);
        list.get(i)
    }

    /// Чуть разная высота, чтобы одинаковые звуки не звучали как один.
    fn pitch(&mut self, spread: f32) -> f32 {
        1.0 + (self.0.unit() * 2.0 - 1.0) * spread
    }
}

/// Разовый звук в мире (пропадает, когда доиграл).
#[derive(Component)]
struct OneShot;

fn load_sounds(mut commands: Commands, assets: Res<AssetServer>) {
    let many = |prefix: &str, count: usize| -> Vec<Handle<AudioSource>> {
        (1..=count)
            .map(|i| assets.load(format!("sounds/{prefix}_{i}.ogg")))
            .collect()
    };
    let one = |path: &str| vec![assets.load(format!("sounds/{path}.ogg"))];
    let clips = HashMap::from_iter([
        (Sfx::Shot, many("weapon/pistol_shot", 2)),
        (Sfx::Reload, one("weapon/pistol_reload")),
        (Sfx::DryFire, one("weapon/dry_fire")),
        (Sfx::HitFlesh, many("impact/flesh", 2)),
        (Sfx::HitGround, one("impact/ground")),
        (Sfx::Step, many("steps/step", 6)),
        (Sfx::ZombieGroan, many("zombie/groan", 10)),
        // Смерть: те же голоса, но ниже и громче (см. `zombie_deaths`).
        (Sfx::ZombieDeath, many("zombie/groan", 10)),
        (Sfx::EngineStart, one("car/engine_start")),
        (Sfx::EngineStop, one("car/engine_stop")),
        (Sfx::Click, one("ui/click")),
    ]);
    commands.insert_resource(Sounds {
        clips,
        shot_far: assets.load("sounds/weapon/pistol_shot_far.ogg"),
        engine_loop: assets.load("sounds/car/engine_loop.ogg"),
    });
}

/// Слушает камера.
fn attach_listener(
    cameras: Query<Entity, (With<GameCamera>, Without<SpatialListener>)>,
    mut commands: Commands,
) {
    for camera in &cameras {
        commands.entity(camera).insert(SpatialListener::new(EAR_GAP));
    }
}

/// Играет всё, что попросили за кадр.
fn play_requested(
    mut requests: MessageReader<PlaySfx>,
    sounds: Option<Res<Sounds>>,
    listener: Option<Single<&GlobalTransform, With<SpatialListener>>>,
    playing: Query<(), With<OneShot>>,
    mut rng: ResMut<SoundRng>,
    mut commands: Commands,
) {
    let Some(sounds) = sounds else {
        requests.clear();
        return;
    };
    let ear = listener.map(|l| l.translation());
    let mut voices = playing.iter().count();
    for request in requests.read() {
        if voices >= MAX_VOICES {
            break;
        }
        let (base, reference, max) = request.sfx.falloff();
        let base = base * request.volume;
        let Some(at) = request.at else {
            // Без места: просто звук.
            let Some(clip) = rng.pick(&sounds.clips[&request.sfx]).cloned() else {
                continue;
            };
            commands.spawn((
                Name::new("Sound"),
                AudioPlayer::new(clip),
                PlaybackSettings::DESPAWN.with_volume(Volume::Linear(base)),
            ));
            continue;
        };
        let Some(ear) = ear else { continue };
        let d = at.distance(ear);
        if d > max {
            continue;
        }
        let clip = if request.sfx == Sfx::Shot && d > SHOT_FAR {
            sounds.shot_far.clone()
        } else {
            let Some(clip) = rng.pick(&sounds.clips[&request.sfx]).cloned() else {
                continue;
            };
            clip
        };
        let mut speed = rng.pitch(0.06);
        if request.sfx == Sfx::ZombieDeath {
            speed *= 0.8;
        }
        let mut settings = PlaybackSettings::DESPAWN.with_volume(Volume::Linear(base));
        settings.spatial = true;
        settings.spatial_scale = Some(SpatialScale::new(1.0 / reference));
        settings.speed = speed;
        commands.spawn((
            Name::new("Sound"),
            OneShot,
            AudioPlayer::new(clip),
            settings,
            Transform::from_translation(at),
        ));
        voices += 1;
    }
}

/// Вышли в меню: глушим звуки мира.
fn stop_world_sounds(
    sounds: Query<Entity, Or<(With<OneShot>, With<EngineSound>)>>,
    mut commands: Commands,
) {
    for entity in &sounds {
        commands.entity(entity).despawn();
    }
}

/// Щелчок на нажатие любой кнопки интерфейса.
#[allow(deprecated)] // Interaction в Bevy 0.20 помечен устаревшим.
fn click_buttons(
    buttons: Query<&Interaction, Changed<Interaction>>,
    mut out: MessageWriter<PlaySfx>,
) {
    if buttons.iter().any(|i| *i == Interaction::Pressed) {
        out.write(PlaySfx::ui(Sfx::Click));
    }
}

/// Звуки, о которых сообщил сервер.
fn receive_sounds(
    mut receivers: Query<&mut MessageReceiver<SoundAt>, With<Client>>,
    mut out: MessageWriter<PlaySfx>,
) {
    for mut receiver in &mut receivers {
        for sound in receiver.receive() {
            let sfx = match sound.kind {
                SoundKind::Reload => Sfx::Reload,
            };
            out.write(PlaySfx::at(sfx, sound.at));
        }
    }
}

// ------------------------------------------------------------------ шаги

/// Сколько персонаж прошёл с прошлого шага.
#[derive(Component, Default)]
struct Stride {
    last: Option<Vec3>,
    walked: f32,
}

/// Длина шага (м) и громкость при такой походке.
fn stride(state: &MotionState) -> (f32, f32) {
    let (length, loud) = match state.moving.map(|(g, _)| g) {
        Some(Gait::Walk) | None => (0.75, 0.6),
        Some(Gait::Run) => (1.0, 0.85),
        Some(Gait::Sprint) => (1.25, 1.0),
    };
    match state.stance {
        Stance::Standing => (length, loud),
        Stance::Crouching => (length * 0.8, loud * 0.35),
        Stance::Prone => (length * 0.6, loud * 0.2),
    }
}

/// Шаги всех игроков: звук каждые полметра-метр пройденного по земле.
fn footsteps(
    mut players: Query<
        (Entity, &GlobalTransform, &MotionState, Has<Seated>, Option<&mut Stride>),
        With<Player>,
    >,
    mut out: MessageWriter<PlaySfx>,
    mut commands: Commands,
) {
    for (entity, tf, state, seated, stride_state) in &mut players {
        let Some(mut s) = stride_state else {
            commands.entity(entity).insert(Stride::default());
            continue;
        };
        let here = tf.translation();
        let last = s.last.replace(here);
        if seated || state.air_time > 0.0 || state.moving.is_none() {
            s.walked = 0.0;
            continue;
        }
        let Some(last) = last else { continue };
        let moved = (here - last).xz().length();
        // Телепорт или вылез из машины: не шаг.
        if moved > 3.0 {
            continue;
        }
        s.walked += moved;
        let (length, loud) = stride(state);
        if s.walked >= length {
            s.walked -= length;
            out.write(PlaySfx::at(Sfx::Step, here).louder(loud));
        }
    }
}

// ------------------------------------------------------------------ зомби

/// Здоровье игрока на прошлом кадре: упало = по нему попали.
#[derive(Component)]
struct LastHealth(f32);

/// Игрока ударили: звук удара по телу.
fn player_hurt(
    mut players: Query<(Entity, &GlobalTransform, &PlayerHealth, Option<&mut LastHealth>), With<Player>>,
    mut out: MessageWriter<PlaySfx>,
    mut commands: Commands,
) {
    for (entity, tf, health, last) in &mut players {
        let Some(mut last) = last else {
            commands.entity(entity).insert(LastHealth(health.current));
            continue;
        };
        if health.current < last.0 {
            out.write(PlaySfx::at(Sfx::HitFlesh, tf.translation() + Vec3::Y * 1.3));
        }
        last.0 = health.current;
    }
}

/// Зомби бил на прошлом кадре.
#[derive(Component)]
struct WasAttacking(bool);

/// Зомби замахнулся: рычит.
fn zombie_attacks(
    mut zombies: Query<(Entity, &Zombie, Option<&mut WasAttacking>), (With<ZombieId>, Without<Corpse>)>,
    mut out: MessageWriter<PlaySfx>,
    mut commands: Commands,
) {
    for (entity, zombie, was) in &mut zombies {
        let Some(mut was) = was else {
            commands.entity(entity).insert(WasAttacking(zombie.attacking));
            continue;
        };
        if zombie.attacking && !was.0 {
            out.write(PlaySfx::at(Sfx::ZombieGroan, zombie.position + Vec3::Y * 1.6).louder(1.3));
        }
        was.0 = zombie.attacking;
    }
}

/// Убитый зомби вскрикивает.
fn zombie_deaths(
    corpses: Query<&GlobalTransform, Added<Corpse>>,
    mut out: MessageWriter<PlaySfx>,
) {
    for tf in &corpses {
        out.write(PlaySfx::at(Sfx::ZombieDeath, tf.translation() + Vec3::Y * 1.5));
    }
}

/// Живые зомби рядом время от времени рычат.
fn zombie_groans(
    time: Res<Time>,
    zombies: Query<&GlobalTransform, (With<ZombieId>, Without<Corpse>)>,
    listener: Option<Single<&GlobalTransform, With<SpatialListener>>>,
    mut rng: ResMut<SoundRng>,
    mut groaning: Local<Vec<f32>>,
    mut out: MessageWriter<PlaySfx>,
) {
    let Some(ear) = listener.map(|l| l.translation()) else {
        return;
    };
    let dt = time.delta_secs();
    // Сколько рыков ещё звучит (по их обычной длине, ~1 с).
    groaning.retain_mut(|left| {
        *left -= dt;
        *left > 0.0
    });
    let chance = dt / GROAN_EVERY;
    for tf in &zombies {
        if groaning.len() >= MAX_GROANS {
            break;
        }
        let at = tf.translation();
        if at.distance_squared(ear) > GROAN_RANGE * GROAN_RANGE {
            continue;
        }
        if rng.0.unit() < chance {
            groaning.push(1.2);
            out.write(PlaySfx::at(Sfx::ZombieGroan, at + Vec3::Y * 1.6));
        }
    }
}

// ------------------------------------------------------------------ машина

/// Двигатель машины: звук на кузове, пока за рулём кто-то есть.
#[derive(Component)]
struct EngineSound {
    car: Entity,
}

/// Высота звука двигателя на месте и прибавка на каждый м/с.
const ENGINE_IDLE_PITCH: f32 = 0.8;
const ENGINE_PITCH_PER_MS: f32 = 0.04;
const ENGINE_MAX_PITCH: f32 = 2.0;
/// Громкость двигателя на месте и прибавка на каждый м/с.
const ENGINE_IDLE_VOLUME: f32 = 0.45;
const ENGINE_VOLUME_PER_MS: f32 = 0.02;
const ENGINE_REF: f32 = 8.0;

#[allow(clippy::type_complexity)]
fn engines(
    cars: Query<(Entity, &GlobalTransform, &VehicleState), With<Vehicle>>,
    seated: Query<&Seated>,
    mut engines: Query<(Entity, &EngineSound, &mut Transform, Option<&mut SpatialAudioSink>)>,
    sounds: Option<Res<Sounds>>,
    global: Res<GlobalVolume>,
    mut out: MessageWriter<PlaySfx>,
    mut commands: Commands,
) {
    let Some(sounds) = sounds else { return };
    let driven: Vec<Entity> = seated
        .iter()
        .filter(|s| s.is_driver())
        .map(|s| s.vehicle)
        .collect();
    // Заглохли: водитель вышел или машины больше нет.
    for (entity, engine, ..) in &engines {
        if !driven.contains(&engine.car) || !cars.contains(engine.car) {
            if let Ok((_, tf, _)) = cars.get(engine.car) {
                out.write(PlaySfx::at(Sfx::EngineStop, tf.translation()));
            }
            commands.entity(entity).despawn();
        }
    }
    for (car, tf, state) in &cars {
        let running = engines.iter().find(|e| e.1.car == car).map(|e| e.0);
        if !driven.contains(&car) {
            continue;
        }
        let Some(sound) = running else {
            // Завёлся.
            out.write(PlaySfx::at(Sfx::EngineStart, tf.translation()));
            let mut settings = PlaybackSettings::LOOP
                .with_volume(Volume::Linear(ENGINE_IDLE_VOLUME));
            settings.spatial = true;
            settings.spatial_scale = Some(SpatialScale::new(1.0 / ENGINE_REF));
            settings.speed = ENGINE_IDLE_PITCH;
            commands.spawn((
                Name::new("EngineSound"),
                EngineSound { car },
                AudioPlayer::new(sounds.engine_loop.clone()),
                settings,
                Transform::from_translation(tf.translation()),
            ));
            continue;
        };
        let Ok((_, _, mut at, sink)) = engines.get_mut(sound) else {
            continue;
        };
        at.translation = tf.translation();
        // Выше и громче с разгоном.
        let speed = state.linear.length();
        let pitch = (ENGINE_IDLE_PITCH + speed * ENGINE_PITCH_PER_MS).min(ENGINE_MAX_PITCH);
        let volume = (ENGINE_IDLE_VOLUME + speed * ENGINE_VOLUME_PER_MS).min(1.0);
        if let Some(mut sink) = sink {
            sink.set_speed(pitch);
            sink.set_volume(Volume::Linear(volume) * global.volume);
        }
    }
}
