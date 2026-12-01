//! Чтение и запись файлов RON мира: сохранения, изменения по кускам.

use std::path::Path;

use bevy::prelude::*;
use serde::Serialize;

/// Прочитать RON. Нет файла: `None`. Файл битый: тоже `None`, а сам файл
/// откладывается в сторону (`.broken`), чтобы следующее сохранение его не
/// затёрло.
pub fn read_ron<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let text = std::fs::read_to_string(path).ok()?;
    match ron::from_str(&text) {
        Ok(value) => Some(value),
        Err(e) => {
            error!("Не читается {}: {e}. Файл отложен в сторону.", path.display());
            set_aside(path);
            None
        }
    }
}

/// Отложить файл в сторону (`.broken`), чтобы следующая запись его не затёрла.
pub fn set_aside(path: &Path) {
    let mut broken = path.as_os_str().to_owned();
    broken.push(".broken");
    let _ = std::fs::rename(path, broken);
}

/// Записать RON: сначала во временный файл, потом переименование, чтобы
/// при падении посреди записи старый файл остался целым.
pub fn write_ron<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = ron::ser::to_string_pretty(value, ron::ser::PrettyConfig::default())
        .map_err(std::io::Error::other)?;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}
