//! Сохранение мира на диск: игроки, машины и изменения мира по кускам.
//!
//! ```text
//! saves/<мир>/
//!   world.ron, terrain.bin, plan.bin   сгенерированный мир, см. [`crate::world`]
//!   players/<кто>.ron                  игрок: инвентарь и где стоит
//!   vehicles.ron                       машины: где стоят и куда повёрнуты
//!   changes/<x>_<z>.ron                что поменялось в мире, кусками 512 м,
//!                                      см. [`crate::changes`]
//! ```
//!
//! Кто сохраняется под каким именем, см. [`SaveKey`]. Всё сохраняется раз в
//! минуту и при закрытии программы, игрок ещё и когда уходит, а при выходе
//! в меню своя игра зовёт [`save_all`].
//!
//! Без ресурса [`SaveDir`] сервер ничего не пишет и не читает (так работают
//! тесты).

use std::path::{Path, PathBuf};

use avian3d::prelude::SpatialQuery;
use bevy::prelude::*;
use lightyear::prelude::*;
use serde::{Deserialize, Serialize};
use shared::injuries::Injuries;
use shared::inventory::Inventory;
use shared::needs::{NEEDS_MAX, Needs};
use shared::player_health::PlayerHealth;
use shared::seat::Seated;
use shared::terrain::Terrain;
use shared::vehicle::{self, Vehicle, VehicleKind, VehicleState, VehicleWear};
use shared::{Facing, Player, SimPosition};

use crate::changes::WorldChanges;
use crate::world_cars::WorldCar;

/// Как часто сохранять всё, секунд.
pub const AUTOSAVE_SECS: f32 = 60.0;

/// Папка мира, куда сохраняется всё, что в нём меняется.
#[derive(Resource, Clone, Debug)]
pub struct SaveDir(pub PathBuf);

impl SaveDir {
    pub fn for_world(name: &str) -> Self {
        Self(crate::world::world_dir(name))
    }

    pub fn players(&self) -> PathBuf {
        self.0.join("players")
    }

    pub fn vehicles(&self) -> PathBuf {
        self.0.join("vehicles.ron")
    }

    pub fn changes(&self) -> PathBuf {
        self.0.join("changes")
    }
}

/// Мир загружен: с этого момента всё, что в нём меняется, сохраняется в его
/// папку. Вызывать вместе с [`crate::insert_terrain`].
pub fn insert_saves(world: &mut World, name: &str) {
    let dir = SaveDir::for_world(name);
    world.insert_resource(WorldChanges::on_disk(dir.changes()));
    world.insert_resource(Vehicles::load(&dir.vehicles()));
    world.insert_resource(dir);
}

/// Своя игра закрывается или выходит в меню: сохранить всё, пока персонажи и
/// машины ещё на месте, и забыть папку мира.
pub fn save_all(world: &mut World) {
    if world.contains_resource::<SaveDir>() {
        let _ = world.run_system_cached(save_everything);
    }
    world.remove_resource::<SaveDir>();
    world.remove_resource::<WorldChanges>();
    world.remove_resource::<Vehicles>();
}

pub struct SavesPlugin;

impl Plugin for SavesPlugin {
    fn build(&self, app: &mut App) {
        app.add_observer(save_on_leave).add_systems(
            Last,
            save_everything.run_if(save_due),
        );
    }
}

/// Пора сохранять: прошла минута или программу закрывают.
fn save_due(time: Res<Time>, mut since: Local<f32>, mut exit: MessageReader<AppExit>) -> bool {
    *since += time.delta_secs();
    let closing = exit.read().next().is_some();
    if closing || *since >= AUTOSAVE_SECS {
        *since = 0.0;
        return true;
    }
    false
}

