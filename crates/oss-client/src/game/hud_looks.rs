//! How the zone's HUD items look (the Dare HUD, [`super::dare_hud`]): one function per look.
//!
//! Looks (style byte = look × 2 + large): 0 Plain, 1 Digital, 2 Big centre countdown, 3 Bar,
//! 4 Ring for timers; 0 Plain, 5 Pop, 6 Strip for banners; Plain or Digital for text lines and
//! boards. A look we don't know draws as Plain. This is a working first pass: the art gets
//! redone later, here only (dare-zone `docs/superpowers/specs/2026-11-30-game-mode-phase5-hud-design.md`).

use super::view::Canvas;
use crate::gfx::Renderer;

pub const DIGITAL: u8 = 1;
pub const BIG_CENTRE: u8 = 2;
pub const BAR: u8 = 3;
pub const RING: u8 = 4;
pub const POP: u8 = 5;
pub const STRIP: u8 = 6;

const RED: [f32; 4] = [1.0, 0.35, 0.35, 1.0];
const DARK: [f32; 4] = [0.0, 0.0, 0.0, 0.55];

// ---- pure geometry (tested) -----------------------------------------------------------------

/// How full a bar or ring is: time left over the whole length (1 when the length is unknown).
pub fn bar_fill(value: f32, total: f32) -> f32 {
    if total <= 0.0 {
        return 1.0;
    }
    (value / total).clamp(0.0, 1.0)
}

/// `n` dots round a circle, clockwise from 12 o'clock; true for the ones still full.
pub fn ring_dots(cx: f32, cy: f32, radius: f32, fill: f32, n: usize) -> Vec<(f32, f32, bool)> {
    (0..n)
        .map(|i| {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            (
                cx + radius * a.sin(),
                cy - radius * a.cos(),
                (i as f32 + 0.5) / (n as f32) < fill,
            )
        })
        .collect()
}

/// What the big centre countdown shows for `value` seconds left (below zero: since it ran out):
/// nothing above ten seconds, whole seconds rounded up, then "GO!" for a second.
pub fn big_centre(value: f32) -> Option<String> {
    if value > 10.0 || value <= -1.0 {
        None
    } else if value <= 0.0 {
        Some("GO!".into())
    } else {
        Some(format!("{}", value.ceil() as u32))
    }
}

/// Seven-segment bits (a top, b top right, c bottom right, d bottom, e bottom left, f top left, g middle).
pub fn segments(ch: char) -> u8 {
    match ch {
        '0' => 0b0111111,
        '1' => 0b0000110,
        '2' => 0b1011011,
        '3' => 0b1001111,
        '4' => 0b1100110,
        '5' => 0b1101101,
        '6' => 0b1111101,
        '7' => 0b0000111,
        '8' => 0b1111111,
        '9' => 0b1101111,
        _ => 0,
    }
}

/// A pop banner's scale `age` seconds after it arrived: 0.6 to 1 over 0.2 s.
pub fn pop_scale(age: f32) -> f32 {
    0.6 + 0.4 * (age / 0.2).clamp(0.0, 1.0)
}

/// A strip banner's x offset: slides in from the left over 0.25 s.
pub fn strip_x(age: f32, view_w: f32) -> f32 {
    -view_w * (1.0 - (age / 0.25).clamp(0.0, 1.0))
}

// ---- drawing ------------------------------------------------------------------------------------

/// `s` in the HUD font at `scale`, tinted, centred on `cx` (`rgba` already through [`palette`]).
pub fn text_scaled(
    c: &Canvas,
    r: &mut Renderer,
    cx: f32,
    y: f32,
    scale: f32,
    rgba: [f32; 4],
    s: &str,
) {
    let w = 8.0 * scale;
    let x0 = (cx - s.chars().count() as f32 * w / 2.0).floor();
    for (i, ch) in s.chars().enumerate() {
        c.glyph(r, x0 + i as f32 * w, y, scale, rgba, ch);
    }
}

