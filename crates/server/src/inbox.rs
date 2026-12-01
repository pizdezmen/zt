//! Просьбы игроков из сети для логики, которая идёт по тикам.
//!
//! lightyear принимает сообщения раз в кадр и в конце кадра (`Last`)
//! выбрасывает непрочитанные. Логика сервера идёт по тикам (`FixedUpdate`),
//! а тиков в кадре бывает и ноль. Поэтому сразу после приёма сообщения
//! перекладываются в [`Inbox`] на том же подключении, и там лежат, пока их не
//! заберёт система механики в своей фазе тика (`inbox.drain()`).
//!
//! Механика подключает свои сообщения: `app.add_plugins(inbox::plugin::<Fire>)`.

use bevy::prelude::*;
use lightyear::prelude::server::ClientOf;
use lightyear::prelude::{MessageReceiver, MessageSystems};

/// Сообщение сети lightyear (не путать с событиями Bevy `Message`).
pub use lightyear::prelude::Message as NetMessage;

/// Пришедшие от этого игрока сообщения вида `M`, ещё не разобранные.
#[derive(Component)]
pub struct Inbox<M>(Vec<M>);

impl<M> Default for Inbox<M> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<M> Inbox<M> {
    /// Забрать всё, что пришло (по порядку прихода).
    pub fn drain(&mut self) -> std::vec::Drain<'_, M> {
        self.0.drain(..)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Перекладывать сообщения вида `M` в [`Inbox<M>`] каждый кадр.
pub fn plugin<M: NetMessage>(app: &mut App) {
    app.add_systems(PreUpdate, collect::<M>.after(MessageSystems::Receive));
}

fn collect<M: NetMessage>(
    mut receivers: Query<(Entity, &mut MessageReceiver<M>, Option<&mut Inbox<M>>), With<ClientOf>>,
    mut commands: Commands,
) {
    for (entity, mut receiver, inbox) in &mut receivers {
        match inbox {
            Some(mut inbox) => inbox.0.extend(receiver.receive()),
            None => {
                let got: Vec<M> = receiver.receive().collect();
                commands.entity(entity).insert(Inbox(got));
            }
        }
    }
}
