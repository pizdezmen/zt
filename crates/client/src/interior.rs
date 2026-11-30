//! Что внутри домов рядом с камерой: мебель и свет.
//!
//! Мебель стоит там же, где её коробки в физике ([`shared::houses::house_blocks`]),
//! но рисуется отдельно от сетки дома и только у ближних домов ([`VIEW`]):
//! снаружи издалека её всё равно не видно. Модели берутся из
//! [`FURNITURE_MODEL`] (сцена с именем вида мебели, сетка в единичном кубе,
//! см. tools/convert_synty_furniture.py) и растягиваются по размеру вида. Если
//! файла нет или в нём нет такого вида, вместо модели цветная коробка.
//!
//! Свет: в каждой комнате ближних домов одна лампа под потолком без теней.
//! Тени от сотни ламп стоили бы дорого, а без них лампа немного светит и через
//! стены; ламп на экране не больше, чем комнат в домах в [`VIEW`] от камеры.

use bevy::{
    gltf::Gltf,
    platform::collections::{HashMap, HashSet},
    prelude::*,
};
use shared::houses::{HouseGrid, furniture_def, house_furniture, house_transform};
use shared::terrain::{BuiltFor, Plan, Terrain};
use worldgen::building::{CELL, STOREY, WALL_HEIGHT};
use worldgen::furniture::FurnitureCatalog;

use crate::camera::GameCamera;

/// Модели мебели (собираются локально, в git не лежат).
pub const FURNITURE_MODEL: &str = "furniture/furniture.glb";
/// Мебель и свет у домов не дальше, м.
const VIEW: f32 = 48.0;
/// Запас, чтобы дом на границе не появлялся и не пропадал туда-сюда, м.
const HYSTERESIS: f32 = 12.0;
/// Сколько домов обставлять за кадр.
const MAX_PER_FRAME: usize = 4;
/// Яркость лампы, лм.
const LAMP_LUMENS: f32 = 60_000.0;
/// Лампа ниже потолка на, м.
const LAMP_DROP: f32 = 0.3;

pub struct InteriorPlugin;

impl Plugin for InteriorPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Interiors>()
            .add_systems(Startup, load_models)
            .add_systems(
                Update,
                (
                    forget_old_world,
                    stream_interiors
                        .run_if(resource_exists::<Terrain>)
                        .run_if(resource_exists::<Plan>),
                )
                    .chain(),
            );
    }
}

#[derive(Resource)]
struct FurnitureGltf(Handle<Gltf>);

#[derive(Resource, Default)]
struct Interiors {
    grid: Option<HouseGrid>,
    loaded: HashMap<u32, Entity>,
    /// Коробка 1×1×1 и материал на каждый вид мебели (если нет модели).
    boxes: Option<(Handle<Mesh>, Vec<Handle<StandardMaterial>>)>,
}

fn model_exists() -> bool {
    let base = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::current_exe().ok()?.parent().map(Into::into))
        .unwrap_or_default();
    base.join(crate::assets_dir())
        .join(FURNITURE_MODEL)
        .exists()
}

