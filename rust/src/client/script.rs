//! # Scripted transport
//!
//! Java's `Transport` as a test drives it by hand: a [`Host`] whose
//! connections answer what the test scripts, one [`Step`] per write, and
//! which logs what a server would see.
//!
//! It keeps Java's rules: a connection opens on the first read or write of
//! its origin, one lost by a read is dropped, and the next use opens
//! another without a word.

use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
    mem,
    rc::Rc,
    time::Duration,
};

use url::Url;

use crate::{client::Host, error::BridgeError};

/// How the server takes one write.
pub enum Step {
    /// Answers this text, `TAG` standing for the tag of the command.
    Answer(String),
    /// Closes the connection, the write unanswered.
    End,
    /// Lets the connection die, its next read failing.
    Fail,
    /// Panics at the next read, the connection left as it stands.
    Panic,
}

/// A step answering `text`.
pub fn answer(text: &str) -> Step {
    Step::Answer(text.into())
}

/// One connection: what it still hands, then how it ends.
struct Connection {
    unread: VecDeque<u8>,
    end: Option<Step>,
}

/// What every clone of a script shares.
struct Server {
    greeting: String,
    connections: BTreeMap<String, Connection>,
    steps: VecDeque<Step>,
    tag: String,
    log: Vec<String>,
}

/// The transport of a test, a clone of it lent to each native call.
#[derive(Clone)]
pub struct Script(Rc<RefCell<Server>>);

impl Script {
    /// A server greeting each connection with `greeting`, ending it unread
    /// when empty.
    pub fn new(greeting: &str) -> Self {
        Self(Rc::new(RefCell::new(Server {
            greeting: greeting.into(),
            connections: BTreeMap::new(),
            steps: VecDeque::new(),
            tag: String::new(),
            log: Vec::new(),
        })))
    }

    /// Adds `steps` to those the next writes take.
    pub fn then(&self, steps: impl IntoIterator<Item = Step>) {
        self.0.borrow_mut().steps.extend(steps);
    }

    /// What the server saw since the last look, every step taken: a line
    /// per line written, a tag as `TAG`, each connection opened, upgraded,
    /// lost and closed between angle brackets.
    pub fn seen(&self) -> Vec<String> {
        let mut server = self.0.borrow_mut();
        assert!(server.steps.is_empty(), "{} left", server.steps.len());
        mem::take(&mut server.log)
    }
}

impl Server {
    /// The connection to `url`'s origin, opened when there is none.
    fn connection(&mut self, url: &str) -> &mut Connection {
        let origin = origin(url);
        if !self.connections.contains_key(&origin) {
            self.log.push(format!("<connect {origin}>"));
            let connection = Connection {
                unread: self.greeting.bytes().collect(),
                end: self.greeting.is_empty().then_some(Step::End),
            };
            self.connections.insert(origin.clone(), connection);
        }
        self.connections.get_mut(&origin).unwrap()
    }
}

/// The key of a connection: its scheme, host and port.
fn origin(url: &str) -> String {
    let url = Url::parse(url).unwrap();
    let port = match url.scheme() {
        "imaps" => 993,
        "smtps" => 465,
        "smtp" => 587,
        _ => 0,
    };
    let port = url.port_or_known_default().unwrap_or(port);
    format!("{}://{}:{port}", url.scheme(), url.host_str().unwrap())
}

impl Host for Script {
    fn read(&mut self, url: &str, into: &mut [u8]) -> Result<usize, BridgeError> {
        let mut server = self.0.borrow_mut();
        let connection = server.connection(url);

        if !connection.unread.is_empty() {
            let n = into.len().min(connection.unread.len());
            for (to, from) in into.iter_mut().zip(connection.unread.drain(..n)) {
                *to = from;
            }
            return Ok(n);
        }

        let end = connection.end.take();
        if let Some(Step::Panic) = end {
            drop(server);
            panic!("cut off");
        }
        server.connections.remove(&origin(url));
        server.log.push("<lost>".into());
        match end {
            Some(Step::End) => Ok(0),
            Some(_) => Err("Transport read failed: Connection reset".into()),
            None => Err("Transport read failed: Read timed out".into()),
        }
    }

    fn write(&mut self, url: &str, bytes: &[u8]) -> Result<(), BridgeError> {
        let mut server = self.0.borrow_mut();
        server.connection(url);

        let text = String::from_utf8_lossy(bytes).into_owned();
        let imap = server.greeting.starts_with('*');
        for line in text.split_terminator("\r\n") {
            let line = match line.split_once(' ') {
                Some((tag, command)) if imap => {
                    server.tag = tag.into();
                    format!("TAG {command}")
                }
                _ => line.into(),
            };
            server.log.push(line);
        }

        let step = server.steps.pop_front();
        let step = step.unwrap_or_else(|| panic!("a write past the script: {text:?}"));
        let tag = server.tag.clone();
        let connection = server.connection(url);
        match step {
            Step::Answer(text) => connection.unread.extend(text.replace("TAG", &tag).bytes()),
            end => connection.end = Some(end),
        }
        Ok(())
    }

    fn begin(&mut self, _: &str) -> bool {
        false
    }

    fn settle(&mut self, _: &str) {}

    fn reset(&mut self, url: &str) {
        let mut server = self.0.borrow_mut();
        if server.connections.remove(&origin(url)).is_some() {
            server.log.push("<close>".into());
        }
    }

    fn starttls(&mut self, url: &str) -> Result<(), BridgeError> {
        let mut server = self.0.borrow_mut();
        assert!(server.connections.contains_key(&origin(url)));
        server.log.push("<tls>".into());
        Ok(())
    }

    fn serve(&mut self, _: &str) -> Result<String, BridgeError> {
        Err("No store behind a scripted transport".into())
    }

    fn sleep(&mut self, _: Duration) -> Result<(), BridgeError> {
        Ok(())
    }
}
