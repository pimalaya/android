//! # JMAP mail tests
//!
//! The JMAP mail decisions over hand-built answers: what a send goes by,
//! its submission's arguments and outcome, delta projection, the round
//! and enumeration queries, the roster, `Email/set` arguments and
//! refusals, blob download URLs. The send's order of calls is
//! [`crate::mail::jmap::send`]'s, tested there.

use std::collections::BTreeMap;

use io_jmap::{
    rfc8620::{get::JmapUnparsed, session::JmapSession},
    rfc8621::{
        email::{JmapEmail, import::JmapEmailImportItemError, set::JmapEmailSetItemError},
        email_submission::set::{JmapEmailSubmissionSetError, JmapEmailSubmissionSetOutput},
        identity::JmapIdentity,
        mailbox::JmapMailbox,
    },
};
use io_pimdir::summary::{PimdirSummary, mail::derive_meta};
use serde_json::{Value, from_str, from_value, json, to_value};

use crate::{
    error::{BridgeError, REFUSED, converged},
    mail::{
        SendFailure,
        compose::envelope,
        jmap::*,
        jmap_step::JmapDelta,
        listing::{MailPage, Named, Scope},
    },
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

/// A session serving `capabilities`, its primary accounts `primary`.
fn jmap_session(capabilities: Value, primary: Value) -> JmapSession {
    from_value(json!({
        "username": "jane@example.com",
        "accounts": {},
        "primaryAccounts": primary,
        "capabilities": capabilities,
        "apiUrl": "https://api.example.com/jmap/",
        "downloadUrl": "",
        "uploadUrl": "",
        "eventSourceUrl": "",
        "state": "s1",
    }))
    .unwrap()
}

/// A session whose mail account is `u42`, downloading from `template`.
fn session(template: &str) -> JmapSession {
    let mut session = jmap_session(json!({}), json!({ "urn:ietf:params:jmap:mail": "u42" }));
    session.download_url = template.to_string();
    session
}

fn identity(id: &str, email: &str) -> JmapIdentity {
    from_value(json!({ "id": id, "name": "", "email": email })).unwrap()
}

fn mailbox(id: &str, role: &str) -> (String, String, String) {
    (id.into(), id.into(), role.into())
}

/// The account's identities: none sends as Jane but by case.
fn identities() -> Vec<JmapIdentity> {
    vec![
        identity("i0", "other@example.com"),
        identity("i1", "Jane@Example.com"),
    ]
}

/// The account's mailboxes, by role.
fn mailboxes() -> Vec<(String, String, String)> {
    vec![
        mailbox("mb-inbox", "inbox"),
        mailbox("mb-drafts", "drafts"),
        mailbox("mb-sent", "sent"),
    ]
}

/// One email of a mail delta, filed in `mailboxes`.
fn filed(id: &str, mailboxes: &[&str]) -> JmapEmail {
    let mailbox_ids: BTreeMap<&str, bool> = mailboxes.iter().map(|id| (*id, true)).collect();
    from_value(json!({
        "id": id,
        "mailboxIds": mailbox_ids,
        "subject": id,
        "sentAt": "2026-10-10T12:00:00Z",
    }))
    .unwrap()
}

#[test]
fn a_mailbox_projects_the_account_changes_by_mailbox_ids() {
    let delta = JmapDelta {
        next: "s2".into(),
        emails: vec![
            filed("m1", &["inbox", "clients"]),
            filed("m2", &["archive"]),
        ],
        gone: vec!["m3".into()],
    };

    let inbox = project(&delta, "inbox", &Scope::default());
    let archive = project(&delta, "archive", &Scope::default());

    let members = |page: &MailPage| -> Vec<String> {
        page.items.iter().map(|item| item.handle.clone()).collect()
    };
    assert_eq!(members(&inbox), ["m1"]);
    assert_eq!(inbox.vanished, ["m3", "m2"]);
    assert_eq!(inbox.checkpoint.as_deref(), Some("s2"));
    assert_eq!(members(&archive), ["m2"]);
    assert_eq!(archive.vanished, ["m3", "m1"]);
}

#[test]
fn an_email_set_on_a_message_gone_answers_404_for_the_caller_to_converge() {
    let gone = JmapEmailSetItemError::NotFound { description: None };
    let failed = email_set_refusal("m1", Some(&gone)).unwrap_err();
    assert_eq!(failed.status, Some(404));
    assert!(converged(Err::<(), _>(failed)).unwrap().is_none());

    let refused = JmapEmailSetItemError::TooManyKeywords { description: None };
    assert_eq!(
        email_set_refusal("m1", Some(&refused)).unwrap_err().status,
        None
    );
    assert!(email_set_refusal("m1", Some(&refused)).unwrap_err().refused);
    let full = JmapEmailSetItemError::OverQuota { description: None };
    assert!(!email_set_refusal("m1", Some(&full)).unwrap_err().refused);
    assert!(email_set_refusal("m1", None).is_ok());
}

/// Every variable is filled, or the download reaches a path with a brace
/// in it and the server answers 404 rather than the message.
#[test]
fn a_download_url_leaves_no_variable_behind() {
    let session =
        session("https://api.example.com/jmap/download/{accountId}/{blobId}/{name}?accept={type}");

    let url = download_url(&session, "G12ab").unwrap();

    assert_eq!(
        url.as_str(),
        "https://api.example.com/jmap/download/u42/G12ab/message.eml?accept=message%2Frfc822"
    );
}

/// A blob id is opaque, so it routinely carries what a path separates
/// segments with.
#[test]
fn a_blob_id_is_encoded_rather_than_pasted() {
    let session = session("https://api.example.com/d/{accountId}/{blobId}");

    let url = download_url(&session, "a/b c").unwrap();

    assert_eq!(url.as_str(), "https://api.example.com/d/u42/a%2Fb%20c");
}

#[test]
fn a_relocation_trades_one_membership_for_the_other() {
    let args = to_value(relocation_args("m1", "inbox", "trash")).unwrap();

    assert_eq!(
        args,
        json!({ "update": { "m1": { "mailboxIds/trash": true, "mailboxIds/inbox": null } } })
    );
}

#[test]
fn a_copy_adds_a_membership() {
    let args = to_value(copy_args("m1", "archive")).unwrap();

    assert_eq!(
        args,
        json!({ "update": { "m1": { "mailboxIds/archive": true } } })
    );
}

#[test]
fn a_delete_destroys() {
    let args = to_value(destroy_args("m1")).unwrap();

    assert_eq!(args, json!({ "destroy": ["m1"] }));
}

/// A message is named from its raw header fields by the derivation a body
/// is read with (STORAGE Annex A.1), never from what the server parsed: a
/// `Date` in a military zone, a `Message-ID` with a comment and a subject
/// literally holding an encoded word read as the same bytes fetched whole.
#[test]
fn a_message_is_named_from_its_header_bytes() {
    let fields = [
        ("Message-ID", " <a@b> (comment)"),
        ("Date", " Sat, 10 Oct 2026 12:00:00 A"),
        ("From", " Jane <jane@example.com>"),
        ("To", " ada@example.com"),
        ("Subject", " =?utf-8?q?=3D=3Futf-8=3Fq=3Fx=3F=3D?="),
    ];
    let headers: Vec<Value> = fields
        .iter()
        .map(|(name, value)| json!({ "name": name, "value": value }))
        .collect();
    let email: JmapEmail = from_value(json!({
        "id": "m1",
        "mailboxIds": { "inbox": true },
        "size": 120,
        "hasAttachment": false,
        "messageId": ["a@b"],
        "subject": "=?utf-8?q?x?=",
        "from": [{ "name": "Jane", "email": "jane@example.com" }],
        "to": [{ "email": "ada@example.com" }],
        "sentAt": "2026-10-10T11:00:00Z",
        "headers": headers,
    }))
    .unwrap();
    let delta = JmapDelta {
        next: "s2".into(),
        emails: vec![email],
        gone: Vec::new(),
    };

    let page = project(&delta, "inbox", &Scope::default());

    let mut block = String::new();
    for (name, value) in fields {
        block.push_str(&format!("{name}:{value}\r\n"));
    }
    block.push_str("\r\n");
    let Some(PimdirSummary::Mail(summary)) =
        derive_meta(block.as_bytes(), Some(120), Some(false)).summary
    else {
        panic!("no mail summary");
    };
    let expected = Named::new("m1".into(), Vec::new(), summary);
    let named = &page.items[0];
    assert_eq!(named.link_id, expected.link_id);
    assert_eq!(
        to_value(&named.summary).unwrap(),
        to_value(&expected.summary).unwrap(),
    );
    let summary = to_value(&named.summary).unwrap();
    assert_eq!(summary["title"], "=?utf-8?q?x?=");
}

/// The plan of a send from Jane: her identity, Drafts and Sent.
fn plan(sent: Option<&str>) -> SendPlan {
    SendPlan {
        identity: "i1".into(),
        drafts: "mb-drafts".into(),
        sent: sent.map(String::from),
    }
}

/// The recipients of [`MESSAGE`], the blind one among them.
fn recipients() -> Vec<String> {
    envelope(MESSAGE.as_bytes()).unwrap().recipients
}

/// The submission sends as the plan's identity to every recipient, the
/// blind one in the envelope, then files the draft in Sent.
#[test]
fn a_submission_names_its_identity_its_blind_copy_and_files_in_sent() {
    let args = submission_args(
        &plan(Some("mb-sent")),
        "email1",
        "jane@example.com",
        &recipients(),
    );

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
fn an_account_with_no_sent_mailbox_keeps_no_copy() {
    let args = submission_args(&plan(None), "email1", "jane@example.com", &recipients());
    let args = to_value(args).unwrap();

    assert_eq!(args["onSuccessDestroyEmail"], json!(["#s0"]));
    assert!(args.get("onSuccessUpdateEmail").is_none());
}

#[test]
fn a_wildcard_identity_sends_as_any_address_of_its_domain() {
    let wildcard = vec![identity("i9", "*@example.com")];

    assert_eq!(
        sender_identity(&wildcard, "jane@example.com").unwrap(),
        "i9"
    );
    assert_eq!(
        sender_identity(&identities(), "jane@example.com").unwrap(),
        "i1",
        "compared without case"
    );
}

/// No identity, no Drafts or a message larger than the server takes is
/// refused for good.
#[test]
fn what_no_pass_changes_is_refused_before_anything_is_written() {
    let nobody = vec![identity("i0", "other@example.com")];
    let mut no_drafts = mailboxes();
    no_drafts.retain(|(_, _, role)| role != "drafts");

    let refusals = [
        sender_identity(&nobody, "jane@example.com").unwrap_err(),
        send_plan("i1".into(), &no_drafts, 10, None).unwrap_err(),
        send_plan("i1".into(), &mailboxes(), 11, Some(10)).unwrap_err(),
    ];

    for refused in &refusals {
        assert_eq!(refused.status, Some(REFUSED), "{}", refused.message);
    }
    let fits = send_plan("i1".into(), &mailboxes(), 10, Some(10));
    assert_eq!(fits.unwrap(), plan(Some("mb-sent")));
    let unsent = send_plan("i1".into(), &mailboxes()[..2], 10, None);
    assert_eq!(unsent.unwrap(), plan(None), "no Sent, no copy kept");
}

/// An answered submission naming `s0` created is sent; one refusing it
/// with `refusal`.
fn answered(refusal: Option<Value>) -> JmapEmailSubmissionSetOutput {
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

/// A sender the server refuses is refused for good, with what it said.
#[test]
fn a_sender_the_server_refuses_is_refused_for_good() {
    let refusal = json!({ "type": "forbiddenFrom", "description": "Not yours" });

    let refused = submission_outcome(answered(Some(refusal))).unwrap_err();

    assert_eq!(refused.status, Some(REFUSED));
    assert_eq!(
        refused.message,
        "The server refused to send the message: JMAP forbiddenFrom: Not yours"
    );
    assert_eq!(submission_outcome(answered(None)).unwrap(), None, "sent");
}

#[test]
fn a_rate_limit_waits_for_the_next_drain() {
    let failed = submission_outcome(answered(Some(json!({ "type": "rateLimit" })))).unwrap_err();

    assert_eq!(failed.status, None);
    assert!(!failed.refused);

    let nothing = JmapEmailSubmissionSetOutput {
        not_created: BTreeMap::new(),
        ..answered(None)
    };
    let nothing = JmapEmailSubmissionSetOutput {
        created: BTreeMap::new(),
        ..nothing
    };
    let empty = submission_outcome(nothing).unwrap_err();
    assert_eq!(empty.status, None, "answered with nothing");
}

/// A submission whose answer never came may have been sent, so it is taken
/// (its draft kept: the server may have filed it in Sent already); one
/// lost before its request went whole is not.
#[test]
fn a_submission_whose_answer_never_came_keeps_its_draft() {
    let lost = || Err(BridgeError::from("Connection reset"));

    let failed = submission_failure(lost(), true).unwrap_err();
    assert!(failed.taken);
    assert_eq!(failed.error.status, None);

    assert!(!submission_failure(lost(), false).unwrap_err().taken);
    assert!(submission_failure(Ok(Ok(answered(None))), true).is_ok());
}

#[test]
fn an_import_the_server_refuses_is_refused_for_good() {
    let import_error =
        |kind: &str| -> JmapEmailImportItemError { from_value(json!({ "type": kind })).unwrap() };

    for kind in ["invalidEmail", "tooLarge", "forbidden"] {
        let refused = import_refusal(import_error(kind));
        assert_eq!(refused.status, Some(REFUSED), "{kind}");
        assert!(
            refused
                .message
                .starts_with("The server refused the message: ")
        );
    }
    for kind in ["alreadyExists", "overQuota", "rateLimit"] {
        assert_eq!(import_refusal(import_error(kind)).status, None, "{kind}");
    }
}

/// A narrowed round's enumeration: `Email/query` filtered by the mailbox
/// alone, no date, ids only, its total asked for (SYNC §4); the paging is
/// [`paged`]'s, pure-tested in client/jmap.rs.
#[test]
fn a_mailboxs_every_id_is_queried_by_the_mailbox_alone() {
    let query = mailbox_ids_query("mb-inbox", 4, 2);

    assert_eq!(
        to_value(&query.filter).unwrap(),
        json!({ "inMailbox": "mb-inbox" })
    );
    assert!(query.calculate_total);
    assert_eq!(query.position, Some(4));
    assert_eq!(query.limit, Some(2));
    assert!(query.sort.is_none());
}

/// A mailbox io-jmap could not read is no mailbox gone: a roster leaving it
/// out would retire its collection, so the roster is refused.
#[test]
fn a_roster_holding_a_mailbox_unread_is_refused() {
    assert!(parsed(&[], "Mailbox/get").is_ok());

    let garbled = JmapUnparsed {
        id: Some("mb-odd".into()),
        error: "invalid type: integer `42`, expected a string".into(),
    };
    let err = parsed(&[garbled], "Mailbox/get").unwrap_err();

    assert!(
        err.message
            .starts_with("JMAP Mailbox/get is not whole, objects unread: 1"),
        "{}",
        err.message
    );
}

/// A `/` or a `%` in a mailbox's own name is escaped in its path, so a
/// top-level `A/B` and the child `B` of `A` are two collections.
#[test]
fn a_slash_in_a_mailboxs_own_name_keys_a_collection_of_its_own() {
    let mailboxes: Vec<JmapMailbox> = from_value(json!([
        { "id": "ab", "name": "A/B" },
        { "id": "a", "name": "A" },
        { "id": "b", "name": "B", "parentId": "a" },
        { "id": "pc", "name": "100%" },
        { "id": "mb-sent", "name": "Sent", "role": "sent" },
    ]))
    .unwrap();

    let roster = roster(mailboxes);

    let paths: Vec<(&str, &str, &str)> = roster
        .iter()
        .map(|(id, path, role)| (id.as_str(), path.as_str(), role.as_str()))
        .collect();
    assert_eq!(
        paths,
        [
            ("a", "A", ""),
            ("ab", "A%2FB", ""),
            ("b", "A/B", ""),
            ("mb-sent", "Sent", "sent"),
            ("pc", "100%25", ""),
        ]
    );
}

/// A message dated in a band and received three days after its `Date`,
/// past the band's ceiling and its margin, is listed: a round's
/// `Email/query` is bounded by the floor alone, less the margin, and the
/// message is named by its `Date`.
#[test]
fn a_band_lists_a_message_received_after_its_date() {
    let scope: Scope = from_value(json!({
        "since": "2026-10-01T00:00:00Z",
        "until": "2026-10-04T00:00:00Z",
    }))
    .unwrap();

    let query = round_query("mb-inbox", &scope, 50, 25);

    assert_eq!(
        to_value(&query.filter).unwrap(),
        json!({ "inMailbox": "mb-inbox", "after": "2026-09-29T00:00:00Z" })
    );
    assert_eq!(
        to_value(&query.sort).unwrap(),
        json!([{ "property": "receivedAt", "isAscending": false }])
    );
    assert_eq!(query.position, Some(50));
    assert_eq!(query.limit, Some(25));
    assert!(
        query
            .properties
            .is_some_and(|properties| properties.len() == 7)
    );

    let late: JmapEmail = from_value(json!({
        "id": "late",
        "mailboxIds": { "mb-inbox": true },
        "keywords": {},
        "size": 100,
        "hasAttachment": false,
        "receivedAt": "2026-10-06T12:00:00Z",
        "headers": [
            { "name": "Message-ID", "value": " <late@example.com>" },
            { "name": "Date", "value": " Sat, 03 Oct 2026 12:00:00 +0000" },
        ],
    }))
    .unwrap();
    assert_eq!(named(late, &scope).unwrap().handle, "late");
}

/// The submission answered 200 with a body that does not parse may have
/// been created, so its message is parked as possibly sent; one whose
/// arguments never serialized went nowhere, and neither did a message
/// whose upload was lost, before the submission's own request.
#[test]
fn a_jmap_submission_answered_200_unparsed_is_parked_uncertain() {
    let unparsed = from_str::<Value>("<html>accepted</html>").unwrap_err();
    assert!(submission_taken(
        &JmapEmailSubmissionSetError::ParseResponse(unparsed)
    ));
    assert!(submission_taken(
        &JmapEmailSubmissionSetError::MissingResponse
    ));

    let unbuilt = from_str::<Value>("{").unwrap_err();
    assert!(!submission_taken(
        &JmapEmailSubmissionSetError::SerializeArgs(unbuilt)
    ));

    let upload = SendFailure::from(BridgeError::from("Transport read failed"));
    assert!(!upload.taken, "nothing was submitted before the submission");
}
