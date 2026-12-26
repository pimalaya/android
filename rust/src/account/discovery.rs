//! # Discovery
//!
//! Account onboarding on the [`Client`]: RFC 6764 DAV discovery, provider
//! and protocol search over io-pim-discovery, and the CardDAV walk to the
//! principal and its addressbook home set.

use core::{error::Error as StdError, future::Future};
use std::pin::pin;

use io_free::{
    buffer::ReadBuffers,
    forward::Forward,
    io::Io,
    pump::{Pump, PumpState},
    run::Run,
};
use io_net::{
    NetClose, NetRead, NetWrite, NetYield,
    connect::{NetConnect, NetOpen},
    datagram::{NetBind, NetSendTo},
    tls::{NetTlsAccept, NetTlsUpgrade},
    wait::NetWait,
};
use io_pim_discovery::{
    autoconfig::{
        cname::discovery_dns_cname_lookup,
        isp::{
            discovery_isp_db_url, discovery_isp_fallback_url, discovery_isp_get,
            discovery_isp_host_url,
        },
        mailconf::discovery_mailconf_lookup,
        mx::{discovery_dns_mx_lookup, mx_base_domain},
    },
    compose::{
        config::{
            DiscoveryConfigSource, DiscoveryConfigTrust, DiscoveryService, DiscoveryServiceConfig,
        },
        providers::DiscoveryKnownProvider,
    },
    coroutine::{Discovery, DiscoveryOutput, DiscoveryYield},
    pacc::discover::discovery_pacc_resolve,
    rfc6764::{
        resolve::discovery_dav_resolve, service::DiscoveryDavService,
        well_known::discovery_dav_well_known_probe,
    },
    rfc8620::resolve::discovery_jmap_resolve,
    rfc9110::discovery_auth_probe,
};
use io_webdav::{
    rfc5397::current_user_principal::webdav_current_user_principal,
    rfc6352::addressbook::home_set::carddav_addressbook_home_set,
};
use secrecy::SecretString;
use url::Url;

use crate::{
    app::AppVocab,
    client::{
        Client, Host, USER_AGENT,
        http::{HttpKey, HttpRedirectRule, HttpRedirectState, HttpWay, http_send, settle},
        trust::trusted_href,
        webdav::IO,
    },
    error::{BridgeError, coroutine_error},
};

/// The size the read buffer of a discovery run starts at, in octets.
const READ_BUFFER_SIZE: usize = 16 * 1024;

/// The size the read buffer of a discovery run may grow to, in octets.
const READ_BUFFER_LIMIT: usize = 1024 * 1024;

/// The vocabulary token of every discovery coroutine.
const DISCOVERY_IO: Io<Discovery> = Io::new();

/// How a discovery run sends: each request on its own URL, unthrottled,
/// its redirects as the coroutine proposes.
const DISCOVERY_WAY: HttpWay<'static> = HttpWay {
    key: HttpKey::Request,
    throttled: false,
    redirect: HttpRedirectRule::Proposed,
};

/// RFC 8484 DoH resolver for discovery lookups when the caller passed none.
///
/// DoH rides the same TLS transport as every other request, so it works on
/// mobile networks blocking outbound DNS over TCP.
const DNS_RESOLVER: &str = "https://cloudflare-dns.com/dns-query";

