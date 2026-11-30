//! A table window the zone describes (experimental client extension 128, "zone tables").
//!
//! The zone sends a title, columns, rows and a foot line; the client draws them in the game's
//! menu box, like the bots window. Each row may carry a command: picking the row (arrows and
//! Enter, or a click) sends it as a chat line, and the zone answers with a fresh table or with
//! chat. Nothing here knows what the rows mean, so a leaderboard, a pilot's ratings or a
//! friends list all come through the same window. Esc closes it.
//!
//! Announced with bit 4 of the hello's caps. Zone messages are packet `0x3F` with byte 1 =
//! `0x80` (no HUD message uses it). Little-endian; strings are a u8 length then UTF-8.
//! - `01` table: id u8, title, foot, columns (u8 count × title, width u8, align u8: 1 right),
//!   rows (u8 count × command, then one cell per column)
//! - `02` close: id u8

use winit::keyboard::KeyCode;

use crate::game::chat::wrap;
use crate::game::input::Stroke;
use crate::game::start_spots::Rect;
use crate::game::view::{Canvas, color};
use crate::gfx::Renderer;

/// Byte 1 of a zone-table packet.
pub const EXT: u8 = 0x80;
const MSG_TABLE: u8 = 1;
const MSG_CLOSE: u8 = 2;
/// Most rows the window keeps (the zone sends at most 40).
const MAX_ROWS: usize = 40;
/// Rows on screen at once; the rest scroll.
const VISIBLE: usize = 20;
/// Narrowest and widest the box gets, in characters.
const MIN_COLUMNS: usize = 40;
const MAX_COLUMNS: usize = 76;
/// A click on row `i` arrives as this private-use character plus `i`, so clicks and keys go
/// through the same input path as the other menu windows.
const ROW_CHAR: u32 = 0xE000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub title: String,
    pub width: usize,
    pub right: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub command: String,
    pub cells: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    pub id: u8,
    pub title: String,
    pub foot: String,
    pub columns: Vec<Column>,
    pub rows: Vec<Row>,
}

/// What a zone-table packet says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Show(Table),
    Close(u8),
}

/// What the window asks the game to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableAction {
    None,
    /// Send this chat line (a row's command).
    Send(String),
    Close,
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn u8(&mut self) -> Option<u8> {
        let v = *self.b.get(self.at)?;
        self.at += 1;
        Some(v)
    }
    fn str(&mut self) -> Option<String> {
        let n = self.u8()? as usize;
        let s = self.b.get(self.at..self.at + n)?;
        self.at += n;
        Some(String::from_utf8_lossy(s).into_owned())
    }
}

/// Reads a whole packet (type byte first). `None` for anything else or a short packet.
pub fn parse(b: &[u8]) -> Option<Message> {
    if b.len() < 4 || b[0] != 0x3F || b[1] != EXT {
        return None;
    }
    let mut r = Reader { b, at: 3 };
    match b[2] {
        MSG_CLOSE => Some(Message::Close(r.u8()?)),
        MSG_TABLE => {
            let id = r.u8()?;
            let title = r.str()?;
            let foot = r.str()?;
            let mut columns = Vec::new();
            for _ in 0..r.u8()? {
                let title = r.str()?;
                let width = r.u8()? as usize;
                let right = r.u8()? == 1;
                columns.push(Column {
                    title,
                    width: width.max(1),
                    right,
                });
            }
            let mut rows = Vec::new();
            for _ in 0..r.u8()? {
                let command = r.str()?;
                let mut cells = Vec::with_capacity(columns.len());
                for _ in 0..columns.len() {
                    cells.push(r.str()?);
                }
                if rows.len() < MAX_ROWS {
                    rows.push(Row { command, cells });
                }
            }
            Some(Message::Show(Table {
                id,
                title,
                foot,
                columns,
                rows,
            }))
        }
        _ => None,
    }
}

/// `s` cut or padded to `w` characters, on the left or the right.
fn fit(s: &str, w: usize, right: bool) -> String {
    let cut: String = s.chars().take(w).collect();
    if right {
        format!("{cut:>w$}")
    } else {
        format!("{cut:<w$}")
    }
}

/// The open window, if any.
#[derive(Debug, Default)]
pub struct ZoneTables {
    table: Option<Table>,
    sel: usize,
    top: usize,
}

impl ZoneTables {
    pub fn is_open(&self) -> bool {
        self.table.is_some()
    }

