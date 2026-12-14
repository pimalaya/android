//! # JMAP send tests
//!
//! The send coroutine driven by hand, each call it asks answered here as
//! a JMAP account answers it (RFC 8621 sections 4.8, 6.1, 7.5 and RFC 8620
//! section 6.1).

use core::pin::pin;
use std::collections::BTreeMap;

use io_free::{
    driver::{CoroutineState, Driver},
    io::Io,
};
use io_jmap::rfc8621::{
    email::import::JmapEmailImportOutput, email_submission::set::JmapEmailSubmissionSetOutput,
    identity::JmapIdentity,
};
use serde_json::{Value, from_value, json, to_value};

use crate::{
    error::{BridgeError, REFUSED},
    mail::{SendFailure, compose::envelope, jmap::send::*},
};

/// A message to Ada, copying Bob, blind to Carol.
const MESSAGE: &str = "From: Jane <jane@example.com>\r\n\
    To: ada@example.com\r\n\
    Cc: bob@example.com\r\n\
    Bcc: carol@example.com\r\n\
    Subject: Hi\r\n\
    Message-ID: <m1@example.com>\r\n\
    \r\n\
    Hello\r\n";

/// Drives a send of [`MESSAGE`], the server taking `max_upload` bytes at
/// most, `answer` answering each call: the calls asked, in order, and what
/// the send answered.
fn drive(
    max_upload: Option<u64>,
    mut answer: impl FnMut(&JmapSendAsk) -> JmapSendReply,
) -> (Vec<JmapSendAsk>, Result<(), SendFailure>) {
    let composed = envelope(MESSAGE.as_bytes()).unwrap();
    let coroutine = pin!(jmap_send(Io::new(), &composed, max_upload));
    let mut driver = Driver::<JmapSendCall, _>::new(coroutine);
    let mut asked = Vec::new();
    let mut reply = None;
    loop {
        match driver.resume(reply.take()) {
            CoroutineState::Complete(sent) => return (asked, sent),
            CoroutineState::Yielded(ask) => {
                reply = Some(answer(&ask));
                asked.push(ask);
            }
            _ => panic!("a send peeks at no stream"),
        }
    }
}

/// The name of the call `ask` is.
fn kind(ask: &JmapSendAsk) -> &'static str {
    match ask {
        JmapSendAsk::Identities => "Identity/get",
        JmapSendAsk::Mailboxes => "Mailbox/get",
        JmapSendAsk::Upload(_) => "upload",
        JmapSendAsk::Import { .. } => "Email/import",
        JmapSendAsk::Submit(_) => "EmailSubmission/set",
        JmapSendAsk::Destroy(_) => "Email/set",
    }
}

fn kinds(asked: &[JmapSendAsk]) -> Vec<&'static str> {
    asked.iter().map(kind).collect()
}

fn identity(id: &str, email: &str) -> JmapIdentity {
    from_value(json!({ "id": id, "name": "", "email": email })).unwrap()
}

/// The `Email/import` answer of the one email imported, `email1`.
fn imported() -> JmapEmailImportOutput {
    let email = json!({ "id": "email1", "blobId": "blob1", "threadId": "t1", "size": 120 });
    JmapEmailImportOutput {
        new_state: "e2".into(),
        created: BTreeMap::from([("m0".into(), from_value(email).unwrap())]),
        not_created: BTreeMap::new(),
    }
}

/// The `EmailSubmission/set` answer of `s0`: created, or refused with
/// `refusal`.
fn submitted(refusal: Option<Value>) -> JmapEmailSubmissionSetOutput {
    let (created, not_created) = match refusal {
        Some(refusal) => (
            BTreeMap::new(),
            BTreeMap::from([("s0".into(), from_value(refusal).unwrap())]),
        ),
        None => (
            BTreeMap::from([("s0".into(), from_value(json!({ "id": "sub1" })).unwrap())]),
            BTreeMap::new(),
        ),
    };
    JmapEmailSubmissionSetOutput {
        new_state: "u2".into(),
        created,
        not_created,
        email_set: None,
    }
}