/// Discovery operations: RFC 6764 discovery, provider and protocol search.
impl<H: Host> Client<H> {
    /// Matches the domain's MX records against the fixed provider rules.
    ///
    /// Catches every domain whose mail lives at Google or Microsoft, their
    /// own domains included (no separate list needed). Returns the
    /// provider's fixed configs, empty when no rule matched.
    pub fn search_provider(
        &mut self,
        email: &str,
        resolver: Option<&str>,
    ) -> Result<Vec<DiscoveryServiceConfig>, BridgeError> {
        let (email, domain) = search_domain(email)?;

        let resolver = self.search_resolver(resolver)?;
        let mx = discovery_dns_mx_lookup(DISCOVERY_IO, &resolver, &domain);
        let records = self.run_mechanism(mx)?;

        for record in records {
            let exchange = record.rdata.exchange.to_string();

            if let Some(provider) = DiscoveryKnownProvider::from_mx(&exchange) {
                // NOTE: an MX answer vouches for nothing, the domain rule does.
                let trust = match DiscoveryKnownProvider::from_domain(&domain) {
                    Some(named) if named == provider => DiscoveryConfigTrust::Rule,
                    _ => DiscoveryConfigTrust::Unauthenticated,
                };
                let mut configs = provider.configs(&email, trust);

                // NOTE: a bare-domain search has no email, so the
                // username hint is dropped rather than minted.
                if email.is_empty() {
                    for config in &mut configs {
                        config.username = None;
                    }
                }

                return Ok(configs);
            }
        }

        Ok(Vec::new())
    }

    /// Discovers the domain's PACC document, flattened into service configs.
    ///
    /// A CalDAV or CardDAV host it names bare is resolved to its context
    /// root (RFC 6764 §5), so that merging keeps it over the backend an SRV
    /// record names: Fastmail's authorization server lists the first and
    /// refuses the other (`invalid_target`).
    pub fn search_pacc(
        &mut self,
        email: &str,
        resolver: Option<&str>,
    ) -> Result<Vec<DiscoveryServiceConfig>, BridgeError> {
        let (_, domain) = search_domain(email)?;

        let resolver = self.search_resolver(resolver)?;
        let pacc = discovery_pacc_resolve(DISCOVERY_IO, &resolver, &domain);
        let output = self.run_mechanism(pacc)?;

        let mut configs = DiscoveryServiceConfig::from_pacc(&output.config);
        for config in &mut configs {
            self.resolve_dav_root(config);
        }

        Ok(configs)
    }

    /// Asks the well-known URI of an advertised https DAV host for its
    /// context root; no answer, or a root in clear, leaves `config` as it is.
    fn resolve_dav_root(&mut self, config: &mut DiscoveryServiceConfig) {
        let Some((service, origin)) = config.dav_origin() else {
            return;
        };
        if origin.scheme() != "https" {
            return;
        }

        let probe = discovery_dav_well_known_probe(DISCOVERY_IO, &origin, service);
        if let Ok(Some(root)) = self.run_mechanism(probe)
            && root.scheme() == "https"
        {
            config.set_dav_root(&root);
        }
    }

    /// Resolves the domain's CardDAV context root (RFC 6764) into a config.
    pub fn search_carddav(
        &mut self,
        email: &str,
        resolver: Option<&str>,
    ) -> Result<Vec<DiscoveryServiceConfig>, BridgeError> {
        let (_, domain) = search_domain(email)?;

        let resolver = self.search_resolver(resolver)?;
        let resolve = discovery_dav_resolve(
            DISCOVERY_IO,
            &resolver,
            &domain,
            DiscoveryDavService::Carddav,
            true,
        );
        let output = self.run_mechanism(resolve)?;

        Ok(vec![DiscoveryServiceConfig::from_dav(
            DiscoveryService::Carddav,
            output.root,
            origin_trust(output.srv),
        )])
    }

    /// Resolves the domain's CalDAV context root (RFC 6764) into a config.
    pub fn search_caldav(
        &mut self,
        email: &str,
        resolver: Option<&str>,
    ) -> Result<Vec<DiscoveryServiceConfig>, BridgeError> {
        let (_, domain) = search_domain(email)?;

        let resolver = self.search_resolver(resolver)?;
        let resolve = discovery_dav_resolve(
            DISCOVERY_IO,
            &resolver,
            &domain,
            DiscoveryDavService::Caldav,
            true,
        );
        let output = self.run_mechanism(resolve)?;

        Ok(vec![DiscoveryServiceConfig::from_dav(
            DiscoveryService::Caldav,
            output.root,
            origin_trust(output.srv),
        )])
    }