    /// A packet from the zone. True when it was a zone-table packet (open, replaced or closed).
    pub fn apply(&mut self, bytes: &[u8]) -> bool {
        match parse(bytes) {
            Some(Message::Show(t)) => {
                // the same table again (a refresh) keeps the selection where it is
                let same = self
                    .table
                    .as_ref()
                    .is_some_and(|old| old.id == t.id && old.title == t.title);
                if !same {
                    self.sel = 0;
                    self.top = 0;
                }
                self.sel = self.sel.min(t.rows.len().saturating_sub(1));
                self.table = Some(t);
                true
            }
            Some(Message::Close(id)) => {
                if self.table.as_ref().is_some_and(|t| t.id == id) {
                    self.close();
                }
                true
            }
            None => false,
        }
    }

    pub fn close(&mut self) {
        self.table = None;
    }

    pub fn input(&mut self, strokes: &[Stroke]) -> TableAction {
        for s in strokes {
            let a = self.key(*s);
            if a != TableAction::None {
                return a;
            }
        }
        TableAction::None
    }

    fn key(&mut self, stroke: Stroke) -> TableAction {
        let Some(t) = &self.table else {
            return TableAction::None;
        };
        let rows = t.rows.len();
        match stroke.first_press() {
            Some(KeyCode::Escape) => {
                self.close();
                return TableAction::Close;
            }
            Some(KeyCode::ArrowUp) => self.sel = self.sel.saturating_sub(1),
            Some(KeyCode::ArrowDown) if rows > 0 => self.sel = (self.sel + 1).min(rows - 1),
            Some(KeyCode::PageUp) => self.sel = self.sel.saturating_sub(VISIBLE),
            Some(KeyCode::PageDown) if rows > 0 => self.sel = (self.sel + VISIBLE).min(rows - 1),
            Some(KeyCode::Enter | KeyCode::NumpadEnter) => return self.pick(self.sel),
            _ => {}
        }
        if let Some(c) = stroke.text {
            let n = c as u32;
            if (ROW_CHAR..ROW_CHAR + MAX_ROWS as u32).contains(&n) {
                return self.pick((n - ROW_CHAR) as usize);
            }
        }
        if self.sel < self.top {
            self.top = self.sel;
        } else if self.sel >= self.top + VISIBLE {
            self.top = self.sel + 1 - VISIBLE;
        }
        TableAction::None
    }

    fn pick(&mut self, i: usize) -> TableAction {
        let Some(row) = self.table.as_ref().and_then(|t| t.rows.get(i)) else {
            return TableAction::None;
        };
        self.sel = i;
        if row.command.is_empty() {
            TableAction::None
        } else {
            TableAction::Send(row.command.clone())
        }
    }

    /// The box's width in characters for this table on a view `max` characters wide.
    fn columns_wide(t: &Table, max: usize) -> usize {
        let cells: usize = t.columns.iter().map(|c| c.width + 1).sum();
        (cells + 1)
            .max(t.title.chars().count() + 2)
            .clamp(MIN_COLUMNS, MAX_COLUMNS.min(max.max(MIN_COLUMNS)))
    }

    /// The lines drawn: (text, colour, selected, row index for clicks).
    fn lines(&self, wide: usize) -> Vec<(String, u32, bool, Option<usize>)> {
        let Some(t) = &self.table else {
            return Vec::new();
        };
        let inner = wide - 1;
        let mut out = vec![(
            t.title.chars().take(inner).collect(),
            color::GREEN,
            false,
            None,
        )];
        let head: String = t
            .columns
            .iter()
            .map(|c| fit(&c.title, c.width, c.right) + " ")
            .collect();
        out.push((
            head.chars().take(inner).collect(),
            color::YELLOW,
            false,
            None,
        ));
        if t.rows.is_empty() {
            out.push(("(nothing yet)".into(), color::WHITE, false, None));
        }
        for (i, row) in t.rows.iter().enumerate().skip(self.top).take(VISIBLE) {
            let text: String = t
                .columns
                .iter()
                .zip(&row.cells)
                .map(|(c, cell)| fit(cell, c.width, c.right) + " ")
                .collect();
            out.push((
                text.chars().take(inner).collect(),
                color::WHITE,
                i == self.sel,
                Some(i),
            ));
        }
        if t.rows.len() > VISIBLE {
            out.push((
                format!(
                    "{}-{} of {} (PgUp/PgDn)",
                    self.top + 1,
                    (self.top + VISIBLE).min(t.rows.len()),
                    t.rows.len()
                ),
                color::BLUE,
                false,
                None,
            ));
        }
        for l in wrap(&t.foot, inner, true) {
            out.push((l, color::YELLOW, false, None));
        }
        out
    }

