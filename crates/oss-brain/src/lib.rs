//! The bot brain: what a pilot does each tick, given a view of the arena.
//! Pure computation over `oss-sim` types, with no I/O, threads or clocks, so it
//! runs natively in `oss-bot` and in the browser.

mod behaviour;
mod brain;
mod flight;
mod nav;
mod view;

pub use behaviour::Behaviour;
pub use brain::{Brain, Contact, Leaving, SAFE_TILES, View, direction, lead};
pub use flight::{DEFAULT_RANGE, Flight, MAX_POINTS};
pub use nav::{Nav, Route, centre, tile_of};
pub use view::{per_second, px, view};
