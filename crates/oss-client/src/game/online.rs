//! The network side of the client: a session to a zone, its socket and its cache of
//! maps, LVZ files and the zone's news; or a replay file played back through the
//! same session code.

use std::fmt;
use std::path::{Path, PathBuf};
use web_time::{Duration, Instant};

#[cfg(target_arch = "wasm32")]
use crate::web::WebDriver as UdpDriver;
use oss_session::map::MapCache;
#[cfg(not(target_arch = "wasm32"))]
use oss_session::map::default_cache_dir;
use oss_session::replay::{Player as ReplayPlayer, Recorder};
use oss_session::security::{
    Identities, KnownServers, MechanismRegistry, SecurityMode, client_handshake, context,
    fingerprint,
};
use oss_session::tape::{Tape, Tee};
#[cfg(not(target_arch = "wasm32"))]
use oss_session::udp::UdpDriver;
use oss_session::{Profile, RegistrationForm, Session, SessionConfig, SessionEvent, State};

/// The mechanisms a connection can use and the client it presents itself as.
/// The default is this repository's own: the built-in mechanisms and
/// [`oss_session::VieClient`].
///
/// A build outside this repository **adds** to the built-ins rather than
/// replacing them: one line, `supplied.mechanisms.register(mechanism)?`, and the
/// mechanism is in the automatic order at its place by strength, is a word
/// `--security` and the settings file take, and is in the start-up line.
///
/// The client goes with the mechanisms: a zone picks which login form it expects
/// from the encryption rather than from the packet. The session checks the form
/// against the era the winning mechanism declares, and says so in the log when
/// they disagree. See [`oss_session::client`].
#[derive(Debug, Clone)]
pub struct Supplied {
    /// The mechanisms the client can speak:
    /// [`MechanismRegistry::builtin`] unless more are registered.
    pub mechanisms: MechanismRegistry,
    /// Which client the session presents itself as. `None` is
    /// [`oss_session::VieClient`], as [`SessionConfig`] defaults to, except on
    /// the Foundation zone (and in a browser page that asks for it), where it is
    /// [`oss_session::KeyedVieClient`]: that zone verifies the keyed executable
    /// checksum.
    pub client: Option<Profile>,
}

impl Default for Supplied {
    fn default() -> Self {
        Self {
            mechanisms: MechanismRegistry::builtin(),
            client: None,
        }
    }
}

/// Whether `server` is the Foundation zone, by either of its addresses.
///
/// Never, in the browser build: it carries no zone's address, and a page that
/// needs Foundation's behaviour (the keyed checksum) asks for it with
/// `configure_zone`.
#[cfg(target_arch = "wasm32")]
pub fn is_foundation(_server: &str) -> bool {
    false
}

/// Whether `server` is the Foundation zone, by either of its addresses.
#[cfg(not(target_arch = "wasm32"))]
pub fn is_foundation(server: &str) -> bool {
    let server = server.trim().to_ascii_lowercase();
    matches!(
        server.as_str(),
        "5.161.238.245:5000" | "subspacefoundation.com:5000"
    )
}

/// The mechanism a connection asks for.
///
/// Foundation speaks VIE and nothing stronger, so the automatic order there
/// offered OpenSec first and waited [`oss_session::security::FALLBACK_AFTER_MS`]
/// (1.5 s) for an answer that never came before stepping down, every time.
/// There, `auto` asks for VIE by name, as the browser (which reaches nowhere
/// else) always has. A mechanism the player named wins, and every other zone
/// keeps the automatic order. If Foundation ever offers OpenSec, drop it here.
fn security_mode(
    server: &str,
    asked: &SecurityMode,
    browser: bool,
    registry: &MechanismRegistry,
) -> Result<SecurityMode, String> {
    if *asked == SecurityMode::Auto && (browser || is_foundation(server)) {
        SecurityMode::parse("vie", registry)
    } else {
        Ok(asked.clone())
    }
}

/// The client a connection presents when nothing is supplied.
///
/// The Foundation zone runs SubspaceServer, which compares a VIE client's
/// executable checksum with the keyed value and reports every zero to its
/// sysops as a mismatch, so on Foundation (and in a browser page that asks for
/// it, which Foundation's own page does) the client answers with the keyed
/// value. Everywhere else it keeps the 1.34 client's zero, as the 1998 binary
/// does.
fn default_client(server: &str, browser: bool) -> Profile {
    if browser || is_foundation(server) {
        oss_session::client::vie_keyed()
    } else {
        SessionConfig::default().client
    }
}

/// How much of a visit the tape keeps until the game says otherwise: five
/// minutes.
const DEFAULT_TAPE_MS: u32 = 5 * 60 * 1000;

/// Whether the browser build answers `server` with the keyed checksum, as the
/// page set it up (see `crate::web::configure_zone`; always, on the Foundation
/// site's page). The native client decides by the zone alone.
#[cfg(target_arch = "wasm32")]
fn browser_keyed(server: &str) -> bool {
    crate::web::keyed_checksum(server)
}

#[cfg(not(target_arch = "wasm32"))]
fn browser_keyed(_server: &str) -> bool {
    false
}

/// The zone's news, cached beside its maps under Continuum's name for it.
const NEWS_FILE: &str = "news.txt";

/// How many redirects in a row are followed before the client stops and says
/// so. A zone that sends players on does it once; two zones pointing at each
/// other would otherwise bounce the player between them for ever. The count
/// starts again once an arena is entered.
const MAX_REDIRECTS: u8 = 4;

/// What it took to reach the zone, kept so a redirect can reach the next one
/// the same way: the same name, password, security and supplied client.
struct Reach {
    opts: ServerOptions,
    resolution: (u16, u16),
    supplied: Supplied,
}

/// Where packets come from.
enum Source {
    Live(UdpDriver),
    Replay {
        player: Box<ReplayPlayer>,
        start: Instant,
        /// Where playback is, in milliseconds into the recording, once the game
        /// drives the clock ([`Online::advance_replay`]: pause, speed, seeking).
        /// Until then it runs on the wall clock from `start`, which is what the
        /// connecting screen needs to get into the arena.
        driven: Option<f64>,
        /// Said "end of replay" already.
        ended: bool,
    },
}