fn save_everything(
    dir: Option<Res<SaveDir>>,
    changes: Option<ResMut<WorldChanges>>,
    players: Query<PlayerToSave, With<Player>>,
    vehicles: Query<(&Vehicle, &VehicleState)>,
    parked: Query<(&Vehicle, &VehicleState, Option<&VehicleWear>), Without<WorldCar>>,
    spatial: SpatialQuery,
    terrain: Option<Res<Terrain>>,
) {
    let Some(dir) = dir else { return };
    for p in &players {
        save_one(&dir, &p, &vehicles, &spatial, terrain.as_deref());
    }
    // Машин нет, только пока они не поставлены (никто ещё не подключился):
    // тогда сохранённые не трогаем. Нетронутые машины мира не пишутся: они
    // каждый раз встают на свои места сами (см. [`crate::world_cars`]).
    let cars = Vehicles(
        parked
            .iter()
            .map(|(car, state, wear)| ParkedVehicle::of(car, state, wear.copied()))
            .collect(),
    );
    if !cars.0.is_empty()
        && let Err(e) = cars.save(&dir.vehicles())
    {
        error!("Не удалось сохранить машины: {e}");
    }
    if let Some(mut changes) = changes
        && let Err(e) = changes.save()
    {
        error!("Не удалось сохранить изменения мира: {e}");
    }
}

// ---------------------------------------------------------------- игроки

/// Под каким именем сохраняется игрок. `None`: не сохраняется.
#[derive(Component, Clone, Debug, PartialEq, Eq)]
pub struct SaveKey(pub Option<String>);

impl SaveKey {
    /// - в своей игре хозяин мира = `host`;
    /// - друг через Steam = `steam_<Steam ID>`;
    /// - вход по IP без Steam пока не сохраняется (выделенный сервер тоже
    ///   переведём на Steam, тогда у всех будет Steam ID).
    pub fn of(peer: PeerId, is_host: bool) -> Self {
        if is_host {
            return Self(Some("host".into()));
        }
        Self(match peer {
            PeerId::Steam(id) => Some(format!("steam_{id}")),
            _ => None,
        })
    }
}

/// Файл игрока `players/<кто>.ron`.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct PlayerSave {
    pub inventory: Inventory,
    /// Где стоял, когда сохранялся. `None`: у места появления (новый игрок
    /// или файл из версии, которая место не сохраняла).
    #[serde(default)]
    pub place: Option<PlayerPlace>,
    /// Здоровье, сытость, вода и травмы. `None`: всё полное (новый игрок или
    /// файл из версии без них).
    #[serde(default)]
    pub vitals: Option<SavedVitals>,
}

/// Здоровье, сытость, вода и травмы в файле игрока. Выносливость не
/// сохраняется: она восстанавливается за секунды.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct SavedVitals {
    pub health: f32,
    pub food: f32,
    pub water: f32,
    #[serde(default)]
    pub injuries: Injuries,
}

impl Default for SavedVitals {
    fn default() -> Self {
        Self::of(&PlayerHealth::default(), &Needs::default(), &Injuries::default())
    }
}

impl SavedVitals {
    pub fn of(health: &PlayerHealth, needs: &Needs, injuries: &Injuries) -> Self {
        Self {
            health: health.current,
            food: needs.food,
            water: needs.water,
            injuries: *injuries,
        }
    }

    /// Здоровье при входе. Сохранился мёртвым (так не бывает, но вдруг):
    /// входит с полным.
    pub fn health(&self) -> PlayerHealth {
        let mut h = PlayerHealth::default();
        if self.health > 0.0 {
            h.current = self.health.min(h.max);
        }
        h
    }

    pub fn needs(&self) -> Needs {
        Needs {
            food: self.food.clamp(0.0, NEEDS_MAX),
            water: self.water.clamp(0.0, NEEDS_MAX),
        }
    }
}

/// Где стоит игрок: ноги и куда смотрит.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct PlayerPlace {
    pub position: Vec3,
    pub facing: Vec2,
}

fn file(dir: &Path, key: &str) -> PathBuf {
    dir.join(format!("{key}.ron"))
}

/// Сохранённый игрок для нового персонажа. Без папки или имени: новый.
pub fn starting_player(dir: Option<&SaveDir>, key: &SaveKey) -> PlayerSave {
    match (dir, &key.0) {
        (Some(dir), Some(key)) => load_player(&dir.players(), key),
        _ => PlayerSave::default(),
    }
}

