//! The tutorial played offline: the browser's training run, with no zone.
//!
//! The same script as the zone's (`tutorial/script.json`), walked by the same
//! step machine ([`TutorialRun`]), on the training map with the training
//! arena's settings. The zone's part is played here instead: the target, the
//! swarm and the teammate are local ships flown by the bots' own brain
//! ([`oss_brain::Brain`]), and what the zone's driver does round the step
//! machine is done the same way (dare-zone `ArenaOwnership.Tutorial.cs`):
//!
//! - mentor lines show one every [`LINE_PACE`]; no Tick reaches the run while
//!   lines are still queued; a Skip drops the queue, so the next step starts at
//!   once, while a step finished by playing keeps it;
//! - while a step has the engines off the shutdown is given again on every tick,
//!   and Super again every [`SUPER_RENEW`] during the fight's steps that have it;
//! - a death respawns at the `safe` spot with the death line, the act's prizes
//!   again and the objective and waypoint again; the shutdown stays off for the
//!   rest of the act;
//! - a killed bot is gone for the rest of the act;
//! - the flag sits at its spawn, is picked up by flying over it, is carried until
//!   the flag-home step is over and then goes back to its spawn;
//! - when the engines die the player is stopped (from the doorway, just inside
//!   it) and the script's `doorWall` is bricked on freq 1, a row every
//!   [`DOOR_RENEW`], until the fight ends or the player respawns;
//! - the end step's countdown starts once its last line has been shown and had
//!   its [`LINE_PACE`]; it ends the run, and the page shows its end card; a Skip
//!   of the end step shows the card at once, dropping the lines and countdown.
//!
//! What the page shows goes out as hint lines, in the zone's wire format
//! ([`super::tutorial`]), plus the offline ones: `steps <n> <of> <act title>`,
//! `keys [<action>...]` (bare to clear the strip) and `finished`. Nothing here
//! opens a connection: [`Command::Fly`] and [`Command::Leave`] end the run with
//! `end list` or `end none`, and the page connects from there.

use std::collections::{HashSet, VecDeque};
use std::time::Duration;

use oss_brain::{Brain, Flight, Nav};
use oss_proto::ClientSettings;
use oss_sim::{ArenaSettings, Event, MapObject, Pos, Prize, ShipInput, TileMap, World};

use super::tutorial::PREFIX;
use super::tutorial_run::{TutorialEffect, TutorialEvent, TutorialRun};
use super::tutorial_script::{
    CastLine, CheckKind, HudPart, TileSpot, TutorialLine, TutorialScript, hud_part_name,
};

/// One mentor line on screen at a time, this long each.
pub const LINE_PACE: Duration = Duration::from_secs(4);
/// How often Super is given again during the fight's steps that have it (its
/// length is random up to the ship's SuperTime).
pub const SUPER_RENEW: Duration = Duration::from_secs(8);
/// The spot a death respawns at.
const SAFE_SPOT: &str = "safe";
/// The prize a fight's renewal gives again.
const RENEWED_GRANT: &str = "Super";
/// The cast's ship ids: the player keeps their own, the bots count up from here.
const BOT_ID_BASE: u16 = 1000;
/// How often the next row of bricks goes into the base door while the fight has
/// the engines off (the zone's `DoorRenew`). Bricks last the arena's
/// `Brick:BrickTime` (5 s): longer than this, so one row is always up, and
/// shorter than the rows times this, so a row is gone before its next drop (a
/// brick is never put on a brick). The door is open again within `BrickTime` of
/// the fight's end, or of a respawn.
pub const DOOR_RENEW: Duration = Duration::from_secs(3);
/// Rows between the player's stop tile and the door's bricks: a Warbird clears
/// them by a tile (the zone's `TutorialDoor.Clearance`).
const DOOR_CLEARANCE: i32 = 3;
/// The enemies' freq: the swarm's, and the door's bricks.
const ENEMY_FREQ: u16 = 1;

/// What the training needs, as the page hands it over (or `--tutorial` reads it).
#[derive(Debug, Clone)]
pub struct TutorialFiles {
    pub script: TutorialScript,
    /// The training map (`training.lvl`).
    pub level: Vec<u8>,
    /// The training arena's settings, as the zone would send them.
    pub settings: ClientSettings,
    /// `Flag:SpawnX`/`SpawnY` (the script's `flag` spot when not given).
    pub flag_spawn: Option<TileSpot>,
    /// `Soccer:SpawnX`/`SpawnY` (the script's `ball` spot when not given).
    pub ball_spawn: Option<TileSpot>,
}

impl TutorialFiles {
    /// Reads the three files; any fault is said in words.
    pub fn parse(script_json: &str, level: &[u8], settings_json: &str) -> Result<Self, String> {
        let script = TutorialScript::parse(script_json).map_err(|e| e.to_string())?;
        oss_formats::Level::parse(level).map_err(|e| format!("training map: {e}"))?;
        let read = read_settings(settings_json)?;
        for name in &read.ignored {
            log::debug!("tutorial settings: {name} is not a client setting; ignored");
        }
        let spot =
            |spawn: Option<TileSpot>, name: &str| spawn.or_else(|| script.spots.get(name).copied());
        Ok(TutorialFiles {
            flag_spawn: spot(read.flag_spawn, super::tutorial_run::FLAG_SPOT),
            ball_spawn: spot(read.ball_spawn, "ball"),
            settings: read.settings,
            level: level.to_vec(),
            script,
        })
    }

    /// The simulation settings these files ask for.
    pub fn arena_settings(&self) -> ArenaSettings {
        ArenaSettings::from_client_settings(&self.settings)
    }
}

/// What [`read_settings`] makes of `settings.json`.
#[derive(Debug, Clone)]
pub struct ReadSettings {
    pub settings: ClientSettings,
    pub flag_spawn: Option<TileSpot>,
    pub ball_spawn: Option<TileSpot>,
    /// Names that are not in the client's settings packet (the zone's own:
    /// `Flag:FlagCount`, `Kill:FixedKillReward`...).
    pub ignored: Vec<String>,
}

/// Reads `settings.json`: one object of `"Section:Key": number`, the arena's
/// `arena.conf` values (per-ship settings under the ship's name, e.g.
/// `"Warbird:InitialEnergy"`; spawns as `"Spawn:Team0-X"`), laid over the stock
/// zone's settings ([`ArenaSettings::default`]), as the zone lays the arena's
/// file over its defaults. Damage values are in points, as configured (the
/// packet's x1000 is applied here). Names match in any case.
pub fn read_settings(json: &str) -> Result<ReadSettings, String> {
    let root: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("tutorial settings: {e}"))?;
    let serde_json::Value::Object(entries) = root else {
        return Err("tutorial settings: not an object of \"Section:Key\": number".into());
    };
    let mut bytes = ArenaSettings::default().to_client_settings().to_bytes();
    let layout = oss_proto::settings::layout();
    let x1000: Vec<&str> = oss_proto::settings::LONG_KEYS_X1000
        .iter()
        .map(|&i| oss_proto::settings::LONG_KEYS[i])
        .collect();
    let mut out = ReadSettings {
        settings: ClientSettings::default(),
        flag_spawn: None,
        ball_spawn: None,
        ignored: Vec::new(),
    };
    let (mut flag, mut ball) = ((None, None), (None, None));
    for (name, value) in &entries {
        let v = value
            .as_i64()
            .ok_or_else(|| format!("tutorial settings: {name} must be a whole number"))?;
        match name.to_ascii_lowercase().as_str() {
            "flag:spawnx" => flag.0 = Some(v),
            "flag:spawny" => flag.1 = Some(v),
            "soccer:spawnx" => ball.0 = Some(v),
            "soccer:spawny" => ball.1 = Some(v),
            _ => {}
        }
        let places: Vec<_> = layout
            .iter()
            .filter(|l| l.name.eq_ignore_ascii_case(name))
            .collect();
        if places.is_empty() {
            out.ignored.push(name.clone());
            continue;
        }
        let v = if x1000.iter().any(|k| k.eq_ignore_ascii_case(name)) {
            v.saturating_mul(1000)
        } else {
            v
        };
        for place in places {
            put_bits(&mut bytes, place.bit_offset, place.bit_len, v);
        }
    }
    let spot = |(x, y): (Option<i64>, Option<i64>)| match (x, y) {
        (Some(x), Some(y)) if (0..1024).contains(&x) && (0..1024).contains(&y) => Some(TileSpot {
            x: x as i32,
            y: y as i32,
        }),
        _ => None,
    };
    out.flag_spawn = spot(flag);
    out.ball_spawn = spot(ball);
    out.settings =
        ClientSettings::decode(&bytes).map_err(|e| format!("tutorial settings: {e:?}"))?;
    Ok(out)
}

/// Writes the low `len` bits of `v` at bit `offset` of the (little-endian) packet.
fn put_bits(bytes: &mut [u8], offset: u32, len: u32, v: i64) {
    for i in 0..len {
        let bit = offset + i;
        let (byte, shift) = ((bit / 8) as usize, bit % 8);
        if let Some(b) = bytes.get_mut(byte) {
            if (v >> i) & 1 != 0 {
                *b |= 1 << shift;
            } else {
                *b &= !(1 << shift);
            }
        }
    }
}

/// The spawn area of `freq` from the settings packet: centre tile and radius.
fn spawn_of(cs: &ClientSettings, freq: u16) -> Option<((i32, i32), i32)> {
    let sp = cs.spawns.get(freq as usize % 4)?;
    (sp.x() != 0 || sp.y() != 0).then(|| ((sp.x() as i32, sp.y() as i32), sp.radius() as i32))
}

/// The training's world, the map's objects and its tileset.
pub type TrainingWorld = (World, Vec<MapObject>, Option<Vec<u8>>);

/// The training world: the map with the training settings, and the player's
/// Warbird (id `me`) on freq 0 at freq 0's spawn; with the map's objects and
/// its tileset, for drawing.
pub fn training_world(files: &TutorialFiles, me: u16, seed: u32) -> Result<TrainingWorld, String> {
    let level = oss_formats::Level::parse(&files.level).map_err(|e| format!("map: {e}"))?;
    let (map, objects) = TileMap::from_entries(level.tiles.iter().map(|t| (t.x, t.y, t.tile)));
    let mut world = World::new(map, files.arena_settings(), seed);
    if let Some((centre, radius)) = spawn_of(&files.settings, 0) {
        world.spawn_center = centre;
        world.spawn_radius = radius;
    }
    world.add_ship(me, 0, 0);
    let tileset = level.tileset.map(|t| t.bytes);
    Ok((world, objects, tileset))
}

