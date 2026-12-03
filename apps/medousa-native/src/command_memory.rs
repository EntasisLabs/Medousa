//! What ⌘K remembers on this device, per workshop: four pinned slots and how
//! often each thing is chosen.
use super::{
    command_catalog::{Target, destination},
    *,
};
use crate::multiplexer_storage::{Store, load};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::Arc};

pub(super) const SLOTS: usize = 4;
/// Counted things before the oldest habits fade.
const COUNTED: usize = 400;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Pin {
    key: String,
    pub title: String,
}
impl Pin {
    /// What it opens; a pin from a newer build may mean nothing here.
    pub fn target(&self) -> Option<Target> {
        let (kind, id) = self.key.split_once(':')?;
        Some(match kind {
            "chat" => Target::Chat(id.into()),
            "note" => Target::Note(id.into()),
            "bot" => Target::Bot(id.into()),
            "desktop" => Target::Desktop(id.parse().ok()?),
            "go" => Target::Go(destination(id)?),
            _ => return None,
        })
    }
}
/// How a target is remembered.
fn key(target: &Target) -> String {
    match target {
        Target::Chat(id) => format!("chat:{id}"),
        Target::Note(path) => format!("note:{path}"),
        Target::Bot(id) => format!("bot:{id}"),
        Target::Desktop(id) => format!("desktop:{id}"),
        Target::Go(surface) => format!("go:{surface:?}"),
        other => format!("do:{other:?}"),
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Shop {
    pins: [Option<Pin>; SLOTS],
    used: HashMap<String, u32>,
}
#[derive(Default)]
struct Memory {
    store: Option<Arc<Store>>,
    shops: HashMap<String, Shop>,
}

/// Remember across launches. Without this, or when the file can't be read, it
/// lasts until the window closes and the file is left alone.
pub(crate) fn install(world: &mut World, path: std::path::PathBuf) -> Option<Arc<Store>> {
    let read = load(&path).and_then(|v| {
        v.map(serde_json::from_value::<HashMap<String, Shop>>)
            .transpose()
            .map_err(|e| e.to_string())
    });
    let memory = match read {
        Ok(shops) => Memory {
            store: Some(Arc::new(Store::new(path))),
            shops: shops.unwrap_or_default(),
        },
        Err(error) => {
            eprintln!("Pins were not restored: {error}");
            Memory::default()
        }
    };
    let store = memory.store.clone();
    world.insert_resource(memory);
    store
}

fn workshop(world: &World) -> String {
    crate::workshops::owner(world, None).unwrap_or_default()
}
fn read<T: Default>(world: &World, f: impl FnOnce(&Shop) -> T) -> T {
    let name = workshop(world);
    world
        .resource::<Memory>()
        .and_then(|m| m.shops.get(&name))
        .map(f)
        .unwrap_or_default()
}
fn change(world: &mut World, f: impl FnOnce(&mut Shop)) {
    let name = workshop(world);
    if world.resource::<Memory>().is_none() {
        world.insert_resource(Memory::default());
    }
    let memory = world.resource_mut::<Memory>().unwrap();
    f(memory.shops.entry(name).or_default());
    if let Some(store) = &memory.store
        && let Ok(value) = serde_json::to_value(&memory.shops)
    {
        store.queue(value);
    }
}

pub(super) fn pins(world: &World) -> [Option<Pin>; SLOTS] {
    read(world, |s| s.pins.clone())
}
pub(super) fn pinnable(target: &Target) -> bool {
    let pin = Pin {
        key: key(target),
        title: String::new(),
    };
    pin.target().is_some()
}
pub(super) fn slot(world: &World, target: &Target) -> Option<usize> {
    let key = key(target);
    pins(world)
        .iter()
        .position(|p| p.as_ref().is_some_and(|p| p.key == key))
}
/// Unpin `target`, or pin it in the first free slot. The first slot gives way
/// when all are taken.
pub(super) fn toggle(world: &mut World, target: &Target, title: &str) {
    if !pinnable(target) {
        return;
    }
    let pin = Pin {
        key: key(target),
        title: title.into(),
    };
    let held = slot(world, target);
    change(world, |s| match held {
        Some(slot) => s.pins[slot] = None,
        None => {
            let free = s.pins.iter().position(Option::is_none).unwrap_or(0);
            s.pins[free] = Some(pin);
        }
    });
}
pub(super) fn clear(world: &mut World) {
    change(world, |s| s.pins = Default::default());
}

pub(super) fn used(world: &mut World, target: &Target) {
    let key = key(target);
    change(world, |s| {
        let n = s.used.entry(key).or_default();
        *n = n.saturating_add(1);
        while s.used.len() > COUNTED {
            s.used.retain(|_, n| {
                *n /= 2;
                *n > 0
            });
        }
    });
}
/// How far habit lifts each target in a search.
pub(super) fn habit(world: &World) -> impl Fn(&Target) -> f32 + use<> {
    let used = read(world, |s| s.used.clone());
    move |target| {
        let n = used.get(&key(target)).copied().unwrap_or(0);
        ((n as f32 + 1.).log2() * 12.).min(40.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_fill_free_slots_then_replace_the_first() {
        let mut world = World::new();
        let note = |n: usize| Target::Note(format!("a:{n}.md"));
        for n in 0..4 {
            toggle(&mut world, &note(n), "Note");
        }
        toggle(&mut world, &note(1), "Note");
        assert_eq!(slot(&world, &note(1)), None);
        toggle(&mut world, &note(4), "Note");
        assert_eq!(slot(&world, &note(4)), Some(1));
        toggle(&mut world, &note(5), "Note");
        assert_eq!(slot(&world, &note(5)), Some(0));
        let first = pins(&world)[0].clone().unwrap();
        assert_eq!(first.target(), Some(note(5)));
        // An action isn't a place to return to.
        toggle(&mut world, &Target::NewChat, "New chat");
        assert_eq!(slot(&world, &Target::NewChat), None);
    }

    #[test]
    fn pins_and_habits_survive_a_restart_and_a_bad_file_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pins.json");
        let chat = Target::Chat("alpha".into());
        let mut world = World::new();
        let store = install(&mut world, path.clone()).unwrap();
        toggle(&mut world, &chat, "Alpha");
        used(&mut world, &chat);
        store.flush(std::time::Duration::from_secs(3)).unwrap();
        let mut world = World::new();
        install(&mut world, path.clone());
        assert_eq!(slot(&world, &chat), Some(0));
        assert_eq!(habit(&world)(&chat), 12.);
        assert_eq!(habit(&world)(&Target::NewChat), 0.);

        std::fs::write(&path, "[]").unwrap();
        let mut world = World::new();
        assert!(install(&mut world, path.clone()).is_none());
        toggle(&mut world, &chat, "Alpha");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[]");
    }
}
