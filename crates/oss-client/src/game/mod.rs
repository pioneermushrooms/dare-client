//! Game-side code: art loading, input mapping, drawing and the offline sandbox.

pub mod account;
pub mod arenas;
pub mod art;
pub mod balls;
pub mod bots_ui;
pub mod bots_view;
pub mod chat;
pub mod connect_screen;
pub mod custom_ships;
pub mod dare_hud;
pub mod default_map;
pub mod flags;
pub mod hud;
pub mod input;
pub mod login;
pub mod lvz;
pub mod online;
pub mod palette;
pub mod profile_dialog;
pub mod remember;
pub mod sandbox;
pub mod settings_ui;
pub mod skin;
pub mod skin_screen;
pub mod skin_view;
pub mod start_spots;
pub mod statbox;
mod tracking;
pub mod tutorial;
// The offline tutorial runs the script with these; until it is wired in, only their tests do.
#[allow(dead_code)]
pub mod tutorial_run;
#[allow(dead_code)]
pub mod tutorial_script;
pub mod view;
pub mod voice;
mod voice_table;
pub mod zones;