/// Загрузить игрока. Нет файла: новый игрок. Файл битый: тоже новый,
/// а битый файл откладывается в сторону (`.broken`), чтобы его не затёрло.
/// Файл из прошлой версии (только инвентарь) читается: место не сохранено.
pub fn load_player(dir: &Path, key: &str) -> PlayerSave {
    let path = file(dir, key);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return PlayerSave::default();
    };
    if let Ok(save) = ron::from_str::<PlayerSave>(&text) {
        return save;
    }
    match ron::from_str::<Inventory>(&text) {
        Ok(inventory) => PlayerSave {
            inventory,
            ..default()
        },
        Err(e) => {
            error!("Не читается {}: {e}. Игрок начнёт заново.", path.display());
            set_aside(&path);
            PlayerSave::default()
        }
    }
}

pub fn save_player(dir: &Path, key: &str, save: &PlayerSave) -> std::io::Result<()> {
    write_ron(&file(dir, key), save)
}

type PlayerToSave<'a> = (
    &'a Inventory,
    &'a SaveKey,
    &'a SimPosition,
    &'a Facing,
    Option<&'a Seated>,
    (Option<&'a PlayerHealth>, Option<&'a Needs>, Option<&'a Injuries>),
);

fn save_one(
    dir: &SaveDir,
    (inv, key, position, facing, seated, (health, needs, injuries)): &PlayerToSave,
    vehicles: &Query<(&Vehicle, &VehicleState)>,
    spatial: &SpatialQuery,
    terrain: Option<&Terrain>,
) {
    let Some(key) = &key.0 else { return };
    // Сидит в машине: сохраняем место рядом с ней, где он встал бы, выйдя.
    let place = match seated.and_then(|s| vehicles.get(s.vehicle).ok().map(|v| (s, v))) {
        Some((s, (car, v))) => vehicle::exit_spot(car.spec(), v, s.seat, spatial, terrain),
        None => position.0,
    };
    let save = PlayerSave {
        inventory: (*inv).clone(),
        place: Some(PlayerPlace {
            position: place,
            facing: facing.0,
        }),
        vitals: match (health, needs) {
            (Some(h), Some(n)) => Some(SavedVitals::of(h, n, &injuries.copied().unwrap_or_default())),
            _ => None,
        },
    };
    if let Err(e) = save_player(&dir.players(), key, &save) {
        error!("Не удалось сохранить игрока {key}: {e}");
    }
}

/// Игрок ушёл (персонаж удаляется): сохраняем.
fn save_on_leave(
    trigger: On<Remove<Inventory>>,
    players: Query<PlayerToSave, With<Player>>,
    vehicles: Query<(&Vehicle, &VehicleState)>,
    spatial: SpatialQuery,
    terrain: Option<Res<Terrain>>,
    dir: Option<Res<SaveDir>>,
) {
    if let (Some(dir), Ok(p)) = (dir, players.get(trigger.entity)) {
        save_one(&dir, &p, &vehicles, &spatial, terrain.as_deref());
    }
}

// ---------------------------------------------------------------- машины

/// Машина в файле: какого она вида, где стоит центр кузова и куда она
/// повёрнута. В старых сохранениях вида нет: там легковая.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct ParkedVehicle {
    #[serde(default)]
    pub kind: VehicleKind,
    pub position: Vec3,
    pub rotation: Quat,
    /// Топливо и прочность. В старых сохранениях нет: полный бак, целая.
    #[serde(default)]
    pub wear: Option<VehicleWear>,
}

impl ParkedVehicle {
    fn of(vehicle: &Vehicle, state: &VehicleState, wear: Option<VehicleWear>) -> Self {
        Self {
            kind: vehicle.kind,
            position: state.position,
            rotation: state.rotation,
            wear,
        }
    }
}

/// Машины из `vehicles.ron`. Пусто: мир ещё не сохранялся, первая машина
/// ставится на обычное место.
#[derive(Resource, Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Vehicles(pub Vec<ParkedVehicle>);

impl Vehicles {
    pub fn load(path: &Path) -> Self {
        read_ron(path).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        write_ron(path, self)
    }
}

// ---------------------------------------------------------------- файлы

/// Прочитать RON. Нет файла: `None`. Файл битый: тоже `None`, а сам файл
/// откладывается в сторону (`.broken`), чтобы следующее сохранение его не
/// затёрло.
pub fn read_ron<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let text = std::fs::read_to_string(path).ok()?;
    match ron::from_str(&text) {
        Ok(value) => Some(value),
        Err(e) => {
            error!("Не читается {}: {e}. Файл отложен в сторону.", path.display());
            set_aside(path);
            None
        }
    }
}

