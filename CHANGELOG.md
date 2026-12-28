# Changelog

All notable changes to `quiet-metrics-laravel` are documented here.
Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versioning: [SemVer](https://semver.org).

## [0.1.1] - 2026-12-29

### Added
- **A security policy** ([SECURITY.md](SECURITY.md)): how to report a flaw privately.

No change in the code: upgrading is safe and changes nothing in what is sent or counted.

## [0.1.0] - 2026-12-28

First release, for Laravel Rust 0.7. The framework is in beta: a 0.x release may break the packages built on it.

### Added
- **Automatic pageviews.** Register `QuietMetricsServiceProvider` and attach `TrackPageview` to the `web` group or to some routes: each HTML page served sends a signed pageview in the background, without delaying the response. JSON, redirects, downloads, AJAX and announced prefetches are not counted, and neither are Inertia navigations.
- **Custom events** with the `QuietMetrics` service: `event("signup", json!({ "plan": "pro" }))` within a request, `event_at(url, ..)` from a job or a command.
- **`404` event** on tracked pages, with `QUIET_METRICS_TRACK_404=true`.
- **Opt-out** with `?qm_ignore=1` on any URL of the site, and `?qm_ignore=0` to come back.
- **Visit continuity**: a ten-minute first-party marker, the same for everyone, so a visitor who changes network is not counted twice.
- **Render proof (optional)** with `{{ quiet_metrics_proof() }}` in a template: the dashboard shows the page views confirmed by a browser.
- **SEO crawl**: the ownership document at `/.well-known/quietmetrics.json`, with `QUIET_METRICS_SEO_CRAWL=true`.
- **`QuietMetrics::fake()`** to assert pageviews and events in your tests.
