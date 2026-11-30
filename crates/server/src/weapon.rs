//! Стрельба на сервере: выстрелы, проверка попаданий, урон, смерть зомби и
//! перезарядка (как всё устроено, см. `shared::weapon`).
//!
//! Сервер сам пули не ведёт. Он помнит выстрелы последних секунд и, когда
//! клиент пишет «попал», проверяет это по формуле полёта той же пули:
//! - выстрел был, и патрон на него был;
//! - точка лежит на пути пули;
//! - зомби был рядом с этой точкой (с запасом на пинг: клиент видит зомби
//!   чуть в прошлом);
//! - между стволом и точкой нет земли и машин.

use std::collections::VecDeque;

use avian3d::prelude::*;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use lightyear::connection::host::HostClient;
use lightyear::prelude::server::*;
use lightyear::prelude::*;
use shared::inventory::{Inventory, ItemCatalog, ItemId};
use shared::inventory_net::InventoryChannel;
use shared::physics::GameLayer;
use shared::seat::Seated;
use shared::terrain::Terrain;
use shared::weapon::{
    BULLET_MAX_TIME, Fire, GunDef, HitClaim, HitZone, MyWeaponStatus, PIERCE_FALLOFF, Reload,
    ShotChannel, ShotFired, WeaponStatus, bullet_at, time_to_distance,
};
use shared::zombie::{Health, ZombieBody};
use shared::{BODY_RADIUS, Player, STANDING_HEIGHT, SimPosition};

use crate::zombie_net::ZombieKills;

/// Дуло должно быть не дальше этого от плеча игрока, м.
const MUZZLE_REACH: f32 = 2.0;
/// Высота плеча над ступнями, м.
const SHOULDER: f32 = 1.4;
/// Точка попадания может быть дальше этого от пути пули, м (округления,
/// шаг кадра у клиента).
const PATH_SLACK: f32 = 0.75;
/// Насколько зомби на сервере может уйти от места, где его видел клиент, м.
/// Клиент показывает зомби в прошлом (пинг и плавность), бегущий зомби за
/// это время проходит метр-два.
const BODY_SLACK: f32 = 2.0;
/// Сколько выстрелов можно прислать пачкой сверх скорострельности, с:
/// сообщения по сети приходят неровно.
const RATE_SLACK: f64 = 0.3;
/// Сколько помнить выстрел после того, как пуля долетела, с.
const SHOT_MEMORY: f32 = 3.0;
/// Чужие выстрелы видно не дальше, м.
const SHOT_VISIBLE: f32 = 500.0;
/// Голову засчитываем, только если точка не ниже этого над ступнями, м
/// (зомби мог сдвинуться, но не присесть).
const HEAD_MIN: f32 = 1.2;

pub struct WeaponPlugin;

impl Plugin for WeaponPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ZombieIndex>()
            .add_observer(index_zombie)
            .add_observer(unindex_zombie)
            .add_observer(add_gunner)
            .add_systems(
                Update,
                (
                    (handle_fire, handle_hits, handle_reload, finish_reload)
                        .chain()
                        .before(crate::inventory::SendInventory),
                    send_status.after(crate::inventory::SendInventory),
                ),
            );
    }
}

/// Зомби по номеру.
#[derive(Resource, Default)]
pub struct ZombieIndex(pub HashMap<u32, Entity>);

fn index_zombie(
    trigger: On<Add<ZombieBody>>,
    bodies: Query<&ZombieBody>,
    mut index: ResMut<ZombieIndex>,
) {
    if let Ok(body) = bodies.get(trigger.entity) {
        index.0.insert(body.id, trigger.entity);
    }
}

fn unindex_zombie(
    trigger: On<Remove<ZombieBody>>,
    bodies: Query<&ZombieBody>,
    mut index: ResMut<ZombieIndex>,
) {
    if let Ok(body) = bodies.get(trigger.entity) {
        index.0.remove(&body.id);
    }
}

/// Выстрел, который сервер помнит, пока пуля летит.
#[derive(Clone, Debug)]
struct Shot {
    shot: u16,
    origin: Vec3,
    velocity: Vec3,
    item: ItemId,
    /// Когда выстрелил (время сервера), с.
    at: f64,
    /// Скольких уже пробила.
    pierced: u8,
    /// В кого уже попала (второй раз в того же не засчитываем).
    hit: Vec<u32>,
}

