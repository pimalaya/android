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

use io_imap::body::{ImapMessageBodies, ImapMessageBody, ImapMessageBodySink};
use io_net::NetError;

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

#[cfg(test)]
mod tests {
    use std::fs;

    use io_imap::body::ImapMessageBodySink;
    use tempfile::tempdir;

    use crate::{
        error::host_failure,
        mail::{imap::body::BodyFiles, source_path},
    };

    /// Each body a batch announces streams to its own file as its octets
    /// come, in as many writes as the reads cut it into, and is told
    /// written once ended.
    #[test]
    fn bodies_stream_in_one_fetch_straight_to_files() {
        let dir = tempdir().unwrap();
        let mut files = BodyFiles::new(dir.path().to_path_buf());

        for (uid, chunks) in [
            (5, ["Subject: m5\r\n", "\r\nfive\r\n"]),
            (3, ["Subj", "ect: m3\r\n\r\n"]),
        ] {
            files.start(uid).unwrap();
            for chunk in chunks {
                files.write(chunk.as_bytes()).unwrap();
            }
            files.end().unwrap();
        }

        let written: Vec<(&str, u64)> = files
            .written
            .iter()
            .map(|source| (source.id.as_str(), source.size))
            .collect();
        assert_eq!(written, [("5", 21), ("3", 15)]);
        let five = fs::read_to_string(&files.written[0].path).unwrap();
        assert_eq!(five, "Subject: m5\r\n\r\nfive\r\n");
        assert_eq!(files.written[1].path, source_path(dir.path(), "3"));
    }

    /// A body cut off mid-stream leaves no half-written file behind once
    /// discarded, and is never told written.
    #[test]
    fn a_body_cut_off_is_discarded() {
        let dir = tempdir().unwrap();
        let mut files = BodyFiles::new(dir.path().to_path_buf());

        files.start(2).unwrap();
        files.write(b"Subject: half").unwrap();
        files.discard();

        assert!(files.written.is_empty());
        assert!(!source_path(dir.path(), "2").exists());
    }

    /// The disk failing a body fails the batch with the bridge's error, as
    /// the transport failing would: no refusal of the batch.
    #[test]
    fn a_body_the_disk_fails_is_the_hosts_failure() {
        let dir = tempdir().unwrap();
        let mut files = BodyFiles::new(dir.path().join("missing"));

        let err = files.start(2).unwrap_err();

        let failed = host_failure(&err).expect("the bridge's error");
        assert!(failed.message.starts_with("Could not write `2`"));
    }

    /// Body octets outside a batch or a message are refused.
    #[test]
    fn body_octets_outside_a_batch_are_refused() {
        let mut files = BodyFiles::default();
        assert!(files.start(1).is_err());
        assert!(files.write(b"x").is_err());
        assert!(files.end().is_ok(), "nothing to end");
    }
}
