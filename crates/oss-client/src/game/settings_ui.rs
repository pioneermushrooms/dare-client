//! The settings window: video, HUD, audio, accessibility, keys, gamepad and macros.
//!
//! Drawn the way the start-up screen is drawn, in the game's own box: the grey
//! three-ply border, the 8x12 font, green labels, white values, red headings and
//! a yellow line of keys at the foot that are buttons as well. The sections run
//! down the left and the one picked has its settings on the right.
//!
//! **Every part of it works from the keyboard and from the pointer.** Tab moves
//! between the sections, the arrows between the lines and along them, Enter
//! changes what is picked, Ctrl+S saves and Esc closes; a click on any line,
//! arrow, button or key on the foot line does what the key for it does. The
//! keys arrive through the client's own input, the same queue every other screen
//! reads, so `--press` reaches this window as it reaches the rest.
//!
//! **No player name.** It is set on the start-up screen and remembered in
//! `login.ini`, so a box here would be a second place setting one thing -- and
//! the one that almost never wins, since the remembered name beats it. A player
//! who changed it here and saw no effect had been lied to.
//!
//! Opened from the start-up screen (F2, or Options) and from the Esc menu (O).
//! Edits a copy of the settings; Save writes `oss-client.ini` (in the browser,
//! the pilot's own copy kept by the page) and applies what can change while
//! playing (bindings, macros, volume, zoom, fullscreen). Opened over the game,
//! the zoom, the HUD, the volumes and the palette change behind the window as
//! they are picked, and go back as they were if it is closed unsaved.
//! Rebinding waits for the next key press, which is captured with its modifiers
//! (see [`SettingsUi::capture`]).

use winit::keyboard::KeyCode;

use crate::config::{
    CHAT_LINES_MAX, Config, FrameRate, HUD_SIZE, NAME_WIDTH_MAX, RADAR_SIZE, RADAR_ZOOM, ShipNames,
    ZOOM_STEPS,
};
use crate::game::chat::{MAX_CHAT, wrap};
use crate::game::input::{Action, Binding, Mods, PadButton, Stroke, key_name};
use crate::game::palette::PaletteKind;
use crate::game::start_spots::Rect;
use crate::game::view::{Canvas, color, ui_color};
use crate::gfx::Renderer;

/// What the window asks the app to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiAction {
    None,
    Save,
    Close,
}

/// A key being captured: replacing an action's keys, adding one, or a new macro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Capture {
    Replace(Action),
    Add(Action),
    Macro,
    /// The next gamepad button for an action.
    Pad(Action),
}

/// The sections down the left of the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Video,
    Hud,
    Audio,
    Accessibility,
    /// The player's caps on brightness, flashes, shake, lighting and motion.
    Clarity,
    Keys,
    Gamepad,
    Macros,
}

impl Section {
    pub const ALL: [Section; 8] = [
        Section::Video,
        Section::Hud,
        Section::Audio,
        Section::Accessibility,
        Section::Clarity,
        Section::Keys,
        Section::Gamepad,
        Section::Macros,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Section::Video => "Video",
            Section::Hud => "HUD",
            Section::Audio => "Audio",
            Section::Accessibility => "Accessibility",
            Section::Clarity => "Clarity",
            Section::Keys => "Keys",
            Section::Gamepad => "Gamepad",
            Section::Macros => "Macros",
        }
    }

    /// The section after this one, or before it, going round.
    fn next(self, back: bool) -> Section {
        let n = Self::ALL.len();
        let i = Self::ALL.iter().position(|s| *s == self).unwrap_or(0);
        Self::ALL[if back { (i + n - 1) % n } else { (i + 1) % n }]
    }

    /// The two column headings over the section's lines.
    fn columns(self) -> (&'static str, &'static str) {
        match self {
            Section::Video
            | Section::Hud
            | Section::Audio
            | Section::Accessibility
            | Section::Clarity => ("Setting", "Value"),
            Section::Keys => ("Action", "Keys"),
            Section::Gamepad => ("Action", "Buttons"),
            Section::Macros => ("Key", "Sends"),
        }
    }

    /// What the section says before its lines, if anything.
    fn note(self) -> &'static str {
        match self {
            Section::Gamepad => "The left stick always steers and thrusts.",
            Section::Macros => {
                "A key sends its line as chat, with the prefixes you would type \
                 yourself. A macro on a key that types a character only fires \
                 while the chat line is empty."
            }
            Section::Clarity => {
                "Yours: a zone never overrides these. Each is the most of what the \
                 zone asks for that you will take."
            }
            _ => "",
        }
    }

    /// One line on what the section holds, for the foot while the pointer is
    /// over its name.
    fn hint(self) -> &'static str {
        match self {
            Section::Video => "Zoom, fullscreen and vsync.",
            Section::Hud => "How large the HUD and radar are, chat, and names on ships.",
            Section::Audio => "Sound on or off, and how loud.",
            Section::Accessibility => {
                "Colours for colour-blind players, text sizes, chat read aloud, and what Enter does."
            }
            Section::Clarity => {
                "Calmer screens: the most brightness, flash, shake and lighting you will take."
            }
            Section::Keys => "The keys for every action.",
            Section::Gamepad => "The gamepad buttons for every action.",
            Section::Macros => "Keys that send a line of chat.",
        }
    }
}

/// One line of a section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    /// The world's zoom (`[video] scale`).
    Scale,
    Fullscreen,
    Vsync,
    Mute,
    Volume,
    /// `[chat] enter_to_chat`: Enter opens chat, letters drive the voice menu.
    EnterToChat,
    /// `[chat] voice`: the voice others hear this pilot's voice lines in.
    Voice,
    Palette,
    /// The start screen's skin, from the names given by [`SettingsUi::set_skins`].
    Skin,
    HudSize,
    RadarSize,
    RadarZoom,
    ShipNames,
    ChatLines,
    NameWidth,
    FrameRate,
    VoiceVolume,
    /// `[accessibility] chat_size`.
    ChatSize,
    /// `[accessibility] menu_size`: this window.
    MenuSize,
    /// `[accessibility] text_backing`.
    TextBacking,
    /// `[accessibility] speech`.
    Speech,
    /// One of the `[clarity]` caps, by its key.
    Cap(&'static str),
    /// `[clarity] reduce_motion`.
    ReduceMotion,
    Key(Action),
    RestoreKeys,
    Pad(Action),
    RestorePad,
    /// A macro, by its index in the settings.
    Macro(usize),
    AddMacro,
}

/// What a line holds, which decides what the keys and the pointer do to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A number, changed with Left and Right (Enter steps up and goes round).
    Number,
    /// On or off: Enter, Left, Right or a click flips it.
    Toggle,
    /// One of a list, cycled with Left and Right (Enter goes forward).
    Choice,
    /// Buttons along the line, picked with Left and Right and pressed with Enter.
    Parts,
    /// The whole line is one button.
    Button,
}

/// The pieces of a [`Kind::Parts`] line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// The text a macro sends; typing goes into it.
    Line,
    Change,
    Add,
    Clear,
    Remove,
}

impl Part {
    fn label(self) -> &'static str {
        match self {
            Part::Line => "",
            Part::Change => "Change",
            Part::Add => "Add",
            Part::Clear => "Clear",
            Part::Remove => "Remove",
        }
    }
}

impl Row {
    fn kind(self) -> Kind {
        match self {
            Row::Scale
            | Row::Volume
            | Row::VoiceVolume
            | Row::HudSize
            | Row::RadarSize
            | Row::RadarZoom
            | Row::ChatLines
            | Row::NameWidth
            | Row::ChatSize
            | Row::MenuSize
            | Row::Cap(_) => Kind::Number,
            Row::Fullscreen
            | Row::Vsync
            | Row::Mute
            | Row::EnterToChat
            | Row::TextBacking
            | Row::ReduceMotion => Kind::Toggle,
            Row::Palette
            | Row::Skin
            | Row::ShipNames
            | Row::FrameRate
            | Row::Voice
            | Row::Speech => Kind::Choice,
            Row::Key(_) | Row::Pad(_) | Row::Macro(_) => Kind::Parts,
            Row::RestoreKeys | Row::RestorePad | Row::AddMacro => Kind::Button,
        }
    }

    fn parts(self) -> &'static [Part] {
        match self {
            Row::Key(_) => &[Part::Change, Part::Add, Part::Clear],
            Row::Pad(_) => &[Part::Change, Part::Clear],
            Row::Macro(_) => &[Part::Line, Part::Remove],
            _ => &[],
        }
    }
}

/// The foot line's keys, each of which is a button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Foot {
    Section,
    Change,
    Save,
    Close,
}

/// Something in the window a pointer can be over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spot {
    Section(Section),
    /// A line, by its index in the section.
    Row(usize),
    /// One of a line's buttons: the line and the part's index.
    Part(usize, usize),
    /// A number's or a choice's arrows: the line, and down (-1) or up (1).
    Step(usize, i32),
    /// The arrows that scroll a long list: up (-1) or down (1).
    Scroll(i32),
    Foot(Foot),
}

pub struct SettingsUi {
    pub cfg: Config,
    capture: Option<Capture>,
    /// Shown at the foot (saved, failed, bound...).
    pub status: Option<String>,
    /// The settings as last saved, or as the window opened on them, so that
    /// closing can tell whether anything would be lost.
    saved: Config,
    section: Section,
    /// The picked line, by its index in the section.
    row: usize,
    /// The picked button along that line.
    part: usize,
    /// The first line shown of a list too long for the window.
    scroll: usize,
    /// How many lines the list had room for, as last drawn.
    visible: usize,
    /// Esc was pressed with changes unsaved, and the window said so; a second
    /// Esc closes it.
    warned: bool,
    /// Where everything was drawn last frame, so a click finds it.
    spots: Vec<(Rect, Spot)>,
    /// Skins the Skin line can pick; none means no Skin line.
    skins: Vec<String>,
    /// The display's own whole-number scale, which the zoom's Auto is.
    display: u32,
    /// The screen in screen pixels, as last drawn, for how much of the map a
    /// zoom shows.
    screen: (f32, f32),
    /// How much larger than usual the window is drawn (`[accessibility]
    /// menu_size`, as far as the screen has room).
    zoom: f32,
}

/// How a binding reads in the window and its messages: the key as a player
/// would name it, with the modifier it needs.
pub fn binding_label(b: &Binding) -> String {
    let prefix = match b.mods {
        Mods::Any => "",
        Mods::None => "(no Shift) ",
        Mods::Shift => "Shift+",
        Mods::Ctrl => "Ctrl+",
    };
    format!("{prefix}{}", key_name(b.key))
}

/// An action's name as a heading reads: `statbox_up` is "Statbox up".
fn action_title(a: Action) -> String {
    let words = a.name().replace('_', " ");
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
        None => words,
    }
}

