//! Хранилища в домах у клиента: что рядом можно открыть, подсказка, открыть
//! по E и показать в области 1 экрана инвентаря.
//!
//! Решает сервер ([`shared::loot`]): клиент только просит открыть и
//! закрыть, а содержимое берёт из [`ContainerSync`]. E открывает хранилище,
//! если игрок в доме рядом с ним, иначе работает как раньше (машина).

use bevy::prelude::*;
use lightyear::prelude::{Client, MessageReceiver, MessageSender};
use shared::inventory::Container;
use shared::inventory_net::{ContainerSync, InventoryChannel, InventoryRequest};
use shared::loot::{ContainerKey, OPEN_DISTANCE, distance_to};
use shared::seat::Seated;
use shared::terrain::Plan;
use worldgen::furniture::{Furniture, FurnitureCatalog};

use crate::focus::{Focus, Panel};
use crate::player::LocalPlayer;
use crate::settings::{Control, Settings};
use crate::ui::UiFont;

/// Чуть ближе, чем разрешает сервер: игрок мог сдвинуться, пока шла просьба.
const TARGET_DISTANCE: f32 = OPEN_DISTANCE - 0.2;

pub struct LootPlugin;

/// Игра остановлена: открытого хранилища прошлого мира больше нет.
fn forget_container(mut ended: MessageReader<crate::net::SessionEnded>, mut mine: ResMut<MyContainer>) {
    if ended.read().count() > 0 {
        *mine = MyContainer::default();
    }
}

impl Plugin for LootPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ContainerTarget>()
            .init_resource::<MyContainer>()
            .add_systems(Startup, spawn_hint)
            .add_systems(
                PreUpdate,
                (
                    find_target,
                    (forget_container, receive).chain().after(lightyear::prelude::MessageSystems::Receive),
                ),
            )
            .add_systems(Update, (open_on_use, close_with_screen, show_hint).chain());
    }
}

/// Хранилище, которое откроется по E: ключ и название.
#[derive(Resource, Default, Debug, Clone, PartialEq)]
pub struct ContainerTarget(pub Option<(ContainerKey, String)>);

/// Открытое хранилище: ключ, название и содержимое (пока сервер не ответил, `None`).
#[derive(Resource, Default, Debug, Clone, PartialEq)]
pub struct MyContainer(pub Option<OpenContainer>);

#[derive(Debug, Clone, PartialEq)]
pub struct OpenContainer {
    pub key: ContainerKey,
    pub name: String,
    pub container: Option<Container>,
}

impl MyContainer {
    /// Содержимое, если оно уже пришло.
    pub fn contents(&self) -> Option<&Container> {
        self.0.as_ref().and_then(|o| o.container.as_ref())
    }
}

/// Ближайшее хранилище в доме, где стоит игрок.
fn find_target(
    plan: Option<Res<Plan>>,
    player: Option<Single<(&Transform, Has<Seated>), With<LocalPlayer>>>,
    mut cache: Local<Option<(u32, Vec<Furniture>)>>,
    mut target: ResMut<ContainerTarget>,
) {
    let found = (|| {
        let plan = plan?;
        let (tf, seated) = *player?;
        if seated {
            return None;
        }
        let p = tf.translation;
        let index = plan
            .houses
            .iter()
            .position(|h| h.distance(p.x, p.z) == 0.0)? as u32;
        let house = &plan.houses[index as usize];
        if cache.as_ref().is_none_or(|c| c.0 != index) {
            *cache = Some((index, house.building().furniture()));
        }
        let catalog = FurnitureCatalog::builtin();
        let (_, list) = cache.as_ref()?;
        list.iter()
            .enumerate()
            .filter(|(_, f)| catalog.kinds[f.kind as usize].cells > 0)
            .map(|(i, f)| (i, f, distance_to(house, f, p)))
            .filter(|(.., d)| *d <= TARGET_DISTANCE)
            .min_by(|a, b| a.2.total_cmp(&b.2))
            .map(|(i, f, _)| {
                let key = ContainerKey {
                    house: index,
                    furniture: i as u16,
                };
                (key, catalog.kinds[f.kind as usize].name.clone())
            })
    })();
    if target.0 != found {
        target.0 = found;
    }
}