/// Стрельба одного игрока на сервере.
#[derive(Component, Default, Debug)]
pub struct Gunner {
    /// Номер последнего выстрела, который сервер разобрал.
    last_shot: u16,
    /// Раньше этого времени следующий выстрел не принимается.
    next_allowed: f64,
    /// Перезарядка: какой слот и когда закончится.
    reload: Option<(u8, ItemId, f64)>,
    shots: VecDeque<Shot>,
}

fn add_gunner(trigger: On<Add<Player>>, mut commands: Commands) {
    commands.entity(trigger.entity).insert(Gunner::default());
}

/// Оружие в руках и его описание.
fn gun_in_hands<'a>(inv: &Inventory, catalog: &'a ItemCatalog) -> Option<(ItemId, &'a GunDef)> {
    let stack = inv.in_hands()?;
    let def = catalog.get(stack.item)?;
    Some((stack.item, def.gun.as_ref()?))
}

fn handle_fire(
    time: Res<Time>,
    catalog: Res<ItemCatalog>,
    mut receivers: Query<(Entity, &mut MessageReceiver<Fire>), With<ClientOf>>,
    mut players: Query<(
        &ControlledBy,
        &SimPosition,
        &mut Inventory,
        &mut Gunner,
        Has<Seated>,
    )>,
    mut others: Query<(Entity, &mut MessageSender<ShotFired>), With<ClientOf>>,
    positions: Query<(&ControlledBy, &SimPosition), With<Player>>,
) {
    let now = time.elapsed_secs_f64();
    let mut fired: Vec<(Entity, ShotFired)> = Vec::new();
    for (client, mut receiver) in &mut receivers {
        let shots: Vec<Fire> = receiver.receive().collect();
        if shots.is_empty() {
            continue;
        }
        let Some((_, position, mut inv, mut gunner, seated)) =
            players.iter_mut().find(|(owner, ..)| owner.owner == client)
        else {
            continue;
        };
        for fire in shots {
            // Номер разобран при любом исходе: клиент перестаёт считать этот
            // выстрел своим и видит патроны, как их считает сервер.
            gunner.last_shot = fire.shot;
            let Some((item, gun)) = gun_in_hands(&inv, &catalog) else {
                continue;
            };
            let shoulder = position.0 + Vec3::Y * SHOULDER;
            let ok = !seated
                && gunner.reload.is_none()
                && inv.in_hands().is_some_and(|s| s.loaded > 0)
                && gunner.next_allowed <= now + RATE_SLACK
                && fire.origin.is_finite()
                && fire.origin.distance(shoulder) <= MUZZLE_REACH
                && fire.dir.is_finite()
                && (fire.dir.length() - 1.0).abs() < 0.01;
            if !ok {
                debug!("Выстрел {} не принят", fire.shot);
                continue;
            }
            gunner.next_allowed = gunner.next_allowed.max(now - RATE_SLACK) + 1.0 / gun.rate as f64;
            if let Some(stack) = inv.in_hands_mut() {
                stack.loaded -= 1;
            }
            gunner.shots.push_back(Shot {
                shot: fire.shot,
                origin: fire.origin,
                velocity: fire.dir * gun.speed,
                item,
                at: now,
                pierced: 0,
                hit: Vec::new(),
            });
            fired.push((
                client,
                ShotFired {
                    origin: fire.origin,
                    dir: fire.dir,
                    item,
                },
            ));
        }
        let forget = now - (BULLET_MAX_TIME + SHOT_MEMORY) as f64;
        while gunner.shots.front().is_some_and(|s| s.at < forget) {
            gunner.shots.pop_front();
        }
    }

    // Остальным игрокам рядом: нарисовать выстрел.
    if fired.is_empty() {
        return;
    }
    for (client, mut sender) in &mut others {
        let Some((_, me)) = positions.iter().find(|(owner, _)| owner.owner == client) else {
            continue;
        };
        for (shooter, shot) in &fired {
            if *shooter != client && shot.origin.distance(me.0) <= SHOT_VISIBLE {
                sender.send::<ShotChannel>(*shot);
            }
        }
    }
}

/// Почему попадание не засчитано (для лога).
#[derive(Debug, PartialEq)]
enum Refused {
    NoShot,
    NoZombie,
    AlreadyHit,
    Spent,
    OffPath,
    TooFar,
    Blocked,
}

