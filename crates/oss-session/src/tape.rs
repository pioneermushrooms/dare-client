//! A rolling recording: the last few minutes of a session, kept in memory, that
//! can be saved as a self-contained `.ossr` replay at any moment.
//!
//! A [`Tape`] is fed by an ordinary [`crate::replay::Recorder`] (its
//! [`Tape::writer`] is the recorder's output), so it sees exactly what a
//! `--record` file would, password redaction included. It keeps:
//!
//! - **everything from the last `keep` milliseconds**, in order;
//! - **from before that, only what playback needs to stand the arena up**:
//!   metadata, the map and LVZ files, and every server packet that changes lasting
//!   state (the login answer, arena entry, players entering and leaving, ship and
//!   team changes, settings, flags, balls, bricks, LVZ toggles and so on).
//!
//! What it lets go of once it is old is the traffic that only matters while it is
//! fresh: positions and weapons, chat, kills, prizes, voice, spectator data and
//! everything this client sent. [`Tape::save`] writes the lasting part at time 0
//! and the window after it, moved so the window starts at 0, with the
//! `server_ticks` metadata moved forward to match. So a clip of the last five
//! minutes of a three-hour session plays from its first second with the right
//! players, map and score board, and is the size of five minutes.

use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Mutex};

use oss_formats::replay::{
    HEADER_LEN, RECORD_HEADER_LEN, Record, RecordKind, header, write_record,
};
use oss_proto::s2c::kind;

/// The rolling recording. Cloning gives another handle on the same tape.
#[derive(Clone)]
pub struct Tape {
    inner: Arc<Mutex<Inner>>,
}

struct Inner {
    keep_ms: u32,
    /// Bytes written that do not make a whole record yet.
    pending: Vec<u8>,
    /// File-header bytes still to skip.
    header_left: usize,
    /// Lasting records from before the window, in order.
    preamble: Vec<Record>,
    preamble_bytes: usize,
    /// Every record in the window, in order.
    window: VecDeque<Record>,
    window_bytes: usize,
    /// The latest record time seen.
    last_ms: u32,
}

/// The most the lasting part may hold before the oldest lasting packets go too
/// (the files never do). A very long session in a busy arena reaches this only
/// after hours; past it, the oldest score and flag history is what is lost.
const PREAMBLE_CAP: usize = 8 << 20;

/// Whether a server packet of this type changes state that outlives it.
fn lasting_server_packet(data: &[u8]) -> bool {
    !matches!(
        data.first().copied(),
        Some(
            kind::WEAPON
                | kind::KILL
                | kind::CHAT
                | kind::GREEN
                | kind::VOICE
                | kind::SPEC_DATA
                | kind::PRIZE_RECEIVE
                | 0x28 // small position
        ) | None
    )
}

fn lasting(r: &Record) -> bool {
    match r.kind {
        RecordKind::Meta | RecordKind::File | RecordKind::Marker => true,
        RecordKind::ServerPacket => lasting_server_packet(&r.data),
        _ => false,
    }
}

