use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use laravel::context::Context;
use laravel::http::client::{self, Client};
use laravel::task;
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::request::PageRequest;
use crate::{QuietMetricsConfig, protocol};

/// Durée totale d'un envoi, de la connexion aux en-têtes de la réponse.
const TIMEOUT: Duration = Duration::from_secs(2);
/// Au-delà, le hit est abandonné : un endpoint mort ne doit pas remplir la mémoire.
const MAX_IN_FLIGHT: usize = 64;
const MAX_PAYLOAD_BYTES: usize = 4096;
const MAX_EVENT_NAME_CHARS: usize = 120;

/// A pageview, or an event when it has a name, as [`QuietMetrics::fake`] records it.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Hit {
    /// The event's name, or `None` for a pageview.
    pub name: Option<String>,
    /// The event's properties.
    pub props: Map<String, Value>,
    /// The page's URL, without the query parameters that Quiet Metrics never receives.
    pub url: String,
    /// The referrer's origin.
    pub referrer: Option<String>,
    /// The first language of the `Accept-Language` header, such as `fr-FR`.
    pub language: Option<String>,
    /// Whether the browser already had a visit open.
    pub visit: bool,
    /// The visitor's IP address.
    pub ip: Option<String>,
    /// The visitor's user agent.
    pub user_agent: Option<String>,
    /// The pageview's render proof token.
    pub proof: Option<String>,
}

/// Sends events to Quiet Metrics. Inject it with `Inject<QuietMetrics>`.
///
/// A send runs in the background, and never fails, delays or reports an error to the application.
#[derive(Debug)]
pub struct QuietMetrics {
    config: QuietMetricsConfig,
    transport: Transport,
}

#[derive(Debug)]
enum Transport {
    Http { client: Client, in_flight: Arc<()> },
    Fake(Mutex<Vec<Hit>>),
}

impl QuietMetrics {
    pub(crate) fn new(config: QuietMetricsConfig) -> Self {
        // Un client à part : ni les hooks ni les en-têtes du client de l'application, et aucune
        // redirection suivie, elle emporterait ailleurs l'adresse IP du visiteur.
        let client = Client::new()
            .timeout(TIMEOUT)
            .connect_timeout(TIMEOUT)
            .user_agent(concat!(
                "quiet-metrics-laravel-rust/",
                env!("CARGO_PKG_VERSION")
            ))
            .configure_transport(|transport| {
                transport.redirect(client::reqwest::redirect::Policy::none())
            });

        Self {
            config,
            transport: Transport::Http {
                client,
                in_flight: Arc::default(),
            },
        }
    }

    /// Records an event. `props` serializes to an object, such as `json!({ "plan": "pro" })`, whose
    /// strings, numbers and booleans are kept; pass `()` for none.
    ///
    /// The URL and the visitor come from the current request. Nothing is sent outside a request,
    /// for a visitor who opted out, or for a page the browser prefetches.
    pub fn event(&self, name: &str, props: impl Serialize) {
        self.record_event(None, name, props);
    }

    /// Records an event on a URL of your choice, such as from a queued job or a command, where
    /// there is no request to read it from. Within a request, the visitor still comes from it.
    pub fn event_at(&self, url: &str, name: &str, props: impl Serialize) {
        self.record_event(Some(url), name, props);
    }

    fn record_event(&self, url: Option<&str>, name: &str, props: impl Serialize) {
        let request = PageRequest::current();
        if request
            .as_ref()
            .is_some_and(|request| !request.is_measurable())
        {
            return;
        }

        let mut hit = request.map(|request| request.hit()).unwrap_or_default();
        if let Some(url) = url {
            url.clone_into(&mut hit.url);
        }
        // La preuve de rendu appartient à la page vue, jamais à un événement.
        hit.proof = None;
        hit.name = Some(name.chars().take(MAX_EVENT_NAME_CHARS).collect());
        // NaN et l'infini deviennent `null` en JSON, et partent avec les valeurs non scalaires.
        if let Ok(Value::Object(props)) = serde_json::to_value(props) {
            hit.props = props;
            hit.props
                .retain(|_, value| value.is_string() || value.is_number() || value.is_boolean());
        }

        self.record(hit);
    }

    pub(crate) fn record(&self, mut hit: Hit) {
        let Some(url) = protocol::minimize_url(&hit.url) else {
            return;
        };
        hit.url = url;
        hit.referrer = hit
            .referrer
            .as_deref()
            .and_then(protocol::minimize_referrer);

        match &self.transport {
            Transport::Http { client, in_flight } => self.send(client, in_flight, &hit),
            Transport::Fake(hits) => hits
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(hit),
        }
    }

