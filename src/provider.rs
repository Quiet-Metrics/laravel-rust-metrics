use laravel::config::{Config, Env};
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;
use laravel::view::minijinja::Value;

use crate::middleware::Measure;
use crate::{QuietMetrics, QuietMetricsConfig, proof_tag};

/// Registers the configuration, the [`QuietMetrics`] service, the middleware that sends the hits,
/// and the `quiet_metrics_proof()` template function.
///
/// It measures nothing by itself: attach [`TrackPageview`](crate::TrackPageview) to what you track.
#[derive(Debug, Clone, Copy)]
pub struct QuietMetricsServiceProvider;

impl ServiceProvider for QuietMetricsServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        let config = app.config().section::<QuietMetricsConfig>().clone();

        app.instance(QuietMetrics::new(config.clone()));
        // Global, donc hors du groupe `web` : les cookies n'y passent jamais par le chiffrement.
        // En dernier, pour lire l'IP, le schéma et l'hôte une fois TrustedProxies et TrustHosts passés.
        app.middleware().append(Measure::new(config));
        app.views().minijinja(|environment| {
            environment.add_function("quiet_metrics_proof", || {
                Value::from_safe_string(proof_tag().to_string())
            });
        });
    }
}
