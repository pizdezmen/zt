//! Тик одного персонажа по шагам: сон, стоим ли на земле, позы и действия,
//! куда хочет идти, вверх и вниз, протащить тело по миру, не провалиться под
//! рельеф, итог тика, уснуть.

use super::*;

/// Один тик одного персонажа.
#[allow(clippy::too_many_arguments)]
pub(super) fn step_character(
    world: &BodyWorld,
    terrain: Option<&Terrain>,
    plan: Option<&Plan>,
    is_bot: bool,
    dt: f32,
    delta: core::time::Duration,
    input: &PlayerInput,
    idle: bool,
    mut rest: Option<Mut<Rest>>,
    mut state: Mut<MotionState>,
    mut facing: Mut<Facing>,
    mut velocity: Mut<Velocity>,
    mut position: Mut<SimPosition>,
    mut previous: Mut<PreviousSim>,
    mut handled: Mut<HandledPresses>,
    limits: MoveLimits,
    mut used: Option<Mut<MoveUsed>>,
) {
    if stays_asleep(rest.as_mut(), idle, &mut previous, position.0, facing.0) {
        return;
    }
    *previous = PreviousSim {
        position: position.0,
        facing: facing.0,
    };
    let state = &mut *state;
    let facing = &mut *facing;

    // --- Вода ---
    let water_here = |p: Vec3| -> Option<WaterHere> {
        terrain.zip(plan).and_then(|(t, pl)| water_at(t, pl, p.x, p.z))
    };
    let water = water_here(position.0);
    let swimming = is_swimming(water, position.0.y);
    if swimming {
        // Вплавь только стоя и без разовых действий.
        state.stance = Stance::Standing;
        state.action = None;
    }

    // --- Дешёвый шаг ---
    // Зомби, который идёт по голой земле (рядом ни стен, ни стволов, ни
    // машин, ни воды), не трогает физику: высота и склон берутся прямо из
    // рельефа. Это в десятки раз дешевле бросков формы, а клиент зомби не
    // считает (только рисует), так что расхождений с ним нет. Игроки всегда
    // идут полным шагом (их ещё и предсказывает клиент).
    let open = is_bot
        && water.is_none()
        && velocity.0.y <= 0.0
        && state.air_time == 0.0
        && state.stance == Stance::Standing
        && state.action.is_none()
        && terrain.is_some_and(|t| (position.0.y - t.height(position.0.x, position.0.z)).abs() <= OPEN_ON_TERRAIN)
        && world.open_ground(position.0);
    let open_normal = terrain
        .filter(|_| open)
        .map(|t| t.normal(position.0.x, position.0.z))
        .filter(|n| n.y >= MAX_SLOPE_DEGREES.to_radians().cos());
    let open = open_normal.is_some();

    // --- Стоим ли на земле ---
    let ground = match open_normal {
        Some(n) => Dir3::new(n).ok().map(|n| (n, 0.0)),
        None => world.find_ground(state, facing.0, position.0, GROUND_PROBE),
    }
    .filter(|_| velocity.0.y <= 0.0 && !swimming);
    let on_ground = ground.is_some();

    let fresh = handled.take_new(input.presses);
    let move_dir = input.move_dir.clamp_length_max(1.0);
    let has_move = move_dir.length_squared() > 0.01;
    let sprinting = has_move
        && input.sprint
        && !swimming
        && !input.aiming
        && state.stance == Stance::Standing
        && state.action.is_none()
        && on_ground
        // Механики могут запретить бег (выдохся, сломана нога).
        && limits.can_sprint;
    let mut spent = 0.0;

    // --- Позы и разовые действия ---
    if on_ground {
        change_stance(&world, state, facing, &fresh, sprinting, move_dir, position.0);
        spent = start_requested_action(state, facing, &fresh, move_dir, limits.effort);
    }
    if let Some(used) = &mut used {
        **used = MoveUsed {
            stepped: true,
            sprinted: sprinting,
            effort: spent,
        };
    }
    let takeoff = advance_action(state, dt, has_move);

    // --- Куда хочет идти (по горизонтали) ---
    let mut intent = wanted_motion(state, facing.0, input, sprinting, move_dir, has_move);
    if swimming {
        intent.velocity = move_dir * SWIM_SPEED;
        intent.moving = intent.moving.map(|(_, dir)| (Gait::Walk, dir));
    } else if let Some(w) = water {
        // Вброд: чем глубже, тем медленнее.
        intent.velocity *= wading_factor(w.level, position.0.y);
    }
    facing.0 = turn_towards(facing.0, intent.facing, intent.turn_rate * dt).normalize_or(facing.0);
    let accel = if on_ground || swimming { ACCELERATION } else { AIR_ACCELERATION };
    let blend = 1.0 - (-accel * dt).exp();
    let horizontal = velocity.0.xz().lerp(intent.velocity, blend);

    // --- Вверх и вниз ---
    let vertical = match water.filter(|_| swimming) {
        // Вплавь тело держится у поверхности: всплывает или опускается к ней.
        Some(w) => {
            let vy = ((float_feet(w.level) - position.0.y) / dt)
                .clamp(-FLOAT_SPEED_DOWN, FLOAT_SPEED_UP);
            Vertical {
                grounded: false,
                during: vy,
                after: 0.0,
            }
        }
        None => vertical_motion(takeoff, on_ground, velocity.0.y, dt),
    };

    // --- Протаскиваем тело по миру ---
    let body = body_shape(state.stance, state.action.map(|a| a.action), facing.0, state.ground_up);
    // По голой земле: шаг по рельефу, если туда не круче, чем можно идти.
    let open_step = terrain.filter(|_| open && takeoff.is_none()).and_then(|t| {
        let to = position.0.xz() + horizontal * dt;
        let normal = t.normal(to.x, to.y);
        (normal.y >= MAX_SLOPE_DEGREES.to_radians().cos())
            .then(|| (Vec3::new(to.x, t.height(to.x, to.y), to.y), normal))
    });
    let (mut feet, mut new_velocity) = match open_step {
        Some((feet, _)) => (feet, Vec3::new(horizontal.x, 0.0, horizontal.y)),
        None => world.slide(&body, position.0, ground, horizontal, vertical, delta),
    };
    if let Some(terrain) = terrain {
        stay_on_terrain(terrain, &mut feet, &mut new_velocity);
    }
    // Зомби не плавают: в глубокую воду не заходят (выйти из неё могут).
    if is_bot {
        let depth = |p: Vec3| water_here(p).map_or(0.0, |w| w.depth);
        let next = depth(feet);
        if next > ZOMBIE_MAX_DEPTH && next > depth(position.0) {
            feet = position.0;
            new_velocity.x = 0.0;
            new_velocity.z = 0.0;
        }
    }
    position.0 = feet;
    velocity.0 = new_velocity;

    // --- Итог тика и сон ---
    let mut airborne = match open_step {
        Some((_, normal)) => {
            state.air_time = 0.0;
            state.ground_up = normal;
            state.speed = velocity.0.xz().length();
            false
        }
        None => world.settle(&body, terrain, state, feet, velocity.0, dt),
    };
    if swimming {
        airborne = false;
        state.air_time = 0.0;
    }
    state.swimming = swimming;
    state.moving = intent.moving;
    if let Some(rest) = &mut rest
        && idle
        && !airborne
        && state.action.is_none()
        && velocity.0.length_squared() < 1e-6
    {
        // Встал на землю и замер: засыпает до следующего ввода.
        velocity.0 = Vec3::ZERO;
        state.speed = 0.0;
        rest.asleep = true;
        rest.fresh = true;
    }
}