/// The zone picked this colour; a colour-blind palette moves it onto the player's own colour of the
/// same meaning. Every look maps its colours once, here, before drawing text or shapes.
fn palette(rgba: [f32; 4]) -> [f32; 4] {
    crate::game::access::palette_rgba(crate::game::access::palette(), rgba)
}

fn with_alpha(mut c: [f32; 4], a: f32) -> [f32; 4] {
    c[3] *= a;
    c
}

/// Seven-segment digits (and `:` `.`) centred on `cx`, with a soft glow.
fn digital(c: &Canvas, r: &mut Renderer, cx: f32, y: f32, scale: f32, rgba: [f32; 4], s: &str) {
    let (w, h, t): (f32, f32, f32) = (10.0 * scale, 18.0 * scale, (2.0 * scale).max(1.0));
    let cell = |ch: char| {
        if ch == ':' || ch == '.' {
            w * 0.5
        } else {
            w + 2.0 * scale
        }
    };
    let total: f32 = s.chars().map(cell).sum();
    let mut x = (cx - total / 2.0).floor();
    for ch in s.chars() {
        if ch == ':' || ch == '.' {
            let dx = x + w * 0.25 - t / 2.0;
            if ch == ':' {
                c.rect(r, dx, y + h * 0.3, t, t, rgba);
            }
            c.rect(r, dx, y + h - t, t, t, rgba);
        } else {
            let bits = segments(ch);
            let seg = [
                (x + t, y, w - 2.0 * t, t),                     // a
                (x + w - t, y + t, t, h / 2.0 - t),             // b
                (x + w - t, y + h / 2.0, t, h / 2.0 - t),       // c
                (x + t, y + h - t, w - 2.0 * t, t),             // d
                (x, y + h / 2.0, t, h / 2.0 - t),               // e
                (x, y + t, t, h / 2.0 - t),                     // f
                (x + t, y + h / 2.0 - t / 2.0, w - 2.0 * t, t), // g
            ];
            for (i, &(sx, sy, sw, sh)) in seg.iter().enumerate() {
                if bits & (1 << i) != 0 {
                    c.rect(
                        r,
                        sx - t * 0.5,
                        sy - t * 0.5,
                        sw + t,
                        sh + t,
                        with_alpha(rgba, 0.25),
                    ); // glow
                    c.rect(r, sx, sy, sw, sh, rgba);
                } else {
                    c.rect(r, sx, sy, sw, sh, with_alpha(rgba, 0.07)); // the unlit segment, faintly
                }
            }
        }
        x += cell(ch);
    }
}

/// Size of one look's box (w, h) for a timer, so map items can centre on their spot.
pub fn timer_size(look: u8, large: bool, label: &str) -> (f32, f32) {
    let k: f32 = if large { 1.5 } else { 1.0 };
    let label_h: f32 = if label.is_empty() { 0.0 } else { 12.0 };
    match look {
        BAR => (120.0 * k, label_h.max(12.0) + 14.0 * k),
        RING => (56.0 * k, 56.0 * k + label_h),
        DIGITAL => (60.0 * k, label_h + 18.0 * k),
        _ => (48.0 * k, label_h + 12.0 * if large { 2.0 } else { 1.0 }),
    }
}

