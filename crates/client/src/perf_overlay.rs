//! Экран замеров производительности (F3, клавиша меняется в настройках).
//!
//! Цифры собирает `shared::perf` раз в секунду. Верхний блок — этот процесс:
//! в одиночной игре сервер работает внутри игры, и его движение, физика и
//! сеть входят сюда же. Нижний блок — выделенный сервер, к которому
//! подключились: он присылает свои замеры раз в секунду.

use std::time::{Duration, Instant};

use bevy::prelude::*;
use lightyear::prelude::{MessageReceiver, MessageSystems};
use shared::TICK_DURATION;
use shared::perf::{Part, PerfReport};

use crate::settings::{Control, Settings};
use crate::ui::UiFont;

pub struct PerfOverlayPlugin;

impl Plugin for PerfOverlayPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PerfOverlay>()
            .init_resource::<ServerPerf>()
            .add_systems(Startup, spawn_overlay)
            .add_systems(PreUpdate, receive_server_perf.after(MessageSystems::Receive))
            .add_systems(Update, (toggle_overlay, update_overlay).chain());
    }
}

/// Показан ли экран замеров.
#[derive(Resource, Default)]
struct PerfOverlay(bool);

/// Последние замеры выделенного сервера и когда они пришли.
#[derive(Resource, Default)]
struct ServerPerf(Option<(PerfReport, Instant)>);

/// Замеры сервера старше этого не показываем: связь пропала или вышли в меню.
const SERVER_REPORT_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Component)]
struct OverlayRoot;

/// Блок экрана: 0 — этот процесс, 1 — сервер.
#[derive(Component, Clone, Copy)]
struct Section(usize);

#[derive(Component, Clone, Copy, PartialEq)]
enum Slot {
    Header,
    Labels,
    Avg,
    Max,
    Footer,
}

fn spawn_overlay(mut commands: Commands, font: Res<UiFont>) {
    let color = TextColor(Color::srgba(1.0, 1.0, 1.0, 0.92));
    let dim = TextColor(Color::srgba(1.0, 1.0, 1.0, 0.6));
    let size = 14.0;
    commands
        .spawn((
            OverlayRoot,
            Node {
                position_type: PositionType::Absolute,
                left: px(8),
                top: px(28),
                flex_direction: FlexDirection::Column,
                row_gap: px(10),
                padding: UiRect::all(px(8)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.6)),
            // Поверх меню.
            GlobalZIndex(100),
            Visibility::Hidden,
        ))
        .with_children(|root| {
            for section in 0..2 {
                root.spawn((
                    Section(section),
                    Node {
                        flex_direction: FlexDirection::Column,
                        row_gap: px(4),
                        ..default()
                    },
                ))
                .with_children(|s| {
                    s.spawn((Section(section), Slot::Header, Text::new(""), font.text(size), color));
                    s.spawn(Node {
                        flex_direction: FlexDirection::Row,
                        column_gap: px(14),
                        ..default()
                    })
                    .with_children(|row| {
                        row.spawn((Section(section), Slot::Labels, Text::new(""), font.text(size), color));
                        for slot in [Slot::Avg, Slot::Max] {
                            row.spawn((
                                Section(section),
                                slot,
                                Text::new(""),
                                font.text(size),
                                color,
                                TextLayout::justify(Justify::Right),
                            ));
                        }
                    });
                    s.spawn((Section(section), Slot::Footer, Text::new(""), font.text(size), dim));
                });
            }
        });
}

