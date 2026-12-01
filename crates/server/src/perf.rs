//! Замеры сервера: игрокам раз в секунду (F3), в лог выделенного сервера.

use bevy::prelude::*;
use lightyear::connection::host::HostClient;
use lightyear::prelude::server::*;
use lightyear::prelude::*;
use shared::perf::{Part, PerfChannel, PerfReport};

pub fn plugin(app: &mut App) {
    app.add_systems(Update, send_perf.run_if(resource_changed::<PerfReport>));
}

/// Раз в секунду шлёт игрокам свои замеры (у них на экране по F3).
/// Своему игроку в одиночной игре не нужно: он видит те же цифры напрямую.
fn send_perf(
    report: Res<PerfReport>,
    mut senders: Query<&mut MessageSender<PerfReport>, (With<ClientOf>, Without<HostClient>)>,
) {
    for mut sender in &mut senders {
        sender.send::<PerfChannel>(report.clone());
    }
}

/// Как часто сервер пишет замеры в лог, секунд.
const LOG_EVERY: u32 = 5;

/// Пишет замеры в лог раз в [`LOG_EVERY`] секунд (выделенный сервер; в
/// одиночной игре те же цифры на экране по F3). Самый долгий тик берётся
/// за все эти секунды, а не за последнюю.
pub fn log_perf(report: Res<PerfReport>, mut count: Local<u32>, mut worst: Local<f32>) {
    *worst = worst.max(report.work.max_ms);
    *count += 1;
    if *count < LOG_EVERY {
        return;
    }
    *count = 0;
    let budget = shared::TICK_DURATION.as_secs_f32() * 1000.0;
    let parts: Vec<String> = Part::ALL
        .iter()
        .map(|&part| format!("{} {:.2}", part.label(), report.part(part).avg_ms))
        .collect();
    let memory = report.memory_mb.map_or("?".into(), |m| format!("{m:.0} МБ"));
    let cpu = report.cpu_percent.map_or("?".into(), |c| format!("{c:.0}%"));
    info!(
        "Замеры: тик {:.2} мс (макс {:.2}) из {budget:.1}, нагрузка {:.0}%, тиков {:.1}/с | мс: {} | игроков {}, зомби {}, сущностей {} | сеть: отправлено {:.1} КБ/с, принято {:.1} КБ/с | память {memory}, процессор {cpu}",
        report.work.avg_ms,
        *worst,
        report.work.avg_ms / budget * 100.0,
        report.ticks_per_sec,
        parts.join(", "),
        report.players,
        report.zombies,
        report.entities,
        report.sent_bytes_per_sec / 1024.0,
        report.received_bytes_per_sec / 1024.0,
    );
    *worst = 0.0;
}