/// One of the page's buttons (or the matching typed command).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Skip the step (`?skip`).
    Skip,
    /// End the training and go on to the zone (`?leave`).
    Leave,
    /// Play it again from the start (`?tutorial`, "Train again").
    Again,
    /// The end card's "Fly in Foundation".
    Fly,
}

impl Command {
    /// The command a line names: the page's words (`skip`, `leave`, `again`,
    /// `fly`) or what a player types (`?skip`, `?leave`, `?tutorial`).
    pub fn from_line(line: &str) -> Option<Self> {
        Some(match line.trim().to_ascii_lowercase().as_str() {
            "skip" | "?skip" => Command::Skip,
            "leave" | "?leave" => Command::Leave,
            "again" | "?tutorial" => Command::Again,
            "fly" => Command::Fly,
            _ => return None,
        })
    }
}

/// What the game is to do with what the training said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Out {
    /// A hint line, prefix and all: the page's, and the HUD's for `reveal`,
    /// `point` and `waypoint`.
    Hint(String),
    /// The mentor's line for the chat log, placeholders kept (the game puts in
    /// the player's keys).
    Mentor(String),
    /// A cast bot says this in public chat.
    BotChat { name: String, text: String },
    /// Things the world did for the training (prizes given, the warp): for the
    /// game's sounds, notices and effects.
    Events(Vec<Event>),
}

/// Where the training is at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Running,
    /// The countdown ran out: the end card is up.
    Finished,
    /// Fly or Leave: over, and the page is connecting.
    Ended,
}

/// The flag of the training's flag game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlagState {
    /// Lying at this tile.
    At(TileSpot),
    Carried,
}

/// A queued mentor line.
#[derive(Debug, Clone)]
struct Say {
    line: TutorialLine,
    step: usize,
    of: usize,
}

/// A cast bot flying in the world.
struct Bot {
    /// Its place in the run's cast (stable over the run).
    slot: usize,
    role: String,
    id: u16,
    name: String,
    script: String,
    brain: Brain,
}

/// The flying settings a cast line's script asks for, read by the bots' own
/// reader ([`Flight::parse`]: `ship`, `behaviour`, `point`, `range`,
/// `firedelay`; the zone's other keys are skipped). A script it refuses flies
/// an idle Warbird, with a warning.
fn flight_of(script: &str) -> Flight {
    Flight::parse(script).unwrap_or_else(|e| {
        log::warn!("tutorial: a cast script it can't read ({e}); the bot sits still");
        Flight::default()
    })
}

/// A cast role's team: the target and swarm are the player's enemies.
fn team_of(role: &str) -> u16 {
    match role {
        "teammate" => 0,
        _ => 1,
    }
}

/// The prize a script grant names (the zone's spelling, e.g. `Shield`, or
/// the simulation's, in any case).
fn prize_named(name: &str) -> Option<Prize> {
    let name = name.trim().to_ascii_lowercase();
    let alias = match name.as_str() {
        "shield" => Some(Prize::Shields),
        "gun" => Some(Prize::Guns),
        "bomb" => Some(Prize::Bombs),
        "shutdown" => Some(Prize::EngineShutdown),
        "recharge" => Some(Prize::QuickCharge),
        "bounce" => Some(Prize::BouncingBullets),
        "thrust" => Some(Prize::Thruster),
        "speed" => Some(Prize::TopSpeed),
        "prox" => Some(Prize::Proximity),
        "shrap" => Some(Prize::Shrapnel),
        _ => None,
    };
    alias.or_else(|| {
        Prize::ALL
            .into_iter()
            .find(|p| format!("{p:?}").eq_ignore_ascii_case(&name))
    })
}

/// The `{action}` names in `text`, in order.
fn placeholders(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close)
                if close > 0
                    && after[..close]
                        .chars()
                        .all(|c| c.is_alphanumeric() || c == '_') =>
            {
                out.push(after[..close].to_string());
                rest = &after[close + 1..];
            }
            _ => rest = after,
        }
    }
    out
}

/// Where the ambush stops the player: their own tile, unless that is in the
/// doorway or outside it (the reach check takes the door rows), then just inside
/// the door in the same column, kept between the door's posts (the zone's
/// `TutorialDoor.StopAt`).
fn stop_at(at: TileSpot, (from, to): (TileSpot, TileSpot)) -> TileSpot {
    let inside_y = from.y - DOOR_CLEARANCE;
    if at.y <= inside_y {
        at
    } else {
        TileSpot {
            x: at.x.clamp(from.x, to.x),
            y: inside_y,
        }
    }
}

/// The brick of the door's `drop`-th drop (0 first): one row of the door, across
/// its columns, the rows taking turns (the zone's `TutorialDoor.Brick`).
fn door_brick((from, to): (TileSpot, TileSpot), drop: u32) -> (TileSpot, TileSpot) {
    let rows = (to.y - from.y + 1).max(1) as u32;
    let y = from.y + (drop % rows) as i32;
    (TileSpot { x: from.x, y }, TileSpot { x: to.x, y })
}

/// The player's last reading, to send only what changed.
#[derive(Debug, Clone, Copy, Default)]
struct Seen {
    rotation: Option<u8>,
    tile: Option<(i32, i32)>,
    energy: Option<i32>,
    safe: bool,
}

/// One player's offline training.
pub struct OfflineTutorial {
    script: TutorialScript,
    run: TutorialRun,
    /// The player's ship id.
    me: u16,
    phase: Phase,
    started: bool,
    lines: VecDeque<Say>,
    next_line_at: Duration,
    engine_off: bool,
    /// A death this act lifted the shutdown: it stays lifted for the act.
    no_shutdown_act: Option<i32>,
    super_renew_at: Duration,
    /// When the next brick goes into the base door (while the engines are off),
    /// and how many have.
    door_renew_at: Duration,
    door_drops: u32,
    countdown_ends: Option<Duration>,
    /// The end step's countdown, in seconds, waiting for Vex to finish: it starts
    /// once the step's last line has been shown and had its [`LINE_PACE`].
    countdown_waiting: Option<u64>,
    /// The run is done; the last lines are showing.
    finishing: bool,
    bots: Vec<Bot>,
    /// The cast's places: (role, n-th of that role in a step's cast).
    slots: Vec<(String, usize)>,
    /// Places whose bot was killed this act (`out_act`).
    out: HashSet<usize>,
    out_act: Option<i32>,
    revealed: HashSet<HudPart>,
    objective: Option<String>,
    waypoint: Option<TileSpot>,
    flag: FlagState,
    flag_spawn: Option<TileSpot>,
    /// Freq 1's spawn area, for an enemy bot whose line has no `at`.
    enemy_spawn: Option<((i32, i32), i32)>,
    /// Energy the player has had at most since the fight began (the run's max).
    max_energy_seen: i32,
    seen: Seen,
    nav: Option<Nav>,
    out_buf: Vec<Out>,
}

impl OfflineTutorial {
    /// A training on `files` for the player's ship `me`. Nothing happens until
    /// [`start`](Self::start).
    pub fn new(files: &TutorialFiles, me: u16) -> Self {
        let mut t = Self::new_from(files.script.clone(), files.flag_spawn, me);
        t.enemy_spawn = spawn_of(&files.settings, 1);
        t
    }

    /// The mentor's name, for the chat copy of his lines.
    pub fn mentor_name(&self) -> &str {
        &self.script.mentor_name
    }

    /// Takes what the training said since last asked, in order.
    pub fn take_out(&mut self) -> Vec<Out> {
        std::mem::take(&mut self.out_buf)
    }

    /// Whether `part` of the HUD is drawn: only once a step has revealed it.
    pub fn shows(&self, part: HudPart) -> bool {
        self.revealed.contains(&part)
    }

    /// Whether the training is still on (not ended by Fly or Leave).
    pub fn active(&self) -> bool {
        self.phase != Phase::Ended
    }

    /// The step the run is at (0-based).
    #[cfg(test)]
    pub fn step_index(&self) -> usize {
        self.run.step_index()
    }

    /// Where the flag is.
    pub fn flag(&self) -> FlagState {
        self.flag
    }

    /// The name of a cast bot's ship, for the stat box and ship labels.
    pub fn bot_name(&self, id: u16) -> Option<&str> {
        self.bots
            .iter()
            .find(|b| b.id == id)
            .map(|b| b.name.as_str())
    }

    /// The cast bots now in the world: (ship id, name).
    pub fn bots(&self) -> impl Iterator<Item = (u16, &str)> {
        self.bots.iter().map(|b| (b.id, b.name.as_str()))
    }

    fn hint(&mut self, text: impl AsRef<str>) {
        let text = text.as_ref();
        let line = if text.is_empty() {
            PREFIX.trim_end().to_string()
        } else {
            format!("{PREFIX}{text}")
        };
        self.out_buf.push(Out::Hint(line));
    }

    fn me_index(&self, world: &World) -> Option<usize> {
        world.ship_index(self.me)
    }

    fn act(&self) -> Option<i32> {
        self.script.steps.get(self.run.step_index()).map(|s| s.act)
    }

    fn running(&self) -> bool {
        self.started && self.phase == Phase::Running && !self.finishing && !self.run.done()
    }

    /// Enters the first step.
    pub fn start(&mut self, world: &mut World, now: Duration) {
        if self.started {
            return;
        }
        self.started = true;
        self.next_line_at = now;
        let before = usize::MAX;
        let fx = self.run.start(now);
        self.stepped(before, world, fx, now);
        if !self.run.done() {
            self.show_skip_prompt();
        }
        self.flag_already_held(world, now);
    }

    /// The step machine said `fx`; `before` is the step it was at.
    fn stepped(
        &mut self,
        before: usize,
        world: &mut World,
        fx: Vec<TutorialEffect>,
        now: Duration,
    ) {
        let at = self.run.step_index();
        if at != before && !self.run.done() {
            self.announce_step(at);
        }
        self.apply(world, fx, now);
    }

