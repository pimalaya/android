//! # Graph mail tests
//!
//! The Graph mail decisions, each over hand-built Graph answers: where a
//! listing page is read from, a band's ceilings, a delta's rows, the
//! batches of reads and bodies, the copy probe and the folder roster.
//!
//! The sync engine driving these pages is io-pimdir's, tested there.

use std::{
    collections::{HashSet, VecDeque},
    env, fs,
    path::PathBuf,
    str::from_utf8,
};

use io_http::coroutine::HttpSendError;
use io_msgraph::v1::{
    rest::{
        batch::MsgraphBatchResponse,
        users::{
            contacts::MsgraphSingleValueExtendedProperty,
            mail_folders::MsgraphMailFolder,
            messages::{
                MsgraphEmailAddress, MsgraphMessage, delta::MsgraphMessageDeltaResponse,
                list::MsgraphMessageListResponse,
            },
        },
    },
    send::{MsgraphApiError, MsgraphSendError},
};
use serde::de::DeserializeOwned;
use serde_json::{Value, from_str, from_value, json, to_string, to_value};
use url::ParseError;

use crate::{
    client::msgraph::relative,
    error::{BridgeError, coroutine_error},
    mail::{
        listing::{GRAPH_PAGE, Listing, MailRequest, Named, Scope},
        msgraph::*,
    },
};

/// The folder's delta, which a next link or a delta link extends.
const DELTA: &str = "https://graph.microsoft.com/v1.0/me/mailFolders/inbox/messages/delta";

/// The pimdir spec io-pimdir vendors (spec/), so its vectors run against
/// the bridge: `PIMALAYA_IO_PIMDIR_SPEC`, else the source cargo fetched of
/// the io-pimdir rust/Cargo.lock locks, a git checkout or a registry
/// package.
fn io_pimdir_spec_dir() -> PathBuf {
    if let Ok(dir) = env::var("PIMALAYA_IO_PIMDIR_SPEC") {
        return PathBuf::from(dir);
    }

    let lock = include_str!("../../../Cargo.lock");
    let package = lock
        .split("[[package]]")
        .find(|package| package.contains("\nname = \"io-pimdir\"\n"))
        .expect("io-pimdir in Cargo.lock");
    let field = |name: &str| {
        package
            .lines()
            .find_map(|line| line.strip_prefix(name))
            .map(|value| value.trim_matches('"'))
            .unwrap_or_default()
    };
    let version = field("version = ");
    let source = field("source = ");

    let home = env::var("CARGO_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(env::var("HOME").unwrap()).join(".cargo"));
    let (root, name) = match source.split_once('#') {
        Some((_, commit)) => (home.join("git/checkouts"), commit[..7].to_string()),
        None => (home.join("registry/src"), format!("io-pimdir-{version}")),
    };
    let found = fs::read_dir(&root)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path().join(&name).join("spec"))
        .find(|spec| spec.join("vectors").is_dir());

    found.unwrap_or_else(|| {
        panic!(
            "no io-pimdir {version} spec with its vectors under {}: the \
             published crate leaves them out, point \
             PIMALAYA_IO_PIMDIR_SPEC at a checkout's spec/ (the devshell \
             sets it from flake.nix's ioPimdirVersion)",
            root.display()
        )
    })
}

/// A round's request, its `cursor` and `band` as Java forwards them.
fn round(cursor: Option<&str>, band: bool, covered: bool) -> MailRequest {
    MailRequest {
        listing: Listing::Round {
            cursor: cursor.map(String::from),
            band,
        },
        scope: Scope::default(),
        covered,
        received: None,
    }
}

/// A delta's request from `checkpoint`.
fn delta(checkpoint: &str) -> MailRequest {
    MailRequest {
        listing: Listing::Delta {
            checkpoint: checkpoint.into(),
        },
        scope: Scope::default(),
        covered: true,
        received: None,
    }
}

/// A scope from `since` on.
fn since(since: &str) -> Scope {
    Scope {
        since: Some(since.into()),
        until: None,
    }
}

/// A message a band page lists, sent at `date`.
fn sent(id: &str, date: Option<&str>) -> MsgraphMessage {
    MsgraphMessage {
        id: id.into(),
        sent_date_time: date.map(String::from),
        ..Default::default()
    }
}

/// A band page of `value`, `more` when Graph holds more past them.
fn listed(value: Vec<MsgraphMessage>, more: bool) -> MessagesPage {
    MessagesPage { value, more }
}

fn handles(items: &[Named]) -> Vec<&str> {
    items.iter().map(|item| item.handle.as_str()).collect()
}

/// A Graph page of `rows`, with its next or its delta link.
fn page<T>(rows: Value, next: Option<&str>, link: Option<&str>) -> T
where
    T: DeserializeOwned,
{
    let mut page = json!({ "value": rows });
    if let Some(next) = next {
        page["@odata.nextLink"] = json!(next);
    }
    if let Some(link) = link {
        page["@odata.deltaLink"] = json!(link);
    }
    from_value(page).unwrap()
}

/// An enumeration never asked for.
fn unasked() -> Result<Vec<String>, BridgeError> {
    panic!("no enumeration asked")
}

/// A failure as the bridge reads a Graph answer of `status`.
fn api_failure(status: u16, code: &str) -> BridgeError {
    let body = json!({ "error": { "code": code, "message": code } }).to_string();
    let mut api = MsgraphApiError::parse(status, [], body.as_bytes());
    api.method = "POST".into();
    coroutine_error(&MsgraphSendError::Api(Box::new(api)))
}

