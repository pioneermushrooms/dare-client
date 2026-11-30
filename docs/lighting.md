# Lighting

Shots, mines, explosions, thrust, warps and ships cast light on the walls and map objects
round them. It is an experimental client extension: a zone that says nothing still gets it,
in the client's own look, and Continuum players see the classic game.

## What it does, and what it never does

- **Only surfaces are lit**: tiles, walls, bricks, asteroids, stations, flags and prizes. A
  wall next to a bomb takes some of the bomb's colour; empty space stays black.
- **The source never glows.** Shots, ships and explosions are drawn after the light, exactly as
  in classic, so a bomb looks like a bomb and a ship is never washed out.
- **Nothing is darkened and nothing casts a shadow**, apart from the starfield, which the
  player (or a zone, within the player's cap) may dim.
- **The HUD is never lit.**
- **Off is classic.** With lighting and glow at 0 the client draws the frame it always did,
  pass for pass.

A light's colour is its sprite's own: a red bomb lights red, a blue one blue. A light's
strength follows the sprite's brightness, so an explosion's light fades with its last frames.
A cloaked ship's light fades faster than the ship does.

## The player's clarity caps

Lighting answers to the player's own caps in the Clarity section of the settings window
(`[clarity]` in the settings file; see [settings.md](settings.md#clarity)). Each is a share of
what the zone asks for, so a cap can only ever lower the look:

| Cap | What it scales |
|---|---|
| `light` | The light on surfaces. 0 = no lighting, the classic look |
| `bloom` | The glow of a zone's emissive masks (below). 0 = none |
| `flash` | The light from explosions, warps and repels, on top of `light` |
| `background` | The starfield, after the zone's own `background` level |

The zone sets the look; a zone that sets nothing gets the client's own: lighting at 60%,
glow at 40%, the starfield as it is. The levels a frame is drawn with are the zone's (or
the client's) times the player's caps.

## What a zone supplies

Both parts are optional, and both ride in the arena's ordinary `.lvz` files, so no new
transfer is needed and Continuum simply ignores them.

### `lighting.ini`

A text file named `lighting.ini` in any of the arena's `.lvz` files sets the zone's look.
Lines are `key = value`; `;` and `#` start a comment; `[section]` lines are ignored; unknown
keys and bad values are skipped and logged.

```ini
; The zone's look, scaled by each player's clarity caps.
intensity = 50        ; percent, 0-100 (the client's own: 60)
bloom = 30            ; percent, 0-100 (the client's own: 40)
background = 70       ; percent, 0-100 (the client's own: 100)

; Per kind of light: radius in game pixels (0-256), strength in percent (0-100),
; colour as RRGGBB (or "sprite" for the sprite's own colour).
bombs.radius = 120
bombs.strength = 90
mines.color = 40c0ff
ships.strength = 0    ; ships give no light here
```

The kinds are named after the sheets they come from, with the client's defaults:

| Kind | Radius | Strength | Kind | Radius | Strength |
|---|---|---|---|---|---|
| `bullets` | 36 | 45 | `warp` | 110 | 80 |
| `shrapnel` | 24 | 30 | `exhaust` | 28 | 22 |
| `bombs` | 96 | 85 | `rocket` | 44 | 40 |
| `mines` | 72 | 55 | `ships` | 44 | 12 |
| `explode0` (bullet hit) | 56 | 70 | `warppnt` (portal) | 28 | 35 |
| `explode1` (ship) | 160 | 100 | `repel` | 90 | 60 |
| `explode2` (bomb) | 140 | 100 | `powerb` (ball) | 30 | 35 |
| `empburst` | 140 | 80 | | | |

### Emissive masks: `<sheet>.emissive`

An image named after a sheet with `.emissive` before the extension — `tiles.emissive.bm2`,
`over4.emissive.png` — marks that sheet's glowing pixels. It must be the same size as the
sheet it belongs to. Black (and transparent) pixels do not glow; any other pixel is added on
top of the sheet at the same place, in its own colour, scaled by the glow level. That is how
a zone makes the lights on a station, the lamps in a tileset or the eyes of a ship glow.

Masks come from the arena's `.lvz` files first, then from an assets folder
(`--assets-dir`, or a pack laid out the same way: `graphics/tiles.emissive.png`). Any sheet the
client draws in the world can have one, including `tiles` (the map's own tileset, whichever
the map carries), `wall`, `over1`–`over5`, `goal`, `flag`, `prizes` and `ship1`–`ship8`.
All of an arena's masks share one texture of at most 2048×2048, which every browser can
hold; masks that do not fit are left out and logged.

## Cost

One instanced draw for every light on screen (at most 256 a frame; past that the weakest are
dropped) and, when a zone sends masks, one draw for those. Both are skipped outright when
their level is 0. `OSS_PERF` reports lights per frame beside the other work counters. The
passes use only what WebGL2 offers (instancing, the vertex index, a `dst`-colour blend; no
storage buffers), so the browser build draws the same thing.
