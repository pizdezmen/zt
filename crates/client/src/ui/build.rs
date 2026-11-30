#![allow(deprecated)] // Button и Interaction в Bevy 0.20 помечены устаревшими, замены пока нет.
//! Как выглядят экраны меню.

use bevy::prelude::*;
use bevy::ui::ScrollPosition;

use super::{
    Act, Choice, Field, MenuForm, MenuScroll, Screen, Scrollable, Tab, Toggle, UiFont,
};
use crate::net::{Mode, Session, SessionError};
use crate::settings::{Control, Settings};
use crate::steam::Steam;

const BG: Color = Color::srgb(0.08, 0.09, 0.11);
const PANEL: Color = Color::srgba(0.05, 0.06, 0.08, 0.88);
const OVERLAY: Color = Color::srgba(0.05, 0.06, 0.08, 0.94);
const BUTTON: Color = Color::srgb(0.17, 0.19, 0.23);
const BUTTON_HOVER: Color = Color::srgb(0.25, 0.28, 0.34);
const BUTTON_PRESSED: Color = Color::srgb(0.32, 0.36, 0.43);
const ACCENT: Color = Color::srgb(0.85, 0.55, 0.2);
const ROW: Color = Color::srgba(1.0, 1.0, 1.0, 0.04);
const FIELD: Color = Color::srgb(0.11, 0.12, 0.15);
const TEXT: Color = Color::srgb(0.92, 0.93, 0.95);
const DIM: Color = Color::srgb(0.55, 0.58, 0.63);
const ERROR: Color = Color::srgb(0.95, 0.4, 0.35);

/// Корень меню: удаляется и строится заново.
#[derive(Component)]
pub struct MenuRoot;

/// Цвета кнопки: обычный, под мышью, нажата.
#[derive(Component, Clone, Copy)]
pub struct ButtonColors {
    normal: Color,
    hover: Color,
    pressed: Color,
}

impl ButtonColors {
    pub(crate) const PLAIN: Self = Self {
        normal: BUTTON,
        hover: BUTTON_HOVER,
        pressed: BUTTON_PRESSED,
    };
    const ROW: Self = Self {
        normal: Color::NONE,
        hover: Color::srgba(1.0, 1.0, 1.0, 0.08),
        pressed: Color::srgba(1.0, 1.0, 1.0, 0.14),
    };
    pub(crate) const ACTIVE: Self = Self {
        normal: ACCENT,
        hover: ACCENT,
        pressed: ACCENT,
    };
}

pub fn button_colors(
    mut buttons: Query<(&Interaction, &ButtonColors, &mut BackgroundColor), Changed<Interaction>>,
) {
    for (interaction, colors, mut bg) in &mut buttons {
        bg.0 = match interaction {
            Interaction::Pressed => colors.pressed,
            Interaction::Hovered => colors.hover,
            Interaction::None => colors.normal,
        };
    }
}

pub fn needs_rebuild(
    screen: Res<Screen>,
    form: Res<MenuForm>,
    settings: Res<Settings>,
    error: Res<SessionError>,
    session: Option<Res<Session>>,
    mut had_session: Local<bool>,
) -> bool {
    let session_changed = session.as_ref().is_some_and(|s| s.is_changed())
        || session.is_some() != *had_session;
    *had_session = session.is_some();
    screen.is_changed()
        || form.is_changed()
        || settings.is_changed()
        || error.is_changed()
        || session_changed
}

/// Всё, что нужно для постройки экрана.
struct Ctx<'a> {
    font: &'a UiFont,
    form: &'a MenuForm,
    settings: &'a Settings,
    error: Option<&'a str>,
    session: Option<&'a Session>,
    /// Мой Steam ID, если Steam открыт.
    steam_id: Option<u64>,
    scroll: f32,
}

