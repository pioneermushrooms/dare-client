//! One player's walk through a [`TutorialScript`]: the step machine of the
//! offline browser tutorial.
//!
//! A port of the zone's own (dare-zone `src/Dare.Arenas.Core/TutorialRun.cs`),
//! with the same events, effects and timing, so the browser tutorial and the
//! zone's run the same script the same way. Both are tested against the same
//! step vectors (`tests/fixtures/tutorial/`, copied from dare-zone).
//!
//! Pure: feed it [`TutorialEvent`]s with the time, apply the
//! [`TutorialEffect`]s it returns. The clock is the caller's (any monotonic
//! time, e.g. since the tutorial started). Dying never rewinds a step. Reach
//! checks use Euclidean tile distance. KillAll counts the swarm bots killed over
//! the whole act (a killed swarm bot stays out for the rest of the act), each bot
//! once. A FlagHome step starts with the flag taken for not carried: its waypoint
//! is the flag (the tile of the last [`TutorialEvent::FlagOnMap`], else the
//! [`FLAG_SPOT`] spot) until a [`TutorialEvent::GotFlag`] (send one at once when
//! the flag is already carried), then the step's own waypoint (home); a
//! [`TutorialEvent::LostFlag`] or [`TutorialEvent::FlagOnMap`] turns it back to
//! the flag. Skip always moves on.

use std::collections::HashSet;
use std::time::Duration;

use super::tutorial_script::{
    BotLine, CastLine, CheckKind, HudPart, TileSpot, TutorialCheck, TutorialLine, TutorialScript,
    TutorialStep,
};

/// Something the player (or the clock) did that the tutorial may care about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TutorialEvent {
    /// The ship's rotation, 0-39.
    Rotated(i32),
    /// The ship's tile.
    Moved {
        x: i32,
        y: i32,
    },
    /// bullet, bomb, mine or repel.
    Fired(String),
    /// The player killed a bot of this cast role. `bot` is the bot's index in
    /// the run's cast, so a bot killed twice counts once for KillAll; `None`
    /// when unknown (each such kill counts).
    Killed {
        role: String,
        bot: Option<usize>,
    },
    EnteredSafe,
    PickedGreen,
    SaidPublic,
    ChangedShip(i32),
    /// The player has the flag: picked up, or found carried as a step starts.
    GotFlag,
    /// The player no longer carries the flag (dropped it, died with it).
    LostFlag,
    /// The flag lies on the map at this tile: it isn't carried.
    FlagOnMap(TileSpot),
    ScoredGoal,
    Died,
    /// The player's energy and maximum energy (0 when unknown).
    EnergyRead {
        energy: i32,
        max: i32,
    },
    Skip,
    /// Time passes; send these steadily (pause, timer and prompt checks).
    Tick,
}

/// What the game should do as a result of an event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TutorialEffect {
    /// A mentor line, of step `step` of `of` (1-based).
    Say {
        line: TutorialLine,
        step: usize,
        of: usize,
    },
    RevealPart(HudPart),
    Grant(String),
    EngineOff,
    /// The engines run again.
    EngineOn,
    /// Take `count` of a prize away again: the fight is over. Only counted
    /// items ([`REVOCABLE`]).
    Revoke {
        prize: String,
        count: usize,
    },
    Warp(TileSpot),
    /// The full set of bots that should exist now.
    SetCast(Vec<CastLine>),
    /// The objective line (`None` clears it) and its objective index
    /// ([`TutorialScript::objective_index`]).
    ShowObjective {
        text: Option<String>,
        index: Option<usize>,
    },
    /// The waypoint: a named spot and its tile, a bare tile (`spot` `None`), or
    /// nothing.
    SetWaypoint {
        spot: Option<String>,
        at: Option<TileSpot>,
    },
    /// An arrow points at a HUD part for a moment.
    PointAt(HudPart),
    /// A cast bot of the line's role says its text in public chat.
    BotSays(BotLine),
    /// A countdown starts, in seconds.
    Countdown(i32),
    ShowSkipPrompt,
    Finished,
}

/// The skip prompt shows this long into a step, then this often.
const SKIP_PROMPT_EVERY: Duration = Duration::from_secs(60);
/// An EnergyBelow step with no timer of its own moves on after this when no
/// energy reading came.
pub const NO_ENERGY_FALLBACK: Duration = Duration::from_secs(20);
const FULL_TURN: i64 = 40;
/// The spot a FlagHome step points at while the flag isn't carried.
pub const FLAG_SPOT: &str = "flag";
/// The grants a fight's end takes back (any case): counted items only.
pub const REVOCABLE: [&str; 1] = ["Repel"];