#[test]
fn a_band_filters_on_the_date_header_exactly() {
    let band = Band {
        since: Some("2026-09-01T00:00:00Z".into()),
        until: Some("2026-10-01T00:00:00Z".into()),
        inclusive: false,
    };
    assert_eq!(
        band.filter().as_deref(),
        Some("sentDateTime ge 2026-09-01T00:00:00Z and sentDateTime lt 2026-10-01T00:00:00Z"),
    );

    let resumed = Band {
        inclusive: true,
        ..band.clone()
    };
    assert_eq!(
        resumed.filter().as_deref(),
        Some("sentDateTime ge 2026-09-01T00:00:00Z and sentDateTime le 2026-10-01T00:00:00Z"),
        "a page resuming among one second's messages takes that second",
    );

    let first = Band {
        since: Some("2026-09-01T00:00:00Z".into()),
        ..Default::default()
    };
    assert_eq!(
        first.filter().as_deref(),
        Some("sentDateTime ge 2026-09-01T00:00:00Z")
    );
    assert_eq!(Band::default().filter(), None);
}

#[test]
fn a_permanent_delete_posts_the_action() {
    assert_eq!(
        permanent_delete_url("AAMk-1=").unwrap().as_str(),
        "https://graph.microsoft.com/v1.0/me/messages/AAMk-1=/permanentDelete"
    );
}

#[test]
fn a_read_by_id_expands_the_size_percent_encoded() {
    let url = message_url("AAMk-1=").unwrap();
    let expand = url
        .query_pairs()
        .find(|(key, _)| key == "$expand")
        .map(|(_, value)| value.into_owned());
    assert_eq!(
        expand.as_deref(),
        Some("singleValueExtendedProperties($filter=id eq 'Integer 0x0E08')")
    );

    // NOTE: a batch names it relative to the API version, no raw
    // space left in it.
    let batched = relative(&url);
    assert!(batched.starts_with("/me/messages/AAMk-1=?%24select="));
    assert!(!batched.contains(' '), "got: {batched}");
}

#[test]
fn the_size_is_the_expanded_mapi_size() {
    let sized = |value: &str| MsgraphMessage {
        id: "m1".into(),
        single_value_extended_properties: vec![MsgraphSingleValueExtendedProperty {
            id: "Integer 0xe08".into(),
            value: value.into(),
        }],
        ..Default::default()
    };
    assert_eq!(graph_summary(&sized("48213")).size, Some(48213));
    assert_eq!(graph_summary(&sized("large")).size, None, "unparsable");
    assert_eq!(graph_summary(&sized("-1")).size, None, "negative");

    let bare = MsgraphMessage {
        id: "m2".into(),
        ..Default::default()
    };
    assert_eq!(graph_summary(&bare).size, None, "not expanded");
}

#[test]
fn the_date_is_the_sent_date_not_the_reception() {
    let message = MsgraphMessage {
        id: "m1".into(),
        sent_date_time: Some("2026-10-07T08:00:00Z".into()),
        received_date_time: Some("2026-10-07T08:05:00Z".into()),
        ..Default::default()
    };
    assert_eq!(
        graph_summary(&message).date.as_deref(),
        Some("2026-10-07T08:00:00Z")
    );

    // NOTE: a message with no `Date` has none, never the reception time
    // (Annex A.1: `NULL`).
    let undated = MsgraphMessage {
        id: "m2".into(),
        received_date_time: Some("2026-10-07T08:05:00Z".into()),
        ..Default::default()
    };
    assert_eq!(graph_summary(&undated).date, None);
}

#[test]
fn the_summary_reads_the_select() {
    let recipient = |name: &str, address: &str| MsgraphRecipient {
        email_address: MsgraphEmailAddress {
            name: Some(name.into()),
            address: Some(address.into()),
        },
    };
    let message = MsgraphMessage {
        id: "m1".into(),
        subject: Some("Hello".into()),
        from: Some(recipient("Ana", "Ana@Example.org")),
        to_recipients: MsgraphField::Set(vec![recipient("Bo", "bo@example.org")]),
        internet_message_id: Some("<m1@example.org>".into()),
        has_attachments: Some(true),
        ..Default::default()
    };

    let summary = graph_summary(&message);
    assert_eq!(summary.message_id.as_deref(), Some("m1@example.org"));
    assert_eq!(summary.sender.as_deref(), Some("ana@example.org"));
    assert_eq!(summary.sender_name.as_deref(), Some("Ana"));
    assert_eq!(summary.to.len(), 1);
    assert_eq!(summary.attachment, Some(true));
}

/// Graph's `subject` is decoded already: a row listing no header fields
/// keeps a subject that literally holds an encoded word as Graph serves it.
#[test]
fn a_subject_graph_decoded_is_not_decoded_again() {
    let message = MsgraphMessage {
        id: "m1".into(),
        subject: Some("Write =?utf-8?q?x?= to encode".into()),
        ..Default::default()
    };

    assert_eq!(
        graph_summary(&message).subject,
        "Write =?utf-8?q?x?= to encode"
    );
}

