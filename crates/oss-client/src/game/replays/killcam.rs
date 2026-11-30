//! The killcam: when you die, the seconds before it again, seen from the ship
//! that killed you.
//!
//! It is the client's own film ([`super::film`]) played back: nothing is asked of
//! the zone and nothing is sent, so it shows exactly what this client saw then,
//! moved to the killer's position. It waits a moment first, so your own
//! explosion is seen live, and it never keeps you from flying: it is fitted into
//! the wait before your ship is back (`Kill:EnterDelay`), played up to
//! [`MAX_SPEED`] times as fast when the wait is short and skipped when it is too
//! short even for that, and it ends the moment your ship is back. Esc or a fire
//! key ends it sooner.

use super::film::{Frame, Reel};

/// How long after the death the killcam starts, in seconds: the explosion is
/// seen live first. Less when the wait to respawn is short: a quarter of it, and
/// never less than [`START_DELAY_MIN`].
const START_DELAY: f32 = 0.8;
const START_DELAY_MIN: f32 = 0.3;
/// The fastest it plays, to fit a short respawn wait.
pub const MAX_SPEED: f32 = 2.5;
/// The most it shows before the death, in seconds.
const BEFORE_MAX: f32 = 4.0;
/// The least worth showing; with less time than this before the ship is back,
/// it is skipped.
const BEFORE_MIN: f32 = 1.0;
/// How long it carries on after the death, in seconds of the film.
const AFTER: f32 = 0.6;
/// The last part before the death is played at half speed when there is time.
const SLOW_SPAN: f32 = 0.6;
const SLOW_SPEED: f32 = 0.5;
/// Ticks per second.
const TPS: f32 = 100.0;

/// What the killcam shows this frame: the two frames either side and how far
/// between them, and whose ship to follow.
pub struct Shot<'a> {
    pub a: &'a Frame,
    pub b: &'a Frame,
    pub alpha: f32,
    /// The ship the camera follows (the killer, or yours when there was none).
    pub follow: u16,
    /// How far through it is, 0 to 1.
    pub progress: f32,
    /// In the slowed part.
    pub slow: bool,
}

#[derive(Debug, Default)]
enum State {
    #[default]
    Idle,
    /// You died; it starts after `delay` seconds.
    Armed {
        death_tick: u32,
        waited: f32,
        /// None until the wait to respawn is first known.
        delay: Option<f32>,
    },
    Showing {
        clip: Vec<Frame>,
        /// Ticks since the clip's first frame.
        at: f32,
        death_tick: u32,
        slow: bool,
        /// Film seconds per real second (above 1 to fit a short wait).
        speed: f32,
    },
}

/// The killcam.
#[derive(Debug, Default)]
pub struct Killcam {
    state: State,
    /// Who killed you, and their name.
    killer: Option<(u16, String)>,
    me: u16,
}

impl Killcam {
    /// You died on `death_tick`, killed by `killer` (your own id, or none, for a
    /// death with no killer).
    pub fn died(&mut self, death_tick: u32, me: u16, killer: Option<(u16, String)>) {
        log::debug!("killcam: died on tick {death_tick}, killer {killer:?}");
        self.me = me;
        self.killer = killer.filter(|(id, _)| *id != me);
        self.state = State::Armed {
            death_tick,
            waited: 0.0,
            delay: None,
        };
    }