    /// The step dots and the keycap strip for step `i`.
    fn announce_step(&mut self, i: usize) {
        let Some(step) = self.script.steps.get(i) else {
            return;
        };
        let of = self.script.steps.len();
        // the script's title for the act, else its number
        let title = self
            .script
            .acts
            .get(&step.act)
            .cloned()
            .unwrap_or_else(|| format!("ACT {}", step.act));
        let mut keys: Vec<String> = Vec::new();
        let texts = step
            .objective
            .iter()
            .chain(step.lines.iter().map(|l| &l.text));
        for text in texts {
            for k in placeholders(text) {
                if !keys.contains(&k) {
                    keys.push(k);
                }
            }
        }
        self.hint(format!("steps {} {of} {title}", i + 1));
        if keys.is_empty() {
            self.hint("keys");
        } else {
            self.hint(format!("keys {}", keys.join(" ")));
        }
    }

    fn feed(&mut self, world: &mut World, e: TutorialEvent, now: Duration) {
        if !self.running() {
            return;
        }
        let before = self.run.step_index();
        if e == TutorialEvent::Skip {
            // a skip drops the lines still queued, so the new step's start at once;
            // a step finished by playing keeps its queue, so every line is heard
            self.lines.clear();
            self.next_line_at = now;
        }
        let fx = self.run.handle(&e, now);
        self.stepped(before, world, fx, now);
        if self.run.step_index() != before {
            // the flag was brought home (or the step skipped): back to its spawn
            if self.script.steps.get(before).map(|s| s.check.kind) == Some(CheckKind::FlagHome) {
                self.return_flag(world, now);
            }
            self.flag_already_held(world, now);
        }
    }

    fn apply(&mut self, world: &mut World, fx: Vec<TutorialEffect>, now: Duration) {
        for effect in fx {
            match effect {
                TutorialEffect::Say { line, step, of } => {
                    self.lines.push_back(Say { line, step, of })
                }
                TutorialEffect::RevealPart(part) => {
                    self.revealed.insert(part);
                    self.hint(format!(
                        "reveal {}",
                        hud_part_name(part).to_ascii_lowercase()
                    ));
                }
                TutorialEffect::Grant(prize) => {
                    self.give(world, &prize, 1);
                    if prize.eq_ignore_ascii_case(RENEWED_GRANT) {
                        self.super_renew_at = now + SUPER_RENEW;
                    }
                }
                TutorialEffect::EngineOff => {
                    if self.no_shutdown_act.is_some() && self.no_shutdown_act == self.act() {
                        continue;
                    }
                    if !self.engine_off {
                        self.engine_off = true;
                        self.hold_engines(world);
                        self.stop_and_shut_door(world, now);
                    }
                }
                TutorialEffect::EngineOn => self.engine_off = false,
                TutorialEffect::Revoke { prize, count } => self.take(world, &prize, count),
                TutorialEffect::SetCast(cast) => self.set_cast(world, &cast),
                TutorialEffect::Warp(to) => self.warp(world, to),
                TutorialEffect::ShowObjective { text, .. } => {
                    if text != self.objective {
                        self.objective = text;
                        self.send_objective();
                    }
                }
                TutorialEffect::SetWaypoint { at, .. } => {
                    if at != self.waypoint {
                        self.waypoint = at;
                        self.send_waypoint();
                    }
                }
                TutorialEffect::PointAt(part) => self.hint(format!(
                    "point {}",
                    hud_part_name(part).to_ascii_lowercase()
                )),
                TutorialEffect::BotSays(said) => {
                    match self.bots.iter().find(|b| b.role == said.role) {
                        Some(b) => self.out_buf.push(Out::BotChat {
                            name: b.name.clone(),
                            text: said.text,
                        }),
                        None => log::warn!(
                            "tutorial: a {} line but no {} bot in the cast; skipped",
                            said.role,
                            said.role
                        ),
                    }
                }
                // started by start_countdown once the lines before it are read
                TutorialEffect::Countdown(secs) => {
                    self.countdown_ends = None;
                    self.countdown_waiting = Some(secs.max(0) as u64);
                }
                TutorialEffect::ShowSkipPrompt => self.show_skip_prompt(),
                TutorialEffect::Finished => self.finishing = true,
            }
        }
        self.pump_lines(now);
    }

    fn send_objective(&mut self) {
        match self.objective.clone() {
            Some(text) if !text.is_empty() => self.hint(format!("objective {text}")),
            _ => self.hint("objective"),
        }
    }

    fn send_waypoint(&mut self) {
        match self.waypoint {
            Some(t) => self.hint(format!("waypoint {} {}", t.x, t.y)),
            None => self.hint("waypoint none"),
        }
    }

    fn show_skip_prompt(&mut self) {
        if let Some(p) = self
            .script
            .prompts
            .iter()
            .find(|p| p.id.as_deref() == Some("skip_popup"))
        {
            self.out_buf.push(Out::Mentor(p.text.clone()));
        }
        self.hint("prompt skip");
    }

    /// Whether Vex has finished: nothing queued, and the last line shown has
    /// had its time.
    fn lines_read(&self, now: Duration) -> bool {
        self.lines.is_empty() && now >= self.next_line_at
    }

    /// The end step's countdown starts once Vex has finished talking.
    fn start_countdown(&mut self, now: Duration) {
        if !self.lines_read(now) {
            return;
        }
        if let Some(secs) = self.countdown_waiting.take() {
            self.countdown_ends = Some(now + Duration::from_secs(secs));
            self.hint(format!("countdown {secs}"));
        }
    }

    /// Shows the next queued line once the one before has had its time.
    fn pump_lines(&mut self, now: Duration) {
        if now < self.next_line_at {
            return;
        }
        let Some(say) = self.lines.pop_front() else {
            return;
        };
        self.next_line_at = now + LINE_PACE;
        self.out_buf.push(Out::Mentor(say.line.text.clone()));
        self.hint(format!("say {}/{} {}", say.step, say.of, say.line.text));
    }

    // ---- prizes, engines, warps -----------------------------------------------------

    fn give(&mut self, world: &mut World, name: &str, count: usize) {
        self.prize(world, name, count, 1);
    }

    fn take(&mut self, world: &mut World, name: &str, count: usize) {
        self.prize(world, name, count, -1);
    }

    fn prize(&mut self, world: &mut World, name: &str, count: usize, sign: i32) {
        let Some(prize) = prize_named(name) else {
            log::warn!("tutorial: unknown prize '{name}' in the script");
            return;
        };
        let Some(i) = self.me_index(world) else {
            return;
        };
        if !world.ships[i].is_alive() {
            return;
        }
        let mut events = Vec::new();
        for _ in 0..count.max(1) {
            world.apply_prize(i, sign * prize as i32, &mut events);
        }
        if !events.is_empty() {
            self.out_buf.push(Out::Events(events));
        }
    }

    /// The engines stay shut down a little longer (the zone's timed Engine
    /// Shutdown, given again each tick while a step has them off).
    fn hold_engines(&self, world: &mut World) {
        let Some(i) = self.me_index(world) else {
            return;
        };
        let until = world
            .tick
            .wrapping_add(world.settings.engine_shutdown_time.max(1));
        let ship = &mut world.ships[i];
        if ship.is_alive() {
            ship.shutdown_end_tick = oss_sim::ship::later(ship.shutdown_end_tick, until);
        }
    }

    /// The engines just died (the ambush): the player is stopped dead where they
    /// are (from the doorway, just inside it) and the door is bricked shut, so
    /// momentum can't carry them off the walls and out of the base. The zone does
    /// this with a WarpTo to the player's own tile, which shows no warp.
    fn stop_and_shut_door(&mut self, world: &mut World, now: Duration) {
        let Some((from, to)) = self.script.door_wall else {
            return;
        };
        if let Some(i) = self.me_index(world)
            && world.ships[i].is_alive()
        {
            let ship = &mut world.ships[i];
            let p = ship.pos.pixels();
            let at = stop_at(
                TileSpot {
                    x: p.x.div_euclid(16),
                    y: p.y.div_euclid(16),
                },
                (from, to),
            );
            ship.pos = Pos::from_pixels(at.x * 16 + 8, at.y * 16 + 8);
            ship.prev_pos = ship.pos;
            ship.vel = Default::default();
        }
        self.shut_door(world, now);
    }

    /// Drops an enemy-freq brick across the base door: the next row, the rows
    /// taking turns (again every [`DOOR_RENEW`] while the engines are off).
    fn shut_door(&mut self, world: &mut World, now: Duration) {
        self.door_renew_at = now + DOOR_RENEW;
        let Some(wall) = self.script.door_wall else {
            return;
        };
        let (from, to) = door_brick(wall, self.door_drops);
        self.door_drops = self.door_drops.wrapping_add(1);
        let start = world.tick;
        world.place_server_brick((from.x, from.y), (to.x, to.y), ENEMY_FREQ, start);
    }

    fn warp(&mut self, world: &mut World, to: TileSpot) {
        let Some(i) = self.me_index(world) else {
            return;
        };
        let ship = &mut world.ships[i];
        let from = ship.pos;
        ship.pos = Pos::from_pixels(to.x * 16 + 8, to.y * 16 + 8);
        ship.prev_pos = ship.pos;
        ship.vel = Default::default();
        let ev = Event::Warped {
            ship: self.me,
            from,
            to: ship.pos,
        };
        self.out_buf.push(Out::Events(vec![ev]));
    }

    // ---- the cast ---------------------------------------------------------------------

    fn slot_of(&mut self, role: &str, nth: usize) -> usize {
        match self.slots.iter().position(|(r, n)| r == role && *n == nth) {
            Some(i) => i,
            None => {
                self.slots.push((role.to_string(), nth));
                self.slots.len() - 1
            }
        }
    }

    fn keep_out_for_this_act(&mut self) {
        let act = self.act();
        if self.out_act != act {
            self.out.clear();
            self.out_act = act;
        }
    }

