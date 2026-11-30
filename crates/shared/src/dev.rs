//! Меню разработчика: выдать себе любую вещь, поставить зомби или машину.
//!
//! Списки в меню клиент собирает сам из того, что уже есть в игре: вещи из
//! каталога предметов ([`crate::inventory::ItemCatalog`]), зомби из моделей в
//! `zombies.glb`. Новая вещь или модель появляется в меню без правок кода.
//!
//! Клиент шлёт просьбу [`DevRequest`], выполняет её сервер. Сервер слушает
//! её только от хозяина игры (своя игра, в том числе с друзьями через Steam).
//! Выделенный сервер слушает её от всех, только если запущен с `--dev`
//! (ресурс [`DevMode`]).

use bevy::prelude::*;
use lightyear::prelude::*;
use serde::{Deserialize, Serialize};

use crate::inventory::ItemId;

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
    /// Поставить машину перед собой.
    SpawnVehicle,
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
