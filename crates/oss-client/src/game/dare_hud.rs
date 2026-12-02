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
//!
//! Phase 5 (dare-zone `docs/superpowers/specs/2026-11-30-game-mode-phase5-hud-design.md`):
//! - style = look × 2 + large: looks 0 Plain, 1 Digital, 2 Big centre, 3 Bar, 4 Ring, 5 Pop, 6 Strip
//!   (drawn in [`super::hud_looks`]; a look we don't know draws as Plain)
//! - `01` may end with total ms u32 (for bars and rings); `03` may end with anchor u8, dx i16, dy i16
//! - `06` map timer set: id u8, flags u8, ms u32, x u16, y u16 (map pixels, centre), style u8, rgba u32, label, total ms u32
//! - `07` map board set: id u8, x u16, y u16, style u8, title, count u8, then per line rgba u32 + text
//! - `02` clears any id (screen or map)

use std::collections::BTreeMap;

use super::hud_looks as looks;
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
    look: u8,
    rgba: [f32; 4],
    /// Full length (s), for bars and rings.
    total: f32,
}

#[derive(Debug, Clone, PartialEq)]
struct Banner {
    text: String,
    /// Clock time it arrived (for the pop and slide-in).
    at: f32,
    until: f32,
    large: bool,
    look: u8,
    rgba: [f32; 4],
    /// Anchor and offset, when the zone placed it; else centre, 30 % down.
    place: Option<(u8, i16, i16)>,
}

/// A timer at a map spot (world pixels, its centre).
#[derive(Debug, Clone, PartialEq)]
struct MapTimer {
    label: String,
    at: f32,
    counts_up: bool,
    paused: Option<f32>,
    x: f32,
    y: f32,
    look: u8,
    large: bool,
    rgba: [f32; 4],
    total: f32,
}

/// A board at a map spot: a title and lines, each in its own colour.
#[derive(Debug, Clone, PartialEq)]
struct MapBoard {
    x: f32,
    y: f32,
    look: u8,
    large: bool,
    title: String,
    lines: Vec<([f32; 4], String)>,
}

/// A line of text that stays on screen (a score line, your lives).
#[derive(Debug, Clone, PartialEq)]
struct Text {
    text: String,
    anchor: u8,
    dx: i16,
    dy: i16,
    large: bool,
    look: u8,
    rgba: [f32; 4],
}

/// The zone's timers, texts, banner and map items, as last told.
#[derive(Debug, Default)]
pub struct DareHud {
    timers: BTreeMap<u8, Timer>,
    texts: BTreeMap<u8, Text>,
    banner: Option<Banner>,
    map_timers: BTreeMap<u8, MapTimer>,
    boards: BTreeMap<u8, MapBoard>,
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
    fn at_end(&self) -> bool {
        self.0.is_empty()
    }
}