    /// Fetches the domain's Mozilla autoconfig (IMAP and SMTP) into configs.
    ///
    /// Tries the ISP URL, the target of its alias, its unauthenticated
    /// fallback, the ISPDB, then mailconf, in spec order; the first answer
    /// wins and a failing one is skipped, since most domains publish at
    /// exactly one of them. A domain publishing none falls back to the
    /// provider its MX records name, as Thunderbird does.
    pub fn search_autoconfig(
        &mut self,
        email: &str,
        resolver: Option<&str>,
    ) -> Result<Vec<DiscoveryServiceConfig>, BridgeError> {
        let (address, domain) = search_domain(email)?;
        let resolver = self.search_resolver(resolver)?;
        let host = format!("autoconfig.{domain}");

        let mut located = Vec::new();
        if let Ok(url) = discovery_isp_host_url(&address, &host, true) {
            let trust = DiscoveryConfigTrust::Domain;
            located.push((url, DiscoveryConfigSource::IspMain, trust));
        }
        if let Some(url) = self.alias_url(&host, &address, &resolver) {
            let trust = DiscoveryConfigTrust::Unauthenticated;
            located.push((url, DiscoveryConfigSource::IspMain, trust));
        }
        if let Ok(url) = discovery_isp_fallback_url(&domain, true) {
            let trust = DiscoveryConfigTrust::Domain;
            located.push((url, DiscoveryConfigSource::IspFallback, trust));
        }
        if let Ok(url) = discovery_isp_db_url(&domain, true) {
            let trust = DiscoveryConfigTrust::ThirdParty;
            located.push((url, DiscoveryConfigSource::Ispdb, trust));
        }

        // NOTE: the mailconf TXT record names the document's URL; https
        // only, since an http one would be answered by an on-path attacker.
        let mailconf = discovery_mailconf_lookup(DISCOVERY_IO, &resolver, &domain);
        if let Ok(url) = self.run_mechanism(mailconf)
            && url.scheme() == "https"
        {
            let trust = DiscoveryConfigTrust::Unauthenticated;
            located.push((url, DiscoveryConfigSource::Mailconf, trust));
        }

        let configs = self.first_autoconfig(located, email);
        if !configs.is_empty() {
            return Ok(configs);
        }

        let mx = discovery_dns_mx_lookup(DISCOVERY_IO, &resolver, &domain);
        let mut bases: Vec<String> = Vec::new();
        for record in self.run_mechanism(mx).unwrap_or_default() {
            let exchange = record.rdata.exchange.to_string();
            if let Some(base) = mx_base_domain(&exchange)
                && base != domain
                && !bases.contains(&base)
            {
                bases.push(base);
            }
        }

        for base in bases {
            let host = format!("autoconfig.{base}");
            let source = DiscoveryConfigSource::Mx;
            let trust = DiscoveryConfigTrust::Unauthenticated;

            let mut located = Vec::new();
            if let Ok(url) = discovery_isp_host_url(&address, &host, true) {
                located.push((url, source, trust));
            }
            if let Some(url) = self.alias_url(&host, &address, &resolver) {
                located.push((url, source, trust));
            }
            if let Ok(url) = discovery_isp_db_url(&base, true) {
                located.push((url, source, trust));
            }

            let configs = self.first_autoconfig(located, email);
            if !configs.is_empty() {
                return Ok(configs);
            }
        }

        Ok(Vec::new())
    }

    /// The ISP URL on the last target of `host`'s alias, if it is one.
    ///
    /// A provider aliasing its customers' autoconfig to its own host rarely
    /// holds a certificate for the alias, so the alias itself fails.
    fn alias_url(&mut self, host: &str, address: &str, resolver: &Url) -> Option<Url> {
        let cname = discovery_dns_cname_lookup(DISCOVERY_IO, resolver, host);
        let target = self.run_mechanism(cname).ok().flatten()?;
        discovery_isp_host_url(address, target, true).ok()
    }

    /// The configs of the first located autoconfig document that has any.
    fn first_autoconfig(
        &mut self,
        located: Vec<(Url, DiscoveryConfigSource, DiscoveryConfigTrust)>,
        email: &str,
    ) -> Vec<DiscoveryServiceConfig> {
        for (url, source, trust) in located {
            let Ok(output) = self.run_mechanism(discovery_isp_get(DISCOVERY_IO, &url)) else {
                continue;
            };
            let configs =
                DiscoveryServiceConfig::from_autoconfig(&output.config, email, source, trust);
            if !configs.is_empty() {
                return configs;
            }
        }

        Vec::new()
    }

