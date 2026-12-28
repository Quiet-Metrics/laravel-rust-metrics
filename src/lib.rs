//! Quiet Metrics for [Laravel Rust](https://github.com/laravel/rust-framework): signed server-side
//! pageviews and events, without identification or tracking cookies.
//!
//! Register [`QuietMetricsServiceProvider`], then attach [`TrackPageview`] to what you measure:
//!
//! ```no_run
//! use laravel::Application;
//! use quiet_metrics::{QuietMetricsServiceProvider, TrackPageview};
//!
//! Application::configure()
//!     .with_providers(|providers| {
//!         providers.add(QuietMetricsServiceProvider);
//!     })
//!     .with_middleware(|middleware, _| {
//!         middleware.web(|web| {
//!             web.prepend(TrackPageview);
//!         });
//!     });
//! ```
//!
//! Record an event from a handler with the [`QuietMetrics`] service:
//!
//! ```no_run
//! use laravel::container::Inject;
//! use quiet_metrics::QuietMetrics;
//! use serde_json::json;
//!
//! async fn register(metrics: Inject<QuietMetrics>) -> &'static str {
//!     metrics.event("signup", json!({ "plan": "pro" }));
//!
//!     "Welcome!"
//! }
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod config;
mod metrics;
mod middleware;
mod protocol;
mod provider;
mod request;

pub use config::QuietMetricsConfig;
pub use metrics::{Hit, QuietMetrics};
pub use middleware::TrackPageview;
pub use provider::QuietMetricsServiceProvider;
pub use request::proof_tag;

// Les exemples des README se compilent avec les tests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
mod readme {}

#[cfg(doctest)]
#[doc = include_str!("../README.fr.md")]
mod readme_fr {}
