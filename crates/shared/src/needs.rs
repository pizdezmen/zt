//! Голод, жажда и выносливость игрока.
//!
//! - Выносливость ([`Stamina`]) тратится на бег (Shift) и удары и сама
//!   восстанавливается. Перед шагом движения она говорит ядру, можно ли
//!   бежать и сколько сил на удар ([`MoveLimits`]), после шага тратит то,
//!   что ушло ([`MoveUsed`]). Считается в `FixedUpdate` и у клиента
//!   предсказывается вместе с позицией: иначе бег без сил дёргался бы
//!   откатами.
//! - Сытость и вода ([`Needs`]) убывают со временем только на сервере.
//!   Пополняются едой и водой из рук: клиент шлёт [`Consume`], сервер
//!   проверяет вещь и убирает одну штуку. Хозяину сервер шлёт
//!   [`NeedsStatus`], когда число на полосе поменялось.
//!
//! Все числа ниже подобраны на глаз, их легко поменять.

use bevy::prelude::*;
use lightyear::prelude::*;
use serde::{Deserialize, Serialize};

use crate::injuries::Injuries;
use crate::inventory::ItemDef;
use crate::movement::{MoveLimits, MoveSet, MoveUsed};
use crate::player_health::PlayerHealth;

// ------------------------------------------------------------ выносливость

/// Выносливость в шаге движения (на сервере и у клиента для своего персонажа).
pub fn plugin(app: &mut App) {
    app.add_systems(
        FixedUpdate,
        (
            stamina_limits.in_set(MoveSet::Limits),
            stamina_use.in_set(MoveSet::Apply),
        ),
    );
}

/// Перед шагом: выдохся, бежать нельзя; на удар есть столько, сколько сил.
fn stamina_limits(mut players: Query<(&Stamina, &mut MoveLimits)>) {
    for (stamina, mut limits) in &mut players {
        limits.can_sprint &= stamina.can_sprint();
        limits.effort = stamina.value;
    }
}

/// После шага: бег тратит силы, без бега они копятся; удар забирает свою цену.
fn stamina_use(time: Res<Time>, mut players: Query<(&mut Stamina, &MoveUsed)>) {
    let dt = time.delta_secs();
    for (mut stamina, used) in &mut players {
        if !used.stepped {
            continue;
        }
        stamina.tick(used.sprinted, dt);
        if used.effort > 0.0 {
            stamina.value = (stamina.value - used.effort).max(0.0);
        }
    }
}

/// Полная выносливость.
pub const STAMINA_MAX: f32 = 100.0;
/// Сколько тратит бег в секунду (полной хватает на 10 с).
pub const STAMINA_SPRINT_COST: f32 = 10.0;
/// Сколько восстанавливается в секунду без бега (с нуля до полной за 12,5 с).
pub const STAMINA_REGEN: f32 = 8.0;
/// Выдохся до нуля: бежать снова можно, только когда наберётся столько.
pub const STAMINA_RECOVER: f32 = 25.0;

/// Выносливость персонажа игрока. У зомби её нет, они бегают без устали.
#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Reflect)]
#[require(MoveLimits, MoveUsed)]
pub struct Stamina {
    pub value: f32,
    /// Выдохся: бег запрещён, пока не наберётся [`STAMINA_RECOVER`].
    pub winded: bool,
}

impl Default for Stamina {
    fn default() -> Self {
        Self {
            value: STAMINA_MAX,
            winded: false,
        }
    }
}

impl Stamina {
    /// Хватает ли сил бежать.
    pub fn can_sprint(&self) -> bool {
        !self.winded && self.value > 0.0
    }

    /// Один тик: бежит (`sprinting`) или нет.
    pub fn tick(&mut self, sprinting: bool, dt: f32) {
        if sprinting {
            self.value -= STAMINA_SPRINT_COST * dt;
            if self.value <= 0.0 {
                self.value = 0.0;
                self.winded = true;
            }
        } else {
            self.value = (self.value + STAMINA_REGEN * dt).min(STAMINA_MAX);
            if self.winded && self.value >= STAMINA_RECOVER {
                self.winded = false;
            }
        }
    }
}

// ------------------------------------------------------------ голод и жажда

/// Полная сытость и полная вода.
pub const NEEDS_MAX: f32 = 100.0;
/// Сытость с полной до нуля за 60 минут.
pub const FOOD_PER_SEC: f32 = NEEDS_MAX / (60.0 * 60.0);
/// Вода с полной до нуля за 40 минут.
pub const WATER_PER_SEC: f32 = NEEDS_MAX / (40.0 * 60.0);

/// Сытость и вода персонажа игрока, 0..[`NEEDS_MAX`]. Только на сервере.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct Needs {
    pub food: f32,
    pub water: f32,
}

