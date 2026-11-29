//! Персонаж сидит на месте (пока это место в машине) и сам не ходит.
//!
//! Это отдельный маленький файл, чтобы ходьба, толкание тел, анимации и IK
//! могли пропускать сидящих, не завися от кода машины. Сажает и высаживает
//! машина ([`crate::vehicle::seat_requests`]), а где сидящий находится в
//! мире, считает тоже она ([`crate::vehicle::occupant_place`]).

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

/// Игрок сидит в машине `vehicle` на месте `seat` (0 = водитель).
/// Пока сидит, сам не ходит и ни во что не упирается.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seated {
    #[entities]
    pub vehicle: Entity,
    pub seat: u8,
}

impl Seated {
    pub fn is_driver(&self) -> bool {
        self.seat == 0
    }
}
