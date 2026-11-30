//! Accessibility: the player's own text sizes, chat backing, spoken chat, key
//! conflicts, gamepad navigation of the settings window, and the colours a
//! colour-blind palette puts on what a zone colours itself.
//!
//! **The player's, never the zone's.** Nothing a zone sends changes anything
//! here: where a zone picks a colour (the Dare HUD's text lines), a palette other
//! than the standard one moves it onto the palette's own colour of the same
//! meaning ([`palette_rgba`]), and a zone's replacement art for the energy bar
//! is drawn in the palette's colours rather than its own ([`energy_rgba`]).
//!
//! Saved in `[accessibility]` beside the palette, in `oss-client.ini` and in the
//! browser's per-pilot copy of the same text. The settings in force are kept per
//! thread by [`current`] and [`set_current`], as [`super::clarity`] keeps its
//! caps, so drawing code reads them without them being threaded through.

use std::cell::Cell;

use winit::keyboard::KeyCode;

use super::input::{Action, Binding, Bindings, Mods, PadButton, Stroke};
use super::palette::PaletteKind;

/// Whose chat is read aloud.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Speech {
    #[default]
    Off,
    /// Private messages only.
    Private,
    /// Private and team messages.
    Team,
    /// Every line with a sender, and the zone's own (arena) lines.
    All,
}

impl Speech {
    pub const ALL: [Speech; 4] = [Speech::Off, Speech::Private, Speech::Team, Speech::All];

    pub fn name(self) -> &'static str {
        match self {
            Speech::Off => "off",
            Speech::Private => "private",
            Speech::Team => "team",
            Speech::All => "all",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|v| v.name().eq_ignore_ascii_case(s.trim()))
    }

    /// Whether a line of chat type `kind` is read aloud.
    pub fn speaks(self, kind: u8) -> bool {
        use oss_session::chat_type as t;
        let private = matches!(kind, t::PRIVATE | t::REMOTE_PRIVATE);
        let team = matches!(kind, t::FREQ | t::ENEMY_FREQ);
        match self {
            Speech::Off => false,
            Speech::Private => private,
            Speech::Team => private || team,
            Speech::All => {
                private
                    || team
                    || matches!(
                        kind,
                        t::PUBLIC | t::PUBLIC_MACRO | t::ARENA | t::CHANNEL | t::WARNING
                    )
            }
        }
    }
}

/// The accessibility settings beyond the palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Access {
    /// The chat log's text, as a percentage of the HUD's size.
    pub chat_size: u32,
    /// The settings window, as a percentage of its usual size.
    pub menu_size: u32,
    /// A dark plate behind each line of chat, so it reads over any map.
    pub text_backing: bool,
    /// Chat read aloud.
    pub speech: Speech,
}

impl Default for Access {
    fn default() -> Self {
        DEFAULT
    }
}

const DEFAULT: Access = Access {
    chat_size: 100,
    menu_size: 100,
    text_backing: false,
    speech: Speech::Off,
};

/// The keys of `[accessibility]` read by [`Access::set`].
pub const KEYS: [&str; 4] = ["chat_size", "menu_size", "text_backing", "speech"];

/// Least, most and one step of the chat's size.
pub const CHAT_SIZE: (u32, u32, u32) = (100, 300, 25);
/// Least, most and one step of the settings window's size.
pub const MENU_SIZE: (u32, u32, u32) = (100, 300, 25);

impl Access {
    /// Reads one `[accessibility]` line. `None` for a key that is not one of
    /// these (the palette is read by the settings file itself).
    pub fn set(&mut self, key: &str, value: &str) -> Option<Result<(), String>> {
        let v = value.trim();
        let stepped = |v: &str, (min, max, step): (u32, u32, u32)| {
            v.trim_end_matches('%')
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|n| (min..=max).contains(n))
                .map(|n| (n + step / 2) / step * step)
                .ok_or_else(|| format!("expected a percentage {min}-{max}, got `{v}`"))
        };
        Some(match key {
            "chat_size" => stepped(v, CHAT_SIZE).map(|n| self.chat_size = n),
            "menu_size" => stepped(v, MENU_SIZE).map(|n| self.menu_size = n),
            "text_backing" => match v.to_ascii_lowercase().as_str() {
                "true" | "yes" | "on" | "1" => {
                    self.text_backing = true;
                    Ok(())
                }
                "false" | "no" | "off" | "0" => {
                    self.text_backing = false;
                    Ok(())
                }
                _ => Err(format!("expected true or false, got `{v}`")),
            },
            "speech" => Speech::from_name(v)
                .map(|s| self.speech = s)
                .ok_or_else(|| format!("unknown speech `{v}`: off, private, team or all")),
            _ => return None,
        })
    }

    /// Its lines of the `[accessibility]` section, after the palette's.
    pub fn to_text(&self) -> String {
        format!(
            "chat_size = {}     ; chat text, {}-{} percent of the HUD's size\n\
             menu_size = {}     ; the settings window, {}-{} percent\n\
             text_backing = {}  ; a dark plate behind chat\n\
             speech = {}        ; chat read aloud: off, private, team or all\n",
            self.chat_size,
            CHAT_SIZE.0,
            CHAT_SIZE.1,
            self.menu_size,
            MENU_SIZE.0,
            MENU_SIZE.1,
            self.text_backing,
            self.speech.name(),
        )
    }

    /// The chat's size against the HUD's, as a factor.
    pub fn chat_factor(&self) -> f32 {
        self.chat_size.clamp(CHAT_SIZE.0, CHAT_SIZE.1) as f32 / 100.0
    }

    /// The settings window's size, as a factor.
    pub fn menu_factor(&self) -> f32 {
        self.menu_size.clamp(MENU_SIZE.0, MENU_SIZE.1) as f32 / 100.0
    }
}