    /// Resolves the domain's JMAP session URL (RFC 8620) into a config.
    pub fn search_jmap(
        &mut self,
        email: &str,
        resolver: Option<&str>,
    ) -> Result<Vec<DiscoveryServiceConfig>, BridgeError> {
        let (_, domain) = search_domain(email)?;

        let resolver = self.search_resolver(resolver)?;
        let resolve = discovery_jmap_resolve(DISCOVERY_IO, &resolver, &domain);
        let output = self.run_mechanism(resolve)?;

        Ok(vec![DiscoveryServiceConfig::from_jmap(
            output.session.url,
            &output.session.auth_schemes,
            origin_trust(output.srv),
        )])
    }

    /// Refines a config's auth methods from the schemes its endpoints
    /// advertise on an unauthenticated 401 (PACC §5.4.2).
    ///
    /// URLs are tried until one advertises a scheme; none leaves the config
    /// as discovered.
    pub fn search_probe(
        &mut self,
        mut config: DiscoveryServiceConfig,
    ) -> Result<DiscoveryServiceConfig, BridgeError> {
        for url in config.probe_urls() {
            match self.run_mechanism(discovery_auth_probe(DISCOVERY_IO, &url)) {
                Ok(schemes) if !schemes.is_empty() => {
                    config.refine_auth(&schemes);
                    break;
                }
                Ok(_) | Err(_) => {}
            }
        }

        Ok(config)
    }

    /// The DNS resolver URL for the search mechanisms, DoH by default.
    fn search_resolver(&self, resolver: Option<&str>) -> Result<Url, BridgeError> {
        let resolver = resolver.unwrap_or(DNS_RESOLVER);
        Url::parse(resolver)
            .map_err(|err| format!("Invalid DNS resolver URL `{resolver}`: {err}").into())
    }
}

/// CardDAV walk: the PROPFIND probes for the principal and its home set.
impl<H: Host> Client<H> {
    /// PROPFIND the context root for `DAV:current-user-principal`, on a
    /// server the credential may follow to ([`trusted_href`]).
    pub fn principal(
        &mut self,
        base_url: &Url,
        auth: &SecretString,
    ) -> Result<Option<Url>, BridgeError> {
        let coroutine = pin!(webdav_current_user_principal(
            IO,
            base_url,
            Some(auth),
            USER_AGENT
        ));
        let principal = self
            .http(HttpWay::request(), coroutine)?
            .map_err(|err| coroutine_error(&err))?
            .body;
        principal
            .map(|principal| trusted_href(base_url, principal))
            .transpose()
    }

    /// PROPFIND the principal for `CARDDAV:addressbook-home-set`, on a
    /// server the credential may follow to ([`trusted_href`]).
    pub fn addressbook_home_set(
        &mut self,
        principal: &Url,
        auth: &SecretString,
    ) -> Result<Option<Url>, BridgeError> {
        let coroutine = pin!(carddav_addressbook_home_set(
            IO,
            principal,
            Some(auth),
            USER_AGENT,
            principal.path()
        ));
        let home = self
            .http(HttpWay::request(), coroutine)?
            .map_err(|err| coroutine_error(&err))?
            .body;
        home.map(|home| trusted_href(principal, home)).transpose()
    }
}

/// Discovery coroutine runners, routing each request to the host.
impl<H: Host> Client<H> {
    /// Runs a discovery coroutine to completion.
    pub fn run_discovery<T, E>(
        &mut self,
        coroutine: impl Future<Output = Result<T, E>>,
    ) -> Result<T, BridgeError>
    where
        E: StdError + 'static,
    {
        self.discover(coroutine)?
            .map_err(|err| coroutine_error(&err))
    }

