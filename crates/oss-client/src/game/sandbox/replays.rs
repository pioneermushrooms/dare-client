//! The game screen's side of [`crate::game::replays`]: where the film is taken,
//! a death starts the killcam, the watching keys are read, a replay's clock is
//! driven and the film is drawn. Kept here, rather than spread through the
//! screen, so the screen itself only calls in at a handful of points.

use oss_sim::{Event, ShipState};
use web_time::{Duration, Instant};

use super::Sandbox;
use crate::game::input::Action;
use crate::game::replays::director::{Director, Mode};
use crate::game::replays::film::{Frame, Scene};
use crate::game::replays::save;
use crate::game::replays::transport::{self, Plan, SEEK_BUDGET, STEP};
use crate::game::view::{Canvas, color};
use crate::gfx::Renderer;

impl Sandbox {
    /// After every tick: a frame of film, and a look for your own death.
    pub(super) fn watch_tick(&mut self, events: &[Event]) {
        // A replay is a film already; the reel is the live game's.
        if self.is_replay() {
            return;
        }
        self.replays.reel.capture(&Scene {
            world: &self.world,
            clock: self.clock,
            effects: &self.effects,
            balls: &self.balls,
            flags: &self.flags,
        });
        for e in events {
            if let Event::ShipKilled { ship, killer, .. } = e
                && *ship == self.me_id
                && self.replays.killcam_allowed()
            {
                let killer =
                    (*killer != self.me_id).then(|| (*killer, self.player_name(*killer as i16)));
                self.replays
                    .killcam
                    .died(self.world.tick, self.me_id, killer);
            }
        }
    }

    /// Once a frame, with the frame's real time: the killcam and auto camera
    /// move on.
    pub(super) fn watch_frame(&mut self, dt: f32) {
        let respawn_in = match self.me().state {
            ShipState::Dead { respawn_tick } if !self.spectating => {
                Some(respawn_tick.wrapping_sub(self.world.tick) as i32 as f32 / 100.0)
            }
            _ => None,
        };
        self.replays
            .killcam
            .update(dt, self.world.tick, respawn_in, &self.replays.reel);
        if !self.spectating {
            return;
        }
        let director = &mut self.replays.director;
        if director.mode != Mode::Auto {
            director.mode = if self.spec_follow.is_some() {
                Mode::Follow
            } else if self.replays.policy.free_camera {
                Mode::Free
            } else {
                // Not allowed to look round freely here: the camera is on the
                // players, whoever is busiest.
                Mode::Auto
            };
        }
        let shots: Vec<(f32, f32)> = self
            .world
            .projectiles
            .iter()
            .map(|p| p.pos.to_f32())
            .collect();
        let pick = self.replays.director.auto_pick(
            dt,
            self.spec_follow,
            &self.world.ships,
            &shots,
            self.me_id,
        );
        if pick.is_some() {
            self.follow(pick);
        }
    }

    /// Whether a [contextual](Action::contextual) action is in use now, so its
    /// key is the game's rather than the chat line's.
    pub(super) fn action_live(&self, a: Action) -> bool {
        match a {
            Action::SpecNext | Action::SpecPrev | Action::SpecAuto => self.spectating,
            _ => self.is_replay(),
        }
    }

    /// Whether the spectator camera may be moved by hand here.
    pub(super) fn free_camera_allowed(&self) -> bool {
        self.replays.policy.free_camera
    }

    /// Keys first in line: while the killcam is up (or about to be), Esc and
    /// fire end it and do nothing else.
    pub(super) fn killcam_keys(&mut self, edges: &mut Vec<Action>) {
        if !self.replays.killcam.active() {
            return;
        }
        let skip = |a: &Action| matches!(a, Action::Menu | Action::Gun | Action::Bomb);
        if edges.iter().any(skip) {
            self.replays.killcam.skip();
            edges.retain(|a| !skip(a));
        }
    }

