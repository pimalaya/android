//! # Mail sessions on the wire
//!
//! What an IMAP or an SMTP server sees of a mail session, driven by hand
//! over a scripted transport ([`Script`]): each command in its order, each
//! connection opened, lost and closed, across the native calls the session
//! spans.

use std::{
    fs,
    panic::{AssertUnwindSafe, catch_unwind},
};

use io_pimdir::intent::PimdirSubmit;
use serde_json::from_str;
use tempfile::tempdir;
use url::Url;

use crate::{
    account::AccountJson,
    client::{
        Client,
        script::{Script, Step, answer},
    },
    error::BridgeError,
    mail::{
        session::{FlagWrite, Mail, MailSession, MessageFetch, Refused},
        smtp,
    },
};

const IMAP: &str = "imaps://jane@mail.example.org";

const SMTPS: &str = "smtps://jane@smtp.example.org";

const SMTP: &str = "smtp://jane@smtp.example.org";

/// A greeting stating the capabilities, so none is asked.
const READY: &str = "* OK [CAPABILITY IMAP4rev1] ready\r\n";

/// What a server advertises once signed in: every fast path.
const CAPABLE: &str = "QRESYNC UIDPLUS MOVE";

const DONE: &str = "TAG OK done\r\n";

const ENABLED: &str = "* ENABLED CONDSTORE QRESYNC\r\nTAG OK done\r\n";

const LISTED: &str = "* LIST () \"/\" INBOX\r\nTAG OK done\r\n";

const EXAMINED: &str = "* 1 EXISTS\r\n* OK [UIDVALIDITY 7] ok\r\n* OK [UIDNEXT 6] ok\r\n\
     * OK [HIGHESTMODSEQ 9] ok\r\nTAG OK done\r\n";

const HELLO: &str = "220 hi\r\n";

const EHLO: &str = "250-smtp.example.org\r\n250 AUTH PLAIN XOAUTH2\r\n";

const SIGNED: &str = "235 2.7.0 in\r\n";

const OK: &str = "250 ok\r\n";

const GO: &str = "354 go\r\n";

const BYE: &str = "221 bye\r\n";

/// An IMAP connection opened and signed in by password, QRESYNC enabled.
const OPENED: [&str; 4] = [
    "<connect imaps://mail.example.org:993>",
    "TAG AUTHENTICATE PLAIN",
    "AGphbmUAc2VjcmV0",
    "TAG ENABLE CONDSTORE QRESYNC",
];

/// An SMTP session opened and signed in by password over TLS.
const GREETED: [&str; 3] = [
    "<connect smtps://smtp.example.org:465>",
    "EHLO pimalaya.android",
    "AUTH PLAIN AGphbmUAc2VjcmV0",
];

/// The envelope of [`submit`]'s message, up to its data.
const ENVELOPE: [&str; 4] = [
    "MAIL FROM:<jane@example.org>",
    "RCPT TO:<ada@example.org>",
    "RCPT TO:<blind@example.org>",
    "DATA",
];

/// The data of [`submit`]'s message, its blind copy named nowhere.
const DATA: [&str; 5] = [
    "From: Jane <jane@example.org>",
    "To: ada@example.org",
    "",
    "hi",
    ".",
];

/// The account of `login` (none for a token) read at `base`, submitting
/// at `submit`.
fn account(login: &str, base: &str, submit: &str) -> AccountJson {
    AccountJson {
        base_url: base.into(),
        login: login.into(),
        secret: "secret".to_string().into(),
        submit_url: submit.into(),
        ..Default::default()
    }
}

/// The answers of a password sign-in, then of `ENABLE` where `capabilities`
/// names QRESYNC.
fn sign_in(capabilities: &str) -> Vec<Step> {
    let done = format!("TAG OK [CAPABILITY IMAP4rev1 {capabilities}] in\r\n");
    let mut steps = vec![answer("+ \r\n"), answer(&done)];
    if capabilities.contains("QRESYNC") {
        steps.push(answer(ENABLED));
    }
    steps
}

/// Opens the session of `account` in one native call.
fn open(script: &Script, account: AccountJson) -> Result<MailSession, BridgeError> {
    MailSession::open(&mut Client::new(script.clone()), account)
}

