//! The offline training on this screen: browser play's tutorial (and the
//! desktop's `--tutorial`), played with no zone. [`OfflineTutorial`] runs the
//! script and the cast; this is where its words reach the page, the chat and
//! the HUD, where the player's own doings reach it, and where its flag and ball
//! are kept, as a zone would keep them.

use web_time::Duration;

use oss_assets::AssetDirs;
use oss_session::chat_type;

use super::Sandbox;
use crate::audio::Audio;
use crate::game::balls::{BallAction, BallRules};
use crate::game::offline_tutorial::{
    Command, FlagState, OfflineTutorial, Out, TrainingWorld, TutorialFiles,
};
use crate::game::tutorial::{self, HudPart};
use crate::game::tutorial_script::for_keys;
use crate::game::view::color;
use crate::gfx::Renderer;

/// The player's ship id in the training.
const ME: u16 = 0;

/// The world, map objects and tileset the training is played on.
fn training_parts(files: &TutorialFiles) -> Result<TrainingWorld, String> {
    crate::game::offline_tutorial::training_world(files, ME, super::time_seed())
}

impl Sandbox {
    /// Offline training: the training map and settings from `files`, the
    /// script's run started at once, and no zone.
    pub fn new_tutorial(
        renderer: &mut Renderer,
        dir: &AssetDirs,
        files: &TutorialFiles,
        scale: u32,
        audio: Option<Audio>,
    ) -> Result<Self, String> {
        let (world, objects, tileset) = training_parts(files)?;
        let mut s = Self::build(
            renderer,
            dir,
            tileset.as_deref(),
            world,
            objects,
            ME,
            scale,
            audio,
            None,
        )?;
        s.begin_training(files);
        Ok(s)
    }

    /// The training's screen with no GPU, art or sound: for tests.
    #[cfg(test)]
    pub(crate) fn tutorial_for_test(files: &TutorialFiles) -> Self {
        let (world, objects, tileset) = training_parts(files).expect("the training files");
        let art = crate::game::art::Art::default();
        let atlas = crate::gfx::TextureId::for_test(0);
        let mut s = Self::assemble(
            (art, atlas, 0),
            &AssetDirs::from_roots(Vec::new()),
            tileset.as_deref(),
            world,
            objects,
            ME,
            1,
            None,
            None,
        );
        s.begin_training(files);
        s
    }

    fn begin_training(&mut self, files: &TutorialFiles) {
        self.local_settings = Some(files.settings.clone());
        self.ball_rules = BallRules::from_arena(&self.world.settings);
        self.ball_spawn = files.ball_spawn;
        self.last_ship = 0;
        self.place_ball();
        let mut training = Box::new(OfflineTutorial::new(files, ME));
        let now = self.training_now();
        training.start(&mut self.world, now);
        self.training = Some(training);
        self.training_outs();
        log::info!("offline training started");
    }

    /// Whether this screen is the offline training.
    pub(crate) fn in_training(&self) -> bool {
        self.training.is_some()
    }

    /// The training's clock: the screen's own.
    fn training_now(&self) -> Duration {
        Duration::from_secs_f32(self.clock.max(0.0))
    }

    /// Whether a part of the HUD is drawn: always, except in the training,
    /// where a part shows only once a step has revealed it.
    pub(crate) fn hud_shows(&self, part: HudPart) -> bool {
        self.training.as_ref().is_none_or(|t| t.shows(part))
    }

    /// One of the page's buttons, or the typed command for it, for the training.
    pub(crate) fn training_command(&mut self, cmd: Command) {
        let now = self.training_now();
        let Some(t) = self.training.as_mut() else {
            return;
        };
        t.command(cmd, &mut self.world, now);
        if cmd == Command::Again {
            // the HUD is bare again, the flag and ball back where they start
            self.reveals.clear();
            self.spectating = false;
            self.last_ship = 0;
            self.place_ball();
        }
        self.training_outs();
        // With no page to connect from, the desktop goes back to its start-up screen.
        if matches!(cmd, Command::Fly | Command::Leave) && cfg!(not(target_arch = "wasm32")) {
            self.leave = true;
        }
    }

