//! The in-game screen: offline (the sandbox) or online (a zone through
//! [`Online`]).
//!
//! The simulation runs at a fixed 100 Hz; rendering runs as fast as the display allows
//! and interpolates positions between the last two ticks. Online, your ship is
//! simulated here and reported to the server; other ships follow their position
//! packets and their weapons are recreated locally.

use web_time::{Duration, Instant};

use oss_assets::AssetDirs;
use oss_proto::objects::layer;
use oss_session::sim::{
    Motion, MotionReports, arena_world, own_position, remote_state, remote_weapon, weapon_for,
};
use oss_session::{SPECTATOR, SessionEvent, chat_type};
use oss_sim::{
    ArenaSettings, Event, MapObject, Pos, Prize, ProjectileKind, Ship, ShipInput, ShipState,
    TileMap, World, toggle,
};
use winit::keyboard::KeyCode;

use super::art::Art;
use super::balls::{BallAction, BallPlayer, BallRules, Balls};
use super::chat::{self, ChatContext, ChatLog, ChatPlayer, Line, Message};
use super::custom_ships;
use super::flags::{Flags, Toucher};
use super::hud::{self, RadarCache};
use super::input::{Action, InputState, Stroke};
use super::lvz::{Lvz, ScreenRefs};
use super::online::Online;
use super::start_spots::Rect;
use super::statbox::{self, StatBox};
use super::tutorial::{self, Hint, HudPart};
use super::view::{self, Canvas, color};
use super::voice;
use crate::audio::Audio;
use crate::gfx::{Renderer, StarParams, TextureId};

mod arena_settings;
mod arenas;
mod commands;
mod help;
mod menu;
mod replays;
mod training;

const TICK: Duration = Duration::from_millis(10);
/// Most sim ticks run per frame before we give up catching up (e.g. after a stall).
const MAX_TICKS_PER_FRAME: u32 = 25;
/// How much faster or slower than real time the clock runs while it works off a
/// small difference from the server's: 5%, the same at any frame rate.
const SLEW_RATE: f64 = 0.05;

/// The session time a simulated state stands for: the world runs in fixed ticks that
/// a frame catches up all at once, so the newest tick is `behind` real time (the
/// time still in the accumulator) and anything reported from it is that much older.
fn state_ms(now_ms: u64, behind: Duration) -> u64 {
    now_ms.saturating_sub(behind.as_millis() as u64)
}
/// Spectator camera speed, pixels per second.
const SPEC_SPEED: f32 = 1200.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectKind {
    BulletExplosion,
    BombExplosion,
    EmpExplosion,
    ShipExplosion,
    Warp,
    Repel,
    Exhaust,
    RocketExhaust,
}

impl EffectKind {
    /// (frame width, frame height, duration seconds)
    pub fn params(self) -> (u32, u32, f32) {
        match self {
            EffectKind::BulletExplosion => (16, 16, 0.4),
            EffectKind::BombExplosion => (80, 80, 1.25),
            EffectKind::EmpExplosion => (80, 80, 0.5),
            EffectKind::ShipExplosion => (48, 48, 0.8),
            EffectKind::Warp => (48, 48, 0.5),
            EffectKind::Repel => (96, 96, 0.5),
            EffectKind::Exhaust => (16, 16, 0.3),
            EffectKind::RocketExhaust => (24, 24, 0.3),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Effect {
    pub kind: EffectKind,
    /// Centre in game pixels.
    pub x: f32,
    pub y: f32,
    pub start: f32,
}

pub struct Sandbox {
    pub(super) world: World,
    /// Your ship's id in `world` (your player id online).
    me_id: u16,
    pub(super) objects: Vec<MapObject>,
    pub(super) art: Art,
    pub(super) atlas: TextureId,
    /// What the atlas was built from, to rebuild it when an LVZ replaces a sheet.
    asset_dirs: AssetDirs,
    tileset: Option<Vec<u8>>,
    pub(super) radar: Option<RadarCache>,
    /// Bumped whenever doors or bricks change, so the radar image is rebuilt.
    pub(super) map_revision: u64,
    /// Online: the server moved us to another arena and its map hasn't arrived yet.
    arena_change: bool,
    statbox: StatBox,
    /// Bottom-right of the stat box as last drawn (an LVZ anchor, and where the
    /// F12 frame-rate line starts looking for clear space). `(0.0, 0.0)` while the
    /// player list is hidden.
    pub(super) statbox_corner: (f32, f32),
    pub(super) lvz: Lvz,
    pub(super) flags: Flags,
    pub(super) balls: Balls,
    /// The chat box, its log and its history.
    pub(super) chat: ChatLog,
    /// Enter opens the chat line; with it closed, letters drive the voice menu.
    pub enter_to_chat: bool,
    /// The voice this pilot's voice lines are said in (1 or 2, `[chat] voice`).
    pub voice_pack: u8,
    /// The voice menu (V).
    pub(super) voice: super::voice::VoiceMenu,
    /// How to talk is said on the first frame, once the Enter-to-chat setting is known
    /// (it is set after the screen is built).
    chat_help_due: bool,
    /// The last player you killed and the last who killed you (,
    /// ).
    last_killed: Option<String>,
    last_killer: Option<String>,
    /// The zone's news file, wrapped into lines, and whether it is on screen.
    news: Vec<String>,
    news_open: bool,
    news_scroll: usize,
    /// The arena settings window (Esc then E): its list, kept for the arena.
    arena_settings: Option<arena_settings::Editor>,
    /// Whether that window is on screen.
    arena_settings_open: bool,
    /// The window asked the zone for its list and it has not come yet.
    settings_wanted: bool,
    /// Whether the zone lets us open it in this arena.
    settings_access: arena_settings::Access,
    /// The F1 help pages are up, and which one.
    help_open: bool,
    help_page: usize,
    /// How many pages the help came to when it was last drawn, which depends on
    /// the screen as well as the file: a page too tall goes on over two.
    help_count: usize,
    /// The key table, for the help page to read the player's own keys out of.
    /// Copied from the live one while the help is open, which is when it is read.
    bindings: super::input::Bindings,
    /// Macro keys: binding and the line they send.
    pub macros: Vec<(super::input::Binding, String)>,
    /// Accessibility: colour palette.
    pub palette: super::palette::PaletteKind,
    /// The HUD, radar, chat and label settings, as last applied.
    view: crate::config::GameView,
    /// The display's own whole-number scale, which a HUD size of 100% draws at.
    base_scale: u32,
    /// The ship you're attached to as a turret.
    attached_to: Option<u16>,
    /// Every turret in the arena: rider → host.
    attachments: std::collections::BTreeMap<u16, u16>,
    /// Players wearing a crown (king of the hill).
    crowned: std::collections::BTreeSet<u16>,
    /// When your crown runs out (world tick).
    crown_deadline: Option<u32>,
    pub(super) ball_rules: BallRules,
    /// When your carried flags will be dropped (game clock), if timed.
    flag_deadline: Option<f32>,
    /// Flags were dropped because the server went quiet (once per silence).
    dropped_for_silence: bool,
    /// Screen shake after a bomb hit you (`Bomb:JitterTime`): seconds left.
    jitter_left: f32,
    /// LVZ screen anchors for this frame.
    pub(super) screen_refs: ScreenRefs,
    /// Our zone's live timers and banners (packet 0x3F).
    pub(super) dare_hud: super::dare_hud::DareHud,
    /// The line drawn above the radar this frame (clock and map square). Built once
    /// because reference point 9 is the top-left of this very run, so the anchor and
    /// the drawing have to be the same string.
    pub(super) radar_line: String,
    /// World tick of the last clock correction (online).
    /// Online: working off a small difference from the server's clock.
    slewing: bool,
    /// Your motion (thrust, afterburner, turn) as last reported to the server, and
    /// the tick of the last report sent because it changed.
    motion: MotionReports,
    /// Online: how well other ships are being tracked (logged every 10 s).
    tracking: super::tracking::Tracking,
    brick_count: usize,
    last: Instant,
    acc: Duration,
    pub(super) clock: f32,
    pub(super) effects: Vec<Effect>,
    pub(super) menu: bool,
    bot_menu: bool,
    /// The zone's bot list for the bots window (`?bots data` lines, kept out of chat).
    bots_feed: crate::game::bots_view::BotsFeed,
    /// The bots window (Esc then B), shown while `bot_menu` is set.
    bots_ui: crate::game::bots_ui::BotsUi,
    /// A table window the zone sent (leaderboards and the like); drawn in the menu box while open.
    zone_tables: crate::game::zone_table::ZoneTables,
    /// When the open bots window last asked for `?bots data` (None: ask at once).
    bots_refreshed: Option<f32>,
    pub(super) fps_view: hud::FpsView,
    /// The zone's arena list, while it is on screen (Esc then A, or `?arena`).
    arena_list: Option<arenas::ArenaList>,
    /// The ship F11 goes back to after spectating.
    last_ship: u8,
    pub(super) big_radar: bool,
    fps: FpsCounter,
    /// The ten-second figures for the `perf:` log line.
    perf: PerfWindow,
    /// The player asked to leave. In SubSpace and Continuum the menu's Q goes back
    /// to the front end rather than ending the program, and it waits until you have
    /// half your energy, so that quitting cannot dodge a death.
    leaving: bool,
    /// The wait is over: the app takes you back to the front end.
    pub leave: bool,
    /// The player chose Options in the menu; the app opens the settings window.
    pub open_settings: bool,
    /// The player asked for a screenshot; the app saves the next frame.
    pub screenshot_request: bool,
    /// World zoom: screen pixels to each game pixel, one of
    /// [`crate::config::ZOOM_STEPS`].
    pub scale: f32,
    audio: Option<Audio>,
    net: Option<Online>,
    /// Where the Esc menu's rows were drawn last frame, and the keystroke each
    /// one answers to. Filled as the menu is drawn, so a row can never be
    /// somewhere other than where it is shown.
    menu_spots: Vec<(Rect, Stroke)>,
    /// [`custom_ships::revision`] when the atlas was last built: the pilot's own
    /// ship sheets are rebuilt in when it moves.
    custom_ships_seen: u64,
    /// Watching instead of flying (online spectator mode).
    pub(super) spectating: bool,
    spec_cam: (f32, f32),
    /// Spectating: the player the camera follows.
    spec_follow: Option<u16>,
    /// Spectating with X-radar on (End), unless `Spectator:NoXRadar`.
    spec_xradar: bool,
    /// Testing aid: steer toward the nearest enemy and shoot (overrides the keys
    /// whenever an enemy is alive).
    pub aim_bot: bool,
    /// Testing aid (`--send`): lines to type at the given clock times, soonest last
    /// so they pop off the end. They go through [`Sandbox::send_chat_line`], the same
    /// path a typed line takes, so a scripted `?go` is a real `?go`.
    pub scripted: Vec<(f32, String)>,
    /// Parts of the HUD the zone's tutorial has just uncovered, and when (game
    /// clock): each glows for [`hud::REVEAL_GLOW_SECS`].
    pub(super) reveals: Vec<(HudPart, f32)>,
    /// The map tile the zone's tutorial wants the player to fly to, if any: an
    /// arrow on a ring round the ship points at it, and the radar marks it.
    pub(super) waypoint: Option<(u16, u16)>,
    /// The prize message shown in the middle of the screen (not in chat).
    pub(super) notice: hud::Notice,
    /// The offline training, when this screen is one: no zone, the script's
    /// cast flown here (see [`training`]).
    training: Option<Box<super::offline_tutorial::OfflineTutorial>>,
    /// Offline, the settings packet the training arena's zone would have sent.
    local_settings: Option<oss_proto::ClientSettings>,
    /// Where the training's ball goes back to after a goal.
    ball_spawn: Option<super::tutorial_script::TileSpot>,
    /// The training's flag as last put on the map.
    shown_flag: Option<super::offline_tutorial::FlagState>,
    /// The killcam, replay playback and the spectator's camera.
    replays: super::replays::Replays,
    /// Every hint line this screen handled, for tests.
    #[cfg(test)]
    pub(super) hints_seen: Vec<String>,
}

/// Sounds the game uses, loaded up front.
const SOUNDS: &[&str] = &[
    "gun1", "gun2", "gun3", "gun4", "bomb1", "bomb2", "bomb3", "bomb4", "ebomb1", "ebomb2",
    "ebomb3", "ebomb4", "mine1", "mine2", "mine3", "mine4", "explode0", "explode1", "explode2",
    "ebombex", "bounce", "warp", "multion", "multioff", "thrust", "rev", "prize", "repel", "burst",
    "thor", "decoy", "rocket1", "stealth", "cloak", "xradar", "antiwarp", "off", "warppnt",
];

/// Distance (pixels) at which positional sounds fade out completely.
const HEARING_RANGE: f32 = 1200.0;

fn time_seed() -> u32 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() ^ d.as_secs() as u32)
        .unwrap_or(1)
}

impl Sandbox {
    /// Offline: fly `ship` around `level_bytes` with stock settings.
    pub fn new(
        renderer: &mut Renderer,
        dir: &AssetDirs,
        level_bytes: &[u8],
        ship: u8,
        scale: u32,
        audio: Option<Audio>,
    ) -> Result<Self, String> {
        let level = oss_formats::Level::parse(level_bytes).map_err(|e| format!("map: {e}"))?;
        let (map, objects) = TileMap::from_entries(level.tiles.iter().map(|t| (t.x, t.y, t.tile)));
        let mut world = World::new(map, ArenaSettings::sandbox(), time_seed());
        world.add_ship(0, ship.min(7), 0);
        let tileset = level.tileset.as_ref().map(|t| t.bytes.as_slice());
        let mut s = Self::build(
            renderer, dir, tileset, world, objects, 0, scale, audio, None,
        )?;
        s.last_ship = ship.min(7);
        s.message("Welcome to the Open SubSpace sandbox.", color::GREEN);
        Ok(s)
    }

    /// Online: the arena `net` has finished entering.
    /// The address of the zone this game is connected to, if it is online.
    /// A redirect changes it.
    pub fn zone_address(&self) -> Option<&str> {
        self.net.as_ref().map(|n| n.connection().0)
    }

    pub fn new_online(
        renderer: &mut Renderer,
        dir: &AssetDirs,
        mut net: Online,
        scale: u32,
        audio: Option<Audio>,
    ) -> Result<Self, String> {
        let (_, map_bytes) = net.map.clone().ok_or("no map")?;
        let settings = net.session.settings().cloned().ok_or("no settings")?;
        let green_seed = net.seeds.map_or(0, |s| s.0);
        let (mut world, objects) = arena_world(&map_bytes, &settings, green_seed);
        // Online the world counts the server's ticks, so doors and greens line up with
        // everyone else's.
        world.set_tick(net.session.server_ticks(net.now_ms()));
        world.player_count = Some(net.session.players().count() as u32);
        if let Some((_, door_seed, timestamp)) = net.seeds {
            world.sync_doors(door_seed, timestamp);
        }
        let me = net.session.me().cloned().ok_or("not in an arena")?;
        // Playing a replay you're a spectator; the recorder is one of the remote ships.
        let replay = net.is_replay();
        let me_id = if replay { REPLAY_VIEWER } else { me.pid as u16 };
        // Spawn where the arena says for your team.
        if let Some((center, radius)) = spawn_area(&settings, me.freq as u16) {
            world.spawn_center = center;
            world.spawn_radius = radius;
        }
        for p in net.session.players() {
            if (replay || p.pid != me.pid) && p.ship != SPECTATOR {
                world.add_remote_ship(p.pid as u16, p.ship, p.freq as u16);
            }
        }
        let own_ship = if replay { SPECTATOR } else { me.ship };
        add_own_ship(&mut world, me_id, own_ship, me.freq as u16);
        let level = oss_formats::Level::parse(&map_bytes).ok();
        let tileset = level
            .as_ref()
            .and_then(|l| l.tileset.as_ref())
            .map(|t| t.bytes.as_slice());
        let spectating = own_ship == SPECTATOR;
        // ASSS-style servers start everyone as a spectator and ignore the ship in the
        // arena request; ask for the one we want. The ship appears when the server
        // confirms with a ship change.
        let wanted = net.session.config().ship;
        if !replay && wanted != SPECTATOR && me.ship != wanted {
            net.session.set_ship(wanted);
        }
        if let Some(freq) = net.freq.filter(|&f| f != me.freq && !replay) {
            net.session.set_freq(freq);
        }
        let arena = net
            .session
            .config()
            .arena
            .clone()
            .unwrap_or_else(|| "(public)".into());
        net.flush();
        let files = std::mem::take(&mut net.files);
        // Anything the zone said while the connecting screen was up, which had
        // nowhere to show it.
        let early_chat = net.take_early_chat();
        let mut s = Self::build(
            renderer,
            dir,
            tileset,
            world,
            objects,
            me_id,
            scale,
            audio,
            Some(net),
        )?;
        for (name, data) in files {
            s.load_lvz(&name, &data);
        }
        for ev in early_chat {
            if let SessionEvent::Chat {
                kind, name, text, ..
            } = ev
            {
                s.chat_message(kind, name, text);
            }
        }
        s.spectating = spectating;
        s.last_ship = [own_ship, wanted]
            .into_iter()
            .find(|&k| k != SPECTATOR)
            .unwrap_or(0);
        s.spec_cam = (8192.0, 8192.0);
        s.announce_tutorial_client();
        if s.is_replay() {
            s.message(
                "Playing a replay. Arrows move the camera, Ctrl follows the stat box selection.",
                color::GREEN,
            );
            s.chat_help_due = false;
        } else {
            s.message(
                format!("Entered arena {}.", arenas::shown_name(&arena)),
                color::GREEN,
            );
            // Said here as well as in `?status`, because a session that quietly
            // fell back to VIE is exactly the thing a player should not have to
            // think to ask about.
            if let Some(line) = s.connection_line() {
                s.message(line, color::GREEN);
            }
        }
        Ok(s)
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        renderer: &mut Renderer,
        dir: &AssetDirs,
        tileset: Option<&[u8]>,
        world: World,
        objects: Vec<MapObject>,
        me_id: u16,
        scale: u32,
        mut audio: Option<Audio>,
        net: Option<Online>,
    ) -> Result<Self, String> {
        if let Some(a) = audio.as_mut() {
            a.preload(SOUNDS);
        }
        let custom_ships_seen = custom_ships::revision();
        let (art, atlas_size, atlas_pixels) =
            custom_ships::load_art(dir, tileset, &std::collections::HashMap::new())?;
        let atlas = renderer.create_texture(atlas_size, atlas_size, &atlas_pixels);
        let none = std::collections::HashMap::new();
        let built = super::lighting::Atlas {
            texture: atlas,
            art: &art,
            size: atlas_size,
            pixels: &atlas_pixels,
        };
        super::lighting::apply(renderer, built, dir, &none, None);
        Ok(Self::assemble(
            (art, atlas, custom_ships_seen),
            dir,
            tileset,
            world,
            objects,
            me_id,
            scale,
            audio,
            net,
        ))
    }

