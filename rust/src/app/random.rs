//! # Counted random module
//!
//! The random module of the tests' catalogue, in place of io-random-std's:
//! [`RandomCounted`] draws IMAP tags `A1`, `A2` and so on, and any other
//! bytes 0, 1, 2 and so on, as io-imap's scripted module does, so a test
//! writes the same client bytes on every run.
//!
//! Tags count per thread, each test running on its own: the commands of an
//! IMAP session are numbered across its calls, as io-imap's former tag
//! module numbered them.

use std::cell::Cell;

use io_free::{
    app::{self, Serve},
    buffer::HostBuffers,
    pump::Answer,
    vocab::Yields,
};
use io_imap::coroutine::IMAP_TAG_LEN;
use io_random::{RandomBytes, RandomSlot};

thread_local! {
    /// How many tags this thread drew.
    static TAGS: Cell<u64> = const { Cell::new(0) };
}

/// Draws counted bytes where the bridge draws random ones.
pub struct RandomCounted;

impl RandomCounted {
    /// The next tag for a draw of [`IMAP_TAG_LEN`] octets, `0, 1, 2...`
    /// for any other.
    fn bytes(&self, len: usize) -> Vec<u8> {
        if len != IMAP_TAG_LEN {
            return (0..len).map(|n| n as u8).collect();
        }

        let tag = TAGS.get().wrapping_add(1);
        TAGS.set(tag);
        tag.to_be_bytes().to_vec()
    }
}

impl app::Module<'_> for RandomCounted {
    type Vocab = RandomBytes;
    type View = ();

    fn new((): ()) -> Self {
        Self
    }
}

impl<V: Yields<RandomBytes>> Serve<RandomBytes, V> for RandomCounted {
    fn serve<B: HostBuffers>(&mut self, len: usize, answer: Answer<'_, V, B>) {
        answer.reply(V::reply(Ok(self.bytes(len))));
    }
}

/// The module `app!` reads.
pub type Module<'a> = RandomCounted;

/// Its slot.
pub type Slot = RandomSlot;
