//! Live timers and banners sent by our zone (the Dare HUD, packet `0x3F`).
//!
//! The zone runs a game mode's timers (a round clock, a flag hold countdown, the
//! owner's own timers tied to game events) and tells our client "timer 2 has 360 s
//! left, label, where on the screen"; the client counts down by itself and draws it
//! natively. Continuum never gets these: the zone sends them only after this client's
//! hello (`oss_session::dare_hello_bytes`, sent on entering an arena).
//!
//! Zone side: dare-zone `src/Dare.Arenas.Core/DareHud.cs`. Little-endian; strings are a
//! u8 length then UTF-8.
//! - `01` timer set: id u8, flags u8 (1 paused, 2 counts up), ms u32, anchor u8 (0-11,
//!   the LVZ screen references), dx i16, dy i16, style u8 (0 small, 1 large), rgba u32, label
//! - `02` timer clear: id u8
//! - `03` banner: ms u16, style u8, rgba u32, text
//! - `04` clear all
//! - `05` text set: id u8, anchor u8, dx i16, dy i16, style u8, rgba u32, text (stays until `02` clears its id)

use std::collections::BTreeMap;

use super::lvz::ScreenRefs;
use super::view::Canvas;
use crate::gfx::Renderer;

#[derive(Debug, Clone, PartialEq)]
struct Timer {
    label: String,
    /// Clock time (s) it reaches zero, or for one counting up the time it was zero.
    at: f32,
    counts_up: bool,
    /// Frozen value (s) while paused.
    paused: Option<f32>,
    anchor: u8,
    dx: i16,
    dy: i16,
    large: bool,
    rgba: [f32; 4],
}

#[derive(Debug, Clone, PartialEq)]
struct Banner {
    text: String,
    until: f32,
    large: bool,
    rgba: [f32; 4],
}

/// A line of text that stays on screen (a score line, your lives).
#[derive(Debug, Clone, PartialEq)]
struct Text {
    text: String,
    anchor: u8,
    dx: i16,
    dy: i16,
    large: bool,
    rgba: [f32; 4],
}

/// The zone's timers, texts and banner, as last told.
#[derive(Debug, Default)]
pub struct DareHud {
    timers: BTreeMap<u8, Timer>,
    texts: BTreeMap<u8, Text>,
    banner: Option<Banner>,
}

fn rgba(v: u32) -> [f32; 4] {
    let b = v.to_be_bytes();
    [
        b[0] as f32 / 255.0,
        b[1] as f32 / 255.0,
        b[2] as f32 / 255.0,
        b[3] as f32 / 255.0,
    ]
}

