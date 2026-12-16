//! A unique board per case. Never accept an external name or fetch a payload.
use super::timer::continuous;
use objc2::{msg_send, rc::Retained, runtime::ProtocolObject};
use objc2_app_kit::{
    NSPasteboard, NSPasteboardContentsOptions, NSPasteboardItem, NSPasteboardWriting,
};
use objc2_foundation::{NSArray, NSData, NSString, NSUUID};
use std::time::Duration;

const CONCEALED: &str = "org.nspasteboard.ConcealedType";
const TRANSIENT: &str = "org.nspasteboard.TransientType";
const TEXT: &str = "public.utf8-plain-text";
const SENTINEL: &[u8] = b"Keylet public test sentinel";

pub(super) struct Board(Retained<NSPasteboard>);

impl Drop for Board {
    fn drop(&mut self) {
        // SAFETY: NSPasteboard.h declares -(oneway void)releaseGlobally. The binding
        // skips oneway methods. Only the creator releases its unique test board.
        unsafe {
            let _: () = msg_send![&*self.0, releaseGlobally];
        }
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Cleanup {
    Cleared,
    Replaced,
    Unknown,
}

pub(super) struct Ticket {
    generation: isize,
    marker: String,
}

#[derive(Debug, PartialEq)]
struct Snapshot {
    generation: isize,
    items: Vec<Vec<String>>,
}

fn types(item: &NSPasteboardItem) -> Vec<String> {
    let names = item.types();
    let mut result: Vec<_> = (0..names.count())
        .map(|i| names.objectAtIndex(i).to_string())
        .collect();
    result.sort();
    result
}

fn expected(marker: &str) -> Vec<String> {
    let mut names = [CONCEALED, TRANSIENT, marker, TEXT].map(str::to_owned);
    names.sort();
    names.into()
}

fn marked_item(marker: &str) -> Retained<NSPasteboardItem> {
    let item = NSPasteboardItem::new();
    let empty = NSData::new();
    for ty in [CONCEALED, TRANSIENT, marker] {
        let name = NSString::from_str(ty);
        assert!(item.setData_forType(&empty, &name), "failed to set {ty}");
        // Check only the unpublished object. Ownership checks use types alone.
        let data = item.dataForType(&name).expect("missing local marker");
        assert_eq!(data.length(), 0, "marker should carry no data");
    }
    let text = NSData::with_bytes(SENTINEL);
    assert!(
        item.setData_forType(&text, &NSString::from_str(TEXT)),
        "cannot add sentinel"
    );
    assert_eq!(types(&item), expected(marker), "unexpected local types");
    item
}

impl Board {
    pub(super) fn new() -> Self {
        Self(NSPasteboard::pasteboardWithUniqueName())
    }

    fn sample(&self) -> Option<Snapshot> {
        let generation = self.0.changeCount();
        let entries = self.0.pasteboardItems()?;
        let items = (0..entries.count())
            .map(|i| types(&entries.objectAtIndex(i)))
            .collect();
        (generation == self.0.changeCount()).then_some(Snapshot { generation, items })
    }

    fn prepare(&self) -> isize {
        let before = self.0.changeCount();
        let options = NSPasteboardContentsOptions::CurrentHostOnly;
        assert_eq!(options.0, 1, "unexpected host-only option");
        let g = self.0.prepareForNewContentsWithOptions(options);
        let after = self.0.changeCount();
        println!("hostOnly=1 prepare before={before} returned={g} after={after}");
        assert_ne!(before, g, "prepare did not advance the generation");
        assert_eq!(g, after, "prepare returned a different generation");
        g
    }

    fn write(&self, item: &NSPasteboardItem, deadline: Option<Duration>) -> isize {
        let objects: Retained<NSArray<ProtocolObject<dyn NSPasteboardWriting>>> =
            NSArray::from_slice(&[ProtocolObject::from_ref(item)]);
        let within_limit = || deadline.is_none_or(|d| continuous().is_some_and(|now| now < d));
        assert!(within_limit(), "expired before prepare");
        let g = self.prepare();
        assert!(within_limit(), "expired before write");
        let pre = self.0.changeCount();
        assert_eq!(pre, g, "generation changed before write");
        let ok = self.0.writeObjects(&objects);
        let post = self.0.changeCount();
        println!("write before={pre} returned={ok} after={post}");
        assert!(ok, "writeObjects failed");
        assert_eq!(g, post, "write advanced the generation");
        g
    }

    pub(super) fn publish(&self, deadline: Option<Duration>) -> Ticket {
        let marker = format!(
            "org.keylet.probe.{}",
            NSUUID::UUID().UUIDString().to_string().to_ascii_lowercase()
        );
        let generation = self.write(&marked_item(&marker), deadline);
        let snapshot = self.sample().expect("unstable or unreadable publication");
        assert_eq!(
            snapshot.generation, generation,
            "generation changed during publication"
        );
        assert_eq!(
            snapshot.items,
            [expected(&marker)],
            "expected exactly one four-type item"
        );
        Ticket { generation, marker }
    }

    pub(super) fn clean(&self, ticket: &Ticket, confirmed: bool) -> Cleanup {
        let Some(s) = self.sample() else {
            return Cleanup::Unknown;
        };
        let [item] = s.items.as_slice() else {
            return Cleanup::Unknown;
        };
        if s.generation != ticket.generation {
            return if confirmed && !item.is_empty() && !item.contains(&ticket.marker) {
                Cleanup::Replaced
            } else {
                Cleanup::Unknown
            };
        }
        if *item != expected(&ticket.marker) || self.0.changeCount() != ticket.generation {
            return Cleanup::Unknown;
        }
        let cleared = self.0.clearContents();
        let after = self.sample();
        println!(
            "clear before={} returned={cleared} after={after:?}",
            ticket.generation
        );
        if cleared != ticket.generation
            && after
                == Some(Snapshot {
                    generation: cleared,
                    items: vec![],
                })
        {
            Cleanup::Cleared
        } else {
            Cleanup::Unknown
        }
    }
}

pub(super) fn ownership() {
    let board = Board::new();
    let first = board.publish(None);
    assert_eq!(
        board.clean(&first, true),
        Cleanup::Cleared,
        "failed to verify empty board"
    );
    println!("PASS single-item publication and verified clear");

    let old = board.publish(None);
    let new = board.publish(None);
    assert_ne!(old.marker, new.marker, "marker reused");
    let replacement = board.sample().expect("missing replacement");
    assert_eq!(
        board.clean(&old, false),
        Cleanup::Unknown,
        "writer changed during commit"
    );
    assert_eq!(
        board.clean(&old, true),
        Cleanup::Replaced,
        "writer changed after confirmation"
    );
    assert_eq!(
        board.sample(),
        Some(replacement),
        "replacement was disturbed"
    );
    println!("PASS replacement before and after confirmation");

    let replay = board.write(&marked_item(&new.marker), None);
    let replayed = board.sample().expect("missing replay");
    assert_eq!(replayed.generation, replay, "replay generation");
    assert_eq!(
        replayed.items,
        [expected(&new.marker)],
        "replay marker missing"
    );
    assert_eq!(
        board.clean(&new, true),
        Cleanup::Unknown,
        "adopted a replay"
    );
    assert_eq!(board.sample(), Some(replayed), "replay was disturbed");
    println!("PASS original marker on a new generation");

    let ticket = board.publish(None);
    let extra = marked_item("org.keylet.probe.extra");
    let objects: Retained<NSArray<ProtocolObject<dyn NSPasteboardWriting>>> =
        NSArray::from_slice(&[ProtocolObject::from_ref(&*extra)]);
    assert!(
        board.0.writeObjects(&objects),
        "could not append a second item"
    );
    let two = board.sample().expect("missing extra item");
    assert_eq!(two.items.len(), 2, "expected two items");
    assert_eq!(
        board.clean(&ticket, true),
        Cleanup::Unknown,
        "accepted multiple items"
    );
    assert_eq!(board.sample(), Some(two), "multiple items were disturbed");
    println!("PASS multiple items rejected");
}
