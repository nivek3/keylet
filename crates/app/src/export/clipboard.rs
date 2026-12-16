//! Exactly one write. Metadata can establish ownership, never recover the payload.
use super::{Error, Result};
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_app_kit::{
    NSPasteboard, NSPasteboardContentsOptions, NSPasteboardItem, NSPasteboardWriting,
};
use objc2_foundation::{NSArray, NSData, NSString, NSUUID};
use std::time::Duration;

const FLAGS: [&str; 2] = [
    "org.nspasteboard.ConcealedType",
    "org.nspasteboard.TransientType",
];
const TEXT: &str = "public.utf8-plain-text";

pub(super) trait Board {
    type Item;
    fn assemble(&self, marker: &str, bytes: &[u8]) -> Result<Self::Item>;
    fn prepare_local(&self) -> isize;
    fn count(&self) -> isize;
    fn write(&self, item: &Self::Item) -> bool;
    fn metadata(&self) -> Option<Vec<Vec<String>>>;
    fn clear(&self) -> isize;
}

pub(super) struct PrivateKeyClipboard(Retained<NSPasteboard>);

impl PrivateKeyClipboard {
    pub fn open() -> Result<Self> {
        if !crate::lab::ENABLED {
            return Err(Error::Copy);
        }
        // Only reached on explicit post-authentication delivery or cleanup.
        // Unit tests construct a uniquely named board directly.
        #[cfg(not(test))]
        {
            Ok(Self(NSPasteboard::generalPasteboard()))
        }
        #[cfg(test)]
        {
            Err(Error::Copy)
        }
    }
}