impl Default for Needs {
    fn default() -> Self {
        Self {
            food: NEEDS_MAX,
            water: NEEDS_MAX,
        }
    }
}

impl Needs {
    /// Убывание за `dt` секунд.
    pub fn tick(&mut self, dt: f32) {
        self.food = (self.food - FOOD_PER_SEC * dt).max(0.0);
        self.water = (self.water - WATER_PER_SEC * dt).max(0.0);
    }

    /// Сытость или вода кончились. Пока ни на что не влияет: урон от голода
    /// подключим, когда у игрока появится здоровье.
    pub fn starving(&self) -> bool {
        self.food <= 0.0 || self.water <= 0.0
    }

    /// Есть ли смысл съесть или выпить эту вещь: она что-то даёт, и то,
    /// что она даёт, не полное.
    pub fn wants(&self, def: &ItemDef) -> bool {
        (def.food > 0.0 && self.food < NEEDS_MAX) || (def.water > 0.0 && self.water < NEEDS_MAX)
    }

    /// Съесть или выпить вещь.
    pub fn consume(&mut self, def: &ItemDef) {
        self.food = (self.food + def.food).clamp(0.0, NEEDS_MAX);
        self.water = (self.water + def.water).clamp(0.0, NEEDS_MAX);
    }

    /// Что показывает полоса (целые числа): шлём хозяину, только когда
    /// они поменялись.
    pub fn status(&self) -> NeedsStatus {
        NeedsStatus {
            food: self.food.ceil() as u8,
            water: self.water.ceil() as u8,
        }
    }
}

/// Вещь можно съесть, выпить или ей полечиться (используется по ЛКМ из рук).
pub fn consumable(def: &ItemDef) -> bool {
    def.food > 0.0 || def.water > 0.0 || def.heal > 0.0 || !def.cures.is_empty()
}

/// Есть ли смысл использовать вещь: она даёт то, чего не хватает (сытость,
/// воду, здоровье) или лечит травму, которая есть.
pub fn worth_using(def: &ItemDef, needs: &Needs, health: Option<&PlayerHealth>, injuries: Option<&Injuries>) -> bool {
    needs.wants(def)
        || (def.heal > 0.0 && health.is_some_and(|h| !h.is_dead() && h.current < h.max))
        || def.cures.iter().any(|&i| injuries.is_some_and(|inj| inj.has(i)))
}

/// Использовать вещь: сытость, вода, здоровье, лечение травм.
pub fn use_item(def: &ItemDef, needs: &mut Needs, health: Option<&mut PlayerHealth>, injuries: Option<&mut Injuries>) {
    needs.consume(def);
    if let Some(h) = health
        && !h.is_dead()
    {
        h.current = (h.current + def.heal).min(h.max);
    }
    if let Some(inj) = injuries {
        for &i in &def.cures {
            inj.cure(i);
        }
    }
}

// ------------------------------------------------------------------ сеть

/// Клиент просит съесть или выпить вещь в руках.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Consume;

/// Сервер хозяину: сытость и вода, целые 0..100.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeedsStatus {
    pub food: u8,
    pub water: u8,
}

/// Свои сытость и вода у клиента: последнее, что прислал сервер.
#[derive(Resource, Default, Debug)]
pub struct MyNeeds(pub Option<NeedsStatus>);

pub fn register(app: &mut App) {
    // Клиент шлёт её по каналу инвентаря: по порядку с перекладываниями,
    // и вещь будет та, что сейчас в руках.
    app.register_message::<Consume>()
        .add_direction(NetworkDirection::ClientToServer);
    app.register_message::<NeedsStatus>()
        .add_direction(NetworkDirection::ServerToClient);
    app.component::<Stamina>().replicate().predict();
    app.component::<Injuries>().replicate().predict();
}