/// A session of a capable server, its opening checked and forgotten.
fn opened(script: &Script) -> MailSession {
    script.then(sign_in(CAPABLE));
    let session = open(script, account("jane", IMAP, "")).unwrap();
    assert_eq!(script.seen(), OPENED);
    session
}

/// Runs `verb` on `session` in a native call of its own.
fn call<T>(
    script: &Script,
    session: &mut MailSession,
    verb: impl FnOnce(&mut Mail<'_, '_, Script>) -> T,
) -> T {
    let mut client = Client::new(script.clone());
    verb(&mut Mail {
        session,
        client: &mut client,
    })
}

/// Lists the mailboxes: how many.
fn list(script: &Script, session: &mut MailSession) -> Result<usize, BridgeError> {
    call(script, session, |mail| {
        mail.list_mailboxes().map(|listed| listed.len())
    })
}

/// Marks message 5 of the inbox seen.
fn mark(script: &Script, session: &mut MailSession) -> Result<(), BridgeError> {
    let seen = FlagWrite {
        mailbox: "INBOX",
        id: "5",
        flag: "\\Seen",
        add: true,
    };
    call(script, session, |mail| mail.set_flag(&seen))
}

/// Reads message 5 of the inbox into a file: its content.
fn source(script: &Script, session: &mut MailSession) -> Result<String, BridgeError> {
    let dir = tempdir().unwrap();
    let fetch = MessageFetch {
        mailbox: "INBOX",
        ids: &["5".into()],
        dir: dir.path(),
    };
    call(script, session, |mail| mail.fetch_sources(&fetch))?;
    Ok(fs::read_to_string(dir.path().join("5.eml")).unwrap())
}

/// Submits a message with a blind copy to the server `script` plays.
fn submit(script: &Script, login: &str, url: &str) -> Result<Option<String>, Refused> {
    let imap = Script::new(READY);
    imap.then(sign_in(""));
    let mut session = open(&imap, account(login, IMAP, url)).unwrap();

    let raw = b"From: Jane <jane@example.org>\r\nTo: ada@example.org\r\n\
        Bcc: blind@example.org\r\n\r\nhi\r\n";
    let intent = PimdirSubmit {
        source: "m1".into(),
        from: "jane@example.org".into(),
        rcpts: vec!["ada@example.org".into(), "blind@example.org".into()],
        subject: None,
        copy: None,
    };
    call(script, &mut session, |mail| mail.submit(raw, &intent))
}

/// [`submit`], for a message the server takes.
fn sent(script: &Script, login: &str, url: &str) {
    if let Err(err) = submit(script, login, url) {
        panic!("not sent: {}", err.message);
    }
}

/// The answers of an SMTP server taking a sign-in, then `steps`.
fn past_sign_in(steps: impl IntoIterator<Item = Step>) -> Vec<Step> {
    let mut signed = vec![answer(EHLO), answer(SIGNED)];
    signed.extend(steps);
    signed
}

/// The answers of an SMTP server up to the data, then `steps`.
fn past_data(steps: impl IntoIterator<Item = Step>) -> Vec<Step> {
    let mut data = past_sign_in([answer(OK), answer(OK), answer(OK), answer(GO)]);
    data.extend(steps);
    data
}

/// The lines of some parts of a session, in order.
fn lines(parts: &[&[&str]]) -> Vec<String> {
    parts.concat().iter().map(ToString::to_string).collect()
}