    /// The watching keys: save, the spectator camera's, and a replay's controls.
    pub(super) fn watch_keys(&mut self, edges: &[Action], shift: bool) {
        for e in edges {
            match e {
                Action::SaveReplay => self.save_replay(),
                Action::SpecNext | Action::SpecPrev if self.spectating => {
                    let ids = self.followable();
                    let next = Director::step(&ids, self.spec_follow, *e == Action::SpecPrev);
                    if next.is_some() {
                        self.replays.director.mode = Mode::Follow;
                        self.replays.director.picked();
                        self.follow(next);
                    }
                }
                Action::SpecAuto if self.spectating => {
                    let d = &mut self.replays.director;
                    if d.mode == Mode::Auto && self.replays.policy.free_camera {
                        d.mode = Mode::Free;
                        self.message("Camera: free (arrows move it).", color::GREEN);
                    } else if d.mode == Mode::Auto {
                        self.message("This arena keeps spectators on the players.", color::YELLOW);
                    } else {
                        d.mode = Mode::Auto;
                        self.message("Camera: auto, on the busiest fight.", color::GREEN);
                    }
                }
                _ => {}
            }
        }
        if !self.is_replay() {
            return;
        }
        let Some((at, length)) = self.net.as_ref().and_then(|n| n.replay_time()) else {
            return;
        };
        let t = &mut self.replays.transport;
        let step: i64 = if shift { 30_000 } else { 5_000 };
        for e in edges {
            match e {
                Action::ReplayPause => t.toggle_pause(),
                Action::ReplayFaster => t.change_speed(true),
                Action::ReplaySlower => t.change_speed(false),
                Action::ReplayBack => t.seek_by(at, -step, length),
                Action::ReplayForward => t.seek_by(at, step, length),
                _ => {}
            }
        }
    }

    /// Players the camera can be put on, in name order.
    fn followable(&self) -> Vec<u16> {
        let mut ids: Vec<(String, u16)> = self
            .world
            .ships
            .iter()
            .filter(|s| s.id != self.me_id)
            .map(|s| (self.player_name(s.id as i16).to_lowercase(), s.id))
            .collect();
        ids.sort();
        ids.into_iter().map(|(_, id)| id).collect()
    }

    /// The save key: the tape's last few minutes, to a file.
    fn save_replay(&mut self) {
        if self.is_replay() {
            self.message("This is a replay already.", color::YELLOW);
            return;
        }
        if !self.replays.policy.save {
            self.message("This arena doesn't allow saving replays.", color::YELLOW);
            return;
        }
        let Some(tape) = self.net.as_ref().and_then(|n| n.tape()) else {
            self.message("There is nothing to save offline.", color::YELLOW);
            return;
        };
        let held = tape.held_ms();
        let bytes = tape.save();
        match save::save(&bytes) {
            Ok(place) => self.message(
                format!(
                    "Saved the last {} ({} KB) to {place}",
                    transport::clock(held),
                    bytes.len().div_ceil(1024)
                ),
                color::GREEN,
            ),
            Err(e) => self.message(format!("Couldn't save the replay: {e}"), color::RED),
        }
    }

    /// Playing a replay back: how this frame's `dt` of real time is spent, as
    /// the controls say. `run` runs the game for a piece of game time. Returns
    /// the game time that passed, for the screen's clock.
    pub(super) fn run_replay(
        &mut self,
        dt: Duration,
        mut run: impl FnMut(&mut Self, Duration),
    ) -> Duration {
        let Some((at, _)) = self.net.as_ref().and_then(|n| n.replay_time()) else {
            run(self, dt);
            return dt;
        };
        let mut step = |s: &mut Self, d: Duration| {
            if let Some(n) = s.net.as_mut() {
                n.advance_replay(d);
            }
            run(s, d);
        };
        match self.replays.transport.plan(dt, at) {
            Plan::Run(total) => {
                let mut left = total;
                loop {
                    let d = left.min(STEP);
                    step(self, d);
                    left -= d;
                    if left.is_zero() {
                        break;
                    }
                }
                total
            }
            Plan::Rewind => {
                self.rewind_replay();
                step(self, Duration::ZERO);
                Duration::ZERO
            }
            Plan::SeekTo(to) => {
                // Quietly: a minute's sounds in a frame is nobody's idea of fun.
                let audio = self.audio.take();
                let started = Instant::now();
                let mut ran = Duration::ZERO;
                loop {
                    let at = self
                        .net
                        .as_ref()
                        .and_then(|n| n.replay_time())
                        .map_or(to, |t| t.0);
                    if at >= to || started.elapsed() >= SEEK_BUDGET {
                        break;
                    }
                    let d = Duration::from_millis(u64::from(to - at)).min(STEP);
                    step(self, d);
                    ran += d;
                }
                self.audio = audio;
                ran
            }
        }
    }

