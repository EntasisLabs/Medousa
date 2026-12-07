//! Reviews redraws whole: every row, tab and file is new each time. Things
//! that matter across a redraw carry a [`Keyed`] name; one that was on
//! screen before flies from where it was to where it is now, and one that
//! wasn't fades in. Reduced motion is honoured by RNDR's own motion.
use rndr_core::motion::{self, Prop, Transition};
use rndr_core::*;
use std::collections::HashMap;

/// A name that holds across redraws.
#[derive(Clone, Debug)]
pub(super) struct Keyed(pub String);
impl Component for Keyed {}

/// Where each named thing was drawn, before a redraw.
#[derive(Clone, Copy)]
pub(super) struct Was {
    rect: Rect,
    translate: [f32; 2],
    fill: Option<Color>,
    corners: Option<Corners>,
}
pub(super) type Places = HashMap<String, Was>;

pub(super) fn key(w: &mut World, e: Entity, name: impl Into<String>) {
    w.insert(e, Keyed(name.into()));
}

/// Records where named things are drawn now, from the last layout. Things
/// not yet laid out are left out: they have nowhere to come from.
pub(super) fn places(w: &World) -> Places {
    w.query::<Keyed>()
        .into_iter()
        .filter_map(|(e, k)| {
            let rect = *w.get::<Rect>(e)?;
            (rect.w > 0. && rect.h > 0.).then(|| {
                (
                    k.0.clone(),
                    Was {
                        rect,
                        translate: w.get::<Transform>(e).map_or([0., 0.], |t| t.translate),
                        fill: w.get::<Color>(e).copied(),
                        corners: w.get::<Corners>(e).copied(),
                    },
                )
            })
        })
        .collect()
}

/// After a redraw: what moved flies from its old place, what's new fades
/// in. The first draw, with nothing before it, stays still.
pub(super) fn settle(w: &mut World, before: &Places) {
    if before.is_empty() {
        return;
    }
    let anim = Transition::fade().anim;
    // Without movement, what stayed stays put; what's new still fades.
    let still = motion::reduced_motion(w);
    let now: Vec<_> = w
        .query::<Keyed>()
        .into_iter()
        .map(|(e, k)| (e, k.0.clone()))
        .collect();
    for (e, name) in now {
        match before.get(&name) {
            Some(_) if still => {}
            Some(was) => {
                // A stand-in at the old place: `fly` reads it once.
                let ghost = w.spawn((Rect {
                    x: was.rect.x + was.translate[0],
                    y: was.rect.y + was.translate[1],
                    ..was.rect
                },));
                if let Some(fill) = was.fill {
                    w.insert(ghost, fill);
                }
                if let Some(corners) = was.corners {
                    w.insert(ghost, corners);
                }
                motion::fly(w, ghost, e, anim);
                despawn(w, ghost);
            }
            None => {
                motion::set(w, e, Prop::Opacity, 0.);
                motion::animate(w, e, Prop::Opacity, 1., anim);
            }
        }
    }
}