/// Where the way into an arena has got to, for the connecting screen's steps.
///
/// The browser page shows the same steps before the game starts (with one of its
/// own in front, the game's download), and the game tells it each one as it
/// comes, by [`Stage::key`], so both read as one sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Reaching the zone and settling the connection.
    Connect,
    /// The login: the name, the password, an account to create.
    SignIn,
    /// Logged in and asking for the arena.
    Enter,
    /// The arena's map and its graphics files, from the cache or the zone.
    Download,
    /// Playing a recording back; none of the above happen.
    Replay,
}

impl Stage {
    /// The name the browser page knows the step by.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn key(self) -> &'static str {
        match self {
            Stage::Connect => "connect",
            Stage::SignIn => "signin",
            Stage::Enter => "enter",
            Stage::Download => "download",
            Stage::Replay => "replay",
        }
    }
}

/// How to reach a zone and who to be.
///
/// `Debug` is written out rather than derived so the password cannot be printed.
#[derive(Clone, PartialEq, Eq)]
pub struct ServerOptions {
    pub server: String,
    pub name: String,
    pub password: String,
    pub arena: Option<String>,
    /// 0..=7, or 8 for spectator.
    pub ship: u8,
    /// Team to join after entering, if not the server's choice.
    pub freq: Option<i16>,
    /// Spectate and follow this player (name) once they're in a ship.
    pub follow: Option<String>,
    /// Attach to this player (name) as a turret once you're both in ships.
    pub attach: Option<String>,
    /// Record the visit to this replay file.
    pub record: Option<PathBuf>,
    /// Encryption: the automatic order, or one mechanism by name, from
    /// [`Supplied::mechanisms`].
    pub security: SecurityMode,
    /// Where OpenSec server keys are remembered (trust on first use).
    pub known_servers: Option<PathBuf>,
    /// Your OpenSec identity keys, one per zone; `None` offers no identity.
    pub identities: Option<PathBuf>,
    /// Say yes, without asking, when the zone offers to create a name it does
    /// not know ([`SessionConfig::new_user`]). The graphical client asks the
    /// player instead; this is for scripted runs.
    pub new_user: bool,
}

/// Everything but the password, which prints as `<redacted>`. Redacted at the
/// field rather than on the type: the rest is what anyone debugging a connection
/// came for.
impl fmt::Debug for ServerOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerOptions")
            .field("server", &self.server)
            .field("name", &self.name)
            .field("password", &oss_proto::wire::Redacted)
            .field("arena", &self.arena)
            .field("ship", &self.ship)
            .field("freq", &self.freq)
            .field("follow", &self.follow)
            .field("attach", &self.attach)
            .field("record", &self.record)
            .field("security", &self.security)
            .field("known_servers", &self.known_servers)
            .field("identities", &self.identities)
            .field("new_user", &self.new_user)
            .finish()
    }
}

pub struct Online {
    pub session: Session,
    source: Source,
    cache: MapCache,
    /// The arena's map once loaded: (name, `.lvl` bytes).
    pub map: Option<(String, Vec<u8>)>,
    /// Latest seeds from the server: (green, door, server tick they date from).
    pub seeds: Option<(u32, u32, u32)>,
    /// Human-readable progress while connecting.
    pub status: String,
    /// Which step of the way in this is, for the connecting screen.
    pub stage: Stage,
    /// The line under the connecting screen's bar: what is happening in this
    /// step, in a few words ("tactical.lvl, 40 KB of 120 KB").
    pub detail: String,
    /// Set when the session failed or closed.
    pub error: Option<String>,
    /// The zone does not know the name and offers to create it: the name, and
    /// anything the zone said with the offer. The connection is still open,
    /// waiting for [`Online::create_account`] or a disconnect. Held here rather
    /// than in [`Online::error`], which would take the player back to the
    /// login form and the connection with it.
    pub new_account: Option<(String, Option<String>)>,
    /// The zone let us in and asks for its registration form. The arena waits
    /// for [`Online::send_registration`] or a disconnect.
    pub registration: bool,
    /// Team requested on the command line.
    pub freq: Option<i16>,
    /// Player to follow (`--follow`), until found.
    pub follow: Option<String>,
    /// Player to attach to (`--attach`), until done.
    pub attach: Option<String>,
    /// LVZ files received and not yet loaded by the game: (name, bytes).
    pub files: Vec<(String, Vec<u8>)>,
    /// This arena's downloads, counted in bytes, for the progress line and bar.
    downloads: Downloads,
    /// How far through this arena's downloads we are, 0 to 1, while there are
    /// any: the connecting screen draws it as a bar.
    pub progress: Option<f32>,
    /// Chat that arrived before there was a game screen to show it in.
    ///
    /// While the client is still connecting, `pump()` is driven by the connecting
    /// screen, which has nowhere to put chat and drops what `pump()` returns. The
    /// zone has already said things by then -- a login that answers
    /// `NO_SCORES` reports it there -- so those lines are kept here and the game
    /// takes them with [`Online::take_early_chat`] when it starts.
    early_chat: Vec<SessionEvent>,
    /// OpenSec keys on record, and whether this server's was already known.
    known: KnownServers,
    pinned: bool,
    server: String,
    /// How this zone was reached; `None` when playing a recording back.
    reach: Option<Reach>,
    /// Redirects followed since an arena was last entered.
    redirects: u8,
    /// The last few minutes, kept to be saved as a replay on demand (none when
    /// playing one back).
    tape: Option<Tape>,
    /// Also recording to a file (`--record`).
    to_file: bool,
}

impl Online {
    /// The zone's address and how the session to it is encrypted.
    ///
    /// The cipher is settled at connect and said once, in a connecting status
    /// that login then replaces. A session that offered OpenSec and got no
    /// answer inside its window falls back to VIE -- no encryption worth the
    /// name, and no server key pinned -- so the one thing a player needs to be
    /// able to ask after the fact is this.
    pub fn connection(&self) -> (&str, &'static str) {
        (&self.server, self.session.cipher_name().unwrap_or("none"))
    }

    /// Opens a session to the zone.
    ///
    /// `supplied` holds the mechanisms and the client; [`Supplied::default`] is
    /// this repository's own, which is what the binary here passes. See
    /// [`crate::Options::supplied`].
    pub fn connect(
        opts: &ServerOptions,
        resolution: (u16, u16),
        supplied: &Supplied,
    ) -> Result<Self, String> {
        Self::open(opts, resolution, supplied, 0)
    }

