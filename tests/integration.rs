//! Le paquet dans une vraie application, avec la pile du framework, cookies chiffrés compris.

use std::time::{Duration, Instant};

use laravel::container::Inject;
use laravel::cookie::EncryptCookies;
use laravel::foundation::ApplicationBuilder;
use laravel::http::{Json, Method, Redirect, Response, StatusCode};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::view::{Html, view};
use quiet_metrics::{QuietMetrics, QuietMetricsConfig, QuietMetricsServiceProvider, TrackPageview};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::time::timeout;

const PUBLIC_KEY: &str = "qm_pub_contract";
const SECRET_KEY: &str = "qm_sec_contract";

fn configure() -> ApplicationBuilder {
    Application::configure()
        .for_testing(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures"))
        .with_providers(|providers| {
            providers.add(QuietMetricsServiceProvider);
        })
        .with_middleware(|middleware, _| {
            middleware.web(|web| {
                web.append(Refuse);
                web.prepend(TrackPageview);
            });
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/", async || Html::raw("<h1>Home</h1>"));
                route.post("/", async || Html::raw("<h1>Posted</h1>"));
                route.get("/refused", async || Html::raw("<h1>Never</h1>"));
                route.get("/json", async || Json(json!({ "ok": true })));
                route.get("/redirect", async || Redirect::to("/"));
                route.get("/proof", async || view("proof", ()));
                route.get("/download", async || {
                    Response::new(Html::raw("<h1>File</h1>"))
                        .with_header("content-disposition", "attachment; filename=a.html")
                });
                route.get("/panic", async || -> Html { panic!("broken page") });
                route.get("/signup", async |metrics: Inject<QuietMetrics>| {
                    metrics.event(
                        "signup",
                        json!({ "plan": "pro", "seats": 3, "trial": true, "none": null, "list": [1], "map": {} }),
                    );
                    metrics.event("ratio", std::collections::BTreeMap::from([("nan", f64::NAN), ("ok", 0.5)]));
                    metrics.event_at("https://elsewhere.test/x", "moved", ());
                    "Welcome"
                });
                route.get("/background", async || {
                    laravel::task::spawn(async {
                        laravel::resolve::<QuietMetrics>().await.unwrap().event("spawned", ());
                    })
                    .await?;
                    laravel::task::background(async {
                        laravel::resolve::<QuietMetrics>().await?.event("later", ());
                        Ok(())
                    })?;
                    laravel::Result::<&str>::Ok("Started")
                });
                route.fallback(async || laravel::abort(404));
            });
            routing.api(|route| {
                route.get("/untracked", async || Html::raw("<h1>Untracked</h1>"));
            });
        })
}

struct Refuse;

impl laravel::http::Middleware for Refuse {
    async fn handle(
        &self,
        request: laravel::http::Request,
        next: laravel::http::Next,
    ) -> laravel::Result<Response> {
        if request.path() != "/refused" {
            return Ok(next.run(request).await);
        }

        Ok(Response::new(Html::raw("<h1>Slow down</h1>"))
            .with_status(StatusCode::TOO_MANY_REQUESTS))
    }
}

fn create() -> Application {
    configure().create()
}

/// L'en-tête `Set-Cookie` brut, tel que le navigateur le reçoit.
fn marker(response: &TestResponse, name: &str) -> Option<String> {
    let mut cookies = response
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|cookie| cookie.to_str().unwrap().to_owned())
        .filter(|cookie| cookie.starts_with(&format!("{name}=")));
    let cookie = cookies.next();
    assert_eq!(cookies.next(), None, "`{name}` is written once");

    cookie
}

#[laravel::test(app = create)]
async fn a_tracked_page_is_measured_once_and_opens_the_visit(app: Application) {
    let metrics = app.swap(QuietMetrics::fake());

    let response = app
        .get("/?utm_source=letter&token=secret#top")
        .header("referer", "https://www.google.com/search?q=private")
        .header("accept-language", "fr-FR-x-long,en;q=0.8")
        .header("user-agent", "Browser/1.0")
        .with_ip([203, 0, 113, 7])
        .await;

    response.assert_ok();
    assert_eq!(
        marker(&response, "qm_visit").as_deref(),
        Some("qm_visit=1; Max-Age=600; Path=/; SameSite=Lax")
    );
    assert_eq!(marker(&response, "qm_ignore"), None);
    let pageviews = metrics.pageviews();
    assert_eq!(pageviews.len(), 1);
    assert_eq!(pageviews[0].url, "http://localhost/?utm_source=letter");
    assert_eq!(
        pageviews[0].referrer.as_deref(),
        Some("https://www.google.com/")
    );
    assert_eq!(pageviews[0].language.as_deref(), Some("fr-FR"));
    assert_eq!(pageviews[0].user_agent.as_deref(), Some("Browser/1.0"));
    assert_eq!(pageviews[0].ip.as_deref(), Some("203.0.113.7"));
    assert!(!pageviews[0].visit);
}