fn handle_hits(
    catalog: Res<ItemCatalog>,
    terrain: Option<Res<Terrain>>,
    spatial: SpatialQuery,
    index: Res<ZombieIndex>,
    mut receivers: Query<(Entity, &mut MessageReceiver<HitClaim>), With<ClientOf>>,
    mut players: Query<(&ControlledBy, &mut Gunner)>,
    mut zombies: Query<(&ZombieBody, &SimPosition, &mut Health)>,
    mut kills: ResMut<ZombieKills>,
    mut commands: Commands,
) {
    let filter = SpatialQueryFilter::from_mask(GameLayer::World);
    let obstacle =
        |from: Vec3, dir: Dir3, max: f32| spatial.cast_ray(from, dir, max, true, &filter).is_some();
    for (client, mut receiver) in &mut receivers {
        let claims: Vec<HitClaim> = receiver.receive().collect();
        if claims.is_empty() {
            continue;
        }
        let Some((_, mut gunner)) = players.iter_mut().find(|(owner, _)| owner.owner == client)
        else {
            continue;
        };
        for claim in claims {
            let target = index
                .0
                .get(&claim.zombie)
                .and_then(|&e| zombies.get(e).ok().map(|(_, feet, hp)| (feet.0, hp.0)));
            let result = check_hit(
                &claim,
                &mut gunner,
                &catalog,
                terrain.as_deref(),
                target,
                &obstacle,
            );
            let entity = index.0.get(&claim.zombie).copied();
            let (damage, entity) = match (result, entity) {
                (Ok(damage), Some(entity)) => (damage, entity),
                (Ok(_), None) => continue,
                (Err(why), _) => {
                    debug!("Попадание {claim:?} не засчитано: {why:?}");
                    continue;
                }
            };
            let Ok((body, _, mut health)) = zombies.get_mut(entity) else {
                continue;
            };
            health.0 -= damage;
            if health.0 <= 0.0 {
                kills.0.push(body.id);
                commands.entity(entity).despawn();
            }
        }
    }
}

/// Проверка заявки «попал». `target`: где стоит этот зомби на сервере и
/// сколько у него здоровья (`None`, если его нет). `obstacle`: есть ли
/// что-то в физике на луче. Удачная: сколько урона.
fn check_hit(
    claim: &HitClaim,
    gunner: &mut Gunner,
    catalog: &ItemCatalog,
    terrain: Option<&Terrain>,
    target: Option<(Vec3, f32)>,
    obstacle: &dyn Fn(Vec3, Dir3, f32) -> bool,
) -> Result<f32, Refused> {
    let shot = gunner
        .shots
        .iter_mut()
        .find(|s| s.shot == claim.shot)
        .ok_or(Refused::NoShot)?;
    let gun = catalog
        .get(shot.item)
        .and_then(|d| d.gun.as_ref())
        .ok_or(Refused::NoShot)?;
    if shot.hit.contains(&claim.zombie) {
        return Err(Refused::AlreadyHit);
    }
    if shot.pierced >= gun.pierce {
        return Err(Refused::Spent);
    }
    let (feet, health) = target.ok_or(Refused::NoZombie)?;
    if health <= 0.0 {
        return Err(Refused::NoZombie);
    }

    // Точка на пути пули.
    let dist = claim.point.distance(shot.origin);
    let t = time_to_distance(shot.origin, shot.velocity, gun.drag, dist).ok_or(Refused::OffPath)?;
    if bullet_at(shot.origin, shot.velocity, gun.drag, t).distance(claim.point) > PATH_SLACK {
        return Err(Refused::OffPath);
    }

    // Зомби рядом с точкой.
    let h = claim.point.y - feet.y;
    if claim.point.xz().distance(feet.xz()) > BODY_RADIUS + BODY_SLACK
        || h < -BODY_SLACK
        || h > STANDING_HEIGHT + BODY_SLACK
    {
        return Err(Refused::TooFar);
    }

    // Земля на пути: по шагам в метр.
    if let Some(terrain) = terrain {
        let steps = dist.ceil().max(1.0) as usize;
        for i in 1..steps {
            let p = bullet_at(
                shot.origin,
                shot.velocity,
                gun.drag,
                t * i as f32 / steps as f32,
            );
            if p.y < terrain.height(p.x, p.z) - 0.05 {
                return Err(Refused::Blocked);
            }
        }
    }
    // Машины (и куски земли в физике) по прямой до точки.
    if let Ok(dir) = Dir3::new(claim.point - shot.origin)
        && obstacle(shot.origin, dir, (dist - 0.2).max(0.0))
    {
        return Err(Refused::Blocked);
    }

    let zone = match claim.zone {
        HitZone::Head if h < HEAD_MIN => HitZone::Body,
        zone => zone,
    };
    let damage = gun.damage * zone.multiplier(gun) * PIERCE_FALLOFF.powi(shot.pierced as i32);
    shot.pierced += 1;
    shot.hit.push(claim.zombie);
    Ok(damage)
}

