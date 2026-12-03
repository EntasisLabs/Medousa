//! Presentation-only controls for fenced blocks in a native chat MarkdownView.
use crate::native_style as visual;
use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag, TagEnd};
use rndr_core::*;
use rndr_ui::{
    Token, Typography, UiId,
    controls::{self, ButtonProps, ButtonVariant, HostIntent},
};
use std::{collections::BTreeMap, time::Duration};

const PREVIEW: usize = 12;
const COPY: u64 = 0x66656e01;
const WRAP: u64 = COPY + 1;
const FOLD: u64 = COPY + 2;

#[derive(Default)]
struct Slots {
    by_start: BTreeMap<usize, MarkdownSlot>,
    next: u64,
}
impl Component for Slots {}
struct Pending;
impl Component for Pending {}

pub(super) fn changed(w: &mut World, view: Entity) {
    let source = w.get::<MarkdownView>(view).unwrap().source();
    if w.has::<Slots>(view) || source.contains("```") || source.contains("~~~") {
        w.insert(view, Pending);
    }
}

// A replacement may move an existing host to a different source range. Keep
// the slot ID sequence, but let the new document claim fresh anchors.
pub(super) fn reset_anchors(w: &mut World, view: Entity) {
    if let Some(slots) = w.get_mut::<Slots>(view) {
        for (_, slot) in std::mem::take(&mut slots.by_start) {
            let _ = slot.detach(w);
        }
    }
}

#[derive(PartialEq)]
struct Fence {
    info: String,
    source: String,
}

// Use Markdown's own offsets and decoded payload. This keeps list/quote
// prefixes out of Copy and retains the newline preceding the closing fence.
fn fences(source: &str) -> BTreeMap<usize, Fence> {
    let mut result = BTreeMap::new();
    let mut current = None;
    for (event, range) in Parser::new_ext(
        source,
        pulldown_cmark::Options::ENABLE_TABLES
            | pulldown_cmark::Options::ENABLE_TASKLISTS
            | pulldown_cmark::Options::ENABLE_STRIKETHROUGH
            | pulldown_cmark::Options::ENABLE_MATH
            | pulldown_cmark::Options::ENABLE_WIKILINKS,
    )
    .into_offset_iter()
    {
        match event {
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) => {
                current = Some((
                    range.start,
                    Fence {
                        info: info.split_whitespace().next().unwrap_or("").to_owned(),
                        source: String::new(),
                    },
                ));
            }
            Event::Text(text) => {
                if let Some((_, f)) = &mut current {
                    // The parser skips the CR and emits the LF as a separate
                    // text event. Preserve the original ending on the clipboard.
                    if text.starts_with('\n') && source[..range.start].ends_with('\r') {
                        f.source.push('\r');
                    }
                    f.source.push_str(&text);
                }
            }
            Event::End(TagEnd::CodeBlock) => {
                if let Some((start, f)) = current.take() {
                    result.insert(start, f);
                }
            }
            _ => {}
        }
    }
    result
}

pub(crate) fn sync(w: &mut World) {
    for view in w.entities_with::<Pending>() {
        w.remove::<Pending>(view);
        let mut slots = w.remove::<Slots>(view).unwrap_or_default();
        let doc = w.get::<MarkdownView>(view).unwrap();
        let mut targets = fences(doc.source());
        let blocks: Vec<_> = doc
            .blocks()
            .iter()
            .enumerate()
            .filter_map(|(i, b)| {
                if b.kind != MarkdownKind::Code {
                    return None;
                }
                let start = doc.block_start(i)?;
                Some((start, i, targets.remove(&start)?))
            })
            .collect();
        slots.by_start.retain(|start, slot| {
            if slot.is_mounted(w) && blocks.iter().any(|(s, _, _)| s == start) {
                return true;
            }
            let _ = slot.detach(w);
            false
        });
        for (start, i, fence) in blocks {
            if let Some(slot) = slots.by_start.get(&start) {
                let card = w.get_mut::<Card>(slot.root).unwrap();
                if card.fence != fence {
                    if card.fence.info != fence.info {
                        card.wrap = None;
                    }
                    card.fence = fence;
                    card.metrics = None;
                }
                continue;
            }
            let expected = w.get::<MarkdownView>(view).unwrap().blocks()[i].clone();
            slots.next += 1;
            if let Ok(slot) = mount_markdown_slot(w, view, i, &expected, MarkdownSlotId(slots.next))
            {
                mount(w, slot.root, fence);
                slots.by_start.insert(start, slot);
            }
        }
        w.insert(view, slots);
    }
    let cards = w.entities_with::<Card>();
    if cards.is_empty() {
        return;
    }
    let style = w
        .resource::<rndr_ui::UiTheme>()
        .unwrap()
        .typography(Typography::Code);
    let theme = w.resource::<MarkdownTheme>().copied().unwrap_or_default();
    for root in cards {
        let mut c = w.remove::<Card>(root).unwrap();
        update(w, &mut c, root, &style, theme);
        w.insert(root, c);
    }
}

