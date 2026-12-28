//! Ce que la requête en cours dit du visiteur, gardé pour son gestionnaire, ses vues et ses hits.

use std::future::Future;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::task::{Context as TaskContext, Poll, Waker};

use laravel::context::Context;
use laravel::http::{Request, header};
use laravel::view::Html;

use crate::protocol::{OPT_OUT_MARKER, VISIT_MARKER, announces_prefetch, opt_out_signal};
use crate::{Hit, QuietMetrics};

pub(crate) struct PageRequest {
    metrics: Arc<QuietMetrics>,
    url: String,
    path: String,
    referrer: Option<String>,
    ip: Option<String>,
    user_agent: Option<String>,
    language: Option<String>,
    visit: bool,
    prefetch: bool,
    /// Ce que demande l'URL, qui l'emporte sur le cookie.
    pub(crate) opt_out_signal: Option<bool>,
    opted_out: bool,
    tracked: AtomicBool,
    proof: OnceLock<Option<String>>,
}

impl PageRequest {
    pub(crate) fn new(request: &Request, metrics: Arc<QuietMetrics>) -> Self {
        // Un en-tête n'est pas forcément de l'UTF-8 valide, que la plateforme refuse.
        let text = |name: header::HeaderName| {
            let value = String::from_utf8_lossy(request.headers().get(name)?.as_bytes())
                .trim()
                .to_owned();
            (!value.is_empty()).then_some(value)
        };
        // Lu dans l'en-tête brut : le framework ignore tous les cookies dès que l'un d'eux n'est
        // pas de l'UTF-8 valide, et un refus serait perdu.
        let marked = |name| {
            request
                .headers()
                .get_all(header::COOKIE)
                .iter()
                .any(|line| {
                    String::from_utf8_lossy(line.as_bytes())
                        .split(';')
                        .any(|cookie| cookie.trim().split_once('=') == Some((name, "1")))
                })
        };
        let signal = form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes())
            .filter(|(key, _)| key == OPT_OUT_MARKER)
            .last();
        let opt_out_signal = opt_out_signal(signal.as_ref().map(|(_, value)| value.as_ref()));
        let ip = request.ip().to_canonical();

        Self {
            metrics,
            url: request.full_url(),
            path: request.path().to_owned(),
            referrer: text(header::REFERER),
            ip: (!ip.is_unspecified()).then(|| ip.to_string()),
            user_agent: text(header::USER_AGENT),
            language: text(header::ACCEPT_LANGUAGE).map(|tags| {
                tags.split(',')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .chars()
                    .take(5)
                    .collect()
            }),
            visit: marked(VISIT_MARKER),
            prefetch: ["sec-purpose", "purpose", "x-moz"]
                .into_iter()
                .any(|name| announces_prefetch(request.header(name))),
            opt_out_signal,
            opted_out: opt_out_signal.unwrap_or_else(|| marked(OPT_OUT_MARKER)),
            tracked: AtomicBool::new(false),
            proof: OnceLock::new(),
        }
    }

    /// La requête à laquelle répond la tâche en cours, y compris en arrière-plan.
    pub(crate) fn current() -> Option<Arc<Self>> {
        // Hors de l'application, `laravel::once` panique au lieu de répondre.
        Context::current()?;

        // Déjà calculée par le middleware global, la case se lit sans attendre : c'est ce qui rend
        // `event()` et la fonction de gabarit utilisables hors d'un `await`.
        match pin!(slot()).poll(&mut TaskContext::from_waker(Waker::noop())) {
            Poll::Ready(slot) => slot.get().cloned(),
            Poll::Pending => None,
        }
    }

    pub(crate) async fn enter(self) -> Arc<Self> {
        let slot = slot().await;

        Arc::clone(slot.get_or_init(|| Arc::new(self)))
    }

    pub(crate) fn track(&self) {
        self.tracked.store(true, Ordering::Relaxed);
    }

    pub(crate) fn is_tracked(&self) -> bool {
        self.tracked.load(Ordering::Relaxed)
    }

    pub(crate) fn is_measurable(&self) -> bool {
        !self.opted_out && !self.prefetch
    }

    pub(crate) fn metrics(&self) -> &QuietMetrics {
        &self.metrics
    }

    pub(crate) fn path(&self) -> &str {
        &self.path
    }

    pub(crate) fn hit(&self) -> Hit {
        Hit {
            url: self.url.clone(),
            referrer: self.referrer.clone(),
            language: self.language.clone(),
            visit: self.visit,
            ip: self.ip.clone(),
            user_agent: self.user_agent.clone(),
            proof: self.proof.get().cloned().flatten(),
            ..Hit::default()
        }
    }

    fn proof_tag(&self) -> String {
        if self.opted_out {
            return String::new();
        }

        // Un seul jeton par requête : la page vue n'en porte qu'un.
        let token = self.proof.get_or_init(|| self.metrics.new_proof_token());

        token
            .as_deref()
            .map(|token| self.metrics.proof_tag(token))
            .unwrap_or_default()
    }
}