/// How an account answers a call: Jane's identity, Drafts and Sent, the
/// message imported and submitted.
fn account(ask: &JmapSendAsk) -> JmapSendReply {
    match ask {
        JmapSendAsk::Identities => JmapSendReply::Identities(Ok(vec![
            identity("i0", "other@example.com"),
            identity("i1", "Jane@Example.com"),
        ])),
        JmapSendAsk::Mailboxes => JmapSendReply::Mailboxes(Ok(vec![
            ("mb-inbox".into(), "Inbox".into(), "inbox".into()),
            ("mb-drafts".into(), "Drafts".into(), "drafts".into()),
            ("mb-sent".into(), "Sent".into(), "sent".into()),
        ])),
        JmapSendAsk::Upload(_) => JmapSendReply::Upload(Ok("blob1".into())),
        JmapSendAsk::Import { .. } => JmapSendReply::Import(Ok(imported())),
        JmapSendAsk::Submit(_) => JmapSendReply::Submit(Ok(submitted(None))),
        JmapSendAsk::Destroy(_) => JmapSendReply::Destroy(Ok(())),
    }
}

/// The account refusing the submission with `refusal`.
fn refusing(refusal: Value) -> impl FnMut(&JmapSendAsk) -> JmapSendReply {
    move |ask| match ask {
        JmapSendAsk::Submit(_) => JmapSendReply::Submit(Ok(submitted(Some(refusal.clone())))),
        ask => account(ask),
    }
}

#[test]
fn a_message_goes_through_drafts_to_sent_with_its_blind_copy_in_the_envelope() {
    let (asked, sent) = drive(None, account);

    assert!(sent.is_ok());
    assert_eq!(
        kinds(&asked),
        [
            "Identity/get",
            "Mailbox/get",
            "upload",
            "Email/import",
            "EmailSubmission/set"
        ]
    );
    let JmapSendAsk::Upload(uploaded) = &asked[2] else {
        unreachable!()
    };
    let uploaded = String::from_utf8(uploaded.clone()).unwrap();
    assert!(!uploaded.contains("Bcc"), "{uploaded}");
    assert!(uploaded.contains("Message-ID: <m1@example.com>"));
    let JmapSendAsk::Import { blob, drafts } = &asked[3] else {
        unreachable!()
    };
    assert_eq!((blob.as_str(), drafts.as_str()), ("blob1", "mb-drafts"));
    let JmapSendAsk::Submit(args) = &asked[4] else {
        unreachable!()
    };
    assert_eq!(
        to_value(args).unwrap(),
        json!({
            "create": { "s0": {
                "identityId": "i1",
                "emailId": "email1",
                "envelope": {
                    "mailFrom": { "email": "jane@example.com", "parameters": null },
                    "rcptTo": [
                        { "email": "ada@example.com", "parameters": null },
                        { "email": "bob@example.com", "parameters": null },
                        { "email": "carol@example.com", "parameters": null },
                    ],
                },
            } },
            "onSuccessUpdateEmail": { "#s0": {
                "mailboxIds/mb-drafts": null,
                "mailboxIds/mb-sent": true,
                "keywords/$draft": null,
            } },
        })
    );
}

#[test]
fn a_sender_the_server_refuses_is_refused_for_good_and_its_draft_destroyed() {
    let refusal = json!({ "type": "forbiddenFrom", "description": "Not yours" });

    let (asked, sent) = drive(None, refusing(refusal));

    let refused = sent.err().unwrap();
    assert!(!refused.taken);
    assert_eq!(refused.error.status, Some(REFUSED));
    assert_eq!(
        refused.error.message,
        "The server refused to send the message: JMAP forbiddenFrom: Not yours"
    );
    let Some(JmapSendAsk::Destroy(draft)) = asked.last() else {
        panic!("no draft destroyed: {:?}", kinds(&asked));
    };
    assert_eq!(draft, "email1");
}

