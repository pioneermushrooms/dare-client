//! Replays, the killcam and the spectator's camera.
//!
//! Three ways of watching, built on two recordings:
//!
//! - **The film** ([`film`]): a picture of the ships and shots every couple of
//!   ticks, for the last few seconds. The killcam ([`killcam`]) plays it back from
//!   the killer's ship when you die. Client side only.
//! - **The tape** (`oss_session::tape`): the packets of the last few minutes, as
//!   a replay file would have them. The save key writes it out as an `.ossr`
//!   that plays like any other recording.
//! - **Playback** ([`transport`]): a recording opened with `--replay` (or dropped
//!   on the browser page) plays with pause, speed and seeking, and the spectator
//!   camera ([`director`]) follows anyone in it: free, one player, or auto.
//!
//! The zone has a say through an experimental client extension ([`policy`]): it
//! can turn the killcam, saving and the free camera off in an arena.
//!
//! This module holds the state and the logic; `sandbox/replays.rs` is the glue
//! that hooks it into the game screen.

pub mod director;
pub mod film;
pub mod killcam;
pub mod policy;
pub mod save;
pub mod transport;

use director::Director;
use film::{Frame, Reel};
use killcam::Killcam;
use policy::Policy;
use transport::Transport;

/// How much film is kept, in ticks: ten seconds.
const REEL_TICKS: u32 = 1000;
/// A film frame every this many ticks (50 a second); drawing interpolates.
const REEL_EVERY: u32 = 2;

/// Everything to do with watching, owned by the game screen.
pub struct Replays {
    pub reel: Reel,
    pub killcam: Killcam,
    pub director: Director,
    pub transport: Transport,
    pub policy: Policy,
    /// The player's own switch for the killcam (`[replay] killcam`).
    pub killcam_wanted: bool,
    /// The frame being drawn while the killcam shows, built from two of its own;
    /// while it is drawn, the live picture waits in it.
    pub(crate) scratch: Frame,
    /// Where the replay's bar was drawn last frame, for a click on it: x, y,
    /// width, height, and the recording's length in milliseconds.
    pub(crate) timeline: Option<(f32, f32, f32, f32, u32)>,
}

impl Default for Replays {
    fn default() -> Self {
        Self {
            reel: Reel::new(REEL_TICKS, REEL_EVERY),
            killcam: Killcam::default(),
            director: Director::default(),
            transport: Transport::default(),
            policy: Policy::default(),
            killcam_wanted: true,
            scratch: Frame::default(),
            timeline: None,
        }
    }
}

impl Replays {
    /// Whether a death now gets a killcam.
    pub fn killcam_allowed(&self) -> bool {
        self.killcam_wanted && self.policy.killcam
    }

    /// The arena changed: its policy and its film go with it.
    pub fn left_arena(&mut self) {
        self.policy = Policy::default();
        self.reel.clear();
        self.killcam.skip();
    }
}