#[laravel::test(app = create)]
async fn the_visit_is_the_one_the_browser_sent(app: Application) {
    let metrics = app.swap(QuietMetrics::fake());

    // En-tête brut : `.cookie()` chiffrerait la valeur, ce que le traceur JS ne fait pas.
    app.get("/")
        .header("cookie", "qm_visit=1")
        .await
        .assert_ok();

    assert!(metrics.pageviews()[0].visit);
}

#[laravel::test(app = create)]
async fn only_html_pages_seen_by_a_person_are_measured(app: Application) {
    let metrics = app.swap(QuietMetrics::fake());

    for response in [
        app.get("/json").await,
        app.get("/redirect").await,
        app.get("/download").await,
        app.get("/api/untracked").await,
        app.post("/").await,
        app.request(Method::HEAD, "/").await,
        app.get("/").header("accept", "application/json").await,
        app.get("/")
            .header("x-requested-with", "XMLHttpRequest")
            .await,
        app.get("/")
            .header("sec-purpose", "prefetch;prerender")
            .await,
        app.get("/").header("purpose", "prefetch").await,
        app.get("/").header("x-moz", "prefetch").await,
        app.get("/").header("cookie", "qm_ignore=1").await,
        app.get("/?qm_ignore=1").await,
    ] {
        assert_eq!(marker(&response, "qm_visit"), None);
    }

    app.get("/api/untracked")
        .await
        .assert_ok()
        .assert_see("Untracked");
    metrics.assert_nothing_sent();
}

#[laravel::test(app = create)]
async fn error_pages_are_measured_and_404_events_are_optional(app: Application) {
    let metrics = app.swap(QuietMetrics::fake());

    app.get("/missing").await.assert_not_found();
    app.get("/panic").await.assert_status(500);

    assert_eq!(metrics.pageviews().len(), 2);
    metrics.assert_event_not_sent("404");
}

#[laravel::test]
async fn a_404_also_sends_an_event_when_the_option_is_on() {
    let app = configure()
        .with_envs([("QUIET_METRICS_TRACK_404", "true")])
        .create();
    let metrics = app.swap(QuietMetrics::fake());

    app.get("/missing?utm_source=a")
        .header("cookie", "qm_visit=1")
        .await
        .assert_not_found();
    app.get("/").await.assert_ok();
    app.get("/missing")
        .header("cookie", "qm_ignore=1")
        .await
        .assert_not_found();

    let events = metrics.events("404");
    assert_eq!(events.len(), 1);
    assert_eq!(json!(events[0].props), json!({ "path": "/missing" }));
    assert!(events[0].visit);
    assert_eq!(metrics.pageviews().len(), 2);
}

#[laravel::test(app = create)]
async fn attaching_the_middleware_twice_counts_a_page_once(_: Application) {
    let app = configure()
        .with_middleware(|middleware, _| {
            middleware.append(TrackPageview);
        })
        .create();
    let metrics = app.swap(QuietMetrics::fake());

    app.get("/").await.assert_ok();

    assert_eq!(metrics.pageviews().len(), 1);
}

#[laravel::test(app = create)]
async fn the_opt_out_marker_is_written_and_cleared_on_any_url(app: Application) {
    for url in [
        "/",
        "/json",
        "/redirect",
        "/api/untracked",
        "/missing",
        "/nowhere/at/all",
    ] {
        let set = app.get(format!("{url}?qm_ignore=1")).await;
        let cleared = app.get(format!("{url}?qm_ignore=0")).await;
        let silent = app.get(format!("{url}?qm_ignore=yes")).await;

        assert_eq!(
            marker(&set, "qm_ignore").as_deref(),
            Some("qm_ignore=1; Max-Age=157680000; Path=/; SameSite=Lax"),
            "{url}"
        );
        assert_eq!(
            marker(&cleared, "qm_ignore").as_deref(),
            Some("qm_ignore=; Max-Age=0; Path=/; SameSite=Lax"),
            "{url}"
        );
        assert_eq!(marker(&silent, "qm_ignore"), None, "{url}");
    }
}

