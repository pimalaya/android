//! # Process module
//!
//! The catalogue's process module, [`ProcessNone`]: io-pim's endpoints ask
//! for one, as an account's secret may be a command's output, and Android
//! has no command to run. The bridge's secrets come in clear from Java, so
//! no coroutine should ask it; one that does is answered as by a program
//! that could not start: no exit code, the reason on its standard error.

use io_free::{
    app::{self, Serve},
    buffer::HostBuffers,
    pump::Answer,
    vocab::Yields,
};
use io_process::{ProcessCommand, ProcessExec, ProcessOutput, ProcessSlot};

/// Why no program runs.
const REFUSAL: &str = "Android runs no command";

/// Runs no program.
pub struct ProcessNone;

/// Built from nothing.
impl app::Module<'_> for ProcessNone {
    type Vocab = ProcessExec;
    type View = ();

    fn new((): ()) -> Self {
        Self
    }
}

/// Answers [`ProcessExec`] as a program that could not start.
impl<V: Yields<ProcessExec>> Serve<ProcessExec, V> for ProcessNone {
    fn serve<B: HostBuffers>(&mut self, _: ProcessCommand, answer: Answer<'_, V, B>) {
        answer.reply(V::reply(ProcessOutput {
            status: None,
            stdout: Vec::new(),
            stderr: REFUSAL.into(),
        }));
    }
}

/// The module `app!` reads.
pub type Module<'a> = ProcessNone;

/// Its slot.
pub type Slot = ProcessSlot;

#[cfg(test)]
mod tests {
    use std::pin::pin;

    use io_free::{
        app::{Module, Serve},
        buffer::ReadBufferNone,
        io::Io,
        pump::{Pump, PumpState},
    };
    use io_pim::{
        endpoint::{PimMemo, pim_secret_resolve},
        error::PimErrorCode,
    };
    use io_process::ProcessExec;
    use pimalaya_config::{command::CommandConfig, secret::Secret};

    use crate::app::process::{ProcessNone, REFUSAL};

    /// An endpoint whose secret is a command fails to open coded `secret`,
    /// saying why, rather than signing in with an empty password.
    #[test]
    fn a_secret_command_fails_with_the_reason() {
        let mut memo = PimMemo::new();
        let secret = Secret::Command(CommandConfig::Shell("pass show mail".into()));
        let io = Io::<ProcessExec>::new();
        let resolving = pin!(pim_secret_resolve(io, &mut memo, &secret));
        let mut pump = Pump::<ProcessExec, _, _>::new(resolving, ReadBufferNone::default());
        let mut module = ProcessNone::new(());

        let resolved = loop {
            match pump.resume() {
                PumpState::Yielded { request, answer } => module.serve(request, answer),
                PumpState::Complete(resolved) => break resolved,
            }
        };

        let err = resolved.expect_err("no command runs");
        assert!(matches!(err.code, PimErrorCode::Secret), "{err:?}");
        assert!(err.to_string().contains(REFUSAL), "{err}");
    }
}
