//! Device-local wallpaper and shell materials. Image decoding happens off
//! the UI thread; the shell and the settings preview share one texture.
use image::ImageDecoder;
use rndr_core::*;
use rndr_ui::{
    Contrast, SurfaceAppearance, Token, Transparency, UiColor, UiId, UiStyle, UiTheme,
    inputs::{Slider, SliderChange, SliderProps},
};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::{Mutex, mpsc},
};

const TEXTURE: u64 = 0x5741_4c4c_5041_5045;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Effect {
    #[default]
    Original,
    Duotone,
    Crt,
    Dither,
    Halftone,
    Pixelate,
    Grayscale,
}
impl Effect {
    pub const ALL: [Self; 7] = [
        Self::Original,
        Self::Duotone,
        Self::Crt,
        Self::Dither,
        Self::Halftone,
        Self::Pixelate,
        Self::Grayscale,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Original => "Original",
            Self::Duotone => "Theme duotone",
            Self::Crt => "CRT",
            Self::Dither => "Dither",
            Self::Halftone => "Halftone",
            Self::Pixelate => "Pixelate",
            Self::Grayscale => "Grayscale",
        }
    }
    fn filters(self, theme: &UiTheme) -> Vec<Filter> {
        match self {
            Self::Original => vec![],
            Self::Duotone => vec![Filter::Duotone {
                shadow: theme.color(Token::Content),
                highlight: theme.color(Token::Accent),
            }],
            Self::Crt => vec![Filter::chromatic_aberration(1.5), Filter::scanlines(3.)],
            Self::Dither => vec![Filter::dither(5)],
            Self::Halftone => vec![Filter::halftone(5.)],
            Self::Pixelate => vec![Filter::pixelate(6.)],
            Self::Grayscale => vec![Filter::grayscale()],
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Finish {
    #[default]
    Solid,
    Frosted,
    Glass,
}
impl Finish {
    pub fn label(self) -> &'static str {
        match self {
            Self::Solid => "Solid",
            Self::Frosted => "Frosted",
            Self::Glass => "Glass",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub wallpaper: Option<PathBuf>,
    pub effect: Effect,
    pub finish: Finish,
    pub fade: u8,
    pub strength: u8,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            wallpaper: None,
            effect: Effect::Original,
            finish: Finish::Solid,
            fade: 35,
            strength: 55,
        }
    }
}
struct Picture {
    path: PathBuf,
    pixels: image::RgbaImage,
}
type Load = Result<Option<Picture>, String>;
#[derive(Default)]
pub struct Appearance {
    pub prefs: Preferences,
    file: Option<PathBuf>,
    pending: Option<Mutex<mpsc::Receiver<Load>>>,
    size: Option<(u32, u32)>,
    generation: u64,
    pub notice: String,
    dirty: bool,
}
impl Appearance {
    pub fn loading(&self) -> bool {
        self.pending.is_some()
    }
}
pub fn install(w: &mut World, dir: &Path) {
    let file = dir.join("native-shell-appearance.json");
    let mut state = Appearance::default();
    match std::fs::read(&file) {
        Ok(raw) => match serde_json::from_slice(&raw) {
            Ok(prefs) => state.prefs = prefs,
            Err(e) => state.notice = format!("Could not read appearance settings: {e}"),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => state.notice = format!("Could not read appearance settings: {e}"),
    }
    state.prefs.fade = state.prefs.fade.min(100);
    state.prefs.strength = state.prefs.strength.min(100);
    state.file = Some(file);
    let path = state.prefs.wallpaper.clone();
    w.insert_resource(state);
    if let Some(path) = path {
        load(w, Some(path));
    }
}
fn save(path: &Path, prefs: &Preferences) -> Result<(), String> {
    let parent = path.parent().ok_or("Invalid settings path")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec(prefs).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    std::fs::rename(tmp, path).map_err(|e| e.to_string())
}

fn decode(path: PathBuf) -> Result<Picture, String> {
    let mut reader = image::ImageReader::open(&path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    limits
        .reserve(decoder.total_bytes())
        .map_err(|e| e.to_string())?;
    let orientation = decoder.orientation().map_err(|e| e.to_string())?;
    let mut image = image::DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    image.apply_orientation(orientation);
    let pixels = if image.width().max(image.height()) > 3072 {
        image.thumbnail(3072, 3072)
    } else {
        image
    }
    .into_rgba8();
    Ok(Picture { path, pixels })
}
fn load(w: &mut World, path: Option<PathBuf>) {
    let wake = frame_wake(w);
    let state = w.resource_mut::<Appearance>().unwrap();
    if state.loading() {
        return;
    }
    let (tx, rx) = mpsc::channel();
    state.pending = Some(Mutex::new(rx));
    state.notice.clear();
    std::thread::spawn(move || {
        let path = path.or_else(|| {
            rfd::FileDialog::new()
                .set_title("Choose wallpaper")
                .add_filter("Images", &["png", "jpg", "jpeg", "webp", "gif"])
                .pick_file()
        });
        let _ = tx.send(path.map(decode).transpose());
        wake.wake();
    });
}

#[derive(Clone, Copy, Debug)]
pub enum Edit {
    Choose,
    Remove,
    Effect(Effect),
    Finish(Finish),
}
pub fn edit(w: &mut World, edit: Edit) {
    if matches!(edit, Edit::Choose) {
        load(w, None);
        return;
    }
    let state = w.resource_mut::<Appearance>().unwrap();
    match edit {
        Edit::Remove => {
            state.prefs.wallpaper = None;
            state.size = None;
            state.pending = None;
        }
        Edit::Effect(value) => state.prefs.effect = value,
        Edit::Finish(value) => state.prefs.finish = value,
        Edit::Choose => unreachable!(),
    }
    state.dirty = true;
    if matches!(edit, Edit::Remove) {
        state.notice.clear();
    }
}

#[derive(Clone, Copy)]
pub enum Adjustment {
    Fade,
    Strength,
}
impl Component for Adjustment {}
fn slider_name(kind: Adjustment, finish: Finish) -> &'static str {
    match kind {
        Adjustment::Fade => "Wallpaper fade",
        Adjustment::Strength if finish == Finish::Frosted => "Blur",
        Adjustment::Strength => "Glass strength",
    }
}
pub fn slider(w: &mut World, parent: Entity, kind: Adjustment) {
    let prefs = &w.resource::<Appearance>().unwrap().prefs;
    let value = match kind {
        Adjustment::Fade => prefs.fade,
        Adjustment::Strength => prefs.strength,
    };
    let props = SliderProps::new(slider_name(kind, prefs.finish));
    let id = UiId(match kind {
        Adjustment::Fade => 0x5741_1001,
        Adjustment::Strength => 0x5741_1002,
    });
    let h = Slider::mount(w, parent, id, props, value.into()).expect("valid appearance slider");
    w.get_mut::<Layout>(h.root).unwrap().width = Size::Fill;
    w.insert(h.root, kind);
}

/// Accept slider requests without rebuilding the settings tree mid-drag.
pub fn update(w: &mut World) -> bool {
    let mut redraw = false;
    for change in events::<SliderChange>(w).to_vec() {
        let Some(kind) = w.get::<Adjustment>(change.control).copied() else {
            continue;
        };
        let parent = w.get::<Parent>(change.control).unwrap().entity;
        let state = w.resource_mut::<Appearance>().unwrap();
        let value = change.value.round().clamp(0., 100.) as u8;
        match kind {
            Adjustment::Fade => state.prefs.fade = value,
            Adjustment::Strength => state.prefs.strength = value,
        }
        state.dirty = true;
        slider(w, parent, kind);
    }
    let result = w
        .resource::<Appearance>()
        .and_then(|s| s.pending.as_ref())
        .and_then(|rx| match rx.lock().unwrap().try_recv() {
            Ok(value) => Some(value),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err("Image loader stopped".into())),
        });
    if let Some(result) = result {
        w.resource_mut::<Appearance>().unwrap().pending = None;
        redraw = true;
        match result {
            Ok(Some(image)) => {
                let (width, height) = image.pixels.dimensions();
                // The renderer caches uploaded pixels by texture identity.
                let state = w.resource_mut::<Appearance>().unwrap();
                state.generation += 1;
                let texture = TEXTURE + state.generation;
                rndr_render::load_rgba(w, texture, width, height, image.pixels.into_raw())
                    .expect("decoded RGBA size");
                let state = w.resource_mut::<Appearance>().unwrap();
                state.size = Some((width, height));
                state.dirty |= state.prefs.wallpaper.as_ref() != Some(&image.path);
                state.prefs.wallpaper = Some(image.path);
            }
            Ok(None) => {}
            Err(e) => {
                w.resource_mut::<Appearance>().unwrap().notice =
                    format!("Could not load wallpaper: {e}")
            }
        }
    }
    let dragging = w.resource::<Input>().is_some_and(|i| i.pointer.down);
    let state = w.resource_mut::<Appearance>().unwrap();
    if state.dirty && !dragging {
        state.dirty = false;
        if let Some(file) = &state.file
            && let Err(e) = save(file, &state.prefs)
        {
            state.notice = format!("Could not save appearance: {e}");
            redraw = true;
        }
    }
    redraw
}

pub(crate) struct ContentPanel;
impl Component for ContentPanel {}

struct Artwork;
impl Component for Artwork {}
pub fn art(w: &mut World, parent: Entity, preview: bool) {
    let radius = w
        .get::<Radius>(parent)
        .map_or(if preview { 8. } else { 0. }, |r| r.0);
    let e = w.spawn((
        Artwork,
        ImageView::new(TEXTURE).with_radius(radius),
        IgnorePointer,
        Hidden,
        Layout {
            width: Size::Fill,
            height: if preview { Size::Px(124.) } else { Size::Fill },
            ..Layout::column()
        },
    ));
    if !preview {
        w.insert(e, Absolute::fill(0.));
    }
    set_parent(w, e, parent);
}
fn cover(size: (u32, u32), rect: Rect) -> [f32; 4] {
    let ratio = (rect.w.max(1.) / rect.h.max(1.)) / (size.0 as f32 / size.1 as f32);
    let dx = (1. - ratio.min(1.)) * 0.5;
    let dy = (1. - ratio.recip().min(1.)) * 0.5;
    [dx, dy, 1. - dx, 1. - dy]
}
/// How every surface role draws under the current look. One place decides
/// the material for the whole app, so the shell, the planes on it, the insets
/// on those (composer, bubbles, code, terminal) and chrome floating above all
/// agree, and each tier stays a little denser than the one beneath it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Recipes {
    /// Navigation behind the rail and sidebars.
    pub shell: Finish,
    /// Reading planes and split panes. Solid without a wallpaper to show.
    pub content: Finish,
    /// `0..=1` from the strength slider.
    pub strength: f32,
    /// Fill alpha of insets resting on content; 1 is opaque.
    pub inset: f32,
    /// Toolbars and chrome floating over content.
    pub floating: Finish,
}