    /// The screen round its artwork, which [`Sandbox::build`] has loaded.
    #[allow(clippy::too_many_arguments)]
    fn assemble(
        (art, atlas, custom_ships_seen): (Art, TextureId, u64),
        dir: &AssetDirs,
        tileset: Option<&[u8]>,
        world: World,
        objects: Vec<MapObject>,
        me_id: u16,
        scale: u32,
        audio: Option<Audio>,
        net: Option<Online>,
    ) -> Self {
        // Turf flags sit on the map's flag tiles, numbered in file order.
        let flag_tiles = objects
            .iter()
            .filter(|o| o.id == oss_sim::tile::FLAG)
            .map(|o| (o.x as i32, o.y as i32))
            .collect();
        let mut s = Self {
            custom_ships_seen,
            menu_spots: Vec::new(),
            world,
            me_id,
            objects,
            art,
            atlas,
            asset_dirs: dir.clone(),
            tileset: tileset.map(<[u8]>::to_vec),
            radar: None,
            map_revision: 0,
            arena_change: false,
            statbox: StatBox::default(),
            statbox_corner: (0.0, 0.0),
            lvz: Lvz::default(),
            flags: Flags::new(flag_tiles),
            flag_deadline: None,
            dropped_for_silence: false,
            jitter_left: 0.0,
            balls: Balls::default(),
            attached_to: None,
            attachments: Default::default(),
            chat: ChatLog::default(),
            enter_to_chat: true,
            voice_pack: 1,
            voice: super::voice::VoiceMenu::new(),
            chat_help_due: true,
            last_killed: None,
            last_killer: None,
            news: Vec::new(),
            news_open: false,
            news_scroll: 0,
            arena_settings: None,
            arena_settings_open: false,
            settings_wanted: false,
            settings_access: arena_settings::Access::Unknown,
            help_open: false,
            help_page: 0,
            help_count: 0,
            bindings: Default::default(),
            macros: Vec::new(),
            palette: Default::default(),
            view: Default::default(),
            base_scale: scale.max(1),
            crowned: Default::default(),
            crown_deadline: None,
            ball_rules: net
                .as_ref()
                .and_then(|n| n.session.settings())
                .map(|cs| BallRules::from_arena(&ArenaSettings::from_client_settings(cs)))
                .unwrap_or_default(),
            screen_refs: [(0.0, 0.0); 12],
            dare_hud: Default::default(),
            radar_line: String::new(),
            slewing: false,
            motion: MotionReports::default(),
            tracking: Default::default(),
            brick_count: 0,
            last: Instant::now(),
            acc: Duration::ZERO,
            clock: 0.0,
            effects: Vec::new(),
            menu: false,
            bot_menu: false,
            bots_feed: Default::default(),
            bots_ui: Default::default(),
            zone_tables: Default::default(),
            bots_refreshed: None,
            fps_view: Default::default(),
            arena_list: None,
            last_ship: 0,
            big_radar: false,
            fps: FpsCounter::default(),
            perf: PerfWindow::default(),
            leaving: false,
            leave: false,
            open_settings: false,
            screenshot_request: false,
            scale: scale.max(1) as f32,
            audio,
            net,
            spectating: false,
            spec_cam: (8192.0, 8192.0),
            spec_follow: None,
            spec_xradar: false,
            aim_bot: false,
            scripted: Vec::new(),
            reveals: Vec::new(),
            waypoint: None,
            notice: hud::Notice::default(),
            training: None,
            replays: Default::default(),
            local_settings: None,
            ball_spawn: None,
            shown_flag: None,
            #[cfg(test)]
            hints_seen: Vec::new(),
        };
        if s.me().is_alive() {
            s.spawn_warp_effect();
        }
        s
    }

    pub(super) fn me_index(&self) -> usize {
        self.world.ship_index(self.me_id).unwrap_or(0)
    }

    pub(super) fn me(&self) -> &Ship {
        &self.world.ships[self.me_index()]
    }

    /// "name(bounty)" for another player's ship, online.
    pub(super) fn player_label(&self, id: u16) -> Option<String> {
        if self.net.is_none() {
            let name = self.training_bot_name(id)?;
            let bounty = self
                .world
                .ship_index(id)
                .map_or(0, |i| self.world.ships[i].bounty);
            return match self.view.ship_names {
                crate::config::ShipNames::NameAndBounty => Some(format!("{name}({bounty})")),
                crate::config::ShipNames::Name => Some(name.to_string()),
                crate::config::ShipNames::Off => None,
            };
        }
        let p = self.net.as_ref()?.session.player(id as i16)?;
        let bounty = self
            .world
            .ship_index(id)
            .map(|i| self.world.ships[i].bounty)
            .unwrap_or(0);
        let crown = if self.crowned.contains(&id) { "^" } else { "" };
        match self.view.ship_names {
            crate::config::ShipNames::NameAndBounty => Some(format!("{crown}{}({bounty})", p.name)),
            crate::config::ShipNames::Name => Some(format!("{crown}{}", p.name)),
            crate::config::ShipNames::Off => None,
        }
    }

    pub(super) fn online(&self) -> bool {
        self.net.is_some()
    }

    pub(super) fn fps(&self) -> f32 {
        self.fps.fps
    }

    /// The round trip to the zone, online and not in a replay, once one has
    /// been measured.
    ///
    /// Taken from the clock-sync exchange: the client asks the zone for its
    /// time and times the answer, which is a real request and reply, to 10 ms.
    /// Not from the connection's smoothed estimate, which starts at an assumed
    /// 200 ms and moves an eighth of the way per acknowledged reliable packet,
    /// so a few seconds in it read 279 ms against a zone on the same machine.
    pub(super) fn ping_ms(&self) -> Option<u64> {
        let net = self.net.as_ref().filter(|n| !n.is_replay())?;
        let ticks = net.session.connection().sync_rtt_ticks()?;
        Some(u64::from(ticks) * 10)
    }

    /// The `perf:` line, every ten seconds online (not in a replay).
    fn perf_summary(&mut self, now: Instant) -> Option<String> {
        let net = self.net.as_ref().filter(|n| !n.is_replay())?;
        let traffic = net.session.connection().stats();
        let ping = self.ping_ms();
        self.perf.summary(now, traffic, ping)
    }

    /// Camera centre (game pixels) for the current frame.
    fn camera(&self, alpha: f32) -> (f32, f32) {
        if self.spectating {
            if let Some(ship) = self.followed() {
                return view::lerp_pos(ship.prev_drawn(), ship.drawn(), alpha);
            }
            return self.spec_cam;
        }
        let me = self.me();
        let (x, y) = view::lerp_pos(me.prev_pos, me.pos, alpha);
        let (dx, dy) = self.jitter();
        (x + dx, y + dy)
    }

    /// `Bomb:JitterTime` screen shake: as in nullspace, up to 2 tiles, fading over
    /// the jitter time.
    fn jitter(&self) -> (f32, f32) {
        let total = self.jitter_time();
        if self.jitter_left <= 0.0 || total <= 0.0 {
            return (0.0, 0.0);
        }
        // The player's shake cap; none at all with motion reduced.
        let strength = self.jitter_left / total * super::clarity::current().shake_factor();
        let reach = total.min(2.0) * 16.0 * strength;
        let t = self.world.tick as f32;
        ((t * 0.75).sin() * reach, (t * 0.63).sin() * reach)
    }

    /// The arena's settings packet: the zone's online, the training arena's
    /// offline in the training, none in the plain sandbox.
    fn settings_packet(&self) -> Option<&oss_proto::ClientSettings> {
        match self.net.as_ref() {
            Some(n) => n.session.settings(),
            None => self.local_settings.as_ref(),
        }
    }

    /// `Bomb:JitterTime` in seconds (0 offline).
    fn jitter_time(&self) -> f32 {
        self.settings_packet()
            .map_or(0.0, |cs| cs.jitter_time().max(0) as f32 / 100.0)
    }

    /// Moves your team's spawn area for `freq` (see [`spawn_area`]).
    fn place_spawn(&mut self, freq: u16) {
        let area = self.settings_packet().and_then(|cs| spawn_area(cs, freq));
        (self.world.spawn_center, self.world.spawn_radius) = area.unwrap_or((
            (512, 512),
            self.world.settings.warp_radius_limit.clamp(3, 512) as i32,
        ));
    }

    /// The artwork this screen draws with, for a window drawn over it (the
    /// settings).
    pub fn artwork(&self) -> (&Art, TextureId) {
        (&self.art, self.atlas)
    }

    /// The window got the focus back: `Misc:ActivateAppShutdownTime` shuts your
    /// engine down for a moment, so switching back in can't be used to dodge.
    pub fn refocused(&mut self) {
        let Some(ticks) = self
            .net
            .as_ref()
            .and_then(|n| n.session.settings())
            .map(|s| s.activate_app_shutdown_time())
            .filter(|t| *t > 0)
        else {
            return;
        };
        if self.spectating || !self.me().is_alive() {
            return;
        }
        let i = self.me_index();
        let until = self.world.tick.wrapping_add(ticks as u32);
        let ship = &mut self.world.ships[i];
        // Keep a longer shutdown (an EMP hit) if one is running.
        ship.shutdown_end_tick = oss_sim::ship::later(ship.shutdown_end_tick, until);
    }

    /// `Spectator:NoXRadar`: spectators may not use X-radar (allowed offline).
    fn spec_xradar_allowed(&self) -> bool {
        self.net
            .as_ref()
            .and_then(|n| n.session.settings())
            .is_none_or(|s| s.no_xradar() == 0)
    }

    /// Spectators toggle X-radar with the X-radar key, as in Continuum.
    fn toggle_spec_xradar(&mut self) {
        if !self.spec_xradar_allowed() {
            self.spec_xradar = false;
            self.message("Spectators can't use X-radar in this arena.", color::YELLOW);
            return;
        }
        self.spec_xradar = !self.spec_xradar;
        self.sound(if self.spec_xradar { "xradar" } else { "off" }, 0.8, None);
    }

    /// Whether you see cloaked and stealthed ships: your ship's X-radar, or a
    /// spectator's.
    pub(super) fn xradar(&self) -> bool {
        if self.spectating {
            self.spec_xradar && self.spec_xradar_allowed()
        } else {
            self.me().is_on(toggle::XRADAR)
        }
    }

    /// The ship being followed while spectating, if it's in play.
    fn followed(&self) -> Option<&Ship> {
        let id = self.spec_follow?;
        self.world
            .ships
            .iter()
            .find(|s| s.id == id && s.id != self.me_id)
    }

    /// Starts (or with `None`, stops) following a player while spectating. Only
    /// players in a ship can be followed; the server is asked for their extra data.
    fn follow(&mut self, pid: Option<u16>) {
        let pid = pid.filter(|&p| p != self.me_id && self.world.ship_index(p).is_some());
        if pid == self.spec_follow {
            return;
        }
        if pid.is_none()
            && let Some(ship) = self.followed()
        {
            // Carry on from where the followed ship was.
            self.spec_cam = ship.pos.to_f32();
        }
        self.spec_follow = pid;
        if let Some(net) = self.net.as_mut() {
            net.session.spectate(pid.map_or(-1, |p| p as i16));
            net.flush();
        }
    }

    pub fn message(&mut self, text: impl Into<String>, color: u32) {
        let text = text.into();
        log::debug!("message: {text}");
        self.chat.push(Message::local(text, color));
    }

    /// While the bots window is open: take each new list from the zone, and ask for one every
    /// couple of seconds. Closed, it asks for nothing.
    fn bots_window_tick(&mut self) {
        if !self.bot_menu {
            self.bots_refreshed = None;
            return;
        }
        if let Some(view) = self.bots_feed.take_fresh() {
            self.bots_ui.set_view(view);
        }
        if crate::game::bots_ui::refresh_due(true, self.clock, self.bots_refreshed) {
            self.bots_refreshed = Some(self.clock);
            self.send_chat_line("?bots data");
        }
    }

    /// Adds a chat line that arrived (or was echoed) as chat type `kind`.
    /// A tutorial hint line from the zone goes to the page instead (see
    /// [`tutorial`]).
    fn chat_message(&mut self, kind: u8, sender: Option<String>, text: impl Into<String>) {
        if let Some(hint) = tutorial::log_or_hint(&mut self.chat, kind, sender, text.into()) {
            self.tutorial_hint(&hint);
        }
    }

    /// A tutorial hint line: the page shows it, a `reveal` or `point` glows
    /// round that part of the HUD, and a `waypoint` is drawn by the game.
    fn tutorial_hint(&mut self, line: &str) {
        #[cfg(test)]
        self.hints_seen.push(line.to_string());
        // With no page to show them, the desktop's training says them in the log.
        if cfg!(not(target_arch = "wasm32")) && self.training.is_some() {
            log::info!("tutorial: {line}");
        }
        match tutorial::parse_hint(line) {
            // A point glows the same way, and again each time it comes.
            Some(Hint::Reveal(part) | Hint::Point(part)) => {
                self.reveals.retain(|(p, _)| *p != part);
                self.reveals.push((part, self.clock));
            }
            Some(Hint::Waypoint(at)) => self.waypoint = at,
            Some(Hint::Objective(text)) => log::debug!("tutorial objective: {text}"),
            Some(Hint::Countdown(secs)) => log::debug!("tutorial countdown: {secs}s"),
            Some(Hint::Say { step, of, text }) => {
                log::debug!("tutorial step {step} of {of}: {text}");
            }
            Some(Hint::Prompt(prompt)) => log::debug!("tutorial prompt: {prompt:?}"),
            Some(Hint::Steps { step, of, act }) => {
                log::debug!("tutorial: step {step} of {of}, {act}");
            }
            Some(Hint::Keys(keys)) => log::debug!("tutorial keys: {keys:?}"),
            Some(Hint::Welcome) => log::debug!("tutorial welcome"),
            // the page reloads into the offline training
            Some(Hint::Offline) => log::debug!("tutorial: the zone asks for the offline training"),
            Some(Hint::Finished) => {
                log::debug!("tutorial finished");
                self.waypoint = None;
            }
            Some(Hint::End { list }) => {
                log::debug!("tutorial over (arena list: {list})");
                self.reveals.clear();
                self.waypoint = None;
            }
            None => log::debug!("tutorial hint this client doesn't read: {line}"),
        }
        #[cfg(target_arch = "wasm32")]
        crate::web::tutorial_hint(line);
    }

    /// Browser play shows the zone's tutorial on the page, and can run the
    /// training offline, so the zone is told so on every arena entry
    /// (`?tutorialclient offline`); the desktop build doesn't say it, and gets
    /// the zone's LVZ version instead.
    fn announce_tutorial_client(&mut self) {
        if cfg!(target_arch = "wasm32") && self.online() && !self.is_replay() {
            self.send_chat_line(tutorial::CLIENT_COMMAND);
        }
    }

    fn spawn_warp_effect(&mut self) {
        let (x, y) = self.me().pos.to_f32();
        self.effect(EffectKind::Warp, x, y);
        self.sound("warp", 1.0, None);
    }

    fn effect(&mut self, kind: EffectKind, x: f32, y: f32) {
        self.effects.push(Effect {
            kind,
            x,
            y,
            start: self.clock,
        });
    }

    /// How loud voice lines and chat sounds play, under the master volume.
    fn voice_gain(&self) -> f32 {
        self.view.voice_volume.min(100) as f32 / 100.0
    }