/// One run of the tutorial.
#[derive(Debug, Clone)]
pub struct TutorialRun {
    script: TutorialScript,
    lean: bool,
    step_index: usize,
    done: bool,
    started_at: Duration,
    next_prompt: Duration,
    kills: i32,
    swarm_kills: usize,
    swarm_killed: HashSet<usize>,
    kills_act: Option<i32>,
    energy_seen: bool,
    last_rotation: Option<i32>,
    turned: i64,
    flag_held: bool,
    /// Where the flag lies, from the last FlagOnMap; `None` when unknown or carried.
    flag_at: Option<TileSpot>,
}

impl TutorialRun {
    /// A run of `script` from `start_step`, with the lean casts when `lean`.
    /// Nothing happens until [`start`](Self::start).
    pub fn new(script: TutorialScript, lean: bool, start_step: usize) -> Self {
        TutorialRun {
            script,
            lean,
            step_index: start_step,
            done: false,
            started_at: Duration::ZERO,
            next_prompt: Duration::ZERO,
            kills: 0,
            swarm_kills: 0,
            swarm_killed: HashSet::new(),
            kills_act: None,
            energy_seen: false,
            last_rotation: None,
            turned: 0,
            flag_held: false,
            flag_at: None,
        }
    }

    // The zone's model has it; the offline training keeps its own copy.
    #[allow(dead_code)]
    pub fn script(&self) -> &TutorialScript {
        &self.script
    }

    /// The step the run is at; the step count once it is done.
    pub fn step_index(&self) -> usize {
        self.step_index
    }

    pub fn done(&self) -> bool {
        self.done
    }

    /// Enters the first step.
    pub fn start(&mut self, now: Duration) -> Vec<TutorialEffect> {
        self.enter(now)
    }

    /// What `e`, at time `now`, does.
    pub fn handle(&mut self, e: &TutorialEvent, now: Duration) -> Vec<TutorialEffect> {
        if self.done || self.step_index >= self.script.steps.len() {
            return Vec::new();
        }
        if *e == TutorialEvent::Skip {
            // a skipped step can leave the player where the next step doesn't expect them
            let to = self.script.steps[self.step_index].warp_on_skip;
            let next = self.advance(now);
            return match to {
                Some(spot) => std::iter::once(TutorialEffect::Warp(spot))
                    .chain(next)
                    .collect(),
                None => next,
            };
        }

        // every step counts the act's swarm kills, for the act's KillAll
        if let TutorialEvent::Killed { role, bot } = e
            && role == "swarm"
            && bot.is_none_or(|b| self.swarm_killed.insert(b))
        {
            self.swarm_kills += 1;
        }

        let step = &self.script.steps[self.step_index];
        // where the flag is, in every step; a flag on the map is not carried
        if matches!(
            e,
            TutorialEvent::FlagOnMap(_) | TutorialEvent::GotFlag | TutorialEvent::LostFlag
        ) {
            match e {
                TutorialEvent::FlagOnMap(at) => self.flag_at = Some(*at),
                TutorialEvent::GotFlag => self.flag_at = None,
                _ => {}
            }
            if step.check.kind == CheckKind::FlagHome {
                let held = *e == TutorialEvent::GotFlag;
                if held != self.flag_held || matches!(e, TutorialEvent::FlagOnMap(_)) {
                    self.flag_held = held;
                    return vec![self.flag_home_waypoint(step)];
                }
            }
        }
        let check = step.check.clone();
        let reply = step.bot_reply.clone();
        if self.is_done(&check, e, now) {
            // the step's bot answers what the player just did (the teammate's reply to their hi), then the next step
            let next = self.advance(now);
            return match reply {
                Some(r) => std::iter::once(TutorialEffect::BotSays(r))
                    .chain(next)
                    .collect(),
                None => next,
            };
        }

        if *e == TutorialEvent::Tick && now >= self.next_prompt {
            while now >= self.next_prompt {
                self.next_prompt += SKIP_PROMPT_EVERY;
            }
            return vec![TutorialEffect::ShowSkipPrompt];
        }
        Vec::new()
    }