/// Мир, по которому ходят тела: запросы к физике и их настройки.
pub(super) struct BodyWorld<'a, 'w, 's> {
    pub(super) move_and_slide: &'a MoveAndSlide<'w, 's>,
    pub(super) config: MoveAndSlideConfig,
    pub(super) filter: SpatialQueryFilter,
}

/// Объём тела в нынешней позе: форма, её центр относительно ступней, поворот.
pub(super) type BodyShape = (Collider, Vec3, Quat);

/// Вертикаль на этот тик: стоит ли на земле после тика, скорость вверх
/// в среднем за тик и в конце тика.
pub(super) struct Vertical {
    grounded: bool,
    during: f32,
    after: f32,
}

/// Куда персонаж хочет идти и смотреть на этом тике.
pub(super) struct Intent {
    /// Скорость по горизонтали (X, Z), м/с.
    velocity: Vec2,
    moving: Option<(Gait, MoveDir)>,
    facing: Vec2,
    turn_rate: f32,
}

impl BodyWorld<'_, '_, '_> {
    /// Вокруг тела, стоящего ступнями в `feet`, нет ничего, кроме земли:
    /// ни стен и полов домов, ни стволов, ни мостов, ни машин (ближе
    /// [`OPEN_REACH`] вбок и [`OPEN_BELOW`] вниз). Сначала по рамкам в дереве
    /// Avian, потом точно по форме: рамка дома или куска с деревьями большая,
    /// а стены и стволы в ней могут быть далеко.
    fn open_ground(&self, feet: Vec3) -> bool {
        let half = Vec3::new(
            BODY_RADIUS + OPEN_REACH,
            (STANDING_HEIGHT + OPEN_BELOW) / 2.0,
            BODY_RADIUS + OPEN_REACH,
        );
        let center = feet + Vec3::Y * (half.y - OPEN_BELOW);
        let probe = avian3d::parry::shape::Cuboid::new(half);
        let probe_pose = avian3d::parry::math::Pose::from_parts(center, Quat::IDENTITY);
        let mut open = true;
        self.move_and_slide.spatial_query.aabb_intersections_with_aabb_callback(
            ColliderAabb::new(center, half),
            |entity| {
                let Ok((collider, position, rotation, layers)) = self.move_and_slide.colliders.get(entity) else {
                    return true;
                };
                if !self.filter.test(entity, layers.copied().unwrap_or_default()) {
                    return true;
                }
                let shape = collider.shape_scaled();
                // Рельеф: по нему и идём.
                if shape.as_heightfield().is_some() {
                    return true;
                }
                let pose = avian3d::parry::math::Pose::from_parts(position.0, rotation.0);
                let touches = avian3d::parry::query::intersection_test(&probe_pose, &probe, &pose, shape.as_ref())
                    .map_or(true, |i| i.intersecting);
                if touches {
                    open = false;
                }
                !touches
            },
        );
        open
    }

    /// Земля под телом в нынешней позе ближе `max_distance`.
    fn find_ground(
        &self,
        state: &MotionState,
        facing: Vec2,
        feet: Vec3,
        max_distance: f32,
    ) -> Option<(Dir3, f32)> {
        let (shape, offset, rotation) = body_shape(state.stance, state.action.map(|a| a.action), facing, state.ground_up);
        find_ground(
            self.move_and_slide,
            &shape,
            feet + offset,
            rotation,
            max_distance,
            &self.config,
            &self.filter,
        )
    }

    /// Протаскивает тело по миру с нужной скоростью. Возвращает, где теперь
    /// ступни и какая стала скорость.
    fn slide(
        &self,
        (shape, offset, rotation): &BodyShape,
        feet: Vec3,
        ground: Option<(Dir3, f32)>,
        horizontal: Vec2,
        vertical: Vertical,
        delta: core::time::Duration,
    ) -> (Vec3, Vec3) {
        let mut move_config = self.config.clone();
        if vertical.grounded && let Some((normal, _)) = ground {
            // На земле идём вдоль склона, а не в него.
            move_config.planes.push(normal);
        }
        let wanted = Vec3::new(horizontal.x, vertical.during, horizontal.y);
        let out = self.move_and_slide.move_and_slide(
            shape,
            feet + *offset,
            *rotation,
            wanted,
            delta,
            &move_config,
            &self.filter,
            |_| MoveAndSlideHitResponse::Accept,
        );
        let mut feet = out.position - *offset;
        let mut velocity = out.projected_velocity;
        if vertical.grounded {
            velocity.y = 0.0;
        } else if (velocity.y - vertical.during).abs() < 1e-4 {
            // Ни во что не упёрлись по вертикали.
            velocity.y = vertical.after;
        }

        // Идём вниз по склону или сошли с кочки: остаёмся на земле.
        if vertical.grounded
            && let Some((_, distance)) = find_ground(
                self.move_and_slide,
                shape,
                feet + *offset,
                *rotation,
                GROUND_SNAP,
                &self.config,
                &self.filter,
            )
        {
            feet.y -= distance;
        }
        (feet, velocity)
    }

    /// Итог тика: в воздухе ли персонаж, сколько уже, нормаль земли под ним,
    /// скорость. Возвращает, в воздухе ли он.
    fn settle(
        &self,
        (shape, offset, rotation): &BodyShape,
        terrain: Option<&Terrain>,
        state: &mut MotionState,
        feet: Vec3,
        velocity: Vec3,
        dt: f32,
    ) -> bool {
        let below = find_ground(
            self.move_and_slide,
            shape,
            feet + *offset,
            *rotation,
            GROUND_PROBE,
            &self.config,
            &self.filter,
        );
        let on_terrain = terrain.is_some_and(|t| feet.y <= t.height(feet.x, feet.z) + 0.01);
        let airborne = !((below.is_some() || on_terrain) && velocity.y <= 0.0);
        state.air_time = if airborne { state.air_time + dt } else { 0.0 };
        state.ground_up = below.map_or(Vec3::Y, |(normal, _)| *normal);
        state.speed = velocity.xz().length();
        airborne
    }
}

