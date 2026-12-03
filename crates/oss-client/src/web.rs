//! Browser platform entry point and bridge to the WebTransport datagram driver.
use std::io;
use wasm_bindgen::prelude::*;
use web_time::Instant;

#[wasm_bindgen]
extern "C" {
    type Link;

    #[wasm_bindgen(js_namespace = console, js_name = error)]
    fn log_error(message: &str);

    #[wasm_bindgen(js_namespace = console, js_name = info)]
    fn log_info(message: &str);

    #[wasm_bindgen(js_namespace = globalThis, js_name = openDareGateway, catch)]
    fn open_gateway() -> Result<Link, JsValue>;

    #[wasm_bindgen(method, getter, js_name = serverIp)]
    fn server_ip(this: &Link) -> u32;

    #[wasm_bindgen(method, getter, js_name = boundPort)]
    fn bound_port(this: &Link) -> u16;

    #[wasm_bindgen(method, getter)]
    fn error(this: &Link) -> Option<String>;

    #[wasm_bindgen(method)]
    fn receive(this: &Link) -> Option<js_sys::Uint8Array>;

    #[wasm_bindgen(method)]
    fn send(this: &Link, packet: &[u8]);

    #[wasm_bindgen(method)]
    fn close(this: &Link);

    #[wasm_bindgen(js_namespace = globalThis, js_name = foundationArenas, catch)]
    fn js_foundation_arenas() -> Result<JsValue, JsValue>;

    #[wasm_bindgen(js_namespace = globalThis, js_name = refreshFoundationArenas, catch)]
    fn js_refresh_foundation_arenas() -> Result<(), JsValue>;

    #[wasm_bindgen(js_namespace = globalThis, js_name = openFoundationPage, catch)]
    fn js_open_foundation_page(path: &str) -> Result<(), JsValue>;

    #[wasm_bindgen(js_namespace = globalThis, js_name = foundationStartArena, catch)]
    fn js_start_arena() -> Result<JsValue, JsValue>;

    #[wasm_bindgen(js_namespace = globalThis, js_name = foundationLeaveZone, catch)]
    fn js_leave_zone(reason: Option<String>) -> Result<(), JsValue>;

    #[wasm_bindgen(js_namespace = globalThis, js_name = foundationOpenGraphics, catch)]
    fn js_open_graphics() -> Result<JsValue, JsValue>;

    #[wasm_bindgen(js_namespace = globalThis, js_name = foundationTutorial, catch)]
    fn js_tutorial(line: &str) -> Result<(), JsValue>;

    #[wasm_bindgen(js_namespace = globalThis, js_name = dareCacheSave, catch)]
    fn js_cache_save(name: &str, data: &[u8]) -> Result<(), JsValue>;

    #[wasm_bindgen(js_namespace = globalThis, js_name = dareLoadingStage, catch)]
    fn js_loading_stage(stage: &str, detail: &str, percent: i32) -> Result<(), JsValue>;

    #[wasm_bindgen(js_namespace = globalThis, js_name = dareSaveSettings, catch)]
    fn js_save_settings(text: &str) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(js_namespace = globalThis, js_name = dareSaveFile, catch)]
    fn js_save_file(name: &str, data: &[u8]) -> Result<JsValue, JsValue>;
}

/// Hands the page a file to offer as a download (a saved replay).
pub(crate) fn save_file(name: &str, data: &[u8]) -> Result<(), String> {
    js_save_file(name, data)
        .map(|_| ())
        .map_err(|_| "this page can't save files".to_string())
}

/// A replay the page handed over, waiting for the game to open it by name.
static REPLAY: std::sync::Mutex<Option<(String, Vec<u8>)>> = std::sync::Mutex::new(None);

/// The replay [`start_replay`] was given, if `name` is it.
pub(crate) fn take_replay(name: &str) -> Option<Vec<u8>> {
    let mut held = REPLAY.lock().unwrap_or_else(|e| e.into_inner());
    match held.take() {
        Some((n, data)) if n == name => Some(data),
        other => {
            *held = other;
            None
        }
    }
}

