//! What a bot's brain sees of a simulated world.

use oss_sim::{Pos, VEL_SCALE, Vel, World, toggle};

use crate::brain::{Contact, View};

/// A position in pixels.
pub fn px(p: Pos) -> (f32, f32) {
    p.to_f32()
}

/// Pixels per second, from the simulation's velocity units.
pub fn per_second(v: Vel) -> (f32, f32) {
    let k = VEL_SCALE as f32 * 10.0;
    (v.x as f32 / k, v.y as f32 / k)
}

/// What the brain sees this tick: the bot's ship `me` (its index in
/// `world.ships`), the ships it may fight (alive, on another freq, out of safe
/// zones: bot or pilot alike, never a teammate) and the shots coming from other
/// freqs. `enemies` and `shots` are scratch lists the view borrows.
pub fn view<'a>(
    world: &World,
    me: usize,
    enemies: &'a mut Vec<Contact>,
    shots: &'a mut Vec<Contact>,
) -> View<'a> {
    let ship = &world.ships[me];
    let s = &world.settings.ships[ship.kind as usize % 8];
    enemies.clear();
    enemies.extend(
        world
            .ships
            .iter()
            .filter(|o| {
                o.id != ship.id
                    && o.is_alive()
                    && o.freq != ship.freq
                    && o.toggles & toggle::SAFETY == 0
            })
            .map(|o| Contact {
                pos: px(o.pos),
                vel: per_second(o.vel),
            }),
    );
    shots.clear();
    shots.extend(
        world
            .projectiles
            .iter()
            .filter(|p| p.freq != ship.freq)
            .map(|p| Contact {
                pos: px(p.pos),
                vel: per_second(p.vel),
            }),
    );
    let bullet_speed = s.bullet_speed as f32 / 10.0;
    View {
        tick: world.tick,
        pos: px(ship.pos),
        vel: per_second(ship.vel),
        rotation: ship.rotation,
        turn_rate: ship.stats.rotation,
        top_speed: ship.stats.speed as f32 / 10.0,
        bullet_speed,
        bullet_range: bullet_speed * world.settings.bullet_alive_time as f32 / 100.0,
        energy: ship.energy as f32 / (ship.stats.max_energy.max(1) as f32 * 1000.0),
        enemies: &enemies[..],
        shots: &shots[..],
    }
}