/// Look and size from a style byte (look × 2 + large).
fn look_of(style: u8) -> (u8, bool) {
    (style / 2, style & 1 == 1)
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
                let total = if r.at_end() {
                    ms
                } else {
                    r.u32()? as f32 / 1000.0
                };
                let (look, large) = look_of(style);
                let counts_up = flags & 2 != 0;
                let t = Timer {
                    label,
                    at: if counts_up { now - ms } else { now + ms },
                    counts_up,
                    paused: (flags & 1 != 0).then_some(ms),
                    anchor: anchor.min(11),
                    dx,
                    dy,
                    large,
                    look,
                    rgba: rgba(color),
                    total,
                };
                self.timers.insert(id, t);
            }
            2 => {
                let id = r.u8()?;
                self.timers.remove(&id);
                self.texts.remove(&id);
                self.map_timers.remove(&id);
                self.boards.remove(&id);
            }
            3 => {
                let ms = r.u16()? as f32 / 1000.0;
                let (style, color) = (r.u8()?, r.u32()?);
                let text = r.text()?;
                let place = if r.at_end() {
                    None
                } else {
                    Some((r.u8()?.min(11), r.i16()?, r.i16()?))
                };
                let (look, large) = look_of(style);
                self.banner = Some(Banner {
                    text,
                    at: now,
                    until: now + ms,
                    large,
                    look,
                    rgba: rgba(color),
                    place,
                });
            }
            4 => self.clear(),
            5 => {
                let id = r.u8()?;
                let (anchor, dx, dy, style, color) =
                    (r.u8()?, r.i16()?, r.i16()?, r.u8()?, r.u32()?);
                let text = r.text()?;
                let (look, large) = look_of(style);
                self.texts.insert(
                    id,
                    Text {
                        text,
                        anchor: anchor.min(11),
                        dx,
                        dy,
                        large,
                        look,
                        rgba: rgba(color),
                    },
                );
            }
            6 => {
                let id = r.u8()?;
                let flags = r.u8()?;
                let ms = r.u32()? as f32 / 1000.0;
                let (x, y, style, color) = (r.u16()?, r.u16()?, r.u8()?, r.u32()?);
                let label = r.text()?;
                let total = if r.at_end() {
                    ms
                } else {
                    r.u32()? as f32 / 1000.0
                };
                let (look, large) = look_of(style);
                let counts_up = flags & 2 != 0;
                self.map_timers.insert(
                    id,
                    MapTimer {
                        label,
                        at: if counts_up { now - ms } else { now + ms },
                        counts_up,
                        paused: (flags & 1 != 0).then_some(ms),
                        x: x as f32,
                        y: y as f32,
                        look,
                        large,
                        rgba: rgba(color),
                        total,
                    },
                );
            }
            7 => {
                let id = r.u8()?;
                let (x, y, style) = (r.u16()?, r.u16()?, r.u8()?);
                let title = r.text()?;
                let n = r.u8()?.min(4);
                let mut lines = Vec::with_capacity(n as usize);
                for _ in 0..n {
                    let color = r.u32()?;
                    lines.push((rgba(color), r.text()?));
                }
                let (look, large) = look_of(style);
                self.boards.insert(
                    id,
                    MapBoard {
                        x: x as f32,
                        y: y as f32,
                        look,
                        large,
                        title,
                        lines,
                    },
                );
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
        self.map_timers.clear();
        self.boards.clear();
    }

    fn value(t: &Timer, now: f32) -> f32 {
        match (t.paused, t.counts_up) {
            (Some(v), _) => v,
            (None, true) => now - t.at,
            (None, false) => (t.at - now).max(0.0),
        }
    }

    /// The timers as shown now, by id: (label, time text). For tests.
    #[cfg(test)]
    pub fn lines(&self, now: f32) -> Vec<(u8, String, String)> {
        self.timers
            .iter()
            .map(|(&id, t)| (id, t.label.clone(), timer_text(Self::value(t, now))))
            .collect()
    }

    fn map_value(t: &MapTimer, now: f32) -> f32 {
        match (t.paused, t.counts_up) {
            (Some(v), _) => v,
            (None, true) => now - t.at,
            (None, false) => (t.at - now).max(0.0),
        }
    }

    /// The timers on the map, by id: (label, time text). For tests.
    #[cfg(test)]
    pub fn map_lines(&self, now: f32) -> Vec<(u8, String, String)> {
        self.map_timers
            .iter()
            .map(|(&id, t)| (id, t.label.clone(), timer_text(Self::map_value(t, now))))
            .collect()
    }

    /// The boards on the map, by id: their lines' text. For tests.
    #[cfg(test)]
    pub fn boards(&self) -> Vec<(u8, Vec<String>)> {
        self.boards
            .iter()
            .map(|(&id, b)| (id, b.lines.iter().map(|l| l.1.clone()).collect()))
            .collect()
    }

    /// The texts on screen, by id (for tests).
    #[cfg(test)]
    pub fn texts(&self) -> Vec<(u8, String)> {
        self.texts
            .iter()
            .map(|(&id, t)| (id, t.text.clone()))
            .collect()
    }

    /// The banner's text while it shows.
    #[cfg(test)]
    pub fn banner(&self, now: f32) -> Option<&str> {
        self.banner
            .as_ref()
            .filter(|b| now < b.until)
            .map(|b| b.text.as_str())
    }

    /// Draws the timers and texts at their screen references (their box's top centre at the
    /// reference plus the offset) in their looks, and the banner.
    pub fn draw(&self, c: &Canvas, r: &mut Renderer, refs: &ScreenRefs, now: f32) {
        for t in self.timers.values() {
            let (rx, ry) = refs[t.anchor as usize];
            let raw = if t.counts_up { now - t.at } else { t.at - now };
            let counting_down = !t.counts_up && t.paused.is_none();
            looks::draw_timer(
                c,
                r,
                rx + t.dx as f32,
                ry + t.dy as f32,
                t.look,
                t.large,
                t.rgba,
                &t.label,
                Self::value(t, now),
                t.paused.unwrap_or(raw),
                t.total,
                counting_down,
            );
        }
        for t in self.texts.values() {
            let (rx, ry) = refs[t.anchor as usize];
            looks::draw_text(
                c,
                r,
                rx + t.dx as f32,
                ry + t.dy as f32,
                t.look,
                t.large,
                t.rgba,
                &t.text,
            );
        }
        if let Some(b) = self.banner.as_ref().filter(|b| now < b.until) {
            let place = b.place.map(|(a, dx, dy)| {
                let (rx, ry) = refs[a as usize];
                (rx + dx as f32, ry + dy as f32)
            });
            looks::draw_banner(
                c,
                r,
                b.look,
                b.large,
                b.rgba,
                &b.text,
                now - b.at,
                b.until - now,
                place,
            );
        }
    }

    /// Draws the timers and boards at their map spots (centred there), when on screen.
    /// `world` turns map pixels into screen pixels; `ui` draws.
    pub fn draw_map(&self, world: &Canvas, ui: &Canvas, r: &mut Renderer, now: f32) {
        let on_screen = |ux: f32, uy: f32, w: f32, h: f32| {
            ux + w / 2.0 >= 0.0
                && ux - w / 2.0 <= ui.view_w
                && uy + h / 2.0 >= 0.0
                && uy - h / 2.0 <= ui.view_h
        };
        for t in self.map_timers.values() {
            let (w, h) = looks::timer_size(t.look, t.large, &t.label);
            let (ux, uy) = world.world_to_ui(t.x, t.y);
            if !on_screen(ux, uy, w, h) {
                continue;
            }
            let raw = if t.counts_up { now - t.at } else { t.at - now };
            looks::draw_timer(
                ui,
                r,
                ux.floor(),
                (uy - h / 2.0).floor(),
                t.look,
                t.large,
                t.rgba,
                &t.label,
                Self::map_value(t, now),
                t.paused.unwrap_or(raw),
                t.total,
                !t.counts_up && t.paused.is_none(),
            );
        }
        for b in self.boards.values() {
            let (w, h) = looks::board_size(b.large, &b.title, &b.lines);
            let (ux, uy) = world.world_to_ui(b.x, b.y);
            if on_screen(ux, uy, w, h) {
                looks::draw_board(
                    ui,
                    r,
                    ux.floor(),
                    (uy - h / 2.0).floor(),
                    b.look,
                    b.large,
                    &b.title,
                    &b.lines,
                );
            }
        }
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
    const RED_2: [u8; 19] = [
        0x3F, 5, 3, 6, 0xFD, 0xFF, 20, 0, 1, 0x44, 0x33, 0x22, 0x11, 5, b'R', b'e', b'd', b' ',
        b'2',
    ];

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

    // ---- Phase 5: looks, totals, banner places, map timers and boards ----

    #[test]
    fn total_tail_is_read_and_optional() {
        let mut h = DareHud::default();
        let mut b = timer_set(2, 0, 5_000, "Hold");
        h.apply(&b, 0.0);
        assert_eq!(h.timers[&2].total, 5.0); // no tail: what was left when it arrived
        b.extend_from_slice(&30_000u32.to_le_bytes());
        h.apply(&b, 0.0);
        assert_eq!(h.timers[&2].total, 30.0);
    }

    #[test]
    fn style_gives_look_and_size() {
        let mut h = DareHud::default();
        let mut b = timer_set(2, 0, 5_000, "Hold");
        b[13] = 9;
        h.apply(&b, 0.0);
        assert_eq!((h.timers[&2].look, h.timers[&2].large), (4, true));
        b[13] = 1;
        h.apply(&b, 0.0);
        assert_eq!((h.timers[&2].look, h.timers[&2].large), (0, true));
        b[13] = 6;
        h.apply(&b, 0.0);
        assert_eq!((h.timers[&2].look, h.timers[&2].large), (3, false));
    }

    #[test]
    fn banner_place_tail() {
        let mut h = DareHud::default();
        let plain = [
            0x3F, 3, 0xB8, 0x0B, 11, 0xFF, 0, 0, 0xFF, 3, b'G', b'O', b'!',
        ];
        h.apply(&plain, 0.0);
        assert_eq!(h.banner.as_ref().unwrap().place, None);
        assert_eq!(h.banner.as_ref().unwrap().look, 5);
        let mut placed = plain.to_vec();
        placed.push(1);
        placed.extend_from_slice(&(-5i16).to_le_bytes());
        placed.extend_from_slice(&(-96i16).to_le_bytes());
        h.apply(&placed, 0.0);
        assert_eq!(h.banner.as_ref().unwrap().place, Some((1, -5, -96)));
    }

    /// The same bytes dare-zone's DareHudTests.map_timer_layout checks.
    const MAP_HOLD: [u8; 26] = [
        0x3F, 6, 130, 0, 0xB0, 0x36, 0, 0, 0x08, 0x20, 0x2C, 0x01, 8, 0x44, 0x33, 0x22, 0x11, 4,
        b'H', b'o', b'l', b'd', 0x30, 0x75, 0, 0,
    ];

    #[test]
    fn map_timer_counts_down() {
        let mut h = DareHud::default();
        assert!(h.apply(&MAP_HOLD, 10.0));
        assert_eq!(
            h.map_lines(10.0),
            vec![(130, "Hold".to_string(), "0:14".to_string())]
        );
        assert_eq!(
            h.map_lines(15.5),
            vec![(130, "Hold".to_string(), "8.5".to_string())]
        );
        let t = &h.map_timers[&130];
        assert_eq!(
            (t.x, t.y, t.look, t.large, t.total),
            (8200.0, 300.0, 4, false, 30.0)
        );
        assert!(h.lines(10.0).is_empty()); // not on the screen
    }

    /// The same bytes dare-zone's DareHudTests.map_board_layout_and_four_lines_at_most checks.
    const BOARD: [u8; 36] = [
        0x3F, 7, 128, 16, 0, 32, 0, 0, 5, b'S', b'c', b'o', b'r', b'e', 2, 0xFF, 0, 0, 0xFF, 5,
        b'R', b'e', b'd', b' ', b'2', 0xFF, 0xFF, 0, 0, 6, b'B', b'l', b'u', b'e', b' ', b'1',
    ];

    #[test]
    fn map_board_lines_and_colours() {
        let mut h = DareHud::default();
        assert!(h.apply(&BOARD, 0.0));
        assert_eq!(
            h.boards(),
            vec![(128, vec!["Red 2".to_string(), "Blue 1".to_string()])]
        );
        let b = &h.boards[&128];
        assert_eq!(b.title, "Score");
        assert_eq!((b.x, b.y), (16.0, 32.0));
        assert_eq!(b.lines[0].0, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(b.lines[1].0, [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn clear_removes_map_items() {
        let mut h = DareHud::default();
        h.apply(&MAP_HOLD, 0.0);
        h.apply(&BOARD, 0.0);
        h.apply(&[0x3F, 2, 130], 0.0);
        assert!(h.map_lines(0.0).is_empty());
        assert_eq!(h.boards().len(), 1);
        h.apply(&[0x3F, 4], 0.0);
        assert!(h.boards().is_empty());
    }

    #[test]
    fn short_06_07_change_nothing() {
        let mut h = DareHud::default();
        // a map timer without its total tail is still whole (an older zone never sends 06, but be lenient)
        for n in 0..MAP_HOLD.len() - 4 {
            assert!(!h.apply(&MAP_HOLD[..n], 0.0), "06 cut at {n}");
        }
        for n in 0..BOARD.len() {
            assert!(!h.apply(&BOARD[..n], 0.0), "07 cut at {n}");
        }
        assert!(h.boards().is_empty());
    }
}