    /// Puts the step's cast in the world: a bot already in keeps its place and
    /// flies on; one new to its seat comes in at its line's `at` spot (else its
    /// team's spawn); a bot the step doesn't seat leaves; a bot killed this act
    /// stays out.
    fn set_cast(&mut self, world: &mut World, cast: &[CastLine]) {
        self.keep_out_for_this_act();
        let mut wanted: Vec<(usize, CastLine)> = Vec::new();
        let mut counts: Vec<(String, usize)> = Vec::new();
        for line in cast {
            let nth = match counts.iter_mut().find(|(r, _)| *r == line.role) {
                Some((_, n)) => {
                    *n += 1;
                    *n - 1
                }
                None => {
                    counts.push((line.role.clone(), 1));
                    0
                }
            };
            let slot = self.slot_of(&line.role, nth);
            if line.seat == "in" && !self.out.contains(&slot) {
                wanted.push((slot, line.clone()));
            }
        }
        let leaving: Vec<u16> = self
            .bots
            .iter()
            .filter(|b| !wanted.iter().any(|(s, _)| *s == b.slot))
            .map(|b| b.id)
            .collect();
        for id in leaving {
            self.remove_bot(world, id);
        }
        for (slot, line) in wanted {
            if let Some(b) = self.bots.iter_mut().find(|b| b.slot == slot) {
                if b.script != line.script {
                    b.brain = flight_of(&line.script).brain();
                    b.script = line.script.clone();
                }
                continue;
            }
            self.seat(world, slot, &line);
        }
    }

    fn seat(&mut self, world: &mut World, slot: usize, line: &CastLine) {
        let flight = flight_of(&line.script);
        let (ship, brain) = (flight.ship.unwrap_or(0), flight.brain());
        let id = BOT_ID_BASE + slot as u16;
        let freq = team_of(&line.role);
        let nth = self.slots[slot].1;
        let name = match line.role.as_str() {
            "target" => "Target".to_string(),
            "swarm" => format!("Raider{}", nth + 1),
            "teammate" => "Wingmate".to_string(),
            other => format!("{other}{}", nth + 1),
        };
        world.remove_ship(id);
        let own_spawn = (world.spawn_center, world.spawn_radius);
        if freq != 0
            && let Some(area) = self.enemy_spawn
        {
            (world.spawn_center, world.spawn_radius) = area;
        }
        let i = world.add_ship(id, ship, freq);
        (world.spawn_center, world.spawn_radius) = own_spawn;
        if let Some(at) = line.at {
            let s = &mut world.ships[i];
            s.pos = Pos::from_pixels(at.x * 16 + 8, at.y * 16 + 8);
            s.prev_pos = s.pos;
        }
        if self.nav.is_none() {
            let radius = world.settings.ships[ship as usize % 8].radius_pixels();
            self.nav = Some(Nav::new(&world.map, radius));
        }
        self.bots.push(Bot {
            slot,
            role: line.role.clone(),
            id,
            name,
            script: line.script.clone(),
            brain,
        });
    }

    fn remove_bot(&mut self, world: &mut World, id: u16) {
        world.remove_ship(id);
        self.bots.retain(|b| b.id != id);
    }

    fn remove_all_bots(&mut self, world: &mut World) {
        for id in self.bots.iter().map(|b| b.id).collect::<Vec<_>>() {
            world.remove_ship(id);
        }
        self.bots.clear();
    }

    /// The keys each bot presses this tick, put in `inputs` (indexed as
    /// `world.ships`).
    pub fn bot_inputs(&mut self, world: &World, inputs: &mut [ShipInput]) {
        let Some(nav) = self.nav.as_mut() else { return };
        let (mut enemies, mut shots) = (Vec::new(), Vec::new());
        for bot in &mut self.bots {
            let Some(i) = world.ship_index(bot.id) else {
                continue;
            };
            if !world.ships[i].is_alive() {
                continue;
            }
            let v = oss_brain::view(world, i, &mut enemies, &mut shots);
            if let Some(slot) = inputs.get_mut(i) {
                *slot = bot.brain.think(&v, nav);
            }
        }
    }

    // ---- events from the world ---------------------------------------------------------

    /// What one tick of the world did: kills, deaths, shots, greens, and the
    /// player's turn, tile, energy and safe zone.
    pub fn after_tick(&mut self, world: &mut World, events: &[Event], now: Duration) {
        if self.phase == Phase::Ended || !self.started {
            return;
        }
        let me = self.me;
        for e in events {
            match e {
                Event::ShipKilled { ship, killer, pos } if *ship == me => {
                    let _ = killer;
                    self.feed(world, TutorialEvent::Died, now);
                    if self.flag == FlagState::Carried {
                        let p = pos.pixels();
                        let at = TileSpot {
                            x: p.x.div_euclid(16),
                            y: p.y.div_euclid(16),
                        };
                        self.flag = FlagState::At(at);
                        self.feed(world, TutorialEvent::LostFlag, now);
                        self.feed(world, TutorialEvent::FlagOnMap(at), now);
                    }
                }
                Event::ShipKilled { ship, killer, .. } => {
                    let Some(bot) = self.bots.iter().find(|b| b.id == *ship) else {
                        continue;
                    };
                    let (slot, role, id) = (bot.slot, bot.role.clone(), bot.id);
                    // a killed bot is gone for the rest of the act
                    self.keep_out_for_this_act();
                    self.out.insert(slot);
                    self.remove_bot(world, id);
                    if *killer == me {
                        let bot = Some(slot);
                        self.feed(world, TutorialEvent::Killed { role, bot }, now);
                    }
                }
                Event::Respawned { ship } if *ship == me => self.respawned(world, now),
                Event::FiredGun { ship, .. } if *ship == me => {
                    self.feed(world, TutorialEvent::Fired("bullet".into()), now)
                }
                Event::FiredBomb { ship, .. } if *ship == me => {
                    self.feed(world, TutorialEvent::Fired("bomb".into()), now)
                }
                Event::LaidMine { ship, .. } if *ship == me => {
                    self.feed(world, TutorialEvent::Fired("mine".into()), now)
                }
                Event::Repelled { ship, .. } if *ship == me => {
                    self.feed(world, TutorialEvent::Fired("repel".into()), now)
                }
                Event::GreenTaken { ship, .. } if *ship == me => {
                    self.feed(world, TutorialEvent::PickedGreen, now)
                }
                _ => {}
            }
        }
        self.read_player(world, now);
        if self.engine_off {
            self.hold_engines(world);
            let alive = self
                .me_index(world)
                .is_some_and(|i| world.ships[i].is_alive());
            if alive && now >= self.door_renew_at {
                self.shut_door(world, now);
            }
        }
    }

    fn read_player(&mut self, world: &mut World, now: Duration) {
        let Some(i) = self.me_index(world) else {
            return;
        };
        let ship = &world.ships[i];
        if !ship.is_alive() {
            return;
        }
        let rotation = ship.direction();
        let p = ship.pos.pixels();
        let tile = (p.x.div_euclid(16), p.y.div_euclid(16));
        let energy = ship.energy_points();
        // the tile, as the world sets the safety toggle from it (the toggle lags a warp by a tick)
        let safe = world.map.tile_at_pixel(p.x, p.y) == oss_sim::tile::SAFE;
        let initial = world.settings.ships[ship.kind as usize % 8].initial_energy as i32;
        let radius = world.settings.ships[ship.kind as usize % 8].radius_pixels();
        let watch_energy = self
            .script
            .steps
            .get(self.run.step_index())
            .is_some_and(|s| s.check.kind == CheckKind::EnergyBelow);
        if self.seen.rotation != Some(rotation) {
            self.seen.rotation = Some(rotation);
            self.feed(world, TutorialEvent::Rotated(i32::from(rotation)), now);
        }
        if self.seen.tile != Some(tile) {
            self.seen.tile = Some(tile);
            self.feed(
                world,
                TutorialEvent::Moved {
                    x: tile.0,
                    y: tile.1,
                },
                now,
            );
        }
        if watch_energy && self.seen.energy != Some(energy) {
            self.seen.energy = Some(energy);
            self.max_energy_seen = self.max_energy_seen.max(energy);
            let max = initial.max(self.max_energy_seen);
            self.feed(world, TutorialEvent::EnergyRead { energy, max }, now);
        }
        if safe && !self.seen.safe {
            self.feed(world, TutorialEvent::EnteredSafe, now);
        }
        self.seen.safe = safe;
        // the flag: picked up by flying over it
        if let FlagState::At(f) = self.flag {
            let r = radius + 1;
            let (fx, fy) = (f.x * 16, f.y * 16);
            if p.x + r > fx && p.x - r < fx + 16 && p.y + r > fy && p.y - r < fy + 16 {
                self.flag = FlagState::Carried;
                self.feed(world, TutorialEvent::GotFlag, now);
            }
        }
    }

    /// A Flag or FlagHome step that starts with the flag already carried.
    fn flag_already_held(&mut self, world: &mut World, now: Duration) {
        let kind = self
            .script
            .steps
            .get(self.run.step_index())
            .map(|s| s.check.kind);
        if self.running()
            && matches!(kind, Some(CheckKind::Flag | CheckKind::FlagHome))
            && self.flag == FlagState::Carried
        {
            self.feed(world, TutorialEvent::GotFlag, now);
        }
    }

    /// The flag game is reset: the flag goes back to its spawn.
    fn return_flag(&mut self, world: &mut World, now: Duration) {
        if let Some(spawn) = self.flag_spawn {
            self.flag = FlagState::At(spawn);
            self.feed(world, TutorialEvent::FlagOnMap(spawn), now);
        }
    }

    /// The player came back after a death: to the safe zone with the engines on
    /// for the rest of the act, the act's prizes again, the death line, and the
    /// objective and waypoint again.
    fn respawned(&mut self, world: &mut World, now: Duration) {
        if !self.running() {
            return;
        }
        self.max_energy_seen = 0;
        self.seen = Seen::default();
        if let Some(safe) = self.script.spots.get(SAFE_SPOT).copied() {
            self.warp(world, safe);
            // put there, not flown in: no EnteredSafe for it
            self.seen.safe = world.map.get(safe.x, safe.y) == oss_sim::tile::SAFE;
        }
        if self.engine_off {
            self.engine_off = false;
            self.no_shutdown_act = self.act();
        }
        self.give_act_grants(world);
        if let Some(line) = self
            .script
            .prompts
            .iter()
            .find(|p| p.id.as_deref() == Some("death"))
        {
            self.lines.push_back(Say {
                line: line.clone(),
                step: self.run.step_index() + 1,
                of: self.script.steps.len(),
            });
            self.pump_lines(now);
        }
        if self.objective.is_some() {
            self.send_objective();
        }
        if self.waypoint.is_some() {
            self.send_waypoint();
        }
    }

