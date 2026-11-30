//! Значки вещей для ячеек инвентаря и быстрых слотов.
//!
//! Откуда берутся:
//! - У оружия есть модель (`assets/weapons/<model>.glb`): значок рисуется
//!   из неё при запуске игры. Модель ставится в сторону на свой слой
//!   отрисовки, на неё сбоку смотрит своя камера, которая рисует в картинку
//!   128×128 с прозрачным фоном. Через несколько кадров модель и камера
//!   убираются, картинка остаётся.
//! - У остальных вещей модели нет: плоские значки нарисованы заранее
//!   (`assets/icons/<key>.png`, исходник `tools/icons/make_icons.py`) и
//!   встроены в игру при сборке, как каталог предметов.
//! - Нет ни того, ни другого (новая вещь без значка, нет файла модели):
//!   в ячейке, как раньше, название вещи.

use std::collections::HashMap;

use bevy::asset::RenderAssetUsages;
use bevy::camera::{RenderTarget, ScalingMode, visibility::RenderLayers};
use bevy::camera::primitives::Aabb;
use bevy::image::{CompressedImageFormats, ImageSampler, ImageType};
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use shared::inventory::{ItemCatalog, ItemId};

use crate::weapon::{model_exists, weapon_file};

/// Сторона значка, px.
const ICON_PX: u32 = 128;
/// Слой отрисовки, который видят только камеры значков.
const ICON_LAYER: usize = 7;
/// Сколько кадров камера рисует модель, прежде чем её убрать.
const RENDER_FRAMES: u32 = 4;
/// Где ставить модели: далеко внизу, по одной через 10 м.
const ICON_STAGE: Vec3 = Vec3::new(0.0, -2000.0, 0.0);

/// Нарисованные заранее значки: ключ вещи и картинка.
const DRAWN: &[(&str, &[u8])] = &[
    ("water", include_bytes!("../../../assets/icons/water.png")),
    ("canned_food", include_bytes!("../../../assets/icons/canned_food.png")),
    ("bandage", include_bytes!("../../../assets/icons/bandage.png")),
    ("medkit", include_bytes!("../../../assets/icons/medkit.png")),
    ("ammo_9mm", include_bytes!("../../../assets/icons/ammo_9mm.png")),
    ("ammo_45", include_bytes!("../../../assets/icons/ammo_45.png")),
    ("ammo_556", include_bytes!("../../../assets/icons/ammo_556.png")),
    ("ammo_762", include_bytes!("../../../assets/icons/ammo_762.png")),
    ("ammo_12g", include_bytes!("../../../assets/icons/ammo_12g.png")),
    ("flashlight", include_bytes!("../../../assets/icons/flashlight.png")),
    ("matches", include_bytes!("../../../assets/icons/matches.png")),
    ("nails", include_bytes!("../../../assets/icons/nails.png")),
    ("cloth", include_bytes!("../../../assets/icons/cloth.png")),
    ("cap", include_bytes!("../../../assets/icons/cap.png")),
    ("jacket", include_bytes!("../../../assets/icons/jacket.png")),
    ("gloves", include_bytes!("../../../assets/icons/gloves.png")),
    ("boots", include_bytes!("../../../assets/icons/boots.png")),
    ("backpack_hiking", include_bytes!("../../../assets/icons/backpack_hiking.png")),
    ("backpack_small", include_bytes!("../../../assets/icons/backpack_small.png")),
];

pub struct ItemIconsPlugin;

impl Plugin for ItemIconsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ItemIcons>()
            .add_systems(Startup, (load_drawn, start_renders))
            .add_systems(Update, (mark_layers, frame_cameras, finish_renders).chain());
    }
}

/// Значки вещей по номеру. Нет значка = в ячейке пишется название.
#[derive(Resource, Default)]
pub struct ItemIcons(HashMap<ItemId, Handle<Image>>);

impl ItemIcons {
    pub fn get(&self, item: ItemId) -> Option<Handle<Image>> {
        self.0.get(&item).cloned()
    }
}

fn load_drawn(catalog: Res<ItemCatalog>, mut icons: ResMut<ItemIcons>, mut images: ResMut<Assets<Image>>) {
    for &(key, bytes) in DRAWN {
        let Some(def) = catalog.by_key(key) else { continue };
        match Image::from_buffer(
            bytes,
            ImageType::Extension("png"),
            CompressedImageFormats::NONE,
            true,
            ImageSampler::linear(),
            RenderAssetUsages::RENDER_WORLD,
        ) {
            Ok(image) => {
                icons.0.insert(def.id, images.add(image));
            }
            Err(e) => warn!("Значок {key}: {e}"),
        }
    }
}

/// Модель, из которой рисуется значок, и её камера.
#[derive(Component)]
struct IconModel {
    camera: Entity,
    /// Сколько кадров камера уже рисует (с тех пор как навели).
    frames: Option<u32>,
    /// Рамка модели в прошлом кадре: наводим, когда перестала меняться
    /// (части модели появляются не в один кадр).
    last: Option<(Vec3, Vec3)>,
}

#[derive(Component)]
struct IconLight;

