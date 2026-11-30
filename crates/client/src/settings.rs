//! Настройки игры: что в них есть, файл `settings.ron` и применение.
//!
//! Файл лежит рядом с папкой `saves/` (в папке, из которой запущена игра).
//! Любое изменение настроек сразу применяется и сохраняется в файл.
//! Если в файле нет какого-то поля (например, после обновления игры),
//! берётся значение по умолчанию.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use bevy::{
    audio::{GlobalVolume, Volume},
    diagnostic::FrameTimeDiagnosticsPlugin,
    light::DirectionalLightShadowMap,
    prelude::*,
    window::{MonitorSelection, PresentMode, PrimaryWindow, WindowMode},
};
use serde::{Deserialize, Serialize};

pub const SETTINGS_FILE: &str = "settings.ron";

/// Разрешения окна на выбор.
pub const RESOLUTIONS: [(u32, u32); 6] = [
    (1280, 720),
    (1366, 768),
    (1600, 900),
    (1920, 1080),
    (2560, 1440),
    (3840, 2160),
];

/// Лимит кадров в секунду на выбор, 0 = без лимита.
pub const FPS_LIMITS: [u32; 8] = [0, 30, 60, 90, 120, 144, 165, 240];

pub const MIN_SENSITIVITY: f32 = 0.1;
pub const MAX_SENSITIVITY: f32 = 3.0;

#[derive(Resource, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    // Игра.
    pub show_hud: bool,
    pub show_crosshair: bool,
    pub language: Language,
    // Управление.
    /// Множитель к скорости поворота камеры мышью.
    pub mouse_sensitivity: f32,
    pub bindings: Bindings,
    // Графика.
    pub quality: Quality,
    pub resolution: (u32, u32),
    pub fullscreen: bool,
    pub vsync: bool,
    /// 0 = без лимита.
    pub fps_limit: u32,
    pub show_fps: bool,
    // Звук.
    /// 0..=100.
    pub master_volume: u32,
    /// Мир, в который играли последним (для «Продолжить»).
    pub last_world: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            show_hud: true,
            show_crosshair: true,
            language: Language::Russian,
            mouse_sensitivity: 1.0,
            bindings: Bindings::default(),
            quality: Quality::Medium,
            resolution: (1280, 720),
            fullscreen: false,
            vsync: true,
            fps_limit: 0,
            show_fps: false,
            master_volume: 100,
            last_world: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    Russian,
}

impl Language {
    pub fn label(self) -> &'static str {
        match self {
            Language::Russian => "Русский",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality {
    Low,
    Medium,
    High,
}

impl Quality {
    pub const ALL: [Quality; 3] = [Quality::Low, Quality::Medium, Quality::High];

    pub fn label(self) -> &'static str {
        match self {
            Quality::Low => "Низкое",
            Quality::Medium => "Среднее",
            Quality::High => "Высокое",
        }
    }

    /// Как далеко видно землю, кусков по 64 м от камеры.
    pub fn view_chunks(self) -> i32 {
        match self {
            Quality::Low => 8,
            Quality::Medium => 12,
            Quality::High => 16,
        }
    }
}

/// Что можно назначить на клавиши.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Control {
    Forward,
    Back,
    Left,
    Right,
    Sprint,
    Walk,
    Crouch,
    Prone,
    Jump,
    Roll,
    Punch,
    Kick,
    Throw,
    Wave,
    ThumbsUp,
    Point,
    Drink,
    UseVehicle,
    SwitchCamera,
    PerfOverlay,
    Inventory,
    Reload,
    Aim,
    DevMenu,
    WorldMap,
    /// Быстрые слоты 1–9.
    Slot1,
    Slot2,
    Slot3,
    Slot4,
    Slot5,
    Slot6,
    Slot7,
    Slot8,
    Slot9,
}

impl Control {
    pub const ALL: [Control; 34] = [
        Control::Forward,
        Control::Back,
        Control::Left,
        Control::Right,
        Control::Sprint,
        Control::Walk,
        Control::Crouch,
        Control::Prone,
        Control::Jump,
        Control::Roll,
        Control::Punch,
        Control::Kick,
        Control::Throw,
        Control::Wave,
        Control::ThumbsUp,
        Control::Point,
        Control::Drink,
        Control::UseVehicle,
        Control::SwitchCamera,
        Control::PerfOverlay,
        Control::Inventory,
        Control::Reload,
        Control::Aim,
        Control::DevMenu,
        Control::WorldMap,
        Control::Slot1,
        Control::Slot2,
        Control::Slot3,
        Control::Slot4,
        Control::Slot5,
        Control::Slot6,
        Control::Slot7,
        Control::Slot8,
        Control::Slot9,
    ];

