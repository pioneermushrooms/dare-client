//! What lighting needs from the game's art: which atlas sheets give light, their
//! emissive masks, and the zone's `lighting.ini`. The light model and its passes
//! are in [`crate::gfx::lighting`]; the format is documented in
//! `docs/lighting.md`.

use std::collections::HashMap;

use oss_assets::{AssetDirs, Image};

use super::art::{Art, SHIP_WEAPONS};
use crate::gfx::lighting::{Kind, Look, Sheet};
use crate::gfx::{AtlasBuilder, Region, Renderer, TextureId};

/// The name a zone gives the file that sets its look, in any of its `.lvz` files.
pub const LOOK_FILE: &str = "lighting.ini";

/// What an emissive mask's name ends with: `bombs.emissive.bm2` is the mask for
/// `bombs`.
pub const EMISSIVE_SUFFIX: &str = ".emissive";

/// The sides tried for the emissive atlas, smallest first. Each mask is the size
/// of its sheet; WebGL2 guarantees 2048.
const EMISSIVE_ATLAS: [u32; 2] = [1024, 2048];

/// Every sheet in the atlas by name, with the light its sprites give.
pub fn sheets(art: &Art) -> Vec<(String, Region, Option<Kind>)> {
    let named: [(&str, Region, Option<Kind>); 34] = [
        // Tiles first: most of a frame's quads are tiles, and the lookup stops at
        // the first sheet that holds the quad.
        ("tiles", art.tiles, None),
        ("ships", art.ships, Some(Kind::Ships)),
        ("bullets", art.bullets, Some(Kind::Bullets)),
        ("bombs", art.bombs, Some(Kind::Bombs)),
        ("mines", art.mines, Some(Kind::Mines)),
        ("shrapnel", art.shrapnel, Some(Kind::Shrapnel)),
        ("explode0", art.explode0, Some(Kind::Explode0)),
        ("explode1", art.explode1, Some(Kind::Explode1)),
        ("explode2", art.explode2, Some(Kind::Explode2)),
        ("empburst", art.empburst, Some(Kind::Empburst)),
        ("warp", art.warp, Some(Kind::Warp)),
        ("exhaust", art.exhaust, Some(Kind::Exhaust)),
        ("rocket", art.rocket, Some(Kind::Rocket)),
        ("warppnt", art.warppnt, Some(Kind::Warppnt)),
        ("repel", art.repel, Some(Kind::Repel)),
        ("powerb", art.powerb, Some(Kind::Powerb)),
        ("wall", art.wall, None),
        ("over1", art.over1, None),
        ("over2", art.over2, None),
        ("over3", art.over3, None),
        ("over4", art.over4, None),
        ("over5", art.over5, None),
        ("goal", art.goal, None),
        ("flag", art.flag, None),
        ("prizes", art.prizes, None),
        ("shield", art.shield, None),
        ("super", art.superpower, None),
        // HUD sheets: listed so a mask is never matched to them, and they never
        // give light (the HUD is drawn after the world anyway).
        ("colors", art.colors, None),
        ("hlthbar", art.hlthbar, None),
        ("gradient", art.gradient, None),
        ("engyfont", art.engyfont, None),
        ("tallfont", art.tallfont, None),
        ("icons", art.icons, None),
        ("icondoor", art.icondoor, None),
    ];
    let mut out: Vec<(String, Region, Option<Kind>)> = named
        .into_iter()
        .map(|(n, r, k)| (n.to_string(), r, k))
        .collect();
    for (k, sheet) in art.ship_sheets.iter().enumerate() {
        if let Some((r, _)) = sheet {
            out.push((format!("ship{}", k + 1), *r, Some(Kind::Ships)));
        }
    }
    for (k, weapons) in art.ship_weapons.iter().enumerate() {
        for (w, r) in weapons.iter().enumerate() {
            if let Some(r) = r {
                let kind = Kind::from_name(SHIP_WEAPONS[w]);
                out.push((format!("{}@{}", SHIP_WEAPONS[w], k + 1), *r, kind));
            }
        }
    }
    out.retain(|(_, r, _)| r.w > 0 && r.h > 0);
    out
}

/// A freshly built atlas: its texture, what is where in it, and its pixels.
pub struct Atlas<'a> {
    pub texture: TextureId,
    pub art: &'a Art,
    /// Side, in pixels.
    pub size: u32,
    /// RGBA, `size` on a side.
    pub pixels: &'a [u8],
}