fn language(info: &str) -> &str {
    match info {
        "" | "plaintext" | "text" | "txt" => "Plain text",
        "bash" => "Bash",
        "sh" | "shell" => "Shell",
        "zsh" => "Zsh",
        "rust" | "rs" => "Rust",
        "js" | "javascript" => "JavaScript",
        "ts" | "typescript" => "TypeScript",
        "py" | "python" => "Python",
        "json" => "JSON",
        "yaml" | "yml" => "YAML",
        "toml" => "TOML",
        "html" => "HTML",
        "css" => "CSS",
        "sql" => "SQL",
        "log" => "Log",
        other => other,
    }
}
fn default_wrap(f: &Fence) -> bool {
    matches!(
        f.info.as_str(),
        "" | "text" | "txt" | "plaintext" | "log" | "console" | "output"
    ) && !f.source.contains(['│', '├', '└', '┌', '┬', '─'])
}

#[derive(PartialEq)]
struct Metrics {
    width: f32,
    style: TextStyle,
    theme: MarkdownTheme,
}
struct Card {
    fence: Fence,
    header_label: Entity,
    header: Entity,
    scroll: Entity,
    code: Entity,
    wrap_control: Entity,
    footer_parent: Entity,
    wrap: Option<bool>,
    expanded: bool,
    copied_until: Option<Duration>,
    metrics: Option<Metrics>,
}
impl Component for Card {}
/// The whole code block `e` is in, folded lines included.
pub(super) fn source_of(w: &World, e: Entity) -> Option<String> {
    w.get::<Card>(e).map(|c| c.fence.source.clone())
}
struct Owner(Entity);
impl Component for Owner {}

fn node(w: &mut World, p: Entity, l: Layout) -> Entity {
    let e = w.spawn((l,));
    set_parent(w, e, p);
    e
}
fn button(w: &mut World, parent: Entity, root: Entity, id: u64, name: &str) -> Entity {
    let mut props = ButtonProps::new(name, HostIntent::Command(id));
    props.variant = ButtonVariant::Quiet;
    let h = controls::Button::mount(w, parent, UiId(id), props).unwrap();
    w.insert(h.root, Owner(root));
    w.insert(
        h.label,
        rndr_ui::UiStyle {
            typography: Some(Typography::Caption),
            foreground: Some(Token::Secondary.into()),
            ..Default::default()
        },
    );
    let l = w.get_mut::<Layout>(h.root).unwrap();
    l.height = Size::Px(26.);
    l.width = if id == WRAP {
        Size::Px(70.)
    } else {
        Size::Fill
    };
    h.root
}
fn copy_icon(w: &mut World, parent: Entity, root: Entity, copied: bool) {
    let name = if copied { "Copied" } else { "Copy code" };
    let h = visual::icon_action(
        w,
        parent,
        COPY,
        if copied { Icon::Check } else { Icon::Copy },
        name,
        true,
    );
    let l = w.get_mut::<Layout>(h.root).unwrap();
    l.width = Size::Px(23.);
    l.height = Size::Px(24.);
    w.insert(h.label, visual::IconSize(14.));
    w.insert(h.root, Owner(root));
}