pub fn rebuild(
    mut commands: Commands,
    roots: Query<Entity, With<MenuRoot>>,
    screen: Res<Screen>,
    font: Res<UiFont>,
    form: Res<MenuForm>,
    settings: Res<Settings>,
    error: Res<SessionError>,
    session: Option<Res<Session>>,
    scroll: Res<MenuScroll>,
    steam: Option<Res<Steam>>,
) {
    for root in &roots {
        commands.entity(root).despawn();
    }
    let ctx = Ctx {
        font: &font,
        form: &form,
        settings: &settings,
        error: form.error.as_deref().or(error.0.as_deref()),
        session: session.as_deref(),
        steam_id: steam.map(|s| s.my_id),
        scroll: scroll.0,
    };
    match *screen {
        Screen::None => {}
        Screen::Main => main_menu(&mut commands, &ctx),
        Screen::Worlds => worlds(&mut commands, &ctx),
        Screen::NewWorld => new_world(&mut commands, &ctx),
        Screen::Multiplayer => multiplayer(&mut commands, &ctx),
        Screen::Pause => pause(&mut commands, &ctx),
        Screen::Invite => invite(&mut commands, &ctx),
        Screen::Settings => settings_screen(&mut commands, &ctx, session.is_some()),
    }
}

/// Экран на всё окно со своим фоном.
fn full_screen<'a>(commands: &'a mut Commands, bg: Color) -> EntityCommands<'a> {
    commands.spawn((
        MenuRoot,
        Node {
            position_type: PositionType::Absolute,
            width: percent(100),
            height: percent(100),
            ..default()
        },
        BackgroundColor(bg),
        GlobalZIndex(10),
    ))
}

/// Столбец по центру: заголовок и содержимое.
fn centered_column(parent: &mut ChildSpawnerCommands, width: f32) -> Entity {
    parent
        .spawn(Node {
            width: px(width),
            max_width: percent(94),
            margin: UiRect::AUTO,
            flex_direction: FlexDirection::Column,
            row_gap: px(10),
            ..default()
        })
        .id()
}

fn label(parent: &mut ChildSpawnerCommands, ctx: &Ctx, text: impl Into<String>, size: f32, color: Color) {
    parent.spawn((Text::new(text), ctx.font.text(size), TextColor(color)));
}

fn title(parent: &mut ChildSpawnerCommands, ctx: &Ctx, text: &str) {
    parent.spawn((
        Text::new(text),
        ctx.font.bold(30.0),
        TextColor(TEXT),
        Node {
            margin: UiRect::bottom(px(12)),
            ..default()
        },
    ));
}

fn error_line(parent: &mut ChildSpawnerCommands, ctx: &Ctx) {
    if let Some(error) = ctx.error {
        label(parent, ctx, error, 18.0, ERROR);
    }
}

/// Большая кнопка меню.
fn menu_button(parent: &mut ChildSpawnerCommands, ctx: &Ctx, text: &str, act: Act) {
    parent
        .spawn((
            Interaction::default(),
            act,
            ButtonColors::PLAIN,
            BackgroundColor(BUTTON),
            Node {
                height: px(48),
                padding: UiRect::horizontal(px(20)),
                align_items: AlignItems::Center,
                border_radius: BorderRadius::all(px(4)),
                ..default()
            },
        ))
        .with_children(|b| {
            b.spawn((Text::new(text), ctx.font.text(22.0), TextColor(TEXT)));
        });
}

/// Небольшая кнопка (в строках, стрелки, клавиши).
fn small_button(
    parent: &mut ChildSpawnerCommands,
    ctx: &Ctx,
    text: &str,
    act: Option<Act>,
    width: f32,
    colors: ButtonColors,
) {
    let mut e = parent.spawn((
        Node {
            width: px(width),
            height: px(34),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            border_radius: BorderRadius::all(px(4)),
            ..default()
        },
        BackgroundColor(if act.is_some() { colors.normal } else { Color::NONE }),
    ));
    let color = if act.is_some() { TEXT } else { DIM };
    if let Some(act) = act {
        e.insert((Interaction::default(), act, colors));
    }
    e.with_children(|b| {
        b.spawn((Text::new(text), ctx.font.text(18.0), TextColor(color)));
    });
}

// ---------- Главный экран ----------

