//! Плавная поправка своей машины и своего персонажа после отката.
//!
//! Своя машина и свой персонаж предсказываются: считаются сразу по кнопкам и
//! сверяются с сервером. Если сервер насчитал заметно другое (см.
//! `shared::protocol::POSITION_TOLERANCE`), lightyear откатывает и пересчитывает
//! тики, и симуляция сразу стоит там, где надо. Картинку же так не дёргаем:
//! запоминаем, на сколько она прыгнула бы, рисуем со сдвигом на эту разницу
//! и за доли секунды сводим сдвиг к нулю.
//!
//! lightyear перед откатом кладёт старое значение в [`PreviousVisual`]
//! (мы зарегистрировали `custom_correction`), здесь мы его забираем.

use bevy::prelude::*;
use lightyear::prediction::correction::PreviousVisual;
use shared::SimPosition;
use shared::vehicle::VehicleState;

/// За сколько секунд сдвиг уменьшается в e раз (~2,7).
const DECAY_SECS: f32 = 0.08;
/// Сдвиг меньше этого просто убираем, м и рад.
const DONE: f32 = 1e-4;

/// На сколько рисовать в стороне от симуляции после отката.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct VisualError {
    pub position: Vec3,
    pub rotation: Quat,
}

impl Default for VisualError {
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
        }
    }
}

impl VisualError {
    /// Добавить прыжок с `before` на `after`, чтобы картинка осталась, где была.
    fn add_jump(&mut self, before: (Vec3, Quat), after: (Vec3, Quat)) {
        self.position += before.0 - after.0;
        self.rotation = (self.rotation * before.1 * after.1.inverse()).normalize();
    }

    /// Свести сдвиг к нулю за прошедшее время. `true`, когда сдвига уже нет.
    fn decay(&mut self, dt: f32) -> bool {
        let keep = (-dt / DECAY_SECS).exp();
        self.position *= keep;
        self.rotation = Quat::IDENTITY.slerp(self.rotation, keep);
        self.position.length() < DONE && self.rotation.angle_between(Quat::IDENTITY) < DONE
    }

    /// Точка и поворот на экране.
    pub fn apply(&self, transform: &mut Transform) {
        transform.translation += self.position;
        transform.rotation = (self.rotation * transform.rotation).normalize();
    }
}

pub struct CorrectionPlugin;

impl Plugin for CorrectionPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            PostUpdate,
            (record_vehicle_jumps, record_character_jumps, decay_errors)
                .chain()
                .in_set(CorrectionSystems),
        );
    }
}

/// Записать и ослабить сдвиги. Рисование машин и персонажа идёт после.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct CorrectionSystems;

fn record_vehicle_jumps(
    mut cars: Query<(Entity, &PreviousVisual<VehicleState>, &VehicleState, Option<&mut VisualError>)>,
    mut commands: Commands,
) {
    for (entity, before, after, error) in &mut cars {
        let jump = ((before.0.position, before.0.rotation), (after.position, after.rotation));
        record(entity, jump, error, &mut commands);
        commands.entity(entity).remove::<PreviousVisual<VehicleState>>();
    }
}

fn record_character_jumps(
    mut characters: Query<(Entity, &PreviousVisual<SimPosition>, &SimPosition, Option<&mut VisualError>)>,
    mut commands: Commands,
) {
    for (entity, before, after, error) in &mut characters {
        let jump = ((before.0.0, Quat::IDENTITY), (after.0, Quat::IDENTITY));
        record(entity, jump, error, &mut commands);
        commands.entity(entity).remove::<PreviousVisual<SimPosition>>();
    }
}

fn record(
    entity: Entity,
    (before, after): ((Vec3, Quat), (Vec3, Quat)),
    error: Option<Mut<VisualError>>,
    commands: &mut Commands,
) {
    // Ничего не прыгнуло (откат вернул то же самое): нечего сглаживать.
    if before.0 == after.0 && before.1 == after.1 {
        return;
    }
    match error {
        Some(mut error) => error.add_jump(before, after),
        None => {
            let mut error = VisualError::default();
            error.add_jump(before, after);
            commands.entity(entity).insert(error);
        }
    }
}

fn decay_errors(time: Res<Time>, mut errors: Query<(Entity, &mut VisualError)>, mut commands: Commands) {
    let dt = time.delta_secs();
    for (entity, mut error) in &mut errors {
        if error.decay(dt) {
            commands.entity(entity).remove::<VisualError>();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Сдвиг держит картинку на месте после прыжка и уходит за доли секунды.
    #[test]
    fn jump_is_hidden_then_fades() {
        let before = (Vec3::new(1.0, 0.0, 0.0), Quat::from_rotation_y(0.2));
        let after = (Vec3::new(1.3, 0.0, 0.0), Quat::from_rotation_y(0.1));
        let mut error = VisualError::default();
        error.add_jump(before, after);
        let mut shown = Transform::from_translation(after.0).with_rotation(after.1);
        error.apply(&mut shown);
        assert!(shown.translation.distance(before.0) < 1e-5);
        assert!(shown.rotation.angle_between(before.1) < 1e-4);

        let mut done = false;
        for _ in 0..30 {
            done = error.decay(1.0 / 60.0);
        }
        assert!(error.position.length() < 0.01, "{:?}", error.position);
        assert!(!done || error.position.length() < DONE);
        for _ in 0..60 {
            done = error.decay(1.0 / 60.0);
        }
        assert!(done);
    }
}
