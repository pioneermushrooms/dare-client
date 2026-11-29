//! The flying part of a bot's script: its ship and how its brain flies.
//!
//! One setting per line, `key value`: `ship` (1-8), `behaviour` (idle, patrol,
//! sentry, fighter or swarm), `point x y` (tiles, 0-1023, up to
//! [`MAX_POINTS`]), `range` (tiles, 1-200) and `firedelay` (ms, 100-5000). The
//! bot program reads these as part of its whole script; the offline tutorial
//! reads only these from its cast lines.

use crate::behaviour::Behaviour;
use crate::brain::Brain;

/// Most `point`s a script may hold.
pub const MAX_POINTS: usize = 64;
/// A brain's range when the script gives none, in tiles.
pub const DEFAULT_RANGE: i32 = 30;

/// The flying settings of a bot's script.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Flight {
    /// 0-based ship.
    pub ship: Option<u8>,
    pub behaviour: Behaviour,
    /// Tiles.
    pub points: Vec<(i32, i32)>,
    /// Tiles.
    pub range: Option<i32>,
    /// Milliseconds between a swarm bot's shots, 100-5000.
    pub fire_delay_ms: Option<u32>,
}

impl Flight {
    /// Takes one setting if it is a flying one: `None` for a key that isn't,
    /// `Some(Err)` for a bad value (the error doesn't name the line).
    pub fn take(&mut self, key: &str, rest: &str) -> Option<Result<(), String>> {
        let num = |v: &str, what: &str| {
            v.parse::<i64>()
                .map_err(|_| format!("{what} must be a number"))
        };
        let result = (|| match key {
            "ship" => {
                let v = num(rest, "ship")?;
                if !(1..=8).contains(&v) {
                    return Err("ship must be 1-8".to_string());
                }
                self.ship = Some(v as u8 - 1);
                Ok(())
            }
            "behaviour" | "behavior" => {
                self.behaviour = Behaviour::from_name(rest).ok_or_else(|| {
                    "behaviour must be idle, patrol, sentry, fighter or swarm".to_string()
                })?;
                Ok(())
            }
            "point" => {
                let mut it = rest.split_whitespace();
                let (Some(x), Some(y), None) = (it.next(), it.next(), it.next()) else {
                    return Err("point takes two numbers, x and y".to_string());
                };
                let (x, y) = (num(x, "x")?, num(y, "y")?);
                if !(0..1024).contains(&x) || !(0..1024).contains(&y) {
                    return Err("points are tiles, 0-1023".to_string());
                }
                if self.points.len() == MAX_POINTS {
                    return Err("too many points".to_string());
                }
                self.points.push((x as i32, y as i32));
                Ok(())
            }
            "range" => {
                let v = num(rest, "range")?;
                if !(1..=200).contains(&v) {
                    return Err("range must be 1-200 tiles".to_string());
                }
                self.range = Some(v as i32);
                Ok(())
            }
            "firedelay" => {
                let v = num(rest, "firedelay")?;
                if !(100..=5000).contains(&v) {
                    return Err("firedelay must be 100-5000 milliseconds".to_string());
                }
                self.fire_delay_ms = Some(v as u32);
                Ok(())
            }
            _ => Err(String::new()),
        })();
        match result {
            Err(e) if e.is_empty() => None,
            r => Some(r),
        }
    }

    /// Reads the flying settings of a whole script, skipping blank lines,
    /// `#` comments and every other setting, up to a line `end`. Errors name
    /// the line.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut f = Flight::default();
        for (n, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (key, rest) = line.split_once(' ').unwrap_or((line, ""));
            if key == "end" {
                break;
            }
            if let Some(Err(e)) = f.take(key, rest.trim()) {
                return Err(format!("line {}: {e}", n + 1));
            }
        }
        Ok(f)
    }

    /// The brain these settings fly with.
    pub fn brain(&self) -> Brain {
        let b = Brain::new(
            self.behaviour,
            self.points.clone(),
            self.range.unwrap_or(DEFAULT_RANGE),
        );
        match self.fire_delay_ms {
            Some(ms) => b.with_fire_delay_ms(ms),
            None => b,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_flying_settings_and_skips_the_rest() {
        let f = Flight::parse(
            "# cast\nname Rex\nship 2\nbehaviour Swarm\npoint 1 2\nrange 12\nfiredelay 250\ngreet hi\nend\nship 5",
        )
        .unwrap();
        assert_eq!(f.ship, Some(1));
        assert_eq!(f.behaviour, Behaviour::Swarm);
        assert_eq!(f.points, vec![(1, 2)]);
        assert_eq!((f.range, f.fire_delay_ms), (Some(12), Some(250)));
        assert_eq!(Flight::parse("").unwrap(), Flight::default());
    }

    #[test]
    fn refuses_bad_values_naming_the_line() {
        for bad in [
            "ship 9",
            "ship x",
            "point 1",
            "point 1 2 3",
            "point -1 5",
            "behaviour dance",
            "range 0",
            "firedelay 99",
            "firedelay 5001",
            "firedelay fast",
        ] {
            let e = Flight::parse(&format!("ship 1\n{bad}")).unwrap_err();
            assert!(e.starts_with("line 2: "), "{bad}: {e}");
        }
        let mut f = Flight::default();
        assert_eq!(f.take("colour", "red"), None);
    }
}
