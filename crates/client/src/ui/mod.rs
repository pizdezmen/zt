//! Меню: главный экран, одиночная и сетевая игра, пауза, настройки.
//!
//! Какой экран открыт, хранит ресурс [`Screen`]. Экран целиком строится заново,
//! когда меняется что-то, что на нём видно (экран, поля ввода, настройки,
//! ошибка). Так в коде нет ручного обновления отдельных надписей.
//!
//! Пауза не останавливает игру: сервер работает дальше, меню только
//! отпускает мышь, и персонаж стоит.

#![allow(deprecated)] // Button и Interaction в Bevy 0.20 помечены устаревшими.

mod build;

pub(crate) use build::ButtonColors;

use bevy::{
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
        mouse::AccumulatedMouseScroll,
    },
    prelude::*,
    ui::ScrollPosition,
};
use ::server::world::{self, WorldArgs, WorldSummary, check_name, list_worlds, world_exists};
use shared::terrain::{MAX_SIZE, MIN_SIZE};

use crate::net::{GameState, LeaveGame, Mode, Session, SessionError, StartGame, parse_addr};
use crate::steam::{self, Steam, SteamFriend};
use lightyear::prelude::SteamworksSockets;
use crate::settings::{
    Binding, Control, FPS_LIMITS, MAX_SENSITIVITY, MIN_SENSITIVITY, Quality, RESOLUTIONS, Settings,
};

/// Открытый экран меню. `None` = идёт игра без меню.
#[derive(Resource, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Screen {
    #[default]
    Main,
    /// Одиночная игра: список миров.
    Worlds,
    NewWorld,
    Multiplayer,
    Pause,
    /// Пауза: пригласить друга из Steam.
    Invite,
    Settings,
    None,
}

/// Игра идёт, и меню закрыто: можно управлять персонажем и камерой.
pub fn playing(screen: Res<Screen>, state: Res<State<GameState>>) -> bool {
    *screen == Screen::None && *state.get() == GameState::InGame
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Tab {
    #[default]
    Game,
    Controls,
    Graphics,
    Sound,
}

impl Tab {
    const ALL: [Tab; 4] = [Tab::Game, Tab::Controls, Tab::Graphics, Tab::Sound];

    fn label(self) -> &'static str {
        match self {
            Tab::Game => "Игра",
            Tab::Controls => "Управление",
            Tab::Graphics => "Графика",
            Tab::Sound => "Звук",
        }
    }
}

/// Поля ввода.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field {
    WorldName,
    WorldSize,
    WorldSeed,
    Address,
}

impl Field {
    fn max_len(self) -> usize {
        match self {
            Field::WorldName => 40,
            Field::WorldSize => 5,
            Field::WorldSeed => 19,
            Field::Address => 64,
        }
    }

    fn digits_only(self) -> bool {
        matches!(self, Field::WorldSize | Field::WorldSeed)
    }
}

/// Настройки с галочкой.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Toggle {
    ShowHud,
    ShowCrosshair,
    Fullscreen,
    Vsync,
    ShowFps,
}

impl Toggle {
    fn get(self, s: &Settings) -> bool {
        match self {
            Toggle::ShowHud => s.show_hud,
            Toggle::ShowCrosshair => s.show_crosshair,
            Toggle::Fullscreen => s.fullscreen,
            Toggle::Vsync => s.vsync,
            Toggle::ShowFps => s.show_fps,
        }
    }

    fn flip(self, s: &mut Settings) {
        let v = match self {
            Toggle::ShowHud => &mut s.show_hud,
            Toggle::ShowCrosshair => &mut s.show_crosshair,
            Toggle::Fullscreen => &mut s.fullscreen,
            Toggle::Vsync => &mut s.vsync,
            Toggle::ShowFps => &mut s.show_fps,
        };
        *v = !*v;
    }
}

/// Настройки, которые листаются стрелками.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Choice {
    Language,
    Sensitivity,
    Quality,
    Resolution,
    FpsLimit,
    Volume,
}

impl Choice {
    fn value(self, s: &Settings) -> String {
        match self {
            Choice::Language => s.language.label().into(),
            Choice::Sensitivity => format!("{:.1}", s.mouse_sensitivity),
            Choice::Quality => s.quality.label().into(),
            Choice::Resolution => format!("{} × {}", s.resolution.0, s.resolution.1),
            Choice::FpsLimit => match s.fps_limit {
                0 => "Без лимита".into(),
                n => n.to_string(),
            },
            Choice::Volume => format!("{}%", s.master_volume),
        }
    }