impl Tape {
    /// A tape that keeps the last `keep_ms` milliseconds in full.
    pub fn new(keep_ms: u32) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                keep_ms,
                pending: Vec::new(),
                header_left: HEADER_LEN,
                preamble: Vec::new(),
                preamble_bytes: 0,
                window: VecDeque::new(),
                window_bytes: 0,
                last_ms: 0,
            })),
        }
    }

    /// The output to give a [`crate::replay::Recorder`].
    pub fn writer(&self) -> TapeWriter {
        TapeWriter(self.clone())
    }

    /// How long the window is, in milliseconds.
    pub fn keep_ms(&self) -> u32 {
        self.lock().keep_ms
    }

    /// Changes how much is kept from now on.
    pub fn set_keep_ms(&self, keep_ms: u32) {
        let mut t = self.lock();
        t.keep_ms = keep_ms;
        t.prune();
    }

    /// How much of the session the window holds now, in milliseconds.
    pub fn held_ms(&self) -> u32 {
        let t = self.lock();
        t.window
            .front()
            .map_or(0, |first| t.last_ms.saturating_sub(first.time_ms))
    }

    /// Bytes held (both parts), for a status line.
    pub fn bytes(&self) -> usize {
        let t = self.lock();
        t.preamble_bytes + t.window_bytes
    }

    /// The whole tape as a replay file: the lasting part at time 0, then the
    /// window from time 0. Plays with [`crate::replay::Player`] like any other.
    pub fn save(&self) -> Vec<u8> {
        let t = self.lock();
        let start = t.last_ms.saturating_sub(t.keep_ms);
        let mut out = Vec::with_capacity(HEADER_LEN + t.preamble_bytes + t.window_bytes);
        out.extend_from_slice(&header(0));
        let mut put = |r: &Record| {
            let data = moved_meta(r, start);
            let time = r.time_ms.saturating_sub(start);
            write_record(&mut out, r.kind, time, data.as_deref().unwrap_or(&r.data));
        };
        t.preamble.iter().for_each(&mut put);
        t.window.iter().for_each(&mut put);
        out
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        // A panic while holding the lock leaves a tape that is still well formed
        // (records go in whole), so carry on with it.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// `server_ticks` metadata from before `start`, rewritten for a clip that starts
/// at `start`: the server's clock moves on 1 tick per 10 ms.
fn moved_meta(r: &Record, start: u32) -> Option<Vec<u8>> {
    if r.kind != RecordKind::Meta || r.time_ms >= start {
        return None;
    }
    let (key, value) = r.as_meta()?;
    if key != "server_ticks" {
        return None;
    }
    let ticks: u32 = value.parse().ok()?;
    let moved = ticks.wrapping_add((start - r.time_ms) / 10);
    Some(Record::meta(0, key, &moved.to_string()).data)
}

impl Inner {
    fn push(&mut self, r: Record) {
        self.last_ms = self.last_ms.max(r.time_ms);
        self.window_bytes += RECORD_HEADER_LEN + r.data.len();
        self.window.push_back(r);
        self.prune();
    }

    fn prune(&mut self) {
        let start = self.last_ms.saturating_sub(self.keep_ms);
        while self.window.front().is_some_and(|r| r.time_ms < start) {
            let Some(r) = self.window.pop_front() else {
                break;
            };
            let size = RECORD_HEADER_LEN + r.data.len();
            self.window_bytes -= size;
            if lasting(&r) {
                self.preamble_bytes += size;
                self.preamble.push(r);
            }
        }
        if self.preamble_bytes > PREAMBLE_CAP {
            // Drop the oldest packets, never the metadata or the files.
            let mut over = self.preamble_bytes - PREAMBLE_CAP;
            let mut freed = 0;
            self.preamble.retain(|r| {
                if over == 0 || r.kind != RecordKind::ServerPacket {
                    return true;
                }
                let size = RECORD_HEADER_LEN + r.data.len();
                over = over.saturating_sub(size);
                freed += size;
                false
            });
            self.preamble_bytes -= freed;
        }
    }

    /// Takes whole records off the front of `pending`.
    fn take_records(&mut self) {
        let mut at = 0;
        loop {
            let rest = &self.pending[at..];
            if rest.len() < RECORD_HEADER_LEN {
                break;
            }
            let len = u32::from_le_bytes([rest[5], rest[6], rest[7], rest[8]]) as usize;
            if rest.len() < RECORD_HEADER_LEN + len {
                break;
            }
            let r = Record {
                kind: RecordKind::from_u8(rest[0]),
                time_ms: u32::from_le_bytes([rest[1], rest[2], rest[3], rest[4]]),
                data: rest[RECORD_HEADER_LEN..RECORD_HEADER_LEN + len].to_vec(),
            };
            at += RECORD_HEADER_LEN + len;
            self.push(r);
        }
        self.pending.drain(..at);
    }
}

/// A [`Tape`] as a byte sink, for a [`crate::replay::Recorder`].
pub struct TapeWriter(Tape);

impl io::Write for TapeWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut t = self.0.lock();
        let skip = t.header_left.min(buf.len());
        t.header_left -= skip;
        t.pending.extend_from_slice(&buf[skip..]);
        t.take_records();
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Writes to several outputs: a `--record` file and the tape both. A failing
/// output is dropped and the others carry on, so a full disk does not stop the
/// tape.
pub struct Tee(pub Vec<Box<dyn io::Write + Send>>);

impl io::Write for Tee {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.retain_mut(|w| w.write_all(buf).is_ok());
        if self.0.is_empty() {
            return Err(io::Error::other("every output failed"));
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.retain_mut(|w| w.flush().is_ok());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::{Player, Recorder};

    fn recorder(tape: &Tape) -> Recorder {
        Recorder::new(Box::new(tape.writer()), 0, &[("player", "Ace")]).unwrap()
    }

    #[test]
    fn keeps_the_window_and_the_lasting_state_before_it() {
        let tape = Tape::new(10_000);
        let mut rec = recorder(&tape);
        rec.meta(0, "server_ticks", "5000");
        rec.file(0, "a.lvl", b"map");
        rec.server_packet(10, &[kind::PLAYER_ENTERING, 1, 2]);
        rec.server_packet(20, &[0x28, 9, 9]); // an old position: let go
        rec.server_packet(30, &[kind::CHAT, 0, 0]); // old chat: let go
        rec.client_packet(40, &[0x03, 1]); // ours: let go
        rec.server_packet(55_000, &[0x28, 1, 1]); // in the window
        rec.server_packet(60_000, &[kind::CHAT, 1, 1]);
        drop(rec);
        let bytes = tape.save();
        let mut p = Player::from_bytes(&bytes).unwrap();
        let all: Vec<Record> = p.due(u32::MAX).to_vec();
        let kinds: Vec<(RecordKind, u32, u8)> = all
            .iter()
            .map(|r| (r.kind, r.time_ms, r.data.first().copied().unwrap_or(0)))
            .collect();
        assert_eq!(
            kinds,
            vec![
                (RecordKind::Meta, 0, b'p'),
                (RecordKind::Meta, 0, b's'),
                (RecordKind::File, 0, 5),
                (RecordKind::ServerPacket, 0, kind::PLAYER_ENTERING),
                (RecordKind::ServerPacket, 5_000, 0x28),
                (RecordKind::ServerPacket, 10_000, kind::CHAT),
            ]
        );
        // The server's clock moved on with the cut: 50 s is 5000 ticks.
        assert_eq!(all[1].as_meta(), Some(("server_ticks", "10000")));
        assert_eq!(p.replay.meta_value("player"), Some("Ace"));
        assert_eq!(p.file("a.lvl"), Some(&b"map"[..]));
    }

    #[test]
    fn a_short_session_saves_whole() {
        let tape = Tape::new(300_000);
        let mut rec = recorder(&tape);
        rec.server_packet(10, &[0x28, 1]);
        rec.server_packet(2_000, &[kind::CHAT, 1]);
        drop(rec);
        let p = Player::from_bytes(&tape.save()).unwrap();
        let times: Vec<u32> = p.replay.records.iter().map(|r| r.time_ms).collect();
        assert_eq!(times, vec![0, 10, 2_000]);
        assert_eq!(tape.held_ms(), 2_000);
    }

    #[test]
    fn records_split_across_writes_are_put_back_together() {
        let tape = Tape::new(1_000);
        let mut w = tape.writer();
        let mut bytes = header(0).to_vec();
        write_record(
            &mut bytes,
            RecordKind::ServerPacket,
            7,
            &[kind::CHAT, 1, 2, 3],
        );
        write_record(&mut bytes, RecordKind::Marker, 8, b"here");
        for chunk in bytes.chunks(3) {
            io::Write::write_all(&mut w, chunk).unwrap();
        }
        let p = Player::from_bytes(&tape.save()).unwrap();
        assert_eq!(p.replay.records.len(), 2);
        assert_eq!(p.replay.records[1].data, b"here");
    }

    #[test]
    fn a_failing_output_does_not_stop_the_tee() {
        struct Broken;
        impl io::Write for Broken {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::Error::other("full"))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let tape = Tape::new(1_000);
        let tee = Tee(vec![Box::new(Broken), Box::new(tape.writer())]);
        let mut rec = Recorder::new(Box::new(tee), 0, &[]).unwrap();
        rec.marker(5, "still here");
        assert!(!rec.failed());
        drop(rec);
        assert_eq!(
            Player::from_bytes(&tape.save())
                .unwrap()
                .replay
                .records
                .len(),
            1
        );
    }
}
