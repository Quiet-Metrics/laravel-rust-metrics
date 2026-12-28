use laravel::http::{HeaderValue, Method, Middleware, Next, Request, Response, header};

use crate::protocol::{
    OPT_OUT_LIFETIME, OPT_OUT_MARKER, SITE_VERIFICATION_PATH, VISIT_LIFETIME, VISIT_MARKER,
    is_html_page_response, site_verification_document,
};
use crate::request::PageRequest;
use crate::{QuietMetrics, QuietMetricsConfig};

/// Tracks the HTML pages of the routes it is attached to: the `web` group, a group, or a route.
///
/// It only marks the request. The middleware that
/// [`QuietMetricsServiceProvider`](crate::QuietMetricsServiceProvider) registers sends the pageview,
/// so attaching it twice counts a page once.
#[derive(Debug, Clone, Copy)]
pub struct TrackPageview;

impl Middleware for TrackPageview {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        if let Some(current) = PageRequest::current() {
            current.track();
        }

        Ok(next.run(request).await)
    }
}

/// Le middleware global du paquet : il voit les cookies bruts et la réponse finale.
#[derive(Debug)]
pub(crate) struct Measure {
    config: QuietMetricsConfig,
}

impl Measure {
    pub(crate) const fn new(config: QuietMetricsConfig) -> Self {
        Self { config }
    }

    fn serves_verification(&self, request: &Request) -> bool {
        self.config.seo_crawl
            && !self.config.secret_key.is_empty()
            && request.path() == SITE_VERIFICATION_PATH
            && matches!(*request.method(), Method::GET | Method::HEAD)
    }
}

impl Middleware for Measure {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        if self.serves_verification(&request) {
            return Ok(
                Response::new(site_verification_document(&self.config.secret_key))
                    .with_header(header::CONTENT_TYPE, "application/json")
                    .with_header(header::CACHE_CONTROL, "no-store"),
            );
        }

        // Résolu à chaque requête pour qu'un test puisse y substituer `QuietMetrics::fake()`.
        let Ok(metrics) = laravel::resolve::<QuietMetrics>().await else {
            return Ok(next.run(request).await);
        };
        let method = request.method().clone();
        let secure = request.is_secure();
        let expects_page = !request.ajax() && !request.wants_json();
        let current = PageRequest::new(&request, metrics.into()).enter().await;

        let mut response = next.run(request).await;

        let tracked = current.is_tracked();
        if let Some(opt_out) = current.opt_out_signal
            && (tracked || self.config.opt_out_middleware)
        {
            let lifetime = if opt_out { OPT_OUT_LIFETIME } else { 0 };
            write_marker(&mut response, OPT_OUT_MARKER, lifetime, secure);
        }

        let header = |name| {
            response
                .headers()
                .get(name)
                .map(|value: &HeaderValue| String::from_utf8_lossy(value.as_bytes()))
        };
        let status = response.status().as_u16();
        let is_page = is_html_page_response(
            method.as_str(),
            status,
            header(header::CONTENT_TYPE).as_deref(),
            header(header::CONTENT_DISPOSITION).as_deref(),
        );
        if !tracked || !is_page || !expects_page || !current.is_measurable() {
            return Ok(response);
        }

        write_marker(&mut response, VISIT_MARKER, VISIT_LIFETIME, secure);
        let metrics = current.metrics();
        metrics.record(current.hit());
        if status == 404 && self.config.track_404 {
            metrics.event("404", serde_json::json!({ "path": current.path() }));
        }

        Ok(response)
    }
}

/// Partagé avec le traceur JS du site, donc ni chiffré ni `HttpOnly`. Une durée de 0 l'efface.
fn write_marker(response: &mut Response, name: &str, lifetime: u32, secure: bool) {
    let value = if lifetime == 0 { "" } else { "1" };
    let secure = if secure { "; Secure" } else { "" };
    let cookie = format!("{name}={value}; Max-Age={lifetime}; Path=/; SameSite=Lax{secure}");

    // `with_cookie` ajouterait le domaine des sessions de l'application, que le traceur JS ignore.
    if let Ok(cookie) = HeaderValue::try_from(cookie) {
        response.headers_mut().append(header::SET_COOKIE, cookie);
    }
}