    /// A line the player typed, in the training: its commands (`?skip`,
    /// `?leave`, `?tutorial`), else public chat said to the training's bots.
    /// False when the line is not the training's.
    pub(super) fn training_line(&mut self, line: &str) -> bool {
        if self.training.is_none() {
            return false;
        }
        if let Some(cmd) = Command::from_line(line).filter(|_| line.starts_with('?')) {
            self.training_command(cmd);
            return true;
        }
        // Public chat: anything that isn't a command, a private, team or freq line.
        if line.starts_with(['?', ':', ';', '\'', '"', '/', '=']) {
            return false;
        }
        self.chat_message(chat_type::PUBLIC, Some("You".into()), line.to_string());
        let now = self.training_now();
        if let Some(t) = self.training.as_mut() {
            t.said_public(&mut self.world, now);
        }
        self.training_outs();
        true
    }

    /// The bots' keys for this tick, in `inputs` (indexed as the world's ships).
    pub(super) fn training_inputs(&mut self, inputs: &mut [oss_sim::ShipInput]) {
        if let Some(t) = self.training.as_mut() {
            t.bot_inputs(&self.world, inputs);
        }
    }

    /// What a tick of the world did, for the training.
    pub(super) fn training_tick(&mut self, events: &[oss_sim::Event]) {
        let now = self.training_now();
        if let Some(t) = self.training.as_mut() {
            t.after_tick(&mut self.world, events, now);
            self.training_outs();
        }
    }

    /// Once a frame: the training's clock, and its flag on the map.
    pub(super) fn training_frame(&mut self) {
        let now = self.training_now();
        if let Some(t) = self.training.as_mut() {
            t.frame(&mut self.world, now);
            self.training_outs();
            self.sync_flag();
        }
    }

    /// The player changed ship (`old` to `new`, 0-7) in the training.
    pub(super) fn training_ship_changed(&mut self, old: u8, new: u8) {
        let now = self.training_now();
        if let Some(t) = self.training.as_mut() {
            t.ship_changed(&mut self.world, old, new, now);
            self.training_outs();
        }
    }

    /// Whether the training lets the player fly ship `kind` (8 spectates).
    pub(super) fn training_allows_ship(&self, kind: u8) -> bool {
        self.training
            .as_ref()
            .is_none_or(|t| !t.active() || t.may_fly(kind))
    }

    /// Hands on what the training said: hints to the page and the HUD, the
    /// mentor's and the bots' lines to the chat, prizes and warps to the
    /// sounds and notices.
    pub(super) fn training_outs(&mut self) {
        let Some(t) = self.training.as_mut() else {
            return;
        };
        let outs = t.take_out();
        let mentor = t.mentor_name().to_string();
        for out in outs {
            match out {
                Out::Hint(line) => self.tutorial_hint(&line),
                Out::Mentor(text) => {
                    let text = for_keys(&text, tutorial::key_for);
                    self.chat_message(chat_type::ARENA, None, format!("{mentor}: {text}"));
                }
                Out::BotChat { name, text } => {
                    self.chat_message(chat_type::PUBLIC, Some(name), text)
                }
                Out::Events(events) => self.handle_events(&events),
            }
        }
    }

    /// Shows the training's flag where it is (gone from the map while carried).
    fn sync_flag(&mut self) {
        let Some(flag) = self.training.as_ref().map(|t| t.flag()) else {
            return;
        };
        if self.shown_flag == Some(flag) {
            return;
        }
        self.shown_flag = Some(flag);
        match flag {
            FlagState::At(at) => {
                self.flags
                    .location(0, at.x as u16, at.y as u16, crate::game::flags::NEUTRAL)
            }
            FlagState::Carried => {
                self.flags
                    .location(0, 0xFFFF, 0xFFFF, crate::game::flags::NEUTRAL)
            }
        }
    }

