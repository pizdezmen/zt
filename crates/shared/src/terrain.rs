//! Рельеф мира в игре: ресурс [`Terrain`] и передача рельефа по сети.
//!
//! Сам генератор и всё о высотах живут в крейте `worldgen`
//! ([`worldgen::terrain`]); здесь только то, что нужно Bevy и lightyear.

use std::sync::Arc;

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

pub use worldgen::plan::WorldPlan;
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

/// План мира: вода, дороги, место появления. Ресурс есть и на сервере, и у
/// клиента; у старых миров пустой.
#[derive(Resource, Clone, Debug, Default)]
pub struct Plan(pub Arc<WorldPlan>);

impl std::ops::Deref for Plan {
    type Target = WorldPlan;
    fn deref(&self) -> &WorldPlan {
        &self.0
    }
}

impl Plan {
    pub fn new(plan: WorldPlan) -> Self {
        Self(Arc::new(plan))
    }
}

/// Рельеф и план одним файлом для передачи по сети: длина файла рельефа
/// (4 байта), файл рельефа, файл плана.
pub fn pack_world(terrain: &TerrainData, plan: &WorldPlan) -> Vec<u8> {
    let t = terrain.to_bytes();
    let mut out = Vec::with_capacity(t.len() + 4);
    out.extend_from_slice(&(t.len() as u32).to_le_bytes());
    out.extend_from_slice(&t);
    out.extend_from_slice(&plan.to_bytes());
    out
}

/// Обратно к рельефу и плану.
pub fn unpack_world(bytes: &[u8]) -> Result<(TerrainData, WorldPlan), String> {
    let (len, rest) = bytes.split_at_checked(4).ok_or("файл мира обрезан")?;
    let len = u32::from_le_bytes(len.try_into().unwrap()) as usize;
    let (t, p) = rest.split_at_checked(len).ok_or("файл мира обрезан")?;
    let terrain = TerrainData::from_bytes(t).map_err(|e| e.to_string())?;
    let plan = WorldPlan::from_bytes(p).map_err(|e| e.to_string())?;
    Ok((terrain, plan))
}

// --- Передача рельефа по сети ---

/// Кусок файла мира ([`pack_world`]). Сервер шлёт файл подключившемуся
/// игроку кусками, клиент собирает их и создаёт у себя ресурсы [`Terrain`]
/// и [`Plan`].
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
                match unpack_world(&bytes) {
                    Ok((data, plan)) => {
                        info!(
                            "Рельеф получен: мир {} м, зерно {}, рек {}, дорог {}",
                            data.settings.size,
                            data.settings.seed,
                            plan.rivers.len(),
                            plan.roads.len()
                        );
                        commands.insert_resource(Terrain::new(data));
                        commands.insert_resource(Plan::new(plan));
                    }
                    Err(e) => error!("Рельеф с сервера не прочитан: {e}"),
                }
            }
        }
    }
}
