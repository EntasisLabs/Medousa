//! Zooming a pane glides it between its slot and the whole desktop, and its
//! neighbours slide out of its way. Content reflows as it does when a split is
//! dragged, except a terminal: it keeps its full size while the frame around it
//! moves, so the shell is resized once.
use super::*;
use crate::native_style::anim;
use rndr_core::motion::{self, Prop};

/// Progress runs from 0 to this, in the units of an offset.
const WHOLE: f32 = 1000.;

/// One pane on its way to or from the whole desktop.
pub(super) struct Glide {
    group: u64,
    stage: Entity,
    /// Clips the pane while it moves.
    frame: Entity,
    progress: Entity,
    /// The whole desktop, which the pane fills when zoomed.
    full: Rect,
    from: Rect,
    to: Rect,
    /// The frame as of this update, which layout has yet to see.
    now: Rect,
    slot: Rect,
    neighbours: Vec<Neighbour>,
    /// The top left corner, with the traffic lights and the sidebar toggle.
    /// It holds still while headers move past it.
    corner: Rect,
}
/// A pane, or the sash beside it, that keeps its distance from the edge it
/// shares with the gliding one.
struct Neighbour {
    entity: Entity,
    row: bool,
    /// It comes before the gliding pane.
    before: bool,
}
impl Neighbour {
    fn edge(&self, r: Rect) -> f32 {
        match (self.row, self.before) {
            (true, true) => r.x,
            (true, false) => r.x + r.w,
            (false, true) => r.y,
            (false, false) => r.y + r.h,
        }
    }
}
/// A glide whose panes are still to be built.
pub(super) struct Start {
    group: u64,
    from: Rect,
}

/// The pane to glide when the desktop last drawn as `was` is drawn again.
pub(super) fn start(w: &World, s: &State, was: Option<(u64, Option<u64>)>) -> Option<Start> {
    let d = s.model.active();
    let group = match (was?, d.zoomed_group) {
        ((desktop, None), Some(group)) | ((desktop, Some(group)), None) if desktop == d.id => group,
        _ => return None,
    };
    // Offscreen renders have no clock, and show the panes where they belong.
    if motion::reduced_motion(w) || w.resource::<Time>().is_none_or(|t| t.delta.is_zero()) {
        return None;
    }
    path(&d.root, group).filter(|path| !path.is_empty())?;
    let shown = match &s.glide {
        Some(g) if g.group == group => g.frame,
        _ => {
            s.chrome
                .as_ref()?
                .groups
                .iter()
                .find(|g| g.id == group)?
                .root
        }
    };
    let from = *w.get::<Rect>(shown)?;
    (from.w > 0. && from.h > 0.).then_some(Start { group, from })
}

/// Build the pane over its neighbours, which keep their places around its
/// slot, and set them all moving.
pub(super) fn launch(w: &mut World, s: &mut State, body: Entity, start: Start) {
    let Start { group, from } = start;
    let root = s.model.active().root.clone();
    let zoomed = s.model.active().zoomed_group.is_some();
    let path = path(&root, group).unwrap_or_default();
    let stage = column(w, body);
    let under = column(w, stage);
    w.insert(under, Absolute::fill(0.));
    build(w, s, under, &without(&root, group), vec![]);
    let frame = column(w, stage);
    w.insert(frame, Absolute::fill(0.));
    let corner = if zoomed { vec![] } else { path.clone() };
    build(w, s, frame, &SplitNode::Group(group), corner);
    layout_propagate(w);
    let rect = |w: &World, e: Entity| w.get::<Rect>(e).copied().unwrap_or_default();
    let full = rect(w, stage);
    let splits: Vec<_> = (0..path.len())
        .filter_map(|at| {
            let splits = &s.chrome.as_ref()?.splits;
            Some(splits.iter().find(|(p, _)| *p == path[..at])?.1)
        })
        .collect();
    let slot = splits.last().map_or(full, |h| {
        let second = path[path.len() - 1];
        rect(w, if second { h.trailing } else { h.leading })
    });
    let to = if zoomed { full } else { slot };
    let mut neighbours = vec![];
    for (h, before) in splits.iter().zip(path) {
        let row = w.get::<Layout>(h.root).is_some_and(|l| l.axis == Axis::Row);
        let pane = if before { h.leading } else { h.trailing };
        neighbours.extend([pane, h.sash].map(|entity| Neighbour {
            entity,
            row,
            before,
        }));
    }
    let progress = w.spawn((Transform::IDENTITY,));
    motion::set(w, progress, Prop::X, 0.);
    motion::animate(w, progress, Prop::X, WHOLE, anim::MOVE);
    let toggles: Vec<_> = s.chrome.as_mut().map_or(vec![], |c| {
        c.groups
            .iter_mut()
            .filter_map(|g| g.toggle.take())
            .collect()
    });
    let lights = crate::ui::chrome::titlebar_overlay(w);
    let lights = lights.map_or(0., |band| (band.x + band.w - full.x).max(0.));
    let mut corner = Rect {
        w: lights,
        h: HEADER,
        ..full
    };
    for (i, toggle) in toggles.into_iter().enumerate() {
        if i > 0 {
            despawn(w, toggle);
            continue;
        }
        set_parent(w, toggle, stage);
        w.insert(
            toggle,
            Absolute {
                left: Some(lights + 4.),
                top: Some(4.),
                ..Default::default()
            },
        );
        // Its own width, and the gap after it.
        corner.w += HEADER - 8. + 2.;
    }
    let mut glide = Glide {
        group,
        stage,
        frame,
        progress,
        full,
        from,
        to,
        now: from,
        slot,
        neighbours,
        corner,
    };
    glide.place(w, s);
    s.glide = Some(glide);
}

