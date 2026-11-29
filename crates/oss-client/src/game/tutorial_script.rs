//! The tutorial's script (`tutorial/script.json`), as the offline browser
//! tutorial reads it: the steps, the mentor's lines, what each step reveals and
//! grants, what it checks and the bots it flies.
//!
//! The zone runs the same file for its own tutorial (dare-zone
//! `src/Dare.Arenas.Core/TutorialScript.cs`). This is a mirror of that model and
//! of its parser's rules: a script the zone refuses is refused here too, so a
//! wording or step change stays one edit to one file. The parser walks a
//! [`serde_json::Value`] rather than deriving the model, because the rules are
//! the zone's (an absent field and a wrong one differ, numbers must be whole,
//! names match in any case) and a derive would bend them.

use std::collections::BTreeMap;
use std::fmt;

use serde_json::{Map, Value};

pub use super::tutorial::HudPart;

/// What a step watches for before it moves on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CheckKind {
    /// Nothing: the step moves on after its pause.
    None,
    /// A full turn of the ship.
    Rotate,
    /// Reach a tile, within a radius.
    Reach,
    /// Fire a weapon: bullet, bomb, mine or repel.
    Weapon,
    /// Kill a number of bots, of any role.
    Kills,
    /// Kill every swarm bot, counted over the act.
    KillAll,
    SafeZone,
    /// Pick up a green.
    Green,
    /// Say something in public chat.
    PublicChat,
    ShipChange,
    /// Pick up the flag.
    Flag,
    /// Score a goal with the ball.
    BallGoal,
    /// Energy under a percent of the maximum, or a time into the step.
    EnergyBelow,
    /// Bring the flag to a spot.
    FlagHome,
}

impl CheckKind {
    /// Every kind, in the zone's order.
    pub const ALL: [CheckKind; 14] = [
        CheckKind::None,
        CheckKind::Rotate,
        CheckKind::Reach,
        CheckKind::Weapon,
        CheckKind::Kills,
        CheckKind::KillAll,
        CheckKind::SafeZone,
        CheckKind::Green,
        CheckKind::PublicChat,
        CheckKind::ShipChange,
        CheckKind::Flag,
        CheckKind::BallGoal,
        CheckKind::EnergyBelow,
        CheckKind::FlagHome,
    ];

    /// The kind's name as the zone spells it (`KillAll`); the script may use any case.
    pub fn name(self) -> &'static str {
        match self {
            CheckKind::None => "None",
            CheckKind::Rotate => "Rotate",
            CheckKind::Reach => "Reach",
            CheckKind::Weapon => "Weapon",
            CheckKind::Kills => "Kills",
            CheckKind::KillAll => "KillAll",
            CheckKind::SafeZone => "SafeZone",
            CheckKind::Green => "Green",
            CheckKind::PublicChat => "PublicChat",
            CheckKind::ShipChange => "ShipChange",
            CheckKind::Flag => "Flag",
            CheckKind::BallGoal => "BallGoal",
            CheckKind::EnergyBelow => "EnergyBelow",
            CheckKind::FlagHome => "FlagHome",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        let name = name.trim();
        Self::ALL
            .into_iter()
            .find(|k| k.name().eq_ignore_ascii_case(name))
    }
}

/// The name of a HUD part as the script spells it (`StatBox`); the script may use any case.
pub fn hud_part_name(part: HudPart) -> &'static str {
    match part {
        HudPart::Radar => "Radar",
        HudPart::Energy => "Energy",
        HudPart::Statbox => "StatBox",
        HudPart::Items => "Items",
        HudPart::Chat => "Chat",
    }
}

fn hud_part(name: &str) -> Option<HudPart> {
    let name = name.trim();
    [
        HudPart::Radar,
        HudPart::Energy,
        HudPart::Statbox,
        HudPart::Items,
        HudPart::Chat,
    ]
    .into_iter()
    .find(|p| hud_part_name(*p).eq_ignore_ascii_case(name))
}

/// A map tile, 0-1023 each way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileSpot {
    pub x: i32,
    pub y: i32,
}

