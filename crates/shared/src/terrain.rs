//! Рельеф мира в игре: ресурс [`Terrain`] и передача рельефа по сети.
//!
//! Сам генератор и всё о высотах живут в крейте `worldgen`
//! ([`worldgen::terrain`]); здесь только то, что нужно Bevy и lightyear.

use std::sync::Arc;

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

pub use worldgen::index::PlanIndex;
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
/// клиента; у старых миров пустой. Рядом раскладка плана по месту
/// ([`PlanIndex`]: вода, дороги, дома, мосты рядом с точкой).
#[derive(Resource, Clone)]
pub struct Plan(pub Arc<WorldPlan>, pub Arc<PlanIndex>);

impl std::fmt::Debug for Plan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::ops::Deref for Plan {
    type Target = WorldPlan;
    fn deref(&self) -> &WorldPlan {
        &self.0
    }
}

impl Default for Plan {
    /// Пустой план (мир без воды, дорог и домов).
    fn default() -> Self {
        let plan = WorldPlan::default();
        let index = PlanIndex::new(&plan, 2);
        Self(Arc::new(plan), Arc::new(index))
    }
}

impl Plan {
    /// План мира с рельефом `terrain` (нужен размер сетки высот).
    pub fn new(plan: WorldPlan, terrain: &TerrainData) -> Self {
        let index = PlanIndex::new(&plan, terrain.points);
        Self(Arc::new(plan), Arc::new(index))
    }

    pub fn index(&self) -> &PlanIndex {
        &self.1
    }

    /// Уровень воды над точкой (озеро или река), если она есть.
    pub fn water_level(&self, x: f32, z: f32) -> Option<f32> {
        self.1.water_level(&self.0, x, z)
    }
}

/// Для какого мира что-то построено (куски земли, дома, дороги, карта).
///
/// Одно правило на всех: мир сменился или ушёл (вышли в меню, ресурсы
/// [`Terrain`] и [`Plan`] убраны) = построенное для прошлого мира
/// выбрасывается. Система, которая это проверяет, должна работать и без
/// мира (без `run_if(resource_exists)`), иначе в меню она не заметит ухода.
#[derive(Default, Clone, Debug)]
pub struct BuiltFor(Option<(Arc<TerrainData>, Arc<WorldPlan>)>);

impl BuiltFor {
    /// Сверяет с текущим миром и запоминает его. `true`: мир не тот, что в
    /// прошлый раз, всё построенное надо выбросить.
    pub fn changed(&mut self, terrain: Option<&Terrain>, plan: Option<&Plan>) -> bool {
        let now = terrain.zip(plan).map(|(t, p)| (t.0.clone(), p.0.clone()));
        let same = match (&self.0, &now) {
            (Some((t0, p0)), Some((t1, p1))) => Arc::ptr_eq(t0, t1) && Arc::ptr_eq(p0, p1),
            (None, None) => true,
            _ => false,
        };
        self.0 = now;
        !same
    }

    /// Мир, для которого строим сейчас (`None` в меню).
    pub fn world(&self) -> Option<(&Arc<TerrainData>, &Arc<WorldPlan>)> {
        self.0.as_ref().map(|(t, p)| (t, p))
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

/// Рельеф по сети: сервер шлёт его кусками подключившемуся игроку.
pub fn register(app: &mut App) {
    use lightyear::prelude::*;
    app.add_channel::<TerrainChannel>(ChannelSettings {
        mode: ChannelMode::OrderedReliable(ReliableSettings::default()),
        ..default()
    })
    .add_direction(NetworkDirection::ServerToClient);
    app.register_message::<TerrainPiece>()
        .add_direction(NetworkDirection::ServerToClient);
}

/// Приём рельефа у клиента (на сервере сообщений нет, ничего не делает).
pub fn plugin(app: &mut App) {
    app.init_resource::<TerrainDownload>().add_systems(
        PreUpdate,
        receive_terrain.after(lightyear::prelude::MessageSystems::Receive),
    );
}

/// Куски, которые клиент уже получил.
#[derive(Resource, Default)]
pub struct TerrainDownload {
    pieces: Vec<Option<Vec<u8>>>,
}

/// Собирает куски рельефа, пришедшие с сервера. Когда пришли все, создаёт
/// ресурс [`Terrain`]. На сервере сообщений нет, система ничего не делает.
fn receive_terrain(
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
                        let plan = Plan::new(plan, &data);
                        commands.insert_resource(Terrain::new(data));
                        commands.insert_resource(plan);
                    }
                    Err(e) => error!("Рельеф с сервера не прочитан: {e}"),
                }
            }
        }
    }
}
