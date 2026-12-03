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
    Tint,
    Duotone,
    Crt,
    Dither,
    Halftone,
    Pixelate,
    Grayscale,
}
impl Effect {
    pub const ALL: [Self; 8] = [
        Self::Original,
        Self::Tint,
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
            Self::Tint => "Theme tint",
            Self::Duotone => "Theme duotone",
            Self::Crt => "CRT",
            Self::Dither => "Dither",
            Self::Halftone => "Halftone",
            Self::Pixelate => "Pixelate",
            Self::Grayscale => "Grayscale",
        }
    }
    /// The effect's filters. Everything but Original, Pixelate and Grayscale
    /// draws in the theme's colours, so the wallpaper changes with the theme.
    fn filters(self, theme: &UiTheme) -> Vec<Filter> {
        let accent = theme.color(Token::Accent);
        match self {
            Self::Original => vec![],
            Self::Tint => vec![Filter::Tint {
                color: accent,
                amount: TINT,
            }],
            Self::Duotone => vec![Filter::Duotone {
                shadow: theme.color(Token::Content),
                highlight: accent,
            }],
            Self::Crt => vec![
                Filter::Tint {
                    color: accent,
                    amount: PHOSPHOR,
                },
                Filter::chromatic_aberration(1.5),
                Filter::scanlines(3.),
            ],
            Self::Dither => vec![
                Filter::Tint {
                    color: accent,
                    amount: INK,
                },
                Filter::dither(5),
            ],
            Self::Halftone => vec![
                Filter::Tint {
                    color: accent,
                    amount: INK,
                },
                Filter::Halftone {
                    cell: 5.,
                    angle: std::f32::consts::FRAC_PI_4,
                    paper: Some(paper(theme)),
                },
            ],
            Self::Pixelate => vec![Filter::pixelate(6.)],
            Self::Grayscale => vec![Filter::grayscale()],
        }
    }
}

/// How far Theme tint pulls the image toward the accent.
const TINT: f32 = 0.55;
/// The accent glow under CRT scanlines.
const PHOSPHOR: f32 = 0.3;
/// How far Dither and Halftone ink takes the accent.
const INK: f32 = 0.45;

/// Halftone paper: the theme's lighter end (dots size by darkness, so the
/// paper has to be the light tone), warmed a little toward the accent.
fn paper(theme: &UiTheme) -> Color {
    let (canvas, text) = (theme.color(Token::Canvas), theme.color(Token::Text));
    let light = if luminance(text) > luminance(canvas) {
        text
    } else {
        canvas
    };
    crate::theme::over(theme.color(Token::Accent), light, 0.12).with_alpha(1.)
}

/// Brightness as the filter shader weighs it: Rec. 709 over sRGB values.
fn luma(c: Color) -> f32 {
    c.r * 0.2126 + c.g * 0.7152 + c.b * 0.0722
}

/// The shader's Tint: toward `tint` by `amount`, keeping brightness.
fn tinted(c: Color, tint: Color, amount: f32) -> Color {
    let k = luma(c) / luma(tint).max(0.05);
    let mix = |v: f32, t: f32| v + ((t * k).clamp(0., 1.) - v) * amount;
    Color::rgba(mix(c.r, tint.r), mix(c.g, tint.g), mix(c.b, tint.b), c.a)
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
    pub folder_autosave: crate::code::folders::Autosave,
    pub effect: Effect,
    pub finish: Finish,
    pub fade: u8,
    pub strength: u8,
    /// Where the visible part of the image is centred, in thousandths of
    /// its width and height. The middle is `[500, 500]`.
    pub position: [u16; 2],
    /// How far the image is zoomed past filling the window, in percent
    /// (100–400).
    pub zoom: u16,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            wallpaper: None,
            folder_autosave: Default::default(),
            effect: Effect::Original,
            finish: Finish::Solid,
            fade: 35,
            strength: 55,
            position: [500, 500],
            zoom: 100,
        }
    }
}