#[laravel::test]
async fn without_the_option_the_opt_out_marker_works_on_tracked_routes_only() {
    let app = configure()
        .with_envs([("QUIET_METRICS_OPT_OUT_MIDDLEWARE", "false")])
        .create();

    assert_eq!(
        marker(&app.get("/api/untracked?qm_ignore=1").await, "qm_ignore"),
        None
    );
    assert!(marker(&app.get("/?qm_ignore=1").await, "qm_ignore").is_some());
}

#[laravel::test(app = create)]
async fn the_url_wins_over_the_opt_out_cookie(app: Application) {
    let metrics = app.swap(QuietMetrics::fake());

    let response = app
        .get("/?qm_ignore=0")
        .header("cookie", "qm_ignore=1")
        .await;

    metrics.assert_pageview_sent();
    assert!(marker(&response, "qm_visit").is_some());
}

#[laravel::test(app = create)]
async fn cookies_are_secure_over_https(app: Application) {
    let response = app.get("https://shop.test/?qm_ignore=0").await;

    assert_eq!(
        marker(&response, "qm_visit").as_deref(),
        Some("qm_visit=1; Max-Age=600; Path=/; SameSite=Lax; Secure")
    );
    assert!(
        marker(&response, "qm_ignore")
            .unwrap()
            .ends_with("; Secure")
    );
}

#[laravel::test(app = create)]
async fn events_take_the_request_context_and_keep_scalar_props(app: Application) {
    let metrics = app.swap(QuietMetrics::fake());

    app.get("/signup?utm_source=a&x=1")
        .header("cookie", "qm_visit=1")
        .with_ip([203, 0, 113, 7])
        .await
        .assert_ok();

    metrics.assert_event_sent("signup");
    let signup = &metrics.events("signup")[0];
    assert_eq!(signup.url, "http://localhost/signup?utm_source=a");
    assert_eq!(signup.ip.as_deref(), Some("203.0.113.7"));
    assert!(signup.visit);
    assert_eq!(
        json!(signup.props),
        json!({ "plan": "pro", "seats": 3, "trial": true })
    );
    assert_eq!(
        json!(metrics.events("ratio")[0].props),
        json!({ "ok": 0.5 })
    );
    let moved = &metrics.events("moved")[0];
    assert_eq!(moved.url, "https://elsewhere.test/x");
    assert_eq!(moved.ip.as_deref(), Some("203.0.113.7"));
    // Du texte brut : la page elle-même n'est pas une page vue.
    assert!(metrics.pageviews().is_empty());
}

#[laravel::test(app = create)]
async fn events_respect_the_opt_out_and_the_prefetch(app: Application) {
    let metrics = app.swap(QuietMetrics::fake());

    app.get("/signup")
        .header("cookie", "qm_ignore=1")
        .await
        .assert_ok();
    app.get("/signup?qm_ignore=1").await.assert_ok();
    app.get("/signup")
        .header("sec-purpose", "prefetch")
        .await
        .assert_ok();

    metrics.assert_nothing_sent();
}

#[laravel::test(app = create)]
async fn background_tasks_keep_the_request_context(app: Application) {
    let metrics = app.swap(QuietMetrics::fake());

    app.get("/background").await.assert_ok();
    tokio::time::sleep(Duration::from_millis(50)).await;

    for name in ["spawned", "later"] {
        assert_eq!(metrics.events(name)[0].url, "http://localhost/background");
    }
}

#[laravel::test(app = create)]
async fn outside_a_request_an_event_needs_its_url(app: Application) {
    let metrics = app.swap(QuietMetrics::fake());

    app.scope(async || {
        let metrics = laravel::resolve::<QuietMetrics>().await.unwrap();
        metrics.event("lost", ());
        metrics.event_at("not a url", "lost", ());
        metrics.event_at("https://shop.test/import?x=1", &"é".repeat(200), ());
    })
    .await;

    metrics.assert_event_not_sent("lost");
    assert_eq!(
        metrics.events(&"é".repeat(120))[0].url,
        "https://shop.test/import"
    );
    // Hors de l'application : ni envoi, ni panique.
    let outside = tokio::spawn(async move { metrics.event("lost", ()) });
    outside.await.unwrap();
}