fn load_models(asset_server: Res<AssetServer>, mut commands: Commands) {
    if model_exists() {
        commands.insert_resource(FurnitureGltf(asset_server.load(FURNITURE_MODEL)));
    } else {
        warn!(
            "Нет {FURNITURE_MODEL}, мебель будет коробками (см. tools/convert_synty_furniture.py)."
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn stream_interiors(
    plan: Res<Plan>,
    camera: Single<&Transform, With<GameCamera>>,
    gltf: Option<Res<FurnitureGltf>>,
    gltfs: Res<Assets<Gltf>>,
    asset_server: Res<AssetServer>,
    mut state: ResMut<Interiors>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut commands: Commands,
) {
    if plan.houses.is_empty() {
        return;
    }
    // Модели ещё грузятся: подождём, чтобы не ставить коробки на миг.
    let models = match &gltf {
        Some(g) => match gltfs.get(&g.0) {
            Some(models) => Some(models),
            None if asset_server.load_state(&g.0).is_failed() => None,
            None => return,
        },
        None => None,
    };
    let state = &mut *state;
    let (cube, colors) = state
        .boxes
        .get_or_insert_with(|| {
            let colors = FurnitureCatalog::builtin()
                .kinds
                .iter()
                .map(|d| {
                    materials.add(StandardMaterial {
                        base_color: Color::srgb(d.color.0, d.color.1, d.color.2),
                        perceptual_roughness: 0.9,
                        ..default()
                    })
                })
                .collect();
            (meshes.add(Cuboid::new(1.0, 1.0, 1.0)), colors)
        })
        .clone();

    let cam = camera.translation;
    state.loaded.retain(|&i, e| {
        let keep = plan.houses[i as usize].distance(cam.x, cam.z) <= VIEW + HYSTERESIS;
        if !keep {
            commands.entity(*e).despawn();
        }
        keep
    });

    let mut near = HashSet::new();
    state
        .grid
        .as_ref()
        .expect("сетка вместе с планом")
        .near(cam.x, cam.z, VIEW, &mut near);
    let mut wanted: Vec<(f32, u32)> = near
        .into_iter()
        .filter(|i| !state.loaded.contains_key(i))
        .map(|i| (plan.houses[i as usize].distance(cam.x, cam.z), i))
        .filter(|&(d, _)| d <= VIEW)
        .collect();
    wanted.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    for &(_, i) in wanted.iter().take(MAX_PER_FRAME) {
        let house = &plan.houses[i as usize];
        let layout = house.building();
        let root = commands
            .spawn((
                Name::new("Interior"),
                house_transform(house),
                Visibility::default(),
            ))
            .id();
        for (_, f, _) in house_furniture(house) {
            let Some(def) = furniture_def(f.kind) else {
                continue;
            };
            let scene = models.and_then(|m| m.named_scenes.get(def.key.as_str()));
            let child = match scene {
                // Перед модели в +Z, сетка в кубе x, z ∈ [-0.5, 0.5], y ∈ [0, 1].
                Some(scene) => commands.spawn((
                    WorldAssetRoot(scene.clone()),
                    Transform::from_xyz(f.x, f.y, f.z)
                        .with_rotation(Quat::from_rotation_y(
                            (f.front.0 as f32).atan2(f.front.1 as f32),
                        ))
                        .with_scale(Vec3::new(def.size.0, def.size.2, def.size.1)),
                )),
                None => commands.spawn((
                    Mesh3d(cube.clone()),
                    MeshMaterial3d(colors[f.kind as usize].clone()),
                    Transform::from_xyz(f.x, f.y + f.height / 2.0, f.z)
                        .with_scale(Vec3::new(f.size_x, f.height, f.size_z)),
                )),
            }
            .id();
            commands.entity(root).add_child(child);
        }
        // Лампа в каждой комнате каждого этажа.
        let rooms = layout.floors.iter().enumerate().flat_map(|(floor, plan)| {
            plan.rooms.iter().map(move |room| (floor as f32 * STOREY, room))
        });
        for (floor_y, room) in rooms {
            let r = room.rect;
            let (w, d) = (r.width() as f32 * CELL, r.depth() as f32 * CELL);
            let lamp = commands
                .spawn((
                    PointLight {
                        color: Color::srgb(1.0, 0.9, 0.75),
                        intensity: LAMP_LUMENS,
                        range: w.max(d) + 2.0,
                        shadow_maps_enabled: false,
                        ..default()
                    },
                    Transform::from_xyz(
                        (r.x0 + r.x1) as f32 * CELL / 2.0,
                        floor_y + WALL_HEIGHT - LAMP_DROP,
                        (r.z0 + r.z1) as f32 * CELL / 2.0,
                    ),
                ))
                .id();
            commands.entity(root).add_child(lamp);
        }
        state.loaded.insert(i, root);
    }
}

/// Мир сменился или вышли в меню: обстановку прошлого мира убираем.
fn forget_old_world(
    terrain: Option<Res<Terrain>>,
    plan: Option<Res<Plan>>,
    mut built: Local<BuiltFor>,
    mut state: ResMut<Interiors>,
    mut commands: Commands,
) {
    if !built.changed(terrain.as_deref(), plan.as_deref()) {
        return;
    }
    for (_, e) in state.loaded.drain() {
        commands.entity(e).despawn();
    }
    state.grid = plan.map(|p| HouseGrid::new(&p.0));
}
