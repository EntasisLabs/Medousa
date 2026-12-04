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
    for (h, second) in splits.iter().zip(&path) {
        let neighbour = if *second { h.leading } else { h.trailing };
        let row = w.get::<Layout>(h.root).is_some_and(|l| l.axis == Axis::Row);
        // The neighbour keeps its distance from the edge it shares.
        let edge = |r: Rect| match (row, *second) {
            (true, true) => r.x,
            (true, false) => r.x + r.w,
            (false, true) => r.y,
            (false, false) => r.y + r.h,
        };
        let prop = if row { Prop::X } else { Prop::Y };
        for e in [neighbour, h.sash] {
            motion::set(w, e, prop, edge(from) - edge(slot));
            motion::animate(w, e, prop, edge(to) - edge(slot), anim::MOVE);
        }
    }
    let progress = w.spawn((Transform::IDENTITY,));
    motion::set(w, progress, Prop::X, 0.);
    motion::animate(w, progress, Prop::X, WHOLE, anim::MOVE);
    let glide = Glide {
        group,
        stage,
        frame,
        progress,
        full,
        from,
        to,
    };
    glide.place(w, s);
    s.glide = Some(glide);
}

/// Move the pane's frame on. Once it arrives the panes are built in place.
pub(super) fn advance(w: &mut World, s: &mut State) {
    let Some(glide) = s.glide.take() else {
        return;
    };
    if w.get::<Rect>(glide.stage) == Some(&glide.full) && !glide.place(w, s) {
        s.glide = Some(glide);
        return;
    }
    despawn(w, glide.progress);
    s.rendered.clear();
}
/// Forget the glide; its panes are being replaced.
pub(super) fn stop(w: &mut World, s: &mut State) {
    if let Some(g) = s.glide.take() {
        despawn(w, g.progress);
    }
}

impl Glide {
    /// Put the frame where it belongs now. True once that is its destination.
    fn place(&self, w: &mut World, s: &State) -> bool {
        let t = motion::value(w, self.progress, Prop::X).map_or(1., |x| x / WHOLE);
        let (from, to, full) = (self.from, self.to, self.full);
        let mix = |a: f32, b: f32| a + (b - a) * t;
        let now = Rect {
            x: mix(from.x, to.x),
            y: mix(from.y, to.y),
            w: mix(from.w, to.w),
            h: mix(from.h, to.h),
        };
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
        left.iter().all(|d| d.abs() < 0.5)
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
