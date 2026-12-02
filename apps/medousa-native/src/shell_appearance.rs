//! Device-local wallpaper and shell materials. Image decoding happens off
//! the UI thread; the shell and the settings preview share one texture.
use image::ImageDecoder;
use rndr_core::*;
use rndr_ui::{
    Contrast, Token, UiColor, UiId, UiStyle, UiTheme,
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
pub fn paint(w: &mut World, main: Entity, nav: Entity, tint: Color) {
    let state = w.resource::<Appearance>().unwrap();
    let theme = w.resource::<UiTheme>().unwrap();
    let high = theme.contrast == Contrast::High;
    let finish = if high {
        Finish::Solid
    } else {
        state.prefs.finish
    };
    let strength = f32::from(state.prefs.strength) / 100.;
    let fade = f32::from(state.prefs.fade) / 100.;
    let texture = TEXTURE + state.generation;
    let size = state.size.filter(|_| !high);
    let filters = size
        .map(|_| state.prefs.effect.filters(theme))
        .unwrap_or_default();
    let base = theme.color(Token::Content);
    let content_finish = if size.is_some() {
        finish
    } else {
        Finish::Solid
    };
    apply_finish(w, nav, finish, strength, tint);
    apply_finish(w, main, content_finish, strength, base);
    for pane in w.entities_with::<ContentPanel>() {
        apply_finish(w, pane, content_finish, strength, base);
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

fn apply_finish(w: &mut World, panel: Entity, finish: Finish, strength: f32, tint: Color) {
    let alpha = match finish {
        Finish::Solid => 1.,
        Finish::Frosted => 0.68,
        Finish::Glass => 0.72 - 0.34 * strength,
    };
    w.get_mut::<UiStyle>(panel).unwrap().background =
        Some(UiColor::Explicit(tint.with_alpha(alpha * tint.a)));
    match finish {
        Finish::Solid => {
            w.remove::<Material>(panel);
            w.remove::<BackdropBlur>(panel);
        }
        Finish::Frosted => {
            w.remove::<Material>(panel);
            w.insert(panel, BackdropBlur(24. * strength));
        }
        Finish::Glass => {
            w.remove::<BackdropBlur>(panel);
            w.insert(
                panel,
                Material::glass()
                    .bevel(6.)
                    .roughness(0.15)
                    .presence(strength),
            );
        }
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