fn mount(w: &mut World, root: Entity, fence: Fence) {
    let panel = node(
        w,
        root,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            ..Layout::column()
        },
    );
    visual::plane(w, panel, Token::Raised);
    w.insert(panel, Radius(11.));
    w.insert(
        panel,
        Border {
            width: 1.,
            color: visual::color(w, Token::SubtleStroke),
        },
    );
    w.insert(panel, visual::SemanticBorder(Token::SubtleStroke));
    w.insert(
        panel,
        Padding {
            left: TEXT_ORIGIN_X,
            right: TEXT_ORIGIN_X,
            top: 4.,
            bottom: 9.,
        },
    );
    let header = node(
        w,
        panel,
        Layout {
            width: Size::Fill,
            height: Size::Px(28.),
            ..Layout::row()
        },
    );
    w.insert(
        header,
        Align {
            items: Items::Center,
            justify: Justify::Start,
        },
    );
    let header_label =
        rndr_ui::text(w, header, language(&fence.info), Typography::Caption).unwrap();
    let wrap_control = button(w, header, root, WRAP, "Wrap lines");
    copy_icon(w, header, root, false);
    let scroll = node(
        w,
        panel,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            ..Layout::column()
        },
    );
    let code = rndr_ui::text(w, scroll, "", Typography::Code).unwrap();
    w.insert(code, Selectable::default());
    let footer_parent = node(
        w,
        panel,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            ..Layout::column()
        },
    );
    w.insert(
        root,
        Card {
            wrap: None,
            fence,
            expanded: false,
            header_label,
            header,
            scroll,
            code,
            footer_parent,
            wrap_control,
            copied_until: None,
            metrics: None,
        },
    );
}

fn visible(w: &mut World, e: Entity, on: bool) {
    if on {
        w.remove::<Hidden>(e);
    } else {
        w.insert(e, Hidden);
    }
}
fn update(w: &mut World, c: &mut Card, root: Entity, style: &TextStyle, theme: MarkdownTheme) {
    let now = w.resource::<Time>().map(|t| t.now).unwrap_or_default();
    if c.copied_until.is_some_and(|t| now >= t) {
        c.copied_until = None;
        copy_icon(w, c.header, root, false);
    }
    let Some(rect) = w.get::<Rect>(c.scroll) else {
        return;
    };
    let width = rect.w;
    if width < 1. {
        return;
    }
    if c.metrics
        .as_ref()
        .is_some_and(|m| m.width == width && m.style == *style && m.theme == theme)
    {
        return;
    }
    let metrics = Metrics {
        width,
        style: style.clone(),
        theme,
    };
    let normalized;
    let display = if c.fence.source.contains("\r\n") {
        normalized = c.fence.source.replace("\r\n", "\n");
        normalized.as_str()
    } else {
        c.fence.source.as_str()
    };
    let plain = display.strip_suffix('\n').unwrap_or(display);
    let count = plain.split('\n').count();
    let shown = if !c.expanded {
        plain
            .match_indices('\n')
            .nth(PREVIEW - 1)
            .map_or(plain, |(at, _)| &plain[..at])
    } else {
        plain
    };
    let engine = text_engine(w);
    let spans = if matches!(language(&c.fence.info), "Plain text" | "Log") {
        Vec::new()
    } else {
        code_spans(
            shown,
            CodeLanguage::from_info(&c.fence.info),
            &theme.code_palette(),
        )
    };
    let natural = engine.measure(shown, style, &spans, f32::INFINITY);
    let overflow = natural.width.ceil() > width;
    let wrap = c.wrap.unwrap_or_else(|| default_wrap(&c.fence));
    let measure = if wrap && overflow {
        engine.measure(shown, style, &spans, width)
    } else {
        natural
    };
    let height = measure.height.ceil().max(engine.line_height(style).ceil());
    let unwrapped = overflow && !wrap;
    w.get_mut::<Layout>(c.scroll).unwrap().height = Size::Px(height);
    if unwrapped {
        if !w.has::<Scroll>(c.scroll) {
            w.insert(c.scroll, Scroll::default());
        }
    } else {
        w.remove::<Scroll>(c.scroll);
    }
    let layout = w.get_mut::<Layout>(c.code).unwrap();
    layout.width = if unwrapped {
        Size::Px(natural.width.ceil() + 1.)
    } else {
        Size::Fill
    };
    layout.height = Size::Px(height);
    w.get_mut::<Label>(c.code).unwrap().text = shown.into();
    w.insert(c.code, Spans { runs: spans });
    w.get_mut::<Label>(c.header_label).unwrap().text = language(&c.fence.info).into();
    visible(w, c.wrap_control, overflow);
    if overflow {
        button(
            w,
            c.header,
            root,
            WRAP,
            if wrap { "Unwrap" } else { "Wrap lines" },
        );
    }
    visible(w, c.footer_parent, count > PREVIEW);
    if count > PREVIEW {
        let label = if c.expanded {
            "Show fewer lines".into()
        } else {
            format!("Show all {count} lines")
        };
        button(w, c.footer_parent, root, FOLD, &label);
    }
    c.metrics = Some(metrics);
}

