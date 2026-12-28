# quiet-metrics-laravel

![Quiet Metrics: Laravel Rust bridge](art/banner.png)

> 🇫🇷 [Version française](README.fr.md)

[Laravel Rust](https://github.com/laravel/rust-framework) bridge for [Quiet Metrics](https://quietmetrics.dev) (QuietSystems): automatic server-side pageviews via middleware, events from your handlers, a fake for your tests. Every hit is signed and sent from your server after the page, with no identification or tracking cookies, and no ad blocker can stop it.

> **Beta framework.** Laravel Rust is itself in beta: a 0.x release may break the applications and packages built on it. This version is tested with Laravel Rust 0.7 and needs Rust 1.99.

> **Advanced option.** For most sites, the [script](https://quietmetrics.dev/docs/installation) is the recommended mode: it only counts browsers that actually display the page. Server-side measurement counts every page served, including to robots that do not run JavaScript: on a site that robots visit a lot, the figures can be inflated, sometimes heavily. For pageviews, pick one or the other: with both, the same page can count twice. The script for pageviews plus events sent from the server remains a valid setup.

## Installation

```bash
cargo add quiet-metrics-laravel
```

Register the provider in `src/app.rs`, and attach `TrackPageview` to what you want to measure. The provider alone measures nothing. `prepend` puts it first, so that a page refused by another middleware of the group counts too.

```rust,no_run
use laravel::Application;
use quiet_metrics::{QuietMetricsServiceProvider, TrackPageview};

Application::configure()
    .with_providers(|providers| {
        providers.add(QuietMetricsServiceProvider);
    })
    .with_middleware(|middleware, _| {
        middleware.web(|web| {
            web.prepend(TrackPageview);
        });
    });
```

## Configuration

Environment variables:

```dotenv
# Site keys, from the "Installation" panel of the Quiet Metrics dashboard.
QUIET_METRICS_PUBLIC_KEY=qm_pub_xxxx
# ESSENTIAL for server-side sending: enables signed mode (HMAC), the only
# case where the visitor IP/UA carried by your server are trusted. Without
# it, every hit would carry your server's IP: a single visitor counted.
QUIET_METRICS_SECRET_KEY=qm_sec_xxxx

# Optional:
QUIET_METRICS_ENDPOINT=https://quietmetrics.dev/api/v1/collect
QUIET_METRICS_TRACK_404=false             # true also sends a `404` event (see below)
QUIET_METRICS_SEO_CRAWL=false             # true lets the Quiet Metrics SEO tab crawl the site (see below)
QUIET_METRICS_OPT_OUT_MIDDLEWARE=true     # false limits `?qm_ignore=1` to the tracked routes (see below)
```

As with every Laravel Rust setting, the application refuses to start on a value that makes no sense, such as `QUIET_METRICS_TRACK_404=maybe`.

You may also change a setting in code:

```rust,no_run
use laravel::Application;
use quiet_metrics::QuietMetricsConfig;

Application::configure()
    .with_config(|config, _| {
        config.section_mut::<QuietMetricsConfig>().track_404 = true;
    });
```

**Behind a reverse proxy or a load balancer**, declare it with the framework's own `middleware.trust_proxies([..])`. There is no separate Quiet Metrics option. Without it, every visitor carries the proxy's address, and page addresses start with `http://`.

## Usage

### Middleware: automatic pageviews

Attach `TrackPageview` to the whole `web` group, as above, or only to some routes:

```rust
use laravel::prelude::*;
use laravel::view::Html;
use quiet_metrics::TrackPageview;

pub fn routes(route: &mut Router) {
    route.middleware(TrackPageview).group(|route| {
        route.get("/", async || Html::raw("<h1>Home</h1>"));
    });
}
```

Attaching it in several places never counts a page twice.

Automatic pageviews are HTML/XHTML documents rendered in response to a `GET`, including 404/500 error pages. Redirects, empty responses (204/205), JSON and attachments are excluded, along with AJAX, announced prefetches and opted-out visitors. Two consequences:

- **Inertia navigations are not counted.** Only the first, full page load is an HTML document; the next pages of the visit are JSON. On an Inertia application, prefer the [script](https://quietmetrics.dev/docs/installation), which follows them.
- **Pages served by a full-page cache or a CDN in front of the application are not counted**, since the request never reaches it.

**Addresses that match no route are measured when a tracked group handles them.** A new Laravel Rust application ends its `web` routes with `route.fallback(async || laravel::abort(404))`, which runs the `web` group: broken links are then measured, and so are the many robots that probe websites (`/wp-login.php`, `/.env`). To leave them out, attach `TrackPageview` to your routes rather than to the group.

With `QUIET_METRICS_TRACK_404=true`, a tracked 404 page also sends a `404` event with its path. This option is off by default: each additional event consumes quota.

### Custom events

Inject the `QuietMetrics` service:

```rust
use laravel::prelude::*;
use quiet_metrics::QuietMetrics;
use serde_json::json;

pub async fn register(metrics: Inject<QuietMetrics>) -> Redirect {
    // Scalar properties: strings, numbers and booleans, 30 keys max. Pass `()` for none.
    metrics.event("signup", json!({ "plan": "pro" }));

    Redirect::to("/welcome")
}
```

The page address and the visitor come from the current request, `task::background` and `task::spawn` included. Nothing is sent for a visitor who opted out, or for a page the browser prefetches.

A queued job or a command has no request: give the address yourself with `event_at`.

```rust
use quiet_metrics::QuietMetrics;

async fn renew_subscriptions() -> laravel::Result<()> {
    let metrics = laravel::resolve::<QuietMetrics>().await?;
    metrics.event_at("https://mysite.com/billing", "renewal", ());

    Ok(())
}
```

### In your tests

Swap the service with a fake that records instead of sending. The middleware's pageviews go through it too.

```rust,no_run
use laravel::testing::prelude::*;
use quiet_metrics::QuietMetrics;
use serde_json::json;

async fn a_visitor_signs_up(app: Application) {
    let metrics = app.swap(QuietMetrics::fake());

    app.post("/register").await.assert_redirect();

    metrics.assert_event_sent("signup");
    metrics.assert_event_not_sent("renewal");
    assert_eq!(json!(metrics.events("signup")[0].props), json!({ "plan": "pro" }));
}
```

Swap it in even when a test uses the framework's `client::fake()`: with site keys in the test environment, that one would record our hits too.

Other assertions: `assert_pageview_sent()` and `assert_nothing_sent()`. `pageviews()` and `events("name")` return what was recorded, after the minimization applied when sending.

## Opting out of measurement

A visitor can ask to stop being counted, with no account and without writing to anyone: they visit a page of your site with `?qm_ignore=1`, and `?qm_ignore=0` puts them back into measurement.

```text
https://mysite.com/?qm_ignore=1     stop being counted
https://mysite.com/?qm_ignore=0     be counted again
```

The marker is a **first-party cookie of your own site**, named `qm_ignore` with the value `1` (`path=/`, `samesite=lax`, `secure` over https, five years). It can be set from **any URL**, not only from the routes you track. With `QUIET_METRICS_OPT_OUT_MIDDLEWARE=false`, only the tracked routes set it.

It holds no identifier (its value is the same for everyone), it is never transmitted to Quiet Metrics, and it exists only to stop measurement: it is an opt-out marker, not a tracker. The JS tracker reads the same cookie: one visit therefore covers both tracking modes.

## Render proof (optional)

Server-side measurement counts every page the server sends, robots included. To see how many of those pages a real browser loaded, call the function in the `<head>` of your layout, on tracked pages. In an Inertia application, that is `resources/views/app.html`:

```html
{{ quiet_metrics_proof() }}
```

It writes a `<script>` tag with a one-time token; the server page view carries the same token, and the browser sends it back when it loads the page. The dashboard then shows the page views **confirmed by the browser**. Needs the secret key; without it, or for a visitor who opted out, it writes nothing. No cookie, nothing stored in the browser. Without a MiniJinja template, `quiet_metrics::proof_tag()` returns the same tag.

It is a floor, not a count of people: a visitor whose browser blocks the message (ad blocker, JavaScript off) is not confirmed, and a robot that runs JavaScript is. The usual figures do not change. If the site sets a Content-Security-Policy, allow the service in `script-src` and `connect-src`; the tag carries no nonce.

## Visit continuity

When the visitor fingerprint changes mid-visit (4G, then wifi), the same person would otherwise be counted as two unique visitors on the same day. A second **first-party cookie of your own site** closes that gap: `qm_visit`, value `1` (`path=/`, `samesite=lax`, `secure` over https), on a sliding ten-minute window pushed back by every measured page. Each hit reports whether it was already there as the `c` key of the payload.

Its value is a constant, the same for everyone, so it identifies nobody: it only says that a visit is already under way in this browser. It is never written to someone who has set the opt-out marker, and never written when nothing is measured. Like the opt-out marker, it is not encrypted, since the JS tracker of the same site has to read it; your own `EncryptCookies` exceptions are left alone.

Note for cached sites: a measured response carries a `Set-Cookie` header, which some reverse proxies and CDNs treat as a reason not to store the response.

## SEO crawl

The SEO tab of Quiet Metrics only crawls a site that proves it belongs to the account that declared it. Set both variables and the bridge serves that proof automatically at `/.well-known/quietmetrics.json`:

```dotenv
QUIET_METRICS_SECRET_KEY=qm_sec_xxxx
QUIET_METRICS_SEO_CRAWL=true
```

The document is `{"site_verification":["<token>"]}`, where the token is an HMAC-SHA256 computed with your **secret** key (never the key itself; the public key would not do, since it can be read in your pages' HTML). It is answered to `GET` and `HEAD` only, with `Content-Type: application/json` and `Cache-Control: no-store`.

Off by default. Without `QUIET_METRICS_SEO_CRAWL=true`, or without a secret key, the path belongs to your application, and no crawl happens.

## How it works

The provider registers one global middleware, which runs outside the `web` group: it reads the cookies as the browser sent them, and sees the final response, error pages included. `TrackPageview` only marks the request as tracked.

The hit leaves in a background task of the framework, so it never delays the page. It has two seconds in all, follows no redirect, and at most 64 of them wait at the same time: beyond that, they are dropped rather than kept in memory. A graceful shutdown waits for them. Every failure is silent: nothing reaches your visitors or your error tracker. Only what the platform reads is sent: the page address reduced to its origin, its path and the `utm_source`, `utm_medium`, `utm_campaign` and `ref` parameters; the referrer reduced to its origin; the IP address, the User-Agent and the first language. If the application turns on the framework's `opentelemetry` feature, its HTTP client also adds the current trace's `traceparent` header. The secret key never leaves the server, and never appears in a log.

## Tests

```bash
cargo test
```

The suite runs the vectors shared with the PHP SDK (`tests/fixtures/contract.json`), and the package inside a Laravel Rust application against a local capture server.

## Security

Found a flaw? Report it privately: see [SECURITY.md](SECURITY.md).

## License

MIT. A [QuietSystems](https://quietsystems.dev) product for [Quiet Metrics](https://quietmetrics.dev).