/// A clarity cap's name in the window.
fn cap_label(key: &str) -> &'static str {
    match key {
        "background" => "Background",
        "flash" => "Flashes",
        "shake" => "Screen shake",
        "light" => "Zone lighting",
        "bloom" => "Bloom",
        _ => "?",
    }
}

/// What a clarity cap does, for the foot.
fn cap_hint(key: &str) -> &'static str {
    match key {
        "background" => "The most brightness the starfield and the zone's backdrop may have.",
        "flash" => "How bright explosions and glows may be. They always show faintly.",
        "shake" => "How much a bomb hit shakes the screen. Reduce motion stops it.",
        "light" => "How strong the zone's lighting may be: its darkness and its lights.",
        "bloom" => "How much glow the zone's bloom may put round bright things.",
        _ => "",
    }
}

/// `s` cut to `room` characters, with `..` where it was cut.
fn fit(s: &str, room: usize) -> String {
    if s.chars().count() <= room {
        return s.to_string();
    }
    let mut cut: String = s.chars().take(room.saturating_sub(2)).collect();
    cut.push_str("..");
    cut
}

/// How far one press moves the volume.
const VOLUME_STEP: i32 = 5;

impl SettingsUi {
    pub fn new(cfg: Config) -> Self {
        Self {
            saved: cfg.clone(),
            cfg,
            capture: None,
            status: None,
            section: Section::Video,
            row: 0,
            part: 0,
            scroll: 0,
            visible: 12,
            warned: false,
            spots: Vec::new(),
            skins: Vec::new(),
            display: 1,
            screen: (0.0, 0.0),
            zoom: 1.0,
        }
    }

    /// The display's own whole-number scale, for the zoom's Auto to name.
    pub fn set_display_scale(&mut self, scale: u32) {
        self.display = scale.max(1);
    }

    /// Waiting for a key press to bind.
    pub fn capturing(&self) -> bool {
        matches!(
            self.capture,
            Some(Capture::Replace(_) | Capture::Add(_) | Capture::Macro)
        )
    }

    /// A gamepad button was pressed: binds it if one is being captured. Returns
    /// whether it was used.
    pub fn capture_pad(&mut self, button: PadButton) -> bool {
        let Some(Capture::Pad(a)) = self.capture else {
            return false;
        };
        self.capture = None;
        self.cfg.pad.set(a, vec![button]);
        self.status = Some(format!("{} on {}", a.name(), button.name()));
        true
    }

    /// The pressed key (with Shift/Ctrl as held) for the binding being captured.
    /// Escape cancels.
    pub fn capture(&mut self, key: KeyCode, shift: bool, ctrl: bool) {
        let Some(what) = self.capture.take() else {
            return;
        };
        if let Capture::Pad(_) = what {
            // Escape cancels a gamepad capture; other keys are ignored.
            if key != KeyCode::Escape {
                self.capture = Some(what);
            }
            return;
        }
        if key == KeyCode::Escape {
            self.status = Some("Cancelled".into());
            return;
        }
        let is_modifier = matches!(
            key,
            KeyCode::ShiftLeft | KeyCode::ShiftRight | KeyCode::ControlLeft | KeyCode::ControlRight
        );
        let mods = match (ctrl && !is_modifier, shift && !is_modifier) {
            (true, _) => Mods::Ctrl,
            (_, true) => Mods::Shift,
            _ => Mods::Any,
        };
        let b = Binding { key, mods };
        match what {
            Capture::Replace(a) => self.cfg.bindings.set(a, vec![b]),
            Capture::Add(a) => self.cfg.bindings.add(a, b),
            Capture::Macro => self.cfg.macros.push((b, String::new())),
            Capture::Pad(_) => {}
        }
        let with = match what {
            Capture::Replace(a) | Capture::Add(a) => {
                crate::game::access::conflicts(&self.cfg.bindings, &self.cfg.macros, a)
            }
            Capture::Macro => Action::ALL
                .into_iter()
                .filter(|&a| {
                    self.cfg
                        .bindings
                        .get(a)
                        .iter()
                        .any(|k| crate::game::access::clash(k, &b))
                })
                .map(|a| a.name().replace('_', " "))
                .collect(),
            Capture::Pad(_) => Vec::new(),
        };
        self.status = Some(if with.is_empty() {
            format!("Bound {}", binding_label(&b))
        } else {
            format!(
                "Bound {}. It also sets off {}: change one of them, or both fire.",
                binding_label(&b),
                with.join(", ")
            )
        });
    }

    /// Whether one of `a`'s keys sets off another action or a macro too.
    fn clashes(&self, a: Action) -> bool {
        !crate::game::access::conflicts(&self.cfg.bindings, &self.cfg.macros, a).is_empty()
    }

    /// The other actions on one of `a`'s gamepad buttons. Forward and
    /// backward on the triggers as well as the D-pad are two buttons each, so
    /// the default layout shares none.
    fn pad_shared(&self, a: Action) -> Vec<String> {
        let mine = self.cfg.pad.get(a);
        Action::ALL
            .into_iter()
            .filter(|&o| o != a && self.cfg.pad.get(o).iter().any(|b| mine.contains(b)))
            .map(|o| o.name().replace('_', " "))
            .collect()
    }

    /// A `[clarity]` cap by its key.
    fn cap(&self, key: &str) -> u32 {
        let c = &self.cfg.clarity;
        match key {
            "background" => c.background,
            "flash" => c.flash,
            "shake" => c.shake,
            "light" => c.light,
            "bloom" => c.bloom,
            _ => 100,
        }
    }

    fn cap_mut(&mut self, key: &str) -> Option<&mut u32> {
        let c = &mut self.cfg.clarity;
        Some(match key {
            "background" => &mut c.background,
            "flash" => &mut c.flash,
            "shake" => &mut c.shake,
            "light" => &mut c.light,
            "bloom" => &mut c.bloom,
            _ => return None,
        })
    }

    /// How much larger than usual the window was last drawn, which a click's
    /// place is divided by.
    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    /// The window's size for this frame (see the app's `settings_zoom`).
    pub fn set_zoom(&mut self, k: f32) {
        self.zoom = if k.is_finite() { k.max(1.0) } else { 1.0 };
    }

    /// The settings as they are now have been written: closing loses nothing.
    pub fn mark_saved(&mut self) {
        self.saved = self.cfg.clone();
        self.warned = false;
    }

    /// What the section on show says before its lines: its own note, and in
    /// Keys how many actions share a key.
    fn note(&self) -> String {
        if self.section == Section::Keys {
            let n = crate::game::access::all_conflicts(&self.cfg.bindings, &self.cfg.macros).len();
            if n > 0 {
                return format!(
                    "{n} actions share a key with another (marked !): one press sets off both."
                );
            }
        }
        self.section.note().to_string()
    }

    /// The lines of the section on show, in order.
    fn rows(&self) -> Vec<Row> {
        match self.section {
            Section::Video => {
                let mut v = vec![Row::Scale, Row::Fullscreen, Row::Vsync];
                if !self.skins.is_empty() {
                    v.push(Row::Skin);
                }
                v
            }
            Section::Hud => vec![
                Row::HudSize,
                Row::RadarSize,
                Row::RadarZoom,
                Row::ShipNames,
                Row::ChatLines,
                Row::NameWidth,
                Row::FrameRate,
            ],
            Section::Audio => vec![Row::Mute, Row::Volume, Row::VoiceVolume],
            Section::Accessibility => vec![
                Row::Palette,
                Row::TextBacking,
                Row::ChatSize,
                Row::MenuSize,
                Row::Speech,
                Row::EnterToChat,
                Row::Voice,
            ],
            Section::Clarity => crate::game::clarity::KEYS
                .into_iter()
                .map(|k| {
                    if k == "reduce_motion" {
                        Row::ReduceMotion
                    } else {
                        Row::Cap(k)
                    }
                })
                .collect(),
            Section::Keys => Action::ALL
                .into_iter()
                .map(Row::Key)
                .chain([Row::RestoreKeys])
                .collect(),
            Section::Gamepad => Action::ALL
                .into_iter()
                .map(Row::Pad)
                .chain([Row::RestorePad])
                .collect(),
            Section::Macros => (0..self.cfg.macros.len())
                .map(Row::Macro)
                .chain([Row::AddMacro])
                .collect(),
        }
    }

    fn current(&self) -> Option<Row> {
        self.rows().get(self.row).copied()
    }

    /// Applies one frame of keystrokes; `shift` and `ctrl` are what is held.
    ///
    /// Tab and Shift+Tab move between the sections, Up and Down between the
    /// lines (PgUp, PgDn, Home and End further), Left and Right change a
    /// number or a choice or move along a line's buttons, Enter changes what is
    /// picked, Ctrl+S saves and Esc closes. Typing goes into a macro's line.
    /// While a key is being captured, the next key goes to that instead.
    pub fn input(&mut self, strokes: &[Stroke], shift: bool, ctrl: bool) -> UiAction {
        for &stroke in strokes {
            if self.capture.is_some() {
                if let Some(key) = stroke.first_press() {
                    self.capture_key(key, shift, ctrl);
                }
                continue;
            }
            let action = self.stroke(stroke, shift, ctrl);
            if action != UiAction::None {
                return action;
            }
        }
        UiAction::None
    }

    /// [`SettingsUi::capture`], and the cursor put on a macro the key just made,
    /// so the line it sends can be typed straight away.
    fn capture_key(&mut self, key: KeyCode, shift: bool, ctrl: bool) {
        let macros = self.cfg.macros.len();
        self.capture(key, shift, ctrl);
        if self.cfg.macros.len() > macros {
            self.row = macros;
            self.part = 0;
        }
    }

    fn stroke(&mut self, s: Stroke, shift: bool, ctrl: bool) -> UiAction {
        // Typing goes into a macro's line, whichever of its buttons is picked;
        // nothing else in the window answers to a character, so nothing can be
        // typed by mistake into a key.
        if let (Some(Row::Macro(i)), Some(c)) = (self.current(), s.text)
            && !c.is_control()
            && !ctrl
        {
            if let Some((_, line)) = self.cfg.macros.get_mut(i)
                && line.chars().count() < MAX_CHAT
            {
                line.push(c);
            }
            self.part = 0;
            return UiAction::None;
        }
        if s.key != Some(KeyCode::Escape) {
            self.warned = false;
        }
        let len = self.rows().len();
        let page = self.visible.saturating_sub(1).max(1);
        match s.key {
            Some(KeyCode::Tab) => self.open_section(self.section.next(shift)),
            Some(KeyCode::ArrowUp) => self.move_to((self.row + len - 1) % len.max(1)),
            Some(KeyCode::ArrowDown) => self.move_to((self.row + 1) % len.max(1)),
            Some(KeyCode::PageUp) => self.move_to(self.row.saturating_sub(page)),
            Some(KeyCode::PageDown) => self.move_to((self.row + page).min(len.saturating_sub(1))),
            Some(KeyCode::Home) => self.move_to(0),
            Some(KeyCode::End) => self.move_to(len.saturating_sub(1)),
            Some(KeyCode::ArrowLeft) => self.sideways(-1),
            Some(KeyCode::ArrowRight) => self.sideways(1),
            Some(KeyCode::Backspace) => {
                if let Some(Row::Macro(i)) = self.current()
                    && let Some((_, line)) = self.cfg.macros.get_mut(i)
                {
                    line.pop();
                    self.part = 0;
                }
            }
            _ => {}
        }
        match s.first_press() {
            Some(KeyCode::Enter | KeyCode::NumpadEnter) => self.activate(),
            Some(KeyCode::Escape) => return self.close(),
            Some(KeyCode::KeyS) if ctrl => return UiAction::Save,
            _ => {}
        }
        UiAction::None
    }