    /// Можно ли листать сейчас (например, разрешение в полном экране не меняется).
    fn enabled(self, s: &Settings) -> bool {
        match self {
            // Пока есть только русский.
            Choice::Language => false,
            Choice::Resolution => !s.fullscreen,
            _ => true,
        }
    }

    fn step(self, s: &mut Settings, dir: i32) {
        fn cycle<T: PartialEq + Copy>(list: &[T], current: T, dir: i32) -> T {
            let i = list.iter().position(|v| *v == current).unwrap_or(0) as i32;
            list[(i + dir).rem_euclid(list.len() as i32) as usize]
        }
        match self {
            Choice::Language => {}
            Choice::Sensitivity => {
                let v = (s.mouse_sensitivity * 10.0).round() + dir as f32;
                s.mouse_sensitivity = (v / 10.0).clamp(MIN_SENSITIVITY, MAX_SENSITIVITY);
            }
            Choice::Quality => s.quality = cycle(&Quality::ALL, s.quality, dir),
            Choice::Resolution => s.resolution = cycle(&RESOLUTIONS, s.resolution, dir),
            Choice::FpsLimit => s.fps_limit = cycle(&FPS_LIMITS, s.fps_limit, dir),
            Choice::Volume => {
                s.master_volume = (s.master_volume as i32 + dir * 5).clamp(0, 100) as u32;
            }
        }
    }
}

/// Что делает кнопка.
#[derive(Component, Clone, PartialEq, Debug)]
pub enum Act {
    Continue,
    OpenWorlds,
    OpenNewWorld,
    OpenMultiplayer,
    OpenSettings,
    Quit,
    Back,
    Play(String),
    Create,
    Connect,
    Resume,
    MainMenu,
    OpenInvite,
    /// Пригласить друга с этим Steam ID.
    Invite(u64),
    Tab(Tab),
    Toggle(Toggle),
    Step(Choice, i32),
    Rebind(Control, usize),
    Focus(Field),
}

/// Что введено в полях и что сейчас происходит в меню.
#[derive(Resource, Default)]
pub struct MenuForm {
    pub tab: Tab,
    pub world_name: String,
    pub world_size: String,
    pub world_seed: String,
    pub address: String,
    pub focus: Option<Field>,
    /// Ошибка в заполнении формы.
    pub error: Option<String>,
    /// Ждём клавишу для этого действия и места (основная / дополнительная).
    pub rebinding: Option<(Control, usize)>,
    pub worlds: Vec<WorldSummary>,
    /// Друзья из Steam (экран приглашения).
    pub friends: Vec<SteamFriend>,
    /// Подсказка на экране, например «Приглашение отправлено».
    pub notice: Option<String>,
}

impl MenuForm {
    fn field_mut(&mut self, field: Field) -> &mut String {
        match field {
            Field::WorldName => &mut self.world_name,
            Field::WorldSize => &mut self.world_size,
            Field::WorldSeed => &mut self.world_seed,
            Field::Address => &mut self.address,
        }
    }
}

/// Прокрутка списка в настройках. Отдельно от [`MenuForm`], чтобы прокрутка
/// не перестраивала экран.
#[derive(Resource, Default)]
struct MenuScroll(f32);

/// Шрифт меню (с кириллицей).
#[derive(Resource)]
pub struct UiFont {
    regular: Handle<Font>,
    bold: Handle<Font>,
}

impl FromWorld for UiFont {
    fn from_world(world: &mut World) -> Self {
        let assets = world.resource::<AssetServer>();
        Self {
            regular: assets.load("fonts/NotoSans-Regular.ttf"),
            bold: assets.load("fonts/NotoSans-SemiBold.ttf"),
        }
    }
}

impl UiFont {
    pub fn text(&self, size: f32) -> TextFont {
        TextFont {
            font: self.regular.clone().into(),
            font_size: bevy::text::FontSize::Px(size),
            ..default()
        }
    }

    pub fn bold(&self, size: f32) -> TextFont {
        TextFont {
            font: self.bold.clone().into(),
            font_size: bevy::text::FontSize::Px(size),
            ..default()
        }
    }
}