fn toggle_overlay(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    settings: Res<Settings>,
    mut overlay: ResMut<PerfOverlay>,
    mut root: Single<&mut Visibility, With<OverlayRoot>>,
) {
    if settings
        .bindings
        .just_pressed(Control::PerfOverlay, &keys, &mouse)
    {
        overlay.0 = !overlay.0;
    }
    let wanted = if overlay.0 {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
    if **root != wanted {
        **root = wanted;
    }
}

fn receive_server_perf(
    mut receivers: Query<&mut MessageReceiver<PerfReport>>,
    mut server: ResMut<ServerPerf>,
) {
    for mut receiver in &mut receivers {
        for report in receiver.receive() {
            server.0 = Some((report, Instant::now()));
        }
    }
}

fn update_overlay(
    overlay: Res<PerfOverlay>,
    local: Res<PerfReport>,
    server: Res<ServerPerf>,
    mut sections: Query<(&Section, &mut Visibility), Without<Slot>>,
    mut texts: Query<(&Section, &Slot, &mut Text)>,
    mut shown: Local<Option<Instant>>,
) {
    if !overlay.0 {
        *shown = None;
        return;
    }
    // Цифры меняются раз в секунду, переписываем текст так же.
    if !local.is_changed() && !server.is_changed() && shown.is_some() {
        return;
    }
    *shown = Some(Instant::now());

    let server = server
        .0
        .as_ref()
        .filter(|(_, at)| at.elapsed() < SERVER_REPORT_TIMEOUT)
        .map(|(report, _)| report);
    for (section, mut visibility) in &mut sections {
        let wanted = if section.0 == 1 && server.is_none() {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
        if *visibility != wanted {
            *visibility = wanted;
        }
    }

    let local_text = local_section(&local);
    let server_text = server.map(server_section);
    for (section, slot, mut text) in &mut texts {
        let Some(content) = (match section.0 {
            0 => Some(&local_text),
            _ => server_text.as_ref(),
        }) else {
            continue;
        };
        let value = match slot {
            Slot::Header => &content.header,
            Slot::Labels => &content.labels,
            Slot::Avg => &content.avg,
            Slot::Max => &content.max,
            Slot::Footer => &content.footer,
        };
        if text.0 != *value {
            text.0.clone_from(value);
        }
    }
}

/// Текст одного блока.
struct SectionText {
    header: String,
    labels: String,
    avg: String,
    max: String,
    footer: String,
}

/// Таблица по частям: название, в среднем, самый долгий кадр.
fn parts_table(report: &PerfReport, work_label: &str) -> (String, String, String) {
    let mut labels = vec!["мс".to_string(), work_label.to_string()];
    let mut avg = vec!["ср.".to_string(), format!("{:.2}", report.work.avg_ms)];
    let mut max = vec!["макс".to_string(), format!("{:.2}", report.work.max_ms)];
    for part in Part::ALL {
        let time = report.part(part);
        labels.push(format!("  {}", part.label()));
        avg.push(format!("{:.2}", time.avg_ms));
        max.push(format!("{:.2}", time.max_ms));
    }
    labels.push("  Остальное".into());
    avg.push(format!("{:.2}", report.other_avg_ms()));
    max.push(String::new());
    (labels.join("\n"), avg.join("\n"), max.join("\n"))
}

fn kb(bytes_per_sec: f32) -> String {
    format!("{:.1} КБ/с", bytes_per_sec / 1024.0)
}

fn machine_line(report: &PerfReport) -> String {
    let memory = report
        .memory_mb
        .map_or("…".into(), |m| format!("{m:.0} МБ"));
    let cpu = report
        .cpu_percent
        .map_or("…".into(), |c| format!("{c:.0}%"));
    format!(
        "Игроков {}, зомби {}, сущностей {}\nСеть: отправлено {} ({:.0} пак./с), принято {} ({:.0} пак./с)\nПамять {memory}, процессор {cpu}",
        report.players,
        report.zombies,
        report.entities,
        kb(report.sent_bytes_per_sec),
        report.sent_packets_per_sec,
        kb(report.received_bytes_per_sec),
        report.received_packets_per_sec,
    )
}

fn local_section(report: &PerfReport) -> SectionText {
    let header = format!(
        "Замеры — эта игра\nКадров {:.0}/с, между кадрами {:.1} мс (макс {:.1})",
        report.frames_per_sec, report.interval_avg_ms, report.interval_max_ms,
    );
    let (labels, avg, max) = parts_table(report, "Работа кадра");
    let footer = format!(
        "Тиков {:.1}/с, тик (движение + физика) {:.2} мс, макс {:.2}\n{}",
        report.ticks_per_sec,
        report.tick_avg_ms,
        report.tick_max_ms,
        machine_line(report),
    );
    SectionText {
        header,
        labels,
        avg,
        max,
        footer,
    }
}

fn server_section(report: &PerfReport) -> SectionText {
    let budget = TICK_DURATION.as_secs_f32() * 1000.0;
    let header = format!(
        "Сервер\nТик {:.2} мс (макс {:.2}) из {budget:.1}, нагрузка {:.0}%, тиков {:.1}/с",
        report.work.avg_ms,
        report.work.max_ms,
        report.work.avg_ms / budget * 100.0,
        report.ticks_per_sec,
    );
    let (labels, avg, max) = parts_table(report, "Тик целиком");
    SectionText {
        header,
        labels,
        avg,
        max,
        footer: machine_line(report),
    }
}