/// The most the framing zooms in, in percent.
pub const MAX_ZOOM: u16 = 400;
struct Picture {
    path: PathBuf,
    pixels: image::RgbaImage,
    tones: Tones,
    hue: Option<Color>,
    /// A small copy for measuring the framed part.
    thumb: image::RgbaImage,
}
type Load = Result<Option<Picture>, String>;
#[derive(Default)]
pub struct Appearance {
    pub prefs: Preferences,
    file: Option<PathBuf>,
    pending: Option<Mutex<mpsc::Receiver<Load>>>,
    size: Option<(u32, u32)>,
    tones: Option<Tones>,
    /// The image's dominant colour, when it has one.
    hue: Option<Color>,
    /// A small copy of the image, to measure the part the window shows.
    thumb: Option<image::RgbaImage>,
    /// Tones of the framed part, for the framing they were measured at.
    framed: Mutex<Option<(FrameKey, Tones)>>,
    /// Width over height of the window's wallpaper, as last painted.
    aspect: Option<f32>,
    /// A framing drag in progress.
    drag: Option<FrameDrag>,
    generation: u64,
    pub notice: String,
    dirty: bool,
    /// Whether Settings last showed the legibility note.
    boosted: bool,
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
    state.prefs.position = state.prefs.position.map(|v| v.min(1000));
    state.prefs.zoom = state.prefs.zoom.clamp(100, MAX_ZOOM);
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
    let tones = Tones::measure(&pixels);
    let hue = dominant_hue(&pixels);
    let thumb = image::imageops::thumbnail(&pixels, 256, 256);
    Ok(Picture {
        path,
        pixels,
        tones,
        hue,
        thumb,
    })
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
    /// Back to the middle of the image, filling the window.
    ResetFraming,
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
            state.tones = None;
            state.hue = None;
            state.thumb = None;
            state.pending = None;
        }
        Edit::Effect(value) => state.prefs.effect = value,
        Edit::Finish(value) => state.prefs.finish = value,
        Edit::ResetFraming => {
            state.prefs.position = [500, 500];
            state.prefs.zoom = 100;
        }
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
    Zoom,
}
impl Component for Adjustment {}
fn slider_name(kind: Adjustment, finish: Finish) -> &'static str {
    match kind {
        Adjustment::Fade => "Wallpaper fade",
        Adjustment::Zoom => "Zoom",
        Adjustment::Strength if finish == Finish::Frosted => "Blur",
        Adjustment::Strength => "Glass strength",
    }
}
pub fn slider(w: &mut World, parent: Entity, kind: Adjustment) {
    let prefs = &w.resource::<Appearance>().unwrap().prefs;
    let value = match kind {
        Adjustment::Fade => prefs.fade,
        Adjustment::Strength => prefs.strength,
        Adjustment::Zoom => zoom_slider(prefs.zoom),
    };
    let props = SliderProps::new(slider_name(kind, prefs.finish));
    let id = UiId(match kind {
        Adjustment::Fade => 0x5741_1001,
        Adjustment::Strength => 0x5741_1002,
        Adjustment::Zoom => 0x5741_1003,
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
            Adjustment::Zoom => state.prefs.zoom = slider_zoom(value),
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
                state.tones = Some(image.tones);
                state.hue = image.hue;
                state.thumb = Some(image.thumb);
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
    frame_input(w);
    let dragging = w.resource::<Input>().is_some_and(|i| i.pointer.down);
    // The legibility note follows the sliders once a drag ends.
    let boosted = legibility_boosted(w);
    let state = w.resource_mut::<Appearance>().unwrap();
    if !dragging && state.boosted != boosted {
        state.boosted = boosted;
        redraw = true;
    }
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

struct Artwork {
    /// Settings' framing preview rather than the window's wallpaper.
    preview: bool,
}
impl Component for Artwork {}
pub fn art(w: &mut World, parent: Entity, preview: bool) {
    let radius = w
        .get::<Radius>(parent)
        .map_or(if preview { 8. } else { 0. }, |r| r.0);
    let e = w.spawn((
        Artwork { preview },
        ImageView::new(TEXTURE).with_radius(radius),
        IgnorePointer,
        Hidden,
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::column()
        },
        Absolute::fill(0.),
    ));
    set_parent(w, e, parent);
}

/// Settings' framing preview: the wallpaper exactly as the window shows it,
/// at the window's proportions and at most `max` points across. Drag it to
/// move the image; with focus, the arrow keys move it too.
pub fn framer(w: &mut World, parent: Entity, max: (f32, f32)) -> Entity {
    let aspect = window_aspect(w);
    let (mut width, mut height) = (max.0, max.0 / aspect);
    if height > max.1 {
        (width, height) = (max.1 * aspect, max.1);
    }
    let e = w.spawn((
        Framer,
        OwnsDrag,
        Focusable,
        Semantics {
            name: Some("Wallpaper framing".into()),
            description: "Drag to move the image, or use the arrow keys.".into(),
            ..Default::default()
        },
        Layout {
            width: Size::Px(width),
            height: Size::Px(height),
            ..Layout::column()
        },
        Radius(8.),
    ));
    set_parent(w, e, parent);
    art(w, e, true);
    e
}

/// Marks the framing preview.
pub(crate) struct Framer;
impl Component for Framer {}

/// A drag that started on the framing preview.
#[derive(Clone, Copy, Debug)]
struct FrameDrag {
    origin: [f32; 2],
    position: [u16; 2],
    rect: Rect,
}

/// Framing a cache entry was measured at: position, zoom and aspect.
type FrameKey = ([u16; 2], u16, u32);

/// Moves the framing from a drag on the preview, or from arrow keys while
/// it has focus. The image follows the pointer, so dragging right shows
/// more of its left side.
fn frame_input(w: &mut World) {
    let Some(input) = w.resource::<Input>().cloned() else {
        return;
    };
    let size = w.resource::<Appearance>().and_then(|s| s.size);
    let Some(size) = size else {
        return;
    };
    let pointer = input.pointer;
    if pointer.pressed && pointer.button == PointerButton::Left {
        let at = pointer.press_at.unwrap_or(pointer.position);
        let framer = hit_test(w, at[0], at[1]).and_then(|hit| ancestor_with::<Framer>(w, hit));
        if let Some(framer) = framer
            && let Some(rect) = w.get::<Rect>(framer).copied()
        {
            let state = w.resource_mut::<Appearance>().unwrap();
            state.drag = Some(FrameDrag {
                origin: at,
                position: state.prefs.position,
                rect,
            });
        }
    }
    let state = w.resource_mut::<Appearance>().unwrap();
    if let Some(drag) = state.drag {
        if pointer.down {
            let delta = [
                pointer.position[0] - drag.origin[0],
                pointer.position[1] - drag.origin[1],
            ];
            let position = dragged(size, drag.rect, &state.prefs, drag.position, delta);
            if position != state.prefs.position {
                state.prefs.position = position;
                state.dirty = true;
            }
        } else {
            state.drag = None;
        }
    }
    let focused = w
        .resource::<Focus>()
        .and_then(|f| f.entity)
        .filter(|e| w.has::<Framer>(*e));
    let Some(framer) = focused else {
        return;
    };
    let step = input.keys.iter().find_map(|event| {
        if event.released || event.synthetic {
            return None;
        }
        match event.logical {
            LogicalKey::Named(NamedKey::ArrowLeft) => Some([-1., 0.]),
            LogicalKey::Named(NamedKey::ArrowRight) => Some([1., 0.]),
            LogicalKey::Named(NamedKey::ArrowUp) => Some([0., -1.]),
            LogicalKey::Named(NamedKey::ArrowDown) => Some([0., 1.]),
            _ => None,
        }
    });
    let (Some(step), Some(rect)) = (step, w.get::<Rect>(framer).copied()) else {
        return;
    };
    // An arrow moves the view a twentieth of the preview, the way a drag
    // toward the opposite side would.
    let delta = [-step[0] * rect.w / 20., -step[1] * rect.h / 20.];
    let state = w.resource_mut::<Appearance>().unwrap();
    state.prefs.position = dragged(size, rect, &state.prefs, state.prefs.position, delta);
    state.dirty = true;
    let input = w.resource_mut::<Input>().unwrap();
    input.keys.retain(|e| {
        !matches!(
            e.logical,
            LogicalKey::Named(
                NamedKey::ArrowLeft
                    | NamedKey::ArrowRight
                    | NamedKey::ArrowUp
                    | NamedKey::ArrowDown
            )
        )
    });
    if matches!(
        input.key,
        Some(Key::Left | Key::Right | Key::Up | Key::Down)
    ) {
        input.key = None;
    }
}

/// The framing after moving the image `delta` points across a preview of
/// `rect`, from `from`. The frame stays inside the image.
fn dragged(
    size: (u32, u32),
    rect: Rect,
    prefs: &Preferences,
    from: [u16; 2],
    delta: [f32; 2],
) -> [u16; 2] {
    let span = spans(size, rect, prefs.zoom);
    let extent = [rect.w.max(1.), rect.h.max(1.)];
    [0, 1].map(|i| {
        let centre = f32::from(from[i]) / 1000. - delta[i] / extent[i] * span[i];
        let lo = span[i] / 2.;
        (centre.clamp(lo, 1. - lo) * 1000.).round() as u16
    })
}

/// How much of the image's width and height a `rect` shows at `zoom`.
fn spans(size: (u32, u32), rect: Rect, zoom: u16) -> [f32; 2] {
    let ratio = (rect.w.max(1.) / rect.h.max(1.)) / (size.0 as f32 / size.1.max(1) as f32);
    let zoom = f32::from(zoom.clamp(100, MAX_ZOOM)) / 100.;
    [ratio.min(1.) / zoom, ratio.recip().min(1.) / zoom]
}

/// Zoom slider value (0–100) for a zoom in percent, and back.
fn zoom_slider(zoom: u16) -> u8 {
    ((zoom.clamp(100, MAX_ZOOM) - 100) * 100 / (MAX_ZOOM - 100)) as u8
}
fn slider_zoom(value: u8) -> u16 {
    100 + u16::from(value.min(100)) * (MAX_ZOOM - 100) / 100
}

/// Width over height of the window's wallpaper.
fn window_aspect(w: &World) -> f32 {
    w.resource::<Appearance>()
        .and_then(|s| s.aspect)
        .or_else(|| {
            w.resource::<Viewport>()
                .map(|v| v.width.max(1.) / v.height.max(1.))
        })
        .unwrap_or(1.5)
}

/// The tones the panels sit over: the framed part of the image, measured
/// again whenever the framing or window shape changes.
fn framed_tones(w: &World, state: &Appearance, prefs: &Preferences) -> Option<Tones> {
    let thumb = state.thumb.as_ref()?;
    let aspect = window_aspect(w);
    let key = (prefs.position, prefs.zoom, (aspect * 1000.) as u32);
    let mut cache = state.framed.lock().unwrap();
    if let Some((k, tones)) = *cache
        && k == key
    {
        return Some(tones);
    }
    let rect = Rect {
        x: 0.,
        y: 0.,
        w: aspect,
        h: 1.,
    };
    let [x0, y0, x1, y1] = frame(thumb.dimensions(), rect, prefs);
    let (tw, th) = thumb.dimensions();
    let (x, y) = ((x0 * tw as f32) as u32, (y0 * th as f32) as u32);
    let (cw, ch) = (
        (((x1 - x0) * tw as f32).round() as u32).clamp(1, tw - x),
        (((y1 - y0) * th as f32).round() as u32).clamp(1, th - y),
    );
    let crop = image::imageops::crop_imm(thumb, x, y, cw, ch).to_image();
    let tones = Tones::measure(&crop);
    *cache = Some((key, tones));
    Some(tones)
}
/// The part of an image of `size` that fills `rect` under `prefs`'
/// framing: cropped to cover, zoomed, and centred on the chosen position
/// as far as the image's edges allow.
fn frame(size: (u32, u32), rect: Rect, prefs: &Preferences) -> [f32; 4] {
    let span = spans(size, rect, prefs.zoom);
    let at = |i: usize| {
        let centre = f32::from(prefs.position[i].min(1000)) / 1000.;
        (centre - span[i] / 2.).clamp(0., 1. - span[i])
    };
    let (x, y) = (at(0), at(1));
    [x, y, x + span[0], y + span[1]]
}
/// The wallpaper's lightest and darkest areas, each the average of a block
/// about a line of text tall on a typical window. Measured once, off the UI
/// thread, when the image loads. Alpha is how much of the block the image
/// covers; the rest shows the theme background.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Tones {
    pub light: Color,
    pub dark: Color,
}

impl Tones {
    /// Grid cells along the longer side.
    const GRID: u32 = 48;

    fn measure(pixels: &image::RgbaImage) -> Self {
        let (w, h) = pixels.dimensions();
        let (cols, rows) = if w >= h {
            (Self::GRID, (Self::GRID * h / w.max(1)).max(1))
        } else {
            ((Self::GRID * w / h.max(1)).max(1), Self::GRID)
        };
        // Area averaging, so each cell is the mean a blurred panel would see.
        let grid = image::imageops::thumbnail(pixels, cols, rows);
        let mut cells: Vec<Color> = grid
            .pixels()
            .map(|p| {
                let [r, g, b, a] = p.0.map(|v| f32::from(v) / 255.);
                Color::rgba(r, g, b, a)
            })
            .collect();
        cells.sort_by(|a, b| luminance(*a).total_cmp(&luminance(*b)));
        // Percentiles, so a few specks of highlight do not decide the look.
        let at = |q: f32| cells[((cells.len() - 1) as f32 * q).round() as usize];
        Self {
            light: at(0.95),
            dark: at(0.05),
        }
    }

    /// The tones as an effect redraws them, on average over a blurred
    /// block. Dither keeps the mean; scanlines and chromatic split only
    /// darken or shift a little, so CRT counts its tint alone.
    fn through(self, effect: Effect, theme: &UiTheme) -> Self {
        let accent = theme.color(Token::Accent);
        let map = |c: Color| match effect {
            Effect::Tint => tinted(c, accent, TINT),
            Effect::Crt => tinted(c, accent, PHOSPHOR),
            Effect::Dither => tinted(c, accent, INK),
            Effect::Halftone => {
                let ink = tinted(c, accent, INK);
                // A dot's radius is √dark·cell/√2, so it covers π/2·dark.
                let cover = (std::f32::consts::FRAC_PI_2 * (1. - luma(ink))).min(1.);
                crate::theme::over(ink, paper(theme), cover).with_alpha(c.a)
            }
            Effect::Duotone => {
                let l = luma(c).clamp(0., 1.);
                let (lo, hi) = (theme.color(Token::Content), accent);
                crate::theme::over(hi, lo, l).with_alpha(c.a)
            }
            Effect::Grayscale => {
                let l = luma(c);
                Color::rgba(l, l, l, c.a)
            }
            Effect::Original | Effect::Pixelate => c,
        };
        Self {
            light: map(self.light),
            dark: map(self.dark),
        }
    }
}

/// `color` at `alpha` over opaque `base`, blended in linear light as the
/// renderer composites translucent layers. (Blending sRGB values directly
/// predicts a darker result than the screen shows over a bright image.)
fn over_linear(color: Color, base: Color, alpha: f32) -> Color {
    let to = |v: f32| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let from = |v: f32| {
        if v <= 0.003_130_8 {
            v * 12.92
        } else {
            1.055 * v.powf(1. / 2.4) - 0.055
        }
    };
    let mix = |top: f32, bottom: f32| from(to(top) * alpha + to(bottom) * (1. - alpha));
    Color::rgb(
        mix(color.r, base.r),
        mix(color.g, base.g),
        mix(color.b, base.b),
    )
}

/// Relative luminance of an sRGB color, ignoring alpha.
fn luminance(c: Color) -> f32 {
    let l = |v: f32| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    l(c.r) * 0.2126 + l(c.g) * 0.7152 + l(c.b) * 0.0722
}

/// What a plane of `tint` at `alpha` shows over the wallpaper's `tones`, at
/// `art` opacity over the window `backdrop`, must keep `inks` readable:
/// the least alpha from `start` at which every ink keeps its contrast over
/// both the lightest and darkest areas. `inset` adds a denser layer on top
/// (tint and alpha above the plane), which must stay readable too.
fn legible(
    plane: (Color, f32),
    inset: Option<(Color, f32)>,
    tones: Tones,
    art: f32,
    backdrop: Color,
    inks: &[(Color, f32)],
) -> (f32, f32) {
    use crate::theme::ratio;
    let over = over_linear;
    let reads = |fill: Color| inks.iter().all(|(ink, min)| ratio(*ink, fill) >= *min);
    let behind = [tones.light, tones.dark].map(|t| over(t, backdrop, t.a * art));
    let mut alpha = plane.1;
    loop {
        let planes = behind.map(|b| over(plane.0, b, alpha));
        let ok = match inset {
            None => planes.iter().all(|p| reads(*p)),
            Some((tint, extra)) => planes
                .iter()
                .all(|p| reads(*p) && reads(over(tint, *p, inset_alpha(alpha, extra)))),
        };
        if ok || alpha >= 1. {
            return (
                alpha,
                inset.map_or(1., |(_, extra)| inset_alpha(alpha, extra)),
            );
        }
        alpha = (alpha + 0.02).min(1.);
    }
}

/// Inset alpha over a plane of `plane` alpha: denser than the plane at every
/// strength, and opaque over an opaque plane.
fn inset_alpha(plane: f32, base: f32) -> f32 {
    if plane >= 1. {
        1.
    } else {
        // A quarter of the way from a dense plane to opaque, at least.
        (base + 0.35 * plane)
            .max(plane + 0.25 * (1. - plane))
            .min(1.)
    }
}

/// How every surface role draws under the current look. One place decides
/// the material for the whole app, so the shell, the planes on it, the insets
/// on those (composer, bubbles, code, terminal) and chrome floating above all
/// agree, and each tier stays a little denser than the one beneath it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Recipes {
    /// Navigation behind the rail and sidebars.
    pub shell: Finish,
    /// Fill alpha of the navigation plane.
    pub shell_alpha: f32,
    /// Reading planes and split panes. Solid without a wallpaper to show.
    pub content: Finish,
    /// Fill alpha of reading planes.
    pub content_alpha: f32,
    /// `0..=1` from the strength slider.
    pub strength: f32,
    /// Fill alpha of insets resting on content; 1 is opaque.
    pub inset: f32,
    /// Toolbars and chrome floating over content.
    pub floating: Finish,
    /// The wallpaper made a plane denser than the look asked for, to keep
    /// text readable.
    pub boosted: bool,
}

