//! Looks: a theme, an image effect and a panel material chosen together, so
//! one press gives a coherent finish. The wallpaper itself is never part of
//! a look; it stays whatever the person picked.
use crate::shell_appearance::{Effect, Finish, Preferences, hue_chroma};
use rndr_core::Color;
use rndr_ui::{Appearance, Contrast, UiTheme};
use std::borrow::Cow;

#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub label: &'static str,
    pub blurb: &'static str,
    pub theme: Cow<'static, str>,
    pub effect: Effect,
    pub finish: Finish,
    pub strength: u8,
    pub fade: u8,
}

impl Look {
    /// Whether the app draws this look now. The sliders are left out, so a
    /// look stays chosen while its strength or fade is tuned.
    pub fn is(&self, theme: &str, prefs: &Preferences) -> bool {
        self.theme == theme && self.effect == prefs.effect && self.finish == prefs.finish
    }

    /// The preferences this look draws with, keeping `prefs`' wallpaper.
    pub fn prefs(&self, prefs: &Preferences) -> Preferences {
        Preferences {
            effect: self.effect,
            finish: self.finish,
            strength: self.strength,
            fade: self.fade,
            ..prefs.clone()
        }
    }
}

pub const LOOKS: [Look; 6] = [
    Look {
        label: "Studio",
        blurb: "Opaque panels, the image as it is",
        theme: Cow::Borrowed("medousa"),
        effect: Effect::Original,
        finish: Finish::Solid,
        strength: 55,
        fade: 35,
    },
    Look {
        label: "Mist",
        blurb: "Soft frost over a tinted image",
        theme: Cow::Borrowed("cupertino"),
        effect: Effect::Tint,
        finish: Finish::Frosted,
        strength: 60,
        fade: 40,
    },
    Look {
        label: "Night glass",
        blurb: "Clear glass, the image untouched",
        theme: Cow::Borrowed("tokyo-night"),
        effect: Effect::Original,
        finish: Finish::Glass,
        strength: 70,
        fade: 25,
    },
    Look {
        label: "Arcade",
        blurb: "Scanlines with a phosphor glow",
        theme: Cow::Borrowed("dracula"),
        effect: Effect::Crt,
        finish: Finish::Glass,
        strength: 55,
        fade: 30,
    },
    Look {
        label: "Print",
        blurb: "A dot screen on warm paper",
        theme: Cow::Borrowed("ember"),
        effect: Effect::Halftone,
        finish: Finish::Frosted,
        strength: 50,
        fade: 45,
    },
    Look {
        label: "Ink",
        blurb: "Two inks, one accent",
        theme: Cow::Borrowed("mark-ink-black"),
        effect: Effect::Duotone,
        finish: Finish::Glass,
        strength: 60,
        fade: 30,
    },
];

/// The look that follows the wallpaper: the catalog theme whose accent sits
/// closest to the image's colour, with the image tinted to it under frost.
/// A grey image takes Monochrome.
pub fn from_wallpaper(hue: Option<Color>) -> Look {
    Look {
        label: "Match wallpaper",
        blurb: "Follows your image's colour",
        theme: Cow::Owned(nearest_theme(hue)),
        effect: Effect::Tint,
        finish: Finish::Frosted,
        strength: 55,
        fade: 35,
    }
}

/// The catalog theme whose dark accent is nearest `hue` around the colour
/// wheel; themes with a near-grey accent only match a grey image.
pub fn nearest_theme(hue: Option<Color>) -> String {
    const GREY: &str = "mark-monochrome";
    let Some(hue) = hue else {
        return GREY.into();
    };
    let (want, _) = hue_chroma(hue);
    let mut best: Option<(String, f32)> = None;
    for swatch in crate::theme::swatches() {
        let (h, chroma) = hue_chroma(swatch.dark[2]);
        if chroma < 0.25 {
            continue;
        }
        let gap = (h - want).rem_euclid(std::f32::consts::TAU);
        let gap = gap.min(std::f32::consts::TAU - gap);
        if best.as_ref().is_none_or(|(_, g)| gap < *g) {
            best = Some((swatch.id, gap));
        }
    }
    best.map_or_else(|| GREY.into(), |(id, _)| id)
}

/// `id`'s palette as the app would draw it now.
pub fn theme(id: &str, appearance: Appearance, contrast: Contrast) -> UiTheme {
    UiTheme {
        appearance,
        contrast,
        palette: crate::theme::resolve(id).palette,
        ..UiTheme::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_look_names_a_catalog_theme() {
        let ids: Vec<String> = crate::theme::swatches().into_iter().map(|s| s.id).collect();
        for look in &LOOKS {
            assert!(ids.iter().any(|id| *id == look.theme), "{}", look.label);
        }
        let labels: std::collections::HashSet<_> = LOOKS.iter().map(|l| l.label).collect();
        assert_eq!(labels.len(), LOOKS.len());
    }

    #[test]
    fn a_look_is_chosen_until_its_parts_change_and_ignores_sliders() {
        let look = &LOOKS[3];
        let mut prefs = look.prefs(&Preferences::default());
        assert!(look.is(&look.theme, &prefs));
        prefs.strength = 10;
        prefs.fade = 90;
        assert!(look.is(&look.theme, &prefs));
        prefs.effect = Effect::Original;
        assert!(!look.is(&look.theme, &prefs));
        assert!(!LOOKS[3].is("medousa", &look.prefs(&Preferences::default())));
    }

    #[test]
    fn the_wallpaper_look_picks_the_theme_nearest_its_colour() {
        let accent = |id: &str| {
            crate::theme::swatches()
                .into_iter()
                .find(|s| s.id == id)
                .unwrap()
                .dark[2]
        };
        // Each theme's own accent leads back to a theme with that hue.
        for id in ["ember", "mark-jade", "mark-ocean-blue", "dracula"] {
            let picked = nearest_theme(Some(accent(id)));
            let (a, _) = hue_chroma(accent(id));
            let (b, _) = hue_chroma(accent(&picked));
            let gap = (a - b).rem_euclid(std::f32::consts::TAU);
            assert!(
                gap.min(std::f32::consts::TAU - gap) < 0.01,
                "{id} → {picked}"
            );
        }
        assert_eq!(nearest_theme(None), "mark-monochrome");
        assert_eq!(from_wallpaper(None).effect, Effect::Tint);
    }
}