/// Move the pane's frame on. Once it arrives the panes are built in place.
pub(super) fn advance(w: &mut World, s: &mut State) {
    let Some(mut glide) = s.glide.take() else {
        return;
    };
    if w.get::<Rect>(glide.stage) == Some(&glide.full) && !glide.place(w, s) {
        s.glide = Some(glide);
        return;
    }
    despawn(w, glide.progress);
    s.rendered.clear();
}
/// Padding that keeps a moving pane's header clear of the corner.
pub(super) fn clear(w: &mut World, s: &State, pane: &GroupView) -> Option<f32> {
    let glide = s.glide.as_ref()?;
    let corner = glide.corner;
    // A header rising to the corner moves aside on the way up.
    let left = |r: Rect| {
        let beside = ((corner.y + 2. * corner.h - r.y) / corner.h).clamp(0., 1.);
        (4. + beside * (corner.x + corner.w - r.x).max(0.)).round()
    };
    if glide.group == pane.id {
        return Some(left(glide.now));
    }
    let resting = *w.get::<Rect>(pane.root)?;
    let mut drawn = resting;
    let mut e = pane.root;
    while let Some(parent) = w.get::<Parent>(e) {
        e = parent.entity;
        if let Some(t) = w.get::<Transform>(e) {
            drawn.x += t.translate[0];
            drawn.y += t.translate[1];
        }
    }
    // Its tabs keep their room, and slide out of sight.
    let width = Size::Px(resting.w + left(drawn) - left(resting));
    if let Some(l) = w.get_mut::<Layout>(pane.header) {
        l.width = width;
    }
    Some(left(drawn))
}
/// Forget the glide; its panes are being replaced.
pub(super) fn stop(w: &mut World, s: &mut State) {
    if let Some(g) = s.glide.take() {
        despawn(w, g.progress);
    }
}

impl Glide {
    /// Put the frame where it belongs now. True once that is its destination.
    fn place(&mut self, w: &mut World, s: &State) -> bool {
        let t = motion::value(w, self.progress, Prop::X).map_or(1., |x| x / WHOLE);
        let (from, to, full) = (self.from, self.to, self.full);
        // Layout draws whole points, so everything moves by them.
        let mix = |a: f32, b: f32| (a + (b - a) * t).round();
        let (x, y) = (mix(from.x, to.x), mix(from.y, to.y));
        let now = Rect {
            x,
            y,
            w: mix(from.x + from.w, to.x + to.w) - x,
            h: mix(from.y + from.h, to.y + to.h) - y,
        };
        self.now = now;
        for n in &self.neighbours {
            let by = n.edge(now) - n.edge(self.slot);
            let (x, y) = if n.row { (by, 0.) } else { (0., by) };
            w.insert(n.entity, Transform::translate(x, y));
        }
        w.insert(
            self.frame,
            Absolute {
                left: Some(now.x - full.x),
                top: Some(now.y - full.y),
                ..Default::default()
            },
        );
        size(w, self.frame, now.w, now.h);
        let terminal = s.model.active().group(self.group).and_then(|g| g.active());
        let terminal = terminal.is_some_and(|t| matches!(t.resource, Resource::Terminal { .. }));
        let groups = s.chrome.as_ref().map(|c| &c.groups);
        let pane = groups.and_then(|g| g.iter().find(|g| g.id == self.group));
        if let Some(pane) = pane.filter(|_| terminal) {
            let corner = Absolute {
                left: Some(0.),
                top: Some(0.),
                ..Default::default()
            };
            w.insert(pane.root, corner);
            size(w, pane.root, full.w, full.h);
            // The header follows the frame, so its controls stay in reach.
            if let Some(l) = w.get_mut::<Layout>(pane.header) {
                l.width = Size::Px(now.w);
            }
        }
        frame_wake(w).wake();
        let left = [now.x - to.x, now.y - to.y, now.w - to.w, now.h - to.h];
        left.iter().all(|d| d.abs() < 1.)
    }
}
fn size(w: &mut World, e: Entity, width: f32, height: f32) {
    if let Some(l) = w.get_mut::<Layout>(e) {
        (l.width, l.height) = (Size::Px(width), Size::Px(height));
    }
}
/// Which side of each split leads to `group`.
fn path(node: &SplitNode, group: u64) -> Option<Vec<bool>> {
    match node {
        SplitNode::Group(id) => (*id == group).then(Vec::new),
        SplitNode::Split { first, second, .. } => [(false, first), (true, second)]
            .into_iter()
            .find_map(|(side, node)| {
                let mut rest = path(node, group)?;
                rest.insert(0, side);
                Some(rest)
            }),
    }
}
/// The same splits with `group`'s slot left empty.
fn without(node: &SplitNode, group: u64) -> SplitNode {
    match node {
        // No group is ever numbered 0, so nothing is built there.
        SplitNode::Group(id) => SplitNode::Group(if *id == group { 0 } else { *id }),
        SplitNode::Split {
            axis,
            ratio,
            first,
            second,
        } => SplitNode::Split {
            axis: *axis,
            ratio: *ratio,
            first: Box::new(without(first, group)),
            second: Box::new(without(second, group)),
        },
    }
}