/// Plays a replay file the page has read (`name` and its bytes), with the
/// controls and the spectator camera. `local` is the settings file as this
/// browser last saved it (empty for the defaults). Leaving goes back to the page.
#[wasm_bindgen]
pub fn start_replay(name: &str, data: Vec<u8>, local: Option<String>) -> Result<(), JsValue> {
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    std::panic::set_hook(Box::new(|error| log_error(&error.to_string())));
    let mut options = crate::options(std::iter::empty())
        .map_err(|error| JsValue::from_str(&error))?
        .ok_or_else(|| JsValue::from_str("Dare client options unavailable"))?;
    options.directories.clear();
    *REPLAY.lock().unwrap_or_else(|e| e.into_inner()) = Some((name.to_string(), data));
    options.mode = crate::app::Mode::Replay(std::path::PathBuf::from(name));
    apply_browser_settings(&mut options, local.as_deref().unwrap_or(""), "");
    STARTED_FROM_PAGE.store(true, std::sync::atomic::Ordering::Relaxed);
    crate::run(options).map_err(|error| JsValue::from_str(&error))
}

/// Hands the page the whole settings file, as the settings window's Save has
/// it, for the page to keep for this pilot in this browser. False when the
/// page has nowhere to keep it.
pub(crate) fn save_settings(text: &str) -> bool {
    js_save_settings(text).is_ok_and(|v| v.as_bool() != Some(false))
}

/// Says `line` with the browser's own speech synthesis, which queues lines
/// and says them in turn. Needs nothing from the page: a browser without
/// speech says nothing.
pub(crate) fn speak(line: &str) {
    use js_sys::{Array, Function, Reflect};
    use wasm_bindgen::JsCast;
    let global = js_sys::global();
    let said = (|| -> Result<(), JsValue> {
        let synth = Reflect::get(&global, &JsValue::from_str("speechSynthesis"))?;
        let ctor = Reflect::get(&global, &JsValue::from_str("SpeechSynthesisUtterance"))?;
        let ctor = ctor.dyn_into::<Function>()?;
        let utterance = Reflect::construct(&ctor, &Array::of1(&JsValue::from_str(line)))?;
        let speak = Reflect::get(&synth, &JsValue::from_str("speak"))?.dyn_into::<Function>()?;
        speak.call1(&synth, &utterance)?;
        Ok(())
    })();
    if let Err(e) = said {
        log::debug!("speech unavailable: {e:?}");
    }
}

/// Tells the page where the way into the arena has got to, so its loader can
/// show the same steps and hand over to the game's own screen without a jump:
/// `stage` is a [`crate::game::online::Stage::key`] (or `playing` once the arena
/// is on screen), `detail` the line under the bar, and `percent` how far
/// through this step's downloads, or -1 when that is not known. The first call
/// comes once the game has drawn its connecting screen. A page without the hook
/// is fine: nothing happens.
pub(crate) fn loading_stage(stage: &str, detail: &str, percent: i32) {
    let _ = js_loading_stage(stage, detail, percent);
}

/// Hands the page a hint line from the zone's tutorial, prefix and all (see
/// [`crate::game::tutorial`]), for its mentor box. A page without the hook is fine.
pub(crate) fn tutorial_hint(line: &str) {
    let _ = js_tutorial(line);
}

/// Tells the page the player is leaving the arena (an empty line), which ends
/// whatever its tutorial box was showing there.
pub(crate) fn tutorial_left_arena() {
    let _ = js_tutorial("");
}

/// One of the tutorial box's buttons. Online it goes to the zone as if the
/// player typed it: `?skip`, `?leave`, `?tutorial` or `?go <arena>` (and
/// `skip`, `leave`, `again` as those). In the offline training
/// ([`start_offline_tutorial`]) it is the training's own: `skip` the step,
/// `again` from the start, and `leave` (Skip tutorial) or `fly` (the end card's
/// Fly in Foundation), which end the training with the hint `~tut~ end none`
/// or `~tut~ end list` for the page to connect from; the game itself opens no
/// connection. Anything else is refused.
#[wasm_bindgen]
pub fn tutorial_command(cmd: &str) -> Result<(), JsValue> {
    crate::game::tutorial::queue_command(cmd).map_err(|e| JsValue::from_str(&e))
}

/// How the player's keys for `action` read (an action name from the settings
/// file's `[keys]`, e.g. `gun` or `afterburner`), for the tutorial box to put in
/// its `{action}` placeholders. Empty for a name that is no action.
#[wasm_bindgen]
pub fn key_for(action: &str) -> String {
    crate::game::tutorial::key_for(action)
}