    /// Draws the window; the spots a click turns into a keystroke.
    pub fn draw(&self, c: &Canvas, r: &mut Renderer) -> Vec<(Rect, Stroke)> {
        let Some(t) = &self.table else {
            return Vec::new();
        };
        let wide = Self::columns_wide(t, (c.view_w / 8.0) as usize - 2);
        let lines = self.lines(wide);
        let w = wide as f32 * 8.0;
        let x = ((c.view_w - w) / 2.0).floor();
        let y = 4.0;
        c.panel(r, x, y, w, 8.0 + lines.len() as f32 * 12.0);
        let mut spots = Vec::new();
        for (i, (text, col, selected, row)) in lines.iter().enumerate() {
            let ry = y + 4.0 + i as f32 * 12.0;
            if *selected {
                c.rect(r, x + 1.0, ry - 1.0, w - 2.0, 12.0, [0.2, 0.3, 0.5, 0.9]);
            }
            c.text(r, x + 4.0, ry, *col, text);
            if let Some(n) = row
                && let Some(ch) = char::from_u32(ROW_CHAR + *n as u32)
            {
                spots.push((Rect::new(x, ry - 1.0, w, 12.0), Stroke::text(ch)));
            }
        }
        spots
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The zone's test vector (dare-zone ZoneTableTests).
    fn vector() -> Vec<u8> {
        let hex = "3F800101".to_owned()
            + "03546F70"
            + "0146"
            + "0201230301"
            + "0550696C6F741400"
            + "01093F72616E6B204B696D"
            + "0131"
            + "034B696D";
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn reads_the_zones_vector() {
        let Some(Message::Show(t)) = parse(&vector()) else {
            panic!("not a table")
        };
        assert_eq!(t.id, 1);
        assert_eq!(t.title, "Top");
        assert_eq!(t.foot, "F");
        assert_eq!(
            t.columns,
            vec![
                Column {
                    title: "#".into(),
                    width: 3,
                    right: true
                },
                Column {
                    title: "Pilot".into(),
                    width: 20,
                    right: false
                }
            ]
        );
        assert_eq!(
            t.rows,
            vec![Row {
                command: "?rank Kim".into(),
                cells: vec!["1".into(), "Kim".into()]
            }]
        );
        assert_eq!(parse(&[0x3F, 0x80, 2, 7]), Some(Message::Close(7)));
    }

    #[test]
    fn short_or_other_packets_are_not_tables() {
        let v = vector();
        assert_eq!(parse(&v[..v.len() - 1]), None);
        assert_eq!(parse(&[0x3F, 0x01, 1, 0]), None); // a HUD timer
        let mut tables = ZoneTables::default();
        assert!(!tables.apply(&[0x3F, 0x03, 0, 0]));
        assert!(!tables.is_open());
    }

    #[test]
    fn enter_or_a_click_sends_the_rows_command_and_esc_closes() {
        let mut tables = ZoneTables::default();
        assert!(tables.apply(&vector()));
        assert!(tables.is_open());
        assert_eq!(
            tables.input(&[Stroke::press(KeyCode::Enter)]),
            TableAction::Send("?rank Kim".into())
        );
        assert_eq!(
            tables.input(&[Stroke::text('\u{E000}')]),
            TableAction::Send("?rank Kim".into())
        );
        assert_eq!(tables.input(&[Stroke::text('\u{E005}')]), TableAction::None); // no row 5
        assert_eq!(
            tables.input(&[Stroke::press(KeyCode::Escape)]),
            TableAction::Close
        );
        assert!(!tables.is_open());
    }

    #[test]
    fn close_only_closes_its_own_table_and_lines_fit_the_columns() {
        let mut tables = ZoneTables::default();
        tables.apply(&vector());
        tables.apply(&[0x3F, 0x80, 2, 9]);
        assert!(tables.is_open());
        let lines = tables.lines(40);
        assert_eq!(lines[1].0, "  # Pilot                ");
        assert_eq!(lines[2].0, "  1 Kim                  ");
        assert!(lines[2].2);
        tables.apply(&[0x3F, 0x80, 2, 1]);
        assert!(!tables.is_open());
    }
}