    /// Plays a sound; with a position it is attenuated and panned relative to you.
    fn sound(&mut self, name: &str, gain: f32, at: Option<Pos>) {
        let (mut gain, mut pan) = (gain, 0.0);
        if let Some(p) = at {
            let (x, y) = p.to_f32();
            let (mx, my) = self.camera(0.0);
            let (dx, dy) = (x - mx, y - my);
            gain *= (1.0 - (dx * dx + dy * dy).sqrt() / HEARING_RANGE).max(0.0);
            pan = (dx / 600.0).clamp(-0.8, 0.8);
        }
        if let Some(a) = self.audio.as_mut() {
            a.play(name, gain, pan);
        }
    }

    /// Handles UI keys, the network and advances the simulation to the current time.
    pub fn update(&mut self, input: &mut InputState) {
        let now = Instant::now();
        let gap = now.saturating_duration_since(self.last);
        self.perf.updated(now, gap);
        let dt = gap.min(Duration::from_millis(250));
        self.last = now;
        self.clock += dt.as_secs_f32();
        self.bots_window_tick();
        if std::mem::take(&mut self.chat_help_due) {
            self.message(voice::chat_help(self.enter_to_chat), color::GREEN);
        }
        while self.scripted.last().is_some_and(|(t, _)| self.clock >= *t) {
            if let Some((_, line)) = self.scripted.pop() {
                log::info!("--send: {line}");
                self.send_chat_line(&line);
            }
        }
        // The page's tutorial buttons: the training's own offline, sent the way
        // a typed line is online.
        for line in tutorial::take_commands() {
            if self.in_training() {
                match super::offline_tutorial::Command::from_line(&line) {
                    Some(cmd) => self.training_command(cmd),
                    None => log::debug!("not a training command: {line}"),
                }
            } else if self.online() {
                match tutorial::zone_command(&line) {
                    Some(line) => self.send_chat_line(&line),
                    None => log::debug!("not a zone tutorial command: {line}"),
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        tutorial::note_keys(&input.bindings);

        let mut edges = input.take_edges();
        self.killcam_keys(&mut edges);
        let mods = (input.shift(), input.ctrl());
        // With nothing on the chat line a key the game uses is the game's, so its
        // character is dropped; once the line has something on it the same key types
        // (nullspace `OnCharacter`). The key that typed each character rides on the
        // same keystroke all the way from the window event, so this holds on any
        // keyboard layout — and only the character goes, never the key, so a key
        // that is both still does its other job.
        let typing = self.keys_type();
        let strokes: Vec<Stroke> = input
            .take_strokes()
            .into_iter()
            .map(|mut s| {
                let game_key = s.key.is_some_and(|k| {
                    input.key_is_bound_where(k, mods.0, mods.1, |a| self.action_live(a))
                        || self.is_macro_key(k, mods)
                });
                if !typing && game_key {
                    s.text = None;
                }
                s
            })
            .collect();
        self.ui_input(&mut edges, &strokes, mods);
        self.watch_keys(&edges, mods.0);
        self.watch_frame(dt.as_secs_f32());
        // While the menu is up the keys that type are the menu's, so they must
        // not fly the ship -- but the ones that type nothing still do: the
        // arrows, Shift, Ctrl, Tab and the rest. Continuum's own change log:
        // "Message history (ESC) displays more chat, and you can fly while it
        // is on". The chat line's rule already draws exactly that line between
        // the two kinds of key, so the menu borrows it.
        input.set_typing(self.menu || self.arena_settings_open || self.keys_type());
        // The settings window is not the menu: its arrows pick settings, so
        // they must not also fly the ship or slide the spectator camera.
        input.set_captured(crate::game::bots_ui::keyboard_captured(
            self.arena_settings_open,
            self.bot_menu || self.zone_tables.is_open(),
        ));
        self.voice.tick(self.clock);
        // The help shows the player's own keys, so it reads the live table. Copied
        // only while it is open, which is the only time anything looks at it.
        if self.help_open && self.bindings != input.bindings {
            self.bindings.clone_from(&input.bindings);
        }
        self.big_radar = !self.menu && input.action_held(Action::BigRadar);
        if self.spectating
            && !self.menu
            && self.chat.input.is_empty()
            && edges.contains(&Action::XRadar)
        {
            self.toggle_spec_xradar();
        }
        if self.spectating && self.chat.input.is_empty() {
            let step = SPEC_SPEED * dt.as_secs_f32() * if input.shift() { 3.0 } else { 1.0 };
            let (dx, dy) = (
                input.action_held(Action::Right) as i32 as f32
                    - input.action_held(Action::Left) as i32 as f32,
                input.action_held(Action::Backward) as i32 as f32
                    - input.action_held(Action::Forward) as i32 as f32,
            );
            if (dx != 0.0 || dy != 0.0) && self.free_camera_allowed() {
                // Moving the camera stops following.
                self.replays.director.mode = super::replays::director::Mode::Free;
                self.follow(None);
                self.spec_cam.0 = (self.spec_cam.0 + dx * step).clamp(0.0, 16384.0);
                self.spec_cam.1 = (self.spec_cam.1 + dy * step).clamp(0.0, 16384.0);
            } else if input.action_held(Action::Gun) || input.action_held(Action::Bomb) {
                // As in Continuum: fire follows the player selected in the stat box.
                let target = self.statbox.selected().map(|p| p as u16);
                if target.is_some() && target != self.spec_follow {
                    self.follow(target);
                }
            }
        }
        if !self.spectating && self.spec_follow.is_some() {
            self.spec_follow = None;
        }
        // --attach: once you're both in ships.
        let host = self.net.as_ref().and_then(|n| {
            let name = n.attach.as_ref()?;
            n.session
                .players()
                .find(|p| p.name.eq_ignore_ascii_case(name) && p.ship != SPECTATOR)
                .map(|p| p.pid)
        });
        if !self.spectating
            && self.me().is_alive()
            && let Some(pid) = host
            && let Some(n) = self.net.as_mut()
        {
            n.attach = None;
            n.session.attach(pid);
            n.flush();
        }
        // --follow: once that player is in a ship.
        let wanted = self.net.as_ref().and_then(|n| {
            let name = n.follow.as_ref()?;
            n.session
                .players()
                .find(|p| p.name.eq_ignore_ascii_case(name) && p.ship != SPECTATOR)
                .map(|p| p.pid as u16)
        });
        if self.spectating
            && let Some(pid) = wanted
        {
            if let Some(n) = self.net.as_mut() {
                n.follow = None;
            }
            self.follow(Some(pid));
        }
        match self.followed().map(|s| s.pos.to_f32()) {
            // The server sends what's near your (camera) position, so keep it on them.
            Some(at) => self.spec_cam = at,
            // They left or went to spectator mode.
            None if self.spec_follow.is_some() => self.spec_follow = None,
            None => {}
        }

        // A replay's own controls decide how much game time this frame is;
        // live, it is the frame's.
        let mut ticks = 0;
        let ran = if self.is_replay() {
            self.run_replay(dt, |s, d| ticks += s.run(d, input, &mut edges))
        } else {
            ticks = self.run(dt, input, &mut edges);
            dt
        };
        self.clock += ran.as_secs_f32() - dt.as_secs_f32();
        self.after_run(now, dt, ticks);
    }

    /// Runs the game for `dt` of game time: the network first, then the ticks.
    /// Returns how many ticks ran.
    fn run(&mut self, dt: Duration, input: &mut InputState, edges: &mut Vec<Action>) -> u32 {
        self.pump_network();

        if self.leaving && self.can_leave() {
            self.leave = true;
        }
        self.acc += dt;
        self.sync_clock(dt);
        let mut ticks = 0;
        while self.acc >= TICK {
            let mut ship_input = if self.spectating {
                ShipInput::default()
            } else {
                let mut i = input.ship_input(edges);
                if !self.chat.input.is_empty() {
                    // Tab completes names while typing rather than firing. The rest
                    // of the ship keys carry on: in SubSpace you fly while you talk.
                    (i.bomb, i.mine) = (false, false);
                }
                i
            };
            if self.aim_bot
                && let Some(aimed) = self.aim_input()
            {
                ship_input = aimed;
            }
            // Carrying a ball: Ctrl/Tab shoot it instead of weapons (unless allowed).
            if self.balls.carrying().is_some() && (ship_input.gun || ship_input.bomb) {
                let me = self.ball_player();
                let now = self.world.tick;
                let (gun, bomb) = (ship_input.gun, ship_input.bomb);
                if let Some(shot) = self.balls.fire(&me, &self.ball_rules, gun, bomb, now) {
                    self.send_ball_actions(vec![shot]);
                }
                ship_input.gun &= self.ball_rules.allow_guns;
                ship_input.bomb &= self.ball_rules.allow_bombs;
            }
            // Edge-triggered actions apply to one tick only.
            edges.clear();
            let mut inputs = vec![ShipInput::default(); self.world.ships.len()];
            self.training_inputs(&mut inputs);
            let me = self.me_index();
            if let Some(slot) = inputs.get_mut(me) {
                *slot = ship_input;
            }
            // Flag carriers (and ball carriers under Soccer:UseFlagger) get the
            // Flag:Flagger* adjustments.
            let flagger = self.carried_flags() > 0
                || (self.balls.carrying().is_some() && self.world.settings.soccer.use_flagger);
            if let Some(i) = self.world.ship_index(self.me_id) {
                self.world.ships[i].flagger = flagger;
            }
            // Ship:Turret*Penalty: hosts carrying turrets.
            for ship in &mut self.world.ships {
                let riders = self.attachments.values().filter(|h| **h == ship.id).count();
                ship.turrets = riders.min(u8::MAX as usize) as u8;
            }
            let events = self.world.step(&inputs);
            self.turret_and_crown();
            self.step_balls();
            self.handle_events(&events);
            self.watch_tick(&events);
            self.training_tick(&events);
            self.report(&events);
            self.report_motion_change(ship_input);
            self.spawn_exhaust();
            let bricks = self.world.bricks().count();
            if bricks != self.brick_count {
                self.brick_count = bricks;
                self.map_revision += 1;
            }
            self.acc -= TICK;
            ticks += 1;
            if ticks >= MAX_TICKS_PER_FRAME {
                self.acc = Duration::ZERO;
                break;
            }
        }
        ticks
    }

    /// The rest of a frame's update, once the game has run.
    fn after_run(&mut self, now: Instant, dt: Duration, ticks: u32) {
        self.send_position_if_due();
        self.training_frame();
        if self.net.as_ref().is_some_and(|n| !n.is_replay())
            && let Some(line) = self.tracking.summary(self.world.tick)
        {
            log::info!("{line}");
        }
        if let Some(line) = self.perf_summary(now) {
            log::info!("{line}");
        }
        self.check_flags();
        if self.world.tick / 100 != (self.world.tick.wrapping_sub(ticks)) / 100 {
            let me = self.me();
            log::debug!(
                "tick {} alive {} energy {} ships {} projectiles {}",
                self.world.tick,
                me.is_alive(),
                me.energy_points(),
                self.world.ships.len(),
                self.world.projectiles.len()
            );
        }
        let clock = self.clock;
        self.effects.retain(|e| clock - e.start < e.kind.params().2);
        self.lvz.expire(clock);
        self.jitter_left = (self.jitter_left - dt.as_secs_f32()).max(0.0);
        self.update_engine_sound();
    }

    /// Turns toward the nearest enemy, closes in and fires (testing aid).
    fn aim_input(&self) -> Option<ShipInput> {
        let me = self.me();
        if !me.is_alive() {
            return None;
        }
        let (mx, my) = me.pos.to_f32();
        let nearest = |points: &mut dyn Iterator<Item = (f32, f32)>| {
            points
                .map(|(x, y)| (x - mx, y - my))
                .min_by(|a, b| (a.0.hypot(a.1)).total_cmp(&b.0.hypot(b.1)))
        };
        let enemy = nearest(
            &mut self
                .world
                .ships
                .iter()
                .filter(|s| s.is_alive() && s.freq != me.freq)
                .map(|s| s.pos.to_f32()),
        );
        // No one to fight: chase a free ball, and shoot it once carried.
        if enemy.is_none() {
            if self.balls.carrying().is_some() {
                return Some(ShipInput {
                    gun: self.world.tick.is_multiple_of(200),
                    forward: true,
                    ..Default::default()
                });
            }
            let ball = nearest(
                &mut self
                    .balls
                    .balls
                    .iter()
                    .flatten()
                    .filter(|b| b.state == super::balls::BallState::World)
                    .map(|b| {
                        let (x, y) = b.pixels();
                        (x as f32, y as f32)
                    }),
            )?;
            let want =
                (ball.0.atan2(-ball.1).to_degrees().rem_euclid(360.0) / 9.0).round() as i32 % 40;
            let diff = (want - me.direction() as i32).rem_euclid(40);
            return Some(ShipInput {
                right: (1..20).contains(&diff),
                left: diff >= 20,
                forward: diff <= 3 || diff >= 37,
                backward: diff > 10 && diff < 30 && ball.0.hypot(ball.1) < 60.0,
                ..Default::default()
            });
        }
        let target = enemy?;
        let dist = target.0.hypot(target.1);
        // Direction 0 is up, clockwise, 40 steps per turn.
        let want =
            (target.0.atan2(-target.1).to_degrees().rem_euclid(360.0) / 9.0).round() as i32 % 40;
        let diff = (want - me.direction() as i32).rem_euclid(40);
        Some(ShipInput {
            right: (1..20).contains(&diff),
            left: diff >= 20,
            forward: dist > 250.0,
            backward: dist < 120.0,
            gun: diff <= 1 || diff >= 39,
            bomb: (diff <= 1 || diff >= 39) && dist < 500.0 && self.world.tick.is_multiple_of(300),
            ..Default::default()
        })
    }

    /// Menu, chat and other non-flying keys.
    ///
    /// There is no chat mode. Characters always land on the chat line, which is what
    /// SubSpace's own help tells the player: "To send a public message simply type
    /// it, then hit Enter." Enter sends; it opens nothing. A key that is both a
    /// character and a game key (the backquote for repel, a macro key) is settled by
    /// whether the line already has something on it, which is nullspace's rule in
    /// `OnCharacter`; the caller has already dropped the characters the game took.
    /// It is also why the menu's single letters work: they are live only while the
    /// menu is up.
    fn ui_input(
        &mut self,
        edges: &mut Vec<Action>,
        strokes: &[Stroke],
        (shift, ctrl): (bool, bool),
    ) {
        if self.help_open {
            self.help_input(strokes);
            edges.clear();
            return;
        }
        if self.arena_settings_open {
            self.arena_settings_input(strokes, ctrl);
            edges.clear();
            return;
        }
        if self.news_open {
            for stroke in strokes {
                // Scrolling takes the repeats, so the news can be held through;
                // closing it does not, so letting go does not close it twice.
                match stroke.key {
                    Some(KeyCode::ArrowUp) => self.news_scroll = self.news_scroll.saturating_sub(1),
                    Some(KeyCode::ArrowDown) => self.news_scroll += 1,
                    Some(KeyCode::PageUp) => self.news_scroll = self.news_scroll.saturating_sub(10),
                    Some(KeyCode::PageDown) => self.news_scroll += 10,
                    _ => {}
                }
                if let Some(KeyCode::Escape | KeyCode::Enter | KeyCode::NumpadEnter) =
                    stroke.first_press()
                {
                    self.news_open = false;
                }
            }
            self.news_scroll = self.news_scroll.min(self.news.len().saturating_sub(1));
            edges.clear();
            return;
        }
        let kept = self.arena_list_input(edges, strokes);
        let strokes = kept.as_slice();
        // Esc closes the voice menu, or throws away an Enter-opened chat line, and
        // does nothing else that frame (the game menu stays shut).
        let esc = strokes
            .iter()
            .any(|s| s.first_press() == Some(KeyCode::Escape));
        if esc && (self.voice.is_open() || (self.enter_to_chat && self.chat.open)) {
            if self.voice.is_open() {
                self.voice.close();
            } else {
                self.chat.cancel();
            }
            edges.retain(|a| *a != Action::Menu);
            return;
        }
        if edges.contains(&Action::Menu) {
            if self.zone_tables.is_open() {
                self.zone_tables.close();
                self.menu = false;
            } else if self.bot_menu {
                if !self.bots_ui.back() {
                    self.bot_menu = false;
                }
            } else {
                self.menu = !self.menu;
                if self.menu {
                    // So the menu can offer E where the zone allows it.
                    self.probe_settings_access();
                }
            }
            // Continuum shows the whole chat buffer while the menu is open
            // (nullspace `Game.cpp`); leaving it puts the log back at the newest.
            if !self.menu {
                self.chat.scroll_to_bottom();
            }
            edges.clear();
            return;
        }
        if self.menu {
            self.menu_input(edges, strokes);
            edges.clear();
            return;
        }
        let mut send = false;
        // Taken before the keys below: a key that sends a voice line closes the menu,
        // and must not then also fire a macro bound to the same key.
        let keys_typed = self.keys_type();
        for stroke in strokes {
            // The chat line is always live. Tab finishes a name on it rather than
            // dropping a bomb, but only once there is something to finish.
            if !self.chat.input.is_empty() && stroke.first_press() == Some(KeyCode::Tab) {
                self.complete_name();
                continue;
            }
            if let Some(c) = stroke.text {
                let route =
                    voice::route_char(self.enter_to_chat, self.chat.open, self.voice.is_open());
                match route {
                    voice::CharRoute::Chat => self.chat.type_char(c),
                    voice::CharRoute::Voice => match self.voice.press(c, self.clock) {
                        voice::VoiceStep::Send(code) => self.send_voice(code),
                        // A letter with nothing open: someone typing the old way.
                        voice::VoiceStep::Ignored
                            if !self.voice.is_open() && self.voice.hint_due(self.clock) =>
                        {
                            self.message(
                                "Press Enter to chat, or V for voice lines (Settings > Accessibility).",
                                color::YELLOW,
                            );
                        }
                        _ => {}
                    },
                }
            }
            // Backspace takes the repeats, so a held Backspace clears the line;
            // Enter and F1 act once, so a held Enter sends one message. In the
            // voice menu Backspace goes up a level, once per press.
            if self.voice.is_open() {
                if stroke.first_press() == Some(KeyCode::Backspace) {
                    self.voice.back(self.clock);
                }
            } else if stroke.key == Some(KeyCode::Backspace) {
                self.chat.backspace(ctrl);
            }
            match stroke.first_press() {
                Some(KeyCode::Enter | KeyCode::NumpadEnter)
                    if self.enter_to_chat && !self.chat.open =>
                {
                    self.voice.close();
                    self.chat.open();
                }
                Some(KeyCode::Enter | KeyCode::NumpadEnter) => send = true,
                Some(KeyCode::F1) => {
                    self.help_open = true;
                    self.help_page = 0;
                }
                _ => {}
            }
        }
        if send {
            let line = self.chat.submit();
            self.send_chat_line(&line);
        }
        self.run_macros(strokes, shift, ctrl, keys_typed);
        for e in edges.iter() {
            match e {
                Action::ShowFps => self.fps_view = self.fps_view.next(),
                Action::Spectate => self.toggle_spectator(),
                Action::Graphics => self.open_graphics(),
                Action::Screenshot => {
                    // Misc:DisableScreenshot: the arena forbids them.
                    let forbidden = self
                        .net
                        .as_ref()
                        .and_then(|n| n.session.settings())
                        .is_some_and(|s| s.disable_screenshot() != 0);
                    if forbidden {
                        self.message("This arena doesn't allow screenshots.", color::YELLOW);
                    } else {
                        self.screenshot_request = true;
                    }
                }
                Action::StatBox => self.statbox.cycle(),
                Action::Attach => self.toggle_attach(),
                Action::DetachTurrets => {
                    if let Some(net) = self.net.as_mut() {
                        net.session.detach_turrets();
                        net.flush();
                    }
                }
                Action::StatBoxUp => self.statbox.move_selection(false),
                Action::StatBoxDown => self.statbox.move_selection(true),
                Action::ZoomIn => self.scale = crate::config::step_zoom(self.scale, 1),
                Action::ZoomOut => self.scale = crate::config::step_zoom(self.scale, -1),
                _ => {}
            }
        }
    }

    /// Sends (or, offline, handles) a typed chat line; see [`chat`] for the prefixes.
    /// Settings changed mid-game. Turning Enter-to-chat off closes the voice menu
    /// and leaves any open line as a plain Continuum-style line.
    pub fn set_enter_to_chat(&mut self, on: bool) {
        self.enter_to_chat = on;
        if !on {
            self.voice.close();
            self.chat.open = false;
        }
    }

    /// The voice menu chose a line: the zone says it for us (`?v`, see the voice module).
    /// Offline there is no zone to answer, so the line is played and shown here.
    fn send_voice(&mut self, code: &str) {
        if self.net.is_some() {
            self.send_chat_line(&voice::voice_command(code, self.voice_pack));
            return;
        }
        if let Some(p) = voice::PHRASES.iter().find(|p| p.code == code) {
            if let Some(clip) = voice::clip_name(voice::sound_for(p.slot, self.voice_pack)) {
                self.sound(&clip, self.voice_gain(), None);
            }
            self.message(p.label, color::WHITE);
        }
    }

    /// Whether keys that type belong to the chat line or the voice menu right now.
    fn keys_type(&self) -> bool {
        voice::keys_type(
            self.enter_to_chat,
            self.chat.open,
            !self.chat.input.is_empty(),
            self.voice.is_open(),
        )
    }

    fn send_chat_line(&mut self, line: &str) {
        self.send_chat_as(line, false);
    }

    /// Sends a chat line; `macro_key` sends public text as a public macro, as
    /// Continuum does for macro keys.
    fn send_chat_as(&mut self, line: &str, macro_key: bool) {
        if line.is_empty() {
            return;
        }
        if line.starts_with('?') && self.client_command(line) {
            return;
        }
        // Continuum's % substitutions happen before the line is read as a prefix,
        // so ":%tickname:hi" works.
        let expanded = self.expand_macros(line);
        let line = expanded.as_str();
        let Some(net) = self.net.as_ref() else {
            if !self.training_line(line) {
                self.local_command(line);
            }
            return;
        };
        let players: Vec<ChatPlayer> = net
            .session
            .players()
            .map(|p| ChatPlayer {
                pid: p.pid,
                name: p.name.clone(),
                freq: p.freq,
            })
            .collect();
        let me_name = net.session.me().map(|p| p.name.clone()).unwrap_or_default();
        let me_squad = net
            .session
            .me()
            .map(|p| p.squad.clone())
            .unwrap_or_default();
        let ctx = ChatContext {
            players: &players,
            selected: self
                .statbox
                .selected()
                .filter(|&pid| pid != self.me_id as i16),
            last_private: self.chat.last_private(),
            squad: &me_squad,
        };
        let parsed = chat::parse(line, &ctx);
        let Some(net) = self.net.as_mut() else { return };
        match parsed {
            Line::SetFreq(freq) => {
                net.session.set_freq(freq);
                net.flush();
            }
            Line::Problem(why) => self.message(why, color::YELLOW),
            Line::Chat {
                kind,
                target,
                text,
                echo,
            } => {
                let kind = if macro_key && kind == chat_type::PUBLIC {
                    chat_type::PUBLIC_MACRO
                } else {
                    kind
                };
                net.session.send_chat(kind, target, &text);
                net.flush();
                // Servers don't echo your own messages; commands get their reply.
                // Your own line is shown as the type it was sent as, so it takes
                // the same colours and the same name column as everyone else's.
                if let Some(echo) = echo {
                    self.chat_message(kind, Some(me_name.clone()), echo);
                }
            }
        }
    }

    /// Tab while typing `:partial`: completes the player name, cycling on repeats.
    fn complete_name(&mut self) {
        let Some(net) = self.net.as_ref() else { return };
        let names: Vec<String> = net.session.players().map(|p| p.name.clone()).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        self.chat.complete_name(&refs);
    }

    /// Whether `key` would fire a macro, and so belongs to the game rather than to
    /// the chat line while that line is empty.
    fn is_macro_key(&self, key: KeyCode, (shift, ctrl): (bool, bool)) -> bool {
        self.macros
            .iter()
            .any(|(b, _)| b.key == key && b.mods.matches(shift, ctrl, b.key))
    }

    /// Macro keys (from the settings file): send their line when pressed. A macro on
    /// a key that types gives way to the chat line once that line has something on
    /// it, exactly as a binding does.
    fn run_macros(&mut self, strokes: &[Stroke], shift: bool, ctrl: bool, typing: bool) {
        // A macro key fires on the key going down, not on the OS repeating it:
        // leaning on one must not send the line thirty times a second.
        let lines: Vec<String> = self
            .macros
            .iter()
            .filter(|(b, _)| {
                strokes.iter().any(|s| s.first_press() == Some(b.key))
                    && b.mods.matches(shift, ctrl, b.key)
                    && !(typing && super::input::yields_to_chat(*b))
            })
            .map(|(_, text)| text.clone())
            .collect();
        for line in lines {
            self.send_chat_as(&line, true);
        }
    }

    /// Continuum's `%` substitutions in a line you send (they work in any message,
    /// not only in a macro). The set and their meanings are Trench Wars' own help
    /// file for Continuum players (`twcore/src/data/HelpResponses.txt`, the
    /// "&Macro &How" entries): `%selfname`, `%tickname` (the player ticked in the
    /// stat box), `%squad`, `%freq`, `%bounty`, `%flags`, `%energy`, `%killed`,
    /// `%killer`, `%coord`, `%area`, `%red`, `%redname`, `%redbounty`, `%redflags`.
    ///
    /// `%area` ("your general area on the map") and `%red` (name, bounty and flags
    /// of the closest flag carrier, in one string) are left alone: both are free
    /// text whose exact wording in Continuum is not recorded anywhere we have, and
    /// a wrong wording would read as the real thing. `%redname`, `%redbounty` and
    /// `%redflags` carry the same information unambiguously and are substituted.
    fn expand_macros(&self, line: &str) -> String {
        if !line.contains('%') {
            return line.to_string();
        }
        let me = self.me();
        let (my_name, my_squad, my_freq) = match self.net.as_ref().and_then(|n| n.session.me()) {
            Some(p) => (p.name.clone(), p.squad.clone(), p.freq),
            None => (String::new(), String::new(), me.freq as i16),
        };
        let ticked = self
            .statbox
            .selected()
            .and_then(|pid| self.net.as_ref()?.session.player(pid))
            .map(|p| p.name.clone())
            .unwrap_or_default();
        let carrier = self.closest_flag_carrier();
        let (x, y) = me.pos.to_f32();
        let mut out = line.to_string();
        // Longest names first, so `%redname` is not eaten by `%red`.
        let subs: [(&str, String); 10] = [
            (
                "%redbounty",
                carrier.as_ref().map_or(0, |c| c.1).to_string(),
            ),
            ("%redflags", carrier.as_ref().map_or(0, |c| c.2).to_string()),
            (
                "%redname",
                carrier.as_ref().map_or(String::new(), |c| c.0.clone()),
            ),
            ("%selfname", my_name),
            ("%tickname", ticked),
            ("%bounty", me.bounty.to_string()),
            ("%energy", me.energy_points().to_string()),
            ("%squad", my_squad),
            ("%coord", hud::map_coordinate(x, y)),
            ("%freq", my_freq.to_string()),
        ];
        for (key, value) in subs {
            if out.contains(key) {
                out = out.replace(key, &value);
            }
        }
        // These two are per-event rather than per-ship.
        if out.contains("%flags") {
            let carried = self
                .net
                .as_ref()
                .and_then(|n| n.session.me())
                .map_or(0, |p| p.flags);
            out = out.replace("%flags", &carried.to_string());
        }
        if out.contains("%killed") {
            out = out.replace("%killed", self.last_killed.as_deref().unwrap_or(""));
        }
        if out.contains("%killer") {
            out = out.replace("%killer", self.last_killer.as_deref().unwrap_or(""));
        }
        out
    }

    /// The nearest enemy carrying flags: (name, bounty, flags). Continuum draws
    /// enemy flag carriers red, which is where `%red*` gets its name.
    fn closest_flag_carrier(&self) -> Option<(String, u32, i16)> {
        let net = self.net.as_ref()?;
        let me = self.me();
        let my_freq = me.freq;
        let (mx, my) = me.pos.to_f32();
        let mut best: Option<(f32, (String, u32, i16))> = None;
        for p in net.session.players() {
            if p.flags <= 0 || p.freq as u16 == my_freq {
                continue;
            }
            let Some(i) = self.world.ship_index(p.pid as u16) else {
                continue;
            };
            let ship = &self.world.ships[i];
            let (x, y) = ship.pos.to_f32();
            let d = (x - mx).hypot(y - my);
            if best.as_ref().is_none_or(|(bd, _)| d < *bd) {
                best = Some((d, (p.name.clone(), ship.bounty, p.flags)));
            }
        }
        best.map(|(_, v)| v)
    }

    /// Asks for a ship (online the server decides; offline it happens at once).
    ///
    /// Spectator used to be refused offline -- `kind < SPECTATOR` -- so the
    /// sandbox had no way to stop flying, and the menu did not offer it. "There
    /// is no spectator mode anywhere in the game options menu" was that, and it
    /// was literally true wherever the player was offline. The offline arm now
    /// does exactly what the server's own ship change does online: the ship goes
    /// and the camera takes over where it was.
    /// Spectator mode on and off (F11, as in Continuum). Off goes back to the
    /// ship last flown.
    fn toggle_spectator(&mut self) {
        if self.is_replay() {
            return;
        }
        let kind = if self.spectating {
            self.last_ship
        } else {
            SPECTATOR
        };
        self.request_ship(kind);
    }

    fn request_ship(&mut self, kind: u8) {
        if !self.training_allows_ship(kind) {
            self.message("Training flies the Warbird for now.", color::YELLOW);
            return;
        }
        if kind != SPECTATOR {
            self.last_ship = kind;
        }
        if let Some(net) = self.net.as_mut() {
            net.session.set_ship(kind);
            net.flush();
            return;
        }
        // Where the ship was, read before it is taken away: stopping flying
        // leaves you watching from where you were, which is what a player means
        // by it. Online the zone decides where a spectator starts, so that path
        // takes the position of the placeholder the server put there instead.
        let (freq, was_at, old) = {
            let me = self.me();
            (me.freq, me.pos.to_f32(), me.kind)
        };
        let i = self.me_index();
        self.world.ships.remove(i);
        add_own_ship(&mut self.world, self.me_id, kind, freq);
        self.spectating = kind == SPECTATOR;
        if self.spectating {
            self.spec_cam = was_at;
        } else {
            self.spawn_warp_effect();
            self.training_ship_changed(old, kind);
        }
    }

    // --- Network -------------------------------------------------------------------------

    fn pump_network(&mut self) {
        let Some(net) = self.net.as_mut() else { return };
        let events = net.pump();
        let now_ticks = net.session.server_ticks(net.now_ms());
        let mut sim_events = Vec::new();
        for ev in events {
            match ev {
                SessionEvent::EnteredArena { pid } => {
                    self.dare_hud.clear(); // the zone resends what is live after our hello
                    self.replays.left_arena();
                    self.leave_arena(pid)
                }
                SessionEvent::Playing if self.arena_change => {
                    self.arena_change = false;
                    self.enter_arena();
                }
                SessionEvent::PlayerEntered(pid) => {
                    let Some(p) = self
                        .net
                        .as_ref()
                        .and_then(|n| n.session.player(pid))
                        .cloned()
                    else {
                        continue;
                    };
                    if pid as u16 != self.me_id {
                        if p.ship != SPECTATOR {
                            self.world
                                .add_remote_ship(pid as u16, p.ship, p.freq as u16);
                        }
                        self.message(format!("{} entered arena", p.name), color::GREEN);
                    }
                }
                SessionEvent::PlayerLeft(pid) => {
                    let id = pid as u16;
                    self.attachments
                        .retain(|rider, host| *rider != id && *host != id);
                    if pid as u16 != self.me_id {
                        self.world.remove_ship(pid as u16);
                    }
                }
                SessionEvent::ShipChanged { pid, ship, freq } => {
                    if pid as u16 == self.me_id {
                        self.place_spawn(freq as u16);
                        let i = self.me_index();
                        self.world.ships.remove(i);
                        add_own_ship(&mut self.world, self.me_id, ship, freq as u16);
                        self.spectating = ship == SPECTATOR;
                        if !self.spectating {
                            self.last_ship = ship;
                            self.spawn_warp_effect();
                        } else {
                            self.spec_cam = self.me().pos.to_f32();
                        }
                    } else {
                        self.world.remove_ship(pid as u16);
                        if ship != SPECTATOR {
                            self.world.add_remote_ship(pid as u16, ship, freq as u16);
                        }
                    }
                }
                SessionEvent::FreqChanged { pid, freq } => {
                    if let Some(i) = self.world.ship_index(pid as u16) {
                        self.world.ships[i].freq = freq as u16;
                    }
                    if pid as u16 == self.me_id {
                        self.place_spawn(freq as u16);
                    }
                }
                SessionEvent::PlayerMoved(pid) => {
                    let Some(pos) = self
                        .net
                        .as_ref()
                        .and_then(|n| n.session.player(pid))
                        .and_then(|p| p.position)
                    else {
                        continue;
                    };
                    let Some(i) = self
                        .world
                        .ship_index(pid as u16)
                        .filter(|_| pid as u16 != self.me_id)
                    else {
                        continue;
                    };
                    let age = now_ticks.wrapping_sub(pos.server_ticks);
                    let age = if (age as i32) < 0 { 0 } else { age };
                    if pos.x < 0 || pos.y < 0 {
                        // (-1, -1): dead or not yet spawned.
                        if self.world.ships[i].is_alive() {
                            self.world.ships[i].state = ShipState::Dead {
                                respawn_tick: self.world.tick,
                            };
                        }
                        continue;
                    }
                    let st = remote_state(&pos);
                    if let Some(c) = self.world.set_remote_state(i, &st, age) {
                        log::debug!(
                            "track {pid}: age {age} predicted off {:.1} px, drawn off {:.1} px{}",
                            c.predicted_px,
                            c.shown_px,
                            if c.snapped { ", jumped" } else { "" }
                        );
                        self.tracking.record(&c);
                    }
                }
                SessionEvent::PlayerFired { pid, at } => {
                    // Fire from the report snapshot independently of newer movement.
                    let Some(i) = self
                        .world
                        .ship_index(pid as u16)
                        .filter(|_| pid as u16 != self.me_id)
                        .filter(|&i| self.world.ships[i].is_alive())
                    else {
                        continue;
                    };
                    if at.x < 0 || at.y < 0 {
                        continue;
                    }
                    let age = now_ticks.wrapping_sub(at.server_ticks);
                    let age = if (age as i32) < 0 { 0 } else { age };
                    if let Some(w) = at.weapon.and_then(remote_weapon) {
                        self.world
                            .fire_remote(i, &remote_state(&at), w, age, &mut sim_events);
                    }
                }
                SessionEvent::Kill {
                    killer,
                    killed,
                    green,
                    ..
                } => {
                    let name = |pid: i16, s: &Self| {
                        s.net
                            .as_ref()
                            .and_then(|n| n.session.player(pid))
                            .map(|p| p.name.clone())
                            .unwrap_or_default()
                    };
                    let (kn, dn) = (name(killer, self), name(killed, self));
                    let bounty = self
                        .world
                        .ship_index(killed as u16)
                        .map_or(0, |i| self.world.ships[i].bounty);
                    let me = self.viewer_pid();
                    if killer == me {
                        self.last_killed = Some(dn.clone());
                    }
                    if killed == me {
                        self.last_killer = Some(kn.clone());
                    }
                    // nullspace: "name(bounty) killed by: killer", yellow when you
                    // are one of the two, green otherwise.
                    let colour = if killer == me || killed == me {
                        color::YELLOW
                    } else {
                        color::GREEN
                    };
                    self.message(format!("{dn}({bounty}) killed by: {kn}"), colour);
                    // A kill can leave a prize where the ship died, if it was moving.
                    if green > 0
                        && let Some(i) = self.world.ship_index(killed as u16)
                    {
                        let ship = &self.world.ships[i];
                        if ship.vel != Default::default() {
                            let p = ship.pos.pixels();
                            let (x, y) = ((p.x / 16).max(0) as u16, (p.y / 16).max(0) as u16);
                            self.world.spawn_death_green(x, y, green as i32);
                        }
                    }
                    if killed as u16 != self.me_id {
                        self.world
                            .kill_ship(killed as u16, killer as u16, &mut sim_events);
                    }
                }
                SessionEvent::Chat {
                    kind,
                    name,
                    text,
                    sound,
                    ..
                } => {
                    // Voice lines (128-255) and Continuum's classic chat sounds.
                    if let Some(clip) = voice::clip_name(sound) {
                        self.sound(&clip, self.voice_gain(), None);
                    }
                    if name.is_none()
                        && let Some(secs) = voice::silence_from_notice(&text)
                    {
                        self.voice.silenced_until = self.clock + secs as f32;
                    }
                    if let Some(from) = chat::private_sender(kind, name.as_deref(), &text) {
                        self.chat.saw_private(&from);
                    }
                    if name.is_none() && self.bots_feed.line(&text) {
                        continue;
                    }
                    if name.is_none() && self.bot_menu && self.bots_ui.reply(&text) {
                        continue;
                    }
                    if name.is_none() && self.settings_chat(&text) {
                        continue;
                    }
                    super::access::speak(kind, name.as_deref(), &text);
                    self.chat_message(kind, name, text);
                }
                SessionEvent::IncomingFile { name, data } => self.incoming_file(&name, &data),
                SessionEvent::TransferProgress {
                    name,
                    received,
                    total,
                } => self.settings_progress(&name, received, total),
                SessionEvent::News(text) => {
                    self.news = text.replace('\r', "").lines().map(str::to_string).collect();
                    self.message(
                        "Zone news received: Esc then N, or ?news, reads it.",
                        color::GREEN,
                    );
                }
                SessionEvent::Settings(cs) => {
                    self.world.settings = ArenaSettings::from_client_settings(&cs);
                    self.ball_rules = BallRules::from_arena(&self.world.settings);
                }
                SessionEvent::Seeds {
                    green_seed,
                    door_seed,
                    timestamp,
                } => {
                    self.world.prize_seed = green_seed;
                    self.world.reset_green_timer();
                    sim_events.extend(self.world.sync_doors(door_seed, timestamp));
                }
                SessionEvent::FlagLocation { id, x, y, freq } => {
                    self.flags.location(id, x, y, freq)
                }
                SessionEvent::FlagPickup { id, pid } => {
                    let freq = self.player_freq(pid);
                    let carry = self.carry_flags();
                    let was_dropped = self.flags.flags.get(id as usize).is_some_and(|f| !f.turf);
                    self.flags.pickup(id, freq, carry);
                    if pid as u16 == self.me_id {
                        self.sound("flag", 1.0, None);
                        let delay = self.flag_drop_delay();
                        if was_dropped && carry > 0 && delay > 0 && self.flag_deadline.is_none() {
                            self.flag_deadline = Some(self.clock + delay as f32 / 100.0);
                        }
                    }
                }
                SessionEvent::FlagsDropped { pid } => {
                    if pid as u16 == self.me_id {
                        self.flag_deadline = None;
                    }
                }
                SessionEvent::FlagVictory { freq, points } => {
                    self.flags.victory();
                    self.flag_deadline = None;
                    if let Some(line) = victory_line(freq, points) {
                        self.message(line, color::GREEN);
                    }
                }
                SessionEvent::TurfFlags(owners) => self.flags.turf(&owners),
                SessionEvent::FlagReward(rewards) => {
                    let mine = self.me().freq as i16;
                    if let Some(&(_, points)) = rewards.iter().find(|r| r.0 == mine) {
                        self.message(format!("Flag reward: {points} points"), color::GREEN);
                    }
                }
                SessionEvent::Ball(p) => {
                    log::debug!("ball report {p:?} at tick {}", self.world.tick);
                    let me = self.ball_player();
                    let now = self.world.tick;
                    let Self {
                        balls,
                        ball_rules,
                        world,
                        net,
                        ..
                    } = self;
                    let carrier = |pid: i16| {
                        net.as_ref()
                            .and_then(|n| n.session.player(pid))
                            .map(|p| (p.freq as u16, p.ship))
                    };
                    let solid = |x: i32, y: i32, f: u16| world.solid_for(x, y, f);
                    balls.report(&p, now, &me, ball_rules, carrier, &solid);
                }
                SessionEvent::Attached { pid, host } => {
                    if host >= 0 {
                        self.attachments.insert(pid as u16, host as u16);
                    } else {
                        self.attachments.remove(&(pid as u16));
                    }
                    if pid as u16 == self.me_id {
                        self.attached_to = (host >= 0).then_some(host as u16);
                        let msg = match self.attached_to {
                            Some(h) => format!("Attached to {}", self.player_name(h as i16)),
                            None => "Detached".to_string(),
                        };
                        self.message(msg, color::GREEN);
                    }
                }
                SessionEvent::TurretsDetached { pid } => {
                    self.attachments.retain(|_, host| *host != pid as u16);
                    if self.attached_to == Some(pid as u16) {
                        self.attached_to = None;
                        self.message("Detached", color::GREEN);
                    }
                }
                SessionEvent::Crown { on, ticks, pid } => {
                    let me = self.me_id;
                    let ids: Vec<u16> = if pid < 0 {
                        self.world.ships.iter().map(|s| s.id).collect()
                    } else {
                        vec![pid as u16]
                    };
                    for id in ids {
                        if on {
                            self.crowned.insert(id);
                        } else {
                            self.crowned.remove(&id);
                        }
                        if id == me {
                            self.crown_deadline = on.then(|| self.world.tick.wrapping_add(ticks));
                        }
                    }
                }
                SessionEvent::CrownTimer { ticks, add } => {
                    let base = match (add, self.crown_deadline) {
                        (true, Some(d)) => d,
                        _ => self.world.tick,
                    };
                    self.crown_deadline = Some(base.wrapping_add(ticks));
                }
                SessionEvent::Goal { freq, points } => {
                    self.message(
                        format!("Team {freq} scored a goal: {points} points"),
                        color::GREEN,
                    );
                    self.sound("goal", 1.0, None);
                }
                SessionEvent::Bricks(bricks) => {
                    if bricks.is_empty() {
                        self.world.clear_bricks();
                    }
                    for b in bricks {
                        self.world.place_server_brick(
                            (b.x1 as i32, b.y1 as i32),
                            (b.x2 as i32, b.y2 as i32),
                            b.freq as u16,
                            b.start_time,
                        );
                    }
                }
                SessionEvent::ObjectsToggled(toggles) => {
                    for (id, on) in toggles {
                        self.lvz.toggle(id, on, self.clock);
                    }
                }
                SessionEvent::DareHud(bytes) => {
                    // The client extensions share the packet: the replay policy's
                    // messages (extension 130) and the zone tables' are their own.
                    if self.replays.policy.apply(&bytes).is_some() {
                        log::debug!("replay policy: {:?}", self.replays.policy);
                    } else if self.zone_tables.apply(&bytes) {
                        // a table opens the menu box over the game, as the bots window does
                        self.menu = self.zone_tables.is_open() || (self.menu && self.bot_menu);
                    } else if !self.dare_hud.apply(&bytes, self.clock) {
                        log::debug!("dare hud: unreadable packet ({} bytes)", bytes.len());
                    }
                }
                SessionEvent::ObjectsChanged(changes) => {
                    for c in &changes {
                        self.lvz.change(c);
                    }
                }
                SessionEvent::GreenTaken { pid, x, y, prize } => {
                    self.world.remove_green_at(x as u16, y as u16);
                    // `Ship:PrizeShareLimit`: a teammate's green is shared with every
                    // ship we simulate locally (online, that is ours alone) whose bounty
                    // is still under its ship's share limit. `World::share_prize` skips
                    // the taker, warp prizes and spectators, and leaves the prize seed
                    // alone. Behaviour from the nullspace client (MIT):
                    // `OnPlayerPrizePkt` in `Game.cpp`.
                    if let Some(freq) = self
                        .net
                        .as_ref()
                        .and_then(|n| n.session.player(pid))
                        .map(|p| p.freq)
                    {
                        self.world.share_prize(
                            freq as u16,
                            pid as u16,
                            prize as i32,
                            &mut sim_events,
                        );
                    }
                }
                SessionEvent::ShipReset => {
                    let i = self.me_index();
                    if self.world.ships[i].is_alive() {
                        self.world.respawn(i);
                        self.spawn_warp_effect();
                    }
                }
                SessionEvent::WarpTo { x, y } => {
                    let i = self.me_index();
                    let ship = &mut self.world.ships[i];
                    ship.pos = Pos::from_pixels(x as i32 * 16 + 8, y as i32 * 16 + 8);
                    ship.prev_pos = ship.pos;
                    ship.vel = Default::default();
                }
                SessionEvent::PrizeReceived { count, prize } => {
                    let i = self.me_index();
                    for _ in 0..count.clamp(0, 100) {
                        self.world.apply_prize(i, prize as i32, &mut sim_events);
                    }
                }
                SessionEvent::ArenaList(arenas) => self.arenas_arrived(arenas),
                SessionEvent::Closed(_) => {
                    let msg = self
                        .net
                        .as_ref()
                        .and_then(|n| n.error.clone())
                        .unwrap_or_default();
                    self.message(format!("{msg}. Press Esc, then Q to go back."), color::RED);
                }
                _ => {}
            }
        }
        self.world.player_count = self
            .net
            .as_ref()
            .map(|n| n.session.players().count() as u32);
        if self.net.as_mut().is_some_and(|n| n.replay_just_ended()) {
            self.message("End of the replay. Esc then Q to go back.", color::YELLOW);
        }
        let files = self
            .net
            .as_mut()
            .map(|n| std::mem::take(&mut n.files))
            .unwrap_or_default();
        for (name, data) in files {
            self.load_lvz(&name, &data);
        }
        self.handle_events(&sim_events);
    }

    /// Rebuilds the atlas with the LVZ replacement sheets. On failure (say the atlas
    /// is full) the current art stays.
    fn rebuild_art(&mut self, r: &mut Renderer) {
        let built = custom_ships::load_art(
            &self.asset_dirs,
            self.tileset.as_deref(),
            &self.lvz.art_overrides,
        );
        match built {
            Ok((art, size, pixels)) => {
                // The old atlas is nobody's now: this frame's canvases are built from
                // `self.atlas` after this runs.
                r.free_texture(self.atlas);
                self.atlas = r.create_texture(size, size, &pixels);
                let built = super::lighting::Atlas {
                    texture: self.atlas,
                    art: &art,
                    size,
                    pixels: &pixels,
                };
                super::lighting::apply(
                    r,
                    built,
                    &self.asset_dirs,
                    &self.lvz.art_overrides,
                    self.lvz.file(super::lighting::LOOK_FILE),
                );
                self.art = art;
                self.map_revision += 1;
            }
            Err(e) => log::warn!("couldn't apply ship or LVZ graphics: {e}"),
        }
    }

    fn player_name(&self, pid: i16) -> String {
        self.net
            .as_ref()
            .and_then(|n| n.session.player(pid))
            .map_or_else(|| "?".to_string(), |p| p.name.clone())
    }

    /// F7: attach to the stat box's selected player, or detach if attached.
    fn toggle_attach(&mut self) {
        let target = if self.attached_to.is_some() {
            -1
        } else {
            match self.statbox.selected().filter(|&p| p != self.me_id as i16) {
                Some(p) => p,
                None => {
                    self.message(
                        "Select a teammate in the stat box first (Page Up/Down).",
                        color::YELLOW,
                    );
                    return;
                }
            }
        };
        if let Some(net) = self.net.as_mut() {
            net.session.attach(target);
            net.flush();
        }
    }

    /// Whether player `pid` shows as a flagger on the radar: carrying flags (when
    /// `Flag:FlaggerOnRadar` is set) or a ball (always, as in nullspace).
    pub(super) fn radar_flagger(&self, pid: u16) -> bool {
        let flags = self
            .net
            .as_ref()
            .and_then(|n| n.session.player(pid as i16))
            .is_some_and(|p| p.flags > 0);
        let ball =
            self.balls.balls.iter().flatten().any(|b| {
                b.state == super::balls::BallState::Carried && b.carrier == Some(pid as i16)
            });
        (flags && self.world.settings.flagger.on_radar) || ball
    }

    /// Seconds left on your crown, if you wear one.
    pub(super) fn crown_time_left(&self) -> Option<f32> {
        self.crown_deadline
            .map(|d| (d.wrapping_sub(self.world.tick) as i32).max(0) as f32 / 100.0)
    }

    /// Rides on the host while attached; reports your crown running out.
    fn turret_and_crown(&mut self) {
        if let Some(host) = self.attached_to {
            match self.world.ship_index(host) {
                Some(h) if self.world.ships[h].is_alive() => {
                    let (pos, vel) = (self.world.ships[h].pos, self.world.ships[h].vel);
                    let i = self.me_index();
                    let me = &mut self.world.ships[i];
                    me.pos = pos;
                    me.vel = vel;
                }
                // Host gone or dead: the server detaches us; stop following meanwhile.
                _ => self.attached_to = None,
            }
        }
        if let Some(d) = self.crown_deadline
            && (self.world.tick.wrapping_sub(d) as i32) >= 0
        {
            self.crown_deadline = None;
            if let Some(net) = self.net.as_mut() {
                net.session.crown_expired();
                net.flush();
            }
        }
    }

    /// Applies saved settings that can change mid-game.
    pub fn apply_settings(
        &mut self,
        volume: u32,
        macros: Vec<(super::input::Binding, String)>,
        palette: super::palette::PaletteKind,
    ) {
        self.palette = palette;
        if let Some(a) = self.audio.as_mut() {
            a.set_volume(volume);
        }
        self.macros = macros;
    }

    /// The zoom, the display's own whole-number scale, and the HUD, radar,
    /// chat and label settings. Cheap, so the settings window calls it on
    /// every change and the game behind it shows each one as it is made.
    pub fn set_view(&mut self, view: &crate::config::GameView, zoom: f32, base_scale: u32) {
        self.scale = crate::config::nearest_zoom(zoom);
        self.base_scale = base_scale.max(1);
        // The frame-rate line is the one the start chooses: F12 still moves
        // it, so it is set only when the setting itself changes.
        if view.frame_rate != self.view.frame_rate {
            self.fps_view = match view.frame_rate {
                crate::config::FrameRate::Off => hud::FpsView::Off,
                crate::config::FrameRate::On => hud::FpsView::Plain,
                crate::config::FrameRate::Detail => hud::FpsView::Detail,
            };
        }
        if view.chat_lines != self.view.chat_lines {
            self.chat
                .set_line_count(view.chat_lines.map(|n| n as usize));
        }
        if view.name_width != self.view.name_width {
            self.chat.namelen = view.name_width.clamp(1, crate::config::NAME_WIDTH_MAX) as usize;
        }
        self.view = *view;
        self.apply_watch_settings(view.killcam, view.replay_minutes);
    }

    /// Screen pixels to each pixel of the HUD, chat and menus: the display's
    /// own scale (or the zoom's whole part, where that is more), at the HUD
    /// size. Clicks on the menus are measured in these.
    pub fn hud_scale(&self) -> f32 {
        let base = self.base_scale.max(self.scale.floor() as u32).max(1) as f32;
        (base * self.view.hud_size as f32 / 100.0).max(1.0)
    }

    /// The share of their usual size the radar is drawn at, and how close in
    /// its map is.
    pub(super) fn radar_factors(&self) -> (f32, f32) {
        (
            self.view.radar_size as f32 / 100.0,
            self.view.radar_zoom as f32 / 100.0,
        )
    }

    /// Your ship as the ball code needs it.
    fn ball_player(&self) -> BallPlayer {
        let me = self.me();
        let p = me.pos.pixels();
        let v = me.vel.to_wire();
        BallPlayer {
            pid: self.me_id as i16,
            ship: if self.spectating { 8 } else { me.kind },
            freq: me.freq,
            x: p.x,
            y: p.y,
            vx: v.x,
            vy: v.y,
            direction: me.direction(),
            can_play: me.is_alive() && !self.spectating,
        }
    }

    /// Sends what the ball code decided (pickups, shots, goals).
    fn send_ball_actions(&mut self, actions: Vec<BallAction>) {
        if self.net.is_none() && self.in_training() {
            self.serve_ball(actions);
            return;
        }
        let Some(net) = self.net.as_mut() else { return };
        if actions.is_empty() {
            return;
        }
        let now = net.now_ms();
        for a in actions {
            match a {
                BallAction::Pickup { id, time } => net.session.pickup_ball(id, time),
                BallAction::Fire { id, pos, vel } => net.session.shoot_ball(now, id, pos, vel),
                BallAction::Goal { id, x, y } => net.session.goal(id, x, y),
            }
        }
        net.flush();
    }

    /// One tick of the balls: movement, pickups, goals, the carry timer.
    fn step_balls(&mut self) {
        if self.net.is_none() && !self.in_training() {
            return;
        }
        let me = self.ball_player();
        let now = self.world.tick;
        let Self {
            balls,
            ball_rules,
            world,
            ..
        } = self;
        if self.net.is_none() {
            // the training hosts its ball itself: never stale for want of a zone's report
            balls.heard_now(now);
        }
        let solid = |x: i32, y: i32, f: u16| world.solid_for(x, y, f);
        let goal = |x: i32, y: i32| world.map.get(x, y) == oss_sim::tile::GOAL;
        let actions = balls.step(now, &me, ball_rules, &solid, &goal);
        self.send_ball_actions(actions);
    }

    /// A player's team (yours if unknown).
    fn player_freq(&self, pid: i16) -> u16 {
        self.net
            .as_ref()
            .and_then(|n| n.session.player(pid))
            .map_or(self.me().freq, |p| p.freq as u16)
    }

    /// `Radar:MapZoomFactor`, online.
    pub(super) fn map_zoom(&self) -> Option<u32> {
        let z = self.settings_packet()?.map_zoom_factor();
        (z > 0).then_some(z as u32)
    }

    /// `Flag:HideFlags`: spectators don't see dropped flags.
    pub(super) fn hide_flags(&self) -> bool {
        self.net
            .as_ref()
            .and_then(|n| n.session.settings())
            .is_some_and(|s| s.hide_flags() != 0)
    }

    /// `Flag:CarryFlags` (0 offline).
    fn carry_flags(&self) -> u8 {
        self.net
            .as_ref()
            .and_then(|n| n.session.settings())
            .map_or(0, |s| s.carry_flags())
    }

    /// `Flag:FlagDropDelay` in ticks (0 = never).
    fn flag_drop_delay(&self) -> i32 {
        self.net
            .as_ref()
            .and_then(|n| n.session.settings())
            .map_or(0, |s| s.flag_drop_delay())
    }

    /// Flags you carry, as the server last said.
    pub(super) fn carried_flags(&self) -> u32 {
        if self.net.is_none() {
            return u32::from(self.training_carries_flag());
        }
        self.net
            .as_ref()
            .and_then(|n| n.session.me())
            .map_or(0, |p| p.flags.max(0) as u32)
    }

    /// Seconds until your carried flags drop, if timed.
    pub(super) fn flag_time_left(&self) -> Option<f32> {
        self.flag_deadline.map(|d| (d - self.clock).max(0.0))
    }

    /// Whether flags show and can be taken: not during `Flag:EnterGameFlaggingDelay`
    /// after entering, nor while the server has been silent for `Flag:FlagBlankDelay`.
    pub(super) fn flags_visible(&self) -> bool {
        let Some(net) = self.net.as_ref() else {
            return true;
        };
        let Some(cs) = net.session.settings() else {
            return true;
        };
        let enter = cs.enter_game_flagging_delay().max(0) as f32 / 100.0;
        let blank = cs.flag_blank_delay().max(0) as u64 * 10;
        let quiet = net.session.ms_since_data(net.now_ms());
        self.clock >= enter && (blank == 0 || quiet < blank)
    }

    /// `Flag:NoDataFlagDropDelay`: drop carried flags once the server has been
    /// silent that long (once per silence).
    fn drop_flags_on_silence(&mut self) {
        let Some(net) = self.net.as_mut() else { return };
        let Some(delay) = net
            .session
            .settings()
            .map(|cs| cs.no_data_flag_drop_delay())
        else {
            return;
        };
        let quiet = net.session.ms_since_data(net.now_ms());
        if delay <= 0 || quiet < delay as u64 * 10 {
            self.dropped_for_silence = false;
            return;
        }
        let carried = net.session.me().is_some_and(|p| p.flags > 0);
        if carried && !self.dropped_for_silence {
            self.dropped_for_silence = true;
            self.flag_deadline = None;
            net.session.drop_flags();
            net.flush();
        }
    }

    /// Asks for flags your ship touches, and drops carried flags when their time
    /// runs out.
    fn check_flags(&mut self) {
        self.drop_flags_on_silence();
        if self.net.is_none() || self.spectating || !self.flags_visible() {
            return;
        }
        let me = self.me();
        if !me.is_alive() {
            return;
        }
        let p = me.pos.pixels();
        let toucher = Toucher {
            x: p.x,
            y: p.y,
            radius: self.world.settings.ships[me.kind as usize % 8].radius_pixels(),
            freq: me.freq,
            carried: self.carried_flags(),
        };
        let carry = self.carry_flags();
        let wanted = self.flags.touched(toucher, carry, self.clock);
        let expired = self.flag_deadline.is_some_and(|d| self.clock >= d);
        let Some(net) = self.net.as_mut() else { return };
        for id in wanted {
            net.session.pickup_flag(id);
        }
        if expired {
            self.flag_deadline = None;
            net.session.drop_flags();
        }
        net.flush();
    }

    /// Online: the server put us in a different arena (`?go`, or a server-side move).
    /// Everything the old arena owned goes now — its remote ships, bricks, flags,
    /// balls, turrets and crowns, and its LVZ objects together with the textures they
    /// uploaded, which until this existed stayed on the GPU for the rest of the
    /// session. Our own ship and the old map stay on screen until the new arena's map
    /// arrives at [`Sandbox::enter_arena`]; the arena gives us a new player id, so the
    /// ship takes it with it.
    fn leave_arena(&mut self, pid: i16) {
        log::info!(
            "leaving arena: dropping {} remote ship(s), {} LVZ object(s), {} LVZ image(s),              {} crowned player(s), {} turret(s)",
            self.world
                .ships
                .iter()
                .filter(|s| s.id != self.me_id)
                .count(),
            self.lvz.objects.len(),
            self.lvz.images.len(),
            self.crowned.len(),
            self.attachments.len(),
        );
        self.arena_change = true;
        // Whatever the tutorial was showing belongs to the arena being left: a
        // `?go` out of it gets no `end` line from the zone.
        self.reveals.clear();
        self.waypoint = None;
        #[cfg(target_arch = "wasm32")]
        crate::web::tutorial_left_arena();
        // Who may edit settings is a question for each arena.
        self.arena_settings = None;
        self.arena_settings_open = false;
        self.settings_wanted = false;
        self.settings_access = arena_settings::Access::Unknown;
        let new_id = if self.is_replay() {
            self.me_id
        } else {
            pid as u16
        };
        self.world.ships.retain(|s| s.id == self.me_id);
        match self.world.ships.first_mut() {
            Some(s) => s.id = new_id,
            // Nothing to carry over (we were a spectator the world never held): the
            // screen still needs a ship to take its camera from until the new arena
            // builds its own.
            None => {
                let i = self.world.add_remote_ship(new_id, 0, 0);
                self.world.ships[i].takes_damage = false;
            }
        }
        self.me_id = new_id;
        self.world.clear_bricks();
        self.brick_count = 0;
        self.lvz.clear();
        self.flags = Flags::new(Vec::new());
        self.flag_deadline = None;
        self.balls = Balls::default();
        self.attached_to = None;
        self.attachments.clear();
        self.crowned.clear();
        self.crown_deadline = None;
        self.effects.clear();
        self.statbox = StatBox::default();
        self.last_killed = None;
        self.last_killer = None;
    }

    /// Online: the new arena's map, settings and player list are all in, so the world
    /// is rebuilt around them. The atlas is left to [`Sandbox::rebuild_art`] on the
    /// next frame, which is where this has a renderer to hand.
    fn enter_arena(&mut self) {
        // A list of the arenas seen from the last one is stale in this one.
        self.arena_list = None;
        let Some(net) = self.net.as_ref() else { return };
        let (Some((_, map_bytes)), Some(settings)) =
            (net.map.clone(), net.session.settings().cloned())
        else {
            log::warn!("entered an arena with no map or no settings; keeping the old one");
            return;
        };
        let green_seed = net.seeds.map_or(0, |s| s.0);
        let (mut world, objects) = arena_world(&map_bytes, &settings, green_seed);
        world.set_tick(net.session.server_ticks(net.now_ms()));
        world.player_count = Some(net.session.players().count() as u32);
        if let Some((_, door_seed, timestamp)) = net.seeds {
            world.sync_doors(door_seed, timestamp);
        }
        let replay = net.is_replay();
        let me = net.session.me().cloned();
        let freq = me.as_ref().map_or(0, |p| p.freq as u16);
        if let Some((center, radius)) = spawn_area(&settings, freq) {
            world.spawn_center = center;
            world.spawn_radius = radius;
        }
        for p in net.session.players() {
            if (replay || Some(p.pid) != me.as_ref().map(|m| m.pid)) && p.ship != SPECTATOR {
                world.add_remote_ship(p.pid as u16, p.ship, p.freq as u16);
            }
        }
        let own_ship = match (replay, &me) {
            (false, Some(p)) => p.ship,
            _ => SPECTATOR,
        };
        add_own_ship(&mut world, self.me_id, own_ship, freq);
        let level = oss_formats::Level::parse(&map_bytes).ok();
        let tileset = level
            .as_ref()
            .and_then(|l| l.tileset.as_ref())
            .map(|t| t.bytes.clone());
        let tileset_changed = self.tileset != tileset;
        self.tileset = tileset;
        self.objects = objects;
        self.flags = Flags::new(
            self.objects
                .iter()
                .filter(|o| o.id == oss_sim::tile::FLAG)
                .map(|o| (o.x as i32, o.y as i32))
                .collect(),
        );
        self.ball_rules = BallRules::from_arena(&world.settings);
        self.world = world;
        self.spectating = own_ship == SPECTATOR;
        self.spec_follow = None;
        self.spec_cam = (8192.0, 8192.0);
        // The radar image always has to be built again; the atlas only when the new
        // map brought a different tileset. Watching a live `?go` showed it being built
        // twice per arena change otherwise — once for the LVZ teardown, then again
        // here for a tileset that had not moved.
        self.lvz.art_changed |= tileset_changed;
        self.map_revision += 1;
        let (arena, map_name) = self
            .net
            .as_ref()
            .map(|n| {
                (
                    n.session.config().arena.clone(),
                    n.map.as_ref().map(|(name, _)| name.clone()),
                )
            })
            .unwrap_or_default();
        let arena = arena.unwrap_or_else(|| "(public)".into());
        log::info!(
            "entered arena {arena}: map {} ({} bytes, crc {:08x}, {} objects, tileset {}),              {} player(s), {} ship(s), map revision {}",
            map_name.unwrap_or_else(|| "?".into()),
            map_bytes.len(),
            oss_proto::checksum::crc32(&map_bytes),
            self.objects.len(),
            match &self.tileset {
                Some(t) => format!("{} bytes", t.len()),
                None => "none (bundled tiles)".to_string(),
            },
            self.net.as_ref().map_or(0, |n| n.session.players().count()),
            self.world.ships.len(),
            self.map_revision,
        );
        self.message(
            format!("Entered arena {}.", arenas::shown_name(&arena)),
            color::GREEN,
        );
        self.announce_tutorial_client();
    }

    /// Adds an LVZ file's objects (logged and skipped if it doesn't parse).
    /// Leaves the zone, when this game is an online one.
    pub fn disconnect(&mut self) {
        if let Some(net) = self.net.as_mut() {
            net.disconnect();
        }
    }

    pub fn load_lvz(&mut self, name: &str, data: &[u8]) {
        match self.lvz.add_file(name, data, self.clock) {
            // The shown count is the useful half: an object whose mode is
            // SHOW_ALWAYS or an arena/zone entry is drawn as soon as the file
            // loads, while a SERVER_CONTROLLED one waits to be toggled.
            Ok(n) => {
                // The waiting count is only meaningful after the arena's last file:
                // a pack that defines objects in one `.lvz` and their graphics in
                // another leaves images waiting until the second one lands.
                let waiting = match self.lvz.unresolved_images() {
                    0 => String::new(),
                    n => {
                        let mut names = self.lvz.unresolved_image_names();
                        let more = names.len().saturating_sub(4);
                        names.truncate(4);
                        let more = if more == 0 {
                            String::new()
                        } else {
                            format!(" and {more} more")
                        };
                        format!(", {n} image(s) waiting for {}{more}", names.join(", "))
                    }
                };
                log::info!(
                    "{name}: {n} LVZ objects ({} of {} shown){waiting}",
                    self.lvz.shown().count(),
                    self.lvz.objects.len()
                )
            }
            Err(e) => log::warn!("LVZ {e}"),
        }
    }

    /// Online, keeps the world's tick count on the server's clock: a large jump (a
    /// stall, or a clock resync) moves the clock; small drift is worked off by
    /// running the clock 5% fast or slow (invisible) until it is back within a tick.
    /// Adding or dropping a whole 10 ms tick at once made your ship hop on screen.
    /// `dt` is the real time this frame covered, so the correction takes as long at
    /// 30 frames a second as at 270 or in a covered window that loops far faster.
    fn sync_clock(&mut self, dt: Duration) {
        let Some(net) = self.net.as_ref() else { return };
        let target = net.session.server_ticks(net.now_ms());
        let pending = (self.acc.as_nanos() / TICK.as_nanos()) as i32;
        let drift = target.wrapping_sub(self.world.tick) as i32 - pending;
        if drift.unsigned_abs() > 200 {
            log::debug!("clock: moved {drift} ticks to the server's");
            self.world.tick = target;
            self.acc = Duration::ZERO;
            self.slewing = false;
        } else {
            (self.acc, self.slewing) = slew(self.acc, drift, self.slewing, dt);
        }
    }

    /// Sends an extra position update the tick your motion changes (start or stop
    /// thrusting, afterburners, turning), on top of the regular timed ones, so every
    /// other client corrects its prediction of your ship at once instead of up to
    /// `SendPositionDelay` later. At most one per
    /// [`oss_session::sim::MOTION_SEND_GAP`]; a change inside the gap goes out when it
    /// ends, if it still stands (the rule lives in [`MotionReports`], shared with the
    /// bots).
    fn report_motion_change(&mut self, input: ShipInput) {
        if self.spectating {
            return;
        }
        let Some(i) = self.world.ship_index(self.me_id) else {
            return;
        };
        let ship = &self.world.ships[i];
        if !ship.is_alive() {
            self.motion.reset();
            return;
        }
        let motion = Motion::of(ship, &input);
        let tick = self.world.tick;
        if !self.motion.due(tick, motion) {
            return;
        }
        let behind = self.acc.saturating_sub(TICK);
        let Some(net) = self.net.as_mut().filter(|n| !n.is_replay()) else {
            return;
        };
        if net.session.state() != oss_session::State::Playing {
            return;
        }
        let now = net.now_ms();
        // A regular update is going out at the end of this frame anyway, with this
        // change in it.
        if !net.session.position_due(now) {
            net.session
                .send_position_at(now, state_ms(now, behind), &own_position(ship, None));
        }
        self.motion.sent(tick, motion);
    }

    /// Reports what your ship did this tick (weapons, death) to the server.
    fn report(&mut self, events: &[Event]) {
        // Called inside the tick loop before this tick's TICK leaves the accumulator,
        // so the time still unsimulated after this tick is `acc - TICK`.
        let behind = self.acc.saturating_sub(TICK);
        let Some(net) = self.net.as_mut() else { return };
        let i = self.world.ship_index(self.me_id).unwrap_or(0);
        let me = &self.world.ships[i];
        let now = net.now_ms();
        let at = state_ms(now, behind);
        for e in events {
            if let Some(w) = weapon_for(e, me) {
                net.session
                    .send_position_at(now, at, &own_position(me, Some(w)));
            }
            if let Event::GreenTaken { ship, x, y, prize } = e
                && *ship == self.me_id
            {
                net.session.send_take_green(now, *x, *y, *prize);
            }
            if let Event::ShipKilled { ship, killer, .. } = e
                && *ship == self.me_id
            {
                net.session
                    .send_death(*killer as i16, me.bounty.min(u16::MAX as u32) as u16);
                net.flush();
            }
        }
    }

    fn send_position_if_due(&mut self) {
        if self.spectating {
            let (x, y) = self.spec_cam;
            if let Some(net) = self.net.as_mut() {
                let now = net.now_ms();
                if net.session.position_due(now) {
                    let pos = oss_session::OwnPosition {
                        x: x as i16,
                        y: y as i16,
                        ..Default::default()
                    };
                    net.session.send_position(now, &pos);
                }
            }
            return;
        }
        let i = self.me_index();
        let behind = self.acc;
        let Some(net) = self.net.as_mut() else { return };
        let now = net.now_ms();
        if net.session.position_due(now) {
            net.session.send_position_at(
                now,
                state_ms(now, behind),
                &own_position(&self.world.ships[i], None),
            );
        }
    }

    // --- Sound and effects -------------------------------------------------------------------

    fn update_engine_sound(&mut self) {
        let ship = self.me();
        let (fwd, rev) = match (ship.is_alive() && !self.spectating, ship.thrusting) {
            (true, 1) => (Some("thrust"), None),
            (true, -1) => (None, Some("rev")),
            _ => (None, None),
        };
        let gain = if ship.afterburning { 0.55 } else { 0.4 };
        if let Some(a) = self.audio.as_mut() {
            a.set_loop(0, fwd, gain);
            a.set_loop(1, rev, gain);
        }
    }

    fn handle_events(&mut self, events: &[Event]) {
        let me = self.me_id;
        // A bomb went off this tick and you took damage: a bomb hit you.
        let bomb = events.iter().any(|e| {
            matches!(
                e,
                Event::Explosion {
                    kind: ProjectileKind::Bomb | ProjectileKind::Mine | ProjectileKind::Thor,
                    ..
                }
            )
        });
        if bomb
            && events
                .iter()
                .any(|e| matches!(e, Event::ShipHit { ship, .. } if *ship == me))
        {
            self.jitter_left = self.jitter_time();
        }
        let ship_pos = |w: &World, id: u16| w.ships.iter().find(|s| s.id == id).map(|s| s.pos);
        for e in events {
            match e {
                Event::FiredGun { ship, level, .. } => {
                    let at = ship_pos(&self.world, *ship);
                    self.sound(&format!("gun{}", (*level).min(3) + 1), 0.8, at);
                }
                Event::FiredBomb { ship, level } => {
                    let at = ship_pos(&self.world, *ship);
                    let emp = self
                        .world
                        .ships
                        .iter()
                        .find(|s| s.id == *ship)
                        .is_some_and(|s| self.world.settings.ships[s.kind as usize].emp_bomb);
                    let name = if emp { "ebomb" } else { "bomb" };
                    self.sound(&format!("{name}{}", (*level).min(3) + 1), 0.9, at);
                }
                Event::LaidMine { ship, level } => {
                    let at = ship_pos(&self.world, *ship);
                    self.sound(&format!("mine{}", (*level).min(3) + 1), 0.9, at);
                }
                Event::BurstFired { ship } => {
                    self.sound("burst", 0.9, ship_pos(&self.world, *ship))
                }
                Event::ThorFired { ship } => self.sound("thor", 0.9, ship_pos(&self.world, *ship)),
                Event::DecoyLaunched { ship } => {
                    self.sound("decoy", 0.9, ship_pos(&self.world, *ship))
                }
                Event::RocketStarted { ship } => {
                    self.sound("rocket1", 0.9, ship_pos(&self.world, *ship))
                }
                Event::Repelled { ship, pos } => {
                    let (x, y) = pos.to_f32();
                    self.effect(EffectKind::Repel, x, y);
                    self.sound("repel", 0.9, ship_pos(&self.world, *ship));
                }
                Event::BrickDropped { ship, x, y, .. } => {
                    self.map_revision += 1;
                    if *ship == me
                        && let Some(net) = self.net.as_mut()
                    {
                        net.session.send_brick(*x as i16, *y as i16);
                    }
                }
                Event::PortalPlaced { ship, .. } if *ship == me => self.sound("warppnt", 0.9, None),
                Event::Warped { ship, from, to } => {
                    let (x, y) = from.to_f32();
                    self.effect(EffectKind::Warp, x, y);
                    if *ship == me {
                        let (x, y) = to.to_f32();
                        self.effect(EffectKind::Warp, x, y);
                        self.sound("warp", 1.0, None);
                    }
                }
                Event::Antiwarped { ship } if *ship == me => {
                    self.message("Warp blocked by enemy antiwarp.", color::YELLOW)
                }
                Event::WarpNeedsEnergy { ship } if *ship == me => {
                    self.message("Not enough energy to warp.", color::YELLOW)
                }
                Event::MultifireToggled { on, ship } if *ship == me => {
                    self.sound(if *on { "multion" } else { "multioff" }, 0.8, None);
                }
                Event::Toggled {
                    ship,
                    toggle: t,
                    on,
                } if *ship == me => {
                    let name = match (*on, *t) {
                        (false, _) => "off",
                        (true, toggle::STEALTH) => "stealth",
                        (true, toggle::CLOAK) => "cloak",
                        (true, toggle::XRADAR) => "xradar",
                        (true, _) => "antiwarp",
                    };
                    self.sound(name, 0.8, None);
                }
                Event::PrizeTaken { ship, prize } if *ship == me => {
                    self.sound("prize", 0.8, None);
                    if let Some(p) = Prize::from_id(prize.unsigned_abs().min(255) as u8) {
                        let bad = *prize < 0;
                        hud::prize_message(&mut self.notice, p.message(bad), bad, self.clock);
                        if p == Prize::Warp && *prize > 0 {
                            self.spawn_warp_effect();
                        }
                    }
                }
                // Continuum only plays the bounce sound for hard hits (>= 3 tiles/s).
                Event::WallBounce { ship, speed } if *ship == me && *speed >= 480 => {
                    self.sound("bounce", 0.7, None);
                }
                Event::Explosion { pos, kind, emp, .. } => {
                    let (x, y) = pos.to_f32();
                    let (effect, name) = match kind {
                        ProjectileKind::Bullet
                        | ProjectileKind::Shrapnel
                        | ProjectileKind::Burst => (EffectKind::BulletExplosion, "explode0"),
                        _ if *emp => (EffectKind::EmpExplosion, "ebombex"),
                        _ => (EffectKind::BombExplosion, "explode2"),
                    };
                    self.effect(effect, x, y);
                    self.sound(name, 0.9, Some(*pos));
                }
                Event::ShipKilled {
                    pos, ship, killer, ..
                } => {
                    if *ship == me {
                        self.lvz
                            .trigger(oss_proto::objects::mode::DEATH, self.clock);
                    } else if *killer == me {
                        self.lvz.trigger(oss_proto::objects::mode::KILL, self.clock);
                    }
                    let (x, y) = pos.to_f32();
                    self.effect(EffectKind::ShipExplosion, x, y);
                    self.sound("explode1", 1.0, Some(*pos));
                }
                Event::Respawned { ship } if *ship == me => self.spawn_warp_effect(),
                Event::DoorsChanged { .. } => self.map_revision += 1,
                _ => {}
            }
        }
    }

    fn spawn_exhaust(&mut self) {
        if !self.world.tick.is_multiple_of(4) {
            return;
        }
        let mut puffs = Vec::new();
        for ship in &self.world.ships {
            if !ship.is_alive() || ship.thrusting == 0 {
                continue;
            }
            let rocket = oss_sim::ship::active(self.world.tick, ship.rocket_end_tick);
            let h = oss_sim::fixed::DIRECTION_HEADINGS[ship.direction() as usize];
            let back = if ship.thrusting > 0 { -1.0 } else { 1.0 };
            let (x, y) = ship.pos.to_f32();
            let one = oss_sim::fixed::UNIT_ONE as f32;
            let (hx, hy) = (h.x as f32 / one, h.y as f32 / one);
            let kind = if rocket {
                EffectKind::RocketExhaust
            } else {
                EffectKind::Exhaust
            };
            puffs.push((kind, x + hx * 14.0 * back, y + hy * 14.0 * back));
        }
        for (kind, x, y) in puffs {
            self.effect(kind, x, y);
        }
    }

    // --- Drawing ----------------------------------------------------------------------------

    /// Queues the whole frame on the renderer and returns the starfield parameters.
    pub fn draw(&mut self, r: &mut Renderer) -> StarParams {
        // Counted here rather than in `update`, which a browser also runs
        // between redraws: the figure is frames drawn.
        let now = Instant::now();
        self.fps.frame(now);
        self.perf.drew(now);
        let alpha = self.acc.as_secs_f32() / TICK.as_secs_f32();
        // The killcam draws a moment of its film instead of now.
        let film = self.film_in();
        let alpha = film.map_or(alpha, |(_, a)| a);
        let cam = film.map_or_else(|| self.camera(alpha), |(cam, _)| cam);
        let tints = self.palette.text_tints();
        // Before the canvases below take a copy of `self.atlas`, or they spend the
        // frame drawing the old atlas with the new art's regions.
        self.lvz.upload(r);
        let custom = custom_ships::revision();
        if self.lvz.art_changed || custom != self.custom_ships_seen {
            self.lvz.art_changed = false;
            self.custom_ships_seen = custom;
            self.rebuild_art(r);
        }
        let mut c = Canvas::new(&self.art, self.atlas, r.size(), self.scale, cam);
        c.tints = tints;
        // The interface (HUD, text, stat box, LVZ screen objects) can be drawn larger
        // than the world for readability.
        let mut ui = Canvas::new(&self.art, self.atlas, r.size(), self.hud_scale(), cam);
        ui.tints = tints;
        ui.radar_size = self.radar_factors().0;
        // The chat log at the player's own chat size, over the HUD's.
        let chat_scale = self.hud_scale() * super::access::current().chat_factor();
        let mut chat_c = Canvas::new(&self.art, self.atlas, r.size(), chat_scale, cam);
        chat_c.tints = tints;
        let chat_rows = self.chat.visible_rows(chat_c.view_h, false) as f32;
        let chat_top = (chat_c.view_h - 16.0 - chat_rows * 12.0) * chat_c.scale / ui.scale.max(1.0);
        self.radar_line = hud::radar_text(ui.cam.0, ui.cam.1);
        self.screen_refs = hud::screen_refs(
            &ui,
            self.statbox_corner,
            chat_top,
            self.spectating,
            &self.radar_line,
        );
        // Lighting under the player's clarity caps, which a zone never overrides.
        let caps = super::clarity::current();
        r.begin_world(crate::gfx::LightCaps {
            light: caps.light_factor(),
            bloom: caps.bloom_factor(),
            flash: caps.flash_factor(),
        });
        view::draw_world(self, &c, &ui, r, alpha);
        r.end_world();
        hud::draw(self, &ui, r);
        if film.is_some() {
            self.film_out();
        }
        let (clock, refs) = (self.clock, self.screen_refs);
        self.lvz.draw(layer::AFTER_GAUGES, &c, &ui, r, clock, &refs);
        if self.hud_shows(HudPart::Statbox) {
            self.draw_statbox(&ui, r);
        } else {
            self.statbox_corner = (0.0, 0.0);
        }
        if self.hud_shows(HudPart::Chat) {
            self.draw_log(&chat_c, r);
        }
        self.lvz.draw(layer::AFTER_CHAT, &c, &ui, r, clock, &refs);
        self.lvz.draw(layer::TOP_MOST, &c, &ui, r, clock, &refs);
        // Over the zone's LVZ, so nothing covers the tutorial's guidance.
        hud::draw_waypoint(self, &c, &ui, r);
        hud::draw_notice(self, &ui, r);
        // The glow on the HUD parts the tutorial has just revealed.
        hud::draw_reveals(self, &ui, r);
        self.draw_arena_list(&ui, r);
        if self.menu {
            self.draw_menu(&ui, r);
        }
        if self.arena_settings_open {
            self.draw_arena_settings(&ui, r);
        }
        if self.news_open {
            self.draw_news(&ui, r);
        }
        self.draw_watching(&ui, r);
        if self.help_open {
            self.draw_help(&ui, r);
        }
        StarParams {
            camera: [cam.0, cam.1],
            scale: c.scale,
        }
    }

    /// Whose point of view the stat box takes: yours, or the recorder's in a replay.
    fn viewer_pid(&self) -> i16 {
        if self.me_id == REPLAY_VIEWER {
            self.net
                .as_ref()
                .and_then(|n| n.session.pid())
                .unwrap_or(-1)
        } else {
            self.me_id as i16
        }
    }

    /// Whether this is a replay being played back.
    pub(super) fn is_replay(&self) -> bool {
        self.me_id == REPLAY_VIEWER
    }

    /// Recording the visit to a replay file.
    pub(super) fn recording(&self) -> bool {
        self.net.as_ref().is_some_and(|n| n.recording_to_file())
    }

    /// The players the stat box lists: everyone in the arena online, just you offline.
    fn statbox_entries(&self) -> Vec<statbox::Entry> {
        let Some(net) = self.net.as_ref() else {
            let me = self.me();
            let mut entries = vec![statbox::Entry {
                pid: self.me_id as i16,
                name: "You".into(),
                freq: me.freq as i16,
                kill_points: me.bounty.min(i32::MAX as u32) as i32,
                ..Default::default()
            }];
            // The training's bots are in the list too.
            if let Some(t) = self.training.as_ref() {
                for (id, name) in t.bots() {
                    let Some(ship) = self.world.ship_index(id).map(|i| &self.world.ships[i]) else {
                        continue;
                    };
                    entries.push(statbox::Entry {
                        pid: id as i16,
                        name: name.to_string(),
                        freq: ship.freq as i16,
                        kill_points: ship.bounty.min(i32::MAX as u32) as i32,
                        ..Default::default()
                    });
                }
            }
            return entries;
        };
        net.session
            .players()
            .map(|p| statbox::Entry {
                pid: p.pid,
                name: p.name.clone(),
                squad: p.squad.clone(),
                spectator: p.ship == SPECTATOR,
                freq: p.freq,
                kill_points: p.kill_points,
                flag_points: p.flag_points,
                wins: p.wins,
                losses: p.losses,
                flags: p.flags,
            })
            .collect()
    }

    fn draw_statbox(&mut self, c: &Canvas, r: &mut Renderer) {
        let entries = self.statbox_entries();
        let Some(l) = self.statbox.layout(self.viewer_pid(), &entries) else {
            // Measured: with the player list closed Continuum puts reference 3 at the
            // screen origin, on top of reference 0, rather than leaving it where the
            // box last was.
            self.statbox_corner = (0.0, 0.0);
            return;
        };
        let (x, y, w, h) = l.rect;
        self.statbox_corner = (x + w + 3.0, y + h);
        c.rect(r, x, y, w + 3.0, h, [0.0, 0.0, 0.0, 0.75]);
        c.rect(r, x, l.separator, w + 3.0, 1.0, [0.45, 0.45, 0.55, 1.0]);
        for &(mx, my, m) in &l.markers {
            let colour = match m {
                statbox::Marker::Selected => [0.95, 0.85, 0.2, 1.0],
                statbox::Marker::Spectator => [0.5, 0.5, 0.5, 1.0],
                statbox::Marker::SelectedSpectator => [0.95, 0.55, 0.2, 1.0],
            };
            c.rect(r, mx + 1.0, my + 1.0, 5.0, 5.0, colour);
        }
        for t in &l.texts {
            let width = t.text.chars().count() as f32 * 8.0;
            let x = match t.align {
                statbox::Align::Left => t.x,
                statbox::Align::Right => t.x - width,
                statbox::Align::Center => (t.x - width / 2.0).floor(),
            };
            c.text(r, x, t.y, t.color, &t.text);
        }
    }

    /// The voice menu, while open: a box just above the chat log listing the
    /// current level (`KEY  Label`, sub-menus marked), and the silence countdown.
    fn draw_voice_panel(&self, c: &Canvas, r: &mut Renderer, bottom: f32) {
        let Some(header) = self.voice.header() else {
            return;
        };
        let mut rows: Vec<(u32, String)> = vec![(color::YELLOW, header)];
        for (key, label, menu) in self.voice.entries() {
            let more = if menu { " >" } else { "" };
            rows.push((
                color::WHITE,
                format!("{}  {label}{more}", key.to_ascii_uppercase()),
            ));
        }
        let left = self.voice.silenced_until - self.clock;
        if left > 0.0 {
            rows.push((color::YELLOW, format!("Silenced - {}s", left.ceil() as u32)));
        }
        let chars = rows
            .iter()
            .map(|(_, t)| t.chars().count())
            .max()
            .unwrap_or(0);
        let (w, h) = (chars as f32 * 8.0 + 8.0, rows.len() as f32 * 12.0 + 4.0);
        let (x, top) = (8.0, (bottom - h - 4.0).max(4.0));
        c.panel(r, x, top, w, h);
        for (i, (colour, text)) in rows.iter().enumerate() {
            c.text(r, x + 4.0, top + 2.0 + i as f32 * 12.0, *colour, text);
        }
    }

    fn draw_log(&self, c: &Canvas, r: &mut Renderer) {
        let mut y = c.view_h - 16.0;
        // The log stops short of the radar, as in Continuum, and wraps there.
        let width = chat_width(c);
        let mut rows = self.chat.visible_rows(c.view_h, self.menu);
        if !self.chat.input.is_empty() || self.chat.open {
            let line = &self.chat.input;
            // The line being typed wraps too, but cuts at the edge instead of at a
            // space so the cursor stays with the characters (nullspace).
            let colour = chat::input_color(line);
            let wrapped = if line.is_empty() {
                vec![String::new()] // Enter-opened and empty: just the cursor
            } else {
                chat::wrap(line, width, false)
            };
            rows = rows.saturating_sub(wrapped.len());
            y -= 12.0 * (wrapped.len() - 1) as f32;
            for (i, part) in wrapped.iter().enumerate() {
                let lit = super::clarity::current().blink((self.clock * 2.0).fract() < 0.5);
                if super::access::current().text_backing {
                    let w = (part.chars().count() + 1) as f32 * 8.0 + 4.0;
                    c.rect(r, 2.0, y + i as f32 * 12.0 - 1.0, w, 13.0, CHAT_BACKING);
                }
                let cursor = if i + 1 == wrapped.len() && lit {
                    "_"
                } else {
                    ""
                };
                c.text(
                    r,
                    4.0,
                    y + i as f32 * 12.0,
                    colour,
                    &format!("{part}{cursor}"),
                );
            }
            y -= 14.0;
        }
        let backing = super::access::current().text_backing;
        for line in self.chat.lines(width, rows).iter().rev() {
            if backing {
                let chars = line.prefix.chars().count() + line.text.chars().count();
                c.rect(
                    r,
                    2.0,
                    y - 1.0,
                    chars as f32 * 8.0 + 4.0,
                    13.0,
                    CHAT_BACKING,
                );
            }
            if !line.prefix.is_empty() {
                c.text(r, 4.0, y, line.prefix_color, &line.prefix);
            }
            let x = 4.0 + line.prefix.chars().count() as f32 * 8.0;
            c.text(r, x, y, line.color, &line.text);
            y -= 12.0;
        }
        self.draw_voice_panel(c, r, y);
        // The spectator line sits where the arena list's box does; the list is
        // what the player has just asked for, so it has the place to itself.
        if self.arena_list.is_some() {
            return;
        }
        // Under the frame-rate line when that is up: its detailed form is long
        // enough to reach the middle of the screen, where this line sits.
        let hint_y = if self.fps_view == hud::FpsView::Off {
            40.0
        } else {
            (hud::fps_line_y(self.statbox_corner.1) + 14.0).max(40.0)
        };
        if self.spectating
            && let Some(ship) = self.followed()
        {
            let name = self
                .net
                .as_ref()
                .and_then(|n| n.session.player(ship.id as i16))
                .map_or_else(|| "?".to_string(), |p| p.name.clone());
            let mut line = format!("Spectating {name}");
            if ship.is_alive() {
                line += &format!("  Engy:{}", ship.energy_points());
            }
            let x = ((c.view_w - line.len() as f32 * 8.0) / 2.0).floor();
            c.text(r, x, hint_y, color::YELLOW, &line);
        } else if self.spectating {
            let msg = "Spectating: arrows move, Ctrl follows the stat box selection";
            c.text(
                r,
                ((c.view_w - msg.len() as f32 * 8.0) / 2.0).floor(),
                hint_y,
                color::YELLOW,
                msg,
            );
        }
    }

    /// The zone's news, as a page over the game. Continuum opens it in a window of
    /// its own; this is our stand-in (Esc or Enter closes it, arrows scroll).
    fn draw_news(&self, c: &Canvas, r: &mut Renderer) {
        let width = ((c.view_w - 32.0) / 8.0).max(16.0) as usize;
        let rows = ((c.view_h - 60.0) / 12.0).max(1.0) as usize;
        let mut lines: Vec<String> = Vec::new();
        for raw in self.news.iter().skip(self.news_scroll) {
            lines.extend(chat::wrap(raw, width, true));
            if lines.len() >= rows {
                break;
            }
        }
        c.rect(
            r,
            8.0,
            8.0,
            c.view_w - 16.0,
            c.view_h - 16.0,
            [0.0, 0.0, 0.0, 0.9],
        );
        c.text(r, 16.0, 16.0, color::YELLOW, "Zone news (Esc closes)");
        for (i, line) in lines.iter().take(rows).enumerate() {
            c.text(r, 16.0, 36.0 + i as f32 * 12.0, color::WHITE, line);
        }
    }

    /// Puts one of the in-game screens up at start, so a screenshot can catch it
    /// (`--screen`, for testing).
    pub fn open_screen(&mut self, screen: Option<crate::app::StartScreen>) {
        match screen {
            Some(crate::app::StartScreen::Menu) => self.menu = true,
            Some(crate::app::StartScreen::Help(page)) => {
                self.help_open = true;
                // A page past the last is shown as the last when it is drawn,
                // since how many pages there are depends on the screen's size.
                self.help_page = page;
            }
            Some(crate::app::StartScreen::Profile) | None => {}
        }
    }
}

/// How many characters wide the chat area is: the view minus the radar beside it,
/// as Continuum lays it out (nullspace keeps `surface_dim.x - radar_size` clear).
fn chat_width(c: &Canvas) -> usize {
    ((c.view_w - hud::radar_dim(c) - 12.0) / 8.0).max(16.0) as usize
}

/// `me_id` while playing a replay: no real player, so everyone is a remote ship.
const REPLAY_VIEWER: u16 = u16::MAX - 1;

/// The plate behind each line of chat with text backing on: dark enough for
/// any colour of text to read over any map.
const CHAT_BACKING: [f32; 4] = [0.0, 0.0, 0.0, 0.7];

/// Adds your own ship to an online world; as a spectator it is a hidden placeholder.
/// Where a team spawns, as (centre tile, radius in tiles), following nullspace:
/// `Spawn:Team*` by frequency (an x or y of 0 is the map's middle); without those,
/// `Radar:RadarMode` 1 and 3 split the map into a left and right half by even and
/// odd frequency, and 2 and 4 into quarters. `None`: the middle of the map, within
/// `Misc:WarpRadiusLimit`.
fn spawn_area(cs: &oss_proto::settings::ClientSettings, freq: u16) -> Option<((i32, i32), i32)> {
    let set: Vec<_> = cs
        .spawns
        .iter()
        .filter(|s| s.x() != 0 || s.y() != 0 || s.radius() != 0)
        .collect();
    if !set.is_empty() {
        let sp = set[freq as usize % set.len()];
        let middle = |v: u16| if v == 0 { 512 } else { v as i32 };
        return Some(((middle(sp.x()), middle(sp.y())), sp.radius() as i32));
    }
    // A 256-tile square at the edge of the team's half or quarter.
    let side = |bit: u16| (bit & 1) as i32 * 0x300 + 0x80;
    match cs.radar_mode() {
        1 | 3 => Some(((side(freq), 0x180), 0x80)),
        2 | 4 => Some(((side(freq), side(freq / 2)), 0x80)),
        _ => None,
    }
}

fn add_own_ship(world: &mut World, id: u16, ship: u8, freq: u16) {
    if ship == SPECTATOR {
        let i = world.add_remote_ship(id, 0, freq);
        world.ships[i].takes_damage = false;
    } else {
        world.add_ship(id, ship, freq);
    }
}

/// How often the game ran and drew, its longest stalls, and the connection's
/// traffic, over ten seconds: what a remote report needs to tell a slow
/// machine, a slow screen and a lossy link apart.
#[derive(Default)]
struct PerfWindow {
    start: Option<Instant>,
    updates: u32,
    draws: u32,
    longest_update_gap: Duration,
    longest_draw_gap: Duration,
    last_draw: Option<Instant>,
    traffic_at_start: Option<oss_net::Stats>,
}

impl PerfWindow {
    const SPAN: Duration = Duration::from_secs(10);

    fn updated(&mut self, now: Instant, gap: Duration) {
        if self.start.is_none() {
            // The first gap runs from when the game was made, not from an update.
            self.start = Some(now);
            return;
        }
        self.updates += 1;
        self.longest_update_gap = self.longest_update_gap.max(gap);
    }

    fn drew(&mut self, now: Instant) {
        if let Some(last) = self.last_draw {
            self.longest_draw_gap = self
                .longest_draw_gap
                .max(now.saturating_duration_since(last));
        }
        self.last_draw = Some(now);
        self.draws += 1;
    }

    fn summary(
        &mut self,
        now: Instant,
        traffic: oss_net::Stats,
        ping: Option<u64>,
    ) -> Option<String> {
        let start = *self.start.get_or_insert(now);
        let base = *self.traffic_at_start.get_or_insert(traffic);
        let span = now.saturating_duration_since(start);
        if span < Self::SPAN {
            return None;
        }
        let secs = span.as_secs_f32();
        let rate = |n: u64| n as f32 / secs;
        let ping = ping.map_or_else(|| "unknown".to_string(), |p| format!("{p} ms"));
        let line = format!(
            "perf: {:.0} updates/s, {:.0} draws/s, longest gap {} ms between updates, {} ms \
             between draws | ping {ping} | packets {:.0}/s in, {:.0}/s out, {} resent, {} dropped \
             in, {} dropped out",
            rate(u64::from(self.updates)),
            rate(u64::from(self.draws)),
            self.longest_update_gap.as_millis(),
            self.longest_draw_gap.as_millis(),
            rate(
                traffic
                    .datagrams_received
                    .saturating_sub(base.datagrams_received)
            ),
            rate(traffic.datagrams_sent.saturating_sub(base.datagrams_sent)),
            traffic.retransmits.saturating_sub(base.retransmits),
            traffic.dropped.saturating_sub(base.dropped),
            traffic
                .dropped_outgoing
                .saturating_sub(base.dropped_outgoing),
        );
        *self = Self {
            start: Some(now),
            last_draw: self.last_draw,
            traffic_at_start: Some(traffic),
            ..Self::default()
        };
        Some(line)
    }
}

#[derive(Default)]
struct FpsCounter {
    window_start: Option<Instant>,
    frames: u32,
    fps: f32,
}

impl FpsCounter {
    fn frame(&mut self, now: Instant) {
        let start = *self.window_start.get_or_insert(now);
        self.frames += 1;
        let elapsed = now.saturating_duration_since(start).as_secs_f32();
        if elapsed >= 0.5 {
            self.fps = self.frames as f32 / elapsed;
            self.frames = 0;
            self.window_start = Some(now);
        }
    }
}

#[cfg(test)]
mod perf_tests {
    use super::PerfWindow;
    use std::time::Duration;
    use web_time::Instant;

    #[test]
    fn reports_rates_and_stalls_every_ten_seconds() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut p = PerfWindow::default();
        let traffic = |n: u64| oss_net::Stats {
            datagrams_received: n,
            datagrams_sent: n / 2,
            retransmits: n / 100,
            ..Default::default()
        };
        p.updated(at(0), Duration::from_secs(3));
        assert_eq!(p.summary(at(0), traffic(1000), Some(40)), None);
        // 1000 updates 10 ms apart, one of them 60 ms late; a draw every 20 ms.
        for i in 1..=1000u64 {
            let gap = if i == 500 { 60 } else { 10 };
            p.updated(at(i * 10), Duration::from_millis(gap));
            if i % 2 == 0 {
                p.drew(at(i * 10));
            }
        }
        assert_eq!(p.summary(at(9990), traffic(2000), Some(40)), None);
        let line = p.summary(at(10_000), traffic(3000), Some(40)).unwrap();
        assert!(
            line.starts_with("perf: 100 updates/s, 50 draws/s"),
            "{line}"
        );
        assert!(
            line.contains("longest gap 60 ms between updates, 20 ms between draws"),
            "{line}"
        );
        assert!(
            line.contains("ping 40 ms | packets 200/s in, 100/s out, 20 resent"),
            "{line}"
        );
        // The next window starts over, and a connection whose counters restarted
        // reads as no traffic rather than a crash.
        let next = p.summary(at(20_000), traffic(10), None).unwrap();
        assert!(next.starts_with("perf: 0 updates/s"), "{next}");
        assert!(next.contains("ping unknown | packets 0/s in"), "{next}");
    }
}

/// One frame of working off a small clock difference: `drift` ticks behind the
/// server (negative: ahead). Starts past two ticks (one is just rounding), stops
/// once within one, and moves the accumulator by [`SLEW_RATE`] of the frame's `dt`.
fn slew(acc: Duration, drift: i32, slewing: bool, dt: Duration) -> (Duration, bool) {
    let slewing = drift.abs() > 2 || (slewing && drift.abs() > 1);
    if !slewing {
        return (acc, false);
    }
    let step = dt.mul_f64(SLEW_RATE);
    let acc = if drift > 0 {
        acc + step
    } else {
        acc.saturating_sub(step)
    };
    (acc, true)
}

/// The chat line for a flag game's end: none when a reset has no winner
/// (freq -1, 0xFFFF as an unsigned word).
fn victory_line(freq: i16, points: i32) -> Option<String> {
    (freq >= 0).then(|| format!("Team {freq} won the flag game: {points} points"))
}

#[cfg(test)]
mod tests {
    use super::spawn_area;
    use super::{TICK, slew, victory_line};

    #[test]
    fn a_flag_reset_with_no_winner_prints_no_victory_line() {
        assert_eq!(victory_line(-1, 0), None);
        assert_eq!(
            victory_line(2, 150).as_deref(),
            Some("Team 2 won the flag game: 150 points")
        );
    }
    use std::time::Duration;

    /// Runs the frame loop's clock (add the frame's time, slew, run whole ticks) at
    /// `fps` against a server clock `drift` ticks ahead of ours; returns how long
    /// the drift took to work off, or None within `secs`.
    fn time_to_settle(fps: u32, drift: i32, secs: f64) -> Option<f64> {
        let dt = Duration::from_secs_f64(1.0 / f64::from(fps));
        let (mut acc, mut slewing) = (Duration::ZERO, false);
        let (mut real, mut ticks) = (Duration::ZERO, 0i64);
        for frame in 1..=(secs * f64::from(fps)) as u64 {
            real += dt;
            acc += dt;
            let target = i64::from(drift) + (real.as_nanos() / TICK.as_nanos()) as i64;
            let pending = (acc.as_nanos() / TICK.as_nanos()) as i64;
            let off = (target - ticks - pending) as i32;
            (acc, slewing) = slew(acc, off, slewing, dt);
            while acc >= TICK {
                acc -= TICK;
                ticks += 1;
            }
            if !slewing && frame > 1 {
                return Some(frame as f64 / f64::from(fps));
            }
        }
        None
    }

    #[test]
    fn clock_slew_takes_the_same_time_at_any_frame_rate() {
        // 5 ticks behind: 50 ms at 5% takes about a second, wherever the frames fall.
        for fps in [30, 60, 270, 40_000] {
            let t =
                time_to_settle(fps, 5, 5.0).unwrap_or_else(|| panic!("{fps} fps never settled"));
            assert!((0.5..=1.0).contains(&t), "{fps} fps settled in {t:.3} s");
        }
        // Ahead of the server: the clock runs slow instead, just as long.
        let t = time_to_settle(270, -5, 5.0).expect("settles from ahead");
        assert!((0.5..=1.0).contains(&t), "ahead: {t:.3} s");
    }

    #[test]
    fn clock_slew_leaves_rounding_alone() {
        let acc = Duration::from_millis(3);
        assert_eq!(slew(acc, 1, false, Duration::from_millis(16)), (acc, false));
        assert_eq!(slew(acc, 2, false, Duration::from_millis(16)), (acc, false));
        // Once slewing, it carries on down to within one tick.
        let (moved, on) = slew(acc, 2, true, Duration::from_millis(20));
        assert!(on && moved == acc + Duration::from_millis(1));
    }
    use super::view::lerp_direction;
    use oss_proto::settings::{ClientSettings, SpawnPosition};

    #[test]
    fn team_spawns_and_radar_mode_halves() {
        let mut cs = ClientSettings::default();
        assert_eq!(spawn_area(&cs, 0), None);
        // RadarMode 1: even frequencies on the left, odd on the right.
        cs.set_radar_mode(1);
        assert_eq!(spawn_area(&cs, 0), Some(((0x80, 0x180), 0x80)));
        assert_eq!(spawn_area(&cs, 1), Some(((0x380, 0x180), 0x80)));
        // RadarMode 4: quarters.
        cs.set_radar_mode(4);
        assert_eq!(spawn_area(&cs, 2), Some(((0x80, 0x380), 0x80)));
        assert_eq!(spawn_area(&cs, 3), Some(((0x380, 0x380), 0x80)));
        // Spawn points win, by frequency over those set; x = 0 is the middle.
        cs.spawns[0] = SpawnPosition::new(100, 200, 5);
        cs.spawns[1] = SpawnPosition::new(0, 900, 10);
        assert_eq!(spawn_area(&cs, 0), Some(((100, 200), 5)));
        assert_eq!(spawn_area(&cs, 1), Some(((512, 900), 10)));
        assert_eq!(spawn_area(&cs, 2), Some(((100, 200), 5)));
    }

    #[test]
    fn direction_interpolates_the_short_way() {
        assert_eq!(lerp_direction(39_500, 500, 0.5), 0);
        assert_eq!(lerp_direction(0, 10_000, 0.5), 5);
    }
}