/// Asks the page to open its custom graphics overlay. False when the page has none.
pub(crate) fn open_graphics() -> bool {
    js_open_graphics().is_ok_and(|v| v.as_bool() != Some(false))
}

/// Uses `sheet` (a PNG or BMP of 40 square frames in 10 columns and 4 rows; frame
/// 0 nose-up, then clockwise in 9 degree steps) for ship `ship` (1..8) for this
/// player. The game picks it up on its next frame; before a visit, it is used
/// from the start.
#[wasm_bindgen]
pub fn set_custom_ship(ship: u8, sheet: &[u8]) -> Result<(), JsValue> {
    let img = oss_assets::decode_image(sheet).map_err(|e| JsValue::from_str(&e.to_string()))?;
    crate::game::custom_ships::set(slot(ship)?, Some(img)).map_err(|e| JsValue::from_str(&e))
}

/// Gives ship `ship` (1..8) back to the arena's or the game's own graphics.
#[wasm_bindgen]
pub fn clear_custom_ship(ship: u8) -> Result<(), JsValue> {
    crate::game::custom_ships::set(slot(ship)?, None).map_err(|e| JsValue::from_str(&e))
}

/// The sheet ship `ship` (1..8) is drawn with now, as `{ width, height, rgba }`
/// (laid out like [`set_custom_ship`]'s), or `null` before the game has built
/// its graphics.
#[wasm_bindgen]
pub fn ship_sheet(ship: u8) -> Result<JsValue, JsValue> {
    let Some(img) = crate::game::custom_ships::shown(slot(ship)?) else {
        return Ok(JsValue::NULL);
    };
    let out = js_sys::Object::new();
    js_sys::Reflect::set(&out, &"width".into(), &img.width.into())?;
    js_sys::Reflect::set(&out, &"height".into(), &img.height.into())?;
    js_sys::Reflect::set(
        &out,
        &"rgba".into(),
        &js_sys::Uint8ClampedArray::from(&img.rgba[..]),
    )?;
    Ok(out.into())
}

/// Uses `sheet` (PNG or BMP bytes, laid out like the game's own sheet of that
/// name) for the graphic `name` (bombs, bullets, prizes...; not ships, which are
/// set one by one) for this player. The game picks it up on its next frame.
#[wasm_bindgen]
pub fn set_custom_graphic(name: &str, sheet: &[u8]) -> Result<(), JsValue> {
    let img = oss_assets::decode_image(sheet).map_err(|e| JsValue::from_str(&e.to_string()))?;
    crate::game::custom_ships::set_graphic(name, Some(img)).map_err(|e| JsValue::from_str(&e))
}

/// Gives the graphic `name` back to the arena's or the game's own.
#[wasm_bindgen]
pub fn clear_custom_graphic(name: &str) -> Result<(), JsValue> {
    crate::game::custom_ships::set_graphic(name, None).map_err(|e| JsValue::from_str(&e))
}

/// Whether the pilot's own ships and graphics are shown (true) or the arena's.
#[wasm_bindgen]
pub fn use_own_graphics(on: bool) {
    crate::game::custom_ships::set_use_own(on);
}

// ---- what the page keeps between visits, and what it fetches after the game ------------------

/// A map, LVZ or the news the page saved on an earlier visit (call before starting), so the
/// zone needn't send it again. From here on, newly downloaded ones go to
/// `globalThis.dareCacheSave(name, bytes)` for the page to keep.
#[wasm_bindgen]
pub fn preload_cached_file(name: &str, data: Vec<u8>) {
    use_page_cache();
    oss_session::map::web_cache::preload(name, data);
}

/// Sends newly downloaded maps, LVZ and news to the page to keep.
#[wasm_bindgen]
pub fn use_page_cache() {
    oss_session::map::web_cache::set_saver(|name, data| {
        let _ = js_cache_save(name, data);
    });
}

/// An asset fetched after the game started, e.g. `sound/alarm.wa2`.
#[wasm_bindgen]
pub fn provide_asset(key: &str, data: Vec<u8>) {
    oss_assets::provide_asset(key, data);
}

/// Every asset the page is going to provide has been (or the fetch failed).
#[wasm_bindgen]
pub fn assets_provided() {
    oss_assets::provided_all();
}