/// Inset alpha at a transparent plane.
const INSET_BASE: f32 = 0.55;

impl Recipes {
    pub(crate) fn resolve(prefs: &Preferences, wallpaper: bool, solid_only: bool) -> Self {
        let finish = if solid_only {
            Finish::Solid
        } else {
            prefs.finish
        };
        let content = if wallpaper { finish } else { Finish::Solid };
        let strength = f32::from(prefs.strength) / 100.;
        let content_alpha = plane_alpha(content, strength);
        Self {
            shell: finish,
            shell_alpha: plane_alpha(finish, strength),
            content,
            content_alpha,
            strength,
            inset: inset_alpha(content_alpha, INSET_BASE),
            floating: finish,
            boosted: false,
        }
    }

    /// Raise plane alphas just enough that the theme's reading inks keep
    /// their contrast over the wallpaper's lightest and darkest areas.
    /// Text sits on these planes everywhere, so a bright or busy image makes
    /// glass a little denser rather than letting text wash out.
    pub(crate) fn legible(
        mut self,
        theme: &UiTheme,
        tones: Tones,
        art: f32,
        shell_tint: Color,
    ) -> Self {
        let backdrop = theme.color(Token::Navigation);
        let ink = |t| theme.color(t);
        // Body text and hints, as the theme's own contrast tests hold them.
        let inks = [
            (ink(Token::Text), 4.5),
            (ink(Token::Secondary), 4.5),
            (ink(Token::Quiet), 3.),
        ];
        if self.shell != Finish::Solid {
            let (alpha, _) = legible(
                (shell_tint, self.shell_alpha),
                None,
                tones,
                art,
                backdrop,
                &inks,
            );
            self.boosted |= alpha > self.shell_alpha + 0.001;
            self.shell_alpha = alpha;
        }
        if self.content != Finish::Solid {
            let (alpha, inset) = legible(
                (theme.color(Token::Content), self.content_alpha),
                Some((theme.color(Token::Raised).with_alpha(1.), INSET_BASE)),
                tones,
                art,
                backdrop,
                &inks,
            );
            self.boosted |= alpha > self.content_alpha + 0.001;
            self.content_alpha = alpha;
            self.inset = inset;
        }
        self
    }
}