    /// Starts the replay again from its first record. Whoever the camera was on
    /// is looked for again once they are back in the arena.
    fn rewind_replay(&mut self) {
        let following = self
            .spec_follow
            .map(|id| self.player_name(id as i16))
            .filter(|n| !n.is_empty());
        let Some(net) = self.net.as_mut() else { return };
        net.rewind_replay();
        if following.is_some() {
            net.follow = following;
        }
        self.chat.clear_log();
        self.effects.clear();
        self.replays.reel.clear();
    }

    /// While the killcam shows, swaps its frame into the world for drawing and
    /// returns the camera and the interpolation to draw it with. Call
    /// [`Sandbox::film_out`] after drawing, which swaps the live game back.
    pub(super) fn film_in(&mut self) -> Option<((f32, f32), f32)> {
        let mut frame = std::mem::take(&mut self.replays.scratch);
        let Some(shot) = self.replays.killcam.shot() else {
            self.replays.scratch = frame;
            return None;
        };
        let (alpha, follow) = (shot.alpha, shot.follow);
        Frame::between(shot.a, shot.b, alpha, &mut frame);
        self.replays.scratch = frame;
        self.swap_film();
        let cam = self
            .world
            .ships
            .iter()
            .find(|s| s.id == follow)
            .map(|s| crate::game::view::lerp_pos(s.prev_drawn(), s.drawn(), alpha))
            .unwrap_or(self.spec_cam);
        Some((cam, alpha))
    }

    /// Puts the live game back after [`Sandbox::film_in`].
    pub(super) fn film_out(&mut self) {
        self.swap_film();
    }

    /// Swaps the film frame and the live picture (its own inverse).
    fn swap_film(&mut self) {
        let f = &mut self.replays.scratch;
        std::mem::swap(&mut self.world.ships, &mut f.ships);
        std::mem::swap(&mut self.world.projectiles, &mut f.projectiles);
        std::mem::swap(&mut self.effects, &mut f.effects);
        std::mem::swap(&mut self.balls, &mut f.balls);
        std::mem::swap(&mut self.flags, &mut f.flags);
        std::mem::swap(&mut self.clock, &mut f.clock);
        std::mem::swap(&mut self.world.tick, &mut f.tick);
    }

    /// Over everything: the killcam's banner, the replay's controls, and which
    /// way the spectator camera is moving.
    pub(super) fn draw_watching(&mut self, ui: &Canvas, r: &mut Renderer) {
        self.replays.timeline = None;
        if let Some(shot) = self.replays.killcam.shot() {
            let (w, h) = (ui.view_w, ui.view_h);
            // Letterbox bars say "this is not live" at a glance.
            ui.rect(r, 0.0, 0.0, w, 22.0, [0.0, 0.0, 0.0, 0.6]);
            ui.rect(r, 0.0, h - 22.0, w, 22.0, [0.0, 0.0, 0.0, 0.6]);
            let who = match self.replays.killcam.killer_name() {
                Some(name) => format!("KILLCAM - killed by {name}"),
                None => "KILLCAM".to_string(),
            };
            ui.text_center(r, w / 2.0, 5.0, color::RED, &who);
            if shot.slow {
                ui.text_right(r, w - 8.0, 5.0, color::YELLOW, "SLOW");
            }
            ui.rect(
                r,
                0.0,
                h - 22.0,
                w * shot.progress,
                2.0,
                [0.9, 0.2, 0.2, 0.9],
            );
            ui.text_center(r, w / 2.0, h - 16.0, color::WHITE, "Esc or fire to skip");
            return;
        }
        if self.is_replay() {
            self.draw_timeline(ui, r);
        } else if self.spectating && !self.menu {
            let line = self.camera_line(true);
            ui.text_center(r, ui.view_w / 2.0, ui.view_h - 14.0, color::GREEN, &line);
        }
    }