/// pimdir's mail fixtures whose raw reading a decoded one may miss
/// (vectors/summaries.json).
const FIXTURES: [&str; 10] = [
    "fixtures/mail-id-comment.eml",
    "fixtures/mail-bracketless-id.eml",
    "fixtures/mail-repeated-fields.eml",
    "fixtures/mail-folded-subject.eml",
    "fixtures/mail-military-zone.eml",
    "fixtures/mail-charset-windows-1252.eml",
    "fixtures/mail-charset-iso-8859-2.eml",
    "fixtures/mail-charset-iso-2022-jp.eml",
    "fixtures/mail-charset-gbk.eml",
    "fixtures/mail-charset-replacement.eml",
];

/// One fixture of [`FIXTURES`]: its header fields as Graph lists them,
/// and the case vectors/summaries.json states for it.
struct Vector {
    fixture: &'static str,
    fields: Vec<(String, String)>,
    case: Value,
}

impl Vector {
    /// Every fixture of [`FIXTURES`], from io-pimdir's vendored spec.
    fn all() -> Vec<Self> {
        let spec = io_pimdir_spec_dir().join("vectors");
        let text = fs::read_to_string(spec.join("summaries.json")).unwrap();
        let vectors: Value = from_str(&text).unwrap();
        assert_eq!(vectors["v"], 3, "summaries.json at another version");

        let cases = vectors["cases"].as_array().unwrap();
        FIXTURES
            .into_iter()
            .map(|fixture| {
                let case = cases
                    .iter()
                    .find(|case| case["fixture"] == fixture)
                    .unwrap_or_else(|| panic!("no case for {fixture}"));
                let raw = fs::read(spec.join(fixture)).unwrap();
                Self {
                    fixture,
                    fields: header_fields(&raw),
                    case: case.clone(),
                }
            })
            .collect()
    }