    /// Gives the Video section a Skin line choosing among `names`.
    pub fn set_skins(&mut self, names: Vec<String>) {
        self.skins = names;
    }

    /// The options opened at `section`, as the start screen's Keys and Macros
    /// buttons ask for.
    pub fn new_at(cfg: Config, section: Option<Section>) -> Self {
        let mut ui = Self::new(cfg);
        if let Some(s) = section {
            ui.open_section(s);
        }
        ui
    }

    /// Shows a section, from its first line.
    fn open_section(&mut self, section: Section) {
        self.section = section;
        self.row = 0;
        self.part = 0;
        self.scroll = 0;
    }

    /// Picks a line, keeping the same button along it where it has one.
    fn move_to(&mut self, row: usize) {
        self.row = row;
        let parts = self.current().map_or(0, |r| r.parts().len());
        self.part = self.part.min(parts.saturating_sub(1));
    }

    /// Left (-1) or Right (1) on the picked line.
    fn sideways(&mut self, dir: i32) {
        let Some(row) = self.current() else {
            return;
        };
        match row.kind() {
            Kind::Number | Kind::Choice => self.step(row, dir, false),
            Kind::Toggle => self.flip(row),
            Kind::Parts => {
                let last = row.parts().len().saturating_sub(1);
                self.part = if dir < 0 {
                    self.part.saturating_sub(1)
                } else {
                    (self.part + 1).min(last)
                };
            }
            Kind::Button => {}
        }
    }

    /// Enter, or a click on a button: does what the picked line or button is for.
    fn activate(&mut self) {
        let Some(row) = self.current() else {
            return;
        };
        match row.kind() {
            Kind::Number | Kind::Choice => self.step(row, 1, true),
            Kind::Toggle => self.flip(row),
            Kind::Parts | Kind::Button => {
                let part = row.parts().get(self.part).copied();
                self.press(row, part);
            }
        }
    }

    fn press(&mut self, row: Row, part: Option<Part>) {
        match (row, part) {
            (Row::Key(a), Some(Part::Change)) => self.capture = Some(Capture::Replace(a)),
            (Row::Key(a), Some(Part::Add)) => self.capture = Some(Capture::Add(a)),
            (Row::Key(a), Some(Part::Clear)) => self.cfg.bindings.set(a, Vec::new()),
            (Row::Pad(a), Some(Part::Change)) => self.capture = Some(Capture::Pad(a)),
            (Row::Pad(a), Some(Part::Clear)) => self.cfg.pad.set(a, Vec::new()),
            (Row::Macro(i), Some(Part::Remove)) => {
                if i < self.cfg.macros.len() {
                    self.cfg.macros.remove(i);
                }
                self.part = 0;
            }
            (Row::RestoreKeys, _) => {
                self.cfg.bindings = Default::default();
                self.status = Some("Every key is back as Continuum has it.".into());
            }
            (Row::RestorePad, _) => {
                self.cfg.pad = Default::default();
                self.status = Some("Every button is back to the default layout.".into());
            }
            (Row::AddMacro, _) => self.capture = Some(Capture::Macro),
            _ => {}
        }
    }

    /// Moves a number or a choice one step. `wrap` goes round from the top to the
    /// bottom, which Enter does so that one key can reach every value.
    fn step(&mut self, row: Row, dir: i32, wrap: bool) {
        let around = |v: i32, max: i32| {
            if wrap && v > max { 0 } else { v.clamp(0, max) }
        };
        match row {
            Row::Scale => {
                // Auto stands where the display's own zoom is among the steps,
                // so Left is always further out and Right always closer, from
                // Auto as from anywhere else.
                let auto = self.display as f32;
                let now = self.cfg.scale.unwrap_or(auto);
                let n = ZOOM_STEPS.len() as i32;
                let i = ZOOM_STEPS
                    .iter()
                    .position(|z| *z == crate::config::nearest_zoom(now))
                    .unwrap_or(0) as i32;
                let j = if wrap && i + dir >= n {
                    0
                } else {
                    (i + dir).clamp(0, n - 1)
                };
                let z = ZOOM_STEPS[j as usize];
                self.cfg.scale = (z != auto).then_some(z);
            }
            Row::Volume => self.cfg.volume = volume_step(self.cfg.volume, dir, wrap),
            Row::ChatSize => {
                let a = &mut self.cfg.access;
                a.chat_size = percent(a.chat_size, crate::game::access::CHAT_SIZE, dir, wrap);
            }
            Row::MenuSize => {
                let a = &mut self.cfg.access;
                a.menu_size = percent(a.menu_size, crate::game::access::MENU_SIZE, dir, wrap);
            }
            Row::Speech => {
                use crate::game::access::Speech;
                let before = self.cfg.access.speech;
                self.cfg.access.speech = cycle(&Speech::ALL, before, dir, wrap);
                // A sample, so the player hears what chat will sound like
                // rather than waiting for someone to speak.
                #[cfg(not(test))]
                if self.cfg.access.speech != before && self.cfg.access.speech != Speech::Off {
                    crate::game::access::say("Chat will be read aloud like this.");
                }
            }
            Row::Cap(key) => {
                if let Some(v) = self.cap_mut(key) {
                    *v = percent(*v, crate::game::clarity::RANGE, dir, wrap);
                }
            }
            Row::VoiceVolume => {
                self.cfg.view.voice_volume = volume_step(self.cfg.view.voice_volume, dir, wrap);
            }
            Row::HudSize => {
                self.cfg.view.hud_size = percent(self.cfg.view.hud_size, HUD_SIZE, dir, wrap)
            }
            Row::RadarSize => {
                self.cfg.view.radar_size = percent(self.cfg.view.radar_size, RADAR_SIZE, dir, wrap);
            }
            Row::RadarZoom => {
                self.cfg.view.radar_zoom = percent(self.cfg.view.radar_zoom, RADAR_ZOOM, dir, wrap);
            }
            Row::ChatLines => {
                let v = around(
                    self.cfg.view.chat_lines.unwrap_or(0) as i32 + dir,
                    CHAT_LINES_MAX as i32,
                );
                self.cfg.view.chat_lines = (v > 0).then_some(v as u32);
            }
            Row::NameWidth => {
                let v = self.cfg.view.name_width as i32 + dir;
                self.cfg.view.name_width = if wrap && v > NAME_WIDTH_MAX as i32 {
                    1
                } else {
                    v.clamp(1, NAME_WIDTH_MAX as i32) as u32
                };
            }
            Row::ShipNames => {
                self.cfg.view.ship_names =
                    cycle(&ShipNames::ALL, self.cfg.view.ship_names, dir, wrap);
            }
            Row::FrameRate => {
                self.cfg.view.frame_rate =
                    cycle(&FrameRate::ALL, self.cfg.view.frame_rate, dir, wrap);
            }
            Row::Palette => {
                let all = PaletteKind::ALL;
                let n = all.len() as i32;
                let i = all.iter().position(|p| *p == self.cfg.palette).unwrap_or(0) as i32;
                let next = if wrap {
                    (i + dir).rem_euclid(n)
                } else {
                    (i + dir).clamp(0, n - 1)
                };
                self.cfg.palette = all[next as usize];
            }
            // Two voices: any step, wrapping or not, is the other one.
            Row::Voice if wrap || (dir > 0) == (self.cfg.voice == 1) => {
                self.cfg.voice = crate::game::voice::next_voice(self.cfg.voice, dir > 0);
            }
            Row::Skin if !self.skins.is_empty() => {
                let n = self.skins.len() as i32;
                let i = self
                    .skins
                    .iter()
                    .position(|k| k.eq_ignore_ascii_case(&self.cfg.skin))
                    .map_or(-1, |i| i as i32);
                let next = if wrap {
                    (i + dir).rem_euclid(n)
                } else {
                    (i + dir).clamp(0, n - 1)
                };
                self.cfg.skin.clone_from(&self.skins[next as usize]);
            }
            _ => {}
        }
    }

    fn flip(&mut self, row: Row) {
        match row {
            Row::Fullscreen => self.cfg.fullscreen = !self.cfg.fullscreen,
            Row::Vsync => self.cfg.vsync = !self.cfg.vsync,
            Row::Mute => self.cfg.mute = !self.cfg.mute,
            Row::EnterToChat => self.cfg.enter_to_chat = !self.cfg.enter_to_chat,
            Row::TextBacking => self.cfg.access.text_backing = !self.cfg.access.text_backing,
            Row::ReduceMotion => {
                self.cfg.clarity.reduce_motion = !self.cfg.clarity.reduce_motion;
            }
            _ => {}
        }
    }

    /// Esc, or the foot's Close. With changes unsaved the first one says so
    /// rather than throwing them away; the second closes.
    fn close(&mut self) -> UiAction {
        if self.cfg != self.saved && !self.warned {
            self.warned = true;
            self.status =
                Some("Not saved. Ctrl+S saves; Esc again closes without saving.".to_string());
            return UiAction::None;
        }
        UiAction::Close
    }

    /// The wheel: `rows` lines down (up when negative), carrying the picked line
    /// with the list where it would otherwise leave the window.
    pub fn scroll(&mut self, rows: i32) {
        let len = self.rows().len();
        let most = len.saturating_sub(self.visible);
        self.scroll = (self.scroll as i64 + rows as i64).clamp(0, most as i64) as usize;
        let last = (self.scroll + self.visible).min(len).saturating_sub(1);
        if self.row < self.scroll || self.row > last {
            self.move_to(self.row.clamp(self.scroll, last));
        }
    }

    /// Moves the list so the picked line is on it.
    fn keep_in_view(&mut self, len: usize) {
        if self.row < self.scroll {
            self.scroll = self.row;
        }
        if self.row >= self.scroll + self.visible {
            self.scroll = self.row + 1 - self.visible;
        }
        self.scroll = self.scroll.min(len.saturating_sub(self.visible));
    }

