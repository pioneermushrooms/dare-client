//! The zone's in-game tutorial, as browser play shows it.
//!
//! A zone that runs a tutorial talks to a client that said it can show one (the
//! `?tutorialclient` command, sent on every arena entry by the browser build) in
//! hint lines: arena messages to that one player that start with [`PREFIX`]. They
//! are the page's, which draws the mentor's box and its buttons, so they never
//! reach the chat log. The game acts on three itself: `reveal` and `point` glow
//! round a part of the HUD, and `waypoint` puts an arrow at the screen's edge (a
//! marker once the spot is on screen) and a dot on the radar; the page draws the
//! rest, `objective` and `countdown` among them. Each `say` also
//! arrives as an ordinary arena message, which stays in the chat as the
//! scroll-back copy.
//!
//! The page answers with [`queue_command`] (its Skip, Leave, Try and arena
//! buttons), which the game sends as if typed, and asks [`key_for`] for the keys
//! the player has, to fill the `{action}` placeholders in a hint's text.

use std::collections::VecDeque;
use std::sync::Mutex;

use oss_session::chat_type;

use super::chat::{ChatLog, Message};
use super::input::{Action, Bindings};

/// What every hint line starts with.
pub const PREFIX: &str = "~tut~ ";

/// Tells the zone, on entering an arena, that this client shows hint lines and
/// can run the training offline: the zone then answers `?tutorial` with
/// [`Hint::Offline`] rather than a run of its own.
pub const CLIENT_COMMAND: &str = "?tutorialclient offline";

/// A part of the HUD the tutorial uncovers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HudPart {
    Radar,
    Energy,
    Statbox,
    /// The item and weapon icons down both sides.
    Items,
    Chat,
}

impl HudPart {
    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "radar" => HudPart::Radar,
            "energy" => HudPart::Energy,
            "statbox" => HudPart::Statbox,
            "items" => HudPart::Items,
            "chat" => HudPart::Chat,
            _ => return None,
        })
    }
}

/// A prompt the page shows with a button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prompt {
    /// A step is taking a while: Skip is pointed out.
    Skip,
    /// "Try the tutorial", for a newcomer it was not started for.
    Try,
}

/// One hint line, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hint {
    /// The mentor's line for step `step` of `of`; `text` keeps its `{action}`
    /// placeholders.
    Say {
        step: u32,
        of: u32,
        text: String,
    },
    /// That part of the HUD has just been uncovered.
    Reveal(HudPart),
    Prompt(Prompt),
    /// The tutorial is over and the zone is about to move the player on; with
    /// `list` the page offers its arena chooser.
    End {
        list: bool,
    },
    /// What the player is to do now; `text` keeps its `{action}` placeholders,
    /// and an empty one clears it. The page's.
    Objective(String),
    /// Where to fly, as a map tile; `None` (`waypoint none`) clears it.
    Waypoint(Option<(u16, u16)>),
    /// Look at that part of the HUD: it glows as a reveal does, as often as told.
    Point(HudPart),
    /// The run ends in this many seconds. The page's.
    Countdown(u32),
    /// Offline training: step `step` of `of`, in the act titled `act`, for the
    /// page's step dots. The page's.
    Steps {
        step: u32,
        of: u32,
        act: String,
    },
    /// Offline training: the actions (`gun`, `left`...) whose keys the page's
    /// keycap strip shows; none clears it. The page's.
    Keys(Vec<String>),
    /// The page's welcome card.
    Welcome,
    /// Offline training: the run is over and the page shows its end card.
    Finished,
    /// The zone asks the page to start the offline training (its answer to
    /// `?tutorial` from a client that can run it). The page's.
    Offline,
}

/// Tiles across (and down) a map.
const MAP_TILES: u16 = 1024;