pub struct UiPlugin;

impl Plugin for UiPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<UiFont>()
            .init_resource::<Screen>()
            .init_resource::<MenuForm>()
            .init_resource::<MenuScroll>()
            .add_systems(OnEnter(GameState::Menu), enter_menu)
            .add_systems(OnEnter(GameState::InGame), enter_game)
            .add_systems(
                Update,
                (
                    keyboard,
                    type_text,
                    press_buttons,
                    close_when_connected,
                    scroll,
                    build::rebuild.run_if(build::needs_rebuild),
                    build::button_colors,
                )
                    .chain(),
            );
    }
}

/// Вышли в меню (или только запустили игру).
fn enter_menu(mut screen: ResMut<Screen>, error: Res<SessionError>, mut form: ResMut<MenuForm>) {
    form.rebinding = None;
    // Связь с сервером пропала: показываем это на экране сетевой игры.
    *screen = if error.0.is_some() && *screen != Screen::Main && *screen != Screen::Worlds {
        Screen::Multiplayer
    } else {
        Screen::Main
    };
    if *screen == Screen::Multiplayer {
        form.focus = Some(Field::Address);
    }
}

/// Игра началась: одиночная сразу без меню, сетевая ждёт подключения на экране
/// сетевой игры.
fn enter_game(mut screen: ResMut<Screen>, session: Option<Res<Session>>) {
    *screen = match session.map(|s| s.mode.clone()) {
        Some(Mode::Connect(_) | Mode::Steam(_)) => Screen::Multiplayer,
        _ => Screen::None,
    };
}

fn close_when_connected(session: Option<Res<Session>>, mut screen: ResMut<Screen>) {
    if let Some(session) = session
        && session.is_changed()
        && session.connected
        && *screen == Screen::Multiplayer
    {
        *screen = Screen::None;
    }
}

/// Esc и назначение клавиш.
fn keyboard(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    state: Res<State<GameState>>,
    mut screen: ResMut<Screen>,
    mut form: ResMut<MenuForm>,
    mut settings: ResMut<Settings>,
    mut error: ResMut<SessionError>,
    session: Option<Res<Session>>,
    mut inventory: ResMut<crate::inventory::InventoryOpen>,
    mut dev_menu: ResMut<crate::dev_menu::DevMenuOpen>,
    mut commands: Commands,
) {
    if let Some((control, slot)) = form.rebinding {
        let binding = if keys.just_pressed(KeyCode::Escape) {
            form.rebinding = None;
            return;
        } else if keys.just_pressed(KeyCode::Delete) || keys.just_pressed(KeyCode::Backspace) {
            Some(None)
        } else if let Some(key) = keys.get_just_pressed().next() {
            Some(Some(Binding::Key(*key)))
        } else {
            mouse
                .get_just_pressed()
                .next()
                .map(|b| Some(Binding::Mouse(*b)))
        };
        if let Some(binding) = binding {
            settings.bindings.set(control, slot, binding);
            form.rebinding = None;
        }
        return;
    }
    if keys.just_pressed(KeyCode::Escape) {
        let in_game = *state.get() == GameState::InGame;
        // Открыт инвентарь: Esc закрывает его, а не открывает паузу.
        if *screen == Screen::None && inventory.0 {
            inventory.0 = false;
            return;
        }
        // То же с меню разработчика.
        if *screen == Screen::None && dev_menu.0 {
            dev_menu.0 = false;
            return;
        }
        if *screen == Screen::None {
            if in_game {
                *screen = Screen::Pause;
            }
        } else if *screen != Screen::Main {
            go_back(&mut screen, &mut form, &mut error, in_game, session.is_some(), &mut commands);
        }
    }
}

fn go_back(
    screen: &mut Screen,
    form: &mut MenuForm,
    error: &mut SessionError,
    in_game: bool,
    has_session: bool,
    commands: &mut Commands,
) {
    form.error = None;
    form.focus = None;
    form.notice = None;
    error.0 = None;
    *screen = match *screen {
        Screen::Invite => Screen::Pause,
        Screen::NewWorld => {
            form.worlds = list_worlds();
            Screen::Worlds
        }
        Screen::Settings | Screen::Pause if in_game => {
            if *screen == Screen::Pause {
                Screen::None
            } else {
                Screen::Pause
            }
        }
        Screen::Multiplayer if in_game && has_session => {
            // Отмена подключения.
            commands.queue(LeaveGame);
            Screen::Main
        }
        _ => Screen::Main,
    };
}