    /// A click at (`x`, `y`) in UI pixels, against what the last frame drew.
    pub fn click(&mut self, x: f32, y: f32) -> UiAction {
        // A key is being waited for: a click stops waiting rather than doing
        // something else underneath the question.
        if self.capture.take().is_some() {
            self.status = Some("Cancelled".into());
            return UiAction::None;
        }
        let Some(spot) = self.spot_at(x, y) else {
            return UiAction::None;
        };
        if spot != Spot::Foot(Foot::Close) {
            self.warned = false;
        }
        match spot {
            Spot::Section(s) => self.open_section(s),
            Spot::Row(i) => {
                self.row = i;
                self.part = 0;
                if let Some(row) = self.current() {
                    match row.kind() {
                        Kind::Toggle | Kind::Button => self.activate(),
                        _ => {}
                    }
                }
            }
            Spot::Part(i, p) => {
                self.row = i;
                self.part = p;
                self.activate();
            }
            Spot::Step(i, dir) => {
                self.row = i;
                self.part = 0;
                if let Some(row) = self.current() {
                    self.step(row, dir, false);
                }
            }
            Spot::Scroll(dir) => self.scroll(dir * self.visible.saturating_sub(1).max(1) as i32),
            Spot::Foot(Foot::Section) => self.open_section(self.section.next(false)),
            Spot::Foot(Foot::Change) => self.activate(),
            Spot::Foot(Foot::Save) => return UiAction::Save,
            Spot::Foot(Foot::Close) => return self.close(),
        }
        UiAction::None
    }

    fn spot_at(&self, x: f32, y: f32) -> Option<Spot> {
        self.spots
            .iter()
            .rev()
            .find(|(r, _)| r.holds(x, y))
            .map(|(_, s)| *s)
    }

    fn label(&self, row: Row) -> String {
        match row {
            Row::Scale => "Zoom".into(),
            Row::Fullscreen => "Fullscreen".into(),
            Row::Vsync => "Vsync".into(),
            Row::Mute => "Mute".into(),
            Row::EnterToChat => "Enter to chat".into(),
            Row::Voice => "Voice".into(),
            Row::Volume => "Volume".into(),
            Row::Palette => "Colour palette".into(),
            Row::Skin => "Start screen skin".into(),
            Row::HudSize => "HUD size".into(),
            Row::RadarSize => "Radar size".into(),
            Row::RadarZoom => "Radar zoom".into(),
            Row::ShipNames => "Names on ships".into(),
            Row::ChatLines => "Chat lines".into(),
            Row::NameWidth => "Name column".into(),
            Row::FrameRate => "Frame rate".into(),
            Row::VoiceVolume => "Voice volume".into(),
            Row::ChatSize => "Chat text size".into(),
            Row::MenuSize => "Window size".into(),
            Row::TextBacking => "Chat backing".into(),
            Row::Speech => "Speak chat".into(),
            Row::Cap(k) => cap_label(k).into(),
            Row::ReduceMotion => "Reduce motion".into(),
            Row::Key(a) | Row::Pad(a) => action_title(a),
            Row::Macro(i) => self
                .cfg
                .macros
                .get(i)
                .map_or_else(String::new, |(b, _)| binding_label(b)),
            Row::RestoreKeys => "Restore Continuum defaults".into(),
            Row::RestorePad => "Restore default gamepad layout".into(),
            Row::AddMacro => "Add a macro key".into(),
        }
    }

    /// What a line shows in the value column.
    fn value(&self, row: Row) -> String {
        let on = |b: bool| if b { "On" } else { "Off" }.to_string();
        match row {
            Row::Scale => self.zoom_value(),
            Row::Fullscreen => on(self.cfg.fullscreen),
            Row::Vsync => on(self.cfg.vsync),
            Row::Mute => on(self.cfg.mute),
            Row::EnterToChat => on(self.cfg.enter_to_chat),
            Row::Voice => crate::game::voice::VOICES
                .iter()
                .find(|&&(v, _)| v == self.cfg.voice)
                .map_or("Classic", |&(_, name)| name)
                .into(),
            Row::Volume => self.cfg.volume.to_string(),
            Row::Palette => self.cfg.palette.name().replace('_', " "),
            Row::Skin => self.cfg.skin.clone(),
            Row::HudSize => format!("{}%", self.cfg.view.hud_size),
            Row::RadarSize => format!("{}%", self.cfg.view.radar_size),
            Row::RadarZoom => format!("{}%", self.cfg.view.radar_zoom),
            Row::VoiceVolume => self.cfg.view.voice_volume.to_string(),
            Row::ChatSize => format!("{}% of the HUD", self.cfg.access.chat_size),
            Row::MenuSize => format!("{}%", self.cfg.access.menu_size),
            Row::TextBacking => on(self.cfg.access.text_backing),
            Row::ReduceMotion => on(self.cfg.clarity.reduce_motion),
            Row::Speech => {
                use crate::game::access::Speech;
                match self.cfg.access.speech {
                    Speech::Off => "Off",
                    Speech::Private => "Private only",
                    Speech::Team => "Team & private",
                    Speech::All => "All chat",
                }
                .into()
            }
            Row::Cap(k) => match self.cap(k) {
                100 => "100% (no cap)".into(),
                0 => "None".into(),
                n => format!("{n}% at most"),
            },
            Row::ShipNames => match self.cfg.view.ship_names {
                ShipNames::NameAndBounty => "Name & bounty",
                ShipNames::Name => "Name only",
                ShipNames::Off => "Off",
            }
            .into(),
            Row::ChatLines => match self.cfg.view.chat_lines {
                Some(n) => n.to_string(),
                None => "Auto".into(),
            },
            Row::NameWidth => format!("{} letters", self.cfg.view.name_width),
            Row::FrameRate => match self.cfg.view.frame_rate {
                FrameRate::Off => "Off",
                FrameRate::On => "On",
                FrameRate::Detail => "With detail",
            }
            .into(),
            Row::Key(a) => {
                // Each name once: the left and right Shift are two bindings
                // that a player would only ever call "Shift". A key that sets
                // off something else as well is marked.
                let mut keys: Vec<String> = Vec::new();
                for b in self.cfg.bindings.get(a) {
                    let name = binding_label(b);
                    if !keys.contains(&name) {
                        keys.push(name);
                    }
                }
                let shown = if keys.is_empty() {
                    "(none)".into()
                } else {
                    keys.join(", ")
                };
                if self.clashes(a) {
                    format!("! {shown}")
                } else {
                    shown
                }
            }
            Row::Pad(a) => {
                let buttons: Vec<&str> = self.cfg.pad.get(a).iter().map(|b| b.name()).collect();
                let shown = if buttons.is_empty() {
                    "(none)".into()
                } else {
                    buttons.join(", ")
                };
                if self.pad_shared(a).is_empty() {
                    shown
                } else {
                    format!("! {shown}")
                }
            }
            Row::Macro(i) => self
                .cfg
                .macros
                .get(i)
                .map_or_else(String::new, |(_, line)| line.clone()),
            Row::RestoreKeys | Row::RestorePad | Row::AddMacro => String::new(),
        }
    }

    /// One line on what a line does, for the foot -- the job Continuum's
    /// `infobox` does on its start-up screen.
    fn hint(&self, row: Row) -> String {
        match row {
            Row::Scale => {
                let auto = format!("Auto is {}x, the display's own.", self.display);
                format!(
                    "How much of the map is on screen: further right is closer. \
                     Ctrl+= and Ctrl+- zoom in game. {auto}"
                )
            }
            Row::Fullscreen => "Borderless fullscreen. Applies when saved.".into(),
            Row::Vsync => "Caps the frame rate to the display's. Applies at the next start.".into(),
            Row::Mute => "No sound at all. Applies at the next start.".into(),
            Row::EnterToChat => {
                "On: Enter opens chat and V opens the voice menu. Off: keys type straight into chat."
                    .into()
            }
            Row::Voice => {
                "The voice others hear your voice lines in. Try them in the profile dialog.".into()
            }
            Row::Volume => "How loud, 0 to 100.".into(),
            Row::VoiceVolume => "Voice lines and chat sounds, 0 to 100 of the volume.".into(),
            Row::HudSize => {
                "Text, gauges, chat and menus, against the size the game picks itself.".into()
            }
            Row::RadarSize => "The radar in the corner. Alt still shows the whole map.".into(),
            Row::RadarZoom => "How close the radar's map is: 200% shows half as much, larger.".into(),
            Row::ShipNames => "What the label beside other ships says.".into(),
            Row::ChatLines => {
                "Lines of chat under the world. Auto follows the screen's height, as ?lines does."
                    .into()
            }
            Row::NameWidth => "How much of a sender's name chat shows, as ?namelen sets.".into(),
            Row::FrameRate => "The frame rate line as the game starts. F12 still cycles it.".into(),
            Row::Skin => {
                "The start screen's look. Cmd-K or F7 cycles it there too. Applies when saved."
                    .into()
            }
            Row::Palette => match self.cfg.palette {
                PaletteKind::Standard => "Continuum's own colours.",
                PaletteKind::Deuteranopia => "For red-green colour blindness (green-weak).",
                PaletteKind::Protanopia => "For red-green colour blindness (red-weak).",
                PaletteKind::Tritanopia => "For blue-yellow colour blindness.",
                PaletteKind::HighContrast => "Strong colours on the text and the radar.",
            }
            .into(),
            Row::ChatSize => {
                "How large chat is drawn, over the HUD size. Fewer lines fit as it grows.".into()
            }
            Row::MenuSize => "How large this window is drawn, as far as the screen has room.".into(),
            Row::TextBacking => "A dark plate behind each line of chat, so it reads over any map.".into(),
            Row::Speech => {
                if cfg!(target_arch = "wasm32") {
                    "Chat read aloud by the browser's own voice, in turn.".into()
                } else {
                    "Chat read aloud by the system's voice (say, spd-say or Windows speech).".into()
                }
            }
            Row::Cap(k) => cap_hint(k).into(),
            Row::ReduceMotion => {
                "No screen shake, nothing pulsing or blinking, and a still warp tunnel.".into()
            }
            Row::Key(a) => {
                let with = crate::game::access::conflicts(&self.cfg.bindings, &self.cfg.macros, a);
                if with.is_empty() {
                    format!("{}: {}", self.label(row), self.value(row))
                } else {
                    format!(
                        "{} shares a key with {}: one press sets off both.",
                        self.label(row),
                        with.join(", ")
                    )
                }
            }
            Row::Pad(a) => {
                let with = self.pad_shared(a);
                if with.is_empty() {
                    format!("{}: {}", self.label(row), self.value(row))
                } else {
                    format!(
                        "{} shares a button with {}: one press sets off both.",
                        self.label(row),
                        with.join(", ")
                    )
                }
            }
            Row::RestoreKeys => "Puts every key back as Continuum has it.".into(),
            Row::RestorePad => "Puts every button back to the default layout.".into(),
            Row::Macro(_) => "Type the line it sends; Backspace takes from it.".into(),
            Row::AddMacro => "Then press the key the new macro goes on.".into(),
        }
    }