/// What a step watches for. Reach and FlagHome are in tiles round `x`/`y`,
/// which the parser fills from the named `spot` when the check names one.
/// EnergyBelow: under `count` percent of the maximum, or `or_after_seconds`
/// into the step. Kills: `count` kills, or `or_after_seconds` into the step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TutorialCheck {
    pub kind: CheckKind,
    pub x: i32,
    pub y: i32,
    pub radius: i32,
    /// bullet, bomb, mine or repel, for a Weapon check.
    pub weapon: Option<String>,
    pub count: i32,
    pub or_after_seconds: i32,
    pub spot: Option<String>,
}

/// A bot a step needs: role `target`, `swarm` or `teammate`, seat `in` or
/// `spec`, its brain's script, and where it is placed as it takes its seat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CastLine {
    pub role: String,
    pub seat: String,
    pub script: String,
    pub at: Option<TileSpot>,
}

/// A line one of the step's bots says in public chat as the step starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotLine {
    pub role: String,
    pub text: String,
}

/// One mentor line. `index` is global in file order (the steps' lines, then
/// the prompts); `id` is set only for prompts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TutorialLine {
    pub index: usize,
    /// Plain ASCII, with `{action}` placeholders ([`for_keys`]).
    pub text: String,
    pub id: Option<String>,
}

/// One step of the tutorial.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TutorialStep {
    pub id: String,
    pub act: i32,
    pub lines: Vec<TutorialLine>,
    pub reveal: Vec<HudPart>,
    pub grant: Vec<String>,
    pub engine_off: bool,
    pub check: TutorialCheck,
    pub pause_seconds: i32,
    pub cast: Vec<CastLine>,
    pub lean_cast: Vec<CastLine>,
    /// Where the player is warped as the step starts.
    pub warp_player: Option<TileSpot>,
    /// The objective line, with `{action}` placeholders.
    pub objective: Option<String>,
    /// The spot the waypoint marks, a name in [`TutorialScript::spots`].
    pub waypoint: Option<String>,
    /// The HUD part an arrow points at.
    pub point: Option<HudPart>,
    /// Where the player is warped when they skip the step.
    pub warp_on_skip: Option<TileSpot>,
    pub bot_say: Option<BotLine>,
    /// What a cast bot says when the player completes the step (not when it is skipped).
    pub bot_reply: Option<BotLine>,
    /// A countdown shown as the step starts; 0 for none.
    pub countdown_seconds: i32,
}

/// The whole script. `prompts` are the lines outside the step flow (skip,
/// death...); `spots` are the map's named places.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TutorialScript {
    pub mentor_name: String,
    pub continuum_keys: BTreeMap<String, String>,
    pub steps: Vec<TutorialStep>,
    pub prompts: Vec<TutorialLine>,
    pub spots: BTreeMap<String, TileSpot>,
    /// The acts' titles (`"acts": {"1": "CONTROLS"}`), shown over the browser
    /// training's step dots. Optional: each key is an act some step has, each
    /// title plain ASCII of at most [`MAX_ACT_TITLE`] characters.
    pub acts: BTreeMap<i32, String>,
    /// The enemy base's door, as the corners of the tiles bricked over while the
    /// fight has the engines off (`"doorWall": {"from": "x y", "to": "x y"}`), so
    /// the player can't drift out. Rows from.y to to.y, columns from.x to to.x.
    pub door_wall: Option<(TileSpot, TileSpot)>,
}

/// Longest act title.
pub const MAX_ACT_TITLE: usize = 24;

/// Why a script was refused, worded as the zone words it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptError(pub String);

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ScriptError {}

type Parsed<T> = Result<T, ScriptError>;

const WEAPONS: [&str; 4] = ["bullet", "bomb", "mine", "repel"];
const ROLES: [&str; 3] = ["target", "swarm", "teammate"];