/// A session signs in once, then every call runs its command on that
/// connection: one mailbox selected once for the writes on it.
#[test]
fn an_imap_session_signs_in_once_for_every_call() {
    let script = Script::new(READY);
    let mut session = opened(&script);

    script.then([answer(LISTED)]);
    assert_eq!(list(&script, &mut session).unwrap(), 1);
    assert_eq!(script.seen(), ["TAG LIST \"\" \"*\""]);

    let fields = "Subject: hi\r\n\r\n";
    let fetched = format!(
        "* 1 FETCH (UID 5 FLAGS (\\Seen) RFC822.SIZE 9 INTERNALDATE \
         \"01-Dec-2026 10:00:00 +0000\" BODY[HEADER.FIELDS (SUBJECT)] {{{}}}\r\n{fields})\r\n{DONE}",
        fields.len()
    );
    script.then([
        answer(EXAMINED),
        answer("* SEARCH 5\r\nTAG OK done\r\n"),
        answer(&fetched),
    ]);
    let round = from_str(r#"{"listing":{"kind":"round"}}"#).unwrap();
    let page = call(&script, &mut session, |mail| {
        mail.enumerate("INBOX", &round)
    });
    assert_eq!(page.unwrap().items.len(), 1);
    assert_eq!(
        script.seen(),
        [
            "TAG EXAMINE INBOX",
            "TAG UID SEARCH ALL",
            "TAG UID FETCH 5 (UID FLAGS RFC822.SIZE INTERNALDATE BODY.PEEK[HEADER.FIELDS \
             (DATE FROM TO CC BCC SUBJECT MESSAGE-ID IN-REPLY-TO CONTENT-TYPE)])",
        ]
    );

    script.then([answer(EXAMINED)]);
    let delta = from_str(r#"{"listing":{"kind":"delta","checkpoint":"7:9"}}"#).unwrap();
    let page = call(&script, &mut session, |mail| {
        mail.enumerate("INBOX", &delta)
    });
    assert!(page.unwrap().items.is_empty());
    assert_eq!(script.seen(), ["TAG SELECT INBOX (QRESYNC (7 9))"]);

    script.then([answer(DONE), answer("TAG NO [CANNOT] no\r\n"), answer(DONE)]);
    mark(&script, &mut session).unwrap();
    assert!(mark(&script, &mut session).unwrap_err().refused);
    mark(&script, &mut session).unwrap();
    assert_eq!(
        script.seen(),
        ["TAG UID STORE 5 +FLAGS.SILENT (\\Seen)"; 3],
        "a refusal keeps the connection and its mailbox"
    );
}

/// A token signs in as the user the URL names, the capabilities asked
/// where neither the greeting nor the sign-in states them, and waits for
/// the server's word before it goes, whatever SASL-IR says.
#[test]
fn an_imap_token_signs_in_as_the_user_of_the_url() {
    let script = Script::new("* OK ready\r\n");
    script.then([
        answer("* CAPABILITY IMAP4rev1 SASL-IR\r\nTAG OK done\r\n"),
        answer("+ \r\n"),
        answer(DONE),
        answer("* CAPABILITY IMAP4rev1\r\nTAG OK done\r\n"),
    ]);

    open(&script, account("", IMAP, "")).unwrap();

    assert_eq!(
        script.seen(),
        [
            "<connect imaps://mail.example.org:993>",
            "TAG CAPABILITY",
            "TAG AUTHENTICATE XOAUTH2",
            "dXNlcj1qYW5lAWF1dGg9QmVhcmVyIHNlY3JldAEB",
            "TAG CAPABILITY",
        ]
    );
}

/// The wire failing under a write opens the connection again for the next
/// one, signed in, QRESYNC enabled and the mailbox selected again.
#[test]
fn a_write_whose_connection_died_opens_it_again() {
    let script = Script::new(READY);
    let mut session = opened(&script);
    script.then([answer(DONE), Step::Fail]);

    let err = mark(&script, &mut session).unwrap_err();

    assert_eq!(err.message, "Transport read failed: Connection reset");
    assert_eq!(err.status, None);
    let store = "TAG UID STORE 5 +FLAGS.SILENT (\\Seen)";
    assert_eq!(script.seen(), ["TAG SELECT INBOX", store, "<lost>"]);

    script.then(sign_in(CAPABLE));
    script.then([answer(DONE), answer(DONE)]);
    mark(&script, &mut session).unwrap();
    assert_eq!(
        script.seen(),
        lines(&[&OPENED, &["TAG SELECT INBOX", store]])
    );
}

/// A sign-in the server refuses, or the network cuts, tells status 401 and
/// leaves no connection behind: the next call opens its own.
#[test]
fn an_imap_sign_in_that_failed_is_tried_again_by_the_next_call() {
    let script = Script::new(READY);
    let mut session = opened(&script);
    let signing = &OPENED[..3];

    script.then([Step::End]);
    list(&script, &mut session).unwrap_err();
    assert_eq!(script.seen(), ["TAG LIST \"\" \"*\"", "<lost>"]);

    script.then([answer("+ \r\n"), Step::End]);
    let err = list(&script, &mut session).unwrap_err();
    let ended = "IMAP AUTHENTICATE PLAIN failed: Reached unexpected EOF on IMAP stream";
    assert_eq!((err.message.as_str(), err.status), (ended, Some(401)));
    assert_eq!(script.seen(), lines(&[signing, &["<lost>"]]));

    script.then([answer("+ \r\n"), answer("TAG NO bad\r\n")]);
    let err = list(&script, &mut session).unwrap_err();
    let refused = "IMAP AUTHENTICATE PLAIN failed: NO bad";
    assert_eq!((err.message.as_str(), err.status), (refused, Some(401)));
    assert_eq!(script.seen(), lines(&[signing, &["<close>"]]));

    script.then(sign_in(CAPABLE));
    script.then([answer(LISTED)]);
    assert_eq!(list(&script, &mut session).unwrap(), 1);
    assert_eq!(script.seen(), lines(&[&OPENED, &["TAG LIST \"\" \"*\""]]));
}

/// Why a session does not open: status 401 from its sign-in on, a network
/// failure included, none before, and the transport's own words when it
/// failed.
#[test]
fn an_imap_session_that_does_not_open_says_why() {
    let reset = "Transport read failed: Connection reset";
    let cases = [
        (
            "",
            vec![],
            "IMAP greeting failed: reached unexpected EOF on stream",
            None,
        ),
        (
            "* BYE full\r\n",
            vec![],
            "IMAP greeting failed: BYE full",
            None,
        ),
        ("* OK ready\r\n", vec![Step::Fail], reset, None),
        (READY, vec![Step::Fail], reset, Some(401)),
        (READY, vec![answer("+ \r\n"), Step::Fail], reset, Some(401)),
        (
            READY,
            vec![answer("+ \r\n"), answer(DONE), Step::Fail],
            reset,
            Some(401),
        ),
        (
            READY,
            vec![answer("TAG BAD what\r\n")],
            "IMAP AUTHENTICATE PLAIN failed: BAD what",
            Some(401),
        ),
    ];

    for (greeting, steps, message, status) in cases {
        let script = Script::new(greeting);
        script.then(steps);

        let err = open(&script, account("jane", IMAP, "")).err().unwrap();

        assert_eq!((err.message.as_str(), err.status), (message, status));
        let last = script.seen().pop().unwrap();
        assert!(["<lost>", "<close>"].contains(&last.as_str()), "{last}");
    }
}

/// A server in clear, or a token whose URL names no user, is refused
/// before any connection.
#[test]
fn an_imap_account_that_cannot_sign_in_connects_nowhere() {
    let cases = [
        (
            account("jane", "imap://mail.example.org", ""),
            "Refused to sign in unencrypted to imap://mail.example.org",
        ),
        (
            account("", "imaps://mail.example.org", ""),
            "No user to sign in to null with a token",
        ),
    ];

    for (account, message) in cases {
        let script = Script::new(READY);
        let err = open(&script, account).err().unwrap();
        assert_eq!((err.message.as_str(), err.status), (message, None));
        assert!(script.seen().is_empty());
    }
}

/// An `ENABLE` refused costs the incremental listing alone, on the same
/// connection; one the wire failed under opens another for the command
/// after it.
#[test]
fn an_enable_that_failed_leaves_the_session_open() {
    let script = Script::new(READY);
    let mut signed = sign_in(CAPABLE);
    signed.pop();
    script.then(signed);
    script.then([answer("TAG BAD no\r\n"), answer(EXAMINED)]);
    let mut session = open(&script, account("jane", IMAP, "")).unwrap();
    let delta = from_str(r#"{"listing":{"kind":"delta","checkpoint":"7:9"}}"#).unwrap();
    script.then([answer("* SEARCH\r\nTAG OK done\r\n")]);
    call(&script, &mut session, |mail| {
        mail.enumerate("INBOX", &delta)
    })
    .unwrap();
    assert_eq!(
        script.seen(),
        lines(&[&OPENED, &["TAG EXAMINE INBOX", "TAG UID SEARCH ALL"]])
    );

    let script = Script::new(READY);
    let mut signed = sign_in(CAPABLE);
    signed.pop();
    script.then(signed);
    script.then([Step::Fail]);
    let mut session = open(&script, account("jane", IMAP, "")).unwrap();
    assert_eq!(script.seen(), lines(&[&OPENED, &["<lost>"]]));
    script.then(sign_in(CAPABLE));
    script.then([answer(LISTED)]);
    assert_eq!(list(&script, &mut session).unwrap(), 1);
    assert_eq!(script.seen(), lines(&[&OPENED, &["TAG LIST \"\" \"*\""]]));
}

/// A server greeting a session signed in already is not asked to sign it
/// in again, which it answers `BAD`.
#[test]
fn an_imap_session_greeted_signed_in_does_not_sign_in() {
    let script = Script::new("* PREAUTH [CAPABILITY IMAP4rev1] in\r\n");

    open(&script, account("jane", IMAP, "")).unwrap();

    assert_eq!(script.seen(), [OPENED[0]]);
}

/// A batch stopped inside a body, or naming no UID, drops the connection
/// with no `LOGOUT`, whose answer would be lost in the rest of the batch,
/// and reads the message alone on another, its mailbox opened again. No
/// batch goes to a server naming no UID after that, on the new connection
/// too.
#[test]
fn a_batch_left_part_unread_is_read_alone_on_another_connection() {
    let size = "* 1 FETCH (UID 5 RFC822.SIZE 9)\r\nTAG OK done\r\n";
    let alone = "* 1 FETCH (UID 5 BODY[] {5}\r\nhello)\r\nTAG OK done\r\n";
    let sizes = ["TAG EXAMINE INBOX", "TAG UID FETCH 5 (UID RFC822.SIZE)"];
    let batch = "TAG UID FETCH 5 (UID BODY.PEEK[])";
    let single = "TAG UID FETCH 5 BODY.PEEK[]";

    for (unread, batches) in [
        ("* 1 FETCH (UID 5 BODY[] {900000}\r\nhello", true),
        ("* 1 FETCH (BODY[] {5}\r\nhello)\r\nTAG OK done\r\n", false),
    ] {
        let script = Script::new(READY);
        let mut session = opened(&script);
        script.then([answer(EXAMINED), answer(size), answer(unread)]);
        script.then(sign_in(CAPABLE));
        script.then([answer(EXAMINED), answer(alone)]);

        assert_eq!(source(&script, &mut session).unwrap(), "hello");
        assert_eq!(
            script.seen(),
            lines(&[
                &sizes,
                &[batch, "<close>"],
                &OPENED,
                &["TAG EXAMINE INBOX", single]
            ])
        );

        script.then([answer(size), answer(alone)]);
        assert_eq!(source(&script, &mut session).unwrap(), "hello");
        let fetch = if batches { batch } else { single };
        assert_eq!(script.seen(), [sizes[1], fetch]);
    }
}

/// A command a panic cut off leaves its answer to come: the next call
/// drops the connection with no `LOGOUT` and signs in on another.
#[test]
fn a_command_a_panic_cut_off_opens_the_connection_again() {
    let script = Script::new(READY);
    let mut session = opened(&script);
    script.then([Step::Panic]);
    let cut = catch_unwind(AssertUnwindSafe(|| list(&script, &mut session)));
    assert!(cut.is_err());
    assert_eq!(script.seen(), ["TAG LIST \"\" \"*\""]);

    script.then(sign_in(CAPABLE));
    script.then([answer(LISTED)]);
    assert_eq!(list(&script, &mut session).unwrap(), 1);

    let list = ["TAG LIST \"\" \"*\""];
    assert_eq!(script.seen(), lines(&[&["<close>"], &OPENED, &list]));
}

/// A message goes over TLS from the first byte to its blind copies too,
/// its session closed after it.
#[test]
fn a_message_is_submitted_over_tls() {
    let script = Script::new(HELLO);
    script.then(past_data([answer(OK), answer(BYE)]));

    sent(&script, "jane", SMTPS);

    let end = ["QUIT", "<close>"];
    assert_eq!(script.seen(), lines(&[&GREETED, &ENVELOPE, &DATA, &end]));
}

/// A session upgraded by STARTTLS says hello again before it signs in,
/// nothing of the credential sent in clear; a token signs in as the user
/// of the URL.
#[test]
fn a_message_is_submitted_over_starttls() {
    let script = Script::new(HELLO);
    script.then([answer(EHLO), answer("220 go\r\n")]);
    script.then(past_data([answer(OK), answer(BYE)]));

    sent(&script, "", SMTP);

    let opened = [
        "<connect tcp://smtp.example.org:587>",
        "EHLO pimalaya.android",
        "STARTTLS",
        "<tls>",
        "EHLO pimalaya.android",
        "AUTH XOAUTH2 dXNlcj1qYW5lAWF1dGg9QmVhcmVyIHNlY3JldAEB",
    ];
    let end = ["QUIT", "<close>"];
    assert_eq!(script.seen(), lines(&[&opened, &ENVELOPE, &DATA, &end]));
}

/// A message the server took is sent, the reply to its `QUIT` lost: told
/// failed, it would go twice.
#[test]
fn a_message_taken_is_sent_although_its_quit_failed() {
    for lost in [Step::Fail, Step::End] {
        let script = Script::new(HELLO);
        script.then(past_data([answer(OK), lost]));

        sent(&script, "jane", SMTPS);

        let end = ["QUIT", "<lost>"];
        assert_eq!(script.seen(), lines(&[&GREETED, &ENVELOPE, &DATA, &end]));
    }
}

/// A message the server refuses for good is parked with what it said, the
/// `RSET` after it lost or not, and its session closed.
#[test]
fn a_message_refused_for_good_is_parked() {
    let nobody = || [answer(OK), answer("550 5.1.1 nobody\r\n")];
    let refused = "Recipient <ada@example.org>: SMTP RCPT TO failed: rejected 550 5.1.1 nobody";
    let refusing = &[
        "MAIL FROM:<jane@example.org>",
        "RCPT TO:<ada@example.org>",
        "RSET",
    ];

    let mut reset = past_sign_in(nobody());
    reset.extend([answer(OK), answer(BYE)]);
    let mut lost = past_sign_in(nobody());
    lost.push(Step::Fail);
    let cases = [
        (
            reset,
            refused.into(),
            lines(&[&GREETED, refusing, &["QUIT", "<close>"]]),
        ),
        (
            lost,
            format!("{refused}, and the RSET after it failed"),
            lines(&[&GREETED, refusing, &["<lost>"]]),
        ),
        (
            past_data([answer("554 spam\r\n"), answer(BYE)]),
            "SMTP DATA body failed: rejected 554 spam".into(),
            lines(&[&GREETED, &ENVELOPE, &DATA, &["QUIT", "<close>"]]),
        ),
    ];

    for (steps, message, seen) in cases {
        let script = Script::new(HELLO);
        script.then(steps);
        let err = submit(&script, "jane", SMTPS).err().unwrap();
        assert!(err.permanent && !err.uncertain, "{}", err.message);
        assert_eq!((err.message, err.status), (message, None));
        assert_eq!(script.seen(), seen);
    }
}

/// A message asked for later, or lost to the network before its last line
/// went, waits for the next drain.
#[test]
fn a_message_that_did_not_go_waits() {
    let sender = &["MAIL FROM:<jane@example.org>"];
    let cases = [
        (
            past_sign_in([answer("451 later\r\n"), answer(BYE)]),
            "SMTP MAIL FROM failed: rejected 451 later",
            lines(&[&GREETED, sender, &["QUIT", "<close>"]]),
        ),
        (
            past_sign_in([answer("421 closing\r\n")]),
            "SMTP MAIL FROM failed: rejected 421 closing",
            lines(&[&GREETED, sender, &["<close>"]]),
        ),
        (
            past_sign_in([answer(OK), answer(OK), answer(OK), Step::Fail]),
            "Transport read failed: Connection reset",
            lines(&[&GREETED, &ENVELOPE, &["<lost>"]]),
        ),
    ];

    for (steps, message, seen) in cases {
        let script = Script::new(HELLO);
        script.then(steps);
        let err = submit(&script, "jane", SMTPS).err().unwrap();
        assert!(!err.permanent && !err.uncertain, "{}", err.message);
        assert_eq!((err.message.as_str(), err.status), (message, None));
        assert_eq!(script.seen(), seen);
    }
}

/// A message whose last line went and whose verdict never came may have
/// been sent: told so, nothing more written on its connection.
#[test]
fn a_message_that_may_have_gone_is_uncertain() {
    let unread = "SMTP DATA body sent, reply failed: Reached unexpected EOF on SMTP stream";
    let cases = [
        (
            Step::Fail,
            "Transport read failed: Connection reset",
            "<lost>",
        ),
        (Step::End, unread, "<lost>"),
    ];

    for (step, message, last) in cases {
        let script = Script::new(HELLO);
        script.then(past_data([step]));
        let err = submit(&script, "jane", SMTPS).err().unwrap();
        assert!(err.uncertain && !err.permanent, "{}", err.message);
        assert_eq!(err.message, message);
        assert_eq!(script.seen(), lines(&[&GREETED, &ENVELOPE, &DATA, &[last]]));
    }

    let script = Script::new(HELLO);
    script.then(past_data([answer("yes ok\r\n")]));
    let err = submit(&script, "jane", SMTPS).err().unwrap();
    assert!(err.uncertain && !err.permanent, "{}", err.message);
    let seen = lines(&[&GREETED, &ENVELOPE, &DATA, &["<close>"]]);
    assert_eq!(script.seen(), seen, "no QUIT after a reply nobody can read");
}

/// A session that does not open keeps the message for later, status 401
/// from its sign-in on, the network's failures included, and nothing is
/// written after the failure.
#[test]
fn a_submission_that_cannot_sign_in_waits() {
    let reset = "Transport read failed: Connection reset";
    let cases = [
        (
            HELLO,
            vec![answer(EHLO), answer("535 bad\r\n")],
            "SMTP AUTH PLAIN failed: rejected 535 bad",
            Some(401),
            lines(&[&GREETED, &["<close>"]]),
        ),
        (
            HELLO,
            vec![answer(EHLO), Step::Fail],
            reset,
            Some(401),
            lines(&[&GREETED, &["<lost>"]]),
        ),
        (
            HELLO,
            vec![Step::Fail],
            reset,
            None,
            lines(&[&GREETED[..2], &["<lost>"]]),
        ),
        (
            "554 no\r\n",
            vec![],
            "SMTP greeting failed: rejected 554 no",
            None,
            lines(&[&GREETED[..1], &["<close>"]]),
        ),
    ];

    for (greeting, steps, message, status, seen) in cases {
        let script = Script::new(greeting);
        script.then(steps);
        let err = submit(&script, "jane", SMTPS).err().unwrap();
        assert!(!err.permanent && !err.uncertain, "{}", err.message);
        assert_eq!((err.message.as_str(), err.status), (message, status));
        assert_eq!(script.seen(), seen);
    }
}

/// A submission server in clear, under any scheme, gets no connection.
#[test]
fn a_submission_in_clear_connects_nowhere() {
    for url in ["http://smtp.example.org:25", "imap://smtp.example.org:25"] {
        let script = Script::new(HELLO);
        let err = submit(&script, "jane", url).err().unwrap();
        assert_eq!(
            err.message,
            format!("Refused to sign in unencrypted to {url}")
        );
        assert!(!err.permanent && !err.uncertain);
        assert!(script.seen().is_empty());
    }
}

/// Two messages of one drain each meet a greeting of their own, the
/// connection of the first gone with it.
#[test]
fn two_messages_go_in_a_session_each() {
    let script = Script::new(HELLO);
    for _ in 0..2 {
        script.then(past_data([answer(OK), answer(BYE)]));
        sent(&script, "jane", SMTPS);
        let end = ["QUIT", "<close>"];
        assert_eq!(script.seen(), lines(&[&GREETED, &ENVELOPE, &DATA, &end]));
    }
}

/// The setup's check signs in and sends nothing.
#[test]
fn a_submission_check_signs_in_alone() {
    let url = Url::parse(SMTPS).unwrap();
    let account = account("jane", IMAP, SMTPS);
    let check = |script: &Script| {
        let mut client = Client::new(script.clone());
        smtp::check(&mut client, &url, &account.submit_auth())
    };

    let script = Script::new(HELLO);
    script.then(past_sign_in([answer(BYE)]));
    check(&script).unwrap();
    assert_eq!(script.seen(), lines(&[&GREETED, &["QUIT", "<close>"]]));

    script.then([answer(EHLO), answer("535 bad\r\n")]);
    let err = check(&script).unwrap_err();
    assert_eq!(err.status, Some(401));
    assert_eq!(script.seen(), lines(&[&GREETED, &["<close>"]]));
}