#[laravel::test(app = create)]
async fn the_verification_path_stays_with_the_application_by_default(app: Application) {
    app.get("/.well-known/quietmetrics.json")
        .await
        .assert_not_found();

    let without_secret = configure()
        .with_envs([("QUIET_METRICS_SEO_CRAWL", "true")])
        .create();
    without_secret
        .get("/.well-known/quietmetrics.json")
        .await
        .assert_not_found();
}

#[laravel::test]
async fn the_verification_document_is_served_when_the_crawl_is_allowed() {
    let app = configure()
        .with_envs([
            ("QUIET_METRICS_SEO_CRAWL", "true"),
            ("QUIET_METRICS_SECRET_KEY", SECRET_KEY),
        ])
        .create();

    let response = app.get("/.well-known/quietmetrics.json?x=1").await;

    response.assert_ok();
    assert_eq!(response.header("content-type"), Some("application/json"));
    assert_eq!(response.header("cache-control"), Some("no-store"));
    assert_eq!(
        response.text(),
        r#"{"site_verification":["140874789fb8d18204e8e688abcd2f4b3dfd30c5c4f2cdc19e31c17b01e7af0a"]}"#
    );
    app.request(Method::HEAD, "/.well-known/quietmetrics.json")
        .await
        .assert_ok();
    app.get("/.well-known/quietmetrics.json/")
        .await
        .assert_not_found();
    assert_ne!(
        app.post("/.well-known/quietmetrics.json").await.status(),
        StatusCode::OK
    );
}

#[laravel::test]
async fn the_secret_key_never_shows_in_debug_output() {
    let config = QuietMetricsConfig {
        public_key: PUBLIC_KEY.to_owned(),
        secret_key: SECRET_KEY.to_owned(),
        ..QuietMetricsConfig::default()
    };

    let debug = format!("{config:?}");

    assert!(debug.contains(PUBLIC_KEY) && debug.contains("[redacted]"));
    assert!(!debug.contains(SECRET_KEY));

    let app = configure()
        .with_envs([("QUIET_METRICS_SECRET_KEY", SECRET_KEY)])
        .create();
    let service = app
        .scope(async || laravel::resolve::<QuietMetrics>().await.unwrap())
        .await;
    assert!(!format!("{service:?}").contains(SECRET_KEY));
}

/// Un endpoint de collecte local, qui ne répond jamais quand `answer` est vide.
async fn endpoint(answer: &'static str) -> (String, UnboundedReceiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/api/v1/collect", listener.local_addr().unwrap());
    let (sender, receiver) = unbounded_channel();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let sender = sender.clone();
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buffer = [0; 8192];
                loop {
                    let read = stream.read(&mut buffer).await.unwrap_or(0);
                    request.extend_from_slice(&buffer[..read]);
                    let text = String::from_utf8_lossy(&request).into_owned();
                    let complete = text.split_once("\r\n\r\n").is_some_and(|(head, body)| {
                        let length = head.lines().find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length: ")?
                                .parse()
                                .ok()
                        });
                        body.len() >= length.unwrap_or(0)
                    });
                    if read == 0 || complete {
                        let _ = sender.send(text);
                        break;
                    }
                }
                let _ = stream.write_all(answer.as_bytes()).await;
                // Garde la connexion ouverte : seul le client décide d'abandonner.
                let _ = timeout(Duration::from_secs(10), stream.read(&mut buffer)).await;
            });
        }
    });

    (address, receiver)
}

fn connected(endpoint: &str) -> Application {
    configure()
        .with_envs([
            ("QUIET_METRICS_PUBLIC_KEY", PUBLIC_KEY),
            ("QUIET_METRICS_SECRET_KEY", SECRET_KEY),
            ("QUIET_METRICS_ENDPOINT", endpoint),
        ])
        .create()
}

async fn received(requests: &mut UnboundedReceiver<String>) -> (String, String) {
    let request = timeout(Duration::from_secs(5), requests.recv())
        .await
        .unwrap()
        .unwrap();
    let (head, body) = request.split_once("\r\n\r\n").unwrap();

    (head.to_ascii_lowercase(), body.to_owned())
}

fn header<'a>(head: &'a str, name: &str) -> &'a str {
    head.lines()
        .find_map(|line| line.strip_prefix(&format!("{name}: ")))
        .unwrap_or_default()
}

const NO_CONTENT: &str = "HTTP/1.1 204 No Content\r\n\r\n";