/// Клиент: запоминает присланное сервером.
pub fn receive_status(
    mut receivers: Query<&mut MessageReceiver<NeedsStatus>, With<Client>>,
    mut mine: ResMut<MyNeeds>,
) {
    for mut receiver in &mut receivers {
        for status in receiver.receive() {
            mine.0 = Some(status);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::ItemCatalog;
    use crate::input::PlayerInput;
    use crate::movement::{Gait, MotionState, Player, SimPosition};
    use crate::terrain::{Terrain, TerrainSettings, generate};
    use bevy::time::TimeUpdateStrategy;
    use lightyear::prelude::input::native::ActionState;

    /// Движение с выносливостью и травмами, без остальной игры.
    fn move_app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, crate::physics::WorldPhysicsPlugin))
            .add_plugins((crate::tick::plugin, crate::movement::plugin, plugin, crate::injuries::plugin))
            .insert_resource(Time::<Fixed>::from_hz(crate::TICK_HZ))
            .insert_resource(TimeUpdateStrategy::ManualDuration(crate::TICK_DURATION))
            .insert_resource(Terrain::new(generate(&TerrainSettings::new(31337, 512))));
        app.finish();
        app.cleanup();
        app
    }

    fn sprinter(app: &mut App, extra: impl Bundle) -> Entity {
        let input = PlayerInput {
            move_dir: Vec2::new(0.0, -1.0),
            aim: Some(Vec2::new(0.0, -1.0)),
            sprint: true,
            ..default()
        };
        let y = app.world().resource::<Terrain>().height(10.0, 100.0);
        app.world_mut()
            .spawn((Player, SimPosition(Vec3::new(10.0, y, 100.0)), ActionState(input), extra))
            .id()
    }

    fn gait(app: &App, e: Entity) -> Option<Gait> {
        app.world().get::<MotionState>(e).unwrap().moving.map(|(g, _)| g)
    }

    /// Бег тратит выносливость через шаг движения; выдохся: бежит дальше
    /// без спринта.
    #[test]
    fn sprint_spends_stamina_in_movement() {
        let mut app = move_app();
        let e = sprinter(&mut app, Stamina::default());
        for _ in 0..30 {
            app.update();
        }
        assert_eq!(gait(&app, e), Some(Gait::Sprint));
        let s = *app.world().get::<Stamina>(e).unwrap();
        assert!(s.value < STAMINA_MAX - 5.0, "силы не тратятся: {}", s.value);
        for _ in 0..(11.0 * crate::TICK_HZ) as usize {
            app.update();
        }
        assert!(app.world().get::<Stamina>(e).unwrap().winded);
        assert_eq!(gait(&app, e), Some(Gait::Run));
    }

    /// Со сломанной ногой не бежит, хотя силы есть.
    #[test]
    fn fracture_stops_sprint() {
        let mut app = move_app();
        let mut injuries = Injuries::default();
        injuries.zombie_hit(1.0, 0.0);
        assert!(!injuries.can_sprint());
        let e = sprinter(&mut app, (Stamina::default(), injuries));
        for _ in 0..30 {
            app.update();
        }
        assert_eq!(gait(&app, e), Some(Gait::Run));
        assert_eq!(app.world().get::<Stamina>(e).unwrap().value, STAMINA_MAX);
    }

    #[test]
    fn sprint_runs_out_and_recovers() {
        let mut s = Stamina::default();
        let dt = 1.0 / 30.0;
        let mut ticks = 0;
        while s.can_sprint() {
            s.tick(true, dt);
            ticks += 1;
        }
        // Полной хватает примерно на 10 секунд бега.
        assert!((295..=305).contains(&ticks), "{ticks}");
        assert!(s.winded);
        // Пока не наберётся порог, бежать нельзя.
        for _ in 0..30 {
            s.tick(false, dt);
        }
        assert!(!s.can_sprint());
        for _ in 0..100 {
            s.tick(false, dt);
        }
        assert!(s.can_sprint());
    }

    #[test]
    fn food_and_water_drop_and_refill() {
        let c = ItemCatalog::builtin();
        let water = c.by_key("water").unwrap();
        let food = c.by_key("canned_food").unwrap();
        let mut n = Needs::default();
        assert!(!n.wants(water) && !n.wants(food));
        n.tick(40.0 * 60.0);
        assert_eq!(n.water, 0.0);
        assert!(n.food > 30.0 && n.food < 35.0, "{}", n.food);
        assert!(n.starving());
        assert!(n.wants(water));
        n.consume(water);
        assert_eq!(n.water, water.water);
        n.consume(food);
        assert!(n.food > 60.0);
        assert!(!consumable(c.by_key("nails").unwrap()));
        // Бинт: только когда есть что лечить.
        let bandage = c.by_key("bandage").unwrap();
        let mut health = PlayerHealth::default();
        let mut inj = Injuries::default();
        let full = Needs::default();
        assert!(!worth_using(bandage, &full, Some(&health), Some(&inj)));
        inj.bleeding = true;
        assert!(worth_using(bandage, &full, Some(&health), Some(&inj)));
        let mut n = full;
        use_item(bandage, &mut n, Some(&mut health), Some(&mut inj));
        assert!(!inj.bleeding);
        // Аптечка возвращает здоровье и лечит перелом.
        let medkit = c.by_key("medkit").unwrap();
        health.current = 30.0;
        inj.fracture = true;
        use_item(medkit, &mut n, Some(&mut health), Some(&mut inj));
        assert!(health.current > 30.0 && !inj.fracture);
    }
}