impl Board for PrivateKeyClipboard {
    type Item = Retained<NSArray<ProtocolObject<dyn NSPasteboardWriting>>>;
    fn assemble(&self, marker: &str, bytes: &[u8]) -> Result<Self::Item> {
        let item = NSPasteboardItem::new();
        let empty = NSData::new();
        for name in [FLAGS[0], FLAGS[1], marker] {
            if !item.setData_forType(&empty, &NSString::from_str(name)) {
                return Err(Error::Copy);
            }
        }
        if !item.setData_forType(&NSData::with_bytes(bytes), &NSString::from_str(TEXT)) {
            return Err(Error::Copy);
        }
        Ok(NSArray::from_slice(&[ProtocolObject::from_ref(&*item)]))
    }
    fn prepare_local(&self) -> isize {
        self.0
            .prepareForNewContentsWithOptions(NSPasteboardContentsOptions::CurrentHostOnly)
    }
    fn count(&self) -> isize {
        self.0.changeCount()
    }
    fn write(&self, item: &Self::Item) -> bool {
        self.0.writeObjects(item)
    }
    fn metadata(&self) -> Option<Vec<Vec<String>>> {
        let items = self.0.pasteboardItems()?;
        match items.count() {
            0 => Some(Vec::new()),
            1 => {
                let types = items.objectAtIndex(0).types();
                Some(vec![
                    (0..types.count())
                        .map(|i| types.objectAtIndex(i).to_string())
                        .collect(),
                ])
            }
            _ => None,
        }
    }
    fn clear(&self) -> isize {
        self.0.clearContents()
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Owner {
    Ours,
    Replaced,
    Unknown,
}

pub(super) struct Lease {
    pub id: u64,
    marker: String,
    generation: isize,
    pub deadline: Duration,
    confirmed: bool,
    pub outcome: Result<()>,
}

impl Lease {
    fn owner(&self, board: &impl Board) -> Owner {
        let before = board.count();
        let Some(entries) = board.metadata() else {
            return Owner::Unknown;
        };
        // A confirmed copy can also be replaced by an explicit clear.
        // Never infer success from an empty board while publishing.
        if entries.is_empty()
            && self.confirmed
            && before != self.generation
            && board.count() == before
        {
            return Owner::Replaced;
        }
        let [types] = entries.as_slice() else {
            return Owner::Unknown;
        };
        if board.count() != before || types.is_empty() || types.iter().any(String::is_empty) {
            return Owner::Unknown;
        }
        if before != self.generation {
            return if self.confirmed && !types.contains(&self.marker) {
                Owner::Replaced
            } else {
                Owner::Unknown
            };
        }
        if types.len() == 4
            && [FLAGS[0], FLAGS[1], TEXT, &self.marker]
                .iter()
                .all(|name| types.iter().any(|t| t == name))
        {
            Owner::Ours
        } else {
            Owner::Unknown
        }
    }

    // true means that the responsibility may be retired. A warning stays sticky.
    pub fn clean(&mut self, board: &impl Board, id: u64, stop: Result<()>) -> bool {
        if id != self.id {
            return false;
        }
        self.outcome = self.outcome.and(stop);
        match self.owner(board) {
            Owner::Replaced => return true,
            Owner::Ours if board.count() == self.generation => {
                let generation = board.clear();
                if generation != self.generation
                    && generation == board.count()
                    && board.metadata().is_some_and(|items| items.is_empty())
                    && generation == board.count()
                {
                    return true;
                }
            }
            _ => {}
        }
        self.outcome = Err(Error::Unconfirmed);
        false
    }
}

pub(super) enum Publication {
    Live(Lease),
    Warning(Lease),
    Finished(Result<()>),
}

fn before(now: Duration, deadline: Duration) -> Result<()> {
    if now >= deadline {
        Err(Error::Timeout)
    } else {
        Ok(())
    }
}

// The guard is sampled again on both sides of writeObjects. An attempted
// write is never retried, including when AppKit reports failure.
pub(super) fn publish<B: Board>(
    board: &B,
    id: u64,
    bytes: &[u8],
    ready_until: Duration,
    mut guard: impl FnMut() -> Result<Duration>,
    arm: impl FnOnce(Duration) -> Result<()>,
) -> Result<Publication> {
    let marker = format!(
        "org.keylet.copy.{}",
        NSUUID::UUID().UUIDString().to_string().to_ascii_lowercase()
    );
    let item = board.assemble(&marker, bytes)?;
    let start = guard()?;
    before(start, ready_until)?;
    let deadline = start + Duration::from_secs(30);
    arm(deadline)?;
    before(guard()?, deadline.min(ready_until))?;
    let generation = board.prepare_local();
    let mut lease = Lease {
        id,
        marker,
        generation,
        deadline,
        confirmed: false,
        outcome: Ok(()),
    };
    before(guard()?, deadline.min(ready_until))?;
    if generation != board.count() {
        return Err(Error::Copy);
    }
    let wrote = board.write(&item);
    drop(item);
    let owner = lease.owner(board);
    lease.outcome = guard()
        .and_then(|now| before(now, deadline))
        .and_then(|()| {
            if wrote && owner == Owner::Ours {
                Ok(())
            } else {
                Err(Error::Copy)
            }
        });
    if lease.outcome.is_ok() {
        lease.confirmed = true;
        return Ok(Publication::Live(lease));
    }
    if owner == Owner::Unknown {
        lease.outcome = Err(Error::Unconfirmed);
        return Ok(Publication::Warning(lease));
    }
    Ok(if lease.clean(board, id, Ok(())) {
        Publication::Finished(lease.outcome)
    } else {
        Publication::Warning(lease)
    })
}

#[cfg(test)]
#[test]
fn appkit_publication_and_cleanup_on_an_isolated_board() {
    objc2::rc::autoreleasepool(|_| {
        let board = PrivateKeyClipboard(NSPasteboard::pasteboardWithUniqueName());
        let deadline = Duration::from_secs(10);
        let send = || {
            let result = publish(
                &board,
                1,
                b"public sentinel",
                deadline,
                || Ok(Duration::ZERO),
                |_| Ok(()),
            )
            .unwrap();
            let Publication::Live(lease) = result else {
                panic!("missing publication")
            };
            lease
        };
        let mut first = send();
        assert!(first.clean(&board, 1, Ok(())));
        assert_eq!(board.metadata(), Some(Vec::new()));
        let mut second = send();
        let cleared = board.clear();
        assert!(second.clean(&board, 1, Ok(())));
        assert_eq!(second.outcome, Ok(()));
        assert_eq!(board.count(), cleared);
        let mut third = send();
        let mut fourth = send();
        assert!(third.clean(&board, 1, Ok(())));
        assert!(matches!(fourth.owner(&board), Owner::Ours));
        assert!(fourth.clean(&board, 1, Ok(())));
        // SAFETY: This test owns its private pasteboard. AppKit's oneway
        // releaseGlobally takes no arguments and returns void.
        unsafe {
            let _: () = objc2::msg_send![&*board.0, releaseGlobally];
        }
    });
}