thread_local! {
    static CURRENT: Cell<(Access, PaletteKind)> = const { Cell::new((DEFAULT, PaletteKind::Standard)) };
}

/// The accessibility settings in force on this thread.
pub fn current() -> Access {
    CURRENT.with(Cell::get).0
}

/// The palette in force on this thread.
pub fn palette() -> PaletteKind {
    CURRENT.with(Cell::get).1
}

/// Puts these settings, and `palette`, in force on this thread.
pub fn set_current(a: Access, palette: PaletteKind) {
    CURRENT.with(|cell| cell.set((a, palette)));
}

// --- Key conflicts -------------------------------------------------------------------

/// Whether two modifier needs can both be met by one keystroke.
fn mods_overlap(a: Mods, b: Mods) -> bool {
    a == Mods::Any || b == Mods::Any || a == b
}

/// Whether one keystroke would fire both bindings.
pub fn clash(a: &Binding, b: &Binding) -> bool {
    same_key(a.key, b.key) && mods_overlap(a.mods, b.mods)
}

/// The left and right Shift, Ctrl and Alt are one key to a player.
fn same_key(a: KeyCode, b: KeyCode) -> bool {
    use KeyCode as K;
    let side = |k: KeyCode| match k {
        K::ShiftRight => K::ShiftLeft,
        K::ControlRight => K::ControlLeft,
        K::AltRight => K::AltLeft,
        other => other,
    };
    side(a) == side(b)
}