/// The look as it draws now: the preferences, contrast and transparency
/// settings, and the loaded wallpaper's tones under its effect.
pub(crate) fn recipes(w: &World, shell_tint: Color) -> Recipes {
    let state = w.resource::<Appearance>().unwrap();
    let theme = w.resource::<UiTheme>().unwrap();
    recipes_for(w, theme, &state.prefs, shell_tint)
}

/// The recipes `prefs` would draw with under `theme`, over the loaded
/// wallpaper: what a look preview shows before it is chosen.
pub(crate) fn recipes_for(
    w: &World,
    theme: &UiTheme,
    prefs: &Preferences,
    shell_tint: Color,
) -> Recipes {
    let state = w.resource::<Appearance>().unwrap();
    let reduced = w.resource::<Transparency>() == Some(&Transparency::Reduced);
    let high = theme.contrast == Contrast::High;
    let wallpaper = state.size.is_some() && !high;
    let recipes = Recipes::resolve(prefs, wallpaper, high || reduced);
    let tones = framed_tones(w, state, prefs).or(state.tones);
    match tones.filter(|_| wallpaper) {
        Some(tones) => recipes.legible(
            theme,
            tones.through(prefs.effect, theme),
            1. - f32::from(prefs.fade) / 100.,
            shell_tint,
        ),
        None => recipes,
    }
}

/// Whether the current wallpaper made panels denser than the look asked for.
pub fn legibility_boosted(w: &World) -> bool {
    let tint = w.resource::<crate::theme::NavigationColors>().map_or_else(
        || w.resource::<UiTheme>().unwrap().color(Token::Raised),
        |c| c.panel,
    );
    recipes(w, tint).boosted
}

/// Whether a wallpaper is loaded and drawing.
pub fn has_wallpaper(w: &World) -> bool {
    w.resource::<Appearance>().is_some_and(|s| s.size.is_some())
}

/// The loaded wallpaper's dominant colour; `None` for a grey image or no
/// wallpaper.
pub fn wallpaper_hue(w: &World) -> Option<Color> {
    w.resource::<Appearance>()
        .filter(|s| s.size.is_some())
        .and_then(|s| s.hue)
}

/// Takes a whole look at once: the image effect, panel finish and sliders.
/// The wallpaper itself stays.
pub fn set_look(w: &mut World, effect: Effect, finish: Finish, strength: u8, fade: u8) {
    let state = w.resource_mut::<Appearance>().unwrap();
    let prefs = &mut state.prefs;
    (prefs.effect, prefs.finish) = (effect, finish);
    (prefs.strength, prefs.fade) = (strength.min(100), fade.min(100));
    state.dirty = true;
}

