//! Les règles communes aux SDK Quiet Metrics, vérifiées par `tests/fixtures/contract.json`.

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

pub(crate) const OPT_OUT_MARKER: &str = "qm_ignore";
pub(crate) const OPT_OUT_LIFETIME: u32 = 157_680_000;
pub(crate) const VISIT_MARKER: &str = "qm_visit";
pub(crate) const VISIT_LIFETIME: u32 = 600;
pub(crate) const SITE_VERIFICATION_PATH: &str = "/.well-known/quietmetrics.json";
const FORWARDED_QUERY_PARAMS: [&str; 4] = ["utm_source", "utm_medium", "utm_campaign", "ref"];
const PLATFORM_ORIGIN: &str = "https://quietmetrics.dev";

pub(crate) fn minimize_url(url: &str) -> Option<String> {
    let (origin, rest) = split_origin(url)?;
    let rest = rest.split('#').next().unwrap_or_default();
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    // Paires recopiées telles quelles : les réencoder changerait l'adresse mesurée.
    let kept: Vec<&str> = query
        .split('&')
        .filter(|pair| {
            form_urlencoded::parse(pair.as_bytes())
                .next()
                .is_some_and(|(key, _)| FORWARDED_QUERY_PARAMS.contains(&key.as_ref()))
        })
        .collect();

    let path = if path.is_empty() { "/" } else { path };
    let separator = if kept.is_empty() { "" } else { "?" };

    Some(format!("{origin}{path}{separator}{}", kept.join("&")))
}

pub(crate) fn minimize_referrer(referrer: &str) -> Option<String> {
    split_origin(referrer).map(|(origin, _)| format!("{origin}/"))
}

/// Sépare `schéma://hôte[:port]` du reste, à la manière de `parse_url` en PHP. La crate `url`
/// normaliserait l'adresse, et les SDK ne nommeraient plus une page de la même façon.
fn split_origin(url: &str) -> Option<(String, &str)> {
    let (scheme, after) = url.split_once("://")?;
    if scheme.is_empty()
        || !scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
    {
        return None;
    }

    let (authority, rest) = after.split_at(after.find(['/', '?', '#']).unwrap_or(after.len()));
    let host = authority.rsplit('@').next().unwrap_or_default();
    // Le `:` d'un port suit le `]` d'une adresse IPv6, dont les propres `:` ne comptent pas.
    let port_at = host[host.rfind(']').unwrap_or(0)..]
        .rfind(':')
        .map(|at| at + host.rfind(']').unwrap_or(0));
    let (host, port) = match port_at {
        Some(at) => (&host[..at], &host[at + 1..]),
        None => (host, ""),
    };
    if host.is_empty() {
        return None;
    }

    let port = match port {
        "" => String::new(),
        port => format!(":{}", port.parse::<u16>().ok()?),
    };

    Some((format!("{scheme}://{host}{port}"), rest))
}

pub(crate) fn is_html_page_response(
    method: &str,
    status: u16,
    content_type: Option<&str>,
    disposition: Option<&str>,
) -> bool {
    let kind = |header: Option<&str>| {
        let value = header
            .unwrap_or_default()
            .split(';')
            .next()
            .unwrap_or_default();
        value.trim().to_ascii_lowercase()
    };

    method == "GET"
        && matches!(status, 200..=299 | 400..=599)
        && !matches!(status, 204 | 205)
        && matches!(
            kind(content_type).as_str(),
            "text/html" | "application/xhtml+xml"
        )
        && kind(disposition) != "attachment"
}

/// Une page chargée d'avance, que personne ne regarde encore.
pub(crate) fn announces_prefetch(value: Option<&str>) -> bool {
    let value = value.unwrap_or_default().to_ascii_lowercase();

    value.contains("prefetch") || value.contains("prerender")
}

pub(crate) fn opt_out_signal(value: Option<&str>) -> Option<bool> {
    match value {
        Some("1") => Some(true),
        Some("0") => Some(false),
        _ => None,
    }
}

pub(crate) fn sign(secret: &str, timestamp: u64, body: &str) -> String {
    hmac(secret, &format!("{timestamp}.{body}"))
}