/// Reads a hint line (with its [`PREFIX`]). Anything else, or a hint this
/// client doesn't know, is `None`.
pub fn parse_hint(text: &str) -> Option<Hint> {
    let body = text.strip_prefix(PREFIX)?;
    let (word, rest) = body.split_once(' ').unwrap_or((body, ""));
    match word {
        "say" => {
            let (count, text) = rest.split_once(' ').unwrap_or((rest, ""));
            let (step, of) = count.split_once('/')?;
            let (step, of) = (step.parse().ok()?, of.parse().ok()?);
            if step == 0 || step > of {
                return None;
            }
            Some(Hint::Say {
                step,
                of,
                text: text.to_string(),
            })
        }
        "reveal" => HudPart::from_name(rest).map(Hint::Reveal),
        "prompt" => match rest {
            "skip" => Some(Hint::Prompt(Prompt::Skip)),
            "try" => Some(Hint::Prompt(Prompt::Try)),
            _ => None,
        },
        "end" => match rest {
            "list" => Some(Hint::End { list: true }),
            "none" => Some(Hint::End { list: false }),
            _ => None,
        },
        "objective" => Some(Hint::Objective(rest.to_string())),
        "waypoint" => {
            if rest == "none" {
                return Some(Hint::Waypoint(None));
            }
            let (x, y) = rest.split_once(' ')?;
            let tile = |v: &str| v.parse::<u16>().ok().filter(|t| *t < MAP_TILES);
            Some(Hint::Waypoint(Some((tile(x)?, tile(y)?))))
        }
        "point" => HudPart::from_name(rest).map(Hint::Point),
        "countdown" => rest.parse().ok().map(Hint::Countdown),
        "steps" => {
            let mut words = rest.splitn(3, ' ');
            let step: u32 = words.next()?.parse().ok()?;
            let of: u32 = words.next()?.parse().ok()?;
            let act = words.next().unwrap_or("").to_string();
            (step >= 1 && step <= of).then_some(Hint::Steps { step, of, act })
        }
        "keys" => Some(Hint::Keys(
            rest.split_whitespace().map(str::to_string).collect(),
        )),
        "welcome" if rest.is_empty() => Some(Hint::Welcome),
        "finished" if rest.is_empty() => Some(Hint::Finished),
        "offline" if rest.is_empty() => Some(Hint::Offline),
        _ => None,
    }
}

/// Whether a line from the zone is a hint line: an arena message with no
/// sender, starting with [`PREFIX`]. A player can't send one.
pub fn is_hint_line(kind: u8, sender: Option<&str>, text: &str) -> bool {
    kind == chat_type::ARENA && sender.is_none() && text.starts_with(PREFIX)
}

/// Puts a line that arrived in the chat log, unless it is a hint line, which is
/// handed back instead for the page.
pub fn log_or_hint(
    log: &mut ChatLog,
    kind: u8,
    sender: Option<String>,
    text: String,
) -> Option<String> {
    if is_hint_line(kind, sender.as_deref(), &text) {
        return Some(text);
    }
    log::debug!("message: {text}");
    log.push(Message::received(kind, sender, text));
    None
}

/// Longest arena name the page may ask to go to (the server's own limit is 15).
const MAX_ARENA: usize = 16;

/// The only lines the page may hand the game: `?skip`, `?leave`, `?tutorial`,
/// `?tutorial done` (the offline training was finished or skipped while signed
/// out, so the zone records it once the pilot is in) and `?go <arena>` for the
/// zone, and the offline training's buttons `skip`, `leave`, `again` and `fly`.
/// Anything else is `None`.
pub fn accept_command(cmd: &str) -> Option<String> {
    let cmd = cmd.trim();
    match cmd {
        "?skip" | "?leave" | "?tutorial" | "?tutorial done" | "skip" | "leave" | "again"
        | "fly" => {
            return Some(cmd.to_string());
        }
        _ => {}
    }
    let arena = cmd.strip_prefix("?go ")?;
    let ok = !arena.is_empty()
        && arena.chars().count() <= MAX_ARENA
        && arena.chars().all(|c| c.is_ascii_alphanumeric() || c == '#');
    ok.then(|| format!("?go {arena}"))
}

/// What a page command is sent to the zone as: the training's buttons as the
/// zone's commands (`skip` is `?skip`, `again` is `?tutorial`), `fly` as
/// nothing (the zone's run ends by itself).
pub fn zone_command(cmd: &str) -> Option<String> {
    Some(match cmd {
        "skip" => "?skip".to_string(),
        "leave" => "?leave".to_string(),
        "again" => "?tutorial".to_string(),
        "fly" => return None,
        other => other.to_string(),
    })
}

/// Lines the page asked for, oldest first, until the game sends them.
static COMMANDS: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

/// The key table in use, for [`key_for`]. `None` until a game has started.
static KEYS: Mutex<Option<Bindings>> = Mutex::new(None);

/// Queues one of the page's commands (see [`accept_command`]) for the game to
/// send on its next update.
// Called by the page in browser play.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub fn queue_command(cmd: &str) -> Result<(), String> {
    let line = accept_command(cmd).ok_or_else(|| {
        format!(
            "{cmd:?} is not a tutorial command (?skip, ?leave, ?tutorial, ?tutorial done, ?go <arena>, skip, leave, again or fly)"
        )
    })?;
    COMMANDS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push_back(line);
    Ok(())
}

/// Takes every queued command, oldest first.
pub fn take_commands() -> Vec<String> {
    COMMANDS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .drain(..)
        .collect()
}