/// What else one of `action`'s keys sets off: other actions and macros, by name.
///
/// Two actions sharing a key both fire, which is almost never wanted, so the
/// settings window marks every such line and says what it clashes with.
pub fn conflicts(bindings: &Bindings, macros: &[(Binding, String)], action: Action) -> Vec<String> {
    let mine = bindings.get(action);
    let mut out: Vec<String> = Vec::new();
    for other in Action::ALL {
        if other == action {
            continue;
        }
        if bindings
            .get(other)
            .iter()
            .any(|b| mine.iter().any(|m| clash(m, b)))
        {
            out.push(other.name().replace('_', " "));
        }
    }
    for (b, _) in macros {
        if mine.iter().any(|m| clash(m, b)) {
            let label = crate::game::settings_ui::binding_label(b);
            let name = format!("macro {label}");
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}

/// Every action with a clash, for the Keys section's count.
pub fn all_conflicts(bindings: &Bindings, macros: &[(Binding, String)]) -> Vec<Action> {
    Action::ALL
        .into_iter()
        .filter(|&a| !conflicts(bindings, macros, a).is_empty())
        .collect()
}

// --- Gamepad navigation --------------------------------------------------------------

/// The keystroke a gamepad button means in the settings window, with whether
/// Shift is held for it: the D-pad moves, South (A on most pads) is Enter, East
/// (B) is Esc, the shoulders change section and Start saves.
pub fn pad_stroke(button: PadButton) -> Option<(Stroke, bool, bool)> {
    use KeyCode as K;
    let plain = |k| Some((Stroke::press(k), false, false));
    match button {
        PadButton::DPadUp => plain(K::ArrowUp),
        PadButton::DPadDown => plain(K::ArrowDown),
        PadButton::DPadLeft => plain(K::ArrowLeft),
        PadButton::DPadRight => plain(K::ArrowRight),
        PadButton::South => plain(K::Enter),
        PadButton::East => plain(K::Escape),
        PadButton::R1 => plain(K::Tab),
        PadButton::L1 => Some((Stroke::press(K::Tab), true, false)),
        PadButton::Start => Some((Stroke::press(K::KeyS), false, true)),
        _ => None,
    }
}

// --- Colours a zone or its art chose ---------------------------------------------------

/// The standard text colours as RGB, by colour index (white, green, blue, dark
/// red, yellow, fuchsia, red, pink): what a zone's colour is matched against.
const STANDARD_TEXT: [[f32; 3]; 8] = [
    [1.0, 1.0, 1.0],
    [0.38, 0.86, 0.38],
    [0.47, 0.6, 1.0],
    [0.7, 0.2, 0.2],
    [1.0, 0.9, 0.2],
    [0.95, 0.3, 0.95],
    [1.0, 0.25, 0.25],
    [1.0, 0.65, 0.8],
];

/// A colour a zone chose, under the palette: unchanged with the standard one,
/// otherwise moved onto the palette's colour for the nearest standard text
/// colour, so a zone's "red warning" reads as the player's red warning. Its
/// alpha is the zone's.
pub fn palette_rgba(p: PaletteKind, rgba: [f32; 4]) -> [f32; 4] {
    let Some(tints) = p.text_tints() else {
        return rgba;
    };
    let dist = |c: &[f32; 3]| (0..3).map(|i| (c[i] - rgba[i]).powi(2)).sum::<f32>();
    let nearest = (0..8)
        .min_by(|&a, &b| dist(&STANDARD_TEXT[a]).total_cmp(&dist(&STANDARD_TEXT[b])))
        .unwrap_or(0);
    let t = tints[nearest];
    [t[0], t[1], t[2], rgba[3]]
}

/// The energy bar's colour under the palette, for the three bands the bar's art
/// has (0 over half, 1 over a quarter, 2 below), or `None` for the art's own.
///
/// Continuum's bar goes green, yellow, red: the three colours the commonest
/// colour blindness confuses. A palette draws it in its own team, yellow and
/// warning colours, which stay apart for the eye it is for.
pub fn energy_rgba(p: PaletteKind, band: u32) -> Option<[f32; 4]> {
    let t = p.text_tints()?;
    let marks = p.marks();
    Some(match band {
        0 => marks.enemy,
        1 => t[4],
        _ => marks.flagger,
    })
}

// --- Speech --------------------------------------------------------------------------

/// Reads a line of chat aloud, when the settings in force say lines of its
/// type are spoken. `name` is the sender's, said first.
pub fn speak(kind: u8, name: Option<&str>, text: &str) {
    if !current().speech.speaks(kind) {
        return;
    }
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    let line = match name {
        Some(n) if !n.is_empty() => format!("{n}: {text}"),
        _ => text.to_string(),
    };
    say(&line);
}

/// Says `line` aloud: the browser's own speech synthesis in the browser, the
/// system's speech command on a desktop (`say` on macOS, `spd-say` on Linux,
/// Windows' speech through PowerShell). Lines are said in turn, never over one
/// another, and a desktop without a speech command says nothing.
pub fn say(line: &str) {
    // Speech is for people; a line full of control characters or longer than
    // chat allows is cut down to what a person would hear.
    let line: String = line
        .chars()
        .filter(|c| !c.is_control())
        .take(crate::game::chat::MAX_CHAT)
        .collect();
    #[cfg(target_arch = "wasm32")]
    crate::web::speak(&line);
    #[cfg(not(target_arch = "wasm32"))]
    desktop::say(line);
}

#[cfg(not(target_arch = "wasm32"))]
mod desktop {
    use std::sync::Mutex;
    use std::sync::mpsc::{Sender, channel};

    static QUEUE: Mutex<Option<Sender<String>>> = Mutex::new(None);

    /// Hands the line to the one thread that speaks, starting it the first time.
    pub fn say(line: String) {
        let Ok(mut q) = QUEUE.lock() else {
            return;
        };
        if q.is_none() {
            let (tx, rx) = channel::<String>();
            let spawned = std::thread::Builder::new()
                .name("speech".into())
                .spawn(move || {
                    for line in rx {
                        run(&line);
                    }
                });
            if spawned.is_err() {
                return;
            }
            *q = Some(tx);
        }
        if let Some(tx) = q.as_ref() {
            let _ = tx.send(line);
        }
    }

    /// Runs the system's speech command and waits for it, so the next line
    /// waits its turn. The line is an argument, never a shell's input.
    fn run(line: &str) {
        let mut cmd = if cfg!(target_os = "macos") {
            let mut c = std::process::Command::new("say");
            c.arg("--").arg(line);
            c
        } else if cfg!(windows) {
            let mut c = std::process::Command::new("powershell");
            c.args([
                "-NoProfile",
                "-Command",
                "Add-Type -AssemblyName System.Speech; \
                 (New-Object System.Speech.Synthesis.SpeechSynthesizer).Speak($args[0])",
            ])
            .arg(line);
            c
        } else {
            let mut c = std::process::Command::new("spd-say");
            c.arg("--wait").arg("--").arg(line);
            c
        };
        match cmd
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
        {
            Ok(_) => {}
            Err(e) => log::debug!("speech unavailable: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oss_session::chat_type as t;

    #[test]
    fn the_file_lines_read_back_as_written() {
        let a = Access {
            chat_size: 175,
            menu_size: 150,
            text_backing: true,
            speech: Speech::Team,
        };
        let mut back = Access::default();
        for line in a.to_text().lines() {
            let line = line.split(';').next().unwrap_or("").trim();
            if let Some((k, v)) = line.split_once('=') {
                back.set(k.trim(), v).expect("known").expect("good");
            }
        }
        assert_eq!(back, a);
        assert!(matches!(back.set("chat_size", "50"), Some(Err(_))));
        assert!(matches!(back.set("speech", "loud"), Some(Err(_))));
        assert_eq!(back.set("palette", "standard"), None);
    }

    #[test]
    fn speech_levels_include_the_ones_below() {
        assert!(!Speech::Off.speaks(t::PRIVATE));
        assert!(Speech::Private.speaks(t::PRIVATE));
        assert!(!Speech::Private.speaks(t::FREQ));
        assert!(Speech::Team.speaks(t::FREQ) && Speech::Team.speaks(t::PRIVATE));
        assert!(!Speech::Team.speaks(t::PUBLIC));
        assert!(Speech::All.speaks(t::PUBLIC) && Speech::All.speaks(t::ARENA));
    }

    #[test]
    fn continuum_defaults_have_no_clashes() {
        let b = Bindings::default();
        assert_eq!(all_conflicts(&b, &[]), Vec::<Action>::new());
    }

    #[test]
    fn a_shared_key_is_a_clash_on_both_sides() {
        let mut b = Bindings::default();
        // Bomb is NoShift+Tab and Mine Shift+Tab: no clash. A plain Tab on
        // Thor clashes with both.
        b.set(
            Action::Thor,
            vec![Binding {
                key: KeyCode::Tab,
                mods: Mods::Any,
            }],
        );
        let thor = conflicts(&b, &[], Action::Thor);
        assert_eq!(thor, vec!["bomb".to_string(), "mine".to_string()]);
        assert_eq!(conflicts(&b, &[], Action::Bomb), vec!["thor".to_string()]);
        // The right Ctrl is the left Ctrl to a player.
        b.set(
            Action::Decoy,
            vec![Binding {
                key: KeyCode::ControlRight,
                mods: Mods::None,
            }],
        );
        assert!(conflicts(&b, &[], Action::Decoy).contains(&"gun".to_string()));
        // A macro on F3 clashes with the rocket.
        let macros = vec![(
            Binding {
                key: KeyCode::F3,
                mods: Mods::Any,
            },
            "hi".to_string(),
        )];
        assert_eq!(
            conflicts(&b, &macros, Action::Rocket),
            vec!["macro F3".to_string()]
        );
    }

    #[test]
    fn the_pad_drives_the_window_like_the_keys() {
        let (s, shift, ctrl) = pad_stroke(PadButton::South).unwrap();
        assert_eq!((s.key, shift, ctrl), (Some(KeyCode::Enter), false, false));
        let (s, shift, _) = pad_stroke(PadButton::L1).unwrap();
        assert_eq!((s.key, shift), (Some(KeyCode::Tab), true));
        let (s, _, ctrl) = pad_stroke(PadButton::Start).unwrap();
        assert_eq!((s.key, ctrl), (Some(KeyCode::KeyS), true));
        assert!(pad_stroke(PadButton::L3).is_none());
    }

    #[test]
    fn zone_colours_follow_the_palette() {
        let red = [1.0, 0.2, 0.2, 0.5];
        assert_eq!(palette_rgba(PaletteKind::Standard, red), red);
        let d = PaletteKind::Deuteranopia;
        let tints = d.text_tints().unwrap();
        let out = palette_rgba(d, red);
        assert_eq!(&out[..3], &tints[6][..3], "red lands on the palette's red");
        assert_eq!(out[3], 0.5, "the zone's alpha is kept");
    }

    #[test]
    fn the_energy_bar_takes_the_palette_colours() {
        assert_eq!(energy_rgba(PaletteKind::Standard, 0), None);
        for p in [
            PaletteKind::Deuteranopia,
            PaletteKind::Protanopia,
            PaletteKind::Tritanopia,
            PaletteKind::HighContrast,
        ] {
            let bands: Vec<_> = (0..3).map(|b| energy_rgba(p, b).unwrap()).collect();
            assert_ne!(bands[0], bands[1]);
            assert_ne!(bands[1], bands[2]);
            assert_ne!(bands[0], bands[2]);
        }
    }
}
