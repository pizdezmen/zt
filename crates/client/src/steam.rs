//! Steam: игра с друзьями без IP и настройки роутера.
//!
//! Если при запуске игры Steam открыт, одиночная игра слушает ещё и друзей
//! через сеть Steam (соединение идёт через серверы Steam, адрес не нужен).
//! В паузе можно пригласить друга из списка друзей Steam. Друг получает
//! приглашение в Steam и, если игра у него запущена, сразу подключается.
//! Ещё можно ввести Steam ID друга на экране «Сетевая игра».
//!
//! Если Steam не открыт, всё работает как раньше: одиночная игра и
//! подключение по IP.
//!
//! Номер игры в Steam пока тестовый (480, «Spacewar»), своего номера ещё нет.
//! Поэтому Steam показывает у игроков «Spacewar».

use std::sync::{Mutex, mpsc};

use bevy::prelude::*;
use lightyear::prelude::SteamworksSockets;
use lightyear::prelude::steamworks::{
    self, FriendFlags, FriendState, GameRichPresenceJoinRequested, SteamId,
};


/// Номер игры в Steam. 480 = тестовый номер Valve для разработки.
/// Когда будет свой номер, поменять здесь.
pub const STEAM_APP_ID: u32 = 480;
/// Виртуальный «порт» внутри сети Steam (как порт у IP, но свой у Steam).
pub const STEAM_PORT: i32 = 0;
/// Флаг запуска, который Steam передаёт игре, когда друг принял приглашение.
pub const CONNECT_FLAG: &str = "--connect-steam";

/// Steam открыт и подключён к игре.
#[derive(Resource)]
pub struct Steam {
    /// Мой Steam ID.
    pub my_id: u64,
    /// Приглашения, принятые в Steam, пока игра запущена.
    invites: Mutex<mpsc::Receiver<u64>>,
}

impl Steam {
    pub fn client(sockets: &SteamworksSockets) -> Option<&steamworks::Client> {
        match sockets {
            SteamworksSockets::Client(client) => Some(client),
            SteamworksSockets::Server(_) => None,
        }
    }
}

/// Друг из Steam для списка приглашений.
#[derive(Clone, Debug, PartialEq)]
pub struct SteamFriend {
    pub id: u64,
    pub name: String,
    /// Сейчас в сети.
    pub online: bool,
}

/// Подключает Steam, если он открыт. Вызывать до плагинов сети.
pub fn init(app: &mut App) {
    let client = match steamworks::Client::init_app(STEAM_APP_ID) {
        Ok(client) => client,
        Err(e) => {
            info!("Steam не открыт ({e}), игра по сети только по IP");
            return;
        }
    };
    // Заранее готовим связь через серверы Steam, чтобы подключение было быстрее.
    client.networking_utils().init_relay_network_access();
    let my_id = client.user().steam_id().raw();
    let (sender, receiver) = mpsc::channel();
    let handle = client.register_callback(move |join: GameRichPresenceJoinRequested| {
        let host = parse_connect_string(&join.connect).or_else(|| {
            (!join.friend_steam_id.is_invalid()).then(|| join.friend_steam_id.raw())
        });
        if let Some(host) = host {
            sender.send(host).ok();
        }
    });
    // Приглашения слушаем всё время, пока игра открыта.
    std::mem::forget(handle);
    info!("Steam открыт, мой Steam ID {my_id}");
    app.add_message::<InviteAccepted>()
        .insert_resource(SteamworksSockets::Client(client))
        .insert_resource(Steam {
            my_id,
            invites: Mutex::new(receiver),
        })
        .add_systems(PreUpdate, run_callbacks)
        .add_systems(Update, accept_invites);
}

fn run_callbacks(sockets: Res<SteamworksSockets>) {
    sockets.run_callbacks();
}

/// Я принял в Steam приглашение друга с этим Steam ID. Подключается к
/// нему сеть (`net`).
#[derive(Message, Clone, Copy, Debug)]
pub struct InviteAccepted {
    pub host: u64,
}

/// Друг пригласил, и я принял приглашение в Steam.
fn accept_invites(steam: Res<Steam>, mut accepted: MessageWriter<InviteAccepted>) {
    let Ok(invites) = steam.invites.lock() else {
        return;
    };
    if let Some(host) = invites.try_iter().last() {
        info!("Принято приглашение Steam, подключаюсь к {host}");
        accepted.write(InviteAccepted { host });
    }
}

/// Строка, по которой друг найдёт мою игру: Steam добавляет её к флагам
/// запуска или отдаёт игре, если она уже открыта.
pub fn connect_string(host: u64) -> String {
    format!("{CONNECT_FLAG} {host}")
}

/// Steam ID из строки приглашения.
pub fn parse_connect_string(text: &str) -> Option<u64> {
    let mut words = text.split_whitespace();
    while let Some(word) = words.next() {
        if word == CONNECT_FLAG {
            return words.next().and_then(parse_steam_id);
        }
    }
    None
}

/// Steam ID игрока: число из 17 цифр, например 76561198000000000.
pub fn parse_steam_id(text: &str) -> Option<u64> {
    let text = text.trim();
    if text.len() != 17 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let id: u64 = text.parse().ok()?;
    // Все Steam ID обычных игроков начинаются так (вселенная 1, тип «игрок»).
    (id >> 52 == 0x011).then_some(id)
}

/// Друзья из Steam: сначала те, кто в сети.
pub fn friends(sockets: &SteamworksSockets) -> Vec<SteamFriend> {
    let Some(client) = Steam::client(sockets) else {
        return Vec::new();
    };
    let mut list: Vec<SteamFriend> = client
        .friends()
        .get_friends(FriendFlags::IMMEDIATE)
        .into_iter()
        .map(|f| SteamFriend {
            id: f.id().raw(),
            name: f.name(),
            online: !matches!(f.state(), FriendState::Offline),
        })
        .collect();
    list.sort_by(|a, b| {
        b.online
            .cmp(&a.online)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    list
}

/// Отправить другу приглашение в мою игру.
pub fn invite(sockets: &SteamworksSockets, host: u64, friend: u64) {
    if let Some(client) = Steam::client(sockets) {
        client
            .friends()
            .get_friend(SteamId::from_raw(friend))
            .invite_user_to_game(&connect_string(host));
    }
}

/// Друзья видят «Присоединиться» в списке друзей Steam, пока я держу игру.
pub fn set_hosting(sockets: &SteamworksSockets, host: Option<u64>) {
    if let Some(client) = Steam::client(sockets) {
        match host {
            Some(host) => {
                client
                    .friends()
                    .set_rich_presence("connect", Some(&connect_string(host)));
            }
            None => client.friends().clear_rich_presence(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_steam_ids() {
        assert_eq!(parse_steam_id("76561198000000000"), Some(76561198000000000));
        assert_eq!(parse_steam_id(" 76561197960287930 "), Some(76561197960287930));
        assert_eq!(parse_steam_id("192.168.1.10"), None);
        assert_eq!(parse_steam_id("12345678901234567"), None);
        assert_eq!(
            parse_connect_string(&connect_string(76561198000000000)),
            Some(76561198000000000)
        );
        assert_eq!(parse_connect_string("+connect 1.2.3.4"), None);
    }
}