/// Сон: спящий, которому не дали ввод, стоит, где стоял, и не считается
/// (тогда `true`). Иначе просыпается.
pub(super) fn stays_asleep(
    rest: Option<&mut Mut<Rest>>,
    idle: bool,
    previous: &mut Mut<PreviousSim>,
    position: Vec3,
    facing: Vec2,
) -> bool {
    let Some(rest) = rest else { return false };
    if rest.asleep && idle {
        // `PreviousSim` = нынешнее, чтобы картинка не дёргалась.
        if previous.position != position || previous.facing != facing {
            **previous = PreviousSim { position, facing };
        }
        return true;
    }
    if rest.asleep {
        rest.asleep = false;
    }
    false
}

/// Присесть, лечь, встать (только с земли и не во время действия). Присесть
/// на спринте значит подкат.
pub(super) fn change_stance(
    world: &BodyWorld,
    state: &mut MotionState,
    facing: &mut Facing,
    fresh: &NewPresses,
    sprinting: bool,
    move_dir: Vec2,
    feet: Vec3,
) {
    if fresh.crouch && state.action.is_none() {
        if sprinting {
            start_action(state, facing, Action::Slide, move_dir);
        } else {
            let next = match state.stance {
                Stance::Crouching => Stance::Standing,
                _ => Stance::Crouching,
            };
            try_change_stance(state, next, world.move_and_slide, feet, facing.0, &world.filter);
        }
    }
    if fresh.prone && state.action.is_none() {
        let next = match state.stance {
            Stance::Prone => Stance::Standing,
            _ => Stance::Prone,
        };
        try_change_stance(state, next, world.move_and_slide, feet, facing.0, &world.filter);
    }
}