pub(crate) fn site_verification_document(secret: &str) -> String {
    let token = hmac(secret, "quietmetrics-site-verification:v1");

    format!(r#"{{"site_verification":["{token}"]}}"#)
}

pub(crate) fn proof_token(secret: &str, timestamp: u64, nonce: [u8; 8]) -> String {
    let nonce = format!("{:016x}", u64::from_be_bytes(nonce));
    let mac = hmac(
        secret,
        &format!("quietmetrics-proof:v1|{timestamp}|{nonce}"),
    );

    format!("{timestamp}.{nonce}.{}", &mac[..32])
}

/// Le traceur en mode `confirm` renvoie le jeton : ni page vue, ni cookie.
pub(crate) fn proof_tag(endpoint: &str, public_key: &str, token: &str) -> String {
    let origin =
        split_origin(endpoint).map_or_else(|| PLATFORM_ORIGIN.to_owned(), |(origin, _)| origin);

    format!(
        r#"<script defer src="{}/qm.js" data-site="{}" data-mode="confirm" data-proof="{}"></script>"#,
        escape(&origin),
        escape(public_key),
        escape(token),
    )
}

fn hmac(secret: &str, message: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes())
        .expect("HMAC accepts a key of any length");
    mac.update(message.as_bytes());

    mac.finalize()
        .into_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#039;")
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::QuietMetricsConfig;

    fn contract() -> Value {
        serde_json::from_str(include_str!("../tests/fixtures/contract.json")).unwrap()
    }

    fn each(section: &str, check: impl Fn(&Value)) {
        let contract = contract();
        let vectors = contract[section].as_array().unwrap();
        assert!(!vectors.is_empty());
        vectors.iter().for_each(check);
    }

    #[test]
    fn every_section_of_the_contract_has_a_test() {
        let contract = contract();
        let sections: Vec<&String> = contract.as_object().unwrap().keys().collect();

        assert_eq!(
            sections,
            [
                "_about",
                "constants",
                "minimize_url",
                "minimize_referrer",
                "is_html_page_response",
                "announces_prefetch",
                "opt_out_signal",
                "signature",
                "site_verification",
                "proof"
            ]
        );
    }

    #[test]
    fn constants_match_the_contract() {
        let constants = serde_json::json!({
            "opt_out_marker": OPT_OUT_MARKER,
            "opt_out_lifetime": OPT_OUT_LIFETIME,
            "visit_marker": VISIT_MARKER,
            "visit_lifetime": VISIT_LIFETIME,
            "forwarded_query_params": FORWARDED_QUERY_PARAMS,
            "site_verification_path": SITE_VERIFICATION_PATH,
            "default_endpoint": QuietMetricsConfig::default().endpoint,
        });

        assert_eq!(constants, contract()["constants"]);
    }

    #[test]
    fn urls_are_minimized_as_in_the_contract() {
        each("minimize_url", |vector| {
            let minimized = minimize_url(vector["in"].as_str().unwrap());
            assert_eq!(minimized.as_deref(), vector["out"].as_str(), "{vector}");
        });
    }

    #[test]
    fn referrers_are_minimized_as_in_the_contract() {
        each("minimize_referrer", |vector| {
            let minimized = minimize_referrer(vector["in"].as_str().unwrap());
            assert_eq!(minimized.as_deref(), vector["out"].as_str(), "{vector}");
        });
    }

    #[test]
    fn malformed_urls_never_panic() {
        for url in [
            "http://[",
            "http://]:",
            "http://[::1",
            "http://a:b",
            "http://a:99999",
            "http://é@",
            "http://@:",
            "://",
            "http://a:80:",
        ] {
            let _ = minimize_url(url);
        }
        assert_eq!(minimize_url("http://a:99999/x"), None);
        assert_eq!(minimize_url("http://a:/x").as_deref(), Some("http://a/x"));
        assert_eq!(
            minimize_url("http://é.fr/ü").as_deref(),
            Some("http://é.fr/ü")
        );
    }

    #[test]
    fn html_pages_are_recognized_as_in_the_contract() {
        each("is_html_page_response", |vector| {
            let recognized = is_html_page_response(
                vector["method"].as_str().unwrap(),
                u16::try_from(vector["status"].as_u64().unwrap()).unwrap(),
                vector["content_type"].as_str(),
                vector["disposition"].as_str(),
            );
            assert_eq!(Some(recognized), vector["out"].as_bool(), "{vector}");
        });
    }

    #[test]
    fn prefetches_are_recognized_as_in_the_contract() {
        each("announces_prefetch", |vector| {
            assert_eq!(
                Some(announces_prefetch(vector["in"].as_str())),
                vector["out"].as_bool(),
                "{vector}"
            );
        });
    }

    #[test]
    fn opt_out_signals_are_read_as_in_the_contract() {
        each("opt_out_signal", |vector| {
            assert_eq!(
                opt_out_signal(vector["in"].as_str()),
                vector["out"].as_bool(),
                "{vector}"
            );
        });
    }

    #[test]
    fn signatures_match_the_contract() {
        let vector = &contract()["signature"];
        let timestamp = vector["timestamp"].as_str().unwrap().parse().unwrap();

        assert_eq!(
            sign(
                vector["secret"].as_str().unwrap(),
                timestamp,
                vector["body"].as_str().unwrap()
            ),
            vector["out"]
        );
    }

    #[test]
    fn the_site_verification_document_matches_the_contract() {
        let vector = &contract()["site_verification"];

        assert_eq!(
            site_verification_document(vector["secret"].as_str().unwrap()),
            vector["out"]
        );
    }

    #[test]
    fn proof_tokens_and_tags_match_the_contract() {
        let vector = &contract()["proof"];
        let nonce = u64::from_str_radix(vector["nonce"].as_str().unwrap(), 16)
            .unwrap()
            .to_be_bytes();
        let timestamp = vector["timestamp"].as_str().unwrap().parse().unwrap();
        let token = proof_token(vector["secret"].as_str().unwrap(), timestamp, nonce);

        assert_eq!(token, vector["token"]);
        assert_eq!(
            proof_tag(
                &QuietMetricsConfig::default().endpoint,
                vector["public_key"].as_str().unwrap(),
                &token
            ),
            vector["tag"]
        );
    }

    #[test]
    fn the_proof_tag_escapes_its_attributes_and_falls_back_to_the_platform() {
        assert_eq!(
            proof_tag("nonsense", r#""><script>'&"#, "t"),
            r#"<script defer src="https://quietmetrics.dev/qm.js" data-site="&quot;&gt;&lt;script&gt;&#039;&amp;" data-mode="confirm" data-proof="t"></script>"#
        );
    }
}