pub(super) fn action(w: &mut World, intent: &ActionIntent) -> bool {
    let Some(&Owner(root)) = w.get::<Owner>(intent.entity) else {
        return false;
    };
    let Some(HostIntent::Command(cmd)) = controls::host_intent(w, intent) else {
        return false;
    };
    let Some(mut c) = w.remove::<Card>(root) else {
        return false;
    };
    match cmd {
        COPY => {
            let value = c.fence.source.clone();
            let clipboard = w.resource_mut::<Clipboard>();
            if let Some(clipboard) = clipboard {
                clipboard.text = value;
                clipboard.html.clear();
                clipboard.dirty = true;
            } else {
                w.insert_resource(Clipboard {
                    text: value,
                    dirty: true,
                    ..Default::default()
                });
            }
            copy_icon(w, c.header, root, true);
            c.copied_until = Some(
                w.resource::<Time>().map(|t| t.now).unwrap_or_default()
                    + Duration::from_millis(1500),
            );
        }
        WRAP => {
            c.wrap = Some(!c.wrap.unwrap_or_else(|| default_wrap(&c.fence)));
            c.metrics = None;
        }
        FOLD => {
            c.expanded = !c.expanded;
            c.metrics = None;
        }
        _ => unreachable!("code card command"),
    }
    w.insert(root, c);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click(w: &mut World, e: Entity) {
        let name = w.get::<Button>(e).unwrap().action.clone();
        assert!(action(w, &ActionIntent { entity: e, name }));
    }
    fn settle(app: &mut App) {
        for _ in 0..10 {
            app.update();
        }
    }
    #[test]
    fn quoted_fence_preserves_crlf_and_indentation_on_copy() {
        let parsed = fences("> ~~~bash\r\n>   cd repo\r\n>   ls\r\n> ~~~");
        assert_eq!(
            parsed.values().next().unwrap().source,
            "  cd repo\r\n  ls\r\n"
        );
    }

    #[test]
    fn fences_keep_source_copy_and_independent_wrap_and_fold() {
        let mut app = App::new();
        app.add_plugin(rndr_ui::UiPlugin);
        app.add_plugin(MarkdownPlugin);
        app.add_system(Schedule::PostUpdate, sync);
        app.world_mut().insert_resource(Viewport::new(360., 600.));
        let source = (0..15).map(|i| format!("  line {i}\n")).collect::<String>();
        let long = "cargo test ".repeat(24);
        let markdown =
            format!("Example\n\n~~~~bash\n{long}\n{source}~~~~\n\n> ```text\n> another\n> ```");
        let view = markdown_view(app.world_mut(), &markdown);
        changed(app.world_mut(), view);
        settle(&mut app);
        let slots = &app.world().get::<Slots>(view).unwrap().by_start;
        assert_eq!(slots.len(), 2);
        let root = slots.values().next().unwrap().root;
        let c = app.world().get::<Card>(root).unwrap();
        assert_eq!(c.fence.source, format!("{long}\n{source}"));
        assert_eq!(
            app.world()
                .get::<Label>(c.code)
                .unwrap()
                .text
                .lines()
                .count(),
            PREVIEW
        );
        assert!(app.world().has::<Scroll>(c.scroll));
        let (wrap, fold, copy) = (
            c.wrap_control,
            children_of(app.world(), c.footer_parent)[0],
            *children_of(app.world(), c.header).last().unwrap(),
        );
        click(app.world_mut(), wrap);
        click(app.world_mut(), fold);
        click(app.world_mut(), copy);
        settle(&mut app);
        let c = app.world().get::<Card>(root).unwrap();
        assert!(!app.world().has::<Scroll>(c.scroll));
        assert_eq!(
            app.world()
                .get::<Label>(c.code)
                .unwrap()
                .text
                .lines()
                .count(),
            16
        );
        assert_eq!(
            app.world().resource::<Clipboard>().unwrap().text,
            format!("{long}\n{source}")
        );
        app.world_mut()
            .get_mut::<MarkdownView>(view)
            .unwrap()
            .push_str("\n\nMore prose");
        changed(app.world_mut(), view);
        settle(&mut app);
        assert!(app.world().get::<Card>(root).unwrap().expanded);
    }
}
