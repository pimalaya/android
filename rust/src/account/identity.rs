//! # Identity
//!
//! The address a browser grant signed in as, against the account's.

use io_jmap::rfc8621::email_submission::JMAP_SUBMISSION_CAPABILITY;
use io_msgraph::v1::send::{MsgraphRequest, msgraph_send};
use log::warn;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::{
    account::{GOOGLE_PREFIX, JMAP_PREFIX, MSGRAPH_PREFIX, jmap_session_url},
    calendar::gcal::Gcal,
    client::{
        Auth, Client, Host,
        jmap::Jmap,
        msgraph::{IO, Msgraph, graph_url},
    },
    error::BridgeError,
    mail::gmail::Gmail,
};

/// The mail scope, under which the mailbox's profile names its address.
const MAIL_SCOPE: &str = "https://mail.google.com/";

/// The calendar scopes, under which the primary calendar is the address: the
/// full one, and the calendar list's older grants hold.
const CALENDAR_SCOPES: [&str; 2] = [
    "https://www.googleapis.com/auth/calendar",
    "https://www.googleapis.com/auth/calendar.calendarlist.readonly",
];

/// The hosts one token of that authorization server signs in to: its APIs,
/// not Gmail's IMAP and SMTP.
const GOOGLE_HOSTS: [&str; 3] = [
    "www.googleapis.com",
    "gmail.googleapis.com",
    "people.googleapis.com",
];

/// The consumer Gmail domains, one mailbox whatever its dots and tags.
const GMAIL_DOMAINS: [&str; 2] = ["gmail.com", "googlemail.com"];

/// The Graph API's host.
const GRAPH_HOST: &str = "graph.microsoft.com";

/// Where a grant's address is read.
#[derive(Debug, Eq, PartialEq)]
pub enum Identity {
    /// The JMAP session's `username` at the session URL, then its identities.
    Jmap(Url),
    /// Graph's `/me`: `mail`, else `userPrincipalName`, then SMTP proxies.
    Graph,
    /// The mailbox profile's address, then its send-as addresses.
    Mailbox,
    /// The primary calendar's id.
    Calendar,
}

/// What a grant signed in as, against the address it was asked for.
#[derive(Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GrantCheck {
    /// The address read, none where the grant's API names none.
    pub signed_as: Option<String>,
    /// Whether that is another address.
    pub refused: bool,
}

impl Identity {
    /// Where to read the address of a grant over `bases` with `scope`.
    pub fn of(bases: &[String], scope: &str) -> Option<Self> {
        if let Some(base) = bases.iter().find(|base| base.starts_with(JMAP_PREFIX)) {
            return jmap_session_url(base).ok().map(Self::Jmap);
        }

        let hosts: Vec<String> = bases
            .iter()
            .filter_map(|base| Url::parse(base).ok()?.host_str().map(str::to_lowercase))
            .collect();

        let google = bases.iter().any(|base| base.starts_with(GOOGLE_PREFIX))
            || hosts
                .iter()
                .any(|host| GOOGLE_HOSTS.contains(&host.as_str()));
        if google {
            let scopes: Vec<&str> = scope.split_whitespace().collect();
            if scopes.contains(&MAIL_SCOPE) {
                return Some(Self::Mailbox);
            }
            let calendar = scopes.iter().any(|scope| CALENDAR_SCOPES.contains(scope));
            return calendar.then_some(Self::Calendar);
        }

        let graph = bases.iter().any(|base| base.starts_with(MSGRAPH_PREFIX))
            || hosts.iter().any(|host| host == GRAPH_HOST);
        graph.then_some(Self::Graph)
    }

    /// Reads the addresses `token` signs in as, the one the API names first.
    pub fn read<H: Host>(
        &self,
        client: &mut Client<H>,
        token: &str,
    ) -> Result<Vec<String>, BridgeError> {
        match self {
            Self::Jmap(url) => {
                let mut jmap = Jmap {
                    client,
                    session_url: url.clone(),
                    auth: Auth::Bearer(token),
                };
                Ok(vec![jmap.session()?.username])
            }
            Self::Graph => {
                let auth = Auth::bearer(token);
                let mut url = graph_url("me")?;
                url.query_pairs_mut()
                    .append_pair("$select", "mail,userPrincipalName,proxyAddresses");
                let request = MsgraphRequest::get(&auth, url);
                let me: GraphMe = Msgraph { client, token }.run(msgraph_send(IO, request))?;
                Ok(graph_addresses(me))
            }
            Self::Mailbox => Ok(vec![Gmail { client, token }.address()?]),
            Self::Calendar => Ok(Gcal { client, token }.primary_id()?.into_iter().collect()),
        }
    }