    /// Whether the training's player carries its flag.
    pub(super) fn training_carries_flag(&self) -> bool {
        self.training
            .as_ref()
            .is_some_and(|t| t.flag() == FlagState::Carried)
    }

    /// The training's ball at its spawn, lying free.
    fn place_ball(&mut self) {
        let Some(at) = self.ball_spawn else { return };
        self.report_ball(at.x * 16 + 8, at.y * 16 + 8, (0, 0), -1);
    }

    /// What the player's ship did with the ball, answered here as a zone would:
    /// a pickup is granted, a shot flies from where it was fired, and a goal
    /// counts for the training and sends the ball back to its spawn.
    pub(super) fn serve_ball(&mut self, actions: Vec<BallAction>) {
        for a in actions {
            match a {
                BallAction::Pickup { id, .. } => {
                    let p = self.me().pos.pixels();
                    self.report_ball_as(id, p.x, p.y, (0, 0), ME as i16, 0);
                }
                BallAction::Fire { id, pos, vel } => {
                    let time = self.world.tick.max(1);
                    let (x, y) = (i32::from(pos.0), i32::from(pos.1));
                    self.report_ball_as(id, x, y, (vel.0, vel.1), ME as i16, time);
                }
                BallAction::Goal { .. } => {
                    let now = self.training_now();
                    if let Some(t) = self.training.as_mut() {
                        t.scored_goal(&mut self.world, now);
                    }
                    self.training_outs();
                    self.message("Goal!", color::GREEN);
                    self.place_ball();
                }
            }
        }
    }

    fn report_ball(&mut self, x: i32, y: i32, vel: (i16, i16), pid: i16) {
        let time = self.world.tick.max(1);
        self.report_ball_as(0, x, y, vel, pid, time);
    }

    fn report_ball_as(&mut self, id: u8, x: i32, y: i32, vel: (i16, i16), pid: i16, time: u32) {
        let p = oss_session::BallPosition {
            ball_id: id,
            x: x.clamp(0, i16::MAX as i32) as i16,
            y: y.clamp(0, i16::MAX as i32) as i16,
            x_speed: vel.0,
            y_speed: vel.1,
            pid,
            time,
        };
        let me = self.ball_player();
        let now = self.world.tick;
        let own = (self.me().freq, self.me().kind);
        let Self {
            balls,
            ball_rules,
            world,
            ..
        } = self;
        let carrier = |who: i16| (who == ME as i16).then_some(own);
        let solid = |x: i32, y: i32, f: u16| world.solid_for(x, y, f);
        balls.report(&p, now, &me, ball_rules, carrier, &solid);
    }