fn main_menu(commands: &mut Commands, ctx: &Ctx) {
    let can_continue = ctx
        .settings
        .last_world
        .as_deref()
        .is_some_and(::server::world::world_exists);
    full_screen(commands, BG).with_children(|root| {
        let column = centered_column(root, 360.0);
        root.commands().entity(column).with_children(|c| {
            if can_continue {
                menu_button(c, ctx, "Продолжить", Act::Continue);
            }
            menu_button(c, ctx, "Одиночная игра", Act::OpenWorlds);
            menu_button(c, ctx, "Сетевая игра", Act::OpenMultiplayer);
            menu_button(c, ctx, "Настройки", Act::OpenSettings);
            menu_button(c, ctx, "Выход", Act::Quit);
            error_line(c, ctx);
        });
    });
}

// ---------- Одиночная игра ----------

fn worlds(commands: &mut Commands, ctx: &Ctx) {
    full_screen(commands, BG).with_children(|root| {
        let column = centered_column(root, 560.0);
        root.commands().entity(column).with_children(|c| {
            title(c, ctx, "Одиночная игра");
            if ctx.form.worlds.is_empty() {
                label(c, ctx, "Миров пока нет.", 18.0, DIM);
            }
            c.spawn((
                Scrollable,
                ScrollPosition(Vec2::ZERO),
                Node {
                    flex_direction: FlexDirection::Column,
                    row_gap: px(6),
                    max_height: vh(55),
                    overflow: Overflow::scroll_y(),
                    ..default()
                },
            ))
            .with_children(|list| {
                for world in &ctx.form.worlds {
                    let info = match (world.size, world.seed) {
                        (Some(size), Some(seed)) => format!("{size} м · зерно {seed}"),
                        _ => String::new(),
                    };
                    list.spawn((
                        Interaction::default(),
                        Act::Play(world.name.clone()),
                        ButtonColors::PLAIN,
                        BackgroundColor(BUTTON),
                        Node {
                            height: px(56),
                            padding: UiRect::horizontal(px(16)),
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::SpaceBetween,
                            flex_shrink: 0.0,
                            border_radius: BorderRadius::all(px(4)),
                            ..default()
                        },
                    ))
                    .with_children(|row| {
                        row.spawn((Text::new(&world.name), ctx.font.text(22.0), TextColor(TEXT)));
                        row.spawn((Text::new(info), ctx.font.text(16.0), TextColor(DIM)));
                    });
                }
            });
            c.spawn(Node {
                height: px(6),
                ..default()
            });
            menu_button(c, ctx, "Новый мир", Act::OpenNewWorld);
            menu_button(c, ctx, "Назад", Act::Back);
            error_line(c, ctx);
        });
    });
}

fn text_field(parent: &mut ChildSpawnerCommands, ctx: &Ctx, caption: &str, field: Field, placeholder: &str) {
    let form = ctx.form;
    let value = match field {
        Field::WorldName => &form.world_name,
        Field::WorldSize => &form.world_size,
        Field::WorldSeed => &form.world_seed,
        Field::Address => &form.address,
    };
    let focused = form.focus == Some(field);
    label(parent, ctx, caption, 18.0, DIM);
    parent
        .spawn((
            Interaction::default(),
            Act::Focus(field),
            Node {
                height: px(44),
                padding: UiRect::horizontal(px(12)),
                align_items: AlignItems::Center,
                border: UiRect::all(px(2)),
                border_radius: BorderRadius::all(px(4)),
                ..default()
            },
            BackgroundColor(FIELD),
            BorderColor::all(if focused { ACCENT } else { BUTTON }),
        ))
        .with_children(|f| {
            if value.is_empty() && !focused {
                f.spawn((Text::new(placeholder), ctx.font.text(20.0), TextColor(DIM)));
            } else {
                let caret = if focused { "|" } else { "" };
                f.spawn((
                    Text::new(format!("{value}{caret}")),
                    ctx.font.text(20.0),
                    TextColor(TEXT),
                ));
            }
        });
}