    /// Быстрые слоты по порядку.
    pub const SLOTS: [Control; 9] = [
        Control::Slot1,
        Control::Slot2,
        Control::Slot3,
        Control::Slot4,
        Control::Slot5,
        Control::Slot6,
        Control::Slot7,
        Control::Slot8,
        Control::Slot9,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Control::Forward => "Вперёд (в машине газ)",
            Control::Back => "Назад (в машине тормоз и задний ход)",
            Control::Left => "Влево",
            Control::Right => "Вправо",
            Control::Sprint => "Спринт",
            Control::Walk => "Шагом",
            Control::Crouch => "Присесть (на спринте подкат)",
            Control::Prone => "Лечь / ползти",
            Control::Jump => "Прыжок (в машине ручной тормоз)",
            Control::Roll => "Кувырок",
            Control::Punch => "Удар рукой / выстрел",
            Control::Kick => "Удар ногой",
            Control::Throw => "Бросок",
            Control::Wave => "Помахать",
            Control::ThumbsUp => "Палец вверх",
            Control::Point => "Показать",
            Control::Drink => "Попить",
            Control::UseVehicle => "Сесть в машину / выйти",
            Control::SwitchCamera => "Вид из-за спины / сверху",
            Control::PerfOverlay => "Замеры производительности",
            Control::Inventory => "Инвентарь",
            Control::Reload => "Перезарядка",
            Control::Aim => "Прицелиться",
            Control::DevMenu => "Меню разработчика",
            Control::WorldMap => "Карта мира",
            Control::Slot1 => "Быстрый слот 1",
            Control::Slot2 => "Быстрый слот 2",
            Control::Slot3 => "Быстрый слот 3",
            Control::Slot4 => "Быстрый слот 4",
            Control::Slot5 => "Быстрый слот 5",
            Control::Slot6 => "Быстрый слот 6",
            Control::Slot7 => "Быстрый слот 7",
            Control::Slot8 => "Быстрый слот 8",
            Control::Slot9 => "Быстрый слот 9",
        }
    }
}

/// Клавиша или кнопка мыши.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Binding {
    Key(KeyCode),
    Mouse(MouseButton),
}

impl Binding {
    pub fn label(self) -> String {
        match self {
            Binding::Key(key) => key_label(key),
            Binding::Mouse(MouseButton::Left) => "ЛКМ".into(),
            Binding::Mouse(MouseButton::Right) => "ПКМ".into(),
            Binding::Mouse(MouseButton::Middle) => "СКМ".into(),
            Binding::Mouse(MouseButton::Back) => "Мышь 4".into(),
            Binding::Mouse(MouseButton::Forward) => "Мышь 5".into(),
            Binding::Mouse(MouseButton::Other(n)) => format!("Мышь {n}"),
        }
    }
}

/// Две клавиши на каждое действие: основная и дополнительная.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bindings(pub BTreeMap<Control, [Option<Binding>; 2]>);