/// A timer in its look: its box's top centre at (cx, y). `value` is seconds left (or counted up),
/// `raw` the same without the floor at zero (for "GO!").
#[allow(clippy::too_many_arguments)]
pub fn draw_timer(
    c: &Canvas,
    r: &mut Renderer,
    cx: f32,
    y: f32,
    look: u8,
    large: bool,
    rgba: [f32; 4],
    label: &str,
    value: f32,
    raw: f32,
    total: f32,
    counting_down: bool,
) {
    let text = super::dare_hud::timer_text(value);
    let rgba = palette(rgba);
    // the last ten seconds of a countdown turn red
    let urgent = if counting_down && value < 10.0 {
        palette(RED)
    } else {
        rgba
    };
    let k: f32 = if large { 1.5 } else { 1.0 };
    match look {
        BIG_CENTRE => {
            if !counting_down {
                return;
            }
            let Some(t) = big_centre(raw) else { return };
            let age = if raw > 0.0 { raw.ceil() - raw } else { -raw };
            let scale = (if large { 8.0 } else { 6.0 }) * pop_scale(1.0 - age.min(1.0)).max(0.6);
            let col = with_alpha(
                if raw <= 0.0 { rgba } else { urgent },
                (1.0 - (age - 0.6).max(0.0) * 2.0).clamp(0.2, 1.0),
            );
            text_scaled(c, r, cx, y, scale, col, &t);
        }
        BAR => {
            let w = (120.0 * k).floor();
            let line = if label.is_empty() {
                text.clone()
            } else {
                format!("{label} {text}")
            };
            text_scaled(c, r, cx, y, 1.0, rgba, &line);
            let (x0, by, h) = ((cx - w / 2.0).floor(), y + 14.0, (8.0 * k).floor());
            c.rect(
                r,
                x0 - 1.0,
                by - 1.0,
                w + 2.0,
                h + 2.0,
                with_alpha(rgba, 0.6),
            );
            c.rect(r, x0, by, w, h, DARK);
            let f = bar_fill(value, total);
            c.rect(r, x0, by, (w * f).floor(), h, urgent);
        }
        RING => {
            let mut top = y;
            if !label.is_empty() {
                text_scaled(c, r, cx, top, 1.0, rgba, label);
                top += 12.0;
            }
            let radius = 24.0 * k;
            let cy = top + radius + 4.0;
            let dot = (3.0 * k).max(2.0);
            for (x, yy, full) in ring_dots(cx, cy, radius, bar_fill(value, total), 48) {
                c.rect(
                    r,
                    x - dot / 2.0,
                    yy - dot / 2.0,
                    dot,
                    dot,
                    if full { urgent } else { DARK },
                );
            }
            text_scaled(c, r, cx, cy - 6.0, 1.0, urgent, &text);
        }
        DIGITAL => {
            let mut top = y;
            if !label.is_empty() {
                text_scaled(c, r, cx, top, 1.0, rgba, label);
                top += 13.0;
            }
            digital(c, r, cx, top, k, urgent, &text);
        }
        _ => {
            let mut top = y;
            if !label.is_empty() {
                text_scaled(c, r, cx, top, 1.0, rgba, label);
                top += 12.0;
            }
            text_scaled(c, r, cx, top, if large { 2.0 } else { 1.0 }, urgent, &text);
        }
    }
}

/// A line of text (score line, lives) in its look, top centre at (cx, y).
#[allow(clippy::too_many_arguments)]
pub fn draw_text(
    c: &Canvas,
    r: &mut Renderer,
    cx: f32,
    y: f32,
    look: u8,
    large: bool,
    rgba: [f32; 4],
    text: &str,
) {
    let rgba = palette(rgba);
    let scale = if large { 2.0 } else { 1.0 };
    if look == DIGITAL {
        // the HUD font with a glow behind it
        text_scaled(c, r, cx + 1.0, y + 1.0, scale, with_alpha(rgba, 0.3), text);
    }
    text_scaled(c, r, cx, y, scale, rgba, text);
}

/// A banner: at `place` (top centre) or centred 30 % down. `age` since it arrived, `left` until it goes.
#[allow(clippy::too_many_arguments)]
pub fn draw_banner(
    c: &Canvas,
    r: &mut Renderer,
    look: u8,
    large: bool,
    rgba: [f32; 4],
    text: &str,
    age: f32,
    left: f32,
    place: Option<(f32, f32)>,
) {
    let scale = if large { 3.0 } else { 2.0 };
    let rgba = palette(rgba);
    // fade out over the last half second
    let col = with_alpha(rgba, (left * 2.0).clamp(0.0, 1.0));
    let (cx, y) = place.unwrap_or(((c.view_w / 2.0).floor(), (c.view_h * 0.3).floor()));
    match look {
        POP => {
            let s = scale * pop_scale(age);
            text_scaled(c, r, cx, (y + 6.0 * (scale - s)).floor(), s, col, text);
        }
        STRIP => {
            let h = 12.0 * scale + 16.0;
            let x = strip_x(age, c.view_w);
            let band = with_alpha(rgba, 0.3 * (left * 2.0).clamp(0.0, 1.0));
            c.rect(r, x, y - 8.0, c.view_w, h, band);
            c.rect(r, x, y - 8.0, c.view_w, 1.0, col);
            c.rect(r, x, y - 8.0 + h - 1.0, c.view_w, 1.0, col);
            text_scaled(c, r, cx + x, y, scale, [1.0, 1.0, 1.0, col[3]], text);
        }
        _ => text_scaled(c, r, cx, y, scale, col, text),
    }
}