/// Разовое действие по кнопке (только с земли). Прыжок на бегу становится
/// прыжком с разбега.
pub(super) fn start_requested_action(
    state: &mut MotionState,
    facing: &mut Facing,
    fresh: &NewPresses,
    move_dir: Vec2,
    effort: f32,
) -> f32 {
    let Some(action) = fresh.action else { return 0.0 };
    let can_start = state.action.is_none_or(|a| a.action.cancel_on_move());
    if !can_start {
        return 0.0;
    }
    // Удар стоит сил: не хватает, не бьёт.
    let cost = action.effort_cost();
    if cost > 0.0 && (state.stance != Stance::Standing || effort < cost) {
        return 0.0;
    }
    let action = match action {
        Action::Jump if state.speed > 2.0 => Action::RunningJump,
        other => other,
    };
    match action {
        // Кувырок можно из любой позы, он ставит на ноги.
        Action::Roll => {
            state.stance = Stance::Standing;
            start_action(state, facing, action, move_dir);
        }
        _ if state.stance == Stance::Standing => {
            start_action(state, facing, action, move_dir);
        }
        _ => return 0.0,
    }
    cost
}

/// Время идёт для текущего действия: кончилось ли оно, не прервал ли его
/// игрок. Возвращает скорость вверх, если на этом тике тело отрывается от земли.
pub(super) fn advance_action(state: &mut MotionState, dt: f32, has_move: bool) -> Option<f32> {
    let active = state.action.as_mut()?;
    let mut takeoff = None;
    let before = active.elapsed;
    active.elapsed += dt;
    if let Some((at, speed)) = active.action.takeoff()
        && before < at
        && active.elapsed >= at
    {
        takeoff = Some(speed);
    }
    let cancelled = active.action.cancel_on_move() && has_move;
    if active.elapsed >= active.action.duration() || cancelled {
        state.action = None;
    }
    takeoff
}