    /// Reads the other addresses `token` sends as, where a call names them.
    pub fn aliases<H: Host>(
        &self,
        client: &mut Client<H>,
        token: &str,
    ) -> Result<Vec<String>, BridgeError> {
        match self {
            Self::Jmap(url) => {
                let mut jmap = Jmap {
                    client,
                    session_url: url.clone(),
                    auth: Auth::Bearer(token),
                };
                let mut calls = jmap.calls()?;
                if !calls
                    .session
                    .capabilities
                    .contains_key(JMAP_SUBMISSION_CAPABILITY)
                {
                    return Ok(Vec::new());
                }

                let identities = calls.identities()?;
                Ok(identities
                    .into_iter()
                    .map(|identity| identity.email)
                    .collect())
            }
            Self::Mailbox => Gmail { client, token }.send_as(),
            Self::Graph | Self::Calendar => Ok(Vec::new()),
        }
    }

    /// Whether `own` and `address` name one mailbox, ignoring case.
    fn same(&self, own: &str, address: &str) -> bool {
        match self {
            Self::Mailbox | Self::Calendar => gmail_mailbox(own) == gmail_mailbox(address),
            Self::Jmap(_) | Self::Graph => own.to_lowercase() == address.to_lowercase(),
        }
    }
}

impl<H: Host> Client<H> {
    /// Whether a grant over `bases` signed in as `address`; unread passes.
    pub fn check_grant(
        &mut self,
        bases: &[String],
        scope: &str,
        token: &str,
        address: &str,
    ) -> GrantCheck {
        let Some(identity) = Identity::of(bases, scope) else {
            return GrantCheck::default();
        };

        let read = identity.read(self, token);
        judge(&identity, read, address, || identity.aliases(self, token))
    }
}

/// Whether a grant whose `identity` read as `read` signed in as `address`,
/// the addresses it also sends as read by `aliases` only when `read` names
/// none of them.
///
/// An address unread, or a username that is no address, names no account
/// to compare: the grant passes. Aliases unread refuse it.
fn judge(
    identity: &Identity,
    read: Result<Vec<String>, BridgeError>,
    address: &str,
    aliases: impl FnOnce() -> Result<Vec<String>, BridgeError>,
) -> GrantCheck {
    let read = read.unwrap_or_else(|err| {
        warn!("grant identity unread: {err}");
        Vec::new()
    });

    // NOTE: a username that is no address names no account to compare.
    let Some(signed_as) = read.first().filter(|signed| signed.contains('@')) else {
        return GrantCheck::default();
    };

    let owns = |owned: &[String]| owned.iter().any(|own| identity.same(own, address));
    let refused = !owns(&read)
        && match aliases() {
            Ok(aliases) => !owns(&aliases),
            Err(err) => {
                warn!("grant aliases unread: {err}");
                true
            }
        };

    GrantCheck {
        signed_as: Some(signed_as.clone()),
        refused,
    }
}

/// The addresses Graph's `/me` names: `mail`, else `userPrincipalName`,
/// then the SMTP proxy addresses.
fn graph_addresses(me: GraphMe) -> Vec<String> {
    let proxies = me.proxy_addresses.into_iter().flatten();
    let smtp = proxies.filter_map(|proxy| {
        let (kind, address) = proxy.split_once(':')?;
        kind.eq_ignore_ascii_case("smtp")
            .then(|| address.to_string())
    });
    me.mail
        .or(me.user_principal_name)
        .into_iter()
        .chain(smtp)
        .collect()
}

/// Graph's `/me` as selected, its proxy addresses included.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphMe {
    mail: Option<String>,
    user_principal_name: Option<String>,
    proxy_addresses: Option<Vec<String>>,
}