    /// [`Online::connect`], with the login id a redirect handed over (0 for none).
    fn open(
        opts: &ServerOptions,
        resolution: (u16, u16),
        supplied: &Supplied,
        redirect_id: u32,
    ) -> Result<Self, String> {
        let driver =
            UdpDriver::connect(&opts.server).map_err(|e| format!("{}: {e}", opts.server))?;
        let cfg = SessionConfig {
            name: opts.name.clone(),
            password: opts.password.clone(),
            arena: opts.arena.clone(),
            ship: opts.ship,
            resolution,
            want_lvz: true,
            new_user: opts.new_user,
            client: supplied
                .client
                .clone()
                .unwrap_or_else(|| default_client(&opts.server, browser_keyed(&opts.server))),
            redirect_id,
            ..Default::default()
        };
        let seed = web_time::SystemTime::now()
            .duration_since(web_time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() ^ d.as_secs() as u32)
            .unwrap_or(1);
        let now = driver.now_ms();
        let known = opts
            .known_servers
            .as_deref()
            .map(KnownServers::load)
            .unwrap_or_default();
        // Unreadable, its keys are unknown, and a server whose key changed
        // would look like one met for the first time.
        if let Some(why) = known.unreadable() {
            return Err(format!(
                "The file of known server keys could not be read ({why}). Without it a \
                 changed server key would go unnoticed, so the client did not connect. \
                 Fix or remove the file and try again."
            ));
        }
        let pin = known.get(&opts.server);
        let identity = opts.identities.as_deref().and_then(|path| {
            match Identities::load(path).for_server(&opts.server) {
                Ok(id) => {
                    log::info!(
                        "offering OpenSec identity {} to {}",
                        fingerprint(&id.public()),
                        opts.server
                    );
                    Some(id)
                }
                Err(e) => {
                    log::warn!("couldn't save an identity key, offering none: {e}");
                    None
                }
            }
        });
        let mode = security_mode(
            &opts.server,
            &opts.security,
            cfg!(target_arch = "wasm32"),
            &supplied.mechanisms,
        )?;
        // A key on record is OpenSec's, so `auto` then uses OpenSec alone; a
        // mechanism asked for by name wins over it.
        let negotiation =
            client_handshake(&supplied.mechanisms, &mode, &context(seed, pin, identity))
                .map_err(|e| format!("--security {mode}: {e}"))?;
        let mut session = Session::with_negotiation(cfg, now, negotiation);
        // Every visit keeps its last few minutes on a tape, so any moment can be
        // saved afterwards; `--record` writes the whole visit to a file as well.
        let started = web_time::SystemTime::now()
            .duration_since(web_time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
            .to_string();
        let meta = [
            ("zone", opts.server.as_str()),
            ("player", opts.name.as_str()),
            ("arena", opts.arena.as_deref().unwrap_or("")),
            ("client", concat!("oss-client ", env!("CARGO_PKG_VERSION"))),
            ("started", started.as_str()),
        ];
        let tape = Tape::new(DEFAULT_TAPE_MS);
        let mut outputs: Vec<Box<dyn std::io::Write + Send>> = vec![Box::new(tape.writer())];
        if let Some(path) = &opts.record {
            let file =
                std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
            outputs.push(Box::new(std::io::BufWriter::new(file)));
            log::info!("recording to {}", path.display());
        }
        let rec = Recorder::new(Box::new(Tee(outputs)), now, &meta)
            .map_err(|e| format!("replay recorder: {e}"))?;
        session.record_to(rec, now);
        Ok(Self {
            session,
            source: Source::Live(driver),
            #[cfg(not(target_arch = "wasm32"))]
            cache: MapCache::new(default_cache_dir(&opts.server)),
            #[cfg(target_arch = "wasm32")]
            cache: MapCache::new(PathBuf::from("maps")),
            map: None,
            seeds: None,
            status: format!("Connecting to {}...", opts.server),
            stage: Stage::Connect,
            detail: reaching(&opts.server),
            error: None,
            new_account: None,
            registration: false,
            freq: opts.freq,
            follow: opts.follow.clone(),
            attach: opts.attach.clone(),
            files: Vec::new(),
            early_chat: Vec::new(),
            downloads: Downloads::default(),
            progress: None,
            known,
            pinned: pin.is_some(),
            server: opts.server.clone(),
            reach: Some(Reach {
                opts: opts.clone(),
                resolution,
                supplied: supplied.clone(),
            }),
            redirects: 0,
            tape: Some(tape),
            to_file: opts.record.is_some(),
        })
    }

    /// Plays a replay file back: the session is fed from the recording, and the game
    /// spectates, following the player who recorded it.
    pub fn open_replay(path: &Path) -> Result<Self, String> {
        #[cfg(target_arch = "wasm32")]
        let data = crate::web::take_replay(&path.display().to_string())
            .ok_or_else(|| format!("{}: no such replay", path.display()))?;
        #[cfg(not(target_arch = "wasm32"))]
        let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        Self::open_replay_bytes(&name, &data).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// [`Online::open_replay`] for a recording already in memory (the browser's,
    /// picked on the page), `name` being what to call it.
    pub fn open_replay_bytes(name: &str, data: &[u8]) -> Result<Self, String> {
        let player = ReplayPlayer::from_bytes(data)?;
        let recorder = player.replay.meta_value("player").map(str::to_string);
        let session = Session::playback(SessionConfig::default(), 0);
        let secs = player.duration_ms() / 1000;
        Ok(Self {
            session,
            source: Source::Replay {
                player: Box::new(player),
                start: Instant::now(),
                driven: None,
                ended: false,
            },
            // Never written to while playing back; the browser has no file system,
            // and asking it for a temporary folder panics.
            #[cfg(not(target_arch = "wasm32"))]
            cache: MapCache::new(std::env::temp_dir()),
            #[cfg(target_arch = "wasm32")]
            cache: MapCache::new(PathBuf::from("maps")),
            map: None,
            seeds: None,
            status: format!("Playing {name} ({}:{:02})...", secs / 60, secs % 60),
            stage: Stage::Replay,
            detail: format!("{name} ({}:{:02})", secs / 60, secs % 60),
            error: None,
            new_account: None,
            registration: false,
            freq: None,
            follow: recorder,
            attach: None,
            files: Vec::new(),
            early_chat: Vec::new(),
            downloads: Downloads::default(),
            progress: None,
            known: KnownServers::default(),
            pinned: false,
            server: String::new(),
            reach: None,
            redirects: 0,
            tape: None,
            to_file: false,
        })
    }

    pub fn is_replay(&self) -> bool {
        matches!(self.source, Source::Replay { .. })
    }

    /// Playing back and every record has been shown (true once).
    pub fn replay_just_ended(&mut self) -> bool {
        match &mut self.source {
            Source::Replay { player, ended, .. } if player.finished() && !*ended => {
                *ended = true;
                true
            }
            _ => false,
        }
    }

    /// Playing back: where playback is and how long the recording is, in
    /// milliseconds.
    pub fn replay_time(&self) -> Option<(u32, u32)> {
        match &self.source {
            Source::Replay { player, .. } => Some((
                self.now_ms().min(u32::MAX as u64) as u32,
                player.duration_ms(),
            )),
            Source::Live(_) => None,
        }
    }

    /// Playing back: moves the recording's clock on by `dt` of recording time.
    /// From the first call the game drives the clock, so a pause is a `dt` of
    /// zero and double speed is twice the frame's time.
    pub fn advance_replay(&mut self, dt: Duration) {
        let at = self.now_ms() as f64;
        if let Source::Replay { driven, .. } = &mut self.source {
            let from = driven.unwrap_or(at);
            *driven = Some(from + dt.as_secs_f64() * 1000.0);
        }
    }

    /// Playing back: starts the recording again from its first record, with a
    /// fresh session, as if it had just been opened. The game treats what follows
    /// as an arena change, and seeks forward from there.
    pub fn rewind_replay(&mut self) {
        let Source::Replay {
            player,
            driven,
            ended,
            ..
        } = &mut self.source
        else {
            return;
        };
        player.rewind();
        *driven = Some(0.0);
        *ended = false;
        self.follow = player.replay.meta_value("player").map(str::to_string);
        self.session = Session::playback(SessionConfig::default(), 0);
        self.map = None;
        self.seeds = None;
        self.files.clear();
        self.early_chat.clear();
        self.downloads = Downloads::default();
        self.progress = None;
    }

    /// The last few minutes of this visit, ready to save ([`Tape::save`]).
    pub fn tape(&self) -> Option<&Tape> {
        self.tape.as_ref()
    }

    /// Recording the visit to a file (`--record`), for the HUD's marker.
    pub fn recording_to_file(&self) -> bool {
        self.to_file && self.session.recording()
    }

    pub fn now_ms(&self) -> u64 {
        match &self.source {
            Source::Live(d) => d.now_ms(),
            Source::Replay { start, driven, .. } => match driven {
                Some(at) => at.max(0.0) as u64,
                None => start.elapsed().as_millis() as u64,
            },
        }
    }

    /// A file for the session: from the replay when playing back, else the cache.
    fn stored_file(&self, name: &str) -> Option<Vec<u8>> {
        match &self.source {
            Source::Replay { player, .. } => player.file(name).map(<[u8]>::to_vec),
            Source::Live(_) => self.cache.load(name),
        }
    }

    /// Sends and receives, handles the map and connection progress itself and
    /// returns the remaining events for the game.
    pub fn pump(&mut self) -> Vec<SessionEvent> {
        let now = self.now_ms();
        match &mut self.source {
            Source::Live(driver) => {
                if let Err(e) = driver.pump(&mut self.session) {
                    self.error = Some(format!("network error: {e}"));
                    self.session.disconnect();
                }
            }
            Source::Replay { player, .. } => {
                let t = now.min(u32::MAX as u64) as u32;
                let due: Vec<_> = player.due(t).to_vec();
                for r in &due {
                    self.session.feed(now, r);
                }
            }
        }
        let mut out = Vec::new();
        let mut redirect = None;
        while let Some(ev) = self.session.poll_event() {
            match &ev {
                // The zone has sent the player on, and the session has hung up
                // on it: whatever else it reported goes with it. Followed once
                // this loop is done, since following it replaces the session.
                SessionEvent::Redirected {
                    server,
                    arena,
                    login_id,
                } if self.reach.is_some() => {
                    redirect = Some((server.clone(), arena.clone(), *login_id));
                    break;
                }
                SessionEvent::Redirected { server, .. } => {
                    self.status = format!("The zone sent the player on to {server}.");
                }
                SessionEvent::Playing => self.redirects = 0,
                SessionEvent::Connected => {
                    let cipher = self.session.cipher_name().unwrap_or("?");
                    self.status = format!("Logging in ({cipher})...");
                    self.stage = Stage::SignIn;
                    self.detail = match &self.reach {
                        Some(reach) => {
                            format!("As {}, {} link", reach.opts.name, cipher.to_uppercase())
                        }
                        None => format!("{} link", cipher.to_uppercase()),
                    };
                    log::info!("connected to {} with {cipher}", self.server);
                    // Trust on first use: remember an OpenSec server's key.
                    if let (false, Some(key)) = (self.pinned, self.session.server_key()) {
                        match self.known.remember(&self.server, key) {
                            Ok(()) => log::info!("remembered {}'s OpenSec key", self.server),
                            Err(e) => log::warn!("couldn't save the server key: {e}"),
                        }
                    }
                }
                SessionEvent::LoggedIn => {
                    // Logged, because its absence is a diagnostic hole: without it a
                    // log cannot distinguish "the zone refused us" from "it took us
                    // and dropped us later".
                    log::info!("logged in to {}", self.server);
                    self.status = "Entering arena...".into();
                    self.enter_stage();
                    // Continuum takes the zone's news on login, and only when its
                    // checksum differs from the copy it kept.
                    let cached = self.stored_file(NEWS_FILE);
                    self.session.request_news_if_new(cached.as_deref());
                }
                SessionEvent::NewUserRequired { name, zone_text } => {
                    log::info!(
                        "{} does not know {name:?} and offers to create it",
                        self.server
                    );
                    self.status = format!("No account named '{name}' on this zone.");
                    self.new_account = Some((name.clone(), zone_text.clone()));
                }
                SessionEvent::RegistrationWanted => {
                    log::info!("{} asks for the registration form", self.server);
                    self.status = "The zone asks you to register.".into();
                    self.registration = true;
                }
                SessionEvent::LoginFailed {
                    code,
                    message,
                    zone_text,
                } => {
                    log::info!("login refused, code {code:#04x}: {message}");
                    // The zone's own words, when it sent some, are what to read:
                    // they say why and for how long, which a code cannot. Ours
                    // would only talk over them -- "busy" beside "try again in a
                    // few hours" -- so they are shown alone.
                    self.error = Some(match zone_text {
                        Some(text) => format!("The zone refused the login: {text}"),
                        None => message.to_string(),
                    });
                }
                SessionEvent::MapNeeded { name, .. } => {
                    // The arena's content starts here, so the count starts here too.
                    self.downloads = Downloads::default();
                    self.progress = None;
                    self.stage = Stage::Download;
                    if self
                        .stored_file(name)
                        .is_some_and(|d| self.session.use_cached_map(&d))
                    {
                        log::info!("map {name} from cache");
                        self.detail = format!("{name}, already here");
                    } else {
                        // The map's size is learnt from its first progress report.
                        self.downloads.expect(name, 0);
                        self.status = format!("Downloading {name}...");
                        self.detail = name.clone();
                        self.session.download_map();
                    }
                }
                SessionEvent::TransferProgress {
                    name,
                    received,
                    total,
                } if *total > 0 => {
                    self.downloads.sized(name, *total);
                    self.status = self.downloads.line(name, *received);
                    self.detail = self.downloads.detail(name, *received);
                    self.progress = Some(self.downloads.fraction(*received));
                }
                SessionEvent::MapReady {
                    name,
                    data,
                    downloaded,
                } => {
                    if *downloaded {
                        self.downloads.finished(name, data.len());
                        if !self.is_replay()
                            && let Err(e) = self.cache.store(name, data)
                        {
                            log::warn!("couldn't cache map {name}: {e}");
                        }
                    }
                    self.map = Some((name.clone(), data.clone()));
                }
                // The session has hung up already; the `Closed` that follows
                // keeps this sentence rather than its own.
                SessionEvent::MapRejected { name, reason } => {
                    log::error!("map {name} {reason}; left the zone");
                    self.error = Some(format!(
                        "The zone's map {name} {reason}, so the client left rather than \
                         play on a map the zone would not accept. Try again; if it keeps \
                         happening, please report it."
                    ));
                }
                // As for the map: the `Closed` that follows keeps this sentence.
                SessionEvent::Refused { reason } => {
                    log::error!("{reason}; left the zone");
                    self.error = Some(format!(
                        "{reason}, so the client left rather than answer the zone's                          checks with it. Please report it."
                    ));
                }
                SessionEvent::Seeds {
                    green_seed,
                    door_seed,
                    timestamp,
                } => self.seeds = Some((*green_seed, *door_seed, *timestamp)),
                SessionEvent::FilesListed(files) => {
                    for f in files {
                        let cached = self.stored_file(&f.name);
                        if cached.is_some_and(|d| self.session.use_cached_file(&f.name, &d)) {
                            log::info!("{} from cache", f.name);
                        } else {
                            self.downloads.expect(&f.name, f.size as usize);
                            self.session.download_file(&f.name);
                        }
                    }
                }
                SessionEvent::FileReady {
                    name,
                    data,
                    downloaded,
                } => {
                    if *downloaded {
                        self.downloads.finished(name, data.len());
                        if !self.is_replay()
                            && let Err(e) = self.cache.store(name, data)
                        {
                            log::warn!("couldn't cache {name}: {e}");
                        }
                    }
                    self.files.push((name.clone(), data.clone()));
                }
                // Left out, so the arena is shown without it; counted as done so
                // the progress line still reaches the end.
                SessionEvent::FileRejected { name, reason } => {
                    log::warn!("{name} arrived damaged twice ({reason}); shown without it");
                    self.downloads.finished(name, 0);
                }
                SessionEvent::News(text) => {
                    if !self.is_replay()
                        && let Err(e) = self.cache.store(NEWS_FILE, text.as_bytes())
                    {
                        log::warn!("couldn't cache the zone news: {e}");
                    }
                }
                SessionEvent::Closed(reason) => {
                    // Logged before anything else is decided. A disconnect used to
                    // reach only the login screen, so the log simply stopped
                    // mid-session with no reason in it -- which looks complete, and
                    // is worse than no log at all. Diagnosing one meant
                    // screenshotting the window: no use to anyone reading the log
                    // afterwards, and impossible headless.
                    log::warn!("disconnected from {}: {reason:?}", self.server);
                    if self.error.is_none() {
                        let handshake = matches!(reason, oss_session::Reason::HandshakeFailed(_));
                        self.error = Some(if handshake && self.pinned {
                            format!(
                                "{} didn't prove the OpenSec key on record. If the zone really \
                             changed its key, remove its line from known_servers.txt.",
                                self.server
                            )
                        } else if let oss_session::Reason::HandshakeFailed(why) = reason {
                            // The handshake's own sentence, rather than the
                            // debug form of the reason wrapped around it. A
                            // connection setup can now fail for a reason the
                            // player can act on -- a zone that will not encrypt
                            // needs `--security none` to reach, deliberately --
                            // and that reading should not need the source.
                            format!("Couldn't connect to {}: {why}.", self.server)
                        } else {
                            format!("Disconnected ({reason:?})")
                        });
                    }
                }
                // Keep chat that arrives before the game screen exists; see
                // `early_chat`. `ready()` needs the arena, its settings and its
                // files, so anything the zone says during login would otherwise
                // be dropped by the connecting screen.
                SessionEvent::Chat { .. } if !self.ready() => self.early_chat.push(ev.clone()),
                _ => {}
            }
            out.push(ev);
        }
        if let Some((server, arena, login_id)) = redirect {
            self.follow_redirect(server, arena, login_id);
            return out;
        }
        if let Source::Live(d) = &mut self.source {
            let _ = d.send_pending(&mut self.session);
        }
        out
    }

    /// Connects to the zone a redirect named, as the player who reached this one,
    /// and replaces this connection with it. Continuum does the same: a zone
    /// that sends players on is left, and the one it names is joined with the
    /// same name and password, into the arena the redirect asked for.
    ///
    /// The new zone gets its own address's map cache, OpenSec key and identity,
    /// exactly as if it had been picked from the zone list. A recording carries
    /// on in a second file beside the first (`visit.ossr`, then
    /// `visit-redirect1.ossr`), since the new connection keeps its own clock.
    fn follow_redirect(&mut self, server: String, arena: Option<String>, login_id: u32) {
        let Some(reach) = self.reach.as_ref() else {
            return;
        };
        if self.redirects >= MAX_REDIRECTS {
            log::warn!(
                "{} redirects to {server}: {} redirects in a row, not following",
                self.server,
                self.redirects + 1
            );
            self.error = Some(format!(
                "The zone kept sending the connection on to another zone \
                 ({} times in a row), so the client stopped following.",
                self.redirects + 1
            ));
            return;
        }
        let count = self.redirects + 1;
        let mut opts = reach.opts.clone();
        opts.server = server.clone();
        opts.arena = arena;
        opts.record = opts.record.as_deref().map(|p| redirect_recording(p, count));
        log::info!("following the redirect from {} to {server}", self.server);
        let (resolution, supplied) = (reach.resolution, reach.supplied.clone());
        match Online::open(&opts, resolution, &supplied, login_id) {
            Ok(mut next) => {
                next.redirects = count;
                next.early_chat = std::mem::take(&mut self.early_chat);
                next.status = format!("The zone sent you on to {server}. Connecting...");
                next.detail = format!("Sent on to {server}");
                *self = next;
            }
            Err(e) => {
                log::warn!("couldn't follow the redirect to {server}: {e}");
                self.error = Some(format!(
                    "The zone sent you on to {server}, which couldn't be reached: {e}"
                ));
            }
        }
    }

    /// Whether the arena is ready to play (entered, settings and map loaded).
    /// The arena is entered and every file is in. Downloads must finish before you
    /// take a ship: ASSS-style servers put anyone who requests a file into spectator
    /// mode (Continuum downloads everything before it plays).
    pub fn ready(&self) -> bool {
        self.session.state() == State::Playing
            && self.map.is_some()
            && self.session.settings().is_some()
            && !self.session.downloads_pending()
    }

    /// Logged in: on to the arena, named as the player asked for it.
    fn enter_stage(&mut self) {
        self.stage = Stage::Enter;
        self.detail = match self.arena_name() {
            Some(arena) => format!("Arena {arena}"),
            None => "A public arena".into(),
        };
    }

    /// The arena asked for, or `None` for whichever public one the zone picks.
    pub fn arena_name(&self) -> Option<&str> {
        let arena = self.reach.as_ref()?.opts.arena.as_deref()?.trim();
        (!arena.is_empty()).then_some(arena)
    }

    /// Chat the zone sent before the game screen existed, in arrival order, taken
    /// once. The game shows these as its first lines so nothing the zone said
    /// during login is lost.
    pub fn take_early_chat(&mut self) -> Vec<SessionEvent> {
        std::mem::take(&mut self.early_chat)
    }

    /// The yes to the zone's offer to create the name ([`Online::new_account`]):
    /// the same login again, on the same connection, asking for the account.
    pub fn create_account(&mut self) {
        if self.new_account.take().is_some() && self.session.create_account() {
            self.status = "Creating the account...".into();
            self.detail = "Creating the account".into();
            self.flush();
        }
    }

    /// Sends the zone's registration form ([`Online::registration`]) and goes on
    /// into the arena.
    pub fn send_registration(&mut self, form: &RegistrationForm) {
        if std::mem::take(&mut self.registration) && self.session.send_registration(form) {
            log::info!("sent the registration form to {}", self.server);
            self.status = "Entering arena...".into();
            self.enter_stage();
            self.flush();
        }
    }

    /// Tells the zone we are leaving, and puts it on the wire before we go.
    ///
    /// Nothing sends this on drop, so without it every quit reached the server as a
    /// timeout: it keeps the slot and waits the connection out. That is rude on our
    /// own zone and worse on someone else's.
    pub fn disconnect(&mut self) {
        self.session.disconnect();
        self.flush();
    }

    pub fn flush(&mut self) {
        let now = self.now_ms();
        self.session.flush(now);
        if let Source::Live(d) = &mut self.source {
            let _ = d.send_pending(&mut self.session);
        }
    }
}

/// The connecting screen's first line: the address, where a player may have
/// typed one. The browser build reaches only its own zone, through the page's
/// link, so an address would say nothing there.
fn reaching(server: &str) -> String {
    if cfg!(target_arch = "wasm32") {
        "Opening the link to the zone".into()
    } else {
        format!("Reaching {server}")
    }
}

/// One arena's downloads, counted in bytes.
///
/// The figure used to be counted in files: a zone sends its map and up to a
/// dozen LVZ files, and each was one share of the bar however big it was. An
/// 800 KB map and a 2 KB file were each "one of thirteen", so the bar sat still
/// through the map, which is most of the wait, and then leapt through the small
/// files. Counted in bytes, it moves at the speed the data does.
///
/// The sizes are the zone's own: it lists each LVZ file's size with the arena,
/// and the map's comes with its first progress report -- the map always
/// downloads first, so every size is known before the bar has moved.
#[derive(Debug, Default)]
struct Downloads {
    /// Every file being downloaded for this arena, and its size (0 until known).
    sizes: Vec<(String, usize)>,
    /// How many have finished, and the bytes they came to.
    done: usize,
    done_bytes: usize,
}

impl Downloads {
    /// A file about to be downloaded, `size` bytes (0 if not known yet).
    fn expect(&mut self, name: &str, size: usize) {
        self.sizes.push((name.to_string(), size));
    }

    /// A transfer said how big it is. A file the zone sent without listing it
    /// is added, so the total still covers it.
    fn sized(&mut self, name: &str, total: usize) {
        match self.sizes.iter_mut().find(|(n, _)| n == name) {
            Some((_, size)) if *size == 0 => *size = total,
            Some(_) => {}
            None => self.sizes.push((name.to_string(), total)),
        }
    }

    /// A file finished; `len` is what arrived, used where no size was known.
    fn finished(&mut self, name: &str, len: usize) {
        let size = self
            .sizes
            .iter()
            .find(|(n, _)| n == name)
            .map_or(len, |&(_, s)| if s > 0 { s } else { len });
        self.done += 1;
        self.done_bytes += size;
    }

    fn total(&self) -> usize {
        self.sizes.iter().map(|(_, s)| s).sum()
    }

    /// How far through the whole set, 0 to 1, with `received` bytes of the
    /// current file in. It rises with the data and never falls back.
    fn fraction(&self, received: usize) -> f32 {
        match self.total() {
            0 => 0.0,
            total => ((self.done_bytes + received) as f32 / total as f32).min(1.0),
        }
    }

    /// The line under the bar: which file, where it sits in the set, how much
    /// of the whole has arrived, and the same as a percentage.
    fn line(&self, name: &str, received: usize) -> String {
        let percent = (self.fraction(received) * 100.0).floor() as usize;
        let n = self.sizes.len();
        if n <= 1 {
            return format!("Downloading {name}... {percent}%");
        }
        format!(
            "Downloading {name} ({} of {n})... {} of {}, {percent}%",
            (self.done + 1).min(n),
            size_text((self.done_bytes + received).min(self.total())),
            size_text(self.total()),
        )
    }
}

impl Downloads {
    /// The connecting screen's words under its bar (the bar and its percentage
    /// say how far): which file, where it sits in the set, and how much of the
    /// whole has arrived.
    fn detail(&self, name: &str, received: usize) -> String {
        let total = self.total();
        let n = self.sizes.len();
        let file = if n <= 1 {
            name.to_string()
        } else {
            format!("{name} ({} of {n})", (self.done + 1).min(n))
        };
        if total == 0 {
            return file;
        }
        format!(
            "{file}, {} of {}",
            size_text((self.done_bytes + received).min(total)),
            size_text(total),
        )
    }
}

/// A size as a player reads one: kilobytes below a megabyte, megabytes to one
/// place above.
/// Where a recording carries on after the `n`th redirect: beside the first,
/// with `-redirect<n>` added to its name (`visit.ossr` → `visit-redirect1.ossr`).
fn redirect_recording(path: &Path, n: u8) -> PathBuf {
    let stem = path
        .file_stem()
        .map_or_else(|| "recording".into(), |s| s.to_string_lossy().into_owned());
    let name = match path.extension() {
        Some(ext) => format!("{stem}-redirect{n}.{}", ext.to_string_lossy()),
        None => format!("{stem}-redirect{n}"),
    };
    path.with_file_name(name)
}

fn size_text(bytes: usize) -> String {
    const KB: usize = 1024;
    const MB: usize = 1024 * 1024;
    if bytes < MB {
        format!("{} KB", bytes.div_ceil(KB))
    } else {
        format!("{:.1} MB", bytes as f32 / MB as f32)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use oss_session::security::{Era, Mechanism, MechanismInUse, SecurityMode};
    use oss_session::test_zone::dummy_mechanism;
    use oss_session::{ClientProfile, LoginForm, Profile, SecurityAnswer, SecurityChallenge};

    use super::{
        Downloads, Online, ServerOptions, Supplied, default_client, redirect_recording, size_text,
    };

    /// A recording carries on beside the first after a redirect, never over it.
    #[test]
    fn a_redirect_records_beside_the_first_file() {
        let dir = std::path::Path::new("captures");
        assert_eq!(
            redirect_recording(&dir.join("visit.ossr"), 1),
            dir.join("visit-redirect1.ossr")
        );
        assert_eq!(
            redirect_recording(std::path::Path::new("visit"), 2),
            std::path::Path::new("visit-redirect2")
        );
    }

    /// A stand-in for the client a build outside this repository supplies. The
    /// login form is the SubSpace one, because what a supplied client *is* is
    /// not this repository's business; what this proves is that the session
    /// presents the client it was given.
    #[derive(Debug)]
    struct StubSupplied;

    impl ClientProfile for StubSupplied {
        fn login(&self) -> LoginForm {
            LoginForm::vie()
        }
        fn security(&self, _challenge: SecurityChallenge) -> SecurityAnswer {
            SecurityAnswer {
                exe_checksum: 0,
                continuum: None,
            }
        }
    }

    fn options() -> ServerOptions {
        ServerOptions {
            server: "127.0.0.1:5000".into(),
            name: "Ace".into(),
            password: String::new(),
            arena: None,
            ship: oss_session::SPECTATOR,
            freq: None,
            follow: None,
            attach: None,
            record: None,
            security: SecurityMode::Auto,
            known_servers: None,
            identities: None,
            new_user: false,
        }
    }

    /// The seam the graphical client gains: a mechanism a build outside this
    /// repository registers is used, and the built-ins are still there. Its
    /// client half is called when the session is opened, in the automatic order
    /// at its place by strength and by name; the session presents the client
    /// supplied with it; and every built-in is still a word the connection
    /// takes. Nothing is sent here (a UDP socket is connected, not a zone), so
    /// this needs no server.
    #[test]
    fn a_registered_mechanism_is_used_and_the_built_ins_are_still_there() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = {
            let calls = Arc::clone(&calls);
            let inner = dummy_mechanism("dummy@example.org", "Dummy", Era::Modern, 2000);
            Mechanism::new(
                "dummy@example.org",
                "Dummy",
                Era::Modern,
                2000,
                oss_session::security::Selection::Automatic,
            )
            .unwrap()
            .client(move |ctx| {
                calls.fetch_add(1, Ordering::SeqCst);
                inner.handshake(ctx).unwrap()
            })
        };
        let stub = Arc::new(StubSupplied);
        let mut supplied = Supplied {
            client: Some(Arc::clone(&stub) as Profile),
            ..Supplied::default()
        };
        supplied.mechanisms.register(counted).unwrap();

        // Automatic: built as a ladder with the registered mechanism between
        // the two built-ins.
        let opts = options();
        let net = Online::connect(&opts, (800, 600), &supplied).expect("a local socket");
        assert_eq!(calls.load(Ordering::SeqCst), 1, "its client half was asked");
        let Some(MechanismInUse::Automatic(progress)) = net.session.mechanism() else {
            panic!("the automatic order")
        };
        let rungs: Vec<&str> = progress.rungs().map(|id| id.as_str()).collect();
        assert_eq!(rungs, ["opensec", "dummy@example.org", "vie"]);
        assert!(
            Arc::ptr_eq(&net.session.config().client, &(stub as Profile)),
            "the session presents the client it was given"
        );
        assert_eq!(net.session.cipher_name(), None, "nothing has connected yet");
        drop(net);

        // By name: that one, alone.
        let mut named = options();
        named.security = SecurityMode::parse("dummy@example.org", &supplied.mechanisms).unwrap();
        let net = Online::connect(&named, (800, 600), &supplied).expect("a local socket");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            net.session
                .mechanism()
                .and_then(MechanismInUse::id)
                .map(|id| id.as_str()),
            Some("dummy@example.org")
        );
        drop(net);

        // The built-ins are still there, each by name, without the dummy.
        for word in ["none", "vie", "opensec"] {
            let mut built_in = options();
            built_in.security = SecurityMode::parse(word, &supplied.mechanisms).unwrap();
            let net = Online::connect(&built_in, (800, 600), &supplied).expect("a local socket");
            assert_eq!(
                net.session
                    .mechanism()
                    .and_then(MechanismInUse::id)
                    .map(|id| id.as_str()),
                Some(word)
            );
        }
        assert_eq!(calls.load(Ordering::SeqCst), 2, "the dummy was not asked");

        // And with nothing supplied the client is this repository's own: the
        // dummy is not there, and the session is back on the default profile.
        let net = Online::connect(&opts, (800, 600), &Supplied::default()).expect("a local socket");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        let Some(MechanismInUse::Automatic(progress)) = net.session.mechanism() else {
            panic!("the automatic order")
        };
        let rungs: Vec<&str> = progress.rungs().map(|id| id.as_str()).collect();
        assert_eq!(rungs, ["opensec", "vie"]);
        assert_eq!(net.session.config().client.login().kind, 0x09);
        drop(net);

        // A name the supplied mechanisms do not hold is an error, not a panic.
        let mut unknown = options();
        unknown.security =
            SecurityMode::Named(oss_session::security::MechanismId::new("x@example.org").unwrap());
        assert!(Online::connect(&unknown, (800, 600), &supplied).is_err());
    }

    /// Foundation is asked for VIE outright instead of waiting out OpenSec; a
    /// mechanism named by the player, and every other zone, are left alone.
    #[test]
    fn foundation_skips_the_opensec_wait() {
        use super::{is_foundation, security_mode};
        let reg = oss_session::security::MechanismRegistry::builtin();
        let vie = SecurityMode::parse("vie", &reg).unwrap();
        let auto = SecurityMode::Auto;
        for server in [
            "5.161.238.245:5000",
            "subspacefoundation.com:5000",
            " SubspaceFoundation.com:5000 ",
        ] {
            assert!(is_foundation(server), "{server}");
            assert_eq!(security_mode(server, &auto, false, &reg).unwrap(), vie);
        }
        assert!(!is_foundation("subspacefoundation.com:5001"));
        assert_eq!(
            security_mode("ssr.example:5000", &auto, false, &reg).unwrap(),
            auto
        );
        // The browser reaches only Foundation, whatever the address says.
        assert_eq!(security_mode("anything:1", &auto, true, &reg).unwrap(), vie);
        // Named wins, Foundation or not.
        let none = SecurityMode::parse("none", &reg).unwrap();
        assert_eq!(
            security_mode("5.161.238.245:5000", &none, false, &reg).unwrap(),
            none
        );
    }

    /// Foundation (and so the browser, which plays nowhere else) verifies the
    /// keyed executable checksum; every other zone gets the 1.34 client's zero.
    /// All log in as the SubSpace client.
    #[test]
    fn foundation_gets_the_keyed_exe_checksum() {
        let challenge = SecurityChallenge {
            key: 0x1234_5678,
            map_crc32: None,
        };
        let keyed = oss_proto::checksum::vie_exe_checksum(challenge.key);
        for client in [
            default_client("anything:1", true),
            default_client("5.161.238.245:5000", false),
            default_client("subspacefoundation.com:5000", false),
        ] {
            assert_eq!(client.security(challenge).exe_checksum, keyed);
            assert_eq!(client.login().kind, 0x09);
            assert_eq!(client.security(challenge).continuum, None);
        }

        let elsewhere = default_client("ssr.example:5000", false);
        assert_eq!(elsewhere.security(challenge).exe_checksum, 0);
        assert_eq!(elsewhere.login().kind, 0x09);
    }

    /// An arena as it arrives: a big map, then a handful of small files.
    fn arena() -> Downloads {
        let mut d = Downloads::default();
        d.expect("jun2018.lvl", 0);
        for i in 0..12 {
            d.expect(&format!("pack{i}.lvz"), 20 * 1024);
        }
        // The map's size comes with its first progress report.
        d.sized("jun2018.lvl", 800 * 1024);
        d
    }

    /// Counted in bytes, the map is most of the bar: halfway through the map is
    /// about a third of the way, where counting files said under four percent.
    #[test]
    fn the_bar_moves_with_the_data_not_the_file_count() {
        let d = arena();
        let half_map = d.fraction(400 * 1024);
        assert!((0.3..0.4).contains(&half_map), "{half_map}");
        assert_eq!(
            d.line("jun2018.lvl", 400 * 1024),
            "Downloading jun2018.lvl (1 of 13)... 400 KB of 1.0 MB, 38%"
        );
        assert_eq!(
            d.detail("jun2018.lvl", 400 * 1024),
            "jun2018.lvl (1 of 13), 400 KB of 1.0 MB"
        );
    }

    /// The figure never falls back, from nothing to finished, and ends at 100%.
    #[test]
    fn the_percentage_never_goes_backwards_across_a_set() {
        let mut d = arena();
        let mut last = 0.0;
        let files: Vec<(String, usize)> = d.sizes.clone();
        for (name, size) in files {
            for received in (0..=size).step_by(4096) {
                let now = d.fraction(received);
                assert!(now >= last, "fell from {last} to {now} in {name}");
                assert!(now <= 1.0);
                last = now;
            }
            d.finished(&name, size);
        }
        assert_eq!(d.fraction(0), 1.0);
    }

    /// A lone file reports itself, without a meaningless "1 of 1"; a file the
    /// zone did not list is counted rather than pushing past 100%; and a zone
    /// that reports a zero-length transfer does not divide by zero.
    #[test]
    fn odd_sets_are_survivable() {
        let mut one = Downloads::default();
        one.expect("smallmap.lvl", 0);
        one.sized("smallmap.lvl", 100);
        assert_eq!(
            one.line("smallmap.lvl", 40),
            "Downloading smallmap.lvl... 40%"
        );
        assert_eq!(one.detail("smallmap.lvl", 40), "smallmap.lvl, 1 KB of 1 KB");
        let mut no_size = Downloads::default();
        no_size.expect("big.lvl", 0);
        assert_eq!(no_size.detail("big.lvl", 0), "big.lvl");

        let mut d = arena();
        d.sized("extra.lvz", 4096);
        assert_eq!(d.sizes.len(), 14);
        assert!(d.fraction(usize::MAX / 2) <= 1.0);

        assert_eq!(Downloads::default().fraction(0), 0.0);
        assert_eq!(size_text(1), "1 KB");
        assert_eq!(size_text(3_460_000), "3.3 MB");
    }
}