/// A submission rate-limited is not refused for good, its draft destroyed
/// all the same: the next drain imports the message again. A destroy that
/// fails leaves a row in Drafts and changes nothing else.
#[test]
fn a_rate_limit_waits_for_the_next_drain() {
    let (asked, sent) = drive(None, refusing(json!({ "type": "rateLimit" })));

    assert_eq!(sent.err().unwrap().error.status, None);
    assert_eq!(kinds(&asked).last(), Some(&"Email/set"));

    let mut refusal = refusing(json!({ "type": "rateLimit" }));
    let (_, sent) = drive(None, |ask| match ask {
        JmapSendAsk::Destroy(_) => JmapSendReply::Destroy(Err(BridgeError::from("lost"))),
        ask => refusal(ask),
    });
    let failed = sent.err().unwrap();
    assert!(
        failed
            .error
            .message
            .starts_with("The server refused to send")
    );
}

#[test]
fn a_submission_whose_answer_never_came_keeps_its_draft() {
    let (asked, sent) = drive(None, |ask| match ask {
        JmapSendAsk::Submit(_) => JmapSendReply::Submit(Err(SendFailure {
            error: BridgeError::from("Connection reset"),
            taken: true,
        })),
        ask => account(ask),
    });

    assert!(sent.err().unwrap().taken);
    assert_eq!(
        kinds(&asked).last(),
        Some(&"EmailSubmission/set"),
        "the server may have sent it and filed it in Sent already"
    );
}

#[test]
fn an_import_the_server_refuses_is_refused_for_good() {
    let (asked, sent) = drive(None, |ask| match ask {
        JmapSendAsk::Import { .. } => {
            let refusal = from_value(json!({ "type": "invalidEmail" })).unwrap();
            JmapSendReply::Import(Ok(JmapEmailImportOutput {
                new_state: "e2".into(),
                created: BTreeMap::new(),
                not_created: BTreeMap::from([("m0".into(), refusal)]),
            }))
        }
        ask => account(ask),
    });

    assert_eq!(sent.err().unwrap().error.status, Some(REFUSED));
    assert_eq!(kinds(&asked).last(), Some(&"Email/import"));
}

/// No identity, no Drafts or a message larger than the server takes is
/// refused for good before anything is written, the mailboxes read only
/// once an identity sends.
#[test]
fn what_no_pass_changes_is_refused_before_anything_is_written() {
    let nobody = drive(None, |ask| match ask {
        JmapSendAsk::Identities => {
            JmapSendReply::Identities(Ok(vec![identity("i0", "other@example.com")]))
        }
        ask => account(ask),
    });
    let no_drafts = drive(None, |ask| match ask {
        JmapSendAsk::Mailboxes => JmapSendReply::Mailboxes(Ok(vec![(
            "mb-inbox".into(),
            "Inbox".into(),
            "inbox".into(),
        )])),
        ask => account(ask),
    });
    let too_large = drive(Some(10), account);

    let expected: [&[&str]; 3] = [
        &["Identity/get"],
        &["Identity/get", "Mailbox/get"],
        &["Identity/get", "Mailbox/get"],
    ];
    for ((asked, sent), expected) in [nobody, no_drafts, too_large].into_iter().zip(expected) {
        assert_eq!(kinds(&asked), expected);
        let refused = sent.err().unwrap();
        assert!(!refused.taken);
        assert_eq!(
            refused.error.status,
            Some(REFUSED),
            "{}",
            refused.error.message
        );
    }
}

/// A call failing before the submission's own leaves the message unsent,
/// and nothing more is asked.
#[test]
fn a_failure_before_the_submission_is_unsent() {
    let (asked, sent) = drive(None, |ask| match ask {
        JmapSendAsk::Upload(_) => {
            JmapSendReply::Upload(Err(BridgeError::from("Transport read failed")))
        }
        ask => account(ask),
    });

    assert!(!sent.err().unwrap().taken);
    assert_eq!(kinds(&asked).last(), Some(&"upload"));
}