impl Recipes {
    pub(crate) fn resolve(prefs: &Preferences, wallpaper: bool, solid_only: bool) -> Self {
        let finish = if solid_only {
            Finish::Solid
        } else {
            prefs.finish
        };
        let content = if wallpaper { finish } else { Finish::Solid };
        let strength = f32::from(prefs.strength) / 100.;
        let inset = match content {
            Finish::Solid => 1.,
            // Denser than the plane under it at every strength.
            _ => 0.55 + 0.35 * plane_alpha(content, strength),
        };
        Self {
            shell: finish,
            content,
            strength,
            inset,
            floating: finish,
        }
    }
}

/// Fill alpha of a shell plane under `finish`.
fn plane_alpha(finish: Finish, strength: f32) -> f32 {
    match finish {
        Finish::Solid => 1.,
        Finish::Frosted => 0.68,
        Finish::Glass => 0.72 - 0.34 * strength,
    }
}

/// Marks a surface that floats over content (canvas toolbars and the like);
/// it takes the look's floating material.
pub(crate) struct FloatingSurface;
impl Component for FloatingSurface {}

pub fn paint(w: &mut World, main: Entity, nav: Entity, tint: Color) {
    let state = w.resource::<Appearance>().unwrap();
    let theme = w.resource::<UiTheme>().unwrap();
    let reduced = w.resource::<Transparency>() == Some(&Transparency::Reduced);
    let solid_only = theme.contrast == Contrast::High || reduced;
    let fade = f32::from(state.prefs.fade) / 100.;
    let texture = TEXTURE + state.generation;
    let size = state.size.filter(|_| theme.contrast != Contrast::High);
    let recipes = Recipes::resolve(&state.prefs, size.is_some(), solid_only);
    let filters = size
        .map(|_| state.prefs.effect.filters(theme))
        .unwrap_or_default();
    let base = theme.color(Token::Content);
    apply_finish(w, nav, recipes.shell, recipes.strength, tint);
    apply_finish(w, main, recipes.content, recipes.strength, base);
    for pane in w.entities_with::<ContentPanel>() {
        apply_finish(w, pane, recipes.content, recipes.strength, base);
    }
    apply_insets(w, recipes.inset);
    paint_terminals(w, recipes.inset);
    for e in w.entities_with::<FloatingSurface>() {
        apply_floating(w, e, recipes.floating, recipes.strength);
    }
    for e in w.entities_with::<Artwork>() {
        if let Some(size) = size {
            if w.has::<Hidden>(e) {
                w.remove::<Hidden>(e);
                frame_wake(w).wake();
            }
            w.get_mut::<ImageView>(e).unwrap().image = texture;
            if let Some(rect) = w.get::<Rect>(e).copied() {
                w.get_mut::<ImageView>(e).unwrap().uv = cover(size, rect);
            }
            w.insert(e, Opacity(1. - fade));
            if filters.is_empty() {
                w.remove::<Filters>(e);
            } else if w.get::<Filters>(e).is_none_or(|f| f.0 != filters) {
                w.insert(e, Filters(filters.clone()));
            }
        } else if !w.has::<Hidden>(e) {
            w.insert(e, Hidden);
        }
    }
}

