//! Генератор мира.
//!
//! Всё, что строит мир по зерну, живёт здесь: рельеф ([`terrain`]) и план
//! дома ([`building`]), позже города. Крейт не знает ни про Bevy, ни про сеть, ни про
//! модели: сервер, клиент и программа предпросмотра `worldgen-preview`
//! вызывают один и тот же код и получают один и тот же мир.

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
