//! # Time module
//!
//! The catalogue's time module, [`HostTime`]: the clocks are the system's,
//! and a sleep waits on the native call's [`Wire`], where the app's stop
//! cuts it short, the coroutine then told to stop ([`TimeInterrupted`]).
//!
//! The monotonic clock counts from one origin for the whole process: a
//! session outlives the `App` that opened it, and what it dated in one
//! native call it compares in the next.
//!
//! [`Wire`]: crate::client::net::Wire

use std::{
    sync::LazyLock,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use io_free::{
    app::{self, Serve},
    buffer::HostBuffers,
    pump::Answer,
    vocab::Yields,
};
use io_time::{Time, TimeInterrupted, TimeIo, TimeNow, TimeSleep, TimeSlot, TimeWall, TimeYield};
use log::debug;

use crate::{client::net::Wire, error::BridgeError};

/// What the monotonic clock of every catalogue counts from.
static ORIGIN: LazyLock<Instant> = LazyLock::new(Instant::now);

/// The clocks of the system, and the sleeps of the native call.
pub struct HostTime<'a> {
    wire: &'a Wire<'a>,
}

impl<'a> app::Module<'a> for HostTime<'a> {
    type Vocab = Time;
    type View = &'a Wire<'a>;

    fn new(wire: &'a Wire<'a>) -> Self {
        Self { wire }
    }
}

/// Serves io-time's time group.
impl<V: TimeIo + Yields<TimeWall>> Serve<Time, V> for HostTime<'_> {
    fn serve<B: HostBuffers>(&mut self, ask: TimeYield, answer: Answer<'_, V, B>) {
        match ask {
            TimeYield::Now(()) => {
                answer.reply(<V as Yields<TimeNow>>::reply(ORIGIN.elapsed()));
            }
            TimeYield::Wall(()) => {
                let wall = SystemTime::now().duration_since(UNIX_EPOCH);
                answer.reply(<V as Yields<TimeWall>>::reply(wall.unwrap_or_default()));
            }
            TimeYield::Sleep(delay) => {
                let slept = slept(delay, self.wire.pause(delay));
                answer.reply(<V as Yields<TimeSleep>>::reply(slept));
            }
        }
    }
}

/// How a sleep of `delay` ended for the coroutine: a wait the app cut
/// short interrupts it.
fn slept(delay: Duration, waited: Result<(), BridgeError>) -> Result<(), TimeInterrupted> {
    waited.map_err(|err| {
        debug!("sleep of {} ms cut short ({err})", delay.as_millis());
        TimeInterrupted
    })
}

/// The module `app!` reads.
pub type Module<'a> = HostTime<'a>;

/// Its slot.
pub type Slot = TimeSlot;

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use io_time::TimeInterrupted;

    use crate::app::time::slept;

    /// A wait the app's stop cuts short tells the coroutine to stop, where
    /// a wait that ran its length lets it go on.
    #[test]
    fn a_sleep_cut_short_interrupts_the_coroutine() {
        let delay = Duration::from_millis(20);
        let stopped = slept(delay, Err("The app stopped the call".into()));
        assert!(matches!(stopped, Err(TimeInterrupted)));
        assert!(matches!(slept(delay, Ok(())), Ok(())));
    }
}