    /// Runs one mechanism coroutine, a transport failure failing it as
    /// its own.
    fn run_mechanism<T, E>(
        &mut self,
        coroutine: impl Future<Output = Result<T, E>>,
    ) -> Result<T, BridgeError>
    where
        E: StdError + 'static,
    {
        match self.discover(coroutine) {
            Ok(Ok(output)) => Ok(output),
            Ok(Err(err)) => Err(coroutine_error(&err)),
            Err(err) => Err(err),
        }
    }

    /// Runs a discovery coroutine over [`Discovery`] in
    /// [`discovery_layer`], on the catalogue.
    fn discover<T, E>(
        &mut self,
        coroutine: impl Future<Output = Result<T, E>>,
    ) -> Result<Result<T, E>, BridgeError>
    where
        E: StdError + 'static,
    {
        let mut redirects = HttpRedirectState::default();

        let output = self.app(|app| {
            app.buffers = ReadBuffers::new(READ_BUFFER_SIZE, READ_BUFFER_LIMIT);
            app.run(|io| discovery_layer(io, coroutine, &mut redirects))
        });

        settle(output, redirects)
    }
}

/// Runs `coroutine`, over [`Discovery`], on the catalogue: its exchanges
/// on each request's URL unthrottled ([`http_send`]), its redirects as it
/// proposes, and its network requests, a DNS resolver's `tcp://` stream,
/// forwarded to the net module.
///
/// io-http gives the exchange no slot of the catalogue, hence the layer.
/// The DNS bytes move up into a read buffer of the layer's own.
async fn discovery_layer<T>(
    io: Io<AppVocab>,
    coroutine: impl Future<Output = T>,
    redirects: &mut HttpRedirectState,
) -> T {
    let coroutine = pin!(coroutine);
    let mut buffers = ReadBuffers::new(READ_BUFFER_SIZE, READ_BUFFER_LIMIT);
    let mut pump = Pump::<Discovery, _, _>::new(coroutine, &mut buffers);

    loop {
        let (request, answer) = match pump.resume() {
            PumpState::Yielded { request, answer } => (request, answer),
            PumpState::Complete(output) => break output,
        };

        match request {
            DiscoveryYield::Send(params) => {
                let sent = http_send(io, DISCOVERY_WAY, params).await;
                answer.reply(DiscoveryOutput::Send(sent));
            }
            DiscoveryYield::RedirectDecide(params) => {
                let decision = redirects.decide(DISCOVERY_WAY.redirect, &params);
                answer.reply(DiscoveryOutput::RedirectDecide(decision));
            }
            DiscoveryYield::Net(NetYield::Connect(to)) => NetConnect::forward(io, to, answer).await,
            DiscoveryYield::Net(NetYield::Open(to)) => NetOpen::forward(io, to, answer).await,
            DiscoveryYield::Net(NetYield::Read(ask)) => NetRead::forward(io, ask, answer).await,
            DiscoveryYield::Net(NetYield::Write(ask)) => NetWrite::forward(io, ask, answer).await,
            DiscoveryYield::Net(NetYield::TlsUpgrade(ask)) => {
                NetTlsUpgrade::forward(io, ask, answer).await
            }
            DiscoveryYield::Net(NetYield::TlsAccept(ask)) => {
                NetTlsAccept::forward(io, ask, answer).await
            }
            DiscoveryYield::Net(NetYield::Close(handle)) => {
                NetClose::forward(io, handle, answer).await
            }
            DiscoveryYield::Net(NetYield::Bind(ask)) => NetBind::forward(io, ask, answer).await,
            DiscoveryYield::Net(NetYield::SendTo(ask)) => NetSendTo::forward(io, ask, answer).await,
            DiscoveryYield::Net(NetYield::Wait(ask)) => NetWait::forward(io, ask, answer).await,
        }
    }
}

/// What vouches for a resolved origin: nothing once SRV named its host.
fn origin_trust(srv: bool) -> DiscoveryConfigTrust {
    match srv {
        true => DiscoveryConfigTrust::Unauthenticated,
        false => DiscoveryConfigTrust::Domain,
    }
}

