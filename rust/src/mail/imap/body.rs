//! # Message bodies
//!
//! The catalogue's IMAP body module: io-imap's [`ImapMessageBodies`] over
//! [`BodyFiles`], which writes each body a streamed batch announces to its
//! own file, never holding it whole.
//!
//! The files are set on the module for one batch and taken back after it
//! ([`super::ImapSession`]); outside a batch, a body request fails.

use std::{
    fs::{self, File},
    io::Write,
    path::PathBuf,
};

use io_free::net::NetError;
use io_imap::body::{ImapMessageBodies, ImapMessageBody, ImapMessageBodySink};

use crate::{
    error::BridgeError,
    mail::{imap::ImapSource, source_path},
};

/// Where a streamed batch writes its bodies, one file per message in its
/// directory, as the coroutine announces them.
#[derive(Debug, Default)]
pub struct BodyFiles {
    /// The directory of the batch, none outside one.
    pub dir: Option<PathBuf>,
    /// The message streaming: its UID, its file and its octets so far.
    current: Option<(u32, File, u64)>,
    /// The messages written whole.
    pub written: Vec<ImapSource>,
}

impl BodyFiles {
    /// The files of a batch writing into `dir`.
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir: Some(dir),
            ..Default::default()
        }
    }

    /// Removes the file of a message left half written.
    pub fn discard(&mut self) {
        if let (Some((uid, _, _)), Some(dir)) = (self.current.take(), &self.dir) {
            let _ = fs::remove_file(source_path(dir, &uid.to_string()));
        }
    }

    /// The directory of the batch, failing outside one.
    fn dir(&self) -> Result<&PathBuf, NetError> {
        let dir = self.dir.as_ref();
        dir.ok_or_else(|| failed("Body octets outside a batch".into()))
    }
}

impl ImapMessageBodySink for BodyFiles {
    fn start(&mut self, uid: u32) -> Result<(), NetError> {
        let path = source_path(self.dir()?, &uid.to_string());
        let file = File::create(&path);
        let file = file.map_err(|err| failed(format!("Could not write `{uid}`: {err}")))?;

        self.current = Some((uid, file, 0));
        Ok(())
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), NetError> {
        let Some((uid, file, size)) = self.current.as_mut() else {
            return Err(failed("Body octets outside a message".into()));
        };

        let written = file.write_all(bytes);
        written.map_err(|err| failed(format!("Could not write `{uid}`: {err}")))?;

        *size += bytes.len() as u64;
        Ok(())
    }

    fn end(&mut self) -> Result<(), NetError> {
        let Some((uid, file, size)) = self.current.take() else {
            return Ok(());
        };

        let synced = file.sync_all();
        synced.map_err(|err| failed(format!("Could not write `{uid}`: {err}")))?;

        let path = source_path(self.dir()?, &uid.to_string());
        let id = uid.to_string();
        self.written.push(ImapSource { id, path, size });
        Ok(())
    }

    fn read(&mut self, _: &mut [u8]) -> Result<usize, NetError> {
        Err(failed("The bridge streams no message up".into()))
    }
}

/// The module `app!` reads.
pub type Module<'a> = ImapMessageBodies<BodyFiles>;

/// Its slot: the IMAP body requests.
pub type Slot = ImapMessageBody;

/// A failure of the files, as the coroutine reads it.
fn failed(message: String) -> NetError {
    NetError::failed(BridgeError::from(message))
}
