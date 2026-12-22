use std::fmt;
use std::io;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value};
use tracing::{info, warn};
use ureq::Agent;
use ureq::http::Uri;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use verdigris_protocol::{MAX_PROFILE_PROPERTIES, ProfileProperty, validate_name};

use crate::access::Profile;
use crate::server_config::{SESSION_SERVER_URL, ServerConfig};

const STEP_TIMEOUT: Duration = Duration::from_secs(5);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_ANSWER_LEN: u64 = 1024 * 1024;
const USER_AGENT: &str = "Verdigris";
const UUID_DIGITS: usize = 32;

#[derive(Debug, PartialEq)]
pub(crate) struct Account {
    pub(crate) uuid: u128,
    pub(crate) properties: Arc<[ProfileProperty]>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Doubt {
    Unknown(Cause),
    Unavailable(Cause),
}

#[derive(Debug, PartialEq)]
pub(crate) enum Cause {
    Status(u16),
    Timeout,
    Network,
    Certificate,
    Unreadable,
    NoIdentifier,
    OtherName,
    InvalidProperties,
}

impl fmt::Display for Cause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Cause::Status(code) => write!(f, "réponse HTTP {code}"),
            Cause::Timeout => f.write_str("délai dépassé"),
            Cause::Network => f.write_str("serveur injoignable"),
            Cause::Certificate => f.write_str("échec TLS ou certificat refusé"),
            Cause::Unreadable => f.write_str("réponse illisible"),
            Cause::NoIdentifier => f.write_str("réponse sans identifiant valide"),
            Cause::OtherName => f.write_str("réponse pour un autre nom"),
            Cause::InvalidProperties => f.write_str("propriétés de profil invalides"),
        }
    }
}

pub(crate) struct Accounts {
    agent: Agent,
    session_url: String,
    profile_url: String,
    sends_address: bool,
}

fn checked_url(key: &str, url: &str) -> io::Result<Uri> {
    url.parse::<Uri>()
        .ok()
        .filter(|uri| {
            matches!(uri.scheme_str(), Some("http" | "https"))
                && uri.host().is_some_and(|host| !host.is_empty())
                && uri.query().is_none()
                && !url.contains(['#', '@'])
        })
        .ok_or_else(|| {
            io::Error::other(format!(
                "{key} invalide: adresse http ou https attendue, sans identifiants ni paramètres"
            ))
        })
}

fn is_forgeable(uri: &Uri) -> bool {
    let host = uri.host().unwrap_or_default();
    let local = host == "localhost"
        || host
            .trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback());
    uri.scheme_str() != Some("https") && !local
}

impl Accounts {
    pub(crate) fn from_config(config: &ServerConfig) -> io::Result<Self> {
        let session = checked_url("session-server-url", &config.session_server_url)?;
        let profile = checked_url("profile-server-url", &config.profile_server_url)?;
        info!(serveur = %config.session_server_url, "mode en ligne, comptes vérifiés");
        if config.session_server_url != SESSION_SERVER_URL {
            warn!(
                serveur = %config.session_server_url,
                "session-server-url personnalisé: ce serveur décide seul de l'identité des joueurs"
            );
        }
        for uri in [&session, &profile] {
            if is_forgeable(uri) {
                warn!(
                    serveur = %uri,
                    "adresse sans https: un tiers sur le réseau peut forger une identité"
                );
            }
        }
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .root_certs(RootCerts::WebPki)
            .build();
        let agent = Agent::config_builder()
            .tls_config(tls)
            .proxy(None)
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .max_idle_connections(0)
            .user_agent(USER_AGENT)
            .timeout_global(Some(TOTAL_TIMEOUT))
            .timeout_resolve(Some(STEP_TIMEOUT))
            .timeout_connect(Some(STEP_TIMEOUT))
            .timeout_send_request(Some(STEP_TIMEOUT))
            .timeout_recv_response(Some(STEP_TIMEOUT))
            .timeout_recv_body(Some(STEP_TIMEOUT))
            .build()
            .new_agent();
        Ok(Accounts {
            agent,
            session_url: format!("{}/session/minecraft/hasJoined", config.session_server_url),
            profile_url: format!("{}/users/profiles/minecraft", config.profile_server_url),
            sends_address: config.prevent_proxy_connections,
        })
    }