    /// Moves on by `dt` seconds of real time. `tick` is the world's now;
    /// `respawn_in` is the seconds until your ship is back (none: it is back).
    pub fn update(&mut self, dt: f32, tick: u32, respawn_in: Option<f32>, reel: &Reel) {
        let Some(respawn_in) = respawn_in else {
            // Flying again: the killcam never stands between you and the game.
            if !matches!(self.state, State::Idle) {
                log::debug!("killcam: the ship is back");
            }
            self.state = State::Idle;
            return;
        };
        match &mut self.state {
            State::Idle => {}
            State::Armed {
                death_tick,
                waited,
                delay,
            } => {
                *waited += dt;
                let start =
                    *delay.get_or_insert((respawn_in * 0.25).clamp(START_DELAY_MIN, START_DELAY));
                if *waited < start {
                    return;
                }
                let death_tick = *death_tick;
                // The film between now and the ship coming back: as much of
                // the run-up as fits, then the moment itself.
                let time = respawn_in - 0.2;
                let slow_extra = SLOW_SPAN / SLOW_SPEED - SLOW_SPAN;
                let slow = time >= BEFORE_MAX + AFTER + slow_extra;
                let budget = if slow { time - slow_extra } else { time };
                let before = (budget * MAX_SPEED - AFTER).min(BEFORE_MAX);
                if before < BEFORE_MIN {
                    log::debug!("killcam: {respawn_in:.1} s to respawn is too short");
                    self.state = State::Idle;
                    return;
                }
                let speed = ((before + AFTER) / budget).max(1.0);
                log::info!(
                    "killcam: {:.1} s before the death, at {speed:.1}x, {respawn_in:.1} s to respawn",
                    before
                );
                let from = death_tick.wrapping_sub((before * TPS) as u32);
                let to = death_tick.wrapping_add((AFTER * TPS) as u32).min(tick);
                let clip = reel.clip(from, to);
                if clip.len() < 2 {
                    self.state = State::Idle;
                    return;
                }
                self.state = State::Showing {
                    clip,
                    at: 0.0,
                    death_tick,
                    slow,
                    speed,
                };
            }
            State::Showing {
                clip,
                at,
                death_tick,
                slow,
                speed,
            } => {
                let first = clip[0].tick;
                let to_death = death_tick.wrapping_sub(first) as f32 - *at;
                let speed = if *slow && to_death > 0.0 && to_death <= SLOW_SPAN * TPS {
                    SLOW_SPEED
                } else {
                    *speed
                };
                *at += dt * TPS * speed;
                let last = clip[clip.len() - 1].tick.wrapping_sub(first) as f32;
                if *at >= last {
                    self.state = State::Idle;
                }
            }
        }
    }

    /// Ends it now (Esc or fire).
    pub fn skip(&mut self) {
        self.state = State::Idle;
    }