fn start_renders(
    mut commands: Commands,
    catalog: Res<ItemCatalog>,
    asset_server: Res<AssetServer>,
    mut images: ResMut<Assets<Image>>,
    mut icons: ResMut<ItemIcons>,
) {
    let layer = RenderLayers::layer(ICON_LAYER);
    let mut n = 0;
    for def in catalog.iter() {
        let Some(gun) = &def.gun else { continue };
        if icons.0.contains_key(&def.id) || !model_exists(&gun.model) {
            continue;
        }
        let image = images.add(Image::new_target_texture(
            ICON_PX,
            ICON_PX,
            TextureFormat::Rgba8Unorm,
            Some(TextureFormat::Rgba8UnormSrgb),
        ));
        let at = ICON_STAGE + Vec3::X * 10.0 * n as f32;
        n += 1;
        // Камера пока выключена: включится, когда модель загрузится и её
        // можно будет навести.
        let camera = commands
            .spawn((
                Name::new("IconCamera"),
                Camera3d::default(),
                Camera {
                    order: -10,
                    is_active: false,
                    clear_color: ClearColorConfig::Custom(Color::NONE),
                    ..default()
                },
                RenderTarget::Image(image.clone().into()),
                Projection::Orthographic(OrthographicProjection::default_3d()),
                Transform::from_translation(at + Vec3::Z * 5.0),
                layer.clone(),
            ))
            .id();
        commands.spawn((
            Name::new("IconModel"),
            IconModel { camera, frames: None, last: None },
            WorldAssetRoot(asset_server.load(GltfAssetLabel::Scene(0).from_asset(weapon_file(&gun.model)))),
            Transform::from_translation(at),
            Visibility::default(),
            layer.clone(),
        ));
        icons.0.insert(def.id, image);
    }
    if n > 0 {
        // Свет только для слоя значков: спереди-сверху, без теней.
        commands.spawn((
            IconLight,
            DirectionalLight {
                illuminance: 9000.0,
                shadow_maps_enabled: false,
                ..default()
            },
            Transform::from_xyz(1.0, 2.0, 3.0).looking_at(Vec3::ZERO, Vec3::Y),
            layer,
        ));
    }
}

/// Части загруженной модели получают слой значков (сам по себе слой детям
/// не передаётся).
fn mark_layers(
    mut commands: Commands,
    models: Query<Entity, With<IconModel>>,
    children: Query<&Children>,
    unmarked: Query<(), Without<RenderLayers>>,
) {
    for model in &models {
        for e in children.iter_descendants(model) {
            if unmarked.contains(e) {
                commands.entity(e).insert(RenderLayers::layer(ICON_LAYER));
            }
        }
    }
}

/// Модель загрузилась: ставим камеру сбоку так, чтобы модель заняла кадр.
/// Смотрим вдоль самой тонкой стороны модели (у оружия это бок).
fn frame_cameras(
    mut models: Query<(Entity, &mut IconModel)>,
    children: Query<&Children>,
    meshes: Query<(Option<&Aabb>, &GlobalTransform), With<Mesh3d>>,
    mut cameras: Query<(&mut Camera, &mut Transform, &mut Projection)>,
) {
    for (model, mut icon) in &mut models {
        if icon.frames.is_some() {
            continue;
        }
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = Vec3::splat(f32::MIN);
        let mut any = false;
        let mut waiting = false;
        for e in children.iter_descendants(model) {
            let Ok((aabb, global)) = meshes.get(e) else { continue };
            let Some(aabb) = aabb else {
                waiting = true;
                continue;
            };
            let (c, h) = (Vec3::from(aabb.center), Vec3::from(aabb.half_extents));
            for corner in 0..8 {
                let sign = Vec3::new(
                    if corner & 1 == 0 { -1.0 } else { 1.0 },
                    if corner & 2 == 0 { -1.0 } else { 1.0 },
                    if corner & 4 == 0 { -1.0 } else { 1.0 },
                );
                let p = global.transform_point(c + h * sign);
                lo = lo.min(p);
                hi = hi.max(p);
            }
            any = true;
        }
        if !any || waiting {
            continue;
        }
        if icon.last != Some((lo, hi)) {
            icon.last = Some((lo, hi));
            continue;
        }
        let Ok((mut camera, mut transform, mut projection)) = cameras.get_mut(icon.camera) else { continue };
        let center = (lo + hi) / 2.0;
        let size = hi - lo;
        // Смотрим вдоль самой тонкой оси; верх = Y, если смотрим не сверху.
        let (look, up, a, b) = if size.x <= size.y && size.x <= size.z {
            (Vec3::X, Vec3::Y, size.z, size.y)
        } else if size.z <= size.y {
            (Vec3::Z, Vec3::Y, size.x, size.y)
        } else {
            (Vec3::Y, Vec3::Z, size.x, size.z)
        };
        // Длинное (винтовка) кладём наискосок: так оно крупнее в квадрате.
        let (along, across) = (a.max(b), a.min(b));
        let (roll, fit) = if along > 2.5 * across {
            let r = 35f32.to_radians();
            (r, along * r.cos() + across * r.sin())
        } else {
            (0.0, along)
        };
        let span = fit * 1.1;
        *transform = Transform::from_translation(center + look * (span + 2.0)).looking_at(center, up);
        transform.rotate_local_z(roll);
        *projection = Projection::Orthographic(OrthographicProjection {
            scaling_mode: ScalingMode::Fixed {
                width: span,
                height: span,
            },
            near: 0.0,
            far: span * 2.0 + 8.0,
            ..OrthographicProjection::default_3d()
        });
        camera.is_active = true;
        icon.frames = Some(0);
    }
}

/// Камера нарисовала значок: убираем модель и камеру, картинка остаётся.
fn finish_renders(
    mut commands: Commands,
    mut models: Query<(Entity, &mut IconModel)>,
    lights: Query<Entity, With<IconLight>>,
) {
    let mut left = 0;
    for (model, mut icon) in &mut models {
        left += 1;
        let Some(frames) = icon.frames.as_mut() else { continue };
        *frames += 1;
        if *frames > RENDER_FRAMES {
            commands.entity(icon.camera).despawn();
            commands.entity(model).despawn();
            left -= 1;
        }
    }
    if left == 0 {
        for light in &lights {
            commands.entity(light).despawn();
        }
    }
}
