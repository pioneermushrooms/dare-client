//! What the zone allows: the `replay` client extension.
//!
//! An experimental extension in the client-extensions envelope (packet `0x3F`,
//! then the extension number, then the message type). It carries policy only:
//! whether this arena lets the client show a killcam, save replays and move the
//! spectator camera freely. A competitive arena turns the killcam off, because
//! it shows the killer's surroundings; an event arena might keep spectators on
//! the players.
//!
//! - `0x3F 0x82 0x01 deny:u8` (zone to client): what is not allowed here.
//!   Bit 0 the killcam, bit 1 saving a replay, bit 2 the free spectator camera
//!   (spectators then follow a player, or auto). Further bytes are for later
//!   versions and are ignored.
//!
//! With no message everything is allowed, which is also what a zone that does
//! not know the extension gets. The policy is the arena's: it is forgotten on
//! every arena change, and the zone sends it again after the client's hello.
//! A client without the extension ignores the message, as it ignores every
//! extension it did not announce.

/// The extension's number, in the experimental range.
pub const EXT: u8 = 130;
/// `deny` bits.
pub const DENY_KILLCAM: u8 = 1;
pub const DENY_SAVE: u8 = 2;
pub const DENY_FREE_CAMERA: u8 = 4;

/// What this arena allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    pub killcam: bool,
    pub save: bool,
    pub free_camera: bool,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            killcam: true,
            save: true,
            free_camera: true,
        }
    }
}

impl Policy {
    /// Reads `packet` (the whole `0x3F` packet). `None` when it is not this
    /// extension's, so the caller can hand it to the next; `Some(false)` when it
    /// is, and could not be read (it is then ignored, never a disconnect).
    pub fn apply(&mut self, packet: &[u8]) -> Option<bool> {
        let [0x3F, ext, rest @ ..] = packet else {
            return None;
        };
        if *ext != EXT {
            return None;
        }
        match rest {
            [1, deny, ..] => {
                *self = Self {
                    killcam: deny & DENY_KILLCAM == 0,
                    save: deny & DENY_SAVE == 0,
                    free_camera: deny & DENY_FREE_CAMERA == 0,
                };
                Some(true)
            }
            _ => Some(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_deny_bits_and_leaves_other_packets_alone() {
        let mut p = Policy::default();
        assert_eq!(p.apply(&[0x3F, 0x02, 7]), None, "the HUD's, not ours");
        assert_eq!(
            p.apply(&[0x3F, 0x82, 1, DENY_KILLCAM | DENY_FREE_CAMERA]),
            Some(true)
        );
        assert_eq!(
            p,
            Policy {
                killcam: false,
                save: true,
                free_camera: false
            }
        );
        // A later version's extra bytes are ignored.
        assert_eq!(p.apply(&[0x3F, 0x82, 1, 0, 9, 9]), Some(true));
        assert_eq!(p, Policy::default());
        // Ours, but unreadable: kept as it was.
        p.apply(&[0x3F, 0x82, 1, DENY_SAVE]);
        assert_eq!(p.apply(&[0x3F, 0x82, 1]), Some(false));
        assert_eq!(p.apply(&[0x3F, 0x82, 99, 0]), Some(false));
        assert!(!p.save);
    }
}
