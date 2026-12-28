use std::fmt;

use laravel::config::Section;

/// The package's settings, read from the environment. Override them in `with_config` with
/// `config.section_mut::<QuietMetricsConfig>()`.
#[derive(Clone, Section)]
pub struct QuietMetricsConfig {
    /// The site's public key. Nothing is sent without it.
    #[env("QUIET_METRICS_PUBLIC_KEY", default = "")]
    pub public_key: String,
    /// The site's secret key, which signs every hit. It never leaves the server.
    #[env("QUIET_METRICS_SECRET_KEY", default = "")]
    pub secret_key: String,
    /// The address that receives the hits.
    #[env(
        "QUIET_METRICS_ENDPOINT",
        default = "https://quietmetrics.dev/api/v1/collect"
    )]
    pub endpoint: String,
    /// Whether a tracked page that answers 404 also sends a `404` event.
    #[env("QUIET_METRICS_TRACK_404", default = false)]
    pub track_404: bool,
    /// Whether to serve the ownership document that allows the SEO crawl.
    #[env("QUIET_METRICS_SEO_CRAWL", default = false)]
    pub seo_crawl: bool,
    /// Whether `?qm_ignore=1` works on every URL, rather than on tracked routes only.
    #[env("QUIET_METRICS_OPT_OUT_MIDDLEWARE", default = true)]
    pub opt_out_middleware: bool,
}

// Écrit à la main : la clé secrète ne doit sortir ni dans un journal ni dans une trace.
impl fmt::Debug for QuietMetricsConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let secret = if self.secret_key.is_empty() {
            ""
        } else {
            "[redacted]"
        };

        f.debug_struct("QuietMetricsConfig")
            .field("public_key", &self.public_key)
            .field("secret_key", &secret)
            .field("endpoint", &self.endpoint)
            .field("track_404", &self.track_404)
            .field("seo_crawl", &self.seo_crawl)
            .field("opt_out_middleware", &self.opt_out_middleware)
            .finish()
    }
}
