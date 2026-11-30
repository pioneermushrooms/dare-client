//! The player's clarity caps: how bright the backdrop may be, how hard a flash,
//! a shake, a zone's lighting and its bloom may hit, and whether anything on
//! screen moves that need not.
//!
//! **These are the player's, and a zone never overrides them.** A zone decides
//! how its arena looks; each number here is the most of that look this player
//! will take. Every cap is a percentage of what the zone (or the game) asks for,
//! 100 meaning "as asked" and 0 meaning "none at all", and the only thing the
//! code that applies one may do with it is multiply: a cap can only ever lower
//! what is drawn, never raise it. [`Clarity::limit`] is that rule, for code that
//! has a zone's strength in hand.
//!
//! **One place for all of them.** Lighting and bloom live here beside the
//! readability caps, so a player finds every "make it calmer" setting together
//! (Settings, the Clarity section), and so the code that draws a light reads
//! the same struct as the code that draws an explosion. They are saved as
//! `[clarity]` in `oss-client.ini`, and in the browser in the pilot's own copy
//! of that same text, so the two keep one format.
//!
//! The caps in force are kept per thread by [`current`] and [`set_current`]: the
//! app sets them from the settings as it starts and whenever the settings
//! window previews or saves, and drawing code anywhere reads them without the
//! value being threaded through every screen.

use std::cell::Cell;

/// The caps, each a percentage of what the zone or the game asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clarity {
    /// The backdrop: the starfield and the zone's background images.
    pub background: u32,
    /// Bright, sudden things: explosions and glows.
    pub flash: u32,
    /// The screen shake a bomb hit sets off (`Bomb:JitterTime`).
    pub shake: u32,
    /// A zone's lighting: how dark its unlit places and how strong its lights.
    pub light: u32,
    /// A zone's bloom, the glow round bright things.
    pub bloom: u32,
    /// No shake, nothing that pulses or blinks to catch the eye, and a still
    /// warp tunnel while connecting.
    pub reduce_motion: bool,
}

impl Default for Clarity {
    fn default() -> Self {
        Self {
            background: 100,
            flash: 100,
            shake: 100,
            light: 100,
            bloom: 100,
            reduce_motion: false,
        }
    }
}

/// Least, most and one step of every cap.
pub const RANGE: (u32, u32, u32) = (0, 100, 10);

/// The keys of `[clarity]`, in the order the file and the window list them.
pub const KEYS: [&str; 6] = [
    "background",
    "flash",
    "shake",
    "light",
    "bloom",
    "reduce_motion",
];

impl Clarity {
    /// The share of the backdrop's brightness to draw, 0 to 1.
    pub fn background_factor(&self) -> f32 {
        pct(self.background)
    }

    /// The share of a flash's strength to draw, 0 to 1.
    pub fn flash_factor(&self) -> f32 {
        pct(self.flash)
    }

    /// The share of a shake to keep, 0 to 1: none with motion reduced.
    pub fn shake_factor(&self) -> f32 {
        if self.reduce_motion {
            0.0
        } else {
            pct(self.shake)
        }
    }

    /// The share of a zone's lighting to apply, 0 to 1.
    pub fn light_factor(&self) -> f32 {
        pct(self.light)
    }

    /// The share of a zone's bloom to apply, 0 to 1.
    pub fn bloom_factor(&self) -> f32 {
        pct(self.bloom)
    }

    /// A zone's `strength` (0 to 1, or any non-negative amount) under the cap
    /// `factor` (one of the `_factor`s above): never more than the zone asked,
    /// never less than none.
    pub fn limit(strength: f32, factor: f32) -> f32 {
        if strength.is_finite() {
            (strength * factor.clamp(0.0, 1.0)).max(0.0)
        } else {
            0.0
        }
    }

    /// How hard something that pulses should pulse, 0 to 1: still with motion
    /// reduced, so a pulse reads at its steady middle.
    pub fn pulse(&self, wave: f32) -> f32 {
        if self.reduce_motion { 0.5 } else { wave }
    }

    /// Whether a blinking thing is lit this instant: always, with motion reduced.
    pub fn blink(&self, lit: bool) -> bool {
        self.reduce_motion || lit
    }