    /// The prizes the act has given by `step`: the grants of that step and the
    /// act's steps before it, in order, less those taken back when an
    /// engine-off stretch (the fight) ended. A respawn or ship change loses
    /// them; give them again. Empty past the end.
    pub fn act_grants(script: &TutorialScript, step: usize) -> Vec<String> {
        let Some(at) = script.steps.get(step) else {
            return Vec::new();
        };
        let mut from = step;
        while from > 0 && script.steps[from - 1].act == at.act {
            from -= 1;
        }
        let mut grants = Vec::new();
        for i in from..=step {
            if fight_ends(script, i) {
                grants.clear();
            }
            grants.extend(script.steps[i].grant.iter().cloned());
        }
        grants
    }

    fn is_done(&mut self, c: &TutorialCheck, e: &TutorialEvent, now: Duration) -> bool {
        let elapsed = now.saturating_sub(self.started_at);
        let tick = *e == TutorialEvent::Tick;
        match c.kind {
            CheckKind::None => {
                tick && at_least(elapsed, self.script.steps[self.step_index].pause_seconds)
            }
            CheckKind::Rotate => {
                if let TutorialEvent::Rotated(r) = e {
                    self.turn(*r);
                }
                self.turned >= FULL_TURN
            }
            CheckKind::Reach => matches!(e, TutorialEvent::Moved { x, y } if within(*x, *y, c)),
            CheckKind::FlagHome => {
                self.flag_held && matches!(e, TutorialEvent::Moved { x, y } if within(*x, *y, c))
            }
            CheckKind::Weapon => matches!(e, TutorialEvent::Fired(w)
                if c.weapon.as_deref().is_some_and(|cw| cw.eq_ignore_ascii_case(w))),
            CheckKind::Kills => {
                if matches!(e, TutorialEvent::Killed { .. }) {
                    self.kills += 1;
                }
                self.kills >= c.count
                    || (tick && c.or_after_seconds > 0 && at_least(elapsed, c.or_after_seconds))
            }
            CheckKind::KillAll => {
                // the zone also moves on when none of the swarm could be placed; offline, every bot is
                let need = self.swarm_needed();
                need > 0 && self.swarm_kills >= need
            }
            CheckKind::SafeZone => *e == TutorialEvent::EnteredSafe,
            CheckKind::Green => *e == TutorialEvent::PickedGreen,
            CheckKind::PublicChat => *e == TutorialEvent::SaidPublic,
            CheckKind::ShipChange => matches!(e, TutorialEvent::ChangedShip(_)),
            CheckKind::Flag => *e == TutorialEvent::GotFlag,
            CheckKind::BallGoal => *e == TutorialEvent::ScoredGoal,
            CheckKind::EnergyBelow => {
                if let TutorialEvent::EnergyRead { energy, max } = e {
                    self.energy_seen = true;
                    return *max > 0
                        && i64::from(*energy) * 100 < i64::from(c.count) * i64::from(*max);
                }
                tick && if c.or_after_seconds > 0 {
                    at_least(elapsed, c.or_after_seconds)
                } else {
                    !self.energy_seen && elapsed >= NO_ENERGY_FALLBACK
                }
            }
        }
    }

    /// A FlagHome step's waypoint: home (the step's own) with the flag; else
    /// the flag where it lies, as the [`FLAG_SPOT`] spot when it lies there or
    /// nothing better is known, or as a bare tile.
    fn flag_home_waypoint(&self, step: &TutorialStep) -> TutorialEffect {
        let spawn = self.script.spots.get(FLAG_SPOT).copied();
        if !self.flag_held
            && let Some(lies) = self.flag_at
            && spawn != Some(lies)
        {
            return TutorialEffect::SetWaypoint {
                spot: None,
                at: Some(lies),
            };
        }
        let spot = if self.flag_held || spawn.is_none() {
            step.waypoint.as_deref()
        } else {
            Some(FLAG_SPOT)
        };
        self.waypoint(spot)
    }

    /// The waypoint at a named spot, or none when there is no such spot.
    fn waypoint(&self, spot: Option<&str>) -> TutorialEffect {
        match spot.and_then(|s| self.script.spots.get(s).map(|at| (s, *at))) {
            Some((s, at)) => TutorialEffect::SetWaypoint {
                spot: Some(s.to_string()),
                at: Some(at),
            },
            None => TutorialEffect::SetWaypoint {
                spot: None,
                at: None,
            },
        }
    }