/// Набор текста в поле, на котором фокус.
fn type_text(
    mut events: MessageReader<KeyboardInput>,
    screen: Res<Screen>,
    mut form: ResMut<MenuForm>,
    settings: Res<Settings>,
    session: Option<Res<Session>>,
    mut commands: Commands,
) {
    let Some(field) = form.focus else {
        events.clear();
        return;
    };
    if !matches!(*screen, Screen::NewWorld | Screen::Multiplayer) {
        events.clear();
        return;
    }
    for event in events.read() {
        if event.state != ButtonState::Pressed {
            continue;
        }
        match &event.logical_key {
            Key::Backspace => {
                form.field_mut(field).pop();
                form.error = None;
            }
            Key::Enter => {
                submit(*screen, &mut form, &settings, session.is_some(), &mut commands);
                return;
            }
            Key::Tab => {
                form.focus = Some(match field {
                    Field::WorldName => Field::WorldSize,
                    Field::WorldSize => Field::WorldSeed,
                    Field::WorldSeed => Field::WorldName,
                    Field::Address => Field::Address,
                });
            }
            key => {
                let text = match (&event.text, key) {
                    (Some(text), _) => text.clone(),
                    (None, Key::Character(c)) => c.clone(),
                    (None, Key::Space) => " ".into(),
                    _ => continue,
                };
                let value = form.field_mut(field);
                for c in text.chars() {
                    if c.is_control() || (field.digits_only() && !c.is_ascii_digit()) {
                        continue;
                    }
                    if value.chars().count() < field.max_len() {
                        value.push(c);
                    }
                }
                form.error = None;
            }
        }
    }
}

/// Enter в форме или кнопка «Создать» / «Подключиться».
fn submit(
    screen: Screen,
    form: &mut MenuForm,
    _settings: &Settings,
    has_session: bool,
    commands: &mut Commands,
) {
    match screen {
        Screen::NewWorld => match new_world_args(form) {
            Ok(args) => commands.queue(StartGame(Mode::Local(args))),
            Err(e) => form.error = Some(e),
        },
        Screen::Multiplayer if !has_session => {
            // 17 цифр = Steam ID друга, остальное = адрес сервера.
            if let Some(id) = steam::parse_steam_id(&form.address) {
                commands.queue(StartGame(Mode::Steam(id)));
            } else {
                match parse_addr(&form.address) {
                    Ok(addr) => commands.queue(StartGame(Mode::Connect(addr))),
                    Err(e) => form.error = Some(e),
                }
            }
        }
        _ => {}
    }
}

fn new_world_args(form: &MenuForm) -> Result<WorldArgs, String> {
    let name = form.world_name.trim().to_string();
    check_name(&name)?;
    if world_exists(&name) {
        return Err(format!("Мир «{name}» уже есть, выбери другое имя."));
    }
    let size: u32 = form
        .world_size
        .parse()
        .ok()
        .filter(|s| (MIN_SIZE..=MAX_SIZE).contains(s))
        .ok_or(format!("Размер мира: число метров от {MIN_SIZE} до {MAX_SIZE}."))?;
    let seed = if form.world_seed.is_empty() {
        None
    } else {
        Some(
            form.world_seed
                .parse::<u64>()
                .map_err(|_| "Зерно: целое число или пусто.".to_string())?,
        )
    };
    Ok(WorldArgs {
        name,
        create: true,
        size: Some(size),
        seed,
    })
}

/// Первое свободное имя «Мир N».
fn free_world_name() -> String {
    (1..)
        .map(|n| format!("Мир {n}"))
        .find(|name| !world_exists(name))
        .unwrap_or_default()
}