/// Tells the renderer's lighting about a freshly built atlas: its sheets, the
/// emissive masks found for them (the zone's, from `overrides`, before the asset
/// folders'), and the zone's look from `look_file`, the bytes of its
/// `lighting.ini` if it sent one.
pub fn apply(
    r: &mut Renderer,
    atlas: Atlas<'_>,
    dirs: &AssetDirs,
    overrides: &HashMap<String, Image>,
    look_file: Option<&[u8]>,
) {
    let named = sheets(atlas.art);
    let masks: Vec<Option<Image>> = named
        .iter()
        .map(|(name, region, _)| {
            let key = format!("{name}{EMISSIVE_SUFFIX}");
            let img = match overrides.get(&key) {
                Some(img) => Some(img.clone()),
                // A pilot's own weapon sheets have no mask of their own.
                None if name.contains('@') => None,
                None => dirs.load_graphic(&key).ok().map(|mut img| {
                    img.key_black_transparent();
                    img
                }),
            }?;
            if (img.width, img.height) != (region.w, region.h) {
                log::warn!(
                    "{key} is {}x{}, but {name} is {}x{}; ignored",
                    img.width,
                    img.height,
                    region.w,
                    region.h
                );
                return None;
            }
            Some(img)
        })
        .collect();
    let (emissive, placed) = pack(&masks);
    let sheets = named
        .into_iter()
        .zip(placed)
        .map(|((_, region, kind), emissive)| Sheet {
            region,
            kind,
            emissive,
        })
        .collect();
    r.set_light_sheets(atlas.texture, atlas.size, atlas.pixels, sheets, emissive);

    let look = match look_file {
        Some(bytes) => {
            let (look, warnings) = Look::parse(&String::from_utf8_lossy(bytes));
            for w in warnings {
                log::warn!("{LOOK_FILE}: {w}");
            }
            log::info!("the zone sets its lighting: {look:?}");
            look
        }
        None => Look::default(),
    };
    r.lighting().set_look(look);
}

/// Packs the masks into one atlas: its side and pixels, and where each mask went.
/// No masks, or masks that do not fit, give no atlas.
/// The emissive atlas (side and pixels), if any, and where each mask went in it.
type Packed = (Option<(u32, Vec<u8>)>, Vec<Option<Region>>);

fn pack(masks: &[Option<Image>]) -> Packed {
    let none = || vec![None; masks.len()];
    if masks.iter().all(Option::is_none) {
        return (None, none());
    }
    for side in EMISSIVE_ATLAS {
        let mut atlas = AtlasBuilder::new(side);
        let placed: Option<Vec<Option<Region>>> = masks
            .iter()
            .map(|m| match m {
                Some(img) => atlas.add(img).map(Some),
                None => Some(None),
            })
            .collect();
        if let Some(placed) = placed {
            return (Some((side, atlas.into_pixels())), placed);
        }
    }
    log::warn!("emissive masks don't fit in one atlas; drawn without them");
    (None, none())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_light_kind_has_its_sheet() {
        let art = Art {
            tiles: Region {
                x: 0,
                y: 0,
                w: 16,
                h: 16,
            },
            ..Art::default()
        };
        // Empty sheets are left out, so a missing optional sheet costs nothing.
        assert_eq!(sheets(&art).len(), 1);
        let names: Vec<String> = sheets(&Art {
            ships: Region {
                x: 0,
                y: 0,
                w: 1,
                h: 1,
            },
            ..art
        })
        .into_iter()
        .map(|(n, _, _)| n)
        .collect();
        assert_eq!(names, ["tiles", "ships"]);
        for kind in Kind::ALL {
            assert!(
                [
                    "bullets", "shrapnel", "bombs", "mines", "explode0", "explode1", "explode2",
                    "empburst", "warp", "exhaust", "rocket", "ships", "warppnt", "repel", "powerb"
                ]
                .contains(&kind.name()),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn masks_are_packed_and_missing_ones_stay_missing() {
        let img = Image::filled(4, 2, [255, 0, 0, 255]).unwrap();
        let (atlas, placed) = pack(&[None, Some(img), None]);
        let (side, px) = atlas.expect("one mask makes an atlas");
        assert_eq!(side, 1024);
        assert_eq!(px.len(), (side * side * 4) as usize);
        assert_eq!(placed[0], None);
        assert_eq!(
            placed[1],
            Some(Region {
                x: 0,
                y: 0,
                w: 4,
                h: 2
            })
        );
        assert_eq!(pack(&[None, None]).0, None);
    }
}
