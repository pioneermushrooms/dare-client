//! The spectator's camera: free, on one player, or on wherever the action is.
//!
//! The game already has the free camera (the arrows) and following one player
//! (fire follows the stat box's selection). This adds the two things a spectator
//! or a replay viewer reaches for next: stepping through the players with one
//! key each way, and **auto**, which keeps the camera on the busiest ship (the
//! one with the most enemies and shots round it) and moves on only when another
//! is clearly busier, or the one it is on dies or leaves.

use oss_sim::Ship;

/// How the camera is being moved, for the line that says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// The arrows move it.
    #[default]
    Free,
    /// On one player, picked.
    Follow,
    /// On the busiest player, picked by [`Director`].
    Auto,
}

/// How far round a ship counts as its fight, in pixels.
const NEAR: f32 = 600.0;
/// How long auto stays on a ship before it may move on, in seconds.
const HOLD: f32 = 3.0;
/// How much busier another ship must be for auto to move to it.
const MARGIN: f32 = 1.5;
/// How often auto looks again, in seconds.
const LOOK_EVERY: f32 = 0.5;

/// Picks who the camera is on.
#[derive(Debug, Default)]
pub struct Director {
    pub mode: Mode,
    /// Seconds on the current ship.
    held: f32,
    /// Seconds since auto last looked.
    since_look: f32,
}

/// How busy the fight round `ship` is: enemies close by count most, the closer
/// the more; shots near it count a little; so does its bounty, to break ties
/// towards the player everyone is chasing.
pub fn busyness(ship: &Ship, ships: &[Ship], shots: impl Iterator<Item = (f32, f32)>) -> f32 {
    if !ship.is_alive() {
        return 0.0;
    }
    let (x, y) = ship.pos.to_f32();
    let near = |(ox, oy): (f32, f32)| {
        let d = ((ox - x).powi(2) + (oy - y).powi(2)).sqrt();
        (d < NEAR).then_some(1.0 - d / NEAR)
    };
    let enemies: f32 = ships
        .iter()
        .filter(|s| s.id != ship.id && s.freq != ship.freq && s.is_alive())
        .filter_map(|s| near(s.pos.to_f32()))
        .map(|w| 1.0 + 2.0 * w)
        .sum();
    let fire: f32 = shots.filter_map(near).map(|w| 0.15 * w).sum();
    enemies + fire.min(3.0) + (ship.bounty as f32 / 200.0).min(1.0)
}

impl Director {
    /// The next (or with `back`, the previous) player after `current` among
    /// `ids` (the players in a ship, in the stat box's order), round the end.
    pub fn step(ids: &[u16], current: Option<u16>, back: bool) -> Option<u16> {
        if ids.is_empty() {
            return None;
        }
        let at = current.and_then(|c| ids.iter().position(|&i| i == c));
        let n = ids.len();
        let i = match (at, back) {
            (None, false) => 0,
            (None, true) => n - 1,
            (Some(i), false) => (i + 1) % n,
            (Some(i), true) => (i + n - 1) % n,
        };
        Some(ids[i])
    }

    /// In auto: who to be on now, given who the camera is on and everyone in
    /// play (`ships`, with `shots` the positions of everything in flight). `None`
    /// leaves the camera where it is.
    pub fn auto_pick(
        &mut self,
        dt: f32,
        current: Option<u16>,
        ships: &[Ship],
        shots: &[(f32, f32)],
        skip: u16,
    ) -> Option<u16> {
        self.held += dt;
        self.since_look += dt;
        if self.mode != Mode::Auto {
            return None;
        }
        let on = current.and_then(|id| ships.iter().find(|s| s.id == id && s.is_alive()));
        if on.is_some() && self.since_look < LOOK_EVERY {
            return None;
        }
        self.since_look = 0.0;
        let score = |s: &Ship| busyness(s, ships, shots.iter().copied());
        let best = ships
            .iter()
            .filter(|s| s.id != skip && s.is_alive())
            .map(|s| (s.id, score(s)))
            .max_by(|a, b| a.1.total_cmp(&b.1))?;
        let pick = match on {
            // Lost them: straight to the best there is.
            None => Some(best.0),
            Some(s) if best.0 == s.id => None,
            Some(s) => {
                let now = score(s);
                (self.held >= HOLD && best.1 > now * MARGIN + 0.5).then_some(best.0)
            }
        };
        if pick.is_some() {
            self.held = 0.0;
        }
        pick
    }

    /// The camera moved to another ship by the player's hand.
    pub fn picked(&mut self) {
        self.held = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::super::film::tests::world;
    use super::*;
    use oss_sim::Pos;

    #[test]
    fn steps_round_the_players_both_ways() {
        let ids = [3, 5, 9];
        assert_eq!(Director::step(&ids, None, false), Some(3));
        assert_eq!(Director::step(&ids, None, true), Some(9));
        assert_eq!(Director::step(&ids, Some(5), false), Some(9));
        assert_eq!(Director::step(&ids, Some(9), false), Some(3));
        assert_eq!(Director::step(&ids, Some(3), true), Some(9));
        // Following someone who has gone: from the start.
        assert_eq!(Director::step(&ids, Some(4), false), Some(3));
        assert_eq!(Director::step(&[], Some(4), false), None);
    }

    #[test]
    fn auto_goes_to_the_fight_and_stays_a_while() {
        let mut w = world(); // ship 1 on freq 0, ship 2 on freq 1
        w.add_remote_ship(3, 0, 0);
        w.add_remote_ship(4, 0, 2);
        w.ships[0].pos = Pos::from_pixels(1000, 1000);
        w.ships[1].pos = Pos::from_pixels(1100, 1000); // 1 and 2 fighting
        w.ships[2].pos = Pos::from_pixels(8000, 8000); // 3 alone
        w.ships[3].pos = Pos::from_pixels(9000, 2000); // 4 alone
        for s in &mut w.ships {
            s.state = oss_sim::ShipState::Alive;
        }
        let mut d = Director {
            mode: Mode::Auto,
            ..Default::default()
        };
        let pick = d.auto_pick(0.0, None, &w.ships, &[], 0);
        assert!(matches!(pick, Some(1 | 2)), "{pick:?}");
        let on = pick;
        // A fight starts by 3 and 4, a busier one, but auto holds for a while.
        w.ships[3].pos = Pos::from_pixels(8050, 8000);
        w.ships[1].pos = Pos::from_pixels(1500, 1000);
        let shots = vec![(8020.0, 8000.0); 20];
        assert_eq!(d.auto_pick(1.0, on, &w.ships, &shots, 0), None);
        let moved = d.auto_pick(3.0, on, &w.ships, &shots, 0);
        assert!(matches!(moved, Some(3 | 4)), "{moved:?}");
        // Free: auto does nothing.
        d.mode = Mode::Free;
        assert_eq!(d.auto_pick(10.0, None, &w.ships, &shots, 0), None);
    }

    #[test]
    fn a_dead_ship_is_not_busy() {
        let mut w = world();
        w.ships[0].state = oss_sim::ShipState::Dead { respawn_tick: 0 };
        assert_eq!(busyness(&w.ships[0], &w.ships, std::iter::empty()), 0.0);
    }
}
