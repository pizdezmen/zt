//! Рельеф мира в игре: ресурс [`Terrain`] и передача рельефа по сети.
//!
//! Сам генератор и всё о высотах живут в крейте `worldgen`
//! ([`worldgen::terrain`]); здесь только то, что нужно Bevy и lightyear.

use std::sync::Arc;

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

pub use worldgen::terrain::*;

/// Готовый рельеф: настройки и сетка высот. Ресурс есть и на сервере, и у
/// клиента. Внутри `Arc`, поэтому копировать его дёшево (например, в фоновые
/// задачи, которые строят куски земли).
#[derive(Resource, Clone, Debug)]
pub struct Terrain(pub Arc<TerrainData>);

impl std::ops::Deref for Terrain {
    type Target = TerrainData;
    fn deref(&self) -> &TerrainData {
        &self.0
    }
}

impl Terrain {
    pub fn new(data: TerrainData) -> Self {
        Self(Arc::new(data))
    }
}

// --- Передача рельефа по сети ---

/// Кусок файла рельефа. Сервер шлёт файл подключившемуся игроку кусками,
/// клиент собирает их и создаёт у себя ресурс [`Terrain`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TerrainPiece {
    pub index: u32,
    pub total: u32,
    pub bytes: Vec<u8>,
}

/// Размер одного куска, байт.
pub const PIECE_SIZE: usize = 16 * 1024;

/// Канал для рельефа: надёжный, по порядку.
pub struct TerrainChannel;

/// Куски, которые клиент уже получил.
#[derive(Resource, Default)]
pub struct TerrainDownload {
    pieces: Vec<Option<Vec<u8>>>,
}

/// Собирает куски рельефа, пришедшие с сервера. Когда пришли все, создаёт
/// ресурс [`Terrain`]. На сервере сообщений нет, система ничего не делает.
pub fn receive_terrain(
    mut receivers: Query<&mut lightyear::prelude::MessageReceiver<TerrainPiece>>,
    mut download: ResMut<TerrainDownload>,
    mut commands: Commands,
) {
    for mut receiver in &mut receivers {
        for piece in receiver.receive() {
            let total = piece.total as usize;
            if download.pieces.len() != total {
                download.pieces = vec![None; total];
            }
            if let Some(slot) = download.pieces.get_mut(piece.index as usize) {
                *slot = Some(piece.bytes);
            }
            if !download.pieces.is_empty() && download.pieces.iter().all(Option::is_some) {
                let bytes: Vec<u8> = download.pieces.drain(..).flatten().flatten().collect();
                match TerrainData::from_bytes(&bytes) {
                    Ok(data) => {
                        info!(
                            "Рельеф получен: мир {} м, зерно {}",
                            data.settings.size, data.settings.seed
                        );
                        commands.insert_resource(Terrain::new(data));
                    }
                    Err(e) => error!("Рельеф с сервера не прочитан: {e}"),
                }
            }
        }
    }
}