fn new_world(commands: &mut Commands, ctx: &Ctx) {
    full_screen(commands, BG).with_children(|root| {
        let column = centered_column(root, 480.0);
        root.commands().entity(column).with_children(|c| {
            title(c, ctx, "Новый мир");
            text_field(c, ctx, "Имя", Field::WorldName, "");
            text_field(
                c,
                ctx,
                &format!(
                    "Размер, м (от {} до {})",
                    shared::terrain::MIN_SIZE,
                    shared::terrain::MAX_SIZE
                ),
                Field::WorldSize,
                "",
            );
            text_field(c, ctx, "Зерно", Field::WorldSeed, "случайное");
            c.spawn(Node {
                height: px(8),
                ..default()
            });
            menu_button(c, ctx, "Создать", Act::Create);
            menu_button(c, ctx, "Назад", Act::Back);
            error_line(c, ctx);
        });
    });
}

// ---------- Сетевая игра ----------

fn multiplayer(commands: &mut Commands, ctx: &Ctx) {
    let connecting = ctx.session.and_then(|s| match s.mode {
        Mode::Connect(addr) if !s.connected => Some(format!("Подключение к {addr}…")),
        Mode::Steam(_) if !s.connected => Some("Подключение к другу через Steam…".into()),
        _ => None,
    });
    full_screen(commands, BG).with_children(|root| {
        let column = centered_column(root, 480.0);
        root.commands().entity(column).with_children(|c| {
            title(c, ctx, "Сетевая игра");
            text_field(
                c,
                ctx,
                "Адрес сервера или Steam ID друга",
                Field::Address,
                "например 192.168.1.10:5000",
            );
            c.spawn(Node {
                height: px(8),
                ..default()
            });
            if let Some(text) = connecting {
                label(c, ctx, text, 18.0, DIM);
                menu_button(c, ctx, "Отмена", Act::Back);
            } else {
                menu_button(c, ctx, "Подключиться", Act::Connect);
                menu_button(c, ctx, "Назад", Act::Back);
            }
            error_line(c, ctx);
        });
    });
}

// ---------- Пауза ----------

fn pause(commands: &mut Commands, ctx: &Ctx) {
    let steam_host = ctx.session.is_some_and(|s| s.steam_host);
    side_panel(commands).with_children(|c| {
        title(c, ctx, "Пауза");
        menu_button(c, ctx, "Продолжить", Act::Resume);
        if steam_host {
            menu_button(c, ctx, "Пригласить друга (Steam)", Act::OpenInvite);
        }
        menu_button(c, ctx, "Настройки", Act::OpenSettings);
        menu_button(c, ctx, "Главное меню", Act::MainMenu);
        menu_button(c, ctx, "Выйти на рабочий стол", Act::Quit);
    });
}

/// Пауза: друзья из Steam, кнопка у каждого, кто в сети.
fn invite(commands: &mut Commands, ctx: &Ctx) {
    side_panel(commands).with_children(|c| {
        title(c, ctx, "Пригласить друга");
        if let Some(id) = ctx.steam_id {
            label(c, ctx, format!("Твой Steam ID: {id}"), 16.0, DIM);
        }
        let online: Vec<_> = ctx.form.friends.iter().filter(|f| f.online).collect();
        if online.is_empty() {
            label(c, ctx, "Нет друзей в сети.", 18.0, DIM);
        }
        c.spawn((
            Scrollable,
            ScrollPosition(Vec2::ZERO),
            Node {
                flex_direction: FlexDirection::Column,
                row_gap: px(6),
                max_height: vh(55),
                overflow: Overflow::scroll_y(),
                ..default()
            },
        ))
        .with_children(|list| {
            for friend in online {
                list.spawn((
                    Interaction::default(),
                    Act::Invite(friend.id),
                    ButtonColors::PLAIN,
                    BackgroundColor(BUTTON),
                    Node {
                        height: px(40),
                        padding: UiRect::horizontal(px(14)),
                        align_items: AlignItems::Center,
                        flex_shrink: 0.0,
                        border_radius: BorderRadius::all(px(4)),
                        ..default()
                    },
                ))
                .with_children(|b| {
                    b.spawn((Text::new(friend.name.clone()), ctx.font.text(18.0), TextColor(TEXT)));
                });
            }
        });
        if let Some(notice) = &ctx.form.notice {
            label(c, ctx, notice.clone(), 18.0, ACCENT);
        }
        menu_button(c, ctx, "Назад", Act::Back);
    });
}