fn set_aside(path: &Path) {
    let mut broken = path.as_os_str().to_owned();
    broken.push(".broken");
    let _ = std::fs::rename(path, broken);
}

/// Записать RON: сначала во временный файл, потом переименование, чтобы
/// при падении посреди записи старый файл остался целым.
pub fn write_ron<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = ron::ser::to_string_pretty(value, ron::ser::PrettyConfig::default())
        .map_err(std::io::Error::other)?;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::inventory::{Bags, EquipSlot, ItemCatalog, ItemStack};

    pub(crate) fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zt-saves-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn who_is_saved() {
        assert_eq!(SaveKey::of(PeerId::Local(0), true).0.as_deref(), Some("host"));
        assert_eq!(SaveKey::of(PeerId::Steam(76561198), false).0.as_deref(), Some("steam_76561198"));
        assert_eq!(SaveKey::of(PeerId::Netcode(42), false).0, None);
    }

    #[test]
    fn save_and_load_player() {
        let c = ItemCatalog::builtin();
        let dir = temp_dir("player");
        let mut inv = Inventory::default();
        inv.equipment[EquipSlot::Back.index()] = Some(ItemStack::new(c.by_key("backpack_small").unwrap(), 1));
        Bags::new(&mut inv, None).add(&c, c.by_key("bandage").unwrap().id, 7).unwrap();
        let save = PlayerSave {
            inventory: inv,
            place: Some(PlayerPlace {
                position: Vec3::new(120.5, 51.25, -33.0),
                facing: Vec2::new(0.6, -0.8),
            }),
            vitals: Some(SavedVitals {
                health: 42.5,
                food: 12.0,
                water: 0.0,
                injuries: Injuries {
                    bleeding: true,
                    fracture: false,
                },
            }),
        };
        save_player(&dir, "steam_1", &save).unwrap();
        assert_eq!(load_player(&dir, "steam_1"), save);
        // Кого нет, тот начинает заново.
        assert_eq!(load_player(&dir, "steam_2"), PlayerSave::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_file_with_inventory_only() {
        let c = ItemCatalog::builtin();
        let dir = temp_dir("old");
        let mut inv = Inventory::default();
        inv.hotbar[2] = Some(ItemStack::new(c.by_key("water").unwrap(), 2));
        // Так файл игрока выглядел до сохранения места.
        write_ron(&dir.join("host.ron"), &inv).unwrap();
        assert_eq!(
            load_player(&dir, "host"),
            PlayerSave {
                inventory: inv,
                place: None,
                vitals: None,
            }
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_without_vitals_starts_full() {
        let dir = temp_dir("novitals");
        // Так файл выглядел до сохранения здоровья: инвентарь и место.
        #[derive(Serialize)]
        struct OldSave {
            inventory: Inventory,
            place: Option<PlayerPlace>,
        }
        let old = OldSave {
            inventory: Inventory::default(),
            place: Some(PlayerPlace {
                position: Vec3::new(1.0, 2.0, 3.0),
                facing: Vec2::X,
            }),
        };
        write_ron(&dir.join("host.ron"), &old).unwrap();
        let save = load_player(&dir, "host");
        assert!(save.place.is_some());
        let v = save.vitals.unwrap_or_default();
        assert_eq!(v.health(), PlayerHealth::default());
        assert_eq!(v.needs(), Needs::default());
        assert_eq!(v.injuries, Injuries::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn broken_file_is_kept_aside() {
        let dir = temp_dir("broken");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("host.ron"), "не ron").unwrap();
        assert_eq!(load_player(&dir, "host"), PlayerSave::default());
        assert!(dir.join("host.ron.broken").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn vehicles_file() {
        let dir = temp_dir("vehicles");
        let path = dir.join("vehicles.ron");
        assert_eq!(Vehicles::load(&path), Vehicles::default());
        let cars = Vehicles(vec![ParkedVehicle {
            kind: VehicleKind::Ambulance,
            position: Vec3::new(10.0, 52.4, -8.0),
            rotation: Quat::from_rotation_y(-1.2),
            wear: Some(VehicleWear { fuel: 12.5, condition: 80.0 }),
        }]);
        cars.save(&path).unwrap();
        assert_eq!(Vehicles::load(&path), cars);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