    fn cast_of<'a>(&self, step: &'a TutorialStep) -> &'a [CastLine] {
        if self.lean {
            &step.lean_cast
        } else {
            &step.cast
        }
    }

    fn swarm_needed(&self) -> usize {
        let step = &self.script.steps[self.step_index];
        let swarm = self
            .cast_of(step)
            .iter()
            .filter(|c| c.seat == "in" && c.role == "swarm")
            .count();
        if self.lean { swarm.min(1) } else { swarm }
    }

    /// Shortest-way turning between consecutive readings (0-39 wraps); the
    /// first reading is only a baseline.
    fn turn(&mut self, rotation: i32) {
        if let Some(last) = self.last_rotation {
            let d = i64::from(rotation) - i64::from(last) + FULL_TURN / 2;
            self.turned += ((d % FULL_TURN + FULL_TURN) % FULL_TURN - FULL_TURN / 2).abs();
        }
        self.last_rotation = Some(rotation);
    }

    fn advance(&mut self, now: Duration) -> Vec<TutorialEffect> {
        self.step_index += 1;
        self.enter(now)
    }

    fn enter(&mut self, now: Duration) -> Vec<TutorialEffect> {
        let count = self.script.steps.len();
        if self.step_index >= count {
            self.done = true;
            return vec![TutorialEffect::Finished];
        }
        self.started_at = now;
        self.next_prompt = now + SKIP_PROMPT_EVERY;
        self.kills = 0;
        self.turned = 0;
        self.last_rotation = None;
        self.energy_seen = false;
        self.flag_held = false;

        let i = self.step_index;
        let step = &self.script.steps[i];
        // swarm kills count over the act: a killed bot stays out, so later steps of the act can't kill it again
        if self.kills_act != Some(step.act) {
            self.kills_act = Some(step.act);
            self.swarm_kills = 0;
            self.swarm_killed.clear();
        }
        let mut fx = Vec::new();
        fx.extend(step.reveal.iter().map(|p| TutorialEffect::RevealPart(*p)));
        fx.extend(step.grant.iter().map(|g| TutorialEffect::Grant(g.clone())));
        fx.push(if step.engine_off {
            TutorialEffect::EngineOff
        } else {
            TutorialEffect::EngineOn
        });
        // the fight is over: its counted prizes go again
        if fight_ends(&self.script, i) {
            let mut revoke: Vec<(String, usize)> = Vec::new();
            for g in Self::act_grants(&self.script, i - 1) {
                if !REVOCABLE.iter().any(|r| r.eq_ignore_ascii_case(&g)) {
                    continue;
                }
                match revoke.iter_mut().find(|(p, _)| p.eq_ignore_ascii_case(&g)) {
                    Some((_, n)) => *n += 1,
                    None => revoke.push((g, 1)),
                }
            }
            fx.extend(
                revoke
                    .into_iter()
                    .map(|(prize, count)| TutorialEffect::Revoke { prize, count }),
            );
        }
        fx.push(TutorialEffect::SetCast(self.cast_of(step).to_vec()));
        if let Some(to) = step.warp_player {
            fx.push(TutorialEffect::Warp(to));
        }
        fx.push(TutorialEffect::ShowObjective {
            text: step.objective.clone(),
            index: self.script.objective_index(i),
        });
        fx.push(if step.check.kind == CheckKind::FlagHome {
            self.flag_home_waypoint(step)
        } else {
            self.waypoint(step.waypoint.as_deref())
        });
        if let Some(part) = step.point {
            fx.push(TutorialEffect::PointAt(part));
        }
        fx.extend(step.lines.iter().map(|l| TutorialEffect::Say {
            line: l.clone(),
            step: i + 1,
            of: count,
        }));
        if let Some(said) = &step.bot_say {
            fx.push(TutorialEffect::BotSays(said.clone()));
        }
        if step.countdown_seconds > 0 {
            fx.push(TutorialEffect::Countdown(step.countdown_seconds));
        }
        fx
    }
}

/// The step after an engine-off step of its act, with the engines on: the fight is over.
fn fight_ends(s: &TutorialScript, i: usize) -> bool {
    i > 0
        && !s.steps[i].engine_off
        && s.steps[i - 1].engine_off
        && s.steps[i - 1].act == s.steps[i].act
}