#[laravel::test]
async fn a_pageview_is_sent_signed() {
    use hmac::{Hmac, KeyInit, Mac};

    let (url, mut requests) = endpoint(NO_CONTENT).await;
    let app = connected(&url);

    app.get("/?ref=nl")
        .header("cookie", "qm_visit=1")
        .header("user-agent", "Browser/1.0")
        .with_ip([203, 0, 113, 7])
        .await;

    let (head, body) = received(&mut requests).await;
    assert!(head.starts_with("post /api/v1/collect http/1.1"), "{head}");
    assert_eq!(header(&head, "content-type"), "application/json");
    let timestamp = header(&head, "x-qm-timestamp");
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(SECRET_KEY.as_bytes()).unwrap();
    mac.update(format!("{timestamp}.{body}").as_bytes());
    let expected: String = mac
        .finalize()
        .into_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(header(&head, "x-qm-signature"), expected);

    let mut payload: Value = serde_json::from_str(&body).unwrap();
    let sent_at = payload.as_object_mut().unwrap().remove("ts").unwrap();
    assert_eq!(sent_at.to_string(), timestamp);
    assert_eq!(
        payload,
        json!({
            "k": PUBLIC_KEY,
            "t": "pageview",
            "u": "http://localhost/?ref=nl",
            "c": 1,
            "ip": "203.0.113.7",
            "ua": "Browser/1.0",
        })
    );
    assert!(!body.contains(SECRET_KEY) && !head.contains(SECRET_KEY));
}

/// Sans `ua: null`, la plateforme lirait l'en-tête de notre client HTTP et écarterait un robot.
#[laravel::test]
async fn an_event_from_a_job_declares_that_it_has_no_browser() {
    let (url, mut requests) = endpoint(NO_CONTENT).await;
    let app = connected(&url);

    app.scope(async || {
        let metrics = laravel::resolve::<QuietMetrics>().await.unwrap();
        metrics.event_at("https://shop.test/billing", "renewal", ());
    })
    .await;

    let (_, body) = received(&mut requests).await;
    let payload: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(payload["n"], "renewal");
    assert_eq!(payload.get("ua"), Some(&Value::Null));
}

#[laravel::test(app = create)]
async fn a_page_refused_by_another_middleware_of_the_group_is_measured(app: Application) {
    let metrics = app.swap(QuietMetrics::fake());

    app.get("/refused")
        .await
        .assert_status(StatusCode::TOO_MANY_REQUESTS);

    metrics.assert_pageview_sent();
}

#[laravel::test]
async fn the_page_and_its_pageview_carry_the_same_proof() {
    let (url, mut requests) = endpoint(NO_CONTENT).await;
    let app = connected(&url);

    let page = app.get("/proof").await.text().to_owned();

    let (_, body) = received(&mut requests).await;
    let payload: Value = serde_json::from_str(&body).unwrap();
    let token = payload["pr"].as_str().unwrap();
    let origin = url.strip_suffix("/api/v1/collect").unwrap();
    let tag = format!(
        r#"<script defer src="{origin}/qm.js" data-site="{PUBLIC_KEY}" data-mode="confirm" data-proof="{token}"></script>"#
    );
    assert_eq!(token.len(), 60);
    assert_eq!(page.matches(&tag).count(), 2, "{page}");

    let excluded = app.get("/proof").header("cookie", "qm_ignore=1").await;
    assert!(!excluded.text().contains("<script"));
    let next = app.get("/proof").await;
    assert!(next.text().contains("<script") && !next.text().contains(token));
}

#[laravel::test(app = create)]
async fn the_proof_is_empty_without_keys(app: Application) {
    let response = app.get("/proof").await;

    response.assert_ok();
    assert!(!response.text().contains("<script"));
    assert_eq!(quiet_metrics::proof_tag().as_str(), "");
}

#[laravel::test]
async fn an_event_never_carries_the_proof() {
    let (url, mut requests) = endpoint(NO_CONTENT).await;
    let app = configure()
        .with_envs([
            ("QUIET_METRICS_PUBLIC_KEY", PUBLIC_KEY),
            ("QUIET_METRICS_SECRET_KEY", SECRET_KEY),
            ("QUIET_METRICS_ENDPOINT", &url),
        ])
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/both", async |metrics: Inject<QuietMetrics>| {
                    let tag = quiet_metrics::proof_tag();
                    metrics.event("signup", ());
                    tag
                });
            });
        })
        .create();

    app.get("/both").await.assert_ok();

    for _ in 0..2 {
        let payload: Value = serde_json::from_str(&received(&mut requests).await.1).unwrap();
        assert_eq!(
            payload.get("pr").is_some(),
            payload["t"] == "pageview",
            "{payload}"
        );
        assert_eq!(
            payload.get("n").is_some(),
            payload["t"] == "event",
            "{payload}"
        );
    }
}