fn handle_reload(
    time: Res<Time>,
    catalog: Res<ItemCatalog>,
    mut receivers: Query<(Entity, &mut MessageReceiver<Reload>), With<ClientOf>>,
    mut players: Query<(&ControlledBy, &Inventory, &mut Gunner, Has<Seated>)>,
) {
    let now = time.elapsed_secs_f64();
    for (client, mut receiver) in &mut receivers {
        if receiver.receive().count() == 0 {
            continue;
        }
        let Some((_, inv, mut gunner, seated)) =
            players.iter_mut().find(|(owner, ..)| owner.owner == client)
        else {
            continue;
        };
        let Some((item, gun)) = gun_in_hands(inv, &catalog) else {
            continue;
        };
        let loaded = inv.in_hands().map_or(0, |s| s.loaded);
        let ammo = catalog.by_key(&gun.ammo).map(|d| d.id);
        if seated
            || gunner.reload.is_some()
            || loaded >= gun.capacity
            || ammo.is_none_or(|a| inv.count_item(a) == 0)
        {
            continue;
        }
        gunner.reload = Some((inv.selected, item, now + gun.reload as f64));
    }
}

/// Перезарядка закончилась: патроны из инвентаря в оружие. Сменил слот или
/// сел в машину: перезарядка прерывается.
fn finish_reload(
    time: Res<Time>,
    catalog: Res<ItemCatalog>,
    mut players: Query<(&mut Inventory, &mut Gunner, Has<Seated>)>,
) {
    let now = time.elapsed_secs_f64();
    for (mut inv, mut gunner, seated) in &mut players {
        let Some((slot, item, done)) = gunner.reload else {
            continue;
        };
        let same = inv.selected == slot && inv.in_hands().is_some_and(|s| s.item == item);
        if !same || seated {
            gunner.reload = None;
            continue;
        }
        if now < done {
            continue;
        }
        gunner.reload = None;
        let Some((_, gun)) = gun_in_hands(&inv, &catalog) else {
            continue;
        };
        let (capacity, ammo) = (gun.capacity, catalog.by_key(&gun.ammo).map(|d| d.id));
        let Some(ammo) = ammo else { continue };
        let loaded = inv.in_hands().map_or(0, |s| s.loaded);
        let taken = inv.take_item(ammo, capacity.saturating_sub(loaded));
        if let Some(stack) = inv.in_hands_mut() {
            stack.loaded += taken;
        }
    }
}