    /// Reads one `[clarity]` line. `None` for a key that is not one of these.
    pub fn set(&mut self, key: &str, value: &str) -> Option<Result<(), String>> {
        let v = value.trim();
        let cap = |v: &str| {
            v.trim_end_matches('%')
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|n| *n <= RANGE.1)
                .map(|n| (n + RANGE.2 / 2) / RANGE.2 * RANGE.2)
                .ok_or_else(|| format!("expected a percentage 0-100, got `{v}`"))
        };
        let slot = match key {
            "background" => &mut self.background,
            "flash" => &mut self.flash,
            "shake" => &mut self.shake,
            "light" => &mut self.light,
            "bloom" => &mut self.bloom,
            "reduce_motion" => {
                return Some(match v.to_ascii_lowercase().as_str() {
                    "true" | "yes" | "on" | "1" => {
                        self.reduce_motion = true;
                        Ok(())
                    }
                    "false" | "no" | "off" | "0" => {
                        self.reduce_motion = false;
                        Ok(())
                    }
                    _ => Err(format!("expected true or false, got `{v}`")),
                });
            }
            _ => return None,
        };
        Some(cap(v).map(|n| *slot = n))
    }

    /// The `[clarity]` section of the settings file, with its comments.
    pub fn to_text(&self) -> String {
        format!(
            "[clarity]\n\
             ; Yours: a zone never overrides these. Percent of what the zone or the\n\
             ; game asks for, 0-100 in tens; 100 is as asked, 0 is none.\n\
             background = {}  ; the starfield and the zone's background images\n\
             flash = {}       ; explosions and glows\n\
             shake = {}       ; the screen shake from a bomb hit\n\
             light = {}       ; a zone's lighting\n\
             bloom = {}       ; a zone's bloom\n\
             reduce_motion = {}  ; no shake, pulsing or blinking; a still warp tunnel\n\n",
            self.background, self.flash, self.shake, self.light, self.bloom, self.reduce_motion,
        )
    }
}

fn pct(n: u32) -> f32 {
    n.min(100) as f32 / 100.0
}

thread_local! {
    static CURRENT: Cell<Clarity> = Cell::new(Clarity {
        background: 100,
        flash: 100,
        shake: 100,
        light: 100,
        bloom: 100,
        reduce_motion: false,
    });
}

/// The caps in force on this thread.
pub fn current() -> Clarity {
    CURRENT.with(Cell::get)
}

/// Puts `c` in force on this thread.
pub fn set_current(c: Clarity) {
    CURRENT.with(|cell| cell.set(c));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_section_reads_back_as_written() {
        let c = Clarity {
            background: 40,
            flash: 0,
            shake: 30,
            light: 70,
            bloom: 20,
            reduce_motion: true,
        };
        let mut back = Clarity::default();
        for line in c.to_text().lines().skip(1) {
            let line = line.split(';').next().unwrap_or("").trim();
            if let Some((k, v)) = line.split_once('=') {
                back.set(k.trim(), v)
                    .expect("known key")
                    .expect("good value");
            }
        }
        assert_eq!(back, c);
    }

    #[test]
    fn values_land_on_the_steps_and_bad_ones_are_refused() {
        let mut c = Clarity::default();
        assert_eq!(c.set("flash", "44"), Some(Ok(())));
        assert_eq!(c.flash, 40);
        assert_eq!(c.set("flash", "45%"), Some(Ok(())));
        assert_eq!(c.flash, 50);
        assert!(matches!(c.set("flash", "101"), Some(Err(_))));
        assert!(matches!(c.set("flash", "loud"), Some(Err(_))));
        assert!(matches!(c.set("reduce_motion", "maybe"), Some(Err(_))));
        assert_eq!(c.set("sparkle", "10"), None);
        assert_eq!(c.flash, 50, "a refused value changes nothing");
    }

    /// A cap only ever lowers what a zone asks for.
    #[test]
    fn a_cap_never_raises_a_zone_strength() {
        for strength in [0.0, 0.3, 1.0, 4.0] {
            for f in [0.0, 0.5, 1.0, 2.0, -1.0] {
                let out = Clarity::limit(strength, f);
                assert!(
                    out <= strength && out >= 0.0,
                    "{strength} under {f} gave {out}"
                );
            }
        }
        assert_eq!(Clarity::limit(f32::NAN, 1.0), 0.0);
        assert_eq!(Clarity::limit(f32::INFINITY, 1.0), 0.0);
    }

    #[test]
    fn reduced_motion_stops_the_shake_and_steadies_pulses() {
        let mut c = Clarity::default();
        assert_eq!(c.shake_factor(), 1.0);
        assert_eq!(c.pulse(0.9), 0.9);
        assert!(!c.blink(false));
        c.reduce_motion = true;
        assert_eq!(c.shake_factor(), 0.0);
        assert_eq!(c.pulse(0.9), 0.5);
        assert!(c.blink(false));
    }

    #[test]
    fn the_caps_in_force_are_per_thread() {
        let mine = Clarity {
            bloom: 0,
            ..Clarity::default()
        };
        set_current(mine);
        assert_eq!(current(), mine);
        let other = std::thread::spawn(current).join().unwrap();
        assert_eq!(other, Clarity::default());
    }
}