    pub(crate) fn has_joined(
        &self,
        name: &str,
        server_hash: &str,
        address: IpAddr,
    ) -> Result<Account, Doubt> {
        let mut query = vec![
            ("username", name.to_owned()),
            ("serverId", server_hash.to_owned()),
        ];
        if self.sends_address {
            query.push(("ip", address.to_canonical().to_string()));
        }
        let (code, body) = self.fetch(&self.session_url, query)?;
        match code {
            200 => read_account(&body, name),
            204 | 400..=499 => Err(Doubt::Unknown(Cause::Status(code))),
            _ => Err(Doubt::Unavailable(Cause::Status(code))),
        }
    }

    pub(crate) fn profile(&self, name: &str) -> Result<Profile, Doubt> {
        if validate_name(name).is_err() {
            return Err(Doubt::Unknown(Cause::OtherName));
        }
        let url = format!("{}/{name}", self.profile_url);
        let (code, body) = self.fetch(&url, Vec::new())?;
        let found = match code {
            200 => read_profile(&body, name).map(|(profile, _)| profile),
            204 | 404 => Err(Doubt::Unknown(Cause::Status(code))),
            _ => Err(Doubt::Unavailable(Cause::Status(code))),
        };
        match &found {
            Ok(profile) => info!(nom = %profile.name, "profil trouvé"),
            Err(Doubt::Unknown(cause)) => info!(nom = name, %cause, "profil inconnu"),
            Err(Doubt::Unavailable(cause)) => {
                warn!(nom = name, %cause, "service de profils indisponible");
            }
        }
        found
    }

