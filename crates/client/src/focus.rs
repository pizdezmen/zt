//! Кому сейчас мышь и клавиши: игре, меню или окну поверх игры.
//!
//! Одно место на всех. Персонаж, стрельба, камера, курсор, слоты, миникарта
//! и прицел спрашивают здесь, а не собирают ответ сами. Новое окно поверх
//! игры = новый вариант [`Panel`], остальное подхватится само.
//!
//! - Меню ([`Screen`]): главное, пауза, настройки. Пока оно открыто, игра
//!   управления не получает.
//! - Окно поверх игры ([`Panel`]): инвентарь, меню разработчика, карта мира. Открыто
//!   не больше одного. Персонаж ходит, но мышь у окна: камера не крутится,
//!   удар и выстрел не срабатывают, игровой интерфейс спрятан.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use crate::net::GameState;

/// Открытый экран меню (`ui` рисует его и переключает). `None` = идёт
/// игра без меню.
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

/// Окно поверх игры. Открыто не больше одного: открыл другое, прошлое закрылось.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    #[default]
    None,
    /// Инвентарь (Tab).
    Inventory,
    /// Меню разработчика (F1).
    DevMenu,
    /// Карта мира (M).
    WorldMap,
}

impl Panel {
    /// Открыть окно, а если оно уже открыто, закрыть.
    pub fn toggle(&mut self, panel: Panel) {
        *self = if *self == panel { Panel::None } else { panel };
    }

    pub fn is_open(self) -> bool {
        self != Panel::None
    }
}

pub struct FocusPlugin;

impl Plugin for FocusPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Panel>()
            .init_resource::<Screen>()
            .add_systems(PreUpdate, close_panel_outside_game);
    }
}

/// Игра идёт, и меню закрыто.
pub fn in_game(screen: &Screen, state: &GameState) -> bool {
    *screen == Screen::None && *state == GameState::InGame
}

/// Открылось меню или игра закончилась: окно поверх игры закрывается.
fn close_panel_outside_game(screen: Res<Screen>, state: Res<State<GameState>>, mut panel: ResMut<Panel>) {
    if !in_game(&screen, state.get()) && panel.is_open() {
        *panel = Panel::None;
    }
}

/// Что сейчас открыто. Брать в систему параметром.
#[derive(SystemParam)]
pub struct Focus<'w> {
    screen: Res<'w, Screen>,
    state: Res<'w, State<GameState>>,
    panel: Res<'w, Panel>,
}

impl Focus<'_> {
    /// Игра идёт, и меню закрыто (окно поверх игры может быть открыто).
    pub fn in_game(&self) -> bool {
        in_game(&self.screen, self.state.get())
    }

    /// Игра идёт, меню и окна закрыты: мышь у игры, интерфейс виден.
    pub fn playing(&self) -> bool {
        self.in_game() && !self.panel.is_open()
    }

    /// Ввод идёт в игру: меню закрыто, и закрылось оно не на этом кадре.
    /// Клик, которым нажали «Продолжить», не должен стать ударом или
    /// выстрелом.
    pub fn takes_input(&self) -> bool {
        self.in_game() && !self.screen.is_changed()
    }

    /// Руки свободны: ввод у игры и окна поверх игры закрыты. Удар,
    /// выстрел, прыжок, перезарядка.
    pub fn hands_free(&self) -> bool {
        self.takes_input() && !self.panel.is_open()
    }
}
