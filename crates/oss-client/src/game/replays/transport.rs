//! Replay playback controls: play and pause, speed, and seeking.
//!
//! Playback runs the recording through the same session and the same world as a
//! live visit, so going forward is only running it faster: a seek ahead runs the
//! game in steps of [`STEP`] as fast as the frame's time allows, and the picture
//! catches up a frame or so later. Going back cannot run time backwards, so it
//! starts the recording again from the top and seeks ahead to the point asked
//! for, which is what [`Transport::plan`] asks of the game.

use web_time::Duration;

/// The speeds, slowest first.
pub const SPEEDS: [f32; 7] = [0.25, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0];
const NORMAL: usize = 2;

/// The longest piece of game time run in one go: one network pump, then the
/// ticks. Shorter than the positions' spacing, so every update lands near its
/// own time while seeking.
pub const STEP: Duration = Duration::from_millis(100);

/// The most real time a seek spends running the game in one frame, so the
/// window stays responsive while a long seek runs.
pub const SEEK_BUDGET: Duration = Duration::from_millis(40);

/// What the game should do with this frame's time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Plan {
    /// Run this much game time (zero while paused).
    Run(Duration),
    /// Start the recording again from its beginning, then seek to the target.
    Rewind,
    /// Run as fast as allowed until playback reaches this time (milliseconds).
    SeekTo(u32),
}

/// The controls' state.
#[derive(Debug)]
pub struct Transport {
    pub paused: bool,
    speed: usize,
    /// Where a seek is going (milliseconds into the recording).
    target: Option<u32>,
    /// The game has been asked to rewind for this seek and has not yet.
    rewind: bool,
}

impl Default for Transport {
    fn default() -> Self {
        Self {
            paused: false,
            speed: NORMAL,
            target: None,
            rewind: false,
        }
    }
}

impl Transport {
    pub fn speed(&self) -> f32 {
        SPEEDS[self.speed]
    }

    /// One step faster (`up`) or slower.
    pub fn change_speed(&mut self, up: bool) {
        self.speed = if up {
            (self.speed + 1).min(SPEEDS.len() - 1)
        } else {
            self.speed.saturating_sub(1)
        };
    }

    pub fn toggle_pause(&mut self) {
        self.paused = !self.paused;
    }

    /// Seeks to `to` milliseconds, from `at` where playback is now, in a
    /// recording `length` long.
    pub fn seek(&mut self, at: u32, to: u32, length: u32) {
        let to = to.min(length);
        // A seek back to where it already is would be a rewind for nothing.
        if to + 50 < at {
            self.rewind = true;
        }
        self.target = Some(to);
    }

    /// Seeks by `by` milliseconds either way from `at`.
    pub fn seek_by(&mut self, at: u32, by: i64, length: u32) {
        let base = self.target.unwrap_or(at) as i64;
        let to = (base + by).clamp(0, length as i64) as u32;
        self.seek(at, to, length);
    }

    /// Seeking, and to where.
    pub fn seeking(&self) -> Option<u32> {
        self.target
    }

    /// What to do with `dt` of real time, playback being at `at`.
    pub fn plan(&mut self, dt: Duration, at: u32) -> Plan {
        if std::mem::take(&mut self.rewind) {
            return Plan::Rewind;
        }
        match self.target {
            Some(to) if at < to => Plan::SeekTo(to),
            Some(_) => {
                self.target = None;
                Plan::Run(Duration::ZERO)
            }
            None if self.paused => Plan::Run(Duration::ZERO),
            None => Plan::Run(dt.mul_f32(self.speed())),
        }
    }
}

/// `m:ss` for milliseconds.
pub fn clock(ms: u32) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// `2x`, `0.5x`, `0.25x`.
pub fn speed_text(speed: f32) -> String {
    if speed >= 1.0 {
        format!("{}x", speed as u32)
    } else {
        format!("{speed}x")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plays_at_its_speed_and_stops_when_paused() {
        let mut t = Transport::default();
        let frame = Duration::from_millis(16);
        assert_eq!(t.plan(frame, 0), Plan::Run(frame));
        t.change_speed(true);
        assert_eq!(t.plan(frame, 0), Plan::Run(frame * 2));
        for _ in 0..20 {
            t.change_speed(false);
        }
        assert_eq!(t.speed(), 0.25);
        t.toggle_pause();
        assert_eq!(t.plan(frame, 0), Plan::Run(Duration::ZERO));
    }

    #[test]
    fn a_seek_ahead_runs_to_it_and_a_seek_back_rewinds_first() {
        let mut t = Transport::default();
        t.seek(10_000, 40_000, 60_000);
        assert_eq!(t.plan(Duration::ZERO, 10_000), Plan::SeekTo(40_000));
        assert_eq!(t.plan(Duration::ZERO, 40_000), Plan::Run(Duration::ZERO));
        assert_eq!(t.seeking(), None);
        t.seek(40_000, 5_000, 60_000);
        assert_eq!(t.plan(Duration::ZERO, 40_000), Plan::Rewind);
        assert_eq!(t.plan(Duration::ZERO, 0), Plan::SeekTo(5_000));
        // Past the end is the end.
        t.seek_by(5_000, 600_000, 60_000);
        assert_eq!(t.seeking(), Some(60_000));
        // Steps add up while a seek is still going.
        let mut t = Transport::default();
        t.seek_by(10_000, 5_000, 60_000);
        t.seek_by(10_000, 5_000, 60_000);
        assert_eq!(t.seeking(), Some(20_000));
    }

    #[test]
    fn times_read_as_a_clock() {
        assert_eq!(clock(0), "0:00");
        assert_eq!(clock(83_400), "1:23");
        assert_eq!(clock(3_723_000), "1:02:03");
        assert_eq!(speed_text(0.25), "0.25x");
        assert_eq!(speed_text(8.0), "8x");
    }
}