impl Default for Bindings {
    fn default() -> Self {
        use Binding::{Key, Mouse};
        let key = |k| Some(Key(k));
        let map = Control::ALL
            .into_iter()
            .map(|control| {
                let slots = match control {
                    Control::Forward => [key(KeyCode::KeyW), None],
                    Control::Back => [key(KeyCode::KeyS), None],
                    Control::Left => [key(KeyCode::KeyA), None],
                    Control::Right => [key(KeyCode::KeyD), None],
                    Control::Sprint => [key(KeyCode::ShiftLeft), None],
                    Control::Walk => [key(KeyCode::AltLeft), None],
                    Control::Crouch => [key(KeyCode::KeyC), key(KeyCode::ControlLeft)],
                    Control::Prone => [key(KeyCode::KeyZ), None],
                    Control::Jump => [key(KeyCode::Space), None],
                    Control::Roll => [key(KeyCode::KeyV), None],
                    Control::Punch => [Some(Mouse(MouseButton::Left)), key(KeyCode::KeyF)],
                    Control::Kick => [key(KeyCode::KeyG), None],
                    Control::Throw => [key(KeyCode::KeyT), None],
                    // Цифры у быстрых слотов, жесты назначаются в настройках.
                    Control::Wave => [None, None],
                    Control::ThumbsUp => [None, None],
                    Control::Point => [None, None],
                    Control::Drink => [None, None],
                    Control::UseVehicle => [key(KeyCode::KeyE), None],
                    Control::SwitchCamera => [key(KeyCode::F5), None],
                    Control::PerfOverlay => [key(KeyCode::F3), None],
                    Control::Inventory => [key(KeyCode::Tab), None],
                    Control::Reload => [key(KeyCode::KeyR), None],
                    Control::Aim => [Some(Mouse(MouseButton::Right)), None],
                    Control::DevMenu => [key(KeyCode::F1), None],
                    Control::WorldMap => [key(KeyCode::KeyM), None],
                    Control::Slot1 => [key(KeyCode::Digit1), None],
                    Control::Slot2 => [key(KeyCode::Digit2), None],
                    Control::Slot3 => [key(KeyCode::Digit3), None],
                    Control::Slot4 => [key(KeyCode::Digit4), None],
                    Control::Slot5 => [key(KeyCode::Digit5), None],
                    Control::Slot6 => [key(KeyCode::Digit6), None],
                    Control::Slot7 => [key(KeyCode::Digit7), None],
                    Control::Slot8 => [key(KeyCode::Digit8), None],
                    Control::Slot9 => [key(KeyCode::Digit9), None],
                };
                (control, slots)
            })
            .collect();
        Bindings(map)
    }
}

impl Bindings {
    /// Действия, которых нет в старом файле настроек, получают клавиши по
    /// умолчанию (если эти клавиши ещё ни на что не назначены).
    pub fn fill_missing(&mut self) {
        let defaults = Bindings::default();
        // Файл времён, когда цифры 1–4 стояли на жестах, а быстрых слотов не
        // было: цифры переходят к слотам (жесты остаются без клавиш, если на
        // них стояли именно эти старые цифры).
        if !self.0.contains_key(&Control::Slot1) {
            let old = [
                (Control::Wave, KeyCode::Digit1),
                (Control::ThumbsUp, KeyCode::Digit2),
                (Control::Point, KeyCode::Digit3),
                (Control::Drink, KeyCode::Digit4),
            ];
            for (control, key) in old {
                if let Some(slots) = self.0.get_mut(&control) {
                    for s in slots.iter_mut() {
                        if *s == Some(Binding::Key(key)) {
                            *s = None;
                        }
                    }
                }
            }
        }
        for control in Control::ALL {
            if self.0.contains_key(&control) {
                continue;
            }
            let mut slots = defaults.get(control);
            for slot in slots.iter_mut() {
                if slot.is_some_and(|b| self.0.values().flatten().any(|s| *s == Some(b))) {
                    *slot = None;
                }
            }
            self.0.insert(control, slots);
        }
    }

    pub fn get(&self, control: Control) -> [Option<Binding>; 2] {
        self.0.get(&control).copied().unwrap_or([None, None])
    }

    /// Назначает клавишу. Если она уже стоит на другом действии, там она снимается,
    /// чтобы одна клавиша не делала два дела.
    pub fn set(&mut self, control: Control, slot: usize, binding: Option<Binding>) {
        if let Some(binding) = binding {
            for slots in self.0.values_mut() {
                for s in slots.iter_mut() {
                    if *s == Some(binding) {
                        *s = None;
                    }
                }
            }
        }
        self.0.entry(control).or_insert([None, None])[slot] = binding;
    }

    pub fn pressed(
        &self,
        control: Control,
        keys: &ButtonInput<KeyCode>,
        mouse: &ButtonInput<MouseButton>,
    ) -> bool {
        self.get(control).into_iter().flatten().any(|b| match b {
            Binding::Key(k) => keys.pressed(k),
            Binding::Mouse(m) => mouse.pressed(m),
        })
    }

    pub fn just_pressed(
        &self,
        control: Control,
        keys: &ButtonInput<KeyCode>,
        mouse: &ButtonInput<MouseButton>,
    ) -> bool {
        self.get(control).into_iter().flatten().any(|b| match b {
            Binding::Key(k) => keys.just_pressed(k),
            Binding::Mouse(m) => mouse.just_pressed(m),
        })
    }
}