/// An address lowercased, a consumer Gmail one as its mailbox's.
fn gmail_mailbox(address: &str) -> String {
    let address = address.to_lowercase();
    let Some((local, domain)) = address.rsplit_once('@') else {
        return address;
    };
    if !GMAIL_DOMAINS.contains(&domain) {
        return address;
    }

    let local = local.split_once('+').map_or(local, |(local, _)| local);
    format!("{}@gmail.com", local.replace('.', ""))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, from_value, json};

    use crate::{
        account::identity::{GrantCheck, Identity, graph_addresses, judge},
        error::BridgeError,
    };

    /// The calendar scope the app's Google client asks for.
    const CALENDAR_GRANT: &str = "https://www.googleapis.com/auth/calendar";

    /// The calendar scopes earlier releases asked for.
    const OLDER_CALENDAR_GRANT: &str = "https://www.googleapis.com/auth/calendar.events \
                                        https://www.googleapis.com/auth/calendar.calendarlist.readonly";

    fn bases(bases: &[&str]) -> Vec<String> {
        bases.iter().map(|base| base.to_string()).collect()
    }

    /// The API a grant's address is read from, by its servers and scope.
    #[test]
    fn a_grant_is_read_where_its_token_is_good() {
        let gmail = bases(&["google://alice@gmail.com"]);
        let google = "https://mail.google.com/ https://www.googleapis.com/auth/calendar";
        assert_eq!(Identity::of(&gmail, google), Some(Identity::Mailbox));
        let imap = bases(&["imaps://imap.gmail.com:993"]);
        assert_eq!(Identity::of(&imap, google), None);

        let calendar = bases(&["google://alice@gmail.com"]);
        assert_eq!(
            Identity::of(&calendar, CALENDAR_GRANT),
            Some(Identity::Calendar)
        );
        assert_eq!(
            Identity::of(&calendar, OLDER_CALENDAR_GRANT),
            Some(Identity::Calendar)
        );
        let events = "https://www.googleapis.com/auth/calendar.events";
        assert_eq!(Identity::of(&calendar, events), None);

        let contacts = bases(&["google://alice@gmail.com"]);
        let scope = "https://www.googleapis.com/auth/contacts";
        assert_eq!(Identity::of(&contacts, scope), None);

        let graph = bases(&["msgraph://alice@outlook.com"]);
        assert_eq!(
            Identity::of(&graph, "Contacts.ReadWrite"),
            Some(Identity::Graph)
        );

        let outlook = bases(&["imaps://outlook.office365.com:993"]);
        assert_eq!(Identity::of(&outlook, "offline_access"), None);

        let jmap = bases(&["jmap://api.example.com/jmap/session"]);
        assert!(matches!(Identity::of(&jmap, ""), Some(Identity::Jmap(_))));

        let dav = bases(&["https://dav.example.org/"]);
        assert_eq!(Identity::of(&dav, "openid"), None);
    }

    /// The addresses Graph's `/me` names, as it answers `body`.
    fn graph(body: Value) -> Vec<String> {
        graph_addresses(from_value(body).unwrap())
    }

    /// Owned addresses, as an API reads them.
    fn read(addresses: &[&str]) -> Result<Vec<String>, BridgeError> {
        Ok(addresses
            .iter()
            .map(|address| address.to_string())
            .collect())
    }

    /// Aliases a test does not expect asked for, the read owning the
    /// address already or naming no account.
    fn unasked() -> Result<Vec<String>, BridgeError> {
        panic!("the aliases are not asked")
    }

    /// A JMAP grant at a session URL.
    fn jmap() -> Identity {
        Identity::Jmap("https://api.example.com/jmap/session".parse().unwrap())
    }

    /// A mailbox profile and its send-as list both naming another mailbox
    /// refuse the grant.
    #[test]
    fn a_grant_for_another_address_is_refused() {
        let check = judge(
            &Identity::Mailbox,
            read(&["bob@gmail.com"]),
            "alice@gmail.com",
            || read(&["bob@gmail.com"]),
        );

        assert_eq!(
            check,
            GrantCheck {
                signed_as: Some("bob@gmail.com".into()),
                refused: true,
            }
        );
    }

    /// A calendar grant naming another primary calendar is refused, its
    /// identity sending as nothing more.
    #[test]
    fn a_calendar_grant_for_another_address_is_refused() {
        let check = judge(
            &Identity::Calendar,
            read(&["bob@gmail.com"]),
            "alice@gmail.com",
            || read(&[]),
        );

        assert_eq!(
            check,
            GrantCheck {
                signed_as: Some("bob@gmail.com".into()),
                refused: true,
            }
        );
    }

    /// Dots, plus tags and googlemail all fold to one consumer mailbox.
    #[test]
    fn a_consumer_gmail_address_is_taken_in_any_spelling() {
        for typed in [
            "A.Lice@gmail.com",
            "alice+news@gmail.com",
            "a.l.ice+x.y@googlemail.com",
        ] {
            let check = judge(
                &Identity::Mailbox,
                read(&["alice@gmail.com"]),
                typed,
                unasked,
            );

            assert!(!check.refused, "{typed} is refused");
        }
    }

    /// The Gmail folding stops at the consumer Gmail domains.
    #[test]
    fn the_gmail_spelling_stays_off_workspace_domains() {
        for typed in ["a.lice@corp.example", "alice+news@corp.example"] {
            let check = judge(
                &Identity::Mailbox,
                read(&["alice@corp.example"]),
                typed,
                || read(&["alice@corp.example"]),
            );

            assert!(check.refused, "{typed} is taken");
        }
    }

    /// An address the mailbox sends as owns the address asked for, in any
    /// case.
    #[test]
    fn a_gmail_send_as_address_is_taken() {
        let check = judge(
            &Identity::Mailbox,
            read(&["alice@corp.example"]),
            "sales@corp.example",
            || read(&["alice@corp.example", "Sales@Corp.Example"]),
        );

        assert_eq!(
            check,
            GrantCheck {
                signed_as: Some("alice@corp.example".into()),
                refused: false,
            }
        );
    }

    /// An SMTP proxy address owns the address asked for, compared without
    /// case.
    #[test]
    fn a_graph_proxy_address_is_taken() {
        let addresses = graph(json!({
            "mail": "alice@corp.example",
            "userPrincipalName": "alice@corp.example",
            "proxyAddresses": ["SMTP:alice@corp.example", "smtp:al@corp.example"],
        }));

        let check = judge(&Identity::Graph, Ok(addresses), "AL@corp.example", unasked);

        assert_eq!(
            check,
            GrantCheck {
                signed_as: Some("alice@corp.example".into()),
                refused: false,
            }
        );
    }

    /// A JMAP identity's email owns the address asked for.
    #[test]
    fn a_jmap_identity_is_taken() {
        let check = judge(
            &jmap(),
            read(&["jane@example.com"]),
            "j@alias.example",
            || read(&["jane@example.com", "J@Alias.example"]),
        );

        assert_eq!(
            check,
            GrantCheck {
                signed_as: Some("jane@example.com".into()),
                refused: false,
            }
        );
    }

    /// A proxy address other than SMTP, an address no identity names, or
    /// aliases unread do not own the address.
    #[test]
    fn an_address_on_no_alias_list_is_refused() {
        let addresses = graph(json!({
            "mail": "alice@corp.example",
            "proxyAddresses": ["SMTP:alice@corp.example", "SIP:al@corp.example"],
        }));
        assert_eq!(addresses, ["alice@corp.example", "alice@corp.example"]);
        let check = judge(&Identity::Graph, Ok(addresses), "al@corp.example", || {
            read(&[])
        });
        assert!(check.refused, "a proxy address other than SMTP is taken");

        let check = judge(
            &jmap(),
            read(&["jane@example.com"]),
            "bob@alias.example",
            || read(&["jane@example.com", "j@alias.example"]),
        );
        assert!(check.refused, "an address no identity names is taken");

        let check = judge(
            &Identity::Mailbox,
            read(&["alice@corp.example"]),
            "sales@corp.example",
            || Err(BridgeError::from("Forbidden")),
        );
        assert!(check.refused, "aliases unread are taken as none");
    }

    /// The JMAP username is compared without case.
    #[test]
    fn the_same_address_in_another_case_is_taken() {
        let check = judge(
            &jmap(),
            read(&["jane@example.com"]),
            "Jane@Example.com",
            unasked,
        );

        assert_eq!(check.signed_as.as_deref(), Some("jane@example.com"));
        assert!(!check.refused);
    }

    /// A username with no `@` names no account: the grant passes.
    #[test]
    fn a_username_naming_no_address_refuses_nothing() {
        let check = judge(&jmap(), read(&["jane"]), "jane@example.org", unasked);

        assert_eq!(check, GrantCheck::default());
    }

    /// Graph names the principal where the mailbox has no mail.
    #[test]
    fn graph_names_the_principal_where_it_has_no_mail() {
        let addresses = graph(json!({
            "id": "1",
            "mail": null,
            "userPrincipalName": "bob@corp.example",
        }));

        let check = judge(
            &Identity::Graph,
            Ok(addresses),
            "alice@corp.example",
            || read(&[]),
        );

        assert_eq!(check.signed_as.as_deref(), Some("bob@corp.example"));
        assert!(check.refused);
    }

    /// A failed read leaves the grant unjudged.
    #[test]
    fn an_unreadable_address_refuses_nothing() {
        let unread = Err(BridgeError {
            status: Some(403),
            ..BridgeError::from("Forbidden")
        });

        let check = judge(&Identity::Graph, unread, "alice@corp.example", unasked);

        assert_eq!(check, GrantCheck::default());
    }
}