/// `text` with each `{action}` replaced by `key_for(action)`. A placeholder
/// whose key comes back empty (no such action) stays as written.
pub fn for_keys(text: &str, key_for: impl Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let name_len = after
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(after.len());
        if name_len > 0 && after[name_len..].starts_with('}') {
            let key = key_for(&after[..name_len]);
            if key.is_empty() {
                out.push_str(&rest[open..open + name_len + 2]);
            } else {
                out.push_str(&key);
            }
            rest = &after[name_len + 1..];
        } else {
            out.push('{');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

impl TutorialScript {
    /// Every line, the steps' then the prompts, in index order.
    // The zone's model has it (its LVZ line images); the training doesn't need it.
    #[allow(dead_code)]
    pub fn all_lines(&self) -> impl Iterator<Item = &TutorialLine> {
        self.steps
            .iter()
            .flat_map(|s| s.lines.iter())
            .chain(self.prompts.iter())
    }

    /// The objective index of a step: its place among the steps that have an
    /// objective (the first such step is 0); `None` when it has none.
    pub fn objective_index(&self, step: usize) -> Option<usize> {
        self.steps.get(step)?.objective.as_ref()?;
        Some(
            self.steps[..step]
                .iter()
                .filter(|s| s.objective.is_some())
                .count(),
        )
    }

    /// The first step of `act`, or `None` when the script has no such act.
    // For starting at an act (`?tutorial swarm`), which the training doesn't offer yet.
    #[allow(dead_code)]
    pub fn first_step_of_act(&self, act: i32) -> Option<usize> {
        self.steps.iter().position(|s| s.act == act)
    }

    /// Reads a script, refusing one the zone would refuse.
    pub fn parse(json: &str) -> Parsed<Self> {
        let root: Value =
            serde_json::from_str(json).map_err(|e| ScriptError(format!("tutorial script: {e}")))?;
        let mentor_name = text(&root, "mentor", "script")?;

        let mut continuum_keys = BTreeMap::new();
        if let Some(Value::Object(keys)) = root.get("continuumKeys") {
            for (name, value) in keys {
                match value {
                    Value::String(k) => continuum_keys.insert(name.clone(), k.clone()),
                    _ => return Err(bad("continuumKeys", &format!("'{name}' must be text"))),
                };
            }
        }

        let mut spots = BTreeMap::new();
        if let Some(Value::Object(sp)) = root.get("spots") {
            for name in sp.keys() {
                if name.trim().is_empty() {
                    return Err(bad("spots", "empty spot name"));
                }
                let at = spot(sp, name, "spots")?.expect("the key is there");
                spots.insert(name.clone(), at);
            }
        }

        let door_wall = match root.get("doorWall") {
            None => None,
            Some(Value::Object(dw)) => {
                let from =
                    spot(dw, "from", "doorWall")?.ok_or_else(|| bad("doorWall", "needs from"))?;
                let to = spot(dw, "to", "doorWall")?.ok_or_else(|| bad("doorWall", "needs to"))?;
                if to.x < from.x || to.y < from.y || to.x - from.x > 30 || to.y - from.y > 3 {
                    return Err(bad(
                        "doorWall",
                        "to must be right of and below from, at most 31 tiles wide and 4 rows",
                    ));
                }
                Some((from, to))
            }
            Some(_) => {
                return Err(bad(
                    "doorWall",
                    "must be {\"from\": \"x y\", \"to\": \"x y\"}",
                ));
            }
        };

        let mut index = 0;
        let mut steps: Vec<TutorialStep> = Vec::new();
        for s in arr(&root, "steps", "script")? {
            let step = parse_step(s, &spots, &mut index)?;
            if steps.iter().any(|x| x.id == step.id) {
                return Err(bad(&step.id, "duplicate step id"));
            }
            steps.push(step);
        }

        let mut prompts: Vec<TutorialLine> = Vec::new();
        if let Some(Value::Array(pa)) = root.get("prompts") {
            for p in pa {
                let id = text(p, "id", "a prompt")?;
                if prompts.iter().any(|x| x.id.as_deref() == Some(&id)) {
                    return Err(bad(&id, "duplicate prompt id"));
                }
                let line = line_text(p.get("text"), &id, "line")?;
                prompts.push(TutorialLine {
                    index,
                    text: line,
                    id: Some(id),
                });
                index += 1;
            }
        }

        let acts = act_titles(&root, &steps)?;
        Ok(TutorialScript {
            mentor_name,
            continuum_keys,
            steps,
            prompts,
            spots,
            acts,
            door_wall,
        })
    }
}

fn parse_step(
    s: &Value,
    spots: &BTreeMap<String, TileSpot>,
    index: &mut usize,
) -> Parsed<TutorialStep> {
    let id = text(s, "id", "a step")?;
    // `text` refused anything but an object
    let o = s.as_object().expect("a step is an object");
    let mut lines = Vec::new();
    for l in arr(s, "lines", &id)? {
        lines.push(TutorialLine {
            index: *index,
            text: line_text(Some(l), &id, "line")?,
            id: None,
        });
        *index += 1;
    }
    if lines.is_empty() {
        return Err(bad(&id, "has no lines"));
    }
    let reveal = opt(o, "reveal")
        .map(|e| hud_part(e).ok_or_else(|| bad(&id, &format!("unknown reveal '{e}'"))))
        .collect::<Parsed<Vec<_>>>()?;
    let grant = opt(o, "grant")
        .map(|e| {
            if e.trim().is_empty() {
                Err(bad(&id, "empty grant"))
            } else {
                Ok(e.to_string())
            }
        })
        .collect::<Parsed<Vec<_>>>()?;
    let waypoint = match o.get("waypoint") {
        Some(wp) => Some(spot_name(wp, spots, &id, "waypoint")?),
        None => None,
    };
    let point = match o.get("point") {
        Some(pt) => {
            let name = pt.as_str().unwrap_or("");
            Some(
                hud_part(name)
                    .ok_or_else(|| bad(&id, &format!("unknown point '{}'", shown(pt))))?,
            )
        }
        None => None,
    };
    let countdown_seconds = if o.contains_key("countdownSeconds") {
        int(o, "countdownSeconds", &id)?
    } else {
        0
    };
    if countdown_seconds < 0 {
        return Err(bad(&id, "countdownSeconds must be 0 or more"));
    }
    let act = int(o, "act", &id)?;
    let engine_off = matches!(o.get("engineOff"), Some(Value::Bool(true)));
    let check = parse_check(o, &id, spots)?;
    let pause_seconds = if o.contains_key("pauseSeconds") {
        int(o, "pauseSeconds", &id)?
    } else {
        0
    };
    let cast = parse_cast(o, "cast", &id)?;
    let lean_cast = parse_cast(o, "leanCast", &id)?;
    let warp_player = spot(o, "warpPlayer", &id)?;
    let objective = match o.get("objective") {
        Some(ob) => Some(line_text(Some(ob), &id, "objective")?),
        None => None,
    };
    let warp_on_skip = spot(o, "warpOnSkip", &id)?;
    let bot_say = parse_bot_say(o, &id, "botSay")?;
    let bot_reply = parse_bot_say(o, &id, "botReply")?;
    Ok(TutorialStep {
        id,
        act,
        lines,
        reveal,
        grant,
        engine_off,
        check,
        pause_seconds,
        cast,
        lean_cast,
        warp_player,
        objective,
        waypoint,
        point,
        warp_on_skip,
        bot_say,
        bot_reply,
        countdown_seconds,
    })
}

fn parse_check(
    s: &Map<String, Value>,
    id: &str,
    spots: &BTreeMap<String, TileSpot>,
) -> Parsed<TutorialCheck> {
    let c = match s.get("check") {
        Some(c @ Value::Object(_)) => c,
        _ => return Err(bad(id, "missing check")),
    };
    let kind_name = text(c, "kind", id)?;
    let kind = CheckKind::from_name(&kind_name)
        .ok_or_else(|| bad(id, &format!("unknown check '{kind_name}'")))?;
    let c = c.as_object().expect("the check is an object");
    let weapon = c.get("weapon").and_then(Value::as_str).map(str::to_string);
    if kind == CheckKind::Weapon && !weapon.as_deref().is_some_and(|w| WEAPONS.contains(&w)) {
        return Err(bad(id, "weapon check needs weapon bullet|bomb|mine|repel"));
    }
    let n = |name: &str| -> Parsed<i32> {
        if c.contains_key(name) {
            int(c, name, id)
        } else {
            Ok(0)
        }
    };
    let count = n("count")?;
    if kind == CheckKind::Kills && count < 1 {
        return Err(bad(id, "kills check needs count"));
    }
    if kind == CheckKind::EnergyBelow && !(1..=99).contains(&count) {
        return Err(bad(id, "energybelow check needs count 1-99 (percent)"));
    }
    let lower = kind.name().to_ascii_lowercase();
    let (mut x, mut y, mut spot) = (n("x")?, n("y")?, None);
    if let Some(sp) = c.get("spot") {
        let name = spot_name(sp, spots, id, &format!("{lower} spot"))?;
        let at = spots[&name];
        (x, y) = (at.x, at.y);
        spot = Some(name);
    }
    let radius = n("radius")?;
    if matches!(kind, CheckKind::Reach | CheckKind::FlagHome) && radius < 1 {
        return Err(bad(id, &format!("{lower} check needs radius")));
    }
    if kind == CheckKind::FlagHome && spot.is_none() {
        return Err(bad(id, "flaghome check needs spot"));
    }
    Ok(TutorialCheck {
        kind,
        x,
        y,
        radius,
        weapon,
        count,
        or_after_seconds: n("orAfterSeconds")?,
        spot,
    })
}

fn parse_cast(s: &Map<String, Value>, name: &str, id: &str) -> Parsed<Vec<CastLine>> {
    let Some(Value::Array(a)) = s.get(name) else {
        return Ok(Vec::new());
    };
    let mut list = Vec::new();
    for c in a {
        let role = text(c, "role", id)?;
        if !ROLES.contains(&role.as_str()) {
            return Err(bad(id, &format!("unknown cast role '{role}'")));
        }
        let seat = text(c, "seat", id)?;
        if seat != "in" && seat != "spec" {
            return Err(bad(id, &format!("unknown cast seat '{seat}'")));
        }
        let script = text(c, "script", id)?;
        let at = spot(c.as_object().expect("a cast line is an object"), "at", id)?;
        list.push(CastLine {
            role,
            seat,
            script,
            at,
        });
    }
    Ok(list)
}

fn parse_bot_say(s: &Map<String, Value>, id: &str, key: &str) -> Parsed<Option<BotLine>> {
    let Some(b) = s.get(key) else {
        return Ok(None);
    };
    let field = |n: &str| {
        b.get(n)
            .and_then(Value::as_str)
            .filter(|v| !v.trim().is_empty())
    };
    let (Some(role), Some(_)) = (field("role"), field("text")) else {
        return Err(bad(id, &format!("{key} needs role and text")));
    };
    if !ROLES.contains(&role) {
        return Err(bad(id, &format!("unknown {key} role '{role}'")));
    }
    Ok(Some(BotLine {
        role: role.to_string(),
        text: line_text(b.get("text"), id, &format!("{key} text"))?,
    }))
}

fn spot_name(
    e: &Value,
    spots: &BTreeMap<String, TileSpot>,
    id: &str,
    what: &str,
) -> Parsed<String> {
    let name = e.as_str().unwrap_or("");
    if spots.contains_key(name) {
        Ok(name.to_string())
    } else {
        Err(bad(id, &format!("{what} '{name}' is not a spot")))
    }
}

/// An optional `"x y"` tile, each 0-1023 in plain digits.
fn spot(e: &Map<String, Value>, name: &str, id: &str) -> Parsed<Option<TileSpot>> {
    let Some(v) = e.get(name) else {
        return Ok(None);
    };
    let tile = |p: &str| -> Option<i32> {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        p.parse::<i32>().ok().filter(|n| (0..=1023).contains(n))
    };
    let parts: Vec<&str> = v
        .as_str()
        .map(|s| s.split(' ').filter(|p| !p.is_empty()).collect())
        .unwrap_or_default();
    match parts[..] {
        [x, y] => match (tile(x), tile(y)) {
            (Some(x), Some(y)) => Ok(Some(TileSpot { x, y })),
            _ => Err(bad(id, &format!("{name} must be \"x y\", tiles 0-1023"))),
        },
        _ => Err(bad(id, &format!("{name} must be \"x y\", tiles 0-1023"))),
    }
}

/// The strings of an optional array (anything else in it reads as empty);
/// nothing when it is absent or not an array.
fn opt<'a>(s: &'a Map<String, Value>, name: &str) -> impl Iterator<Item = &'a str> {
    s.get(name)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|e| e.as_str().unwrap_or(""))
}