/// Куда персонаж хочет идти, с какой скоростью и куда повернуться.
pub(super) fn wanted_motion(
    state: &MotionState,
    facing: Vec2,
    input: &PlayerInput,
    sprinting: bool,
    move_dir: Vec2,
    has_move: bool,
) -> Intent {
    let mut intent = Intent {
        velocity: Vec2::ZERO,
        moving: None,
        facing,
        turn_rate: TURN_RATE,
    };
    if let Some(active) = state.action {
        intent.velocity = facing * active.action.forward_speed();
        return intent;
    }
    let gait = if sprinting {
        Gait::Sprint
    } else if input.walk {
        Gait::Walk
    } else {
        Gait::Run
    };

    // Спринт и ползком: смотрим туда, куда идём. Иначе на курсор.
    let face_move = sprinting || state.stance == Stance::Prone;
    if face_move && has_move {
        intent.facing = move_dir.normalize();
    } else if let Some(aim) = input.aim.filter(|a| a.length_squared() > 0.01) {
        intent.facing = aim.normalize();
    } else if has_move {
        intent.facing = move_dir.normalize();
    }
    if state.stance == Stance::Prone {
        intent.turn_rate = TURN_RATE_PRONE;
    }

    if has_move {
        let dir = if face_move {
            MoveDir::Forward
        } else {
            local_dir(intent.facing, move_dir.normalize())
        };
        let speed = move_speed(state.stance, gait, dir);
        // Ползком двигаемся только туда, куда уже развернулись.
        let along = if state.stance == Stance::Prone {
            facing * move_dir.length() * facing.dot(move_dir.normalize()).max(0.0)
        } else {
            move_dir
        };
        intent.velocity = along * speed;
        intent.moving = Some((gait, dir));
    }
    intent
}

/// Скорость вверх на этот тик: прыжок, стоим или падаем.
///
/// В воздухе за тик тело проходит путь со средней скоростью тика:
/// так высота прыжка точно равна расчётной при любой частоте тиков.
pub(super) fn vertical_motion(takeoff: Option<f32>, on_ground: bool, vy: f32, dt: f32) -> Vertical {
    if let Some(speed) = takeoff.filter(|_| on_ground) {
        Vertical {
            grounded: false,
            during: speed - GRAVITY * dt / 2.0,
            after: speed - GRAVITY * dt,
        }
    } else if on_ground {
        Vertical {
            grounded: true,
            during: 0.0,
            after: 0.0,
        }
    } else {
        Vertical {
            grounded: false,
            during: vy - GRAVITY * dt / 2.0,
            after: vy - GRAVITY * dt,
        }
    }
}

/// Страховка: под рельеф не проваливаемся, даже если кусок земли в
/// физике ещё не успел появиться. Земля неизменяемая, дыр в ней нет.
/// И за край мира не выходим: там ничего нет.
pub(super) fn stay_on_terrain(terrain: &Terrain, feet: &mut Vec3, velocity: &mut Vec3) {
    let floor = terrain.height(feet.x, feet.z);
    if feet.y < floor {
        feet.y = floor;
        velocity.y = velocity.y.max(0.0);
    }
    let clamped = terrain.clamp_to_map(feet.xz());
    if clamped != feet.xz() {
        feet.x = clamped.x;
        feet.z = clamped.y;
        velocity.x = 0.0;
        velocity.z = 0.0;
    }
}

/// Меняет позу, если тело в новой позе помещается (встать под низким
/// потолком нельзя).
pub(super) fn try_change_stance(
    state: &mut MotionState,
    next: Stance,
    move_and_slide: &MoveAndSlide,
    feet: Vec3,
    facing: Vec2,
    filter: &SpatialQueryFilter,
) {
    let (shape, offset, rotation) = body_shape(next, None, facing, state.ground_up);
    // Приподнимаем, чтобы не считать помехой землю под ногами (и на склоне тоже).
    let center = feet + offset + Vec3::Y * 0.15;
    let blocked = !move_and_slide
        .spatial_query
        .shape_intersections(&shape, center, rotation, filter)
        .is_empty();
    if !blocked {
        state.stance = next;
    }
}

pub(super) fn start_action(state: &mut MotionState, facing: &mut Facing, action: Action, move_dir: Vec2) {
    // Кувырок и подкат идут туда, куда жмёт игрок, а не туда, куда он смотрел.
    if action.forward_speed() > 0.0 && move_dir.length_squared() > 0.01 {
        facing.0 = move_dir.normalize();
    }
    state.action_seq = state.action_seq.wrapping_add(1);
    state.action = Some(ActiveAction {
        action,
        elapsed: 0.0,
        seq: state.action_seq,
    });
}