    /// The name a training bot's ship goes by.
    pub(super) fn training_bot_name(&self, id: u16) -> Option<&str> {
        self.training.as_ref()?.bot_name(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::offline_tutorial::tests::files;

    fn seen(s: &Sandbox, line: &str) -> bool {
        s.hints_seen.iter().any(|h| h == line)
    }

    #[test]
    fn the_training_screen_has_no_zone_and_makes_no_connection() {
        let files = files();
        let mut s = Sandbox::tutorial_for_test(&files);
        assert!(s.net.is_none(), "no session");
        assert!(!s.online());
        assert!(s.in_training());
        assert!(seen(&s, "~tut~ steps 1 20 CONTROLS"), "{:?}", s.hints_seen);
        let first = &files.script.steps[0].lines[0].text;
        assert!(seen(&s, &format!("~tut~ say 1/20 {first}")));
        // the mentor's chat copy, with the player's keys
        assert!(!s.chat.lines(200, 50).is_empty());
        // the page's buttons and the typed commands are the training's
        s.training_command(Command::Skip);
        assert!(seen(&s, "~tut~ steps 2 20 CONTROLS"));
        assert!(s.training_line("?skip"));
        assert!(seen(&s, "~tut~ steps 3 20 CONTROLS"));
        assert!(s.net.is_none());
        s.training_command(Command::Fly);
        assert_eq!(
            s.hints_seen.last().map(String::as_str),
            Some("~tut~ end list")
        );
        assert!(s.net.is_none(), "Fly leaves the connecting to the page");
        assert!(!s.online());
    }

    #[test]
    fn the_hud_is_bare_until_the_training_reveals_it() {
        let files = files();
        let mut s = Sandbox::tutorial_for_test(&files);
        for part in [
            HudPart::Radar,
            HudPart::Energy,
            HudPart::Statbox,
            HudPart::Items,
            HudPart::Chat,
        ] {
            assert!(!s.hud_shows(part), "{part:?}");
        }
        // energy is the fourth step
        for _ in 0..3 {
            s.training_command(Command::Skip);
        }
        assert!(s.hud_shows(HudPart::Energy));
        assert!(!s.hud_shows(HudPart::Radar));
        // with the glow
        assert!(s.reveals.iter().any(|(p, _)| *p == HudPart::Energy));
    }

    #[test]
    fn the_training_ball_scores_and_comes_back() {
        let files = files();
        let mut s = Sandbox::tutorial_for_test(&files);
        let ball = files
            .script
            .steps
            .iter()
            .position(|st| st.id == "ball")
            .unwrap();
        for _ in 0..ball {
            s.training_command(Command::Skip);
        }
        assert!(s.balls.balls[0].is_some(), "the ball at its spawn");
        s.serve_ball(vec![BallAction::Pickup { id: 0, time: 0 }]);
        assert_eq!(s.balls.carrying(), Some(0));
        s.serve_ball(vec![BallAction::Goal { id: 0, x: 0, y: 0 }]);
        assert!(
            seen(&s, "~tut~ steps 20 20 OBJECTIVES"),
            "the goal moved the step on"
        );
        let (x, y) = s.balls.balls[0].as_ref().unwrap().pixels();
        assert_eq!((x / 16, y / 16), (560, 585), "back at its spawn");
    }

    /// Puts the player's ship at tile `at`, standing still.
    fn put_me(s: &mut Sandbox, at: (i32, i32)) {
        let i = s.world.ship_index(ME).unwrap();
        let ship = &mut s.world.ships[i];
        ship.pos = oss_sim::Pos::from_pixels(at.0 * 16 + 8, at.1 * 16 + 8);
        ship.prev_pos = ship.pos;
        ship.vel = Default::default();
    }

    #[test]
    fn a_flag_carrier_picks_up_the_ball_long_after_it_was_placed() {
        let files = files();
        let mut s = Sandbox::tutorial_for_test(&files);
        let ball = files
            .script
            .steps
            .iter()
            .position(|st| st.id == "ball")
            .unwrap();
        for _ in 0..ball {
            s.training_command(Command::Skip);
        }
        // the ball has lain at its spawn for minutes: far past Soccer:BallBlankDelay
        s.world.tick += 60 * 100;
        // the player takes the flag on the way
        let flag = files.flag_spawn.unwrap();
        put_me(&mut s, (flag.x, flag.y));
        s.training_tick(&[]);
        assert!(s.training_carries_flag(), "the flag is carried");
        let spot = files.ball_spawn.unwrap();
        put_me(&mut s, (spot.x, spot.y));
        for _ in 0..10 {
            s.world.tick += 1;
            s.step_balls();
        }
        assert_eq!(s.balls.carrying(), Some(0), "the flag carrier has the ball");
    }

    #[test]
    fn typed_public_chat_counts_and_private_lines_do_not() {
        let files = files();
        let mut s = Sandbox::tutorial_for_test(&files);
        let chat = files
            .script
            .steps
            .iter()
            .position(|st| st.id == "chat")
            .unwrap();
        for _ in 0..chat {
            s.training_command(Command::Skip);
        }
        assert!(!s.training_line(":Wingmate:psst"));
        assert!(s.training_line("hi there"));
        assert!(seen(&s, &format!("~tut~ steps {} 20 OBJECTIVES", chat + 2)));
    }
}