    /// Waiting to start or showing: keys that would skip it are its.
    pub fn active(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    #[cfg(test)]
    pub fn showing(&self) -> bool {
        matches!(self.state, State::Showing { .. })
    }

    /// The killer's name, for the banner.
    pub fn killer_name(&self) -> Option<&str> {
        self.killer.as_ref().map(|(_, n)| n.as_str())
    }

    /// What to draw this frame, while it is showing.
    pub fn shot(&self) -> Option<Shot<'_>> {
        let State::Showing {
            clip,
            at,
            death_tick,
            slow,
            ..
        } = &self.state
        else {
            return None;
        };
        let first = clip[0].tick;
        let now = first.wrapping_add(*at as u32);
        // The frame at or after `now`, and the one before it.
        let i = clip
            .iter()
            .position(|f| f.tick.wrapping_sub(first) as f32 >= *at)
            .unwrap_or(clip.len() - 1)
            .max(1);
        let (a, b) = (&clip[i - 1], &clip[i]);
        let span = b.tick.wrapping_sub(a.tick).max(1) as f32;
        let alpha = ((*at - a.tick.wrapping_sub(first) as f32) / span).clamp(0.0, 1.0);
        let follow = self
            .killer
            .as_ref()
            .map(|(id, _)| *id)
            .filter(|id| b.ships.iter().any(|s| s.id == *id))
            .unwrap_or(self.me);
        let total = clip[clip.len() - 1].tick.wrapping_sub(first).max(1) as f32;
        let to_death = death_tick.wrapping_sub(now) as i32;
        Some(Shot {
            a,
            b,
            alpha,
            follow,
            progress: (*at / total).clamp(0.0, 1.0),
            slow: *slow && to_death > 0 && (to_death as f32) <= SLOW_SPAN * TPS,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::film::tests::{scene, world};
    use super::*;

    /// A reel of 10 s up to `death` plus a second after it.
    fn reel_to(death: u32) -> Reel {
        let mut w = world();
        let mut reel = Reel::new(1000, 2);
        for t in death - 900..death + 100 {
            w.tick = t;
            reel.capture(&scene(&w));
        }
        reel
    }

    #[test]
    fn plays_the_run_up_from_the_killers_ship_then_stops() {
        let reel = reel_to(5000);
        let mut k = Killcam::default();
        k.died(5000, 1, Some((2, "Ace".into())));
        assert!(k.active() && !k.showing());
        // A long respawn wait: the whole run-up, slowed at the end.
        k.update(0.5, 5050, Some(8.0), &reel);
        assert!(!k.showing());
        k.update(0.5, 5100, Some(7.5), &reel);
        let shot = k.shot().expect("showing");
        assert_eq!(shot.follow, 2);
        assert_eq!(shot.a.tick, 5000 - 400);
        assert_eq!(k.killer_name(), Some("Ace"));
        let mut slowed = false;
        for _ in 0..1000 {
            k.update(0.01, 5100, Some(5.0), &reel);
            slowed |= k.shot().is_some_and(|s| s.slow);
        }
        assert!(slowed, "the last moment before the death is slowed");
        assert!(!k.active(), "it ends at the end of its clip");
    }

    #[test]
    fn a_short_respawn_wait_shortens_it_or_skips_it() {
        let reel = reel_to(5000);
        let mut k = Killcam::default();
        k.died(5000, 1, Some((2, "Ace".into())));
        k.update(1.0, 5100, Some(2.5), &reel);
        let shot = k.shot().expect("showing");
        // 2.3 s to fill at up to 2.5x: the most there is, 4 s before it.
        assert_eq!(shot.a.tick, 5000 - 400);
        // 1.3 s to fill: 2.65 s before it, played at 2.5x, and over in time.
        let mut k = Killcam::default();
        k.died(5000, 1, Some((2, "Ace".into())));
        k.update(1.0, 5100, Some(1.5), &reel);
        assert_eq!(k.shot().map(|s| s.a.tick), Some(5000 - 264));
        for _ in 0..130 {
            k.update(0.01, 5100, Some(1.0), &reel);
        }
        assert!(!k.active(), "done before the ship is back");
        let mut k = Killcam::default();
        k.died(5000, 1, Some((2, "Ace".into())));
        k.update(1.0, 5100, Some(0.5), &reel);
        assert!(!k.active(), "no time for one");
    }

    #[test]
    fn respawning_or_skipping_ends_it() {
        let reel = reel_to(5000);
        let mut k = Killcam::default();
        k.died(5000, 1, Some((2, "Ace".into())));
        k.update(1.0, 5100, Some(5.0), &reel);
        assert!(k.showing());
        k.update(0.01, 5101, None, &reel);
        assert!(!k.active());
        k.died(5000, 1, Some((2, "Ace".into())));
        k.update(1.0, 5100, Some(5.0), &reel);
        k.skip();
        assert!(!k.active());
    }

    #[test]
    fn no_killer_follows_your_own_ship() {
        let reel = reel_to(5000);
        let mut k = Killcam::default();
        k.died(5000, 1, Some((1, "Me".into())));
        k.update(1.0, 5100, Some(5.0), &reel);
        assert_eq!(k.shot().map(|s| s.follow), Some(1));
        assert_eq!(k.killer_name(), None);
        // A killer the film never saw (left the arena): yours as well.
        let mut k = Killcam::default();
        k.died(5000, 1, Some((77, "Gone".into())));
        k.update(1.0, 5100, Some(5.0), &reel);
        assert_eq!(k.shot().map(|s| s.follow), Some(1));
    }
}