/// Size of a board (w, h).
pub fn board_size(large: bool, title: &str, lines: &[([f32; 4], String)]) -> (f32, f32) {
    let scale = if large { 2.0 } else { 1.0 };
    let longest = lines
        .iter()
        .map(|l| l.1.chars().count())
        .chain([title.chars().count()])
        .max()
        .unwrap_or(0);
    let rows = lines.len() + usize::from(!title.is_empty());
    (
        longest as f32 * 8.0 * scale + 16.0,
        rows as f32 * 13.0 * scale + 10.0,
    )
}

/// A board: a dark panel with the title and a line per entry, each in its colour; top centre at (cx, y).
#[allow(clippy::too_many_arguments)]
pub fn draw_board(
    c: &Canvas,
    r: &mut Renderer,
    cx: f32,
    y: f32,
    look: u8,
    large: bool,
    title: &str,
    lines: &[([f32; 4], String)],
) {
    let scale = if large { 2.0 } else { 1.0 };
    let (w, h) = board_size(large, title, lines);
    let x0 = (cx - w / 2.0).floor();
    c.rect(r, x0, y, w, h, DARK);
    c.rect(r, x0, y, w, 1.0, [1.0, 1.0, 1.0, 0.25]);
    let mut row = y + 5.0;
    if !title.is_empty() {
        text_scaled(c, r, cx, row, scale, [0.7, 0.7, 0.7, 1.0], title);
        row += 13.0 * scale;
    }
    for (col, line) in lines {
        draw_text(c, r, cx, row, look, large, *col, line);
        row += 13.0 * scale;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_fill_clamps() {
        assert_eq!(bar_fill(5.0, 0.0), 1.0); // total unknown: full
        assert_eq!(bar_fill(40.0, 30.0), 1.0);
        assert_eq!(bar_fill(15.0, 30.0), 0.5);
        assert_eq!(bar_fill(-1.0, 30.0), 0.0);
    }

    #[test]
    fn ring_dots_start_at_top_clockwise() {
        let d = ring_dots(100.0, 100.0, 10.0, 0.5, 4);
        assert_eq!(d.len(), 4);
        let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
        assert!(near(d[0].0, 100.0) && near(d[0].1, 90.0)); // 12 o'clock
        assert!(near(d[1].0, 110.0) && near(d[1].1, 100.0)); // 3 o'clock
        assert_eq!(
            d.iter().map(|p| p.2).collect::<Vec<_>>(),
            vec![true, true, false, false]
        );
    }

    #[test]
    fn big_centre_only_last_ten() {
        assert_eq!(big_centre(10.5), None);
        assert_eq!(big_centre(10.0).as_deref(), Some("10"));
        assert_eq!(big_centre(3.2).as_deref(), Some("4"));
        assert_eq!(big_centre(0.0).as_deref(), Some("GO!"));
        assert_eq!(big_centre(-0.5).as_deref(), Some("GO!"));
        assert_eq!(big_centre(-1.5), None);
    }

    #[test]
    fn segments_of_digits() {
        assert_eq!(segments('8'), 0x7F);
        assert_eq!(segments('1'), 0b0000110);
        assert_eq!(segments('0'), 0b0111111);
        assert_eq!(segments('x'), 0);
    }

    #[test]
    fn pop_and_strip_settle() {
        assert_eq!(pop_scale(0.0), 0.6);
        assert_eq!(pop_scale(0.1), 0.8);
        assert_eq!(pop_scale(5.0), 1.0);
        assert_eq!(strip_x(0.0, 800.0), -800.0);
        assert_eq!(strip_x(1.0, 800.0), 0.0);
    }
}