/// At least `seconds` (which may be 0 or less) have passed.
fn at_least(elapsed: Duration, seconds: i32) -> bool {
    u64::try_from(seconds).map_or(true, |s| elapsed >= Duration::from_secs(s))
}

fn within(x: i32, y: i32, c: &TutorialCheck) -> bool {
    let (dx, dy) = (i64::from(x) - i64::from(c.x), i64::from(y) - i64::from(c.y));
    dx * dx + dy * dy <= i64::from(c.radius) * i64::from(c.radius)
}

#[cfg(test)]
mod tests {
    //! The shared step vectors (format: dare-zone `tests/tutorial-vectors/README.md`).

    use super::super::tutorial_script::hud_part_name;
    use super::*;
    use serde_json::Value;

    fn fixtures() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tutorial")
    }

    fn vectors() -> Vec<(String, Value)> {
        let mut files: Vec<_> = std::fs::read_dir(fixtures())
            .expect("the tutorial fixtures")
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .filter(|p| p.file_name().is_some_and(|n| n != "script.json"))
            .collect();
        files.sort();
        files
            .into_iter()
            .map(|p| {
                let name = p.file_name().unwrap().to_string_lossy().into_owned();
                let v = serde_json::from_str(&std::fs::read_to_string(&p).unwrap())
                    .unwrap_or_else(|e| panic!("{name}: {e}"));
                (name, v)
            })
            .collect()
    }

    fn script_of(v: &Value) -> TutorialScript {
        let s = &v["script"];
        let text = if s.as_str() == Some("shipped") {
            std::fs::read_to_string(fixtures().join("script.json")).unwrap()
        } else {
            s.to_string()
        };
        TutorialScript::parse(&text).unwrap()
    }

    fn event(text: &str) -> TutorialEvent {
        let p: Vec<&str> = text.split(' ').collect();
        let n = |i: usize| -> i32 { p[i].parse().unwrap() };
        match p[0] {
            "Rotated" => TutorialEvent::Rotated(n(1)),
            "Moved" => TutorialEvent::Moved { x: n(1), y: n(2) },
            "Fired" => TutorialEvent::Fired(p[1].to_string()),
            "Killed" => TutorialEvent::Killed {
                role: p[1].to_string(),
                bot: p.get(2).map(|b| b.parse().unwrap()),
            },
            "EnteredSafe" => TutorialEvent::EnteredSafe,
            "PickedGreen" => TutorialEvent::PickedGreen,
            "SaidPublic" => TutorialEvent::SaidPublic,
            "ChangedShip" => TutorialEvent::ChangedShip(n(1)),
            "GotFlag" => TutorialEvent::GotFlag,
            "LostFlag" => TutorialEvent::LostFlag,
            "FlagOnMap" => TutorialEvent::FlagOnMap(TileSpot { x: n(1), y: n(2) }),
            "ScoredGoal" => TutorialEvent::ScoredGoal,
            "Died" => TutorialEvent::Died,
            "EnergyRead" => TutorialEvent::EnergyRead {
                energy: n(1),
                max: n(2),
            },
            "Skip" => TutorialEvent::Skip,
            "Tick" => TutorialEvent::Tick,
            _ => panic!("unknown vector event '{text}'"),
        }
    }

    fn describe(fx: &TutorialEffect) -> String {
        use TutorialEffect as E;
        match fx {
            E::Say { line, step, of } => format!("Say {step}/{of} {}", line.index),
            E::RevealPart(p) => format!("RevealPart {}", hud_part_name(*p)),
            E::Grant(g) => format!("Grant {g}"),
            E::EngineOff => "EngineOff".into(),
            E::EngineOn => "EngineOn".into(),
            E::Revoke { prize, count } => format!("Revoke {prize} {count}"),
            E::Warp(t) => format!("Warp {} {}", t.x, t.y),
            E::SetCast(c) => format!("SetCast {}", c.len()),
            E::ShowObjective { index, .. } => match index {
                Some(n) => format!("ShowObjective {n}"),
                None => "ShowObjective none".into(),
            },
            E::SetWaypoint { spot, at } => match at {
                Some(t) => format!(
                    "SetWaypoint {} {} {}",
                    spot.as_deref().unwrap_or("-"),
                    t.x,
                    t.y
                ),
                None => "SetWaypoint none".into(),
            },
            E::PointAt(p) => format!("PointAt {}", hud_part_name(*p)),
            E::BotSays(b) => format!("BotSays {}", b.role),
            E::Countdown(s) => format!("Countdown {s}"),
            E::ShowSkipPrompt => "ShowSkipPrompt".into(),
            E::Finished => "Finished".into(),
        }
    }

    fn check(file: &str, at: &str, want: &Value, got: &[TutorialEffect], run: &TutorialRun) {
        let expected: Vec<&str> = want
            .get("fx")
            .and_then(Value::as_array)
            .map(|a| a.iter().map(|x| x.as_str().unwrap()).collect())
            .unwrap_or_default();
        let described: Vec<String> = got.iter().map(describe).collect();
        let matches = expected.len() == described.len()
            && expected.iter().zip(&described).all(|(x, d)| {
                if x.contains(' ') {
                    x == d
                } else {
                    d.split(' ').next() == Some(*x)
                }
            });
        assert!(
            matches,
            "{file} {at}: effects\n  want {expected:?}\n  got  {described:?}"
        );
        let step = want["step"].as_u64().unwrap() as usize;
        assert_eq!(run.step_index(), step, "{file} {at}: step");
        if let Some(done) = want.get("done").and_then(Value::as_bool) {
            assert_eq!(run.done(), done, "{file} {at}: done");
        }
    }

    fn run_vector(file: &str, v: &Value) {
        let lean = v.get("lean").and_then(Value::as_bool).unwrap_or(false);
        let start_step = v.get("startStep").and_then(Value::as_u64).unwrap_or(0) as usize;
        let mut run = TutorialRun::new(script_of(v), lean, start_step);
        let mut now = Duration::ZERO;
        let fx = run.start(now);
        check(file, "start", &v["start"], &fx, &run);
        for (i, e) in v["events"].as_array().unwrap().iter().enumerate() {
            if let Some(w) = e.get("wait").and_then(Value::as_f64) {
                now += Duration::from_millis((w * 1000.0).round() as u64);
            }
            let text = e["event"].as_str().unwrap();
            let fx = run.handle(&event(text), now);
            check(file, &format!("event {i} ({text})"), e, &fx, &run);
        }
    }

    fn parse_vector(file: &str, v: &Value) {
        for r in v["rejects"].as_array().unwrap() {
            let json = match r.get("raw") {
                Some(raw) => raw.as_str().unwrap().to_string(),
                None => r["script"].to_string(),
            };
            assert!(
                TutorialScript::parse(&json).is_err(),
                "{file}: '{}' should be refused",
                r["why"]
            );
        }
        for a in v["accepts"].as_array().unwrap() {
            if let Err(e) = TutorialScript::parse(&a["script"].to_string()) {
                panic!("{file}: '{}' should parse: {e}", a["why"]);
            }
        }
    }

    #[test]
    fn tutorial_run_passes_every_shared_vector() {
        let all = vectors();
        assert!(
            all.len() >= 8,
            "only {} vectors in {:?}",
            all.len(),
            fixtures()
        );
        for (file, v) in &all {
            if v.get("rejects").is_some() {
                parse_vector(file, v);
            } else {
                run_vector(file, v);
            }
        }
    }

    #[test]
    fn tutorial_vectors_cover_every_check_kind() {
        let mut kinds = HashSet::new();
        for (_, v) in vectors() {
            if v.get("events").is_some() {
                kinds.extend(script_of(&v).steps.iter().map(|s| s.check.kind));
            }
        }
        assert_eq!(kinds, CheckKind::ALL.into_iter().collect());
    }

    #[test]
    fn tutorial_act_grants_after_the_fight_are_none() {
        let s = script_of(&serde_json::json!({"script": "shipped"}));
        let at = |id: &str| s.steps.iter().position(|x| x.id == id).unwrap();
        assert!(TutorialRun::act_grants(&s, at("flag")).is_empty());
        assert_eq!(
            TutorialRun::act_grants(&s, at("repel")),
            ["Shield", "Repel"]
        );
        assert!(TutorialRun::act_grants(&s, 99).is_empty());
    }

    #[test]
    fn tutorial_run_past_the_end_finishes_at_once() {
        let s = script_of(&serde_json::json!({"script": "shipped"}));
        let mut run = TutorialRun::new(s, false, 99);
        assert_eq!(run.start(Duration::ZERO), [TutorialEffect::Finished]);
        assert!(run.done());
        assert!(run.handle(&TutorialEvent::Skip, Duration::ZERO).is_empty());
    }
}