/// La case du contexte en cours, remplie par le middleware global. Un job ou une commande a son
/// propre contexte : sa case reste vide.
async fn slot() -> Arc<OnceLock<Arc<PageRequest>>> {
    laravel::once(async || Arc::default()).await
}

/// The render proof's `<script>` tag for the current request, which `{{ quiet_metrics_proof() }}`
/// also returns in views. The browser that loads the page confirms its pageview.
///
/// It is empty outside a request, without a public and a secret key, and for a visitor who opted
/// out. Every call in a request returns the same token.
pub fn proof_tag() -> Html {
    Html::raw(
        PageRequest::current()
            .map(|request| request.proof_tag())
            .unwrap_or_default(),
    )
}

#[cfg(test)]
mod tests {
    use laravel::axum::{self, body::Body};

    use super::*;

    fn page(headers: &[(&str, &[u8])]) -> Hit {
        let mut request = axum::http::Request::builder().uri("/caf%C3%A9?ref=%FF");
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let request = Request::from_http(request.body(Body::empty()).unwrap());

        PageRequest::new(&request, Arc::new(QuietMetrics::fake())).hit()
    }

    #[test]
    fn invalid_utf8_from_the_browser_is_replaced() {
        let hit = page(&[
            ("user-agent", b"Bad\xff\xfeAgent"),
            ("referer", b"https://a.fr/\xff"),
            ("accept-language", b"\xff\xfe\xfd\xfc\xfb\xfa"),
        ]);

        assert_eq!(hit.user_agent.as_deref(), Some("Bad\u{fffd}\u{fffd}Agent"));
        assert_eq!(hit.referrer.as_deref(), Some("https://a.fr/\u{fffd}"));
        assert_eq!(
            hit.language.map(|language| language.chars().count()),
            Some(5)
        );
        assert!(hit.url.ends_with("/caf%C3%A9?ref=%FF"));
    }

    #[test]
    fn a_refusal_survives_a_cookie_that_is_not_utf8() {
        let request = |cookies: &[u8]| {
            let request = axum::http::Request::builder()
                .header("cookie", cookies)
                .body(Body::empty());
            PageRequest::new(
                &Request::from_http(request.unwrap()),
                Arc::new(QuietMetrics::fake()),
            )
            .is_measurable()
        };

        assert!(!request(b"lang=fran\xe7ais; qm_ignore=1"));
        assert!(request(b"lang=fran\xe7ais; qm_ignore=0; not_qm_ignore=1"));
    }

    #[test]
    fn unknown_details_are_left_out() {
        let hit = page(&[("user-agent", b" "), ("referer", b"")]);

        assert_eq!(
            (hit.user_agent, hit.referrer, hit.language, hit.ip),
            (None, None, None, None)
        );
    }
}