/// A small still of the wallpaper under `effect` in `theme`'s colours,
/// cropped to `size` like the shell's. `None` without a wallpaper.
pub fn preview(
    w: &mut World,
    parent: Entity,
    size: (f32, f32),
    effect: Effect,
    theme: &UiTheme,
    fade: u8,
    radius: f32,
) -> Option<Entity> {
    let state = w.resource::<Appearance>()?;
    let picture = state.size?;
    let texture = TEXTURE + state.generation;
    let high = theme.contrast == Contrast::High;
    let rect = Rect {
        x: 0.,
        y: 0.,
        w: size.0,
        h: size.1,
    };
    let mut view = ImageView::new(texture).with_radius(radius);
    view.uv = frame(picture, rect, &state.prefs);
    let e = w.spawn((
        view,
        IgnorePointer,
        Absolute::fill(0.),
        Opacity(1. - f32::from(fade.min(100)) / 100.),
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::column()
        },
    ));
    let filters = if high { vec![] } else { effect.filters(theme) };
    if !filters.is_empty() {
        w.insert(e, Filters(filters));
    }
    set_parent(w, e, parent);
    Some(e)
}

/// The hue an image is most made of, from a grid of samples: hues fall
/// into twelve bins weighted by chroma squared, so vivid areas outweigh a
/// grey field, and the strongest bin (with its neighbours) gives the hue.
/// Two opposite colours give the stronger one, never the hue between them.
/// `None` when the image is close to grey.
fn dominant_hue(pixels: &image::RgbaImage) -> Option<Color> {
    const BINS: usize = 12;
    let sector = std::f32::consts::TAU / BINS as f32;
    // Sampled, not averaged: averaging blends neighbouring colours into a
    // hue the image never shows (orange beside blue reads as purple).
    let grid = image::imageops::resize(pixels, 64, 64, image::imageops::FilterType::Nearest);
    let mut bins = [(0f32, 0f32, 0f32); BINS];
    let (mut chroma_sum, mut n) = (0f32, 0f32);
    for p in grid.pixels() {
        let [r, g, b, a] = p.0.map(|v| f32::from(v) / 255.);
        let (h, chroma) = hue_chroma(Color::rgb(r, g, b));
        let k = chroma * chroma * a;
        let bin = &mut bins[((h / sector) as usize).min(BINS - 1)];
        bin.0 += h.cos() * k;
        bin.1 += h.sin() * k;
        bin.2 += k;
        chroma_sum += chroma * a;
        n += 1.;
    }
    if chroma_sum / n.max(1.) < 0.08 {
        return None;
    }
    let around = |i: usize| [(i + BINS - 1) % BINS, i, (i + 1) % BINS];
    let peak = (0..BINS)
        .max_by(|&a, &b| {
            let weight = |i| around(i).iter().map(|&j| bins[j].2).sum::<f32>();
            weight(a).total_cmp(&weight(b))
        })
        .unwrap();
    let (x, y) = around(peak)
        .iter()
        .fold((0., 0.), |(x, y), &j| (x + bins[j].0, y + bins[j].1));
    Some(from_hue(f32::atan2(y, x), 0.65, 0.85))
}

/// Hue in radians and chroma (`max - min`) of an sRGB colour.
pub(crate) fn hue_chroma(c: Color) -> (f32, f32) {
    let max = c.r.max(c.g).max(c.b);
    let min = c.r.min(c.g).min(c.b);
    let d = max - min;
    if d <= f32::EPSILON {
        return (0., 0.);
    }
    let sector = if max == c.r {
        ((c.g - c.b) / d).rem_euclid(6.)
    } else if max == c.g {
        (c.b - c.r) / d + 2.
    } else {
        (c.r - c.g) / d + 4.
    };
    (sector * std::f32::consts::FRAC_PI_3, d)
}