#[laravel::test]
async fn nothing_leaves_without_a_public_key_or_beyond_4096_bytes() {
    let (url, mut requests) = endpoint(NO_CONTENT).await;
    let without_key = configure()
        .with_envs([("QUIET_METRICS_ENDPOINT", &url)])
        .create();
    without_key.get("/").await.assert_ok();

    let app = connected(&url);
    app.get("/")
        .header("user-agent", "x".repeat(4096))
        .await
        .assert_ok();
    app.get("/").header("user-agent", "last").await.assert_ok();

    assert!(received(&mut requests).await.1.contains(r#""ua":"last""#));
    assert!(
        timeout(Duration::from_millis(200), requests.recv())
            .await
            .is_err()
    );
}

#[laravel::test]
async fn a_hit_is_unsigned_without_a_secret_key() {
    let (url, mut requests) = endpoint(NO_CONTENT).await;
    let app = configure()
        .with_envs([
            ("QUIET_METRICS_PUBLIC_KEY", PUBLIC_KEY),
            ("QUIET_METRICS_ENDPOINT", &url),
        ])
        .create();

    app.get("/").await.assert_ok();

    assert!(!received(&mut requests).await.0.contains("x-qm-"));
}

#[laravel::test]
async fn redirects_are_not_followed() {
    let (target, mut leaked) = endpoint(NO_CONTENT).await;
    let answer = format!(
        "HTTP/1.1 307 Temporary Redirect\r\nLocation: {target}\r\nContent-Length: 0\r\n\r\n"
    );
    let (url, mut requests) = endpoint(answer.leak()).await;

    connected(&url).get("/").await.assert_ok();

    received(&mut requests).await;
    assert!(
        timeout(Duration::from_millis(300), leaked.recv())
            .await
            .is_err()
    );
}

#[laravel::test]
async fn a_silent_endpoint_neither_delays_nor_piles_up() {
    let (url, mut requests) = endpoint("").await;
    let app = connected(&url);

    let started = Instant::now();
    for _ in 0..80 {
        app.get("/").await.assert_ok();
    }
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );

    let mut sent = 0;
    while timeout(Duration::from_millis(300), requests.recv())
        .await
        .is_ok()
    {
        sent += 1;
    }
    assert_eq!(sent, 64);

    // Les 2 secondes passées, les places sont rendues.
    tokio::time::sleep(Duration::from_millis(2_200)).await;
    app.get("/").await.assert_ok();
    received(&mut requests).await;
}

#[laravel::test]
async fn a_failed_send_never_reaches_the_error_tracker() {
    let (silent, _requests) = endpoint("").await;
    let (sender, mut reported) = unbounded_channel();
    for url in [
        silent.as_str(),
        "http://127.0.0.1:1/collect",
        "nonsense",
        "",
    ] {
        let sender = sender.clone();
        let app = configure()
            .with_envs([
                ("QUIET_METRICS_PUBLIC_KEY", PUBLIC_KEY),
                ("QUIET_METRICS_ENDPOINT", url),
            ])
            .with_errors(move |errors, _| {
                errors.report_all(move |error| {
                    let _ = sender.send(error.to_string());
                });
            })
            .create();
        app.get("/").await.assert_ok();
    }

    // Au-delà des 2 secondes accordées à un envoi.
    assert!(
        timeout(Duration::from_millis(2_500), reported.recv())
            .await
            .is_err()
    );
}

#[laravel::test]
async fn the_applications_own_cookie_exceptions_are_untouched() {
    let app = configure()
        .with_middleware(|middleware, _| {
            middleware.web(|web| {
                web.replace(EncryptCookies::except(["theme"]));
            });
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/theme", async || {
                    Response::new(Html::raw("ok"))
                        .with_cookie(("theme", "dark"))
                        .with_cookie(("private", "value"))
                });
            });
        })
        .create();

    let response = app.get("/theme").await;

    assert!(
        marker(&response, "theme")
            .unwrap()
            .starts_with("theme=dark;")
    );
    assert!(
        !marker(&response, "private")
            .unwrap()
            .starts_with("private=value;")
    );
    assert!(
        marker(&response, "qm_visit")
            .unwrap()
            .starts_with("qm_visit=1;")
    );
}
