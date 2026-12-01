//! Рельеф и план мира: сервер отдаёт их файлом каждому подключившемуся,
//! кусками, чтобы не забить канал.

use std::sync::Arc;

use bevy::prelude::*;
use lightyear::connection::client::Connected;
use lightyear::connection::host::HostClient;
use lightyear::prelude::server::*;
use lightyear::prelude::*;
use shared::terrain::{PIECE_SIZE, Plan, Terrain, TerrainChannel, TerrainPiece, pack_world};
use shared::tick::Tick;

/// Сколько кусков рельефа отправлять одному игроку за тик.
const PIECES_PER_FRAME: usize = 4;

pub fn plugin(app: &mut App) {
    app.add_observer(start_upload)
        .add_systems(FixedUpdate, upload_terrain.in_set(Tick::Send));
}

/// Файл мира (рельеф и план), который сервер отдаёт игрокам.
#[derive(Resource, Clone)]
pub struct TerrainFile(pub Arc<Vec<u8>>);

/// Кладёт рельеф и план мира в сервер. Вызывать до запуска.
pub fn insert_terrain(world: &mut World, terrain: Terrain, plan: Plan) {
    world.insert_resource(TerrainFile(Arc::new(pack_world(&terrain, &plan))));
    world.insert_resource(terrain);
    world.insert_resource(plan);
}

/// Подключился не хозяин своей игры: шлём ему рельеф. Хозяин живёт в
/// одном процессе с сервером, рельеф у него уже есть.
fn start_upload(
    trigger: On<Add<Connected>>,
    clients: Query<Has<HostClient>, With<ClientOf>>,
    mut commands: Commands,
) {
    if clients.get(trigger.entity).is_ok_and(|host| !host) {
        commands.entity(trigger.entity).insert(TerrainUpload { next: 0 });
    }
}

/// Игроку ещё отправляется рельеф: следующий кусок.
#[derive(Component)]
struct TerrainUpload {
    next: usize,
}

/// Шлёт рельеф кусками, по несколько за тик, чтобы не забить канал.
fn upload_terrain(
    file: Option<Res<TerrainFile>>,
    mut uploads: Query<(Entity, &mut TerrainUpload, &mut MessageSender<TerrainPiece>)>,
    mut commands: Commands,
) {
    let Some(file) = file else { return };
    let pieces: Vec<&[u8]> = file.0.chunks(PIECE_SIZE).collect();
    let total = pieces.len() as u32;
    for (entity, mut upload, mut sender) in &mut uploads {
        let end = (upload.next + PIECES_PER_FRAME).min(pieces.len());
        for index in upload.next..end {
            sender.send::<TerrainChannel>(TerrainPiece {
                index: index as u32,
                total,
                bytes: pieces[index].to_vec(),
            });
        }
        upload.next = end;
        if end == pieces.len() {
            commands.entity(entity).remove::<TerrainUpload>();
        }
    }
}