    /// The zoom as the window shows it: by how many tiles of the map are on
    /// screen across and down, which is what a player is choosing, with the
    /// factor beside it.
    fn zoom_value(&self) -> String {
        let (zoom, name) = match self.cfg.scale {
            Some(z) => (z, format!("{z}x")),
            None => (self.display as f32, "Auto".to_string()),
        };
        let (w, h) = self.screen;
        if w < 1.0 || h < 1.0 {
            return name;
        }
        let tiles = |px: f32| (px / zoom / 16.0).round() as u32;
        format!("{name}: {}x{} tiles", tiles(w), tiles(h))
    }

    /// The question while a key is being waited for.
    fn prompt(&self) -> Option<String> {
        let what = match self.capture? {
            Capture::Replace(a) | Capture::Add(a) | Capture::Pad(a) => action_title(a),
            Capture::Macro => "a new macro".into(),
        };
        let device = if self.capturing() {
            "a key"
        } else {
            "a gamepad button"
        };
        Some(format!("Press {device} for {what} (Esc cancels)"))
    }

    /// Draws the window in the middle of the screen and records where
    /// everything went for [`SettingsUi::click`].
    pub fn draw(&mut self, c: &Canvas, r: &mut Renderer, cursor: Option<(f32, f32)>) {
        self.spots.clear();
        self.screen = (c.view_w * c.scale, c.view_h * c.scale);
        let hovered = |rect: Rect| cursor.is_some_and(|(mx, my)| rect.holds(mx, my));
        let w = COLS * 8.0;
        let left_w = LEFT_COLS * 8.0;
        // As many lines as the screen has room for, so a small window scrolls
        // rather than running off the bottom.
        let room = ((c.view_h - 8.0 - TITLE_H - HEAD_H - FOOT_H) / PITCH).floor();
        let lines = (room.max(0.0) as usize).clamp(MIN_LINES, MAX_LINES);
        let body_h = HEAD_H + lines as f32 * PITCH;
        let h = TITLE_H + body_h + FOOT_H;
        let x = ((c.view_w - w) / 2.0).floor().max(4.0);
        let top = ((c.view_h - h) / 2.0).floor().max(4.0);
        c.panel(r, x, top, w, h);
        c.text_center(r, x + w / 2.0, top + 1.0, color::GREEN, "-= Settings =-");
        c.separator(r, x, top + 13.0, w);
        let y0 = top + TITLE_H;

        // --- The sections, down the left ---------------------------------------
        c.text(r, x + 4.0, y0, color::DARK_RED, "Section");
        for (i, s) in Section::ALL.into_iter().enumerate() {
            let y = y0 + HEAD_H + i as f32 * PITCH;
            let rect = Rect::new(x + 2.0, y - 1.0, left_w - 4.0, 13.0);
            self.spots.push((rect, Spot::Section(s)));
            let current = s == self.section;
            if current || hovered(rect) {
                c.color_rect(r, ui_color::HIGHLIGHT, rect.x, rect.y, rect.w, rect.h);
            }
            let colour = if current { color::WHITE } else { color::GREEN };
            c.text(r, x + 4.0, y, colour, s.title());
        }
        c.color_rect(
            r,
            ui_color::BORDER1,
            x + left_w + 3.0,
            y0 - 3.0,
            1.0,
            body_h + 3.0,
        );

        // --- The section's lines, on the right ----------------------------------
        let px = x + left_w + 12.0;
        let pw = w - left_w - 16.0;
        let cols = (pw / 8.0) as usize;
        let vx = px + LABEL_COLS as f32 * 8.0;
        let (left_head, right_head) = self.section.columns();
        c.text(r, px, y0, color::DARK_RED, left_head);
        c.text(r, vx, y0, color::DARK_RED, right_head);
        let mut y = y0 + HEAD_H;
        for line in wrap(&self.note(), cols, true) {
            if line.is_empty() {
                continue;
            }
            c.text(r, px, y, color::WHITE, &line);
            y += NOTE_PITCH;
        }
        if y > y0 + HEAD_H {
            y += 4.0;
        }
        let rows = self.rows();
        let list_end = y0 + body_h;
        self.visible = (((list_end - y) / PITCH).floor().max(1.0)) as usize;
        self.row = self.row.min(rows.len().saturating_sub(1));
        self.keep_in_view(rows.len());

        // Where the list is, when it is longer than the window: which lines are
        // on show, and the two arrows that move it, on the heading's line.
        if rows.len() > self.visible {
            let last = (self.scroll + self.visible).min(rows.len());
            let at = format!("{}-{} of {}", self.scroll + 1, last, rows.len());
            let right = px + pw;
            let arrows = [
                (right - 8.0, Spot::Scroll(1), "v"),
                (right - 24.0, Spot::Scroll(-1), "^"),
            ];
            for (ax, spot, glyph) in arrows {
                let rect = Rect::new(ax - 3.0, y0 - 1.0, 14.0, 13.0);
                self.spots.push((rect, spot));
                if hovered(rect) {
                    c.color_rect(r, ui_color::HIGHLIGHT, rect.x, rect.y, rect.w, rect.h);
                }
                c.text(r, ax, y0, color::YELLOW, glyph);
            }
            c.text_right(r, right - 40.0, y0, color::DARK_RED, &at);
        }

        for (v, &row) in rows.iter().enumerate().skip(self.scroll).take(self.visible) {
            let ry = y + (v - self.scroll) as f32 * PITCH;
            let rect = Rect::new(px - 2.0, ry - 1.0, pw + 4.0, 13.0);
            self.spots.push((rect, Spot::Row(v)));
            let focused = v == self.row;
            if focused || hovered(rect) {
                c.color_rect(r, ui_color::HIGHLIGHT, rect.x, rect.y, rect.w, rect.h);
            }
            let clash = match row {
                Row::Key(a) => self.clashes(a),
                Row::Pad(a) => !self.pad_shared(a).is_empty(),
                _ => false,
            };
            let label_colour = match (focused, clash) {
                (true, _) => color::YELLOW,
                (false, true) => color::RED,
                (false, false) => color::GREEN,
            };
            match row.kind() {
                Kind::Button => {
                    let text = if focused {
                        format!("[{}]", self.label(row))
                    } else {
                        format!(" {}", self.label(row))
                    };
                    c.text(r, px, ry, color::YELLOW, &text);
                }
                Kind::Toggle => {
                    c.text(r, px, ry, label_colour, &self.label(row));
                    c.text(r, vx, ry, color::WHITE, &self.value(row));
                    if matches!(row, Row::Vsync | Row::Mute) {
                        c.text(r, vx + 6.0 * 8.0, ry, color::GREEN, "(next start)");
                    }
                }
                Kind::Number | Kind::Choice => {
                    c.text(r, px, ry, label_colour, &self.label(row));
                    let more_x = vx + 16.0 + VALUE_COLS as f32 * 8.0;
                    for (ax, dir, glyph) in [(vx, -1, "<"), (more_x, 1, ">")] {
                        let arrow = Rect::new(ax - 3.0, ry - 1.0, 14.0, 13.0);
                        self.spots.push((arrow, Spot::Step(v, dir)));
                        if hovered(arrow) {
                            c.color_rect(r, ui_color::BORDER3, arrow.x, arrow.y, arrow.w, arrow.h);
                        }
                        c.text(r, ax, ry, color::YELLOW, glyph);
                    }
                    c.text(r, vx + 16.0, ry, color::WHITE, &self.value(row));
                }
                Kind::Parts => {
                    c.text(
                        r,
                        px,
                        ry,
                        label_colour,
                        &fit(&self.label(row), LABEL_COLS - 1),
                    );
                    // The buttons from the right edge in, as wide as their words
                    // and a bracket either side, which marks the picked one.
                    let buttons: Vec<(usize, Part)> = row
                        .parts()
                        .iter()
                        .copied()
                        .enumerate()
                        .filter(|(_, p)| *p != Part::Line)
                        .collect();
                    let total: f32 = buttons
                        .iter()
                        .map(|(_, p)| (p.label().len() + 2) as f32 * 8.0)
                        .sum();
                    let mut bx = px + pw - total;
                    let value_room = ((bx - 8.0 - vx) / 8.0).max(1.0) as usize;
                    for (i, part) in buttons {
                        let bw = (part.label().len() + 2) as f32 * 8.0;
                        let button = Rect::new(bx, ry - 1.0, bw, 13.0);
                        self.spots.push((button, Spot::Part(v, i)));
                        if hovered(button) {
                            c.color_rect(r, ui_color::BORDER3, button.x, button.y, button.w, 13.0);
                        }
                        let text = if focused && self.part == i {
                            format!("[{}]", part.label())
                        } else {
                            format!(" {} ", part.label())
                        };
                        c.text(r, bx, ry, color::YELLOW, &text);
                        bx += bw;
                    }
                    let value = self.value(row);
                    if let Row::Macro(_) = row {
                        // The line it sends, which is typed into: the end of it
                        // is what is shown, with the cursor after it.
                        let line_spot =
                            Rect::new(vx - 2.0, ry - 1.0, value_room as f32 * 8.0, 13.0);
                        self.spots.push((line_spot, Spot::Part(v, 0)));
                        let mut shown = value;
                        if focused && self.part == 0 {
                            shown.push('_');
                        }
                        let n = shown.chars().count();
                        let tail: String =
                            shown.chars().skip(n.saturating_sub(value_room)).collect();
                        c.text(r, vx, ry, color::WHITE, &tail);
                    } else {
                        c.text(r, vx, ry, color::WHITE, &fit(&value, value_room));
                    }
                }
            }
        }

        // --- The foot: what is happening, then the keys -------------------------
        let foot = y0 + body_h + 4.0;
        c.separator(r, x, foot, w);
        let width = (w / 8.0 - 1.0) as usize;
        let message = if let Some(p) = self.prompt() {
            Some((p, color::YELLOW))
        } else {
            self.status.clone().map(|s| {
                let colour = if self.warned || s.starts_with("Couldn't") {
                    color::RED
                } else {
                    color::WHITE
                };
                (s, colour)
            })
        };
        // What the pointer is over, or else the picked line: said under the
        // message, or in its place.
        let hint = match cursor.and_then(|(mx, my)| self.spot_at(mx, my)) {
            Some(Spot::Section(s)) => Some(s.hint().to_string()),
            Some(Spot::Row(i) | Spot::Part(i, _) | Spot::Step(i, _)) => {
                rows.get(i).map(|row| self.hint(*row))
            }
            _ => self.current().map(|row| self.hint(row)),
        };
        let mut said: Vec<(String, u32)> = Vec::new();
        if let Some((text, colour)) = message {
            for line in two_lines(&text, width) {
                said.push((line, colour));
            }
        }
        if said.len() < 2
            && let Some(hint) = hint
        {
            for line in wrap(&hint, width, true).into_iter().take(2 - said.len()) {
                said.push((line, color::GREEN));
            }
        }
        for (i, (line, colour)) in said.iter().enumerate() {
            c.text(r, x + 4.0, foot + 6.0 + i as f32 * 12.0, *colour, line);
        }

        // The keys, each a button as well, as on the start-up screen.
        let ky = foot + 36.0;
        let items = [
            ("Tab = Section", Foot::Section),
            ("Enter = Change", Foot::Change),
            ("Ctrl+S = Save", Foot::Save),
            ("Esc = Close", Foot::Close),
        ];
        let total: f32 = items.iter().map(|(t, _)| t.len() as f32 * 8.0).sum::<f32>()
            + 32.0 * (items.len() - 1) as f32;
        let mut kx = (x + w / 2.0 - total / 2.0).floor();
        for (text, foot) in items {
            let tw = text.len() as f32 * 8.0;
            let rect = Rect::new(kx - 2.0, ky - 1.0, tw + 4.0, 13.0);
            self.spots.push((rect, Spot::Foot(foot)));
            if hovered(rect) {
                c.color_rect(r, ui_color::HIGHLIGHT, rect.x, rect.y, rect.w, rect.h);
            }
            c.text(r, kx, ky, color::YELLOW, text);
            kx += tw + 32.0;
        }
    }
}

