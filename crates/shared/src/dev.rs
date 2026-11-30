//! Меню разработчика: выдать себе любую вещь, поставить зомби или машину.
//!
//! Списки в меню клиент собирает сам из того, что уже есть в игре: вещи из
//! каталога предметов ([`crate::inventory::ItemCatalog`]), зомби из моделей в
//! `zombies.glb`, машины из видов машин ([`VehicleKind::ALL`]). Новая вещь или модель появляется в меню без правок кода.
//!
//! Сюда же идут проверочные клавиши: F6–F9 (всего зомби на карте) и F10
//! (пробный набор вещей). Это те же просьбы, что из меню, с той же проверкой.
//!
//! Клиент шлёт просьбу [`DevRequest`], выполняет её сервер. Сервер слушает
//! её только от хозяина игры (своя игра, в том числе с друзьями через Steam).
//! Выделенный сервер слушает её от всех, только если запущен с `--dev`
//! (ресурс [`DevMode`]).

use bevy::prelude::*;
use lightyear::prelude::*;
use serde::{Deserialize, Serialize};

use crate::inventory::ItemId;
use crate::vehicle::VehicleKind;

/// Выделенный сервер запущен с `--dev`: меню разработчика работает у всех.
#[derive(Resource, Debug, Default, Clone, Copy)]
pub struct DevMode;

/// Просьба из меню разработчика.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DevRequest {
    /// Положить себе `count` штук вещи. Что не влезло, пропадает.
    GiveItem { item: ItemId, count: u16 },
    /// Поставить `count` зомби с моделью `variant` (номер в `zombies.glb`)
    /// перед собой. `None`: модели случайные.
    SpawnZombies { variant: Option<u8>, count: u16 },
    /// Поставить машину этого вида перед собой.
    SpawnVehicle { kind: VehicleKind },
    /// Нагрузочная проверка (F6–F9): пусть зомби на карте станет ровно
    /// `count`. Новые встают кругом вокруг игрока, лишние убираются.
    SetZombieCount { count: u32 },
    /// Пробный набор вещей (F10): рюкзак, пистолет, патроны и прочее.
    GiveTestKit,
}

pub struct DevChannel;

pub fn register(app: &mut App) {
    app.add_channel::<DevChannel>(ChannelSettings {
        mode: ChannelMode::OrderedReliable(ReliableSettings::default()),
        ..default()
    })
    .add_direction(NetworkDirection::ClientToServer);
    app.register_message::<DevRequest>()
        .add_direction(NetworkDirection::ClientToServer);
}