fn set_background(w: &mut World, e: Entity, color: UiColor) {
    let style = w.get_mut::<UiStyle>(e).unwrap();
    if style.background != Some(color) {
        style.background = Some(color);
    }
}

fn apply_finish(w: &mut World, panel: Entity, finish: Finish, strength: f32, tint: Color) {
    let alpha = plane_alpha(finish, strength);
    set_background(w, panel, UiColor::Explicit(tint.with_alpha(alpha * tint.a)));
    match finish {
        Finish::Solid => {
            w.remove::<Material>(panel);
            w.remove::<BackdropBlur>(panel);
        }
        Finish::Frosted => {
            w.remove::<Material>(panel);
            if w.get::<BackdropBlur>(panel).map(|b| b.0) != Some(24. * strength) {
                w.insert(panel, BackdropBlur(24. * strength));
            }
        }
        Finish::Glass => {
            w.remove::<BackdropBlur>(panel);
            let material = Material::glass()
                .bevel(6.)
                .roughness(0.15)
                .presence(strength);
            if w.get::<Material>(panel) != Some(&material) {
                w.insert(panel, material);
            }
        }
    }
}

/// Insets (the composer, user bubbles, code cards, chips, landing tiles) all
/// read the theme's Raised fill, so the look sets that token's alpha once
/// instead of every surface carrying its own material. Changing the theme
/// re-runs the appearance bridge, which restyles them on the next frame.
fn apply_insets(w: &mut World, alpha: f32) {
    let Some(theme) = w.resource::<UiTheme>() else {
        return;
    };
    let stale = [rndr_ui::Appearance::Dark, rndr_ui::Appearance::Light]
        .into_iter()
        .any(|a| (theme.palette.color(a, Token::Raised).a - alpha).abs() > 0.001);
    if !stale {
        return;
    }
    let theme = w.resource_mut::<UiTheme>().unwrap();
    for a in [rndr_ui::Appearance::Dark, rndr_ui::Appearance::Light] {
        let color = theme.palette.color(a, Token::Raised).with_alpha(alpha);
        theme.palette.set(a, Token::Raised, color);
    }
}