fn slot(ship: u8) -> Result<usize, JsValue> {
    match ship {
        1..=8 => Ok(ship as usize - 1),
        _ => Err(JsValue::from_str("ships are numbered 1 to 8")),
    }
}

/// Set by [`start_dare_in`]: the page started this run, so leaving the zone goes
/// back to the page rather than to the start-up screen.
static STARTED_FROM_PAGE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Hands the pilot back to the page that started the game, with why if the visit
/// ended on its own (a failed or lost connection). True when the page took over;
/// false for a run the page didn't start, or a page without the hook.
pub(crate) fn return_to_page(reason: Option<&str>) -> bool {
    STARTED_FROM_PAGE.load(std::sync::atomic::Ordering::Relaxed)
        && js_leave_zone(reason.map(str::to_owned)).is_ok()
}

/// The latest arena list from the page: `None` before its first answer (the page
/// gives `undefined`), `Some(None)` when the last fetch failed (`null`), else the
/// `name<TAB>players` lines, which may be empty.
pub(crate) fn foundation_arenas() -> Option<Option<String>> {
    let value = js_foundation_arenas().ok()?;
    if value.is_undefined() {
        None
    } else {
        Some(value.as_string())
    }
}

/// The arena the page was opened for (`/play/?arena=...`, e.g. a draft from the
/// builder's "Fly in it"), if any. Only arena-name characters are kept.
pub(crate) fn start_arena() -> Option<String> {
    let name = js_start_arena().ok()?.as_string()?;
    let name: String = name
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '#')
        .take(16)
        .collect();
    (!name.is_empty()).then_some(name.to_ascii_lowercase())
}

/// Asks the page to fetch the arena list now.
pub(crate) fn refresh_foundation_arenas() {
    let _ = js_refresh_foundation_arenas();
}

/// A Foundation site page the game may open in a new tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FoundationPage {
    Apply,
    Register,
    Forgot,
}

impl FoundationPage {
    fn path(self) -> &'static str {
        match self {
            FoundationPage::Apply => "/build.html",
            FoundationPage::Register => "/account/signup",
            FoundationPage::Forgot => "/account/forgot",
        }
    }
}

/// Opens `page` in a new tab. Only from a click or key the player made.
pub(crate) fn open_foundation_page(page: FoundationPage) {
    let _ = js_open_foundation_page(page.path());
}

struct BrowserLog;

impl log::Log for BrowserLog {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.target().starts_with("oss_") && metadata.level() <= log::Level::Info
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            let message = record.args().to_string();
            if record.level() == log::Level::Error {
                log_error(&message);
            } else {
                log_info(&message);
            }
        }
    }

    fn flush(&self) {}
}

static LOGGER: BrowserLog = BrowserLog;

/// Lays the pilot's browser settings over `options`: `local` as this browser
/// saved it, `account` the keys and macros the account holds (see
/// [`crate::config::Config::for_browser`]).
fn apply_browser_settings(options: &mut crate::app::Options, local: &str, account: &str) {
    let (saved, warnings) = crate::config::Config::for_browser(local, account);
    for warning in warnings {
        log::warn!("{warning}");
    }
    options.scale = saved.scale;
    options.mute = saved.mute;
    options.volume = saved.volume;
    options.palette = saved.palette;
    options.view = saved.view;
    options.enter_to_chat = saved.enter_to_chat;
    options.voice = saved.voice;
    options.bindings = saved.bindings.clone();
    options.macros = saved.macros.clone();
    options.pad = saved.pad.clone();
    // What the settings window opens on, so it shows the pilot's own.
    options.saved = saved;
}

/// Starts the game on its start-up screen. `local` is the settings file as this
/// browser last saved it (empty or missing for the defaults).
#[wasm_bindgen]
pub fn start_dare(local: Option<String>) -> Result<(), JsValue> {
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    std::panic::set_hook(Box::new(|error| log_error(&error.to_string())));
    let mut options = crate::options(std::iter::empty())
        .map_err(|error| JsValue::from_str(&error))?
        .ok_or_else(|| JsValue::from_str("Dare client options unavailable"))?;
    options.directories.clear();
    apply_browser_settings(&mut options, local.as_deref().unwrap_or(""), "");
    crate::run(options).map_err(|error| JsValue::from_str(&error))
}

// ---- which zone the page plays on ------------------------------------------------------------

