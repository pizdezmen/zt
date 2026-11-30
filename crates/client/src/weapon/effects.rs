//! Эффекты: вспышка у дула, отдача затвора, кровь и пыль.

use super::*;

/// Вспышка у дула: светящийся шарик и свет на пару кадров.
#[derive(Component)]
pub(super) struct Flash(f32);

pub(super) fn spawn_flash(commands: &mut Commands, assets: &WeaponAssets, at: Vec3) {
    commands.spawn((
        Name::new("MuzzleFlash"),
        Flash(FLASH_SECS),
        Mesh3d(assets.flash.0.clone()),
        MeshMaterial3d(assets.flash.1.clone()),
        Transform::from_translation(at),
        PointLight {
            color: Color::srgb(1.0, 0.8, 0.5),
            intensity: 60_000.0,
            range: 8.0,
            shadow_maps_enabled: false,
            ..default()
        },
    ));
}

pub(super) fn fade_flashes(time: Res<Time>, mut flashes: Query<(Entity, &mut Flash)>, mut commands: Commands) {
    for (entity, mut flash) in &mut flashes {
        flash.0 -= time.delta_secs();
        if flash.0 <= 0.0 {
            commands.entity(entity).despawn();
        }
    }
}

/// Затвор отскакивает назад (+Z модели) и возвращается.
pub(super) fn kick_slides(time: Res<Time>, mut slides: Query<(&mut Slide, &mut Transform)>) {
    for (mut slide, mut transform) in &mut slides {
        if slide.kick <= 0.0 {
            continue;
        }
        slide.kick = (slide.kick - time.delta_secs()).max(0.0);
        let k = slide.kick / SLIDE_SECS;
        transform.translation = slide.rest + Vec3::Z * SLIDE_KICK * k;
    }
}

/// Кусочки крови или пыли: летят, падают, пропадают.
#[derive(Component)]
pub(super) struct Particle {
    velocity: Vec3,
    life: f32,
}

pub(super) fn spawn_burst(
    commands: &mut Commands,
    look: &(Handle<Mesh>, Handle<StandardMaterial>),
    at: Vec3,
    toward: Vec3,
    count: usize,
    rng: &mut Rng,
) {
    for _ in 0..count {
        let r = Vec3::new(rng.unit() - 0.5, rng.unit() - 0.5, rng.unit() - 0.5) * 2.0;
        let velocity = (toward * 1.5 + r) * 1.8 + Vec3::Y * 1.0;
        commands.spawn((
            Particle {
                velocity,
                life: 0.4 + rng.unit() * 0.4,
            },
            Mesh3d(look.0.clone()),
            MeshMaterial3d(look.1.clone()),
            Transform::from_translation(at).with_scale(Vec3::splat(0.6 + rng.unit() * 0.8)),
        ));
    }
}

pub(super) fn move_particles(
    time: Res<Time>,
    mut particles: Query<(Entity, &mut Particle, &mut Transform)>,
    mut commands: Commands,
) {
    let dt = time.delta_secs();
    for (entity, mut p, mut transform) in &mut particles {
        p.life -= dt;
        if p.life <= 0.0 {
            commands.entity(entity).despawn();
            continue;
        }
        p.velocity.y -= shared::GRAVITY * dt;
        transform.translation += p.velocity * dt;
    }
}