fn send(
    senders: &mut Query<&mut MessageSender<InventoryRequest>, With<Client>>,
    request: InventoryRequest,
) {
    for mut sender in senders {
        sender.send::<InventoryChannel>(request);
    }
}

/// E рядом с хранилищем: открыть его вместе с экраном инвентаря.
fn open_on_use(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    settings: Res<Settings>,
    screen: Res<crate::ui::Screen>,
    state: Res<State<crate::net::GameState>>,
    target: Res<ContainerTarget>,
    mut mine: ResMut<MyContainer>,
    mut panel: ResMut<Panel>,
    mut senders: Query<&mut MessageSender<InventoryRequest>, With<Client>>,
) {
    // Руки свободны (как `Focus::hands_free`): игра идёт, окна закрыты.
    let hands_free =
        crate::focus::in_game(&screen, state.get()) && !screen.is_changed() && !panel.is_open();
    if !hands_free
        || !settings
            .bindings
            .just_pressed(Control::UseVehicle, &keys, &mouse)
    {
        return;
    }
    let Some((key, name)) = target.0.clone() else {
        return;
    };
    send(&mut senders, InventoryRequest::Open(key));
    mine.0 = Some(OpenContainer {
        key,
        name,
        container: None,
    });
    *panel = Panel::Inventory;
}

/// Содержимое от сервера. `None`: хранилище закрыто.
fn receive(
    mut receivers: Query<&mut MessageReceiver<ContainerSync>, With<Client>>,
    mut mine: ResMut<MyContainer>,
) {
    for mut receiver in &mut receivers {
        for ContainerSync(sync) in receiver.receive() {
            match sync {
                Some((key, container)) => {
                    if let Some(open) = &mut mine.0
                        && open.key == key
                    {
                        open.container = Some(container);
                    }
                }
                None => mine.0 = None,
            }
        }
    }
}

/// Экран инвентаря закрыли: хранилище тоже.
fn close_with_screen(
    panel: Res<Panel>,
    mut mine: ResMut<MyContainer>,
    mut senders: Query<&mut MessageSender<InventoryRequest>, With<Client>>,
) {
    if *panel != Panel::Inventory && mine.0.is_some() {
        mine.0 = None;
        send(&mut senders, InventoryRequest::Close);
    }
}

#[derive(Component)]
struct Hint;

fn spawn_hint(mut commands: Commands, font: Res<UiFont>) {
    commands.spawn((
        Hint,
        Text::new(""),
        font.text(16.0),
        TextColor(Color::srgba(1.0, 1.0, 1.0, 0.9)),
        TextShadow::default(),
        Node {
            position_type: PositionType::Absolute,
            left: percent(50),
            top: percent(58),
            margin: UiRect::left(px(-120)),
            width: px(240),
            justify_content: JustifyContent::Center,
            ..default()
        },
        TextLayout::justify(Justify::Center),
        Visibility::Hidden,
    ));
}

/// Подсказка «E: открыть …» под прицелом.
fn show_hint(
    focus: Focus,
    target: Res<ContainerTarget>,
    settings: Res<Settings>,
    mut hint: Single<(&mut Text, &mut Visibility), With<Hint>>,
) {
    let (text, vis) = &mut *hint;
    let want = match &target.0 {
        Some((_, name)) if focus.hands_free() => {
            let key =
                settings.bindings.get(Control::UseVehicle)[0].map_or("E".into(), |b| b.label());
            let line = format!("{key}: открыть ({name})");
            if text.0 != line {
                text.0 = line;
            }
            Visibility::Inherited
        }
        _ => Visibility::Hidden,
    };
    vis.set_if_neq(want);
}