/// The zone a page set up with [`configure_zone`]. Without that call it is the
/// Foundation zone, as the Foundation site's page has always had it.
#[derive(Debug, Clone)]
struct Zone {
    /// `host:port` as the game names the zone. The gateway decides where the
    /// packets really go; this is the name the session keeps for it.
    server: String,
    /// `--security` for the connection (empty: the browser's default, VIE).
    security: String,
    /// Whether the client answers with the keyed executable checksum (`None`:
    /// as the native client would for this zone).
    keyed: Option<bool>,
    /// Set by [`configure_zone`]; false for the Foundation default.
    configured: bool,
}

impl Zone {
    fn foundation() -> Self {
        Self {
            server: crate::game::login::DEFAULT_ZONE.to_string(),
            security: String::new(),
            keyed: Some(true),
            configured: false,
        }
    }

    fn allows(&self, server: &str) -> bool {
        if self.configured {
            server.trim().eq_ignore_ascii_case(&self.server)
        } else {
            crate::game::online::is_foundation(server)
        }
    }
}

static ZONE: std::sync::Mutex<Option<Zone>> = std::sync::Mutex::new(None);

fn zone() -> Zone {
    ZONE.lock()
        .ok()
        .and_then(|zone| zone.clone())
        .unwrap_or_else(Zone::foundation)
}

/// Whether the browser answers `server`'s security check with the keyed
/// executable checksum: always on the Foundation default, else as the page set
/// it up, or as the native client would for that zone.
pub(crate) fn keyed_checksum(server: &str) -> bool {
    zone()
        .keyed
        .unwrap_or_else(|| crate::game::online::is_foundation(server))
}

/// Sets up the zone the game plays on, for a page hosted by any zone. Call it
/// once, before [`start_dare_in`]; a page that never calls it plays on Foundation.
///
/// - `server` is the zone as `host:port`. The page's gateway forwards to it;
///   the game refuses any other address (a redirect elsewhere, say), since the
///   browser cannot reach it.
/// - `security` is `vie`, `opensec` or empty for the browser's default (VIE).
///   The browser cannot step down from one to the other mid-connection.
/// - `checksum` is `keyed`, `zero` or empty (`auto`) for what the native client
///   sends that zone: the keyed value on Foundation, zero elsewhere, like the
///   original 1.34 client.
#[wasm_bindgen]
pub fn configure_zone(server: &str, security: &str, checksum: &str) -> Result<(), JsValue> {
    let server = server.trim();
    let port_ok = server
        .rsplit_once(':')
        .is_some_and(|(host, port)| !host.is_empty() && port.parse::<u16>().is_ok_and(|p| p > 0));
    if !port_ok {
        return Err(JsValue::from_str("the zone must be written host:port"));
    }
    let security = security.trim().to_ascii_lowercase();
    let security = match security.as_str() {
        "" | "auto" => String::new(),
        "vie" | "opensec" => security,
        other => {
            return Err(JsValue::from_str(&format!(
                "security must be vie or opensec, not `{other}`"
            )));
        }
    };
    let keyed = match checksum.trim().to_ascii_lowercase().as_str() {
        "" | "auto" => None,
        "keyed" => Some(true),
        "zero" => Some(false),
        other => {
            return Err(JsValue::from_str(&format!(
                "checksum must be auto, keyed or zero, not `{other}`"
            )));
        }
    };
    let zone = Zone {
        server: server.to_ascii_lowercase(),
        security,
        keyed,
        configured: true,
    };
    *ZONE
        .lock()
        .map_err(|_| JsValue::from_str("zone settings unavailable"))? = Some(zone);
    Ok(())
}