/// A colour at hue `h` (radians), HSV saturation `s` and value `v`.
fn from_hue(h: f32, s: f32, v: f32) -> Color {
    let sector = h.rem_euclid(std::f32::consts::TAU) / std::f32::consts::FRAC_PI_3;
    let f = |n: f32| {
        let k = (n + sector).rem_euclid(6.);
        v - v * s * k.min(4. - k).clamp(0., 1.)
    };
    Color::rgb(f(5.), f(3.), f(1.))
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

/// Marks a card filled with the content colour; it takes the inset density
/// so it reads as resting on a translucent panel, not as an opaque tile.
pub(crate) struct InsetCard;
impl Component for InsetCard {}

pub fn paint(w: &mut World, main: Entity, nav: Entity, tint: Color) {
    let recipes = recipes(w, tint);
    let state = w.resource::<Appearance>().unwrap();
    let theme = w.resource::<UiTheme>().unwrap();
    let fade = f32::from(state.prefs.fade) / 100.;
    let texture = TEXTURE + state.generation;
    let size = state.size.filter(|_| theme.contrast != Contrast::High);
    let filters = size
        .map(|_| state.prefs.effect.filters(theme))
        .unwrap_or_default();
    let base = theme.color(Token::Content);
    let (shell, content) = (
        (recipes.shell, recipes.shell_alpha),
        (recipes.content, recipes.content_alpha),
    );
    apply_finish(w, nav, shell, recipes.strength, tint);
    apply_finish(w, main, content, recipes.strength, base);
    for pane in w.entities_with::<ContentPanel>() {
        apply_finish(w, pane, content, recipes.strength, base);
    }
    apply_insets(w, recipes.inset);
    apply_chrome(w, &recipes);
    paint_terminals(w, recipes.inset);
    for e in w.entities_with::<FloatingSurface>() {
        apply_floating(w, e, recipes.floating, recipes.strength);
    }
    let card = UiColor::Explicit(base.with_alpha(recipes.inset * base.a));
    for e in w.entities_with::<InsetCard>() {
        // Only while it still wears the content fill (or our density of
        // it): a fill set on the card since then is the caller's choice.
        let ours = w
            .get::<UiStyle>(e)
            .and_then(|s| s.background)
            .is_some_and(|b| match b {
                UiColor::Token(Token::Content) => true,
                UiColor::Explicit(c) => (c.r, c.g, c.b) == (base.r, base.g, base.b),
                _ => false,
            });
        if ours {
            set_background(w, e, card);
        }
    }
    for e in w.entities_with::<Artwork>() {
        if let Some(size) = size {
            if w.has::<Hidden>(e) {
                w.remove::<Hidden>(e);
                frame_wake(w).wake();
            }
            w.get_mut::<ImageView>(e).unwrap().image = texture;
            if let Some(rect) = w.get::<Rect>(e).copied() {
                let state = w.resource::<Appearance>().unwrap();
                let uv = frame(size, rect, &state.prefs);
                let window = !w.get::<Artwork>(e).unwrap().preview;
                let aspect = rect.w.max(1.) / rect.h.max(1.);
                if window && state.aspect != Some(aspect) {
                    w.resource_mut::<Appearance>().unwrap().aspect = Some(aspect);
                }
                let view = w.get_mut::<ImageView>(e).unwrap();
                if view.uv != uv {
                    view.uv = uv;
                }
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

pub(crate) fn apply_finish(
    w: &mut World,
    panel: Entity,
    (finish, alpha): (Finish, f32),
    strength: f32,
    tint: Color,
) {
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
    apply_tokens(w, &[(Token::Raised, alpha)]);
}

/// Popovers frost what is behind them and let it through their overlay fill.
const OVERLAY_ALPHA: f32 = 0.84;
const OVERLAY_FROST: f32 = 24.;

/// Set each token's alpha in both appearances, keeping its color.
fn apply_tokens(w: &mut World, alphas: &[(Token, f32)]) {
    let Some(theme) = w.resource::<UiTheme>() else {
        return;
    };
    let appearances = [rndr_ui::Appearance::Dark, rndr_ui::Appearance::Light];
    let stale = alphas.iter().any(|(token, alpha)| {
        appearances
            .iter()
            .any(|a| (theme.palette.color(*a, *token).a - alpha).abs() > 0.001)
    });
    if !stale {
        return;
    }
    let theme = w.resource_mut::<UiTheme>().unwrap();
    for (token, alpha) in alphas {
        for a in appearances {
            let color = theme.palette.color(a, *token).with_alpha(*alpha);
            theme.palette.set(a, *token, color);
        }
    }
}

/// Selection washes, menus, palettes, selects, tooltips and toasts follow
/// the look too: selection rows as translucent as an inset on the shell,
/// popovers frosted under a translucent overlay fill.
fn apply_chrome(w: &mut World, recipes: &Recipes) {
    let floating = recipes.floating != Finish::Solid;
    apply_tokens(
        w,
        &[
            (
                Token::Selected,
                inset_alpha(recipes.shell_alpha, INSET_BASE),
            ),
            (Token::Overlay, if floating { OVERLAY_ALPHA } else { 1. }),
        ],
    );
    // Zero frost draws no blur.
    let frost = rndr_ui::OverlayFrost(if floating { OVERLAY_FROST } else { 0. });
    if w.resource::<rndr_ui::OverlayFrost>() != Some(&frost) {
        w.insert_resource(frost);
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
    let theme = w.resource::<UiTheme>().unwrap();
    let palette = crate::theme::terminal_palette(theme);
    if w.resource::<rndr_term::TerminalPalette>() != Some(&palette) {
        w.insert_resource(palette);
    }
    let fill = terminal_fill(w.resource::<UiTheme>().unwrap(), alpha);
    for e in w.entities_with::<TerminalWell>() {
        if w.get::<Color>(e) != Some(&fill) {
            w.insert(e, fill);
        }
    }
    for e in w.entities_with::<rndr_term::Terminal>() {
        // Inside a well the well carries the fill; a second translucent
        // wash over it would read as a darker box within the padding. The
        // well is the emulator's parent, or the card around that.
        let parent = |e| w.get::<Parent>(e).map(|p| p.entity);
        let in_well = std::iter::successors(parent(e), |e| parent(*e))
            .take(2)
            .any(|e| w.has::<TerminalWell>(e));
        let own = if in_well { Color::TRANSPARENT } else { fill };
        if w.get::<Color>(e) != Some(&own) {
            w.insert(e, own);
        }
    }
}

/// The padded body around a terminal, painted as one surface with it.
pub(crate) struct TerminalWell;
impl Component for TerminalWell {}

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
                let plane = r.content_alpha;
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

    fn flat(rgb: [u8; 3]) -> Tones {
        let c = Color::rgb(
            f32::from(rgb[0]) / 255.,
            f32::from(rgb[1]) / 255.,
            f32::from(rgb[2]) / 255.,
        );
        Tones { light: c, dark: c }
    }

    fn themed(id: &str, appearance: rndr_ui::Appearance) -> UiTheme {
        UiTheme {
            appearance,
            palette: crate::theme::resolve(id).palette,
            ..UiTheme::default()
        }
    }

    fn glass(strength: u8) -> Recipes {
        let prefs = Preferences {
            finish: Finish::Glass,
            strength,
            fade: 0,
            ..Preferences::default()
        };
        Recipes::resolve(&prefs, true, false)
    }

    /// Every reading ink keeps its contrast on the composite a plane draws.
    fn assert_reads(theme: &UiTheme, tones: Tones, r: &Recipes, tag: &str) {
        use crate::theme::ratio;
        let over = over_linear;
        let backdrop = theme.color(Token::Navigation);
        for tone in [tones.light, tones.dark] {
            let behind = over(tone, backdrop, tone.a);
            let plane = over(theme.color(Token::Content), behind, r.content_alpha);
            let inset = over(theme.color(Token::Raised).with_alpha(1.), plane, r.inset);
            for fill in [plane, inset] {
                for (ink, min) in [
                    (Token::Text, 4.5),
                    (Token::Secondary, 4.5),
                    (Token::Quiet, 3.),
                ] {
                    let got = ratio(theme.color(ink), fill);
                    assert!(got >= min, "{tag} {ink:?} {got:.2}");
                }
            }
        }
    }

    #[test]
    fn tones_are_the_wallpapers_lightest_and_darkest_blocks() {
        let pixels = image::RgbaImage::from_fn(400, 200, |x, _| {
            image::Rgba(if x < 200 {
                [250, 250, 250, 255]
            } else {
                [5, 5, 5, 255]
            })
        });
        let tones = Tones::measure(&pixels);
        assert!(luminance(tones.light) > 0.9, "{:?}", tones.light);
        assert!(luminance(tones.dark) < 0.01, "{:?}", tones.dark);
        // A single bright speck does not decide the look.
        let speck = image::RgbaImage::from_fn(480, 480, |x, y| {
            image::Rgba(if x < 10 && y < 10 {
                [255; 4]
            } else {
                [10, 10, 10, 255]
            })
        });
        assert!(luminance(Tones::measure(&speck).light) < 0.01);
    }

    #[test]
    fn a_bright_wallpaper_makes_glass_denser_until_text_reads() {
        let dark = themed("medousa", rndr_ui::Appearance::Dark);
        let tint = dark.color(Token::Navigation);
        let bright = flat([245, 245, 245]);
        let before = glass(100);
        let after = before.legible(&dark, bright, 1., tint);
        assert!(after.boosted);
        assert!(after.content_alpha > before.content_alpha);
        assert!(after.shell_alpha > before.shell_alpha);
        assert!(after.inset > after.content_alpha || after.inset == 1.);
        assert_reads(&dark, bright, &after, "medousa dark on white");
        // A dark image needs nothing, so the slider keeps its full range.
        let night = flat([8, 10, 18]);
        assert_eq!(before.legible(&dark, night, 1., tint), before);
        // Fading the image out needs less help than showing it fully.
        let faded = before.legible(&dark, bright, 0.3, tint);
        assert!(faded.content_alpha < after.content_alpha);
    }

    #[test]
    fn every_theme_reads_over_white_and_black_wallpapers() {
        for swatch in crate::theme::swatches() {
            for appearance in [rndr_ui::Appearance::Dark, rndr_ui::Appearance::Light] {
                let theme = themed(&swatch.id, appearance);
                let tint = theme.color(Token::Navigation);
                for (name, tones) in [
                    ("white", flat([255, 255, 255])),
                    ("black", flat([0, 0, 0])),
                    (
                        "busy",
                        Tones {
                            light: Color::rgb(1., 0.9, 0.4),
                            dark: Color::rgb(0.05, 0.1, 0.4),
                        },
                    ),
                ] {
                    for strength in [0, 55, 100] {
                        let r = glass(strength).legible(&theme, tones, 1., tint);
                        let tag = format!("{} {appearance:?} {name} {strength}", swatch.id);
                        assert_reads(&theme, tones, &r, &tag);
                    }
                }
            }
        }
    }

    #[test]
    fn framing_crops_to_cover_then_zooms_and_moves_inside_the_image() {
        let rect = Rect {
            x: 0.,
            y: 0.,
            w: 1200.,
            h: 800.,
        };
        let size = (2000, 1000); // wider than the window
        let mut prefs = Preferences::default();
        // Default: centred cover, the old behaviour.
        let [x0, y0, x1, y1] = frame(size, rect, &prefs);
        assert!((x0 - (1. - x1)).abs() < 1e-5 && y0 == 0. && y1 == 1.);
        // Far left stops at the image's edge.
        prefs.position = [0, 500];
        assert_eq!(frame(size, rect, &prefs)[0], 0.);
        // Zoom shows a smaller part around the position.
        prefs.position = [500, 500];
        prefs.zoom = 200;
        let [x0, y0, x1, y1] = frame(size, rect, &prefs);
        assert!((x1 - x0 - 0.375).abs() < 1e-4 && (y1 - y0 - 0.5).abs() < 1e-4);
        // Dragging right shows more of the left; the frame never leaves.
        let moved = dragged(size, rect, &prefs, [500, 500], [300., 0.]);
        assert!(moved[0] < 500 && moved[1] == 500);
        let far = dragged(size, rect, &prefs, [500, 500], [1e6, 1e6]);
        let span = spans(size, rect, prefs.zoom);
        assert_eq!(far, [(span[0] * 500.).round() as u16, 250]);
        for v in [0, 37, 100] {
            assert_eq!(zoom_slider(slider_zoom(v)), v);
        }
        assert_eq!((slider_zoom(0), slider_zoom(100)), (100, MAX_ZOOM));
    }

    #[test]
    fn legibility_measures_the_part_of_the_image_the_window_shows() {
        let dir = tempfile::tempdir().unwrap();
        // Black on the left half, white on the right.
        let path = dir.path().join("split.png");
        image::RgbImage::from_fn(800, 400, |x, _| {
            image::Rgb([if x < 400 { 0 } else { 255 }; 3])
        })
        .save(&path)
        .unwrap();
        let mut app = crate::ui::app();
        install(app.world_mut(), dir.path());
        load(app.world_mut(), Some(path));
        wait_load(&mut app);
        let w = app.world_mut();
        w.resource_mut::<Appearance>().unwrap().aspect = Some(1.);
        let tones = |w: &World| {
            let state = w.resource::<Appearance>().unwrap();
            framed_tones(w, state, &state.prefs).unwrap()
        };
        let whole = tones(w);
        assert!(luminance(whole.light) > 0.9 && luminance(whole.dark) < 0.05);
        // Zoomed into the black half, nothing bright sits behind the panels.
        let state = w.resource_mut::<Appearance>().unwrap();
        (state.prefs.zoom, state.prefs.position) = (400, [100, 500]);
        let dark = tones(w);
        assert!(luminance(dark.light) < 0.05, "{dark:?}");
    }

    #[test]
    fn the_dominant_hue_is_one_the_image_has() {
        let image = |f: &dyn Fn(u32) -> [u8; 3]| {
            image::RgbaImage::from_fn(96, 96, |x, _| {
                let [r, g, b] = f(x);
                image::Rgba([r, g, b, 255])
            })
        };
        let hue = |c: Option<Color>| hue_chroma(c.unwrap()).0.to_degrees();
        // Mostly orange with some blue: orange, not the purple between.
        let mixed = image(&|x| {
            if x < 60 {
                [215, 100, 62]
            } else {
                [30, 105, 190]
            }
        });
        let h = hue(dominant_hue(&mixed));
        assert!((5. ..30.).contains(&h), "{h}");
        // A fine checker of the two never blends into purple.
        let checker = image(&|x| {
            if x % 4 < 2 {
                [215, 100, 62]
            } else {
                [30, 105, 190]
            }
        });
        let h = hue(dominant_hue(&checker));
        assert!(!(240. ..320.).contains(&h), "{h}");
        let teal = image(&|_| [20, 150, 140]);
        let h = hue(dominant_hue(&teal));
        assert!((165. ..185.).contains(&h), "{h}");
        assert_eq!(dominant_hue(&image(&|x| [x as u8; 3])), None);
    }

    #[test]
    fn theme_effects_redraw_in_the_themes_colours() {
        let dark = rndr_ui::Appearance::Dark;
        let (a, b) = (themed("medousa", dark), themed("solarized", dark));
        assert_ne!(a.color(Token::Accent), b.color(Token::Accent));
        for effect in Effect::ALL {
            let follows = !matches!(
                effect,
                Effect::Original | Effect::Pixelate | Effect::Grayscale
            );
            let differ = effect.filters(&a) != effect.filters(&b);
            assert_eq!(differ, follows, "{effect:?}");
        }
        // Tint keeps brightness up to a channel clipping at full, so a pale
        // wallpaper stays pale.
        let sky = Color::rgb(0.7, 0.8, 0.95);
        let toned = tinted(sky, a.color(Token::Accent), TINT);
        assert!((luma(toned) - luma(sky)).abs() < 0.08, "{toned:?}");
        // Halftone paper shows through light areas; dark areas fill with ink.
        let t = flat([255, 255, 255]).through(Effect::Halftone, &a);
        assert!((luma(t.light) - luma(paper(&a))).abs() < 0.02);
        let t = flat([0, 0, 0]).through(Effect::Halftone, &a);
        assert!(luma(t.dark) < 0.05);
    }

    #[test]
    fn every_effect_reads_over_white_and_black_wallpapers() {
        for swatch in crate::theme::swatches() {
            for appearance in [rndr_ui::Appearance::Dark, rndr_ui::Appearance::Light] {
                let theme = themed(&swatch.id, appearance);
                let tint = theme.color(Token::Navigation);
                for effect in Effect::ALL {
                    for raw in [flat([255; 3]), flat([0; 3])] {
                        let tones = raw.through(effect, &theme);
                        let r = glass(55).legible(&theme, tones, 1., tint);
                        let tag = format!("{} {appearance:?} {effect:?}", swatch.id);
                        assert_reads(&theme, tones, &r, &tag);
                    }
                }
            }
        }
    }

    #[test]
    fn solid_planes_are_left_alone() {
        let theme = themed("medousa", rndr_ui::Appearance::Dark);
        let prefs = Preferences::default();
        let solid = Recipes::resolve(&prefs, true, false);
        let tint = theme.color(Token::Navigation);
        assert_eq!(solid.legible(&theme, flat([255; 3]), 1., tint), solid);
    }

    #[test]
    fn terminal_palette_reads_on_every_themes_plane_and_keeps_hues_apart() {
        use crate::theme::{ratio, terminal_palette};
        for swatch in crate::theme::swatches() {
            for appearance in [rndr_ui::Appearance::Dark, rndr_ui::Appearance::Light] {
                let theme = themed(&swatch.id, appearance);
                let p = terminal_palette(&theme);
                let tag = format!("{} {appearance:?}", swatch.id);
                // The plane under default cells is the palette background.
                let fill = terminal_fill(&theme, 1.);
                assert_eq!(fill, p.background, "{tag}");
                assert!(ratio(p.foreground, p.background) >= 4.5, "{tag} text");
                for (i, c) in p.ansi.iter().enumerate() {
                    let min = match i {
                        0 => 1.,
                        8 => 3.,
                        _ => 4.5,
                    };
                    assert!(ratio(*c, p.background) >= min, "{tag} ansi {i}");
                }
                // Red, green, yellow, blue, magenta and cyan stay distinct.
                for a in 1..7 {
                    for b in a + 1..7 {
                        let (x, y) = (p.ansi[a], p.ansi[b]);
                        let d = (x.r - y.r).abs() + (x.g - y.g).abs() + (x.b - y.b).abs();
                        assert!(d > 0.12, "{tag} ansi {a} vs {b}: {d:.2}");
                    }
                }
            }
        }
        let high = UiTheme {
            contrast: Contrast::High,
            ..UiTheme::default()
        };
        assert_eq!(terminal_fill(&high, 0.5), rndr_core::tokens::MONO_SURFACE);
        assert_eq!(
            terminal_palette(&high),
            rndr_term::TerminalPalette::default()
        );
    }

    #[test]
    fn selection_and_popovers_follow_the_look() {
        let mut app = crate::ui::app();
        app.update();
        let w = app.world_mut();
        let alpha = |w: &World, token| {
            w.resource::<UiTheme>()
                .unwrap()
                .palette
                .color(rndr_ui::Appearance::Dark, token)
                .a
        };
        let glass = glass(55);
        apply_chrome(w, &glass);
        assert!(alpha(w, Token::Selected) < 1.);
        assert_eq!(alpha(w, Token::Overlay), OVERLAY_ALPHA);
        assert_eq!(
            w.resource::<rndr_ui::OverlayFrost>(),
            Some(&rndr_ui::OverlayFrost(OVERLAY_FROST))
        );
        let solid = Recipes::resolve(&Preferences::default(), true, false);
        apply_chrome(w, &solid);
        assert_eq!(
            (alpha(w, Token::Selected), alpha(w, Token::Overlay)),
            (1., 1.)
        );
        assert_eq!(
            w.resource::<rndr_ui::OverlayFrost>(),
            Some(&rndr_ui::OverlayFrost(0.))
        );
    }

    #[test]
    fn content_cards_rest_as_insets_until_given_another_fill() {
        use crate::native_style::{Surface, surface, surface_filled};
        let dir = tempfile::tempdir().unwrap();
        let mut app = crate::ui::app();
        app.update();
        load_test_wallpaper(&mut app, dir.path());
        let w = app.world_mut();
        let card = w.spawn((Layout::column(),));
        let raised = w.spawn((Layout::column(),));
        surface(w, card, Surface::Card);
        surface_filled(w, raised, Surface::Card, Token::Raised);
        let alpha = |w: &World, e| match w.get::<UiStyle>(e).unwrap().background {
            Some(UiColor::Explicit(c)) => c.a,
            other => panic!("{other:?}"),
        };
        edit(w, Edit::Finish(Finish::Glass));
        app.update();
        let w = app.world();
        let content = recipes(w, Color::BLACK).content_alpha;
        let a = alpha(w, card);
        assert!(a < 1. && a > content, "card {a}, content {content}");
        // A card asked to read as raised keeps that fill.
        assert_eq!(
            w.get::<UiStyle>(raised).unwrap().background,
            Some(UiColor::Token(Token::Raised))
        );
        edit(app.world_mut(), Edit::Finish(Finish::Solid));
        app.update();
        assert_eq!(alpha(app.world(), card), 1.);
        // Another fill set later is the caller's: the shell leaves it.
        crate::native_style::plane(app.world_mut(), card, Token::Selected);
        app.update();
        assert_eq!(
            app.world().get::<UiStyle>(card).unwrap().background,
            Some(UiColor::Token(Token::Selected))
        );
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
    fn bright_wallpaper_visual_acceptance() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bright.png");
        // A pale sky with a white band: the hardest case for light ink.
        image::RgbImage::from_fn(800, 400, |_, y| {
            image::Rgb(if (150..250).contains(&y) {
                [255, 255, 255]
            } else {
                [205, 225, 245]
            })
        })
        .save(&path)
        .unwrap();
        let mut app = crate::ui::app();
        app.update();
        select(app.world_mut(), SurfaceId::Workspace);
        install(app.world_mut(), dir.path());
        load(app.world_mut(), Some(path));
        wait_load(&mut app);
        edit(app.world_mut(), Edit::Finish(Finish::Glass));
        let state = app.world_mut().resource_mut::<Appearance>().unwrap();
        state.prefs.strength = 100;
        state.prefs.fade = 0;
        crate::ui::visual_tests::render_dark(&mut app, "wallpaper-bright-glass");
        assert!(legibility_boosted(app.world()));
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
            (Effect::Tint, Finish::Glass, "wallpaper-tint-glass"),
            (Effect::Dither, Finish::Frosted, "wallpaper-dither"),
            (Effect::Halftone, Finish::Glass, "wallpaper-halftone-glass"),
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
        // Theme effects recolour the exposed margin away from the original.
        for name in ["wallpaper-tint-glass", "wallpaper-halftone-glass"] {
            assert_ne!(
                original.get_pixel(3, 410),
                read(name).get_pixel(3, 410),
                "{name}"
            );
        }
    }
}

pub fn folder_autosave(w: &World) -> crate::code::folders::Autosave {
    w.resource::<Appearance>()
        .map(|s| s.prefs.folder_autosave)
        .unwrap_or_default()
}
pub fn set_folder_autosave(w: &mut World, mode: crate::code::folders::Autosave) {
    if let Some(s) = w.resource_mut::<Appearance>() {
        s.prefs.folder_autosave = mode;
        s.dirty = true;
    }
}