/// Панель слева поверх игры (пауза и приглашение).
fn side_panel<'a>(commands: &'a mut Commands) -> EntityCommands<'a> {
    commands
        .spawn((
            MenuRoot,
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                top: px(0),
                width: px(380),
                max_width: percent(100),
                height: percent(100),
                padding: UiRect::horizontal(px(32)),
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::Center,
                row_gap: px(10),
                ..default()
            },
            BackgroundColor(PANEL),
            GlobalZIndex(10),
        ))
}

// ---------- Настройки ----------

fn settings_screen(commands: &mut Commands, ctx: &Ctx, in_game: bool) {
    let bg = if in_game { OVERLAY } else { BG };
    let tab = ctx.form.tab;
    full_screen(commands, bg).with_children(|root| {
        root.spawn(Node {
            width: percent(100),
            height: percent(100),
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center,
            padding: UiRect::axes(px(16), px(24)),
            row_gap: px(16),
            ..default()
        })
        .with_children(|page| {
            // Вкладки.
            page.spawn(Node {
                column_gap: px(6),
                flex_wrap: FlexWrap::Wrap,
                justify_content: JustifyContent::Center,
                ..default()
            })
            .with_children(|tabs| {
                for t in Tab::ALL {
                    let colors = if t == tab {
                        ButtonColors::ACTIVE
                    } else {
                        ButtonColors::PLAIN
                    };
                    tabs.spawn((
                        Interaction::default(),
                        Act::Tab(t),
                        colors,
                        BackgroundColor(colors.normal),
                        Node {
                            height: px(40),
                            padding: UiRect::horizontal(px(22)),
                            align_items: AlignItems::Center,
                            border_radius: BorderRadius::all(px(4)),
                            ..default()
                        },
                    ))
                    .with_children(|b| {
                        b.spawn((Text::new(t.label()), ctx.font.bold(20.0), TextColor(TEXT)));
                    });
                }
            });

            // Строки вкладки.
            page.spawn((
                Scrollable,
                ScrollPosition(Vec2::new(0.0, ctx.scroll)),
                Node {
                    width: px(860),
                    max_width: percent(100),
                    flex_grow: 1.0,
                    flex_basis: px(0),
                    flex_direction: FlexDirection::Column,
                    row_gap: px(4),
                    overflow: Overflow::scroll_y(),
                    ..default()
                },
            ))
            .with_children(|rows| match tab {
                Tab::Game => {
                    toggle_row(rows, ctx, "Показывать интерфейс", Toggle::ShowHud);
                    toggle_row(rows, ctx, "Показывать прицел", Toggle::ShowCrosshair);
                    choice_row(rows, ctx, "Язык", Choice::Language);
                }
                Tab::Controls => {
                    choice_row(rows, ctx, "Чувствительность мыши", Choice::Sensitivity);
                    for control in Control::ALL {
                        binding_row(rows, ctx, control);
                    }
                }
                Tab::Graphics => {
                    choice_row(rows, ctx, "Качество", Choice::Quality);
                    choice_row(rows, ctx, "Разрешение", Choice::Resolution);
                    toggle_row(rows, ctx, "Полный экран", Toggle::Fullscreen);
                    toggle_row(rows, ctx, "Вертикальная синхронизация (VSync)", Toggle::Vsync);
                    choice_row(rows, ctx, "Лимит FPS", Choice::FpsLimit);
                    toggle_row(rows, ctx, "Показывать FPS", Toggle::ShowFps);
                }
                Tab::Sound => {
                    choice_row(rows, ctx, "Общая громкость", Choice::Volume);
                }
            });

            // Подсказки клавиш.
            let hint = if ctx.form.rebinding.is_some() {
                "Нажми клавишу или кнопку мыши      Delete — стереть      Esc — отмена"
            } else if tab == Tab::Controls {
                "Клик по клавише — назначить другую      Esc — назад"
            } else {
                "Esc — назад"
            };
            page.spawn(Node {
                width: px(860),
                max_width: percent(100),
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                ..default()
            })
            .with_children(|bar| {
                bar.spawn((Text::new(hint), ctx.font.text(16.0), TextColor(DIM)));
                small_button(bar, ctx, "Назад", Some(Act::Back), 110.0, ButtonColors::PLAIN);
            });
        });
    });
}