    fn fetch(
        &self,
        url: &str,
        query: Vec<(&'static str, String)>,
    ) -> Result<(u16, Vec<u8>), Doubt> {
        let failed = |err: ureq::Error| {
            Doubt::Unavailable(match err {
                ureq::Error::Timeout(_) => Cause::Timeout,
                ureq::Error::BodyExceedsLimit(_) | ureq::Error::Protocol(_) => Cause::Unreadable,
                ureq::Error::Io(err) if err.kind() == io::ErrorKind::TimedOut => Cause::Timeout,
                ureq::Error::Io(err) if err.kind() == io::ErrorKind::InvalidData => {
                    Cause::Certificate
                }
                ureq::Error::Rustls(_) | ureq::Error::Tls(_) => Cause::Certificate,
                _ => Cause::Network,
            })
        };
        let mut answer = self
            .agent
            .get(url)
            .query_pairs(query)
            .call()
            .map_err(failed)?;
        let body = answer
            .body_mut()
            .with_config()
            .limit(MAX_ANSWER_LEN)
            .read_to_vec()
            .map_err(failed)?;
        Ok((answer.status().as_u16(), body))
    }
}

fn read_identifier(text: &str) -> Option<u128> {
    let digits = text.len() == UUID_DIGITS && text.bytes().all(|byte| byte.is_ascii_hexdigit());
    let uuid = digits.then(|| u128::from_str_radix(text, 16).ok())??;
    (uuid != 0).then_some(uuid)
}

fn read_profile(body: &[u8], name: &str) -> Result<(Profile, Map<String, Value>), Doubt> {
    let Ok(Value::Object(object)) = serde_json::from_slice(body) else {
        return Err(Doubt::Unknown(Cause::Unreadable));
    };
    let text = |key| object.get(key).and_then(Value::as_str);
    let uuid = text("id")
        .and_then(read_identifier)
        .ok_or(Doubt::Unknown(Cause::NoIdentifier))?;
    let name = text("name")
        .filter(|found| found.eq_ignore_ascii_case(name))
        .ok_or(Doubt::Unknown(Cause::OtherName))?
        .to_owned();
    Ok((Profile { uuid, name }, object))
}

fn read_property(value: &Value) -> Option<ProfileProperty> {
    let text = |key| value.get(key)?.as_str().map(str::to_owned);
    let property = ProfileProperty {
        name: text("name")?,
        value: text("value")?,
        signature: match value.get("signature") {
            None | Some(Value::Null) => None,
            Some(_) => Some(text("signature")?),
        },
    };
    property.is_sendable().then_some(property)
}

fn read_account(body: &[u8], name: &str) -> Result<Account, Doubt> {
    let (profile, object) = read_profile(body, name)?;
    let properties = match object.get("properties") {
        None | Some(Value::Null) => Some(Vec::new()),
        Some(Value::Array(entries)) if entries.len() <= MAX_PROFILE_PROPERTIES => {
            entries.iter().map(read_property).collect()
        }
        Some(_) => None,
    };
    Ok(Account {
        uuid: profile.uuid,
        properties: properties
            .ok_or(Doubt::Unavailable(Cause::InvalidProperties))?
            .into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTCH: u128 = 0x069a79f4_44e9_4726_a5be_fca90e38aaf5;

    fn account(body: &str) -> Result<Account, Doubt> {
        read_account(body.as_bytes(), "notch")
    }

    #[test]
    fn a_complete_answer_gives_the_real_identity() {
        let found = account(
            r#"{"id":"069a79f444e94726a5befca90e38aaf5","name":"Notch","properties":[
                {"name":"textures","value":"dGV4","signature":"c2ln"},{"name":"autre","value":""}],
                "profileActions":[]}"#,
        )
        .unwrap();
        assert_eq!(found.uuid, NOTCH);
        assert_eq!(found.properties.len(), 2);
        assert_eq!(found.properties[0].signature.as_deref(), Some("c2ln"));
        assert_eq!(found.properties[1].signature, None);
    }

    #[test]
    fn an_answer_that_names_nobody_else_is_required() {
        for (body, cause) in [
            (r#"{}"#, Cause::NoIdentifier),
            (r#"{"name":"Notch"}"#, Cause::NoIdentifier),
            (r#"{"id":"","name":"Notch"}"#, Cause::NoIdentifier),
            (r#"{"id":12,"name":"Notch"}"#, Cause::NoIdentifier),
            (
                r#"{"id":"+69a79f444e94726a5befca90e38aaf5","name":"Notch"}"#,
                Cause::NoIdentifier,
            ),
            (
                r#"{"id":"00000000000000000000000000000000","name":"Notch"}"#,
                Cause::NoIdentifier,
            ),
            (
                r#"{"id":"069a79f444e94726a5befca90e38aaf5"}"#,
                Cause::OtherName,
            ),
            (
                r#"{"id":"069a79f444e94726a5befca90e38aaf5","name":"Notch2"}"#,
                Cause::OtherName,
            ),
        ] {
            assert_eq!(account(body), Err(Doubt::Unknown(cause)), "{body}");
        }
    }

    #[test]
    fn a_damaged_answer_is_a_refusal() {
        let deep = "[".repeat(100_000);
        for body in ["", "null", "[]", "\"Notch\"", "{\"id\":", deep.as_str()] {
            assert_eq!(account(body), Err(Doubt::Unknown(Cause::Unreadable)));
        }
        let many = vec![r#"{"name":"a","value":"b"}"#; 17].join(",");
        let long = format!(r#"{{"name":"a","value":"{}"}}"#, "b".repeat(32768));
        for properties in [
            "{}",
            "[1]",
            r#"[{"name":"a"}]"#,
            r#"[{"name":"a","value":"b","signature":3}]"#,
            &format!("[{many}]"),
            &format!("[{long}]"),
        ] {
            let body = format!(
                r#"{{"id":"069a79f444e94726a5befca90e38aaf5","name":"Notch","properties":{properties}}}"#
            );
            assert_eq!(
                account(&body),
                Err(Doubt::Unavailable(Cause::InvalidProperties)),
                "{properties}"
            );
        }
    }

    #[test]
    fn service_addresses_are_checked_at_startup() {
        for url in [
            "",
            "sessionserver.mojang.com",
            "ftp://exemple.test",
            "https://",
            "https://exemple.test/?a=b",
            "https://exemple.test/#x",
            "https://nom:motdepasse@exemple.test",
        ] {
            let refused = checked_url("cle", url).unwrap_err().to_string();
            assert!(!refused.contains("motdepasse"), "{refused}");
        }
        let forgeable = |url: &str| is_forgeable(&checked_url("cle", url).unwrap());
        assert!(forgeable("http://exemple.test"));
        assert!(forgeable("http://127.0.0.1.exemple.test:80"));
        assert!(!forgeable("https://exemple.test/chemin"));
        assert!(!forgeable("http://127.0.0.1:8080"));
        assert!(!forgeable("http://[::1]:8080"));
        assert!(!forgeable("http://localhost"));
    }
}