/// The terminal's ink is light in every appearance, so its plane is the
/// active theme's dark canvas: tinted like the rest of the app, and as
/// translucent as any other inset under the look.
pub(crate) fn terminal_fill(theme: &UiTheme, alpha: f32) -> Color {
    if theme.contrast == Contrast::High {
        return rndr_core::tokens::MONO_SURFACE;
    }
    theme
        .palette
        .color(rndr_ui::Appearance::Dark, Token::Canvas)
        .with_alpha(alpha)
}

fn paint_terminals(w: &mut World, alpha: f32) {
    let fill = terminal_fill(w.resource::<UiTheme>().unwrap(), alpha);
    for e in w.entities_with::<rndr_term::Terminal>() {
        if w.get::<Color>(e) != Some(&fill) {
            w.insert(e, fill);
        }
    }
}

/// Floating chrome is clear glass: frosted scatters what is behind it, glass
/// lenses it. RNDR falls back to the overlay fill for high contrast and
/// reduced transparency, and quiet controls rest clear on it.
fn apply_floating(w: &mut World, e: Entity, finish: Finish, strength: f32) {
    let appearance = match finish {
        Finish::Solid => SurfaceAppearance::Solid(Token::Overlay.into()),
        Finish::Frosted | Finish::Glass => {
            let roughness = if finish == Finish::Frosted { 0.85 } else { 0.2 };
            SurfaceAppearance::glass(
                Material::glass()
                    .bevel(8.)
                    .roughness(roughness)
                    .presence(0.6 + 0.4 * strength),
                Token::Overlay,
            )
        }
    };
    if w.get::<SurfaceAppearance>(e) != Some(&appearance) {
        w.insert(e, appearance);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::surfaces::{SurfaceId, select};
    fn wait_load(app: &mut App) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while app.world().resource::<Appearance>().unwrap().loading() {
            app.update();
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        app.update();
    }
    fn artwork(dir: &Path) -> PathBuf {
        let path = dir.join("wallpaper.png");
        image::RgbImage::from_fn(800, 400, |x, y| {
            image::Rgb(if (x / 20 + y / 20) % 2 == 0 {
                [215, 100, 62]
            } else {
                [30, 105, 190]
            })
        })
        .save(&path)
        .unwrap();
        path
    }
    pub(crate) fn load_test_wallpaper(app: &mut App, dir: &Path) {
        install(app.world_mut(), dir);
        load(app.world_mut(), Some(artwork(dir)));
        wait_load(app);
    }

    #[test]
    fn replacement_failure_removal_and_restart_preserve_appearance() {
        let dir = tempfile::tempdir().unwrap();
        let path = artwork(dir.path());
        let mut app = crate::ui::app();
        install(app.world_mut(), dir.path());
        load(app.world_mut(), Some(path.clone()));
        wait_load(&mut app);
        edit(app.world_mut(), Edit::Finish(Finish::Glass));
        edit(app.world_mut(), Edit::Effect(Effect::Crt));
        app.update();
        load(app.world_mut(), Some(dir.path().join("missing")));
        wait_load(&mut app);
        let state = app.world().resource::<Appearance>().unwrap();
        assert_eq!(state.size, Some((800, 400)));
        assert_eq!(state.prefs.wallpaper.as_ref(), Some(&path));
        assert!(!state.notice.is_empty());
        let generation = state.generation;
        load(app.world_mut(), Some(path));
        wait_load(&mut app);
        assert_ne!(
            app.world().resource::<Appearance>().unwrap().generation,
            generation
        );
        let mut reopened = crate::ui::app();
        install(reopened.world_mut(), dir.path());
        wait_load(&mut reopened);
        let state = reopened.world().resource::<Appearance>().unwrap();
        assert_eq!(state.prefs.finish, Finish::Glass);
        assert_eq!(state.prefs.effect, Effect::Crt);
        assert_eq!(state.size, Some((800, 400)));
        edit(reopened.world_mut(), Edit::Remove);
        reopened.update();
        let data = std::fs::read(dir.path().join("native-shell-appearance.json")).unwrap();
        let prefs: Preferences = serde_json::from_slice(&data).unwrap();
        assert!(prefs.wallpaper.is_none());
        assert_eq!(prefs.finish, Finish::Glass);
    }
    #[test]
    fn every_tier_is_denser_than_the_one_beneath_it() {
        for finish in [Finish::Solid, Finish::Frosted, Finish::Glass] {
            for strength in [0, 55, 100] {
                let prefs = Preferences {
                    finish,
                    strength,
                    ..Preferences::default()
                };
                let r = Recipes::resolve(&prefs, true, false);
                let plane = plane_alpha(r.content, r.strength);
                assert!(r.inset > plane || r.inset == 1., "{finish:?} {strength}");
                assert!(r.inset <= 1.);
                assert_eq!(r.floating, finish);
                // Nothing behind content to show: content and insets stay solid.
                let bare = Recipes::resolve(&prefs, false, false);
                assert_eq!((bare.content, bare.inset), (Finish::Solid, 1.));
                assert_eq!(bare.shell, finish);
                // High contrast and reduced transparency are solid throughout.
                let solid = Recipes::resolve(&prefs, true, true);
                assert_eq!(
                    (solid.shell, solid.content, solid.inset, solid.floating),
                    (Finish::Solid, Finish::Solid, 1., Finish::Solid)
                );
            }
        }
    }

    #[test]
    fn terminal_ink_reads_on_every_themes_tinted_plane() {
        let lum = |c: Color| {
            let l = |v: f32| {
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            l(c.r) * 0.2126 + l(c.g) * 0.7152 + l(c.b) * 0.0722
        };
        for swatch in crate::theme::swatches() {
            let theme = UiTheme {
                palette: crate::theme::resolve(&swatch.id).palette,
                ..UiTheme::default()
            };
            let fill = terminal_fill(&theme, 1.);
            let ink = rndr_core::tokens::MONO_TEXT;
            let ratio = (lum(ink) + 0.05) / (lum(fill) + 0.05);
            assert!(ratio >= 7., "{} terminal {ratio:.2}", swatch.id);
            assert_eq!(terminal_fill(&theme, 0.7).a, 0.7);
        }
        let high = UiTheme {
            contrast: Contrast::High,
            ..UiTheme::default()
        };
        assert_eq!(terminal_fill(&high, 0.5), rndr_core::tokens::MONO_SURFACE);
    }

    #[test]
    fn insets_and_terminals_follow_the_look_and_return_to_solid() {
        let mut app = crate::ui::app();
        app.update();
        let w = app.world_mut();
        let terminal = w.spawn((rndr_term::Terminal { id: 0 },));
        let raised = |w: &World| {
            let p = &w.resource::<UiTheme>().unwrap().palette;
            [rndr_ui::Appearance::Dark, rndr_ui::Appearance::Light]
                .map(|a| p.color(a, Token::Raised).a)
        };
        apply_insets(w, 0.75);
        paint_terminals(w, 0.75);
        assert_eq!(raised(w), [0.75, 0.75]);
        assert_eq!(w.get::<Color>(terminal).unwrap().a, 0.75);
        apply_insets(w, 1.);
        paint_terminals(w, 1.);
        assert_eq!(raised(w), [1., 1.]);
        let theme = w.resource::<UiTheme>().unwrap().clone();
        assert_eq!(w.get::<Color>(terminal), Some(&terminal_fill(&theme, 1.)));
    }

    #[test]
    #[ignore = "GPU wallpaper and material acceptance"]
    fn workspace_wallpaper_visual_acceptance() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = crate::ui::app();
        app.update();
        select(app.world_mut(), SurfaceId::Workspace);
        load_test_wallpaper(&mut app, dir.path());
        for (effect, finish, name) in [
            (Effect::Original, Finish::Solid, "wallpaper-original"),
            (Effect::Original, Finish::Frosted, "wallpaper-frosted"),
            (Effect::Original, Finish::Glass, "wallpaper-glass"),
            (Effect::Crt, Finish::Glass, "wallpaper-crt-glass"),
            (Effect::Duotone, Finish::Frosted, "wallpaper-duotone"),
        ] {
            edit(app.world_mut(), Edit::Finish(finish));
            edit(app.world_mut(), Edit::Effect(effect));
            crate::ui::visual_tests::render_dark(&mut app, name);
        }
        select(app.world_mut(), SurfaceId::Chat);
        edit(app.world_mut(), Edit::Effect(Effect::Original));
        for (finish, name) in [
            (Finish::Solid, "wallpaper-chat-solid"),
            (Finish::Glass, "wallpaper-chat-glass"),
            (Finish::Frosted, "wallpaper-chat-frosted"),
        ] {
            edit(app.world_mut(), Edit::Finish(finish));
            crate::ui::visual_tests::render_dark(&mut app, name);
        }
        let read = |name: &str| {
            image::open(format!("verification/{name}.png"))
                .unwrap()
                .to_rgb8()
        };
        let original = read("wallpaper-original");
        let duotone = read("wallpaper-duotone");
        let frosted = read("wallpaper-frosted");
        let solid = read("wallpaper-chat-solid");
        for (name, workspace_name) in [
            ("wallpaper-chat-glass", "wallpaper-glass"),
            ("wallpaper-chat-frosted", "wallpaper-frosted"),
        ] {
            let translucent = read(name);
            // Sample the reading surface below the titlebar and outside the composer.
            assert_ne!(
                solid.get_pixel(918, 592),
                translucent.get_pixel(918, 592),
                "{name}"
            );
            assert_ne!(
                translucent.get_pixel(918, 592),
                translucent.get_pixel(958, 592),
                "{name}"
            );
            let workspace = read(workspace_name);
            for (x, y) in [(918, 592), (958, 592), (25, 30)] {
                assert_eq!(
                    translucent.get_pixel(x, y),
                    workspace.get_pixel(x, y),
                    "{name} at ({x}, {y})"
                );
            }
            // The exposed window margin keeps the original artwork across destinations.
            assert_eq!(original.get_pixel(3, 410), translucent.get_pixel(3, 410));
        }
        assert_ne!(original.get_pixel(3, 410), original.get_pixel(3, 450));
        // Sample an empty area of the desktop and a bare patch of expanded nav.
        assert_ne!(frosted.get_pixel(1000, 600), duotone.get_pixel(1000, 600));
        assert_ne!(original.get_pixel(200, 650), frosted.get_pixel(200, 650));
    }
}