    /// What the spectator camera is doing, in a line.
    fn camera_line(&self, keys: bool) -> String {
        let name = self
            .spec_follow
            .map(|id| self.player_name(id as i16))
            .unwrap_or_default();
        let (mode, hint) = match self.replays.director.mode {
            Mode::Free => (
                "Free camera".to_string(),
                "arrows move, [ ] players, \\ auto",
            ),
            Mode::Follow => (
                format!("Following {name}"),
                "[ ] players, \\ auto, arrows free",
            ),
            Mode::Auto if name.is_empty() => ("Auto camera".to_string(), "\\ free, [ ] players"),
            Mode::Auto => (format!("Auto: {name}"), "\\ free, [ ] players"),
        };
        if keys {
            format!("{mode}  ({hint})")
        } else {
            mode
        }
    }

    /// The replay's bar: where it is, its speed, who the camera is on, and the
    /// keys. Clicking on the bar seeks there ([`Sandbox::timeline_click`]).
    fn draw_timeline(&mut self, ui: &Canvas, r: &mut Renderer) {
        let Some((at, length)) = self.net.as_ref().and_then(|n| n.replay_time()) else {
            return;
        };
        let t = &self.replays.transport;
        let shown = t.seeking().unwrap_or(at).min(length);
        let (w, h) = (ui.view_w, ui.view_h);
        let bar_w = (w * 0.6).clamp(160.0, 640.0);
        let x = ((w - bar_w) / 2.0).floor();
        let y = h - 30.0;
        // Continuum's own box, solid, so the chat under it does not show through.
        ui.panel(r, x - 6.0, y - 16.0, bar_w + 12.0, 40.0);
        let state = if t.seeking().is_some() {
            "Seeking".to_string()
        } else if t.paused {
            "Paused".to_string()
        } else {
            format!("Playing {}", transport::speed_text(t.speed()))
        };
        let left = format!(
            "{state}  {} / {}",
            transport::clock(shown),
            transport::clock(length)
        );
        ui.text(r, x, y - 13.0, color::WHITE, &left);
        ui.text_right(
            r,
            x + bar_w,
            y - 13.0,
            color::GREEN,
            &self.camera_line(false),
        );
        ui.rect(r, x, y + 1.0, bar_w, 4.0, [0.3, 0.3, 0.3, 0.9]);
        let done = if length == 0 {
            1.0
        } else {
            shown as f32 / length as f32
        };
        ui.rect(r, x, y + 1.0, bar_w * done, 4.0, [0.3, 0.9, 0.3, 1.0]);
        ui.rect(
            r,
            x + bar_w * done - 1.0,
            y - 1.0,
            3.0,
            8.0,
            [1.0, 1.0, 1.0, 1.0],
        );
        ui.text(
            r,
            x,
            y + 9.0,
            color::BLUE,
            "Space pause  - = speed  , . seek  [ ] players  \\ auto",
        );
        self.replays.timeline = Some((x, y - 2.0, bar_w, 10.0, length));
    }

    /// A click on the replay's bar seeks to that point. True when it was one.
    pub(super) fn timeline_click(&mut self, x: f32, y: f32) -> bool {
        let Some((bx, by, bw, bh, length)) = self.replays.timeline else {
            return false;
        };
        if !(bx..=bx + bw).contains(&x) || !(by - 4.0..=by + bh + 4.0).contains(&y) {
            return false;
        }
        let Some((at, _)) = self.net.as_ref().and_then(|n| n.replay_time()) else {
            return false;
        };
        let to = ((x - bx) / bw).clamp(0.0, 1.0) * length as f32;
        self.replays.transport.seek(at, to as u32, length);
        true
    }

    /// The player's settings for watching.
    pub(super) fn apply_watch_settings(&mut self, killcam: bool, keep_minutes: u32) {
        self.replays.killcam_wanted = killcam;
        if let Some(tape) = self.net.as_ref().and_then(|n| n.tape()) {
            tape.set_keep_ms(keep_minutes.clamp(1, 60) * 60_000);
        }
    }
}