/// Название клавиши для экрана настроек.
pub fn key_label(key: KeyCode) -> String {
    use KeyCode::*;
    let name = match key {
        ShiftLeft => "Л. Shift",
        ShiftRight => "П. Shift",
        ControlLeft => "Л. Ctrl",
        ControlRight => "П. Ctrl",
        AltLeft => "Л. Alt",
        AltRight => "П. Alt",
        Space => "Пробел",
        Enter => "Enter",
        Tab => "Tab",
        CapsLock => "Caps Lock",
        Backspace => "Backspace",
        ArrowUp => "Стрелка вверх",
        ArrowDown => "Стрелка вниз",
        ArrowLeft => "Стрелка влево",
        ArrowRight => "Стрелка вправо",
        Backquote => "`",
        Minus => "-",
        Equal => "=",
        BracketLeft => "[",
        BracketRight => "]",
        Backslash => "\\",
        Semicolon => ";",
        Quote => "'",
        Comma => ",",
        Period => ".",
        Slash => "/",
        _ => "",
    };
    if !name.is_empty() {
        return name.into();
    }
    let debug = format!("{key:?}");
    if let Some(letter) = debug.strip_prefix("Key") {
        return letter.into();
    }
    if let Some(digit) = debug.strip_prefix("Digit") {
        return digit.into();
    }
    if let Some(n) = debug.strip_prefix("Numpad") {
        return format!("Num {n}");
    }
    debug
}

pub struct SettingsPlugin;

impl Plugin for SettingsPlugin {
    fn build(&self, app: &mut App) {
        if !app.world().contains_resource::<Settings>() {
            app.insert_resource(load());
        }
        app.add_plugins(FrameTimeDiagnosticsPlugin::default())
            .add_systems(
                PostUpdate,
                (save_on_change, apply_window, apply_quality, apply_volume)
                    .run_if(resource_changed::<Settings>),
            )
            .add_systems(Last, limit_fps);
    }
}

/// `settings.ron`: рядом с exe у собранной игры, см. [`shared::data_dir`].
fn settings_path() -> std::path::PathBuf {
    shared::data_dir().join(SETTINGS_FILE)
}

pub fn load() -> Settings {
    match std::fs::read_to_string(settings_path()) {
        Ok(text) => match ron::from_str::<Settings>(&text) {
            Ok(mut settings) => {
                settings.bindings.fill_missing();
                settings
            }
            Err(e) => {
                warn!("{SETTINGS_FILE} не прочитан ({e}), беру настройки по умолчанию");
                Settings::default()
            }
        },
        Err(_) => Settings::default(),
    }
}

fn save_on_change(settings: Res<Settings>, mut first: Local<bool>) {
    // Первый раз ресурс «изменён» просто потому, что появился: файл не трогаем.
    if !*first {
        *first = true;
        return;
    }
    let text = match ron::ser::to_string_pretty(&*settings, ron::ser::PrettyConfig::default()) {
        Ok(text) => text,
        Err(e) => {
            error!("Настройки не сохранены: {e}");
            return;
        }
    };
    let path = settings_path();
    let tmp = path.with_extension("ron.tmp");
    if let Err(e) = std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, &path)) {
        error!("Настройки не сохранены в {}: {e}", path.display());
    }
}

fn apply_window(settings: Res<Settings>, mut window: Single<&mut Window, With<PrimaryWindow>>) {
    let mode = if settings.fullscreen {
        WindowMode::BorderlessFullscreen(MonitorSelection::Current)
    } else {
        WindowMode::Windowed
    };
    if window.mode != mode {
        window.mode = mode;
    }
    let (w, h) = settings.resolution;
    if !settings.fullscreen
        && (window.resolution.physical_width() != w || window.resolution.physical_height() != h)
    {
        window.resolution.set_physical_resolution(w, h);
    }
    let present = if settings.vsync {
        PresentMode::AutoVsync
    } else {
        PresentMode::AutoNoVsync
    };
    if window.present_mode != present {
        window.present_mode = present;
    }
}

