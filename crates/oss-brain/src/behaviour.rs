//! How a bot flies.

/// How a bot flies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Behaviour {
    #[default]
    Idle,
    Patrol,
    Sentry,
    Fighter,
    /// The tutorial's training swarm: holds a ring `range` tiles out from the
    /// nearest pilot and fires slowly, with no dodging.
    Swarm,
}

impl Behaviour {
    /// The script name of a behaviour, case-insensitive.
    pub fn from_name(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "idle" => Self::Idle,
            "patrol" => Self::Patrol,
            "sentry" => Self::Sentry,
            "fighter" => Self::Fighter,
            "swarm" => Self::Swarm,
            _ => return None,
        })
    }
}
