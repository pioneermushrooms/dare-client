//! The film: what the screen showed, a frame every few ticks, kept for the last
//! few seconds so they can be shown again (the killcam).
//!
//! A frame is the part of the game a picture is drawn from and nothing else: the
//! ships, the shots, the explosions and the balls and flags, with the tick and
//! the clock they date from. It is not the simulation's whole state (the map, the
//! doors and the bricks stay as they are now), so it can only be looked at, never
//! carried on from. Showing one is a swap: the frame's ships and shots go into the
//! world for the length of a draw and the live ones come back after it, so the
//! drawing code draws the past without knowing.

use std::collections::VecDeque;

use oss_sim::{Projectile, Ship, World};

use super::super::balls::Balls;
use super::super::flags::Flags;
use super::super::sandbox::Effect;

/// One moment of the picture.
#[derive(Debug, Clone, Default)]
pub struct Frame {
    /// The world tick it shows.
    pub tick: u32,
    /// The game clock (seconds) at that tick; effects and animations run on it.
    pub clock: f32,
    pub ships: Vec<Ship>,
    pub projectiles: Vec<Projectile>,
    pub effects: Vec<Effect>,
    pub balls: Balls,
    pub flags: Flags,
}

/// Everything a frame is taken from, borrowed from the game for a moment.
pub struct Scene<'a> {
    pub world: &'a World,
    pub clock: f32,
    pub effects: &'a [Effect],
    pub balls: &'a Balls,
    pub flags: &'a Flags,
}

impl Frame {
    fn take(&mut self, scene: &Scene) {
        self.tick = scene.world.tick;
        self.clock = scene.clock;
        // `clone_from` keeps the old allocations, so a full reel captures without
        // allocating.
        self.ships.clone_from(&scene.world.ships);
        self.projectiles.clone_from(&scene.world.projectiles);
        self.effects.clear();
        self.effects.extend_from_slice(scene.effects);
        self.balls.clone_from(scene.balls);
        self.flags.clone_from(scene.flags);
    }

    /// The frame drawn `alpha` (0..1) of the way from `a` to `b`: `b`'s picture,
    /// with each ship's and shot's "before" moved back to where it was in `a`, so
    /// the drawing code's own interpolation runs across the whole gap. Something
    /// that is in `b` and not in `a` stands still where `b` has it.
    pub fn between(a: &Frame, b: &Frame, alpha: f32, into: &mut Frame) {
        into.clone_from(b);
        for ship in &mut into.ships {
            match a.ships.iter().find(|s| s.id == ship.id) {
                Some(was) => {
                    ship.prev_pos = was.pos;
                    ship.prev_draw_offset = was.draw_offset;
                    ship.prev_rotation = was.rotation;
                }
                None => {
                    ship.prev_pos = ship.pos;
                    ship.prev_draw_offset = ship.draw_offset;
                    ship.prev_rotation = ship.rotation;
                }
            }
        }
        for shot in &mut into.projectiles {
            shot.prev_pos = a
                .projectiles
                .iter()
                .find(|p| p.id == shot.id)
                .map_or(shot.pos, |p| p.pos);
        }
        into.clock = a.clock + (b.clock - a.clock) * alpha.clamp(0.0, 1.0);
        let clock = into.clock;
        // An explosion that starts in `b` has not started yet part-way there.
        into.effects.retain(|e| e.start <= clock);
    }
}

/// The last few seconds of frames.
#[derive(Debug, Default)]
pub struct Reel {
    frames: VecDeque<Frame>,
    /// How many ticks the reel holds.
    span: u32,
    /// A frame every this many ticks.
    every: u32,
}

impl Reel {
    /// A reel of `span` ticks, a frame every `every` ticks.
    pub fn new(span: u32, every: u32) -> Self {
        Self {
            frames: VecDeque::new(),
            span,
            every: every.max(1),
        }
    }

    /// Takes a frame if this tick is one to take. A tick that has gone backwards
    /// (a new arena, a rewound replay) starts the reel again.
    pub fn capture(&mut self, scene: &Scene) {
        let tick = scene.world.tick;
        if !tick.is_multiple_of(self.every) {
            return;
        }
        if let Some(last) = self.frames.back() {
            let ahead = tick.wrapping_sub(last.tick);
            if ahead == 0 {
                return;
            }
            if ahead > self.span {
                self.frames.clear();
            }
        }
        // A frame that falls off the front is reused for the new one.
        let mut frame = None;
        while self
            .frames
            .front()
            .is_some_and(|first| tick.wrapping_sub(first.tick) > self.span)
        {
            frame = self.frames.pop_front();
        }
        let mut frame = frame.unwrap_or_default();
        frame.take(scene);
        self.frames.push_back(frame);
    }