/// A small reader that gives up (None) instead of reading past the end.
struct Rd<'a>(&'a [u8]);
impl Rd<'_> {
    fn u8(&mut self) -> Option<u8> {
        let (&b, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(b)
    }
    fn bytes(&mut self, n: usize) -> Option<&[u8]> {
        if self.0.len() < n {
            return None;
        }
        let (a, rest) = self.0.split_at(n);
        self.0 = rest;
        Some(a)
    }
    fn u16(&mut self) -> Option<u16> {
        self.bytes(2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    }
    fn i16(&mut self) -> Option<i16> {
        self.u16().map(|v| v as i16)
    }
    fn u32(&mut self) -> Option<u32> {
        self.bytes(4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn text(&mut self) -> Option<String> {
        let n = self.u8()? as usize;
        Some(String::from_utf8_lossy(self.bytes(n)?).into_owned())
    }
}

/// `m:ss`, `h:mm:ss` from an hour, and `s.t` under ten seconds so the end is felt.
pub fn timer_text(secs: f32) -> String {
    let secs = secs.max(0.0);
    if secs < 10.0 {
        return format!("{:.1}", (secs * 10.0).floor() / 10.0);
    }
    let s = secs.floor() as u32;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

impl DareHud {
    /// Applies one packet (type byte first). False when it isn't one we can read;
    /// nothing changes then.
    pub fn apply(&mut self, data: &[u8], now: f32) -> bool {
        self.try_apply(data, now).is_some()
    }

    fn try_apply(&mut self, data: &[u8], now: f32) -> Option<()> {
        let mut r = Rd(data);
        if r.u8()? != oss_session::DARE_HUD {
            return None;
        }
        match r.u8()? {
            1 => {
                let id = r.u8()?;
                let flags = r.u8()?;
                let ms = r.u32()? as f32 / 1000.0;
                let (anchor, dx, dy, style, color) =
                    (r.u8()?, r.i16()?, r.i16()?, r.u8()?, r.u32()?);
                let label = r.text()?;
                let counts_up = flags & 2 != 0;
                let t = Timer {
                    label,
                    at: if counts_up { now - ms } else { now + ms },
                    counts_up,
                    paused: (flags & 1 != 0).then_some(ms),
                    anchor: anchor.min(11),
                    dx,
                    dy,
                    large: style == 1,
                    rgba: rgba(color),
                };
                self.timers.insert(id, t);
            }
            2 => {
                let id = r.u8()?;
                self.timers.remove(&id);
                self.texts.remove(&id);
            }
            3 => {
                let ms = r.u16()? as f32 / 1000.0;
                let (style, color) = (r.u8()?, r.u32()?);
                let text = r.text()?;
                self.banner = Some(Banner {
                    text,
                    until: now + ms,
                    large: style == 1,
                    rgba: rgba(color),
                });
            }
            4 => self.clear(),
            5 => {
                let id = r.u8()?;
                let (anchor, dx, dy, style, color) = (r.u8()?, r.i16()?, r.i16()?, r.u8()?, r.u32()?);
                let text = r.text()?;
                self.texts.insert(id, Text { text, anchor: anchor.min(11), dx, dy, large: style == 1, rgba: rgba(color) });
            }
            _ => return None,
        }
        Some(())
    }

    /// Forget everything (a new arena: the zone resends what is live after the hello).
    pub fn clear(&mut self) {
        self.timers.clear();
        self.texts.clear();
        self.banner = None;
    }

    fn value(t: &Timer, now: f32) -> f32 {
        match (t.paused, t.counts_up) {
            (Some(v), _) => v,
            (None, true) => now - t.at,
            (None, false) => (t.at - now).max(0.0),
        }
    }

    /// The timers as shown now, by id: (label, time text). For tests and the HUD.
    pub fn lines(&self, now: f32) -> Vec<(u8, String, String)> {
        self.timers
            .iter()
            .map(|(&id, t)| (id, t.label.clone(), timer_text(Self::value(t, now))))
            .collect()
    }

    /// The texts on screen, by id (for tests).
    #[cfg(test)]
    pub fn texts(&self) -> Vec<(u8, String)> {
        self.texts.iter().map(|(&id, t)| (id, t.text.clone())).collect()
    }

    /// The banner's text while it shows.
    pub fn banner(&self, now: f32) -> Option<&str> {
        self.banner
            .as_ref()
            .filter(|b| now < b.until)
            .map(|b| b.text.as_str())
    }

    /// Draws the timers at their screen references (label above the time, both
    /// centred on the reference's x plus dx), and the banner across the screen's upper third.
    pub fn draw(&self, c: &Canvas, r: &mut Renderer, refs: &ScreenRefs, now: f32) {
        for t in self.timers.values() {
            let (rx, ry) = refs[t.anchor as usize];
            let cx = rx + t.dx as f32;
            let mut y = ry + t.dy as f32;
            if !t.label.is_empty() {
                text_scaled(c, r, cx, y, 1.0, t.rgba, &t.label);
                y += 12.0;
            }
            let scale = if t.large { 2.0 } else { 1.0 };
            let value = Self::value(t, now);
            // the last ten seconds of a countdown turn red
            let col = if !t.counts_up && t.paused.is_none() && value < 10.0 {
                [1.0, 0.35, 0.35, 1.0]
            } else {
                t.rgba
            };
            text_scaled(c, r, cx, y, scale, col, &timer_text(value));
        }
        for t in self.texts.values() {
            let (rx, ry) = refs[t.anchor as usize];
            text_scaled(c, r, rx + t.dx as f32, ry + t.dy as f32, if t.large { 2.0 } else { 1.0 }, t.rgba, &t.text);
        }
        if let Some(b) = self.banner.as_ref().filter(|b| now < b.until) {
            let scale = if b.large { 3.0 } else { 2.0 };
            // fade out over the last half second
            let mut col = b.rgba;
            col[3] *= ((b.until - now) * 2.0).clamp(0.0, 1.0);
            text_scaled(
                c,
                r,
                (c.view_w / 2.0).floor(),
                (c.view_h * 0.3).floor(),
                scale,
                col,
                &b.text,
            );
        }
    }
}

/// `s` in the HUD font at `scale`, tinted, centred on `cx`.
fn text_scaled(c: &Canvas, r: &mut Renderer, cx: f32, y: f32, scale: f32, rgba: [f32; 4], s: &str) {
    // The zone picked this colour; a colour-blind palette moves it onto the
    // player's own colour of the same meaning.
    let rgba = crate::game::access::palette_rgba(crate::game::access::palette(), rgba);
    let w = 8.0 * scale;
    let x0 = (cx - s.chars().count() as f32 * w / 2.0).floor();
    for (i, ch) in s.chars().enumerate() {
        c.glyph(r, x0 + i as f32 * w, y, scale, rgba, ch);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timer_set(id: u8, flags: u8, ms: u32, label: &str) -> Vec<u8> {
        let mut v = vec![0x3F, 1, id, flags];
        v.extend_from_slice(&ms.to_le_bytes());
        v.push(6);
        v.extend_from_slice(&(-3i16).to_le_bytes());
        v.extend_from_slice(&20i16.to_le_bytes());
        v.push(1);
        v.extend_from_slice(&0x11223344u32.to_le_bytes());
        v.push(label.len() as u8);
        v.extend_from_slice(label.as_bytes());
        v
    }

    #[test]
    fn a_timer_counts_down_from_when_it_arrived() {
        let mut h = DareHud::default();
        // the same bytes dare-zone's DareHudTests checks
        assert!(h.apply(&timer_set(2, 0, 360_000, "Hold"), 100.0));
        assert_eq!(h.lines(100.0), vec![(2, "Hold".into(), "6:00".into())]);
        assert_eq!(h.lines(130.5), vec![(2, "Hold".into(), "5:29".into())]);
        assert_eq!(h.lines(455.0), vec![(2, "Hold".into(), "5.0".into())]);
        assert_eq!(h.lines(999.0), vec![(2, "Hold".into(), "0.0".into())]);
    }

    #[test]
    fn paused_and_counting_up() {
        let mut h = DareHud::default();
        h.apply(&timer_set(1, 1, 75_000, "Round"), 0.0);
        assert_eq!(h.lines(50.0)[0].2, "1:15");
        h.apply(&timer_set(1, 2, 5_000, "Up"), 0.0);
        assert_eq!(h.lines(60.0)[0].2, "1:05");
    }

    #[test]
    fn clear_banner_and_clear_all() {
        let mut h = DareHud::default();
        h.apply(&timer_set(2, 0, 1000, "A"), 0.0);
        h.apply(&timer_set(3, 0, 1000, "B"), 0.0);
        assert!(h.apply(&[0x3F, 2, 7], 0.0)); // clearing one that isn't there is fine
        assert!(h.apply(&[0x3F, 2, 2], 0.0));
        assert_eq!(h.lines(0.0).len(), 1);
        assert!(h.apply(
            &[
                0x3F, 3, 0xB8, 0x0B, 1, 0xFF, 0, 0, 0xFF, 3, b'G', b'O', b'!'
            ],
            10.0
        ));
        assert_eq!(h.banner(12.9), Some("GO!"));
        assert_eq!(h.banner(13.0), None);
        assert!(h.apply(&[0x3F, 4], 0.0));
        assert!(h.lines(0.0).is_empty());
    }

    #[test]
    fn short_or_unknown_packets_change_nothing() {
        let mut h = DareHud::default();
        h.apply(&timer_set(2, 0, 1000, "A"), 0.0);
        let full = timer_set(5, 0, 1000, "Long label");
        for n in 0..full.len() {
            assert!(!h.apply(&full[..n], 0.0), "cut at {n}");
        }
        assert!(!h.apply(&[0x3F, 99], 0.0));
        assert!(!h.apply(&[0x3E, 4], 0.0));
        assert_eq!(h.lines(0.0).len(), 1);
    }

    /// The same bytes dare-zone's DareHudTests.text_bytes checks.
    const RED_2: [u8; 19] = [0x3F, 5, 3, 6, 0xFD, 0xFF, 20, 0, 1, 0x44, 0x33, 0x22, 0x11, 5, b'R', b'e', b'd', b' ', b'2'];

    #[test]
    fn a_text_stays_until_cleared() {
        let mut h = DareHud::default();
        assert!(h.apply(&RED_2, 0.0));
        assert_eq!(h.texts(), vec![(3, "Red 2".to_string())]);
        assert!(h.lines(1000.0).is_empty()); // a text isn't a timer
        assert!(h.apply(&[0x3F, 2, 3], 5.0));
        assert!(h.texts().is_empty());
        h.apply(&RED_2, 0.0);
        assert!(h.apply(&[0x3F, 4], 0.0));
        assert!(h.texts().is_empty());
    }

    #[test]
    fn short_text_packets_change_nothing() {
        let mut h = DareHud::default();
        for n in 0..RED_2.len() {
            assert!(!h.apply(&RED_2[..n], 0.0), "cut at {n}");
        }
        assert!(h.texts().is_empty());
    }

    #[test]
    fn timer_text_forms() {
        assert_eq!(timer_text(3725.0), "1:02:05");
        assert_eq!(timer_text(61.9), "1:01");
        assert_eq!(timer_text(9.99), "9.9");
        assert_eq!(timer_text(-1.0), "0.0");
    }
}
