//! Числа баланса из `assets/*.ron` (правило 9 в `docs/architecture.md`).
//!
//! Файлы вшиты в игру и в сервер при сборке, поэтому у всех одни и те же
//! числа. Каждая механика держит свой файл и свою структуру, здесь только
//! общее чтение.

use serde::de::DeserializeOwned;

/// Прочитать вшитый файл `assets/<name>`. Файл битый: игра не запустится и
/// скажет, что не так (это ошибка сборки, а не игрока).
pub fn builtin<T: DeserializeOwned>(name: &str, text: &str) -> T {
    ron::from_str(text).unwrap_or_else(|e| panic!("assets/{name}: {e}"))
}

/// Объявить вшитый файл чисел: `stats()` отдаёт прочитанное (читается один
/// раз, при первом обращении).
#[macro_export]
macro_rules! builtin_stats {
    ($fn_name:ident, $ty:ty, $file:literal) => {
        #[doc = concat!("Числа из `assets/", $file, "`.")]
        pub fn $fn_name() -> &'static $ty {
            static STATS: std::sync::LazyLock<$ty> = std::sync::LazyLock::new(|| {
                $crate::data::builtin($file, include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/", $file)))
            });
            &STATS
        }
    };
}