fn press_buttons(
    buttons: Query<(&Interaction, &Act), Changed<Interaction>>,
    state: Res<State<GameState>>,
    mut screen: ResMut<Screen>,
    mut form: ResMut<MenuForm>,
    mut settings: ResMut<Settings>,
    mut error: ResMut<SessionError>,
    mut scroll: ResMut<MenuScroll>,
    session: Option<Res<Session>>,
    steam: Option<Res<Steam>>,
    sockets: Option<Res<SteamworksSockets>>,
    mut exit: MessageWriter<AppExit>,
    mut commands: Commands,
) {
    let in_game = *state.get() == GameState::InGame;
    let Some(act) = buttons
        .iter()
        .find(|(i, _)| **i == Interaction::Pressed)
        .map(|(_, act)| act.clone())
    else {
        return;
    };
    // Клик мимо поля ввода снимает с него фокус.
    if !matches!(act, Act::Focus(_)) && form.focus.is_some() {
        form.focus = None;
    }
    let open = |screen: &mut Screen, form: &mut MenuForm, error: &mut SessionError, to| {
        form.error = None;
        error.0 = None;
        *screen = to;
    };
    match act {
        Act::Continue => {
            if let Some(name) = settings.last_world.clone() {
                commands.queue(StartGame(Mode::Local(WorldArgs {
                    name,
                    create: false,
                    size: None,
                    seed: None,
                })));
            }
        }
        Act::OpenWorlds => {
            form.worlds = list_worlds();
            open(&mut screen, &mut form, &mut error, Screen::Worlds);
        }
        Act::OpenNewWorld => {
            form.world_name = free_world_name();
            form.world_size = world::DEFAULT_SIZE.to_string();
            form.world_seed.clear();
            form.focus = Some(Field::WorldName);
            open(&mut screen, &mut form, &mut error, Screen::NewWorld);
        }
        Act::OpenMultiplayer => {
            form.focus = Some(Field::Address);
            open(&mut screen, &mut form, &mut error, Screen::Multiplayer);
        }
        Act::OpenSettings => {
            scroll.0 = 0.0;
            open(&mut screen, &mut form, &mut error, Screen::Settings);
        }
        Act::Quit => {
            exit.write(AppExit::Success);
        }
        Act::Back => go_back(
            &mut screen,
            &mut form,
            &mut error,
            in_game,
            session.is_some(),
            &mut commands,
        ),
        Act::Play(name) => {
            commands.queue(StartGame(Mode::Local(WorldArgs {
                name,
                create: false,
                size: None,
                seed: None,
            })));
        }
        Act::Create | Act::Connect => {
            submit(*screen, &mut form, &settings, session.is_some(), &mut commands);
        }
        Act::Resume => *screen = Screen::None,
        Act::OpenInvite => {
            form.friends = sockets.as_deref().map(steam::friends).unwrap_or_default();
            form.notice = None;
            open(&mut screen, &mut form, &mut error, Screen::Invite);
        }
        Act::Invite(friend) => {
            if let (Some(steam), Some(sockets)) = (steam.as_deref(), sockets.as_deref()) {
                steam::invite(sockets, steam.my_id, friend);
                let name = form
                    .friends
                    .iter()
                    .find(|f| f.id == friend)
                    .map_or(friend.to_string(), |f| f.name.clone());
                info!("Приглашение Steam отправлено: {name}");
                form.notice = Some(format!("Приглашение отправлено: {name}"));
            }
        }
        Act::MainMenu => {
            commands.queue(LeaveGame);
        }
        Act::Tab(tab) => {
            form.rebinding = None;
            form.tab = tab;
            scroll.0 = 0.0;
        }
        Act::Toggle(t) => t.flip(&mut settings),
        Act::Step(choice, dir) => {
            if choice.enabled(&settings) {
                choice.step(&mut settings, dir);
            }
        }
        Act::Rebind(control, slot) => form.rebinding = Some((control, slot)),
        Act::Focus(field) => form.focus = Some(field),
    }
}

/// Колесо мыши листает список настроек.
#[derive(Component)]
struct Scrollable;

fn scroll(
    wheel: Res<AccumulatedMouseScroll>,
    mut scroll: ResMut<MenuScroll>,
    mut nodes: Query<(&mut ScrollPosition, &ComputedNode), With<Scrollable>>,
) {
    if wheel.delta.y == 0.0 {
        return;
    }
    let lines = match wheel.unit {
        bevy::input::mouse::MouseScrollUnit::Line => wheel.delta.y * 40.0,
        bevy::input::mouse::MouseScrollUnit::Pixel => wheel.delta.y,
    };
    for (mut position, node) in &mut nodes {
        let max = (node.content_size().y - node.size().y).max(0.0) * node.inverse_scale_factor();
        scroll.0 = (scroll.0 - lines).clamp(0.0, max);
        position.y = scroll.0;
    }
}