/// A volume one step of [`VOLUME_STEP`] up or down, landing on the steps:
/// a volume of 63 from the old slider goes to 65 or 60 rather than staying off
/// the grid. `wrap` goes from the top round to nought.
fn volume_step(v: u32, dir: i32, wrap: bool) -> u32 {
    let v = v as i32;
    let next = if dir > 0 {
        (v / VOLUME_STEP + 1) * VOLUME_STEP
    } else {
        (v + VOLUME_STEP - 1) / VOLUME_STEP * VOLUME_STEP - VOLUME_STEP
    };
    if wrap && next > 100 {
        0
    } else {
        next.clamp(0, 100) as u32
    }
}

/// A percentage one step along `(least, most, step)`, landing on the steps.
fn percent(v: u32, (min, max, step): (u32, u32, u32), dir: i32, wrap: bool) -> u32 {
    let next = (v as i32 / step as i32 + dir) * step as i32;
    if wrap && next > max as i32 {
        min
    } else {
        next.clamp(min as i32, max as i32) as u32
    }
}

/// The choice before or after `now` in `all`; `wrap` goes round.
fn cycle<T: Copy + PartialEq>(all: &[T], now: T, dir: i32, wrap: bool) -> T {
    let n = all.len() as i32;
    let i = all.iter().position(|x| *x == now).unwrap_or(0) as i32;
    let next = if wrap {
        (i + dir).rem_euclid(n)
    } else {
        (i + dir).clamp(0, n - 1)
    };
    all[next as usize]
}

/// `text` wrapped onto at most two lines of `width`. What does not fit is cut
/// from the middle rather than the end, because the end is what matters in the
/// longest message there is: the file a save went to, whose name is last.
fn two_lines(text: &str, width: usize) -> Vec<String> {
    let mut lines = wrap(text, width, true);
    if lines.len() > 2 {
        let n = text.chars().count();
        let tail: String = text.chars().skip(n + 2 - width.max(3)).collect();
        lines.truncate(1);
        lines.push(format!("..{tail}"));
    }
    lines
}