/// Splits a trimmed search input into (email, lowercased domain).
///
/// A bare domain yields an empty email: every mechanism is domain-driven,
/// so a domain searches as well as an address.
fn search_domain(input: &str) -> Result<(String, String), BridgeError> {
    let input = input.trim();

    let (email, domain) = match input.split_once('@') {
        Some((_, domain)) => (input, domain),
        None => ("", input),
    };

    let domain = domain.trim_matches('.').to_ascii_lowercase();

    if domain.is_empty() {
        return Err(format!("Search input `{input}` has no domain").into());
    }

    Ok((email.to_string(), domain))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use io_pim_discovery::compose::{collect::DiscoveryConfigCollector, config::DiscoveryEndpoint};
    use serde_json::from_str;

    use crate::{
        account::discovery::*,
        client::script::{Script, answer},
    };

    /// Discovers calendars as Fastmail publishes them: a host named bare,
    /// answering its well-known URI with `led`, then the backend its SRV
    /// record names.
    fn calendars(led: Vec<&str>) -> (Vec<DiscoveryServiceConfig>, Vec<String>) {
        let mut advertised: DiscoveryServiceConfig = from_str(
            r#"{"service":"caldav","endpoint":{"http":"https://caldav.example.org"},
                "username":null,"auth":[{"oauthIssuer":"https://api.example.org"}],
                "source":"pacc","resolved":false,"trust":"domain"}"#,
        )
        .unwrap();
        let script = Script::new("");
        script.then(led.into_iter().map(answer));
        Client::new(script.clone()).resolve_dav_root(&mut advertised);

        let backend = DiscoveryServiceConfig::from_dav(
            DiscoveryService::Caldav,
            "https://d1.caldav.example.org/dav/calendars",
            DiscoveryConfigTrust::Domain,
        );
        let mut collector = DiscoveryConfigCollector::new(BTreeSet::new());
        collector.collect(vec![advertised]);
        collector.collect(vec![backend]);
        (collector.finish(), script.seen())
    }

    /// A DAV host the provider names bare is kept over the backend of its
    /// SRV record, to which its authorization server gives no token; one
    /// leading nowhere, or to a root in clear, gives way to it.
    #[test]
    fn a_dav_host_the_provider_names_is_kept_over_its_backend() {
        let moved = "HTTP/1.1 301 Moved Permanently\r\n\
            Location: https://caldav.example.org/dav/calendars\r\nContent-Length: 0\r\n\r\n";
        let guarded = "HTTP/1.1 401 Unauthorized\r\n\
            WWW-Authenticate: Basic realm=\"dav\"\r\nContent-Length: 0\r\n\r\n";
        let missing = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n";

        let (kept, seen) = calendars(vec![moved, guarded]);
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(
            kept[0].endpoint,
            DiscoveryEndpoint::Http("https://caldav.example.org/dav/calendars".into())
        );
        let asked: Vec<_> = seen
            .iter()
            .filter(|line| line.starts_with("PROPFIND"))
            .collect();
        assert_eq!(
            asked,
            [
                "PROPFIND /.well-known/caldav HTTP/1.1",
                "PROPFIND /dav/calendars HTTP/1.1"
            ]
        );

        let (backend, _) = calendars(vec![missing]);
        assert_eq!(backend.len(), 1, "{backend:?}");
        assert_eq!(
            backend[0].endpoint,
            DiscoveryEndpoint::Http("https://d1.caldav.example.org/dav/calendars".into())
        );
    }

    /// An address searches by its domain, a bare domain as itself with no
    /// email, and an input without a domain is rejected.
    #[test]
    fn search_domain_accepts_emails_and_bare_domains() {
        let (email, domain) = search_domain("user@Example.COM.").unwrap();
        assert_eq!(email, "user@Example.COM.");
        assert_eq!(domain, "example.com");

        let (email, domain) = search_domain(" example.com ").unwrap();
        assert_eq!(email, "");
        assert_eq!(domain, "example.com");

        assert!(search_domain("").is_err());
        assert!(search_domain("user@").is_err());
    }
}