/// Keeps the key table [`key_for`] reads in step with the game's.
// Only browser play has a page to ask.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub fn note_keys(bindings: &Bindings) {
    let mut keys = KEYS.lock().unwrap_or_else(|e| e.into_inner());
    if keys.as_ref() != Some(bindings) {
        *keys = Some(bindings.clone());
    }
}

/// How the player's keys for `action` (an [`Action::name`], e.g. `gun`) read,
/// the defaults before a game has started; empty for an action there is no
/// such thing as.
// Called by the page in browser play.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub fn key_for(action: &str) -> String {
    let Some(action) = Action::from_name(action) else {
        return String::new();
    };
    let keys = KEYS.lock().unwrap_or_else(|e| e.into_inner());
    match keys.as_ref() {
        Some(b) => b.label(action),
        None => Bindings::default().label(action),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tutorial_reads_a_say_line_with_its_placeholders() {
        assert_eq!(
            parse_hint("~tut~ say 3/20 Press {gun} to fire. Then {bomb}."),
            Some(Hint::Say {
                step: 3,
                of: 20,
                text: "Press {gun} to fire. Then {bomb}.".into()
            })
        );
        assert_eq!(
            parse_hint("~tut~ say 20/20 Done"),
            Some(Hint::Say {
                step: 20,
                of: 20,
                text: "Done".into()
            })
        );
    }

    #[test]
    fn tutorial_reads_reveal_prompt_and_end() {
        for (name, part) in [
            ("radar", HudPart::Radar),
            ("energy", HudPart::Energy),
            ("statbox", HudPart::Statbox),
            ("items", HudPart::Items),
            ("chat", HudPart::Chat),
        ] {
            assert_eq!(
                parse_hint(&format!("~tut~ reveal {name}")),
                Some(Hint::Reveal(part))
            );
        }
        assert_eq!(
            parse_hint("~tut~ prompt skip"),
            Some(Hint::Prompt(Prompt::Skip))
        );
        assert_eq!(
            parse_hint("~tut~ prompt try"),
            Some(Hint::Prompt(Prompt::Try))
        );
        assert_eq!(parse_hint("~tut~ end list"), Some(Hint::End { list: true }));
        assert_eq!(
            parse_hint("~tut~ end none"),
            Some(Hint::End { list: false })
        );
    }

    #[test]
    fn tutorial_reads_the_zones_ask_to_train_offline() {
        assert_eq!(parse_hint("~tut~ offline"), Some(Hint::Offline));
        assert_eq!(parse_hint("~tut~ offline now"), None);
        assert_eq!(parse_hint("~tut~ welcome"), Some(Hint::Welcome));
        assert_eq!(parse_hint("~tut~ finished"), Some(Hint::Finished));
    }

    #[test]
    fn the_browser_says_it_can_train_offline() {
        // the zone's capability token (TutorialHint.CapOffline): only such a
        // client gets `~tut~ offline` for `?tutorial`
        assert_eq!(CLIENT_COMMAND, "?tutorialclient offline");
    }

    #[test]
    fn tutorial_reads_objective_waypoint_point_and_countdown() {
        assert_eq!(
            parse_hint("~tut~ objective Shoot down the target: {gun}"),
            Some(Hint::Objective("Shoot down the target: {gun}".into()))
        );
        // The clear has no text, and no trailing space.
        assert_eq!(
            parse_hint("~tut~ objective"),
            Some(Hint::Objective(String::new()))
        );
        assert_eq!(
            parse_hint("~tut~ waypoint 450 440"),
            Some(Hint::Waypoint(Some((450, 440))))
        );
        assert_eq!(
            parse_hint("~tut~ waypoint 0 1023"),
            Some(Hint::Waypoint(Some((0, 1023))))
        );
        assert_eq!(
            parse_hint("~tut~ waypoint none"),
            Some(Hint::Waypoint(None))
        );
        for (name, part) in [
            ("radar", HudPart::Radar),
            ("energy", HudPart::Energy),
            ("statbox", HudPart::Statbox),
            ("items", HudPart::Items),
            ("chat", HudPart::Chat),
        ] {
            assert_eq!(
                parse_hint(&format!("~tut~ point {name}")),
                Some(Hint::Point(part))
            );
        }
        assert_eq!(parse_hint("~tut~ countdown 10"), Some(Hint::Countdown(10)));
        assert_eq!(parse_hint("~tut~ countdown 0"), Some(Hint::Countdown(0)));
    }

    #[test]
    fn tutorial_junk_is_not_a_hint() {
        for junk in [
            "",
            "say 1/2 hi",
            "~tut~",
            "~tut~ ",
            "~tut~say 1/2 hi",
            "~tut~ say",
            "~tut~ say 1 hi",
            "~tut~ say 0/2 hi",
            "~tut~ say 3/2 hi",
            "~tut~ say a/b hi",
            "~tut~ say -1/2 hi",
            "~tut~ reveal",
            "~tut~ reveal map",
            "~tut~ reveal radar extra",
            "~tut~ prompt",
            "~tut~ prompt later",
            "~tut~ end",
            "~tut~ end maybe",
            "~tut~ dance",
            "~tut~ waypoint",
            "~tut~ waypoint 450",
            "~tut~ waypoint 450 440 1",
            "~tut~ waypoint a b",
            "~tut~ waypoint -1 2",
            "~tut~ waypoint 1024 2",
            "~tut~ waypoint nowhere",
            "~tut~ point",
            "~tut~ point map",
            "~tut~ countdown",
            "~tut~ countdown soon",
            "~tut~ countdown -1",
            "~tut~ countdown 1.5",
            "Vex: Press Ctrl to fire.",
        ] {
            assert_eq!(parse_hint(junk), None, "{junk:?}");
        }
    }

    fn logged(log: &ChatLog) -> Vec<String> {
        log.lines(200, 50).into_iter().map(|l| l.text).collect()
    }

    #[test]
    fn tutorial_hint_lines_are_not_logged() {
        let mut log = ChatLog::default();
        let hint = log_or_hint(
            &mut log,
            chat_type::ARENA,
            None,
            "~tut~ say 1/20 Press {gun}".into(),
        );
        assert_eq!(hint.as_deref(), Some("~tut~ say 1/20 Press {gun}"));
        // The new hints are the page's or the game's, never the chat's.
        for line in [
            "~tut~ objective Shoot down the target: {gun}",
            "~tut~ objective",
            "~tut~ waypoint 450 440",
            "~tut~ waypoint none",
            "~tut~ point radar",
            "~tut~ countdown 10",
        ] {
            let hint = log_or_hint(&mut log, chat_type::ARENA, None, line.into());
            assert_eq!(hint.as_deref(), Some(line));
        }
        // A hint the client doesn't know is still the page's, not the log's.
        assert!(log_or_hint(&mut log, chat_type::ARENA, None, "~tut~ later".into()).is_some());
        assert!(logged(&log).is_empty(), "{:?}", logged(&log));
        // The plain copy the zone sends with it stays in the chat.
        assert_eq!(
            log_or_hint(&mut log, chat_type::ARENA, None, "Vex: Press Ctrl".into()),
            None
        );
        // A player can't make a hint line: theirs come with a name, or as
        // another kind of message.
        for (kind, sender) in [
            (chat_type::PUBLIC, Some("pilot".to_string())),
            (chat_type::ARENA, Some("pilot".to_string())),
            (chat_type::PRIVATE, None),
        ] {
            assert_eq!(
                log_or_hint(&mut log, kind, sender, "~tut~ end list".into()),
                None
            );
        }
        let lines = logged(&log);
        assert_eq!(lines.len(), 4, "{lines:?}");
        assert_eq!(lines[0], "Vex: Press Ctrl");
    }

    #[test]
    fn tutorial_only_its_four_commands_are_accepted() {
        for ok in [
            "?skip",
            "?leave",
            "?tutorial",
            "?tutorial done",
            "?go 0",
            "?go duel2",
            "?go #mine",
        ] {
            assert_eq!(accept_command(ok).as_deref(), Some(ok), "{ok}");
        }
        assert_eq!(accept_command(" ?skip ").as_deref(), Some("?skip"));
        for bad in [
            "",
            "?go",
            "?go ",
            "?go a b",
            "?go duel;?kill",
            "?go abcdefghijklmnopq",
            "?tutorial swarm",
            "?tutorial done now",
            "?skipall",
            "?SKIP",
            "hello",
            "?password x",
            ":pilot:hi",
            "?go\u{e9}",
        ] {
            assert_eq!(accept_command(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn tutorial_commands_queue_in_order_and_refusals_stay_out() {
        take_commands();
        queue_command("?skip").unwrap();
        assert!(queue_command("?kill").is_err());
        queue_command("?go duel").unwrap();
        assert_eq!(take_commands(), ["?skip", "?go duel"]);
        assert!(take_commands().is_empty());
    }

    #[test]
    fn tutorial_keys_are_the_players_own() {
        assert_eq!(key_for("nosuchaction"), "");
        let mut keys = Bindings::default();
        keys.set(
            Action::Gun,
            vec![super::super::input::Binding {
                key: winit::keyboard::KeyCode::KeyJ,
                mods: super::super::input::Mods::None,
            }],
        );
        note_keys(&keys);
        assert_eq!(key_for("gun"), "J");
        assert_eq!(key_for("GUN"), "J");
        assert_eq!(key_for("repel"), keys.label(Action::Repel));
    }
}