/// How wide the window is, in characters: the start-up screen's width.
const COLS: f32 = 72.0;
/// How wide the window is at its usual size, border and margin included, in UI
/// pixels: what the window's size is checked against the screen with.
pub const WINDOW_WIDTH: f32 = COLS * 8.0 + 16.0;
/// The section list's share of it.
const LEFT_COLS: f32 = 15.0;
/// Where a line's value starts, in characters from the left of its pane.
const LABEL_COLS: usize = 15;
/// The room a number or a choice has between its arrows: enough for the
/// zoom's "1.375x: 120x70 tiles".
const VALUE_COLS: usize = 21;
/// Line spacing, as the start-up screen's profile lines have it.
const PITCH: f32 = 14.0;
/// The spacing of a section's note.
const NOTE_PITCH: f32 = 12.0;
/// The title and the rule under it.
const TITLE_H: f32 = 20.0;
/// A pane's column headings.
const HEAD_H: f32 = 16.0;
/// The rule, two lines of message and the keys.
const FOOT_H: f32 = 56.0;
/// The fewest and the most lines a section shows at once.
const MIN_LINES: usize = 7;
const MAX_LINES: usize = 18;

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(k: &[KeyCode]) -> Vec<Stroke> {
        k.iter().copied().map(Stroke::press).collect()
    }

    fn typed(s: &str) -> Vec<Stroke> {
        s.chars().map(Stroke::text).collect()
    }

    fn press(ui: &mut SettingsUi, k: &[KeyCode]) -> UiAction {
        ui.input(&keys(k), false, false)
    }

    #[test]
    fn capturing_keys() {
        let mut ui = SettingsUi::new(Config::default());
        ui.capture = Some(Capture::Replace(Action::Gun));
        ui.capture(KeyCode::Space, false, true);
        assert_eq!(
            ui.cfg.bindings.get(Action::Gun),
            &[Binding {
                key: KeyCode::Space,
                mods: Mods::Ctrl
            }]
        );
        assert!(!ui.capturing());
        // A modifier key on its own doesn't count as its own modifier.
        ui.capture = Some(Capture::Add(Action::Gun));
        ui.capture(KeyCode::ControlRight, false, true);
        assert_eq!(ui.cfg.bindings.get(Action::Gun).len(), 2);
        assert_eq!(ui.cfg.bindings.get(Action::Gun)[1].mods, Mods::Any);
        // Escape cancels; macros get an empty line to fill in.
        ui.capture = Some(Capture::Macro);
        ui.capture(KeyCode::Escape, false, false);
        assert!(ui.cfg.macros.is_empty());
        ui.capture = Some(Capture::Macro);
        ui.capture(KeyCode::F9, true, false);
        assert_eq!(ui.cfg.macros.len(), 1);
        assert_eq!(ui.cfg.macros[0].0.mods, Mods::Shift);
    }

    /// The voice is chosen under Accessibility, next to Enter-to-chat.
    #[test]
    fn voice_row_picks_between_the_voices() {
        let mut ui = SettingsUi::new_at(Config::default(), Some(Section::Accessibility));
        for _ in 0..8 {
            if ui.current() == Some(Row::Voice) {
                break;
            }
            press(&mut ui, &[KeyCode::ArrowDown]);
        }
        assert_eq!(ui.current(), Some(Row::Voice));
        assert_eq!(ui.value(Row::Voice), "Classic");
        press(&mut ui, &[KeyCode::ArrowRight]);
        assert_eq!(ui.cfg.voice, 2);
        assert_eq!(ui.value(Row::Voice), "Vet pilot");
        press(&mut ui, &[KeyCode::ArrowLeft]);
        assert_eq!(ui.cfg.voice, 1);
        press(&mut ui, &[KeyCode::Enter]);
        press(&mut ui, &[KeyCode::Enter]);
        assert_eq!(ui.cfg.voice, 1, "Enter goes round");
    }

    /// Tab walks the sections and comes round; Shift+Tab walks them back.
    #[test]
    fn tab_moves_between_the_sections() {
        let mut ui = SettingsUi::new(Config::default());
        assert_eq!(ui.section, Section::Video);
        for want in [
            Section::Hud,
            Section::Audio,
            Section::Accessibility,
            Section::Clarity,
            Section::Keys,
            Section::Gamepad,
            Section::Macros,
            Section::Video,
        ] {
            press(&mut ui, &[KeyCode::Tab]);
            assert_eq!(ui.section, want);
        }
        ui.input(&keys(&[KeyCode::Tab]), true, false);
        assert_eq!(ui.section, Section::Macros);
    }

    /// Up and Down go round the lines; a number moves with Left and Right and
    /// stops at its ends, and the zoom's bottom is Auto, from the display.
    #[test]
    fn the_arrows_move_and_change() {
        let mut ui = SettingsUi::new(Config::default());
        assert_eq!(ui.current(), Some(Row::Scale));
        press(&mut ui, &[KeyCode::ArrowUp]);
        assert_eq!(ui.current(), Some(Row::Vsync), "Up from the top goes round");
        press(&mut ui, &[KeyCode::ArrowDown]);
        assert_eq!(ui.current(), Some(Row::Scale));

        // On a display of scale 1, Auto is 1x: the first steps in are the
        // fine ones between 1 and 2.
        press(&mut ui, &[KeyCode::ArrowRight]);
        assert_eq!(ui.cfg.scale, Some(1.125));
        press(&mut ui, &[KeyCode::ArrowRight; 3]);
        assert_eq!(ui.cfg.scale, Some(1.5));
        press(&mut ui, &[KeyCode::ArrowLeft; 7]);
        assert_eq!(ui.cfg.scale, None, "the bottom is Auto, from the display");
        press(&mut ui, &[KeyCode::ArrowRight; 40]);
        assert_eq!(
            ui.cfg.scale,
            Some(8.0),
            "and the top is the renderer's limit"
        );
        // Enter steps up and goes round, so one key reaches every value.
        press(&mut ui, &[KeyCode::Enter]);
        assert_eq!(ui.cfg.scale, None);
        // On a high-DPI display Auto is 2x, between 1.875 and 2.25: Left goes
        // further out from it and Right closer in.
        ui.set_display_scale(2);
        press(&mut ui, &[KeyCode::Home, KeyCode::ArrowLeft]);
        assert_eq!(ui.cfg.scale, Some(1.875));
        press(&mut ui, &[KeyCode::ArrowRight]);
        assert_eq!(ui.cfg.scale, None);
        press(&mut ui, &[KeyCode::ArrowRight]);
        assert_eq!(ui.cfg.scale, Some(2.25));
    }

    /// The volume moves in fives and lands on them, whatever the old slider left.
    #[test]
    fn the_volume_moves_in_steps() {
        let mut ui = SettingsUi::new(Config {
            volume: 63,
            ..Config::default()
        });
        press(&mut ui, &[KeyCode::Tab, KeyCode::Tab, KeyCode::ArrowDown]);
        assert_eq!(ui.current(), Some(Row::Volume));
        press(&mut ui, &[KeyCode::ArrowRight]);
        assert_eq!(ui.cfg.volume, 65);
        press(&mut ui, &[KeyCode::ArrowLeft, KeyCode::ArrowLeft]);
        assert_eq!(ui.cfg.volume, 55);
        press(&mut ui, &[KeyCode::ArrowRight; 30]);
        assert_eq!(ui.cfg.volume, 100);
        press(&mut ui, &[KeyCode::ArrowLeft; 30]);
        assert_eq!(ui.cfg.volume, 0);
    }

    /// Enter and the arrows flip a switch; the palette cycles through every
    /// one there is.
    #[test]
    fn switches_flip_and_the_palette_cycles() {
        let mut ui = SettingsUi::new(Config::default());
        press(&mut ui, &[KeyCode::ArrowDown, KeyCode::Enter]);
        assert!(ui.cfg.fullscreen);
        press(&mut ui, &[KeyCode::ArrowRight]);
        assert!(!ui.cfg.fullscreen);

        press(&mut ui, &[KeyCode::Tab, KeyCode::Tab, KeyCode::Tab]);
        assert_eq!(ui.current(), Some(Row::Palette));
        let mut seen = vec![ui.cfg.palette];
        for _ in 1..PaletteKind::ALL.len() {
            press(&mut ui, &[KeyCode::Enter]);
            seen.push(ui.cfg.palette);
        }
        assert_eq!(seen, PaletteKind::ALL);
        press(&mut ui, &[KeyCode::Enter]);
        assert_eq!(ui.cfg.palette, PaletteKind::Standard, "and comes round");
    }

    /// The HUD section's numbers move in their own steps and stop at their
    /// ends; its choices go round with Enter.
    #[test]
    fn the_hud_section_steps_its_sizes_and_choices() {
        let mut ui = SettingsUi::new(Config::default());
        press(&mut ui, &[KeyCode::Tab]);
        assert_eq!(ui.current(), Some(Row::HudSize));
        press(&mut ui, &[KeyCode::ArrowRight]);
        assert_eq!(ui.cfg.view.hud_size, 125);
        press(&mut ui, &[KeyCode::ArrowLeft; 20]);
        assert_eq!(ui.cfg.view.hud_size, HUD_SIZE.0);
        press(&mut ui, &[KeyCode::ArrowDown, KeyCode::ArrowRight]);
        assert_eq!(ui.cfg.view.radar_size, 125);
        press(
            &mut ui,
            &[KeyCode::ArrowDown, KeyCode::ArrowRight, KeyCode::ArrowRight],
        );
        assert_eq!(ui.cfg.view.radar_zoom, 150);
        press(&mut ui, &[KeyCode::ArrowDown]);
        assert_eq!(ui.current(), Some(Row::ShipNames));
        press(&mut ui, &[KeyCode::Enter]);
        assert_eq!(ui.cfg.view.ship_names, ShipNames::Name);
        press(&mut ui, &[KeyCode::Enter, KeyCode::Enter]);
        assert_eq!(ui.cfg.view.ship_names, ShipNames::NameAndBounty, "round");
        press(&mut ui, &[KeyCode::ArrowDown, KeyCode::ArrowRight]);
        assert_eq!(ui.cfg.view.chat_lines, Some(1), "Auto, then one line");
        press(&mut ui, &[KeyCode::ArrowLeft]);
        assert_eq!(ui.cfg.view.chat_lines, None);
        press(&mut ui, &[KeyCode::ArrowDown, KeyCode::ArrowRight]);
        assert_eq!(ui.cfg.view.name_width, 11);
        press(&mut ui, &[KeyCode::ArrowDown, KeyCode::ArrowRight]);
        assert_eq!(ui.cfg.view.frame_rate, FrameRate::On);
    }

    /// The zoom is named by how much of the map it shows on this screen.
    #[test]
    fn the_zoom_reads_as_tiles_on_screen() {
        let mut ui = SettingsUi::new(Config::default());
        ui.set_display_scale(2);
        assert_eq!(
            ui.zoom_value(),
            "Auto",
            "before the window knows the screen"
        );
        ui.screen = (1920.0, 1080.0);
        assert_eq!(ui.zoom_value(), "Auto: 60x34 tiles");
        ui.cfg.scale = Some(1.5);
        assert_eq!(ui.zoom_value(), "1.5x: 80x45 tiles");
        assert!(ui.zoom_value().len() <= VALUE_COLS);
        ui.cfg.scale = Some(1.375);
        assert!(ui.zoom_value().len() <= VALUE_COLS, "{}", ui.zoom_value());
    }

    /// The Skin line cycles through the skins it was given and comes round;
    /// with none given there is no Skin line.
    #[test]
    fn skin_row_cycles_and_saves() {
        let plain = SettingsUi::new(Config::default());
        assert!(!plain.rows().contains(&Row::Skin));
        let mut ui = SettingsUi::new(Config::default());
        ui.set_skins(vec![
            "Dare".into(),
            "Dare Night".into(),
            "Pipe Dreams".into(),
        ]);
        assert_eq!(ui.rows().last(), Some(&Row::Skin));
        press(&mut ui, &[KeyCode::ArrowDown; 3]);
        assert_eq!(ui.current(), Some(Row::Skin));
        press(&mut ui, &[KeyCode::Enter]);
        assert_eq!(ui.cfg.skin, "Dare Night");
        press(&mut ui, &[KeyCode::Enter, KeyCode::Enter]);
        assert_eq!(ui.cfg.skin, "Dare", "and comes round");
        assert!(
            ui.cfg
                .to_text(&oss_session::security::MechanismRegistry::builtin())
                .contains("skin = Dare")
        );
    }

    /// A key is rebound from the keyboard alone: Enter on its line waits for a
    /// key, which becomes its only one; Right then Enter adds a second; Clear
    /// clears them.
    #[test]
    fn a_key_is_rebound_from_the_keyboard() {
        let mut ui = SettingsUi::new(Config::default());
        press(&mut ui, &[KeyCode::Tab; 5]);
        let gun = Action::ALL.iter().position(|a| *a == Action::Gun).unwrap();
        for _ in 0..gun {
            press(&mut ui, &[KeyCode::ArrowDown]);
        }
        assert_eq!(ui.current(), Some(Row::Key(Action::Gun)));

        press(&mut ui, &[KeyCode::Enter]);
        assert!(ui.capturing());
        ui.input(&keys(&[KeyCode::KeyJ]), false, false);
        assert!(!ui.capturing());
        assert_eq!(ui.cfg.bindings.get(Action::Gun).len(), 1);
        assert_eq!(ui.cfg.bindings.get(Action::Gun)[0].key, KeyCode::KeyJ);
        assert_eq!(ui.status.as_deref(), Some("Bound J"));

        press(&mut ui, &[KeyCode::ArrowRight, KeyCode::Enter]);
        ui.input(&keys(&[KeyCode::KeyK]), true, false);
        assert_eq!(ui.cfg.bindings.get(Action::Gun).len(), 2);
        assert_eq!(ui.cfg.bindings.get(Action::Gun)[1].mods, Mods::Shift);

        press(&mut ui, &[KeyCode::ArrowRight, KeyCode::Enter]);
        assert!(ui.cfg.bindings.get(Action::Gun).is_empty());

        // The last line puts them all back.
        press(&mut ui, &[KeyCode::End, KeyCode::Enter]);
        assert_eq!(ui.cfg.bindings, Config::default().bindings);
    }

    /// The Clarity section steps each cap in tens from 100 down to none, and
    /// flips reduce motion; nothing a zone sends is involved.
    #[test]
    fn the_clarity_section_caps_and_reduces_motion() {
        let mut ui = SettingsUi::new_at(Config::default(), Some(Section::Clarity));
        assert_eq!(ui.current(), Some(Row::Cap("background")));
        assert_eq!(
            ui.value(Row::Cap("background")),
            "100% (as the zone has it)"
        );
        press(&mut ui, &[KeyCode::ArrowLeft; 3]);
        assert_eq!(ui.cfg.clarity.background, 70);
        assert_eq!(ui.value(Row::Cap("background")), "70% at most");
        press(&mut ui, &[KeyCode::ArrowLeft; 20]);
        assert_eq!(ui.cfg.clarity.background, 0);
        assert_eq!(ui.value(Row::Cap("background")), "None");
        // Every cap has a line, lighting and bloom with the rest.
        let rows = ui.rows();
        for key in ["flash", "shake", "light", "bloom"] {
            assert!(rows.contains(&Row::Cap(key)), "{key}");
            assert!(!cap_hint(key).is_empty() && cap_label(key) != "?");
        }
        press(&mut ui, &[KeyCode::End]);
        assert_eq!(ui.current(), Some(Row::ReduceMotion));
        press(&mut ui, &[KeyCode::Enter]);
        assert!(ui.cfg.clarity.reduce_motion);
        press(
            &mut ui,
            &[KeyCode::Home, KeyCode::ArrowDown, KeyCode::ArrowLeft],
        );
        assert_eq!(ui.cfg.clarity.flash, 90);
    }

    /// The Accessibility section's sizes, backing and speech, from the keys.
    #[test]
    fn the_accessibility_section_sets_sizes_backing_and_speech() {
        use crate::game::access::Speech;
        let mut ui = SettingsUi::new_at(Config::default(), Some(Section::Accessibility));
        let go = |ui: &mut SettingsUi, row: Row| {
            press(ui, &[KeyCode::Home]);
            while ui.current() != Some(row) {
                press(ui, &[KeyCode::ArrowDown]);
            }
        };
        go(&mut ui, Row::TextBacking);
        press(&mut ui, &[KeyCode::Enter]);
        assert!(ui.cfg.access.text_backing);
        go(&mut ui, Row::ChatSize);
        press(&mut ui, &[KeyCode::ArrowRight; 2]);
        assert_eq!(ui.cfg.access.chat_size, 150);
        press(&mut ui, &[KeyCode::ArrowRight; 20]);
        assert_eq!(ui.cfg.access.chat_size, 300, "stops at the top");
        go(&mut ui, Row::MenuSize);
        press(&mut ui, &[KeyCode::ArrowRight]);
        assert_eq!(ui.cfg.access.menu_size, 125);
        go(&mut ui, Row::Speech);
        let mut seen = vec![ui.cfg.access.speech];
        for _ in 1..Speech::ALL.len() {
            press(&mut ui, &[KeyCode::Enter]);
            seen.push(ui.cfg.access.speech);
        }
        assert_eq!(seen, Speech::ALL);
    }

    /// A key that another action already has is bound, and the window says
    /// so, marks the line, and counts it in the Keys note.
    #[test]
    fn a_shared_key_is_warned_about() {
        let mut ui = SettingsUi::new_at(Config::default(), Some(Section::Keys));
        assert!(!ui.note().contains("share"), "{}", ui.note());
        ui.capture = Some(Capture::Replace(Action::Thor));
        ui.capture(KeyCode::F3, false, false);
        let status = ui.status.clone().unwrap();
        assert!(status.contains("also sets off rocket"), "{status}");
        assert!(ui.value(Row::Key(Action::Thor)).starts_with("! "));
        assert!(ui.value(Row::Key(Action::Rocket)).starts_with("! "));
        assert!(ui.hint(Row::Key(Action::Rocket)).contains("thor"));
        assert!(ui.note().starts_with("2 actions share"), "{}", ui.note());
        // Restoring Continuum's keys clears it.
        press(&mut ui, &[KeyCode::End, KeyCode::Enter]);
        assert!(!ui.value(Row::Key(Action::Thor)).starts_with('!'));
        // A macro on a key an action has is warned about too.
        ui.capture = Some(Capture::Macro);
        ui.capture(KeyCode::F6, false, false);
        assert!(ui.status.clone().unwrap().contains("thor"));
    }

    /// Two actions on one gamepad button are marked as well.
    #[test]
    fn a_shared_pad_button_is_marked() {
        let mut ui = SettingsUi::new_at(Config::default(), Some(Section::Gamepad));
        assert!(Action::ALL.iter().all(|&a| ui.pad_shared(a).is_empty()));
        ui.capture = Some(Capture::Pad(Action::Bomb));
        assert!(ui.capture_pad(PadButton::South));
        assert_eq!(ui.pad_shared(Action::Gun), vec!["bomb".to_string()]);
        assert!(ui.value(Row::Pad(Action::Gun)).starts_with("! "));
    }

    /// The whole window can be worked from a gamepad: the D-pad moves, A
    /// changes, the shoulders change section, Start saves and B closes.
    #[test]
    fn a_gamepad_works_the_window() {
        let mut ui = SettingsUi::new(Config::default());
        let pad = |ui: &mut SettingsUi, b: PadButton| {
            let (stroke, shift, ctrl) = crate::game::access::pad_stroke(b).unwrap();
            ui.input(&[stroke], shift, ctrl)
        };
        for _ in 0..3 {
            pad(&mut ui, PadButton::R1);
        }
        assert_eq!(ui.section, Section::Accessibility);
        pad(&mut ui, PadButton::R1);
        pad(&mut ui, PadButton::L1);
        assert_eq!(ui.section, Section::Accessibility, "L1 goes back");
        pad(&mut ui, PadButton::DPadDown);
        assert_eq!(ui.current(), Some(Row::TextBacking));
        pad(&mut ui, PadButton::South);
        assert!(ui.cfg.access.text_backing);
        pad(&mut ui, PadButton::DPadDown);
        pad(&mut ui, PadButton::DPadRight);
        assert_eq!(ui.cfg.access.chat_size, 125);
        assert_eq!(pad(&mut ui, PadButton::Start), UiAction::Save);
        ui.mark_saved();
        assert_eq!(pad(&mut ui, PadButton::East), UiAction::Close);
    }

    /// The window's size only ever grows it, and never past the screen.
    #[test]
    fn the_window_zoom_stays_sane() {
        let mut ui = SettingsUi::new(Config::default());
        assert_eq!(ui.zoom(), 1.0);
        ui.set_zoom(2.0);
        assert_eq!(ui.zoom(), 2.0);
        ui.set_zoom(0.5);
        assert_eq!(ui.zoom(), 1.0);
        ui.set_zoom(f32::NAN);
        assert_eq!(ui.zoom(), 1.0);
    }

    /// Esc during a gamepad capture stops the capture, not the window.
    #[test]
    fn escape_cancels_a_gamepad_capture_first() {
        let mut ui = SettingsUi::new(Config::default());
        press(&mut ui, &[KeyCode::Tab; 6]);
        assert_eq!(ui.section, Section::Gamepad);
        press(&mut ui, &[KeyCode::Enter]);
        assert!(ui.capture.is_some());
        assert_eq!(press(&mut ui, &[KeyCode::Escape]), UiAction::None);
        assert!(ui.capture.is_none());
        assert!(!ui.capture_pad(PadButton::South));
        assert_eq!(press(&mut ui, &[KeyCode::Escape]), UiAction::Close);
    }

    /// A macro is made, typed, edited and removed with the keyboard alone, and
    /// the cursor is put on its line as soon as its key is pressed.
    #[test]
    fn a_macro_is_made_and_typed_from_the_keyboard() {
        let mut ui = SettingsUi::new(Config::default());
        ui.input(&keys(&[KeyCode::Tab]), true, false);
        assert_eq!(ui.current(), Some(Row::AddMacro));
        press(&mut ui, &[KeyCode::Enter]);
        assert!(ui.capturing());
        press(&mut ui, &[KeyCode::F9]);
        assert_eq!(ui.current(), Some(Row::Macro(0)));
        ui.input(&typed("'help at base!"), false, false);
        press(&mut ui, &[KeyCode::Backspace]);
        assert_eq!(ui.cfg.macros[0].1, "'help at base");
        // Ctrl with a letter is a command, not typing.
        let saved = ui.input(&[Stroke::press(KeyCode::KeyS).typing('s')], false, true);
        assert_eq!(saved, UiAction::Save);
        assert_eq!(ui.cfg.macros[0].1, "'help at base");

        press(&mut ui, &[KeyCode::ArrowRight, KeyCode::Enter]);
        assert!(ui.cfg.macros.is_empty());
        assert_eq!(ui.current(), Some(Row::AddMacro));
    }

    /// Typing does nothing on a line that does not take text.
    #[test]
    fn typing_changes_nothing_elsewhere() {
        let mut ui = SettingsUi::new(Config::default());
        let before = ui.cfg.clone();
        for _ in Section::ALL {
            ui.input(&typed("qwerty 123"), false, false);
            press(&mut ui, &[KeyCode::Tab]);
        }
        assert_eq!(ui.cfg, before);
    }

    /// Unsaved changes are not lost to one Esc: the first says so, the second
    /// closes. Saved, or unchanged, one Esc closes.
    #[test]
    fn closing_warns_once_about_unsaved_changes() {
        let mut ui = SettingsUi::new(Config::default());
        assert_eq!(press(&mut ui, &[KeyCode::Escape]), UiAction::Close);

        press(&mut ui, &[KeyCode::ArrowDown, KeyCode::Enter]);
        assert_eq!(press(&mut ui, &[KeyCode::Escape]), UiAction::None);
        assert!(
            ui.status
                .as_deref()
                .is_some_and(|s| s.contains("Not saved"))
        );
        assert_eq!(press(&mut ui, &[KeyCode::Escape]), UiAction::Close);

        ui.warned = false;
        ui.mark_saved();
        assert_eq!(press(&mut ui, &[KeyCode::Escape]), UiAction::Close);
    }

    /// A long list keeps the picked line in view, and the wheel carries the
    /// picked line with it rather than scrolling it out of the window.
    #[test]
    fn a_long_list_scrolls_with_the_picked_line() {
        let mut ui = SettingsUi::new(Config::default());
        press(&mut ui, &[KeyCode::Tab; 5]);
        ui.visible = 10;
        let len = ui.rows().len();
        assert!(len > 30);
        press(&mut ui, &[KeyCode::End]);
        ui.keep_in_view(len);
        assert_eq!(ui.scroll, len - 10);
        press(&mut ui, &[KeyCode::Home]);
        ui.keep_in_view(len);
        assert_eq!(ui.scroll, 0);
        ui.scroll(3);
        assert_eq!((ui.scroll, ui.row), (3, 3), "the picked line came along");
        ui.scroll(1000);
        assert_eq!(ui.scroll, len - 10);
        ui.scroll(-1000);
        assert_eq!(ui.scroll, 0);
        assert_eq!(ui.row, 9, "still on the list");
    }

    /// Everything the keys do, a click does. The regions are the ones the
    /// window records as it draws, set here by hand because drawing needs a
    /// window.
    #[test]
    fn the_pointer_does_what_the_keys_do() {
        let mut ui = SettingsUi::new(Config::default());
        ui.spots = vec![
            (
                Rect::new(0.0, 0.0, 100.0, 13.0),
                Spot::Section(Section::Audio),
            ),
            (Rect::new(0.0, 20.0, 100.0, 13.0), Spot::Row(0)),
            (Rect::new(0.0, 34.0, 100.0, 13.0), Spot::Row(1)),
            (Rect::new(120.0, 34.0, 14.0, 13.0), Spot::Step(1, 1)),
            (Rect::new(0.0, 60.0, 40.0, 13.0), Spot::Foot(Foot::Save)),
            (Rect::new(50.0, 60.0, 40.0, 13.0), Spot::Foot(Foot::Close)),
            (
                Rect::new(100.0, 60.0, 40.0, 13.0),
                Spot::Foot(Foot::Section),
            ),
        ];
        ui.click(10.0, 5.0);
        assert_eq!(ui.section, Section::Audio);
        ui.click(10.0, 25.0);
        assert!(ui.cfg.mute, "a click on a switch flips it");
        ui.click(10.0, 40.0);
        assert_eq!(ui.current(), Some(Row::Volume));
        assert_eq!(
            ui.cfg.volume, 60,
            "a click on a number's line only picks it"
        );
        ui.click(125.0, 40.0);
        assert_eq!(ui.cfg.volume, 65, "its arrow moves it");
        assert_eq!(ui.click(10.0, 65.0), UiAction::Save);
        ui.mark_saved();
        ui.click(110.0, 65.0);
        assert_eq!(ui.section, Section::Accessibility);
        assert_eq!(ui.click(60.0, 65.0), UiAction::Close);
        assert_eq!(ui.click(500.0, 500.0), UiAction::None, "outside everything");
    }

    /// A button along a line is pressed by clicking it, and a click while a
    /// key is awaited stops the wait rather than doing anything else.
    #[test]
    fn a_click_presses_a_button_or_stops_a_capture() {
        let mut ui = SettingsUi::new(Config::default());
        press(&mut ui, &[KeyCode::Tab; 5]);
        ui.spots = vec![
            (Rect::new(0.0, 0.0, 200.0, 13.0), Spot::Row(0)),
            (Rect::new(100.0, 0.0, 40.0, 13.0), Spot::Part(0, 0)),
            (Rect::new(150.0, 0.0, 40.0, 13.0), Spot::Part(0, 2)),
        ];
        ui.click(160.0, 5.0);
        assert!(ui.cfg.bindings.get(Action::ALL[0]).is_empty(), "Clear");
        ui.click(110.0, 5.0);
        assert!(ui.capturing(), "Change");
        ui.click(160.0, 5.0);
        assert!(!ui.capturing());
        assert_eq!(ui.status.as_deref(), Some("Cancelled"));
        assert!(ui.cfg.bindings.get(Action::ALL[0]).is_empty());
    }

    /// A message too long for two lines keeps its end, where a saved file's
    /// name is.
    #[test]
    fn a_long_message_keeps_its_end() {
        assert_eq!(two_lines("Saved", 20), vec!["Saved"]);
        let long = format!("Saved to /{}/oss-client.ini", "x".repeat(60));
        let lines = two_lines(&long, 30);
        assert_eq!(lines.len(), 2);
        assert!(lines[1].starts_with(".."));
        assert!(lines[1].ends_with("oss-client.ini"));
        assert_eq!(lines[1].chars().count(), 30);
    }

    #[test]
    fn labels_read_as_words() {
        assert_eq!(action_title(Action::StatBoxUp), "Statbox up");
        assert_eq!(action_title(Action::Gun), "Gun");
        assert_eq!(fit("abcdef", 6), "abcdef");
        assert_eq!(fit("abcdefg", 6), "abcd..");
        let shift_up = Binding {
            key: KeyCode::ArrowUp,
            mods: Mods::Shift,
        };
        assert_eq!(binding_label(&shift_up), "Shift+Up");
    }
}