fn arr<'a>(e: &'a Value, name: &str, at: &str) -> Parsed<&'a Vec<Value>> {
    e.get(name)
        .and_then(Value::as_array)
        .ok_or_else(|| bad(at, &format!("missing '{name}' array")))
}

/// A field of an object that is non-blank text.
fn text(e: &Value, name: &str, at: &str) -> Parsed<String> {
    match e.as_object().and_then(|o| o.get(name)) {
        Some(Value::String(v)) if !v.trim().is_empty() => Ok(v.clone()),
        _ => Err(bad(at, &format!("missing {name}"))),
    }
}

/// A field that is a whole number that fits 32 bits.
fn int(e: &Map<String, Value>, name: &str, at: &str) -> Parsed<i32> {
    e.get(name)
        .and_then(Value::as_i64)
        .and_then(|n| i32::try_from(n).ok())
        .ok_or_else(|| bad(at, &format!("{name} must be a number")))
}

/// Chat is single-byte text, and a line is one speech bubble: non-blank
/// printable ASCII.
fn line_text(l: Option<&Value>, at: &str, what: &str) -> Parsed<String> {
    match l {
        Some(Value::String(t))
            if !t.trim().is_empty() && t.bytes().all(|b| (b' '..=b'~').contains(&b)) =>
        {
            Ok(t.clone())
        }
        _ => Err(bad(
            at,
            &format!("{what} must be non-empty plain ASCII text"),
        )),
    }
}