fn row<'a>(parent: &'a mut ChildSpawnerCommands, act: Option<Act>) -> EntityCommands<'a> {
    let mut e = parent.spawn((
        Node {
            min_height: px(48),
            padding: UiRect::horizontal(px(16)),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::SpaceBetween,
            column_gap: px(12),
            flex_shrink: 0.0,
            border_radius: BorderRadius::all(px(4)),
            ..default()
        },
        BackgroundColor(ROW),
    ));
    if let Some(act) = act {
        e.insert((Interaction::default(), act, ButtonColors {
            normal: ROW,
            ..ButtonColors::ROW
        }));
    }
    e
}

/// Строка с галочкой: клик по всей строке переключает.
fn toggle_row(parent: &mut ChildSpawnerCommands, ctx: &Ctx, text: &str, toggle: Toggle) {
    let on = toggle.get(ctx.settings);
    row(parent, Some(Act::Toggle(toggle))).with_children(|r| {
        r.spawn((Text::new(text), ctx.font.text(20.0), TextColor(TEXT)));
        r.spawn((
            Node {
                width: px(26),
                height: px(26),
                border: UiRect::all(px(2)),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                border_radius: BorderRadius::all(px(4)),
                ..default()
            },
            BorderColor::all(if on { ACCENT } else { DIM }),
        ))
        .with_children(|b| {
            if on {
                b.spawn((
                    Node {
                        width: px(14),
                        height: px(14),
                        border_radius: BorderRadius::all(px(2)),
                        ..default()
                    },
                    BackgroundColor(ACCENT),
                ));
            }
        });
    });
}

/// Строка со значением и стрелками.
fn choice_row(parent: &mut ChildSpawnerCommands, ctx: &Ctx, text: &str, choice: Choice) {
    let enabled = choice.enabled(ctx.settings);
    let value = choice.value(ctx.settings);
    row(parent, None).with_children(|r| {
        r.spawn((
            Text::new(text),
            ctx.font.text(20.0),
            TextColor(if enabled { TEXT } else { DIM }),
        ));
        r.spawn(Node {
            align_items: AlignItems::Center,
            column_gap: px(6),
            ..default()
        })
        .with_children(|ctl| {
            let arrow = |dir| enabled.then_some(Act::Step(choice, dir));
            small_button(ctl, ctx, "‹", arrow(-1), 36.0, ButtonColors::PLAIN);
            ctl.spawn((
                Node {
                    width: px(170),
                    justify_content: JustifyContent::Center,
                    ..default()
                },
                children![(
                    Text::new(value),
                    ctx.font.text(20.0),
                    TextColor(if enabled { TEXT } else { DIM }),
                )],
            ));
            small_button(ctl, ctx, "›", arrow(1), 36.0, ButtonColors::PLAIN);
        });
    });
}

/// Строка действия и две клавиши для него.
fn binding_row(parent: &mut ChildSpawnerCommands, ctx: &Ctx, control: Control) {
    let slots = ctx.settings.bindings.get(control);
    row(parent, None).with_children(|r| {
        r.spawn((Text::new(control.label()), ctx.font.text(20.0), TextColor(TEXT)));
        r.spawn(Node {
            column_gap: px(6),
            ..default()
        })
        .with_children(|keys| {
            for (slot, binding) in slots.into_iter().enumerate() {
                let waiting = ctx.form.rebinding == Some((control, slot));
                let text = if waiting {
                    "…".to_string()
                } else {
                    binding.map(|b| b.label()).unwrap_or_else(|| "—".into())
                };
                let colors = if waiting {
                    ButtonColors::ACTIVE
                } else {
                    ButtonColors::PLAIN
                };
                small_button(keys, ctx, &text, Some(Act::Rebind(control, slot)), 150.0, colors);
            }
        });
    });
}
