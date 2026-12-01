//! Схема порядка систем: какие системы в какой фазе тика стоят и что за чем
//! идёт. Рисует [bevy_mod_debugdump](https://github.com/jakobhellermann/bevy_mod_debugdump).
//!
//! Запуск: `cargo run --release -- --dump-schedules` (или
//! `--dump-schedules папка`). Игра не открывается: собирается так же, как
//! для игры, пишет схемы в папку (по умолчанию `schedules/`) и выходит.
//! Сервер внутри игры тот же, что и выделенный, поэтому его системы тоже
//! попадают в схему.
//!
//! На каждое расписание два файла `.dot`: `имя.dot` только наши системы
//! (крейты game, server, shared) и `имя-all.dot` со всеми системами Bevy и
//! lightyear. Если на компьютере есть Graphviz (`dot`), рядом сразу кладутся
//! картинки `.svg`, их можно открыть в браузере. Без Graphviz `.dot` можно
//! вставить на <https://dreampuf.github.io/GraphvizOnline>.

use std::path::{Path, PathBuf};
use std::process::Command;

use bevy::ecs::schedule::InternedScheduleLabel;
use bevy::prelude::*;
use bevy_mod_debugdump::schedule_graph::Settings;

/// Флаг запуска.
const FLAG: &str = "--dump-schedules";
/// Папка по умолчанию.
const DEFAULT_DIR: &str = "schedules";
/// Наши крейты: по началу имени системы отбираются «только наши».
const OUR_CRATES: [&str; 3] = ["game::", "server::", "shared::"];

/// Папка, если игру запустили с [`FLAG`].
pub fn requested() -> Option<PathBuf> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let i = args.iter().position(|a| a == FLAG)?;
    let dir = args.get(i + 1).filter(|a| !a.starts_with("--")).map_or(DEFAULT_DIR, String::as_str);
    Some(PathBuf::from(dir))
}

/// Пишет схемы всех расписаний собранной игры в `dir`. Вызывать вместо `app.run()`.
pub fn write(app: &mut App, dir: &Path) {
    // Часть плагинов добавляет системы только здесь, как при обычном запуске.
    app.finish();
    app.cleanup();
    std::fs::create_dir_all(dir).unwrap_or_else(|e| panic!("Не создать папку {}: {e}", dir.display()));

    // Пустые расписания (служебные метки физики и т. п.) пропускаем.
    let mut labels: Vec<InternedScheduleLabel> = app
        .world()
        .resource::<Schedules>()
        .iter()
        .filter(|(_, schedule)| schedule.systems_len() > 0)
        .map(|(_, schedule)| schedule.label())
        .collect();
    labels.sort_by_key(|label| format!("{label:?}"));

    let has_graphviz = Command::new("dot").arg("-V").output().is_ok();
    for label in labels {
        let name = format!("{label:?}");
        let all = bevy_mod_debugdump::schedule_graph_dot(app, label, &Settings::default());
        let ours = bevy_mod_debugdump::schedule_graph_dot(
            app,
            label,
            &Settings::default().filter_in_crates(&OUR_CRATES),
        );
        for (file, dot) in [(name.clone(), ours), (format!("{name}-all"), all)] {
            let path = dir.join(format!("{file}.dot"));
            std::fs::write(&path, dot).unwrap_or_else(|e| panic!("Не записать {}: {e}", path.display()));
            if has_graphviz {
                to_svg(&path);
            }
        }
    }
    println!("Схемы записаны в {}", dir.display());
    if !has_graphviz {
        println!("Graphviz (dot) не найден: .svg не сделаны. Открыть .dot: https://dreampuf.github.io/GraphvizOnline");
    }
}

fn to_svg(dot: &Path) {
    let svg = dot.with_extension("svg");
    let ok = Command::new("dot").arg("-Tsvg").arg(dot).arg("-o").arg(&svg).status().is_ok_and(|s| s.success());
    if !ok {
        eprintln!("Graphviz не смог нарисовать {}", dot.display());
    }
}