    /// Copies of the frames from `from` to `to` (world ticks, inclusive).
    pub fn clip(&self, from: u32, to: u32) -> Vec<Frame> {
        let Some(last) = self.frames.back() else {
            return Vec::new();
        };
        // Measured back from the newest frame, which is safe across a wrap; a
        // tick after the newest counts as the newest.
        let back = |t: u32| {
            let d = last.tick.wrapping_sub(t);
            if d > u32::MAX / 2 { 0 } else { d }
        };
        let (from_back, to_back) = (back(from), back(to));
        self.frames
            .iter()
            .filter(|f| {
                let b = back(f.tick);
                b <= from_back && b >= to_back
            })
            .cloned()
            .collect()
    }

    pub fn clear(&mut self) {
        self.frames.clear();
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    /// The newest frame's tick.
    #[cfg(test)]
    pub fn last_tick(&self) -> Option<u32> {
        self.frames.back().map(|f| f.tick)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use oss_sim::{ArenaSettings, Pos, TileMap};

    pub(crate) fn world() -> World {
        let mut w = World::new(TileMap::empty(), ArenaSettings::default(), 1);
        w.add_remote_ship(1, 0, 0);
        w.add_remote_ship(2, 1, 1);
        w
    }

    pub(crate) fn scene(w: &World) -> Scene<'_> {
        static BALLS: std::sync::OnceLock<Balls> = std::sync::OnceLock::new();
        static FLAGS: std::sync::OnceLock<Flags> = std::sync::OnceLock::new();
        Scene {
            world: w,
            clock: w.tick as f32 / 100.0,
            effects: &[],
            balls: BALLS.get_or_init(Balls::default),
            flags: FLAGS.get_or_init(Flags::default),
        }
    }

    #[test]
    fn keeps_only_its_span_and_reuses_old_frames() {
        let mut w = world();
        let mut reel = Reel::new(100, 2);
        for t in 1000..1400 {
            w.tick = t;
            reel.capture(&scene(&w));
        }
        // 100 ticks every 2 is 50 frames and the one at the edge.
        assert_eq!(reel.len(), 51);
        assert_eq!(reel.last_tick(), Some(1398));
        let clip = reel.clip(1300, 1350);
        assert_eq!(clip.first().map(|f| f.tick), Some(1300));
        assert_eq!(clip.last().map(|f| f.tick), Some(1350));
        assert_eq!(clip.len(), 26);
        // Asked for more than it has: what it has.
        assert_eq!(reel.clip(0, 2000).len(), 51);
    }

    #[test]
    fn a_tick_that_jumps_starts_again() {
        let mut w = world();
        let mut reel = Reel::new(100, 1);
        for t in 0..50 {
            w.tick = t;
            reel.capture(&scene(&w));
        }
        w.tick = 10_000;
        reel.capture(&scene(&w));
        assert_eq!(reel.len(), 1);
    }

    #[test]
    fn the_clip_survives_the_tick_counter_wrapping() {
        let mut w = world();
        let mut reel = Reel::new(1000, 1);
        for t in u32::MAX - 20..=u32::MAX {
            w.tick = t;
            reel.capture(&scene(&w));
        }
        for t in 0..20 {
            w.tick = t;
            reel.capture(&scene(&w));
        }
        let clip = reel.clip(u32::MAX - 5, 5);
        assert_eq!(clip.len(), 12);
        assert_eq!(clip.first().map(|f| f.tick), Some(u32::MAX - 5));
    }

    #[test]
    fn between_frames_ships_run_from_one_to_the_other() {
        let mut w = world();
        let mut reel = Reel::new(100, 4);
        w.tick = 4;
        w.ships[0].pos = Pos::from_pixels(100, 100);
        reel.capture(&scene(&w));
        w.tick = 8;
        w.ships[0].pos = Pos::from_pixels(140, 100);
        // A ship that only the later frame has.
        w.add_remote_ship(3, 2, 0);
        reel.capture(&scene(&w));
        let clip = reel.clip(4, 8);
        let mut f = Frame::default();
        Frame::between(&clip[0], &clip[1], 0.5, &mut f);
        let ship = &f.ships[0];
        assert_eq!(ship.prev_pos, Pos::from_pixels(100, 100));
        assert_eq!(ship.pos, Pos::from_pixels(140, 100));
        let new = f.ships.iter().find(|s| s.id == 3).unwrap();
        assert_eq!(new.prev_pos, new.pos);
        assert!((f.clock - 0.06).abs() < 1e-4);
    }
}