    /// The first value the fixture states for the field `name`.
    fn field(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(field, _)| field.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// What `named` misses of the case, the size and the mark aside (Graph's
    /// own on a row); none when it names the fixture as the case states.
    fn misses(&self, named: &Named) -> Vec<String> {
        let named = to_value(named).unwrap();
        let mail = &mail_view(&named["summary"]);
        let stated = &self.case["summary"];
        let mut misses = Vec::new();
        let mut check = |key: &str, got: &Value, want: &Value| {
            if got != want {
                misses.push(format!("{}: {key} {got}, stated {want}", self.fixture));
            }
        };

        check("link_id", &named["linkId"], &self.case["link_id"]);
        check("sort_key", &named["sortKey"], &self.case["sort_key"]);
        for key in [
            "message_id",
            "in_reply_to",
            "subject",
            "sender",
            "sender_name",
            "date",
        ] {
            check(key, &mail[key], &stated[key]);
        }
        let named_name = |address: &Value| {
            let mut address = address.clone();
            if address.get("name").is_none() {
                address["name"] = Value::Null;
            }
            address
        };
        let addresses = |rows: &Value| -> Value {
            rows.as_array()
                .map(|rows| rows.iter().map(named_name).collect())
                .unwrap_or_default()
        };
        check(
            "addresses",
            &addresses(&mail["addresses"]),
            &addresses(&self.case["addresses"]),
        );
        misses
    }
}

/// A message's summary row as the vectors state it (Annex A.1): its
/// `uid` as `message_id`, its `title` as `subject`, its `in-reply-to`
/// values as `in_reply_to` and its other values as `addresses`.
fn mail_view(row: &Value) -> Value {
    let values = row["values"].as_array().cloned().unwrap_or_default();
    let in_reply_to: Vec<Value> = values
        .iter()
        .filter(|value| value["role"] == "in-reply-to")
        .map(|value| value["value"].clone())
        .collect();
    let addresses: Vec<Value> = values
        .iter()
        .filter(|value| value["role"] != "in-reply-to")
        .map(|value| {
            let mut address = json!({
                "role": value["role"],
                "position": value["position"],
                "address": value["value"],
            });
            if let Some(name) = value.get("name") {
                address["name"] = name.clone();
            }
            address
        })
        .collect();
    let mut view = json!({
        "in_reply_to": in_reply_to,
        "addresses": addresses,
        "subject": row["title"],
    });
    for (key, column) in [
        ("message_id", "uid"),
        ("sender", "sender"),
        ("sender_name", "sender_name"),
        ("date", "date"),
        ("size", "size"),
        ("attachment", "attachment"),
    ] {
        if let Some(value) = row.get(column) {
            view[key] = value.clone();
        }
    }
    view
}

/// Each header field of a message's header block as name and value in
/// document order, as a source listing header fields in JSON serves them:
/// the value trimmed at both ends, the line breaks of a folded one kept.
fn header_fields(raw: &[u8]) -> Vec<(String, String)> {
    let end = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("a header block");
    let header = from_utf8(&raw[..end + 2]).expect("an ASCII header block");

    let mut fields: Vec<(String, String)> = Vec::new();
    for line in header.split_inclusive("\r\n") {
        match fields.last_mut() {
            Some((_, value)) if line.starts_with([' ', '\t']) => value.push_str(line),
            _ => {
                if let Some((name, value)) = line.split_once(':') {
                    fields.push((name.into(), value.into()));
                }
            }
        }
    }
    for (_, value) in &mut fields {
        *value = value.trim().into();
    }
    fields
}

/// A row as a read selecting `internetMessageHeaders` answers it: `fields`
/// in their order, repeated names kept, beside the members Graph decodes,
/// which here state another message.
fn headed_row(id: &str, fields: &[(String, String)]) -> Value {
    let headers: Vec<Value> = fields
        .iter()
        .map(|(name, value)| json!({ "name": name, "value": value }))
        .collect();
    json!({
        "id": id,
        "subject": "As Graph decodes it",
        "from": { "emailAddress": { "name": "Decoded", "address": "decoded@example.net" } },
        "toRecipients": [],
        "sentDateTime": "2001-01-01T00:00:00Z",
        "internetMessageId": "<decoded@example.net>",
        "internetMessageHeaders": headers,
    })
}

/// A row as the listing names it.
fn named_row(row: Value) -> Named {
    let message: MsgraphMessage = from_value(row).unwrap();
    Named::new(message.id.clone(), Vec::new(), graph_summary(&message))
}

/// A row listing its header fields is named off them as its body would
/// name it (pimdir STORAGE Annex A.1), each from its first entry, whatever
/// Graph decodes beside them; Graph stating no mark, the top-level
/// `Content-Type` makes it, as on the `Meta` tier of a body.
#[test]
fn a_row_listing_its_header_fields_is_named_as_the_vectors_state() {
    let mut misses = Vec::new();
    for vector in Vector::all() {
        let named = named_row(headed_row("m1", &vector.fields));
        misses.extend(vector.misses(&named));

        let mail = &mail_view(&to_value(&named).unwrap()["summary"]);
        let mark = vector.case["meta_attachment"] == 1;
        if mail["attachment"] != mark {
            let got = &mail["attachment"];
            misses.push(format!("{}: attachment {got}", vector.fixture));
        }
    }
    assert!(misses.is_empty(), "{}", misses.join("\n"));
}

/// On a row listing its header fields the size and the attachment mark
/// stay Graph's own, the top-level `Content-Type` making the mark only
/// where Graph states none.
#[test]
fn a_row_listing_its_header_fields_keeps_the_size_and_the_mark_graph_states() {
    let fields = [
        ("In-Reply-To".into(), "<p-1@example.org>".into()),
        ("Content-Type".into(), "multipart/mixed; boundary=b".into()),
    ];
    let row = |mark: Option<bool>| {
        let mut row = headed_row("m1", &fields);
        row["singleValueExtendedProperties"] = json!([{ "id": "Integer 0xe08", "value": "48213" }]);
        if let Some(mark) = mark {
            row["hasAttachments"] = json!(mark);
        }
        graph_summary(&from_value(row).unwrap())
    };

    let stated = row(Some(false));
    assert_eq!(stated.in_reply_to, ["p-1@example.org"]);
    assert_eq!(stated.size, Some(48213));
    assert_eq!(stated.attachment, Some(false), "Graph's own mark");
    assert_eq!(row(None).attachment, Some(true), "the Content-Type's");
}

/// A row listing no header field, the member left out, answered empty or
/// `null`, keeps the reading of what Graph decodes, its
/// `internetMessageId` read as a `Message-ID` field is (Annex A.1).
#[test]
fn a_row_listing_no_header_field_is_keyed_by_its_internet_message_id() {
    let mut misses = Vec::new();
    let mut run = 0;
    for vector in Vector::all() {
        let Some(id) = vector.field("Message-ID") else {
            continue;
        };
        for headers in [None, Some(json!([])), Some(Value::Null)] {
            let mut row = headed_row("m1", &[]);
            row["internetMessageId"] = json!(id);
            match headers {
                Some(headers) => row["internetMessageHeaders"] = headers,
                None => {
                    row.as_object_mut()
                        .unwrap()
                        .remove("internetMessageHeaders");
                }
            }
            run += 1;

            let named = to_value(named_row(row)).unwrap();
            let mail = &mail_view(&named["summary"]);
            for (key, got) in [
                ("link_id", &named["linkId"]),
                ("message_id", &mail["message_id"]),
            ] {
                let want = &vector.case["summary"]["message_id"];
                if got != want {
                    misses.push(format!("{}: {key} {got}, stated {want}", vector.fixture));
                }
            }
            assert_eq!(mail["subject"], "As Graph decodes it", "{}", vector.fixture);
            assert_eq!(mail["sender"], "decoded@example.net", "{}", vector.fixture);
            assert_eq!(mail["date"], "2001-01-01T00:00:00Z", "{}", vector.fixture);
        }
    }
    assert_eq!(run, 21, "seven fixtures state a Message-ID");
    assert!(misses.is_empty(), "{}", misses.join("\n"));
}

/// A round names no cursor on its first page: one the coverage holds walks
/// the delta's first pass (where a first chunk never goes, no delta link
/// existing yet), any other lists a band from no ceiling.
#[test]
fn an_uncovered_round_lists_a_band_and_a_covered_one_walks_the_delta() {
    assert_eq!(
        route(&round(None, false, false)),
        Route::Band(Ceiling::default())
    );
    assert_eq!(route(&round(None, false, true)), Route::DeltaPage(None));
    assert_eq!(
        route(&round(None, true, true)),
        Route::Band(Ceiling::default()),
        "a band round lists its band however covered"
    );
}

/// An interrupted round resumes from the page its cursor names: the
/// delta's next link, or the ceiling a band page left.
#[test]
fn an_interrupted_round_resumes_from_its_page() {
    let next = format!("{DELTA}?$skiptoken=2");
    let cursor = format!("delta:{next}");
    assert_eq!(
        route(&round(Some(&cursor), false, true)),
        Route::DeltaPage(Some(&next))
    );

    let ceiling = Ceiling {
        until: Some("2026-10-01T10:00:00Z".into()),
        inclusive: true,
        seen: vec!["m1".into()],
    };
    let cursor = format!("band:{}", to_string(&ceiling).unwrap());
    assert_eq!(
        route(&round(Some(&cursor), true, false)),
        Route::Band(ceiling)
    );

    let link = format!("{DELTA}?$deltatoken=t");
    let checkpoint = format!("graph-delta:{link}");
    assert_eq!(route(&delta(&checkpoint)), Route::Delta(&link));
}

/// A checkpoint or a cursor from before (a filtered delta's link) is
/// refused before any request, the round restarting.
#[test]
fn a_link_or_cursor_from_before_is_refused() {
    let filtered = format!("{DELTA}?$deltatoken=t");
    assert_eq!(route(&delta(&filtered)), Route::Rejected);
    assert_eq!(
        route(&round(Some(&filtered), false, false)),
        Route::Rejected
    );
    assert_eq!(
        route(&round(Some("band:not a ceiling"), true, false)),
        Route::Rejected
    );
}

/// A link Graph expired (410) is refused, the round making another first
/// pass over the delta rather than relisting a band; a first pass refused
/// so fails.
#[test]
fn an_expired_link_makes_another_without_relisting() {
    let link = format!("{DELTA}?$deltatoken=t");
    assert!(delta_expired(Some(410), Some(&link)));
    assert!(!delta_expired(Some(410), None), "a first pass refused");
    assert!(!delta_expired(Some(404), Some(&link)));
    assert!(!delta_expired(None, Some(&link)));

    assert_eq!(route(&round(None, false, true)), Route::DeltaPage(None));
}

/// A delta reports every change whatever the date: a removal vanishes, a
/// row dated out of scope is dropped, one in it listed unnamed by its
/// markers.
#[test]
fn a_delta_drops_what_lies_out_of_scope() {
    let rows: MsgraphMessageDeltaResponse = page(
        json!([
            { "id": "old", "sentDateTime": "2026-08-01T00:00:00Z" },
            { "id": "new", "sentDateTime": "2026-10-02T00:00:00Z" },
            { "id": "gone", "@removed": { "reason": "deleted" } },
            { "id": "read", "sentDateTime": "2026-10-01T00:00:00Z", "isRead": true },
            { "id": "flagged", "sentDateTime": "2026-10-01T00:00:00Z",
              "flag": { "flagStatus": "flagged" } },
        ]),
        None,
        None,
    );
    let mut items = Vec::new();
    let mut vanished = Vec::new();
    changes(
        rows.value,
        &since("2026-09-01T00:00:00Z"),
        &mut items,
        &mut vanished,
    );

    assert_eq!(handles(&items), ["new", "read", "flagged"]);
    assert_eq!(vanished, ["gone"]);
    assert!(items.iter().all(|item| item.summary.is_none()), "unnamed");
    assert_eq!(items[1].flags, ["\\Seen"]);
    assert_eq!(items[2].flags, ["\\Flagged"]);
    assert_eq!(items[0].server_object_id.as_deref(), Some("new"));
}

/// A row with no `sentDateTime` lies in every scope: the delta keeps it,
/// whatever changed before its link existed.
#[test]
fn what_changes_before_the_delta_link_exists_is_not_lost() {
    let rows: MsgraphMessageDeltaResponse = page(
        json!([
            { "id": "undated" },
            { "id": "arrived", "sentDateTime": "2026-10-02T00:00:00Z" },
        ]),
        None,
        None,
    );
    let mut items = Vec::new();
    let mut vanished = Vec::new();
    changes(
        rows.value,
        &since("2026-09-01T00:00:00Z"),
        &mut items,
        &mut vanished,
    );

    assert_eq!(handles(&items), ["undated", "arrived"]);
    assert!(vanished.is_empty());
}

/// A band page resumes below the oldest second it reached, inclusively,
/// skipping the ids it listed at that second: messages of one second cut
/// by a page's end are each listed once, a ceiling that did not move
/// keeping what it saw.
#[test]
fn a_band_pages_through_one_second_without_loss() {
    let scope = Scope::default();
    let first = listed(
        vec![
            sent("t0", Some("2026-10-01T12:00:00Z")),
            sent("t1", Some("2026-10-01T11:00:00Z")),
            sent("t2", Some("2026-10-01T10:00:00Z")),
            sent("t3", Some("2026-10-01T10:00:00Z")),
        ],
        true,
    );
    let (items, next) = next_ceiling(Ceiling::default(), first, &scope);
    assert_eq!(handles(&items), ["t0", "t1", "t2", "t3"]);
    let next = next.expect("more below");
    assert_eq!(next.until.as_deref(), Some("2026-10-01T10:00:00Z"));
    assert!(next.inclusive);
    assert_eq!(next.seen, ["t2", "t3"]);

    let band = band_of(&scope, &next);
    assert_eq!(
        band.filter().as_deref(),
        Some("sentDateTime le 2026-10-01T10:00:00Z"),
        "the second it reached, again"
    );

    let second = listed(
        vec![
            sent("t2", Some("2026-10-01T10:00:00Z")),
            sent("t3", Some("2026-10-01T10:00:00Z")),
            sent("t4", Some("2026-10-01T10:00:00Z")),
        ],
        true,
    );
    let (items, next) = next_ceiling(next, second, &scope);
    assert_eq!(handles(&items), ["t4"]);
    let next = next.expect("more below");
    assert_eq!(next.until.as_deref(), Some("2026-10-01T10:00:00Z"));
    assert_eq!(next.seen, ["t4", "t2", "t3"], "what it saw kept");

    let third = listed(
        vec![
            sent("t4", Some("2026-10-01T10:00:00Z")),
            sent("t5", Some("2026-10-01T09:00:00Z")),
        ],
        true,
    );
    let (items, next) = next_ceiling(next, third, &scope);
    assert_eq!(handles(&items), ["t5"]);
    assert_eq!(next.unwrap().seen, ["t5"], "a ceiling moved forgets");
}

/// A page of one second listed whole already goes on below that second,
/// exclusively, never by offset.
#[test]
fn a_second_holding_more_than_a_page_goes_on_below_it() {
    let ceiling = Ceiling {
        until: Some("2026-10-01T11:00:00Z".into()),
        inclusive: true,
        seen: vec!["t0".into(), "t1".into()],
    };
    let seen = listed(
        vec![
            sent("t0", Some("2026-10-01T11:00:00Z")),
            sent("t1", Some("2026-10-01T11:00:00Z")),
        ],
        true,
    );
    let (items, next) = next_ceiling(ceiling, seen, &Scope::default());
    assert!(items.is_empty());
    let next = next.expect("more below");
    assert_eq!(next.until.as_deref(), Some("2026-10-01T11:00:00Z"));
    assert!(!next.inclusive);
    assert!(next.seen.is_empty());
    assert_eq!(
        band_of(&Scope::default(), &next).filter().as_deref(),
        Some("sentDateTime lt 2026-10-01T11:00:00Z")
    );

    let undated = listed(vec![sent("u0", None), sent("u1", None)], true);
    let (items, next) = next_ceiling(Ceiling::default(), undated, &Scope::default());
    assert_eq!(handles(&items), ["u0", "u1"]);
    assert_eq!(next, None, "no ceiling resumes below undated mail");
}

/// A band lists from its scope's floor alone, its first page under no
/// ceiling, and names a message by its `Date`: one sent after its `Date`
/// lands in the band that `Date` falls in.
#[test]
fn a_band_lists_a_message_sent_after_its_date() {
    let scope = since("2026-09-28T00:00:00Z");
    let band = band_of(&scope, &Ceiling::default());
    assert_eq!(
        band.filter().as_deref(),
        Some("sentDateTime ge 2026-09-28T00:00:00Z")
    );

    let late: MsgraphMessage = from_value(json!({
        "id": "late",
        "sentDateTime": "2026-10-01T00:00:00Z",
        "internetMessageHeaders": [
            { "name": "Date", "value": "Mon, 28 Sep 2026 10:00:00 +0000" },
        ],
    }))
    .unwrap();
    let (items, _) = next_ceiling(Ceiling::default(), listed(vec![late], false), &scope);
    assert_eq!(handles(&items), ["late"]);
    let summary = to_value(&items[0]).unwrap();
    assert_eq!(summary["summary"]["date"], "2026-09-28T10:00:00Z");
}

/// The `sentDateTime` filter misses an undated message, so a band round's
/// last page hands the folder's every id, every page narrowed (SYNC §4).
#[test]
fn a_band_rounds_last_page_hands_the_folders_every_id() {
    let scope = Scope::default();
    let more = listed(vec![sent("t0", Some("2026-10-01T12:00:00Z"))], true);
    let page = band_round_page(Ceiling::default(), more, &scope, unasked).unwrap();
    assert!(page.narrowed);
    assert!(page.enumerated.is_none());
    assert!(page.cursor.unwrap().starts_with("band:"));
    assert!(page.checkpoint.is_none(), "a band hands no checkpoint");

    let last = listed(vec![sent("t1", Some("2026-10-01T11:00:00Z"))], false);
    let every = || Ok(vec!["t0".into(), "t1".into(), "undated".into()]);
    let page = band_round_page(Ceiling::default(), last, &scope, every).unwrap();
    assert!(page.narrowed);
    assert_eq!(page.cursor, None);
    assert_eq!(page.enumerated.unwrap(), ["t0", "t1", "undated"]);
}

/// A folder's ids are listed by `$skip` from what was listed, until a page
/// comes with no next link or empty.
#[test]
fn a_folders_ids_are_listed_page_by_page_by_skip() {
    let mut skips = Vec::new();
    let ids = enumerate_ids(|skip| {
        skips.push(skip);
        Ok(match skip {
            None => page(json!([{ "id": "a" }, { "id": "b" }]), Some("next"), None),
            Some(2) => page(json!([{ "id": "c" }]), Some("next"), None),
            _ => page(json!([]), Some("next"), None),
        })
    })
    .unwrap();
    assert_eq!(ids, ["a", "b", "c"]);
    assert_eq!(skips, [None, Some(2), Some(3)], "an empty page ends it");

    let ids = enumerate_ids(|_| {
        Ok(page::<MsgraphMessageListResponse>(
            json!([{ "id": "a" }]),
            None,
            None,
        ))
    })
    .unwrap();
    assert_eq!(ids, ["a"]);
}

/// A row the delta's first pass leaves out by `sentDateTime` may hold a
/// `Date` in scope: under a bound every page of its round is narrowed and
/// the last hands the folder's every id, those left out among them.
#[test]
fn a_delta_round_keeps_a_member_its_sent_date_leaves_out() {
    let scope = since("2026-09-01T00:00:00Z");
    let next = format!("{DELTA}?$skiptoken=2");
    let first: MsgraphMessageDeltaResponse = page(
        json!([{ "id": "in", "sentDateTime": "2026-10-01T00:00:00Z" }]),
        Some(&next),
        None,
    );
    let reply = delta_round_page(first, &scope, unasked).unwrap();
    assert!(reply.narrowed);
    assert_eq!(
        reply.cursor.as_deref(),
        Some(format!("delta:{next}").as_str())
    );
    assert!(reply.enumerated.is_none());

    let link = format!("{DELTA}?$deltatoken=t");
    let last: MsgraphMessageDeltaResponse = page(
        json!([
            { "id": "sent-before", "sentDateTime": "2026-08-01T00:00:00Z" },
            { "id": "gone", "@removed": { "reason": "deleted" } },
        ]),
        None,
        Some(&link),
    );
    let every = || Ok(vec!["in".into(), "sent-before".into()]);
    let reply = delta_round_page(last, &scope, every).unwrap();
    assert!(reply.narrowed);
    assert!(reply.items.is_empty(), "left out by its sentDateTime");
    assert_eq!(reply.enumerated.unwrap(), ["in", "sent-before"]);
    assert_eq!(reply.vanished, ["gone"]);
    assert_eq!(reply.cursor, None);
    assert_eq!(
        reply.checkpoint.as_deref(),
        Some(format!("graph-delta:{link}").as_str())
    );
}

/// An open scope leaves no row out: its delta round is neither narrowed
/// nor enumerating; a page with no link fails.
#[test]
fn a_delta_round_under_a_bound_hands_the_folders_every_id() {
    let link = format!("{DELTA}?$deltatoken=t");
    let last: MsgraphMessageDeltaResponse = page(
        json!([{ "id": "old", "sentDateTime": "2001-01-01T00:00:00Z" }]),
        None,
        Some(&link),
    );
    let reply = delta_round_page(last, &Scope::default(), unasked).unwrap();
    assert!(!reply.narrowed);
    assert!(reply.enumerated.is_none());
    assert_eq!(handles(&reply.items), ["old"]);

    let linkless: MsgraphMessageDeltaResponse = page(json!([]), None, None);
    assert!(delta_round_page(linkless, &Scope::default(), unasked).is_err());
}

/// Every read naming a member selects its header fields (pimdir STORAGE
/// Annex A.1): a band's `/messages` page and a read by id, batched or
/// alone, and each member is named off them; an item the batch does not
/// serve is read again alone, one gone left out.
#[test]
fn every_read_naming_a_member_selects_its_header_fields() {
    let headers = |select: Option<&str>| {
        select
            .into_iter()
            .flat_map(|select| select.split(','))
            .any(|name| name == "internetMessageHeaders")
    };
    let params = band_params(Some("sentDateTime ge 2026-09-01T00:00:00Z"), GRAPH_PAGE);
    assert!(headers(params.select), "a band page");
    assert_eq!(params.orderby, Some("sentDateTime desc"));
    assert_eq!(params.filter, Some("sentDateTime ge 2026-09-01T00:00:00Z"));
    assert_eq!(params.top, Some(GRAPH_PAGE));

    let url = message_url("m1").unwrap();
    let select = url
        .query_pairs()
        .find(|(key, _)| key == "$select")
        .map(|(_, value)| value.into_owned());
    assert!(headers(select.as_deref()), "a read by id");
    assert!(relative(&url).starts_with("/me/messages/m1?"), "batched");

    let vectors = Vector::all();
    let vector = &vectors[0];
    let reply = |status, body| MsgraphBatchResponse {
        id: "0".into(),
        status,
        body: Some(body),
        ..Default::default()
    };
    let Item::Read(message) = batch_item(reply(200, headed_row("m1", &vector.fields))) else {
        panic!("a row read");
    };
    let mut items = Vec::new();
    named(*message, &Scope::default(), &mut items);
    let misses = vector.misses(&items[0]);
    assert!(misses.is_empty(), "{}", misses.join("\n"));

    let unavailable = json!({ "error": { "code": "ServiceUnavailable" } });
    assert!(matches!(batch_item(reply(503, unavailable)), Item::Again));
    assert!(matches!(batch_item(reply(200, json!("?"))), Item::Again));
    let missing = json!({ "error": { "code": "ErrorItemNotFound" } });
    assert!(matches!(batch_item(reply(404, missing)), Item::Gone));
}

/// Bodies go 20 and [`BATCH_BYTES`] declared a `$batch`; one past
/// [`ALONE_BYTES`] or sizeless is read alone.
#[test]
fn bodies_go_twenty_and_four_megabytes_a_batch_the_large_alone() {
    let mut wanted = Vec::new();
    for index in 0..50 {
        wanted.push((format!("m{index:02}"), Some(40_000)));
    }
    wanted.push(("large".into(), Some(3_000_000)));
    wanted.push(("unsized".into(), None));
    for index in 0..10 {
        wanted.push((format!("h{index}"), Some(ALONE_BYTES - 1)));
    }

    let (batches, alone) = plan_batches(&wanted);
    let sizes: Vec<usize> = batches.iter().map(Vec::len).collect();
    assert_eq!(sizes, [20, 20, 13, 4, 3], "twenty, then four megabytes");
    assert_eq!(alone, ["large", "unsized"]);
    let batched: Vec<&String> = batches.iter().flatten().collect();
    let expected: Vec<&String> = wanted
        .iter()
        .map(|(id, _)| id)
        .filter(|id| !alone.contains(id))
        .collect();
    assert_eq!(batched, expected, "each once, in order");
    assert_eq!(plan_batches(&[]), (VecDeque::new(), Vec::new()));
}

/// A throttled item is batched again once, after the longest
/// `Retry-After` its batch named; throttled twice or failed, it is
/// dropped, gone apart, a body not base64 read alone.
#[test]
fn a_throttled_item_waits_its_retry_after_once() {
    let mut throttled = HashSet::new();
    let answers = vec![
        ("a".into(), Inner::Throttled(Some(2))),
        ("b".into(), Inner::Throttled(Some(1))),
        ("c".into(), Inner::Body(b"c".to_vec())),
        ("gone".into(), Inner::Gone),
        ("broken".into(), Inner::Failed("HTTP 500".into())),
        ("odd".into(), Inner::Undecoded),
    ];
    let taken = take_answers(answers, &mut throttled);
    assert_eq!(taken.bodies, [("c".to_string(), b"c".to_vec())]);
    assert_eq!(taken.again, ["a", "b"]);
    assert_eq!(taken.wait, 2, "the longest");
    assert_eq!(taken.gone, ["gone"], "gone apart from the failed");
    assert_eq!(taken.alone, ["odd"]);

    let answers = vec![
        ("a".into(), Inner::Body(b"a".to_vec())),
        ("b".into(), Inner::Throttled(Some(1))),
    ];
    let taken = take_answers(answers, &mut throttled);
    assert_eq!(taken.bodies, [("a".to_string(), b"a".to_vec())]);
    assert!(taken.again.is_empty(), "throttled twice, dropped");
    assert_eq!(taken.wait, 0);

    let unnamed = vec![("d".into(), Inner::Throttled(None))];
    assert_eq!(take_answers(unnamed, &mut throttled).wait, 1);
}

/// An expired token fails a read of bodies or sizes; any other failure of
/// a batch skips it.
#[test]
fn an_expired_token_fails_the_read() {
    assert_eq!(
        batch_failure(&api_failure(401, "InvalidAuthenticationToken")),
        Failure::Fail
    );
    assert_eq!(
        batch_failure(&api_failure(503, "ServiceUnavailable")),
        Failure::Skip
    );
    assert_eq!(
        batch_failure(&BridgeError::from("Graph batch not read")),
        Failure::Skip
    );
}

/// A copy run again after a lost answer first asks the target for the
/// message's `internetMessageId`, by one `$filter` quoting it as OData
/// does, so it is not copied twice.
#[test]
fn a_copy_run_again_after_a_lost_answer_files_one_copy() {
    let url = copy_probe("archive", "<o'neil@example.org>").unwrap();
    assert_eq!(url.path(), "/v1.0/me/mailFolders/archive/messages");
    let query: Vec<(String, String)> = url.query_pairs().into_owned().collect();
    let pair = |key: &str, value: &str| (key.to_string(), value.to_string());
    assert_eq!(
        query,
        [
            pair("$filter", "internetMessageId eq '<o''neil@example.org>'"),
            pair("$select", "id"),
            pair("$top", "1"),
        ]
    );
}

/// A `/` or a `%` in a folder's own name is escaped in its key, so a
/// top-level `A/B` and the child `B` of `A` are two collections, each shown
/// under its path as a person reads it, each role found by its folder id.
#[test]
fn a_slash_in_a_folders_own_name_keys_a_collection_of_its_own() {
    let folder = |id: &str, name: &str, children: u64| MsgraphMailFolder {
        id: id.into(),
        display_name: name.into(),
        child_folder_count: Some(children),
        ..Default::default()
    };
    let top = vec![
        folder("ab", "A/B", 0),
        folder("a", "A", 1),
        folder("pc", "100%", 0),
        folder("trash", "Deleted Items", 0),
    ];
    let roles = [(String::from("trash"), "trash")];
    let mut asked = Vec::new();
    let mut roster = graph_roster(top, &roles, |parent| {
        asked.push(parent.id.clone());
        Ok(vec![folder("b", "B", 0)])
    })
    .unwrap();
    roster.sort_by(|(a, _), (b, _)| a.cmp(b));
    assert_eq!(asked, ["a"], "the children of a parent alone");

    let roster: Vec<[&str; 4]> = roster
        .iter()
        .map(|(id, mailbox)| [id, &mailbox.name, &mailbox.label, &mailbox.role].map(String::as_str))
        .collect();
    let expected = [
        ["a", "A", "A", ""],
        ["ab", "A%2FB", "A/B", ""],
        ["b", "A/B", "A/B", ""],
        ["pc", "100%25", "100%", ""],
        ["trash", "Deleted Items", "Deleted Items", "trash"],
    ];
    assert_eq!(roster, expected);

    let failed = graph_roster(vec![folder("a", "A", 1)], &roles, |_| {
        Err(BridgeError::from("children not read"))
    });
    assert!(failed.is_err());
}

/// A send refused before any byte went out (an argument the coroutine
/// refuses, a URL or a body that would not build) or answered by a status
/// is not taken; a failure of the exchange may have sent it.
#[test]
fn a_send_refused_inside_the_coroutine_is_not_taken() {
    let refused = MsgraphSendError::InvalidRequest("no user".into());
    assert!(!send_taken(&refused));
    let unbuilt = MsgraphSendError::ParseUrl(ParseError::EmptyHost);
    assert!(!send_taken(&unbuilt));

    let lost = MsgraphSendError::Send(HttpSendError::UrlUnsupportedScheme("ftp".into()));
    assert!(send_taken(&lost));
}