/// The script's act titles, as the zone reads them.
fn act_titles(root: &Value, steps: &[TutorialStep]) -> Parsed<BTreeMap<i32, String>> {
    let mut acts = BTreeMap::new();
    let Some(a) = root.get("acts") else {
        return Ok(acts);
    };
    let Value::Object(entries) = a else {
        return Err(bad("acts", "must be an object of act number to title"));
    };
    for (name, value) in entries {
        // digits only, as .NET's int.TryParse with NumberStyles.None takes them
        let act = (!name.is_empty() && name.bytes().all(|b| b.is_ascii_digit()))
            .then(|| name.parse::<i32>().ok())
            .flatten()
            .filter(|act| steps.iter().any(|s| s.act == *act))
            .ok_or_else(|| bad("acts", &format!("'{name}' is not an act of the steps")))?;
        let title = line_text(Some(value), "acts", &format!("act {act}'s title"))?;
        if title.chars().count() > MAX_ACT_TITLE {
            return Err(bad(
                "acts",
                &format!("act {act}'s title is longer than {MAX_ACT_TITLE} characters"),
            ));
        }
        acts.insert(act, title);
    }
    Ok(acts)
}

/// A value as the zone's message shows it: a string's text, else its JSON.
fn shown(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_string)
}

fn bad(at: &str, why: &str) -> ScriptError {
    ScriptError(format!("tutorial script: '{at}' {why}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shipped() -> TutorialScript {
        let text = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/tutorial/script.json"
        ))
        .expect("the shipped script fixture");
        TutorialScript::parse(&text).expect("the shipped script parses")
    }

    #[test]
    fn tutorial_script_titles_every_act() {
        let s = shipped();
        let acts: Vec<i32> = s.acts.keys().copied().collect();
        let mut stepped: Vec<i32> = s.steps.iter().map(|x| x.act).collect();
        stepped.dedup();
        assert_eq!(acts, stepped);
        assert_eq!(s.acts[&1], "CONTROLS");
        assert_eq!(s.acts[&2], "THE AMBUSH");
        assert_eq!(s.acts[&3], "OBJECTIVES");
    }

    #[test]
    fn tutorial_script_parses_the_shipped_script() {
        let s = shipped();
        assert_eq!(s.mentor_name, "Vex");
        assert_eq!(s.steps.len(), 20);
        assert_eq!(s.continuum_keys["gun"], "Ctrl");
        assert_eq!(s.spots["home"], TileSpot { x: 450, y: 556 });
        let flag = &s.steps[s.steps.iter().position(|x| x.id == "flag").unwrap()];
        assert_eq!(flag.check.kind, CheckKind::FlagHome);
        assert_eq!(
            (flag.check.x, flag.check.y, flag.check.radius),
            (450, 556, 5)
        );
        let ambush = s.steps.iter().find(|x| x.id == "ambush").unwrap();
        assert!(ambush.engine_off);
        assert_eq!(ambush.cast.len(), 5);
        assert_eq!(ambush.lean_cast.len(), 1);
        assert_eq!(ambush.cast[0].at, Some(TileSpot { x: 441, y: 434 }));
        assert_eq!(ambush.reveal, [HudPart::Radar]);
        let mission = s.steps.iter().find(|x| x.id == "mission").unwrap();
        assert_eq!(mission.warp_on_skip, Some(TileSpot { x: 450, y: 455 }));
        let chat = s.steps.iter().find(|x| x.id == "chat").unwrap();
        assert!(chat.bot_say.is_none());
        assert_eq!(chat.bot_reply.as_ref().unwrap().role, "teammate");
        // indexes run on through the prompts
        let lines: Vec<usize> = s.all_lines().map(|l| l.index).collect();
        assert_eq!(lines, (0..lines.len()).collect::<Vec<_>>());
        assert_eq!(s.prompts[0].id.as_deref(), Some("skip_popup"));
        assert_eq!(s.objective_index(0), None);
        assert_eq!(s.objective_index(1), Some(0));
        assert_eq!(s.first_step_of_act(2), Some(6));
        assert_eq!(s.first_step_of_act(9), None);
        assert_eq!(
            s.door_wall,
            Some((TileSpot { x: 447, y: 458 }, TileSpot { x: 453, y: 459 }))
        );
    }

    #[test]
    fn tutorial_script_door_wall_is_checked_as_the_zone_checks_it() {
        let with = |dw: &str| {
            TutorialScript::parse(&format!(
                r#"{{"mentor": "Vex", "doorWall": {dw}, "steps": [{{"id": "a", "act": 1, "lines": ["hi"], "check": {{"kind": "none"}}}}]}}"#
            ))
        };
        assert_eq!(
            with(r#"{"from": "1 2", "to": "3 2"}"#).unwrap().door_wall,
            Some((TileSpot { x: 1, y: 2 }, TileSpot { x: 3, y: 2 }))
        );
        for bad in [
            r#""1 2""#,
            r#"{"from": "1 2"}"#,
            r#"{"from": "5 2", "to": "3 2"}"#,
            r#"{"from": "1 2", "to": "3 9"}"#,
            r#"{"from": "1 2", "to": "40 2"}"#,
        ] {
            let err = with(bad).unwrap_err().to_string();
            assert!(
                err.starts_with("tutorial script: 'doorWall' "),
                "{bad}: {err}"
            );
        }
    }

    #[test]
    fn tutorial_for_keys_fills_known_placeholders_only() {
        let key = |a: &str| match a {
            "gun" => "Ctrl".to_string(),
            "left" => "Left".to_string(),
            _ => String::new(),
        };
        assert_eq!(
            for_keys("{left} turns, {gun} fires, {nope} stays", key),
            "Left turns, Ctrl fires, {nope} stays"
        );
        assert_eq!(for_keys("{{gun}} {} {gun", key), "{Ctrl} {} {gun");
        assert_eq!(for_keys("no keys", key), "no keys");
    }

    #[test]
    fn tutorial_script_refuses_a_bad_script_with_the_zones_words() {
        let err = TutorialScript::parse(
            r#"{"mentor": "Vex", "steps": [{"id": "a", "act": 1, "lines": ["hi"]}]}"#,
        )
        .unwrap_err();
        assert_eq!(err.to_string(), "tutorial script: 'a' missing check");
    }
}