    fn give_act_grants(&mut self, world: &mut World) {
        for grant in TutorialRun::act_grants(&self.script, self.run.step_index()) {
            if !grant.eq_ignore_ascii_case("Shutdown") {
                self.give(world, &grant, 1);
            }
        }
    }

    // ---- the player's own doings ---------------------------------------------------------

    /// The player said something in public chat.
    pub fn said_public(&mut self, world: &mut World, now: Duration) {
        self.feed(world, TutorialEvent::SaidPublic, now);
    }

    /// The player scored a goal with the ball.
    pub fn scored_goal(&mut self, world: &mut World, now: Duration) {
        self.feed(world, TutorialEvent::ScoredGoal, now);
    }

    /// Whether the player may fly ship `kind` (0-7; 8 spectates): the training
    /// flies a Warbird until its ship step, and never spectates.
    pub fn may_fly(&self, kind: u8) -> bool {
        if kind >= 8 {
            return false;
        }
        kind == 0 || self.ship_step_reached()
    }

    fn ship_step_reached(&self) -> bool {
        self.phase != Phase::Running
            || self
                .script
                .steps
                .iter()
                .position(|s| s.check.kind == CheckKind::ShipChange)
                .is_some_and(|i| self.run.done() || self.run.step_index() >= i)
    }

    /// The player's ship changed from `old` to `new` (0-7).
    pub fn ship_changed(&mut self, world: &mut World, old: u8, new: u8, now: Duration) {
        if !self.running() {
            return;
        }
        self.seen = Seen {
            safe: self.seen.safe,
            ..Seen::default()
        };
        if self.engine_off {
            // the new ship has neither the shutdown nor the act's prizes
            self.hold_engines(world);
            self.give_act_grants(world);
        }
        if new != old && self.ship_step_reached() {
            self.feed(world, TutorialEvent::ChangedShip(i32::from(new)), now);
        }
    }

    // ---- the clock -----------------------------------------------------------------------

    /// Once a frame: the mentor's lines, Super's renewal, the end countdown, and
    /// the run's Tick (held while lines are queued).
    pub fn frame(&mut self, world: &mut World, now: Duration) {
        if !self.started || self.phase != Phase::Running {
            return;
        }
        // the end countdown moves on when it runs out
        if let Some(ends) = self.countdown_ends
            && now >= ends
        {
            self.finish(world);
            return;
        }
        if self.run.done() || self.finishing {
            self.pump_lines(now);
            self.start_countdown(now);
            // with no countdown, the end card once the last line is read
            let counting = self.countdown_waiting.is_some() || self.countdown_ends.is_some();
            if !counting && self.lines_read(now) {
                self.finish(world);
            }
            return;
        }
        self.renew_super(world, now);
        self.pump_lines(now);
        self.start_countdown(now);
        if self.lines.is_empty() {
            self.feed(world, TutorialEvent::Tick, now);
        }
    }

    fn renew_super(&mut self, world: &mut World, now: Duration) {
        let i = self.run.step_index();
        let alive = self
            .me_index(world)
            .is_some_and(|j| world.ships[j].is_alive());
        if alive
            && now >= self.super_renew_at
            && self.script.steps.get(i).is_some_and(|s| s.engine_off)
            && TutorialRun::act_grants(&self.script, i)
                .iter()
                .any(|g| g.eq_ignore_ascii_case(RENEWED_GRANT))
        {
            self.give(world, RENEWED_GRANT, 1);
            self.super_renew_at = now + SUPER_RENEW;
        }
    }

    /// Whether the run is in its last step, or past it with the last lines or
    /// the end countdown still to go: a Skip there leaves at once, dropping the
    /// lines and the countdown (as the zone does).
    fn at_the_end(&self) -> bool {
        self.started
            && self.phase == Phase::Running
            && (self.finishing
                || self.run.done()
                || self.run.step_index() + 1 >= self.script.steps.len())
    }

    /// The run is over: the bots go and the page shows its end card.
    fn finish(&mut self, world: &mut World) {
        self.phase = Phase::Finished;
        self.countdown_waiting = None;
        self.countdown_ends = None;
        self.engine_off = false;
        self.lines.clear();
        self.remove_all_bots(world);
        if self.waypoint.take().is_some() {
            self.send_waypoint();
        }
        self.hint("finished");
    }

    // ---- the page's buttons ----------------------------------------------------------------

    /// One of the page's buttons, or the typed command for it.
    pub fn command(&mut self, cmd: Command, world: &mut World, now: Duration) {
        match cmd {
            Command::Skip if self.at_the_end() => self.finish(world),
            Command::Skip => self.feed(world, TutorialEvent::Skip, now),
            Command::Leave => self.end(world, false),
            Command::Fly => self.end(world, true),
            Command::Again => self.restart(world, now),
        }
    }

    /// Fly or Leave: the training is over and the page connects to the zone
    /// (`list`: the page picks the arena, or offers its list).
    fn end(&mut self, world: &mut World, list: bool) {
        if self.phase == Phase::Ended {
            return;
        }
        self.phase = Phase::Ended;
        self.engine_off = false;
        self.lines.clear();
        self.remove_all_bots(world);
        self.waypoint = None;
        self.hint(if list { "end list" } else { "end none" });
    }

    /// Train again: everything as it was at the start, then the first step.
    fn restart(&mut self, world: &mut World, now: Duration) {
        // Fly or Leave has handed over to the zone: nothing to restart
        if self.phase == Phase::Ended {
            return;
        }
        self.remove_all_bots(world);
        let me = self.me;
        world.remove_ship(me);
        world.add_ship(me, 0, 0);
        let had_objective = self.objective.is_some();
        let had_waypoint = self.waypoint.is_some();
        let mut fresh = Self::new_from(self.script.clone(), self.flag_spawn, me);
        fresh.enemy_spawn = self.enemy_spawn;
        fresh.nav = self.nav.take();
        fresh.out_buf = std::mem::take(&mut self.out_buf);
        *self = fresh;
        if had_objective {
            self.hint("objective");
        }
        if had_waypoint {
            self.hint("waypoint none");
        }
        self.start(world, now);
    }