/// Хозяину: до какого выстрела дошли и сколько осталось перезаряжаться.
/// Идёт после инвентаря в том же канале, поэтому приходит вместе с ним.
fn send_status(
    time: Res<Time>,
    players: Query<(&ControlledBy, &Gunner), Changed<Gunner>>,
    mut senders: Query<&mut MessageSender<WeaponStatus>, (With<ClientOf>, Without<HostClient>)>,
    hosts: Query<(), With<HostClient>>,
    mine: Option<ResMut<MyWeaponStatus>>,
) {
    let now = time.elapsed_secs_f64();
    let mut mine = mine;
    for (owner, gunner) in &players {
        let status = WeaponStatus {
            last_shot: gunner.last_shot,
            reload_left: gunner
                .reload
                .map_or(0.0, |(_, _, done)| (done - now).max(0.0) as f32),
        };
        if hosts.contains(owner.owner) {
            if let Some(mine) = mine.as_mut() {
                mine.0 = Some(status);
            }
        } else if let Ok(mut sender) = senders.get_mut(owner.owner) {
            sender.send::<InventoryChannel>(status);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pistol() -> (ItemCatalog, ItemId, GunDef) {
        let c = ItemCatalog::builtin();
        let def = c.by_key("pistol_01").unwrap();
        let (id, gun) = (def.id, def.gun.clone().unwrap());
        (c, id, gun)
    }

    /// Выстрел прямо вперёд (-Z) с высоты плеча.
    fn gunner_with_shot() -> Gunner {
        let (_, id, gun) = pistol();
        let mut g = Gunner::default();
        g.shots.push_back(Shot {
            shot: 1,
            origin: Vec3::new(0.0, 1.4, 0.0),
            velocity: Vec3::NEG_Z * gun.speed,
            item: id,
            at: 0.0,
            pierced: 0,
            hit: Vec::new(),
        });
        g
    }

    fn point_on_path(g: &Gunner, dist: f32) -> Vec3 {
        let (_, _, gun) = pistol();
        let s = &g.shots[0];
        let t = time_to_distance(s.origin, s.velocity, gun.drag, dist).unwrap();
        bullet_at(s.origin, s.velocity, gun.drag, t)
    }

    const ZOMBIE: Option<(Vec3, f32)> = Some((Vec3::new(0.0, 0.0, -20.0), 100.0));
    const CLEAR: &dyn Fn(Vec3, Dir3, f32) -> bool = &|_, _, _| false;

    fn check(
        g: &mut Gunner,
        claim: HitClaim,
        target: Option<(Vec3, f32)>,
        obstacle: &dyn Fn(Vec3, Dir3, f32) -> bool,
    ) -> Result<f32, Refused> {
        let (c, _, _) = pistol();
        check_hit(&claim, g, &c, None, target, obstacle)
    }

    #[test]
    fn honest_hit_counts_once() {
        let mut g = gunner_with_shot();
        let point = point_on_path(&g, 19.7);
        let claim = HitClaim {
            shot: 1,
            zombie: 7,
            point,
            zone: HitZone::Body,
        };
        assert_eq!(check(&mut g, claim, ZOMBIE, CLEAR), Ok(34.0));
        // Второй раз той же пулей в того же зомби: нет.
        assert_eq!(
            check(&mut g, claim, ZOMBIE, CLEAR),
            Err(Refused::AlreadyHit)
        );
        // В другого: пистолет пробивает одно тело, пуля уже потрачена.
        let other = HitClaim { zombie: 8, ..claim };
        assert_eq!(check(&mut g, other, ZOMBIE, CLEAR), Err(Refused::Spent));
    }

    #[test]
    fn lies_are_refused() {
        let mut g = gunner_with_shot();
        // Точка в стороне от пути пули.
        let claim = HitClaim {
            shot: 1,
            zombie: 7,
            point: Vec3::new(3.0, 1.4, -19.7),
            zone: HitZone::Body,
        };
        assert_eq!(check(&mut g, claim, ZOMBIE, CLEAR), Err(Refused::OffPath));
        // Зомби далеко от точки.
        let point = point_on_path(&g, 60.0);
        let claim = HitClaim {
            shot: 1,
            zombie: 7,
            point,
            zone: HitZone::Body,
        };
        assert_eq!(check(&mut g, claim, ZOMBIE, CLEAR), Err(Refused::TooFar));
        // Такого выстрела не было.
        let claim = HitClaim { shot: 9, ..claim };
        assert_eq!(check(&mut g, claim, ZOMBIE, CLEAR), Err(Refused::NoShot));
        // Такого зомби нет.
        let point = point_on_path(&g, 19.7);
        let claim = HitClaim {
            shot: 1,
            zombie: 7,
            point,
            zone: HitZone::Body,
        };
        assert_eq!(check(&mut g, claim, None, CLEAR), Err(Refused::NoZombie));
        // Между стволом и зомби машина.
        assert_eq!(
            check(&mut g, claim, ZOMBIE, &|_, _, _| true),
            Err(Refused::Blocked)
        );
    }

    #[test]
    fn head_needs_height() {
        // Зомби стоит на 0.4 м выше стрелка: пуля идёт ему в живот, а клиент
        // пишет «в голову». Засчитываем в тело.
        let mut g = gunner_with_shot();
        let point = point_on_path(&g, 19.7);
        let claim = HitClaim {
            shot: 1,
            zombie: 7,
            point,
            zone: HitZone::Head,
        };
        let high = Some((Vec3::new(0.0, 0.4, -20.0), 100.0));
        assert_eq!(check(&mut g, claim, high, CLEAR), Ok(34.0));
        // Зомби на 0.4 м ниже: точка на высоте головы, засчитываем.
        let mut g = gunner_with_shot();
        let low = Some((Vec3::new(0.0, -0.4, -20.0), 100.0));
        assert_eq!(check(&mut g, claim, low, CLEAR), Ok(102.0));
    }
}