/// Starts the game straight in the page's zone (Foundation unless
/// [`configure_zone`] said otherwise), signed in as `name`, without the
/// start-up screen: the page has already signed the pilot in, and `password` is what
/// it was given to log in with. `arena` is the arena to enter, or empty for any
/// public one. `settings` is the pilot's own keys and macros, as the `[keys]` and
/// `[macros]` sections of the settings file (empty for the defaults); other
/// sections in it are ignored. `local` is the whole settings file as this
/// browser last saved it for the pilot (empty for the defaults): zoom, HUD,
/// sound and the rest; its keys and macros are used only where `settings`
/// has none. Leaving the zone goes back to the page.
#[wasm_bindgen]
pub fn start_dare_in(
    name: &str,
    password: &str,
    arena: &str,
    settings: &str,
    local: Option<String>,
) -> Result<(), JsValue> {
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    std::panic::set_hook(Box::new(|error| log_error(&error.to_string())));
    let name = name.trim();
    if name.is_empty() {
        return Err(JsValue::from_str(
            "A pilot name is needed to start in the zone",
        ));
    }
    let zone = zone();
    let mut args = vec![
        "--server".to_string(),
        zone.server.clone(),
        "--name".to_string(),
        name.to_string(),
        "--password".to_string(),
        password.to_string(),
    ];
    if !zone.security.is_empty() {
        args.push("--security".to_string());
        args.push(zone.security.clone());
    }
    let arena = arena.trim();
    if !arena.is_empty() {
        args.push("--arena".to_string());
        args.push(arena.to_string());
    }
    let mut options = crate::options(args.into_iter())
        .map_err(|error| JsValue::from_str(&error))?
        .ok_or_else(|| JsValue::from_str("Dare client options unavailable"))?;
    options.directories.clear();
    apply_browser_settings(&mut options, local.as_deref().unwrap_or(""), settings);
    STARTED_FROM_PAGE.store(true, std::sync::atomic::Ordering::Relaxed);
    crate::run(options).map_err(|error| JsValue::from_str(&error))
}

/// Starts the game in the offline training: the tutorial's script
/// (`script_json`, the zone's `tutorial/script.json`) played on the training map
/// (`lvl`, `training.lvl`) with the training arena's settings (`settings_json`,
/// `settings.json`: `{"Section:Key": number}` from its `arena.conf`), with no
/// zone. What the mentor box shows comes through `globalThis.foundationTutorial`
/// as hint lines, as from the zone, and the page's buttons go to
/// [`tutorial_command`]. `local` is the settings file as this browser last saved
/// it (empty for the defaults). Leaving from the game's menu goes back to the page.
#[wasm_bindgen]
pub fn start_offline_tutorial(
    script_json: &str,
    lvl: &[u8],
    settings_json: &str,
    local: Option<String>,
) -> Result<(), JsValue> {
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    std::panic::set_hook(Box::new(|error| log_error(&error.to_string())));
    let mut options = crate::options(std::iter::empty())
        .map_err(|error| JsValue::from_str(&error))?
        .ok_or_else(|| JsValue::from_str("Dare client options unavailable"))?;
    options.directories.clear();
    options.mode = crate::app::Mode::Tutorial(Box::new(crate::app::TutorialSource {
        script: script_json.to_string(),
        level: lvl.to_vec(),
        settings: settings_json.to_string(),
    }));
    apply_browser_settings(&mut options, local.as_deref().unwrap_or(""), "");
    STARTED_FROM_PAGE.store(true, std::sync::atomic::Ordering::Relaxed);
    crate::run(options).map_err(|error| JsValue::from_str(&error))
}

pub(crate) struct WebDriver {
    link: Link,
    started: Instant,
    reported_endpoint: bool,
}

impl WebDriver {
    pub fn connect(server: &str) -> io::Result<Self> {
        if !zone().allows(server) {
            return Err(io::Error::other(
                "The browser reaches only the zone this page was set up for",
            ));
        }
        let link = open_gateway()
            .map_err(|error| io::Error::other(format!("browser transport: {error:?}")))?;
        Ok(Self {
            link,
            started: Instant::now(),
            reported_endpoint: false,
        })
    }

    pub fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    pub fn pump(&mut self, session: &mut oss_session::Session) -> io::Result<()> {
        if let Some(error) = self.link.error() {
            return Err(io::Error::other(error));
        }
        let port = self.link.bound_port();
        if port == 0 {
            return Ok(());
        }
        if !self.reported_endpoint {
            session.set_local_endpoint(self.link.server_ip(), port);
            self.reported_endpoint = true;
        }
        while let Some(packet) = self.link.receive() {
            session.handle_datagram(self.now_ms(), &packet.to_vec());
        }
        session.tick(self.now_ms());
        self.send_pending(session)
    }

    pub fn send_pending(&mut self, session: &mut oss_session::Session) -> io::Result<()> {
        if !self.reported_endpoint {
            return Ok(());
        }
        while let Some(packet) = session.poll_transmit() {
            self.link.send(&packet);
        }
        Ok(())
    }
}

impl Drop for WebDriver {
    fn drop(&mut self) {
        self.link.close();
    }
}
