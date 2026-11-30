//! Генератор мира.
//!
//! Всё, что строит мир по зерну, живёт здесь: рельеф ([`terrain`]) и план
//! дома ([`building`]), позже города. Крейт не знает ни про Bevy, ни про сеть, ни про
//! модели: сервер, клиент и программа предпросмотра `worldgen-preview`
//! вызывают один и тот же код и получают один и тот же мир.

/// Версия того, что считается по плану на лету и на что ссылаются изменения
/// в сохранении (`server::changes`): дома и номера мебели в них
/// ([`building`], [`furniture`]), постоянные зомби ([`population`]) и места
/// машин мира (`server::world_cars`). План и рельеф лежат файлами, их это не
/// касается.
///
/// Поменялся порядок или место такой вещи: поднять на 1. Тогда в старых
/// мирах изменения откладываются в сторону (`server::world`), иначе взятый
/// лут и убитые зомби укажут на чужие вещи. Проверяет тест
/// `server/tests/generator_version.rs`: он падает, пока число не поднято.
pub const GENERATOR_VERSION: u32 = 1;

pub mod bridge;
pub mod building;
pub mod cover;
pub mod furniture;
pub mod hydro;
pub mod index;
pub mod noise;
pub mod plan;
pub mod population;
pub mod relief;
pub mod roads;
pub mod settlements;
pub mod special;
pub mod terrain;
pub mod town;
pub mod trees;