    fn new_from(script: TutorialScript, flag_spawn: Option<TileSpot>, me: u16) -> Self {
        OfflineTutorial {
            run: TutorialRun::new(script.clone(), false, 0),
            script,
            me,
            phase: Phase::Running,
            started: false,
            lines: VecDeque::new(),
            next_line_at: Duration::ZERO,
            engine_off: false,
            no_shutdown_act: None,
            super_renew_at: Duration::ZERO,
            door_renew_at: Duration::ZERO,
            door_drops: 0,
            countdown_ends: None,
            countdown_waiting: None,
            finishing: false,
            bots: Vec::new(),
            slots: Vec::new(),
            out: HashSet::new(),
            out_act: None,
            revealed: HashSet::new(),
            objective: None,
            waypoint: None,
            flag: flag_spawn.map_or(FlagState::Carried, FlagState::At),
            flag_spawn,
            enemy_spawn: None,
            max_energy_seen: 0,
            seen: Seen::default(),
            nav: None,
            out_buf: Vec::new(),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use oss_sim::ShipState;

    fn fixture(path: &str) -> Vec<u8> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        std::fs::read(root.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
    }

    /// The shipped script, map and settings, from the test fixtures.
    pub(crate) fn files() -> TutorialFiles {
        let text = |p: &str| String::from_utf8(fixture(p)).expect("text");
        TutorialFiles::parse(
            &text("tutorial/script.json"),
            &fixture("training/training.lvl"),
            &text("training/settings.json"),
        )
        .expect("the training files")
    }

    const ME: u16 = 0;

    fn secs(s: f32) -> Duration {
        Duration::from_secs_f32(s)
    }

    fn setup() -> (World, OfflineTutorial) {
        let f = files();
        let (world, _, _) = training_world(&f, ME, 7).expect("world");
        (world, OfflineTutorial::new(&f, ME))
    }

    fn hints(out: &[Out]) -> Vec<String> {
        out.iter()
            .filter_map(|o| match o {
                Out::Hint(h) => Some(h.clone()),
                _ => None,
            })
            .collect()
    }

    fn says(out: &[Out]) -> Vec<String> {
        hints(out)
            .into_iter()
            .filter(|h| h.starts_with("~tut~ say "))
            .collect()
    }

    fn bots(world: &World) -> Vec<&oss_sim::Ship> {
        world.ships.iter().filter(|s| s.id >= BOT_ID_BASE).collect()
    }

    fn step_named(t: &OfflineTutorial, id: &str) -> usize {
        t.script.steps.iter().position(|s| s.id == id).expect(id)
    }

    /// Skips until the run is at step `id`, a second apart.
    fn skip_to(world: &mut World, t: &mut OfflineTutorial, id: &str, clock: &mut f32) {
        let want = step_named(t, id);
        while t.step_index() < want {
            *clock += 1.0;
            t.command(Command::Skip, world, secs(*clock));
        }
        assert_eq!(t.step_index(), want);
    }

    #[test]
    fn training_settings_are_arena_conf_over_the_stock_zone() {
        let f = files();
        let cs = &f.settings;
        assert_eq!(cs.ships[0].initial_energy(), 1200);
        assert_eq!(cs.ships[0].maximum_energy(), 2000);
        assert_eq!(cs.ships[1].initial_energy(), 40, "the Javelins");
        assert_eq!(cs.ships[0].initial_guns(), 1);
        assert_eq!(cs.ships[0].shields_time(), 4500);
        // damage is configured in points and sent x1000
        assert_eq!(cs.bullet_damage_level(), 13_000);
        assert_eq!(cs.engine_shutdown_time(), 300);
        assert_eq!(cs.prize_weights[7], 100, "PrizeWeight:Gun");
        assert_eq!(cs.prize_weights[17], 0, "PrizeWeight:Shields");
        let (sp0, sp1) = (cs.spawns[0], cs.spawns[1]);
        assert_eq!((sp0.x(), sp0.y(), sp0.radius()), (450, 562, 2));
        assert_eq!((sp1.x(), sp1.y(), sp1.radius()), (450, 440, 6));
        // a setting arena.conf leaves alone keeps the stock value
        let stock = ArenaSettings::default();
        let a = f.arena_settings();
        assert_eq!(a.bullet_damage_level, 13);
        assert_eq!(a.ships[0].initial_energy, 1200);
        assert_eq!(a.repel_speed, stock.repel_speed);
        assert_eq!(a.ships[0].bomb_fire_energy, stock.ships[0].bomb_fire_energy);
        assert_eq!(f.flag_spawn, Some(TileSpot { x: 450, y: 440 }));
        assert_eq!(f.ball_spawn, Some(TileSpot { x: 560, y: 585 }));
        // names the client packet has no place for are the zone's
        let read =
            read_settings(&String::from_utf8(fixture("training/settings.json")).unwrap()).unwrap();
        assert!(
            read.ignored.iter().any(|n| n == "Flag:FlagCount"),
            "{:?}",
            read.ignored
        );
        assert!(read_settings("[1]").is_err());
        assert!(read_settings(r#"{"Warbird:InitialEnergy": "lots"}"#).is_err());
        let any_case = read_settings(r#"{"warbird:initialenergy": 900, "Door:DoorMode": -2}"#)
            .unwrap()
            .settings;
        assert_eq!(any_case.ships[0].initial_energy(), 900);
        assert_eq!(any_case.door_mode(), -2);
    }

    #[test]
    fn the_training_world_is_the_map_with_the_player_at_the_start() {
        let (world, _) = setup();
        assert_eq!(world.ships.len(), 1);
        let me = &world.ships[0];
        assert_eq!((me.id, me.kind, me.freq), (ME, 0, 0));
        let p = me.pos.pixels();
        let (tx, ty) = (p.x / 16, p.y / 16);
        assert!((tx - 450).abs() <= 2 && (ty - 562).abs() <= 2, "{tx},{ty}");
        // the training's Warbird: arena.conf's InitialBounty 0 wins over svs's 70, as in the zone
        assert_eq!(world.settings.ships[0].initial_energy, 1200);
        assert_eq!(world.settings.ships[0].initial_bounty, 0);
        assert!(
            (1200..=2000).contains(&me.energy_points()),
            "{}",
            me.energy_points()
        );
    }

    #[test]
    fn offline_start_shows_the_first_line_and_the_step_dots() {
        let (mut world, mut t) = setup();
        t.start(&mut world, secs(0.0));
        let out = t.take_out();
        let h = hints(&out);
        let first = &t.script.steps[0].lines[0].text;
        assert_eq!(h[0], "~tut~ steps 1 20 CONTROLS");
        assert_eq!(h[1], "~tut~ keys");
        assert!(h.contains(&format!("~tut~ say 1/20 {first}")), "{h:?}");
        assert!(h.contains(&"~tut~ prompt skip".to_string()), "{h:?}");
        assert_eq!(says(&out).len(), 1, "one line at a time");
        assert!(out.contains(&Out::Mentor(first.clone())), "the chat copy");
        // the next line waits its turn, and no Tick moves the step meanwhile
        t.frame(&mut world, secs(3.9));
        assert!(says(&t.take_out()).is_empty());
        assert_eq!(t.step_index(), 0);
        t.frame(&mut world, secs(4.0));
        let out = t.take_out();
        let second = &t.script.steps[0].lines[1].text;
        assert_eq!(says(&out), [format!("~tut~ say 1/20 {second}")]);
        // with the lines shown, the step moves on; the turn step names its keys
        assert_eq!(t.step_index(), 1);
        let h = hints(&out);
        assert!(
            h.contains(&"~tut~ steps 2 20 CONTROLS".to_string()),
            "{h:?}"
        );
        assert!(h.contains(&"~tut~ keys left right".to_string()), "{h:?}");
        assert!(h.contains(&"~tut~ objective Spin a full circle: {left} / {right}".to_string()));
        // its line follows the pace
        t.frame(&mut world, secs(7.0));
        assert!(says(&t.take_out()).is_empty());
        t.frame(&mut world, secs(8.0));
        assert_eq!(says(&t.take_out()).len(), 1);
    }

    #[test]
    fn skip_advances_and_drops_the_queued_lines() {
        let (mut world, mut t) = setup();
        t.start(&mut world, secs(0.0));
        t.take_out();
        t.command(Command::Skip, &mut world, secs(1.0));
        let out = t.take_out();
        assert_eq!(t.step_index(), 1);
        let turn = &t.script.steps[1].lines[0].text;
        // the new step's line at once; the hello step's second line never
        assert_eq!(says(&out), [format!("~tut~ say 2/20 {turn}")]);
        for later in [2.0, 5.0, 9.0] {
            t.frame(&mut world, secs(later));
            let h = says(&t.take_out());
            assert!(
                h.iter()
                    .all(|l| !l.contains(&t.script.steps[0].lines[1].text)),
                "{h:?}"
            );
        }
        // a skipped mission warps the player to the door
        let mut clock = 9.0;
        skip_to(&mut world, &mut t, "mission", &mut clock);
        t.take_out();
        t.command(Command::Skip, &mut world, secs(clock + 1.0));
        let p = world.ships[0].pos.pixels();
        assert_eq!((p.x / 16, p.y / 16), (450, 455));
    }

    #[test]
    fn the_swarm_comes_in_at_its_spots_on_freq_one() {
        let (mut world, mut t) = setup();
        t.start(&mut world, secs(0.0));
        let mut clock = 0.0;
        skip_to(&mut world, &mut t, "ambush", &mut clock);
        let step = &t.script.steps[t.step_index()];
        let spots: Vec<(i32, i32)> = step
            .cast
            .iter()
            .map(|c| {
                let at = c.at.expect("swarm lines have spots");
                (at.x, at.y)
            })
            .collect();
        let swarm = bots(&world);
        assert_eq!(swarm.len(), 5);
        for (bot, (x, y)) in swarm.iter().zip(&spots) {
            assert_eq!(bot.freq, 1, "the player's enemies");
            assert_eq!(bot.kind, 1, "ship 2, the Javelin");
            assert_eq!(bot.pos.pixels(), oss_sim::Vec2::new(x * 16 + 8, y * 16 + 8));
        }
        // the next step of the fight keeps the same five where they are
        let ids: Vec<u16> = swarm.iter().map(|b| b.id).collect();
        world
            .ships
            .iter_mut()
            .filter(|s| s.id >= BOT_ID_BASE)
            .for_each(|s| {
                s.pos.x += 32 * oss_sim::POS_SCALE;
            });
        t.command(Command::Skip, &mut world, secs(clock + 1.0));
        let after: Vec<u16> = bots(&world).iter().map(|b| b.id).collect();
        assert_eq!(after, ids);
        assert!(
            bots(&world)
                .iter()
                .zip(&spots)
                .all(|(b, (x, _))| b.pos.pixels().x == x * 16 + 8 + 32)
        );
        // the bots fly: their brains press keys
        let mut inputs = vec![ShipInput::default(); world.ships.len()];
        t.bot_inputs(&world, &mut inputs);
        assert!(
            inputs[1..].iter().any(|i| *i != ShipInput::default()),
            "{inputs:?}"
        );
        // the target and teammate are on the zone's teams too
        let (mut world, mut t) = setup();
        t.start(&mut world, secs(0.0));
        let mut clock = 0.0;
        skip_to(&mut world, &mut t, "shoot", &mut clock);
        let target = bots(&world);
        assert_eq!(target.len(), 1);
        assert_eq!((target[0].freq, target[0].kind), (1, 1));
        assert_eq!(
            target[0].pos.pixels(),
            oss_sim::Vec2::new(458 * 16 + 8, 506 * 16 + 8)
        );
        skip_to(&mut world, &mut t, "chat", &mut clock);
        let mate = bots(&world);
        assert_eq!(mate.len(), 1);
        assert_eq!((mate[0].freq, mate[0].kind), (0, 0));
    }

    #[test]
    fn a_killed_swarm_bot_is_gone_for_the_act_and_counts_once() {
        let (mut world, mut t) = setup();
        t.start(&mut world, secs(0.0));
        let mut clock = 0.0;
        skip_to(&mut world, &mut t, "super", &mut clock);
        t.take_out();
        let swarm: Vec<(u16, Pos)> = bots(&world).iter().map(|b| (b.id, b.pos)).collect();
        assert_eq!(swarm.len(), 5);
        let kill = |id: u16, pos: Pos| Event::ShipKilled {
            ship: id,
            killer: ME,
            pos,
        };
        let (first, pos) = swarm[0];
        t.after_tick(&mut world, &[kill(first, pos)], secs(clock + 1.0));
        assert!(world.ship_index(first).is_none(), "removed from the world");
        assert_eq!(bots(&world).len(), 4);
        // the same bot reported dead again doesn't count twice, and is not back
        t.after_tick(&mut world, &[kill(first, pos)], secs(clock + 1.5));
        assert_eq!(t.step_index(), step_named(&t, "super"));
        for (i, &(id, pos)) in swarm[1..].iter().enumerate() {
            t.after_tick(&mut world, &[kill(id, pos)], secs(clock + 2.0 + i as f32));
        }
        // every one down: the fight is over and nobody respawns
        assert_eq!(t.step_index(), step_named(&t, "flag"));
        assert!(bots(&world).is_empty());
        for _ in 0..400 {
            world.step(&[]);
        }
        assert!(bots(&world).is_empty());
    }

    #[test]
    fn a_killed_bot_stays_out_for_the_rest_of_its_act() {
        let (mut world, mut t) = setup();
        t.start(&mut world, secs(0.0));
        let mut clock = 0.0;
        skip_to(&mut world, &mut t, "ambush", &mut clock);
        let (id, pos) = (bots(&world)[2].id, bots(&world)[2].pos);
        t.after_tick(
            &mut world,
            &[Event::ShipKilled {
                ship: id,
                killer: ME,
                pos,
            }],
            secs(clock + 1.0),
        );
        skip_to(&mut world, &mut t, "shootswarm", &mut clock);
        assert_eq!(bots(&world).len(), 4);
        assert!(world.ship_index(id).is_none());
    }

    #[test]
    fn engine_off_holds_the_ship_still() {
        let (mut world, mut t) = setup();
        t.start(&mut world, secs(0.0));
        // before the fight, thrust moves the ship
        let forward = ShipInput {
            forward: true,
            ..Default::default()
        };
        let start = world.ships[0].pos;
        for _ in 0..50 {
            world.step(&[forward]);
        }
        assert_ne!(
            world.ships[0].pos, start,
            "thrust works with the engines on"
        );
        let mut clock = 1.0;
        skip_to(&mut world, &mut t, "ambush", &mut clock);
        assert!(t.script.steps[t.step_index()].engine_off);
        world.ships[0].vel = Default::default();
        let held = world.ships[0].pos;
        // longer than one shutdown lasts (Prize:EngineShutdownTime, 3 s): it is
        // given again every tick
        for i in 0..500 {
            let mut inputs = vec![ShipInput::default(); world.ships.len()];
            inputs[0] = forward;
            let events = world.step(&inputs);
            t.after_tick(&mut world, &events, secs(clock + i as f32 / 100.0));
            assert!(world.ships[0].is_alive());
            assert_eq!(world.ships[0].vel, Default::default(), "tick {i}");
        }
        assert_eq!(world.ships[0].pos, held);
    }

    /// The door's bricks up now: (x, y) of each, freq 1's only.
    fn door_bricks(world: &World, t: &OfflineTutorial) -> Vec<(i32, i32)> {
        let (from, to) = t.script.door_wall.expect("the shipped door");
        let mut v: Vec<(i32, i32)> = world
            .bricks()
            .filter(|(p, b)| {
                b.freq == 1 && (from.x..=to.x).contains(&p.0) && (from.y..=to.y).contains(&p.1)
            })
            .map(|(p, _)| *p)
            .collect();
        v.sort();
        v
    }

    fn row(y: i32) -> Vec<(i32, i32)> {
        (447..=453).map(|x| (x, y)).collect()
    }

    /// Runs the world `ticks` ticks (no keys) from `from` seconds, the training watching.
    fn run_ticks(world: &mut World, t: &mut OfflineTutorial, from: f32, ticks: u32) -> f32 {
        let mut clock = from;
        for _ in 0..ticks {
            let events = world.step(&[]);
            clock += 0.01;
            t.after_tick(world, &events, secs(clock));
        }
        clock
    }

    #[test]
    fn the_ambush_stops_the_player_and_bricks_the_door_until_the_fight_ends() {
        let (mut world, mut t) = setup();
        t.start(&mut world, secs(0.0));
        let mut clock = 0.0;
        skip_to(&mut world, &mut t, "mission", &mut clock);
        assert!(door_bricks(&world, &t).is_empty());
        // flying in fast, still in the doorway as the base is reached
        world.ships[0].pos = Pos::from_pixels(450 * 16 + 8, 457 * 16 + 8);
        world.ships[0].prev_pos = world.ships[0].pos;
        world.ships[0].vel = oss_sim::Vel::from_wire(0, -3000);
        t.take_out();
        t.after_tick(&mut world, &[], secs(clock + 1.0));
        assert_eq!(t.step_index(), step_named(&t, "ambush"));
        // stopped dead, just inside the door (the rows above it, a Warbird clear of the bricks)
        assert_eq!(world.ships[0].vel, Default::default());
        let p = world.ships[0].pos.pixels();
        assert_eq!((p.x / 16, p.y / 16), (450, 455));
        // no warp effect: the zone's stop is a silent WarpTo
        assert!(!t.take_out().iter().any(
            |o| matches!(o, Out::Events(e) if e.iter().any(|e| matches!(e, Event::Warped { .. })))
        ),);
        // the door's first row is bricked on the enemy freq
        assert_eq!(door_bricks(&world, &t), row(458));
        // the other row 3 s on, while the first is still up (bricks last 5 s)
        let c = run_ticks(&mut world, &mut t, clock + 1.0, 310);
        let mut both = [row(458), row(459)].concat();
        both.sort();
        assert_eq!(door_bricks(&world, &t), both);
        // still shut 20 s into the fight
        let c = run_ticks(&mut world, &mut t, c, 2000);
        assert!(
            !door_bricks(&world, &t).is_empty(),
            "shut through the fight"
        );
        // the fight over: open again within 5 s
        let mut c = c;
        skip_to(&mut world, &mut t, "flag", &mut c);
        assert!(!t.engine_off);
        run_ticks(&mut world, &mut t, c, 510);
        assert!(door_bricks(&world, &t).is_empty(), "open again");
    }

    #[test]
    fn a_respawn_in_the_fight_opens_the_door() {
        let (mut world, mut t) = setup();
        t.start(&mut world, secs(0.0));
        let mut clock = 0.0;
        skip_to(&mut world, &mut t, "ambush", &mut clock);
        assert!(!door_bricks(&world, &t).is_empty());
        let pos = world.ships[0].pos;
        t.after_tick(
            &mut world,
            &[Event::ShipKilled {
                ship: ME,
                killer: BOT_ID_BASE,
                pos,
            }],
            secs(clock),
        );
        world.ships[0].state = ShipState::Dead {
            respawn_tick: world.tick,
        };
        world.respawn(0);
        t.after_tick(
            &mut world,
            &[Event::Respawned { ship: ME }],
            secs(clock + 0.1),
        );
        run_ticks(&mut world, &mut t, clock + 0.1, 510);
        assert!(
            door_bricks(&world, &t).is_empty(),
            "open within 5 s of the respawn"
        );
    }

    #[test]
    fn a_death_respawns_at_the_safe_spot_with_the_death_line_and_guidance() {
        let (mut world, mut t) = setup();
        t.start(&mut world, secs(0.0));
        let mut clock = 0.0;
        skip_to(&mut world, &mut t, "repel", &mut clock);
        t.take_out();
        let pos = world.ships[0].pos;
        t.after_tick(
            &mut world,
            &[Event::ShipKilled {
                ship: ME,
                killer: BOT_ID_BASE,
                pos,
            }],
            secs(clock),
        );
        world.ships[0].state = ShipState::Dead {
            respawn_tick: world.tick,
        };
        world.respawn(0);
        t.after_tick(
            &mut world,
            &[Event::Respawned { ship: ME }],
            secs(clock + 5.0),
        );
        let p = world.ships[0].pos.pixels();
        assert_eq!((p.x / 16, p.y / 16), (570, 450), "the safe spot");
        let out = t.take_out();
        let h = hints(&out);
        let death = t
            .script
            .prompts
            .iter()
            .find(|p| p.id.as_deref() == Some("death"))
            .unwrap();
        assert!(
            h.contains(&format!("~tut~ say 10/20 {}", death.text)),
            "{h:?}"
        );
        assert!(h.iter().any(|l| l.starts_with("~tut~ objective ")), "{h:?}");
        // the act's prizes again: the repel to push them off with
        assert_eq!(world.ships[0].items.repels, 1);
        // and the engines stay on for the rest of the act
        assert!(!t.engine_off);
        t.command(Command::Skip, &mut world, secs(clock + 6.0));
        assert!(!t.engine_off);
    }

    #[test]
    fn a_respawn_put_in_the_safe_zone_is_not_flying_into_it() {
        let (mut world, mut t) = setup();
        t.start(&mut world, secs(0.0));
        let mut clock = 0.0;
        skip_to(&mut world, &mut t, "safezone", &mut clock);
        let pos = world.ships[0].pos;
        let died = Event::ShipKilled {
            ship: ME,
            killer: BOT_ID_BASE,
            pos,
        };
        t.after_tick(&mut world, &[died], secs(clock));
        world.ships[0].state = ShipState::Dead {
            respawn_tick: world.tick,
        };
        world.respawn(0);
        t.after_tick(
            &mut world,
            &[Event::Respawned { ship: ME }],
            secs(clock + 1.0),
        );
        for i in 0..20 {
            let events = world.step(&[]);
            t.after_tick(&mut world, &events, secs(clock + 1.0 + i as f32 / 100.0));
        }
        assert!(world.ships[0].is_on(oss_sim::toggle::SAFETY));
        assert_eq!(
            t.step_index(),
            step_named(&t, "safezone"),
            "not by the warp"
        );
        // flying out and back in does count
        let at = |world: &mut World, x: i32, y: i32| {
            world.ships[0].pos = Pos::from_pixels(x * 16 + 8, y * 16 + 8);
            world.ships[0].vel = Default::default();
        };
        at(&mut world, 520, 520);
        let events = world.step(&[]);
        t.after_tick(&mut world, &events, secs(clock + 2.0));
        at(&mut world, 570, 450);
        let events = world.step(&[]);
        t.after_tick(&mut world, &events, secs(clock + 3.0));
        assert_eq!(t.step_index(), step_named(&t, "chat"));
    }

    #[test]
    fn again_after_fly_or_leave_does_nothing() {
        let (mut world, mut t) = setup();
        t.start(&mut world, secs(0.0));
        t.command(Command::Fly, &mut world, secs(1.0));
        t.take_out();
        t.command(Command::Again, &mut world, secs(2.0));
        assert!(t.take_out().is_empty());
        assert!(!t.active());
    }

    #[test]
    fn act_titles_come_from_the_script() {
        let mut f = files();
        assert_eq!(
            f.script.acts.get(&2).map(String::as_str),
            Some("THE AMBUSH")
        );
        f.script.acts.remove(&1);
        let (mut world, _, _) = training_world(&f, ME, 7).unwrap();
        let mut t = OfflineTutorial::new(&f, ME);
        t.start(&mut world, secs(0.0));
        assert_eq!(
            hints(&t.take_out())[0],
            "~tut~ steps 1 20 ACT 1",
            "untitled: its number"
        );
    }

    #[test]
    fn the_flag_is_picked_up_carried_home_and_put_back() {
        let (mut world, mut t) = setup();
        t.start(&mut world, secs(0.0));
        let mut clock = 0.0;
        skip_to(&mut world, &mut t, "flag", &mut clock);
        t.take_out();
        let fly_to = |world: &mut World, x: i32, y: i32| {
            world.ships[0].pos = Pos::from_pixels(x * 16 + 8, y * 16 + 8);
        };
        // not carried: the waypoint is the flag
        fly_to(&mut world, 450, 440);
        t.after_tick(&mut world, &[], secs(clock + 1.0));
        assert_eq!(t.flag(), FlagState::Carried);
        assert!(
            hints(&t.take_out()).contains(&"~tut~ waypoint 450 556".to_string()),
            "home"
        );
        fly_to(&mut world, 450, 556);
        t.after_tick(&mut world, &[], secs(clock + 2.0));
        assert_eq!(t.step_index(), step_named(&t, "statbox"));
        assert_eq!(
            t.flag(),
            FlagState::At(TileSpot { x: 450, y: 440 }),
            "back at its spawn"
        );
    }

    #[test]
    fn hud_parts_show_once_revealed_and_again_hides_them() {
        let (mut world, mut t) = setup();
        t.start(&mut world, secs(0.0));
        for part in [
            HudPart::Radar,
            HudPart::Energy,
            HudPart::Statbox,
            HudPart::Items,
            HudPart::Chat,
        ] {
            assert!(!t.shows(part));
        }
        let mut clock = 0.0;
        skip_to(&mut world, &mut t, "energy", &mut clock);
        assert!(t.shows(HudPart::Energy));
        assert!(hints(&t.take_out()).contains(&"~tut~ reveal energy".to_string()));
        assert!(!t.shows(HudPart::Radar));
        t.command(Command::Again, &mut world, secs(clock + 1.0));
        assert!(!t.shows(HudPart::Energy));
        assert_eq!(t.step_index(), 0);
        let h = hints(&t.take_out());
        assert!(
            h.contains(&"~tut~ steps 1 20 CONTROLS".to_string()),
            "{h:?}"
        );
    }

    #[test]
    fn the_teammate_says_its_line_from_its_ship() {
        let (mut world, mut t) = setup();
        t.start(&mut world, secs(0.0));
        let mut clock = 0.0;
        skip_to(&mut world, &mut t, "ship", &mut clock);
        let _ = t.take_out();
        let (mut world, mut t) = setup();
        t.start(&mut world, secs(0.0));
        let mut clock = 0.0;
        skip_to(&mut world, &mut t, "safezone", &mut clock);
        t.take_out();
        t.command(Command::Skip, &mut world, secs(clock + 1.0));
        let out = t.take_out();
        // the reply waits for the player's hi: not said as the step starts
        assert!(
            !out.iter().any(|o| matches!(o, Out::BotChat { .. })),
            "{out:?}"
        );
        assert!(hints(&out).contains(&"~tut~ reveal chat".to_string()));
        t.said_public(&mut world, secs(clock + 2.0));
        let out = t.take_out();
        assert!(
            out.contains(&Out::BotChat {
                name: "Wingmate".into(),
                text: "Hey rookie, welcome aboard!".into()
            }),
            "{out:?}"
        );
        assert_eq!(t.step_index(), step_named(&t, "ship"));
        // the ship step: any ship now, never spectating
        assert!(t.may_fly(3) && !t.may_fly(8));
    }

    #[test]
    fn the_warbird_until_the_ship_step() {
        let (mut world, mut t) = setup();
        t.start(&mut world, secs(0.0));
        assert!(t.may_fly(0));
        assert!(!t.may_fly(2));
        assert!(!t.may_fly(8));
        let _ = &mut world;
    }

    #[test]
    fn the_end_countdown_ends_the_run_and_the_page_shows_its_card() {
        let (mut world, mut t) = setup();
        t.start(&mut world, secs(0.0));
        let mut clock = 0.0;
        skip_to(&mut world, &mut t, "ball", &mut clock);
        t.take_out();
        skip_to(&mut world, &mut t, "end", &mut clock);
        let lines = t.script.steps[t.step_index()].lines.len();
        let countdown = "~tut~ countdown 10".to_string();
        let out = t.take_out();
        assert_eq!(says(&out).len(), 1, "the end step's first line at once");
        assert!(
            !hints(&out).contains(&countdown),
            "not while Vex is still talking"
        );
        // a frame every tenth of a second: the lines, then the countdown
        let (mut said, mut last_line, mut started) = (1, clock, None);
        for i in 1..400 {
            let now = clock + i as f32 * 0.1;
            t.frame(&mut world, secs(now));
            let h = hints(&t.take_out());
            if h.iter().any(|l| l.starts_with("~tut~ say ")) {
                assert!(started.is_none(), "a line after the countdown began");
                said += 1;
                last_line = now;
            }
            if h.contains(&countdown) {
                started = Some(now);
                break;
            }
        }
        assert_eq!(said, lines, "every line of the end step first");
        let started = started.expect("the countdown");
        // the last line shown and given its read time
        assert!(
            started + 0.05 >= last_line + LINE_PACE.as_secs_f32(),
            "last line at {last_line}, countdown at {started}"
        );
        t.frame(&mut world, secs(started + 9.9));
        assert!(!hints(&t.take_out()).contains(&"~tut~ finished".to_string()));
        t.frame(&mut world, secs(started + 10.0));
        let h = hints(&t.take_out());
        assert_eq!(
            h.last().map(String::as_str),
            Some("~tut~ finished"),
            "{h:?}"
        );
        // the end card's buttons: Fly hands over to the page, which connects
        t.command(Command::Fly, &mut world, secs(started + 12.0));
        assert_eq!(hints(&t.take_out()), ["~tut~ end list"]);
        assert!(!t.active());
        // nothing more comes from a training that's over
        t.frame(&mut world, secs(started + 20.0));
        t.command(Command::Skip, &mut world, secs(started + 21.0));
        assert!(t.take_out().is_empty());
    }

    #[test]
    fn a_skipped_end_step_shows_the_end_card_at_once() {
        let (mut world, mut t) = setup();
        t.start(&mut world, secs(0.0));
        let mut clock = 0.0;
        skip_to(&mut world, &mut t, "end", &mut clock);
        t.take_out();
        // while Vex is still talking: no countdown, the end card now
        t.command(Command::Skip, &mut world, secs(clock + 0.5));
        let h = hints(&t.take_out());
        assert_eq!(
            h.last().map(String::as_str),
            Some("~tut~ finished"),
            "{h:?}"
        );
        assert!(!h.iter().any(|l| l.starts_with("~tut~ countdown")), "{h:?}");
        assert!(!h.iter().any(|l| l.starts_with("~tut~ say ")), "{h:?}");
        // and nothing more from the clock
        t.frame(&mut world, secs(clock + 5.0));
        t.frame(&mut world, secs(clock + 30.0));
        let h = hints(&t.take_out());
        assert!(!h.contains(&"~tut~ finished".to_string()), "{h:?}");
        assert!(!h.iter().any(|l| l.starts_with("~tut~ countdown")), "{h:?}");
    }

    #[test]
    fn a_skip_during_the_end_countdown_shows_the_end_card_at_once() {
        let (mut world, mut t) = setup();
        t.start(&mut world, secs(0.0));
        let mut clock = 0.0;
        skip_to(&mut world, &mut t, "end", &mut clock);
        // the lines run out and the countdown starts
        let mut now = clock;
        let mut counting = false;
        while !counting && now < clock + 30.0 {
            now += 0.1;
            t.frame(&mut world, secs(now));
            counting = hints(&t.take_out()).contains(&"~tut~ countdown 10".to_string());
        }
        assert!(counting, "the countdown started");
        t.command(Command::Skip, &mut world, secs(now + 1.0));
        assert_eq!(
            hints(&t.take_out()).last().map(String::as_str),
            Some("~tut~ finished")
        );
        t.frame(&mut world, secs(now + 20.0));
        assert!(!hints(&t.take_out()).contains(&"~tut~ finished".to_string()));
    }

    #[test]
    fn leave_ends_the_training_at_any_step() {
        let (mut world, mut t) = setup();
        t.start(&mut world, secs(0.0));
        let mut clock = 0.0;
        skip_to(&mut world, &mut t, "ambush", &mut clock);
        t.take_out();
        t.command(Command::Leave, &mut world, secs(clock + 1.0));
        assert_eq!(hints(&t.take_out()), ["~tut~ end none"]);
        assert!(bots(&world).is_empty(), "the cast goes with it");
    }

    #[test]
    fn the_page_and_typed_commands() {
        for (line, cmd) in [
            ("skip", Command::Skip),
            ("?skip", Command::Skip),
            ("leave", Command::Leave),
            ("?leave", Command::Leave),
            ("again", Command::Again),
            ("?tutorial", Command::Again),
            ("fly", Command::Fly),
        ] {
            assert_eq!(Command::from_line(line), Some(cmd), "{line}");
        }
        assert_eq!(Command::from_line("?go duel"), None);
        assert_eq!(Command::from_line("hello"), None);
    }

    #[test]
    fn cast_scripts_read_as_the_bot_reads_them() {
        // the shipped casts: ship, behaviour, range and fire delay as the bot reads them
        let script = files().script;
        let line = |id: &str| {
            let step = script.steps.iter().find(|s| s.id == id).unwrap();
            flight_of(&step.cast[0].script)
        };
        let swarm = line("ambush");
        assert_eq!(swarm.ship, Some(1));
        assert_eq!(swarm.behaviour, oss_brain::Behaviour::Swarm);
        assert_eq!((swarm.range, swarm.fire_delay_ms), (Some(12), Some(250)));
        let target = line("shoot");
        assert_eq!(target.ship, Some(1));
        assert_eq!(target.behaviour, oss_brain::Behaviour::Patrol);
        assert_eq!(target.points, vec![(458, 506)]);
        assert_eq!((target.range, target.fire_delay_ms), (None, None));
        let mate = line("chat");
        assert_eq!(
            (mate.ship, mate.behaviour),
            (Some(0), oss_brain::Behaviour::Idle)
        );
        // a script the bot would refuse flies nothing
        assert_eq!(flight_of("ship 9"), Flight::default());
        assert_eq!(prize_named("Shield"), Some(Prize::Shields));
        assert_eq!(prize_named("repel"), Some(Prize::Repel));
        assert_eq!(prize_named("SUPER"), Some(Prize::Super));
        assert_eq!(prize_named("nonsense"), None);
        assert_eq!(
            placeholders("{left} / {right}, {bad x} {gun}"),
            ["left", "right", "gun"]
        );
    }
}