    fn send(&self, client: &Client, in_flight: &Arc<()>, hit: &Hit) {
        // `task::background` panique hors de l'application.
        if self.config.public_key.is_empty() || Context::current().is_none() {
            return;
        }
        let timestamp = now();
        let Some(body) = self.payload(hit, timestamp) else {
            return;
        };
        // Un clone par envoi en cours, en plus de l'original.
        let slot = Arc::clone(in_flight);
        if Arc::strong_count(&slot) > MAX_IN_FLIGHT + 1 {
            return;
        }

        let mut request = client.post(&self.config.endpoint);
        if !self.config.secret_key.is_empty() {
            request = request
                .header("X-QM-Timestamp", timestamp.to_string())
                .header(
                    "X-QM-Signature",
                    protocol::sign(&self.config.secret_key, timestamp, &body),
                );
        }
        let request = request.body(body, "application/json");

        // Refusé pendant l'arrêt du serveur, le hit est perdu sans bruit. Toujours `Ok` : une erreur
        // irait au suivi d'erreurs de l'application. `stream` s'arrête aux en-têtes de la réponse.
        let _ = task::background(async move {
            let _slot = slot;
            let _ = task::timeout(TIMEOUT, request.stream()).await;

            Ok(())
        });
    }

    fn payload(&self, hit: &Hit, timestamp: u64) -> Option<String> {
        let mut payload = json!({
            "k": self.config.public_key,
            "t": if hit.name.is_some() { "event" } else { "pageview" },
            "n": hit.name,
            "u": hit.url,
            "r": hit.referrer,
            "l": hit.language,
            "p": hit.props,
            "c": hit.visit.then_some(1),
            "ip": hit.ip,
            "ua": hit.user_agent,
            "ts": timestamp,
            "pr": hit.proof,
        });
        payload.as_object_mut()?.retain(|key, value| match value {
            // `ua: null` dit « pas de navigateur ». Absente, la plateforme prendrait l'en-tête
            // de notre client HTTP, et écarterait comme robot l'événement d'un job.
            Value::Null => key == "ua",
            Value::String(text) => !text.is_empty(),
            Value::Object(props) => !props.is_empty(),
            _ => true,
        });
        let payload = payload.to_string();

        (payload.len() <= MAX_PAYLOAD_BYTES).then_some(payload)
    }

    pub(crate) fn new_proof_token(&self) -> Option<String> {
        if self.config.public_key.is_empty() || self.config.secret_key.is_empty() {
            return None;
        }
        let mut nonce = [0; 8];
        getrandom::fill(&mut nonce).ok()?;

        Some(protocol::proof_token(&self.config.secret_key, now(), nonce))
    }

    pub(crate) fn proof_tag(&self, token: &str) -> String {
        protocol::proof_tag(&self.config.endpoint, &self.config.public_key, token)
    }
}

/// The testing fake.
impl QuietMetrics {
    /// A fake that records the hits instead of sending them. Swap it in a test, and keep the handle:
    ///
    /// ```no_run
    /// use quiet_metrics::QuietMetrics;
    ///
    /// # async fn example(app: laravel::Application) {
    /// let metrics = app.swap(QuietMetrics::fake());
    ///
    /// // Send requests with `app`...
    ///
    /// metrics.assert_event_sent("signup");
    /// # }
    /// ```
    #[must_use]
    pub fn fake() -> Self {
        Self {
            config: QuietMetricsConfig::default(),
            transport: Transport::Fake(Mutex::default()),
        }
    }

    /// The pageviews that the fake recorded.
    #[must_use]
    pub fn pageviews(&self) -> Vec<Hit> {
        self.recorded(|hit| hit.name.is_none())
    }

    /// The events with this name that the fake recorded.
    #[must_use]
    pub fn events(&self, name: &str) -> Vec<Hit> {
        self.recorded(|hit| hit.name.as_deref() == Some(name))
    }

    /// Asserts that a pageview was sent.
    #[track_caller]
    pub fn assert_pageview_sent(&self) {
        assert!(
            !self.pageviews().is_empty(),
            "no pageview was sent to Quiet Metrics"
        );
    }

    /// Asserts that an event with this name was sent. Check its details with
    /// [`events`](Self::events).
    #[track_caller]
    pub fn assert_event_sent(&self, name: &str) {
        assert!(
            !self.events(name).is_empty(),
            "the event `{name}` was not sent to Quiet Metrics"
        );
    }

    /// Asserts that no event with this name was sent.
    #[track_caller]
    pub fn assert_event_not_sent(&self, name: &str) {
        assert!(
            self.events(name).is_empty(),
            "the event `{name}` was sent to Quiet Metrics"
        );
    }

    /// Asserts that neither a pageview nor an event was sent.
    #[track_caller]
    pub fn assert_nothing_sent(&self) {
        let hits = self.recorded(|_| true);
        assert!(hits.is_empty(), "hits were sent to Quiet Metrics: {hits:?}");
    }

    #[track_caller]
    fn recorded(&self, matches: impl Fn(&Hit) -> bool) -> Vec<Hit> {
        let Transport::Fake(hits) = &self.transport else {
            panic!(
                "only `QuietMetrics::fake()` records its hits: swap it with `app.swap(QuietMetrics::fake())`"
            );
        };
        let hits = hits.lock().unwrap_or_else(PoisonError::into_inner);

        hits.iter().filter(|hit| matches(hit)).cloned().collect()
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}