/// Качество: тени, сглаживание и дальность земли (её берёт [`crate::terrain`]).
fn apply_quality(
    settings: Res<Settings>,
    mut lights: Query<&mut DirectionalLight>,
    mut shadow_map: ResMut<DirectionalLightShadowMap>,
    mut cameras: Query<&mut Msaa, With<Camera3d>>,
) {
    let (shadows, map_size, msaa) = match settings.quality {
        Quality::Low => (false, 1024, Msaa::Off),
        Quality::Medium => (true, 2048, Msaa::Sample4),
        Quality::High => (true, 4096, Msaa::Sample4),
    };
    for mut light in &mut lights {
        if light.shadow_maps_enabled != shadows {
            light.shadow_maps_enabled = shadows;
        }
    }
    if shadow_map.size != map_size {
        shadow_map.size = map_size;
    }
    for mut camera_msaa in &mut cameras {
        if *camera_msaa != msaa {
            *camera_msaa = msaa;
        }
    }
}

fn apply_volume(settings: Res<Settings>, mut volume: ResMut<GlobalVolume>) {
    volume.volume = Volume::Linear(settings.master_volume as f32 / 100.0);
}

/// Лимит кадров: в конце кадра ждём, пока не пройдёт нужное время.
fn limit_fps(settings: Res<Settings>, mut last: Local<Option<Instant>>) {
    let now = Instant::now();
    if settings.fps_limit == 0 {
        *last = Some(now);
        return;
    }
    let frame = Duration::from_secs_f64(1.0 / settings.fps_limit as f64);
    if let Some(prev) = *last {
        let target = prev + frame;
        // Спим с запасом, последние доли миллисекунды ждём точно.
        if let Some(wait) = target.checked_duration_since(now) {
            if wait > Duration::from_millis(2) {
                std::thread::sleep(wait - Duration::from_millis(1));
            }
            while Instant::now() < target {
                std::hint::spin_loop();
            }
        }
    }
    *last = Some(Instant::now());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_missing_fields() {
        let mut s = Settings::default();
        s.bindings.set(Control::Jump, 0, Some(Binding::Key(KeyCode::KeyW)));
        // W ушла с «Вперёд» на «Прыжок».
        assert_eq!(s.bindings.get(Control::Forward), [None, None]);
        let text = ron::ser::to_string_pretty(&s, Default::default()).unwrap();
        let back: Settings = ron::from_str(&text).unwrap();
        assert_eq!(back, s);
        // Пустой файл = всё по умолчанию.
        let empty: Settings = ron::from_str("()").unwrap();
        assert_eq!(empty, Settings::default());
    }

    /// В старом файле нет нового действия: оно получает свою клавишу,
    /// если её не заняли.
    #[test]
    fn new_controls_get_default_keys() {
        let mut s = Settings::default();
        s.bindings.0.remove(&Control::PerfOverlay);
        s.bindings.fill_missing();
        assert_eq!(
            s.bindings.get(Control::PerfOverlay),
            [Some(Binding::Key(KeyCode::F3)), None]
        );

        let mut s = Settings::default();
        s.bindings.0.remove(&Control::PerfOverlay);
        s.bindings.set(Control::Jump, 1, Some(Binding::Key(KeyCode::F3)));
        s.bindings.fill_missing();
        assert_eq!(s.bindings.get(Control::PerfOverlay), [None, None]);
    }

    /// Старый файл: цифры 1–4 на жестах, быстрых слотов нет. Цифры уходят
    /// к слотам, остальные клавиши не трогаются.
    #[test]
    fn digits_move_from_gestures_to_slots() {
        let mut s = Settings::default();
        for slot in Control::SLOTS {
            s.bindings.0.remove(&slot);
        }
        s.bindings.0.remove(&Control::Reload);
        let digit = |k| [Some(Binding::Key(k)), None];
        s.bindings.0.insert(Control::Wave, digit(KeyCode::Digit1));
        s.bindings
            .0
            .insert(Control::ThumbsUp, digit(KeyCode::Digit2));
        s.bindings.0.insert(Control::Point, digit(KeyCode::Digit3));
        // Попить игрок сам перевёл на H: так и остаётся.
        s.bindings.0.insert(Control::Drink, digit(KeyCode::KeyH));
        s.bindings.fill_missing();
        assert_eq!(s.bindings.get(Control::Wave), [None, None]);
        assert_eq!(s.bindings.get(Control::Drink), digit(KeyCode::KeyH));
        assert_eq!(s.bindings.get(Control::Slot1), digit(KeyCode::Digit1));
        assert_eq!(s.bindings.get(Control::Slot4), digit(KeyCode::Digit4));
        assert_eq!(s.bindings.get(Control::Reload), digit(KeyCode::KeyR));
    }
}
