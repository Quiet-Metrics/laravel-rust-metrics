# quiet-metrics-laravel

![Quiet Metrics : pont Laravel Rust](art/banner.png)

> 🇬🇧 [English version](README.md)

Pont [Laravel Rust](https://github.com/laravel/rust-framework) de [Quiet Metrics](https://quietmetrics.dev) (QuietSystems) : pages vues serveur automatiques via middleware, événements depuis vos gestionnaires, un faux pour vos tests. Chaque hit est signé et part de votre serveur après la page, sans cookie d'identification ni de traçabilité, et aucun bloqueur de publicité ne peut l'arrêter.

> **Framework en bêta.** Laravel Rust est lui-même en bêta : une version 0.x peut casser les applications et les paquets qui en dépendent. Cette version est testée avec Laravel Rust 0.7 et demande Rust 1.99.

> **Option avancée.** Pour la plupart des sites, le [script](https://quietmetrics.dev/fr/docs/installation) est le mode recommandé : il ne compte que les navigateurs qui affichent vraiment la page. La mesure côté serveur compte chaque page servie, y compris aux robots qui n'exécutent pas JavaScript : sur un site que les robots visitent beaucoup, les chiffres peuvent être gonflés, parfois fortement. Pour les pages vues, choisissez l'un ou l'autre : avec les deux, une même page peut compter deux fois. Le script pour les pages vues et les événements envoyés par le serveur restent une combinaison valable.

## Installation

```bash
cargo add quiet-metrics-laravel
```

Déclarez le provider dans `src/app.rs`, et attachez `TrackPageview` à ce que vous voulez mesurer. Le provider seul ne mesure rien. `prepend` le place en premier : une page refusée par un autre middleware du groupe compte aussi.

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

Variables d'environnement :

```dotenv
# Clés du site, panneau « Installation » du tableau de bord Quiet Metrics.
QUIET_METRICS_PUBLIC_KEY=qm_pub_xxxx
# INDISPENSABLE en envoi serveur : active le mode signé (HMAC), seul cas où
# l'IP/UA du visiteur transmis par votre serveur font foi. Sans elle, tous
# les hits porteraient l'IP de votre serveur : un seul visiteur compté.
QUIET_METRICS_SECRET_KEY=qm_sec_xxxx

# Facultatives :
QUIET_METRICS_ENDPOINT=https://quietmetrics.dev/api/v1/collect
QUIET_METRICS_TRACK_404=false             # true envoie aussi un événement `404` (voir plus bas)
QUIET_METRICS_SEO_CRAWL=false             # true autorise l'onglet SEO de Quiet Metrics à explorer le site (voir plus bas)
QUIET_METRICS_OPT_OUT_MIDDLEWARE=true     # false limite `?qm_ignore=1` aux routes mesurées (voir plus bas)
```

Comme pour tout réglage Laravel Rust, l'application refuse de démarrer sur une valeur qui n'a pas de sens, comme `QUIET_METRICS_TRACK_404=maybe`.

Un réglage se change aussi dans le code :

```rust,no_run
use laravel::Application;
use quiet_metrics::QuietMetricsConfig;

Application::configure()
    .with_config(|config, _| {
        config.section_mut::<QuietMetricsConfig>().track_404 = true;
    });
```

**Derrière un reverse proxy ou un répartiteur de charge**, déclarez-le avec le `middleware.trust_proxies([..])` du framework. Il n'y a pas d'option propre à Quiet Metrics. Sans cela, tous les visiteurs portent l'adresse du proxy, et les adresses des pages commencent par `http://`.

## Usage

### Middleware : pages vues automatiques

Attachez `TrackPageview` à tout le groupe `web`, comme ci-dessus, ou seulement à certaines routes :

```rust
use laravel::prelude::*;
use laravel::view::Html;
use quiet_metrics::TrackPageview;

pub fn routes(route: &mut Router) {
    route.middleware(TrackPageview).group(|route| {
        route.get("/", async || Html::raw("<h1>Accueil</h1>"));
    });
}
```

L'attacher à plusieurs endroits ne compte jamais une page deux fois.

Les pages vues automatiques sont les documents HTML/XHTML affichés en réponse à un `GET`, pages d'erreur 404/500 comprises. Les redirections, réponses vides (204/205), JSON et pièces jointes sont exclus, ainsi que l'AJAX, les préchargements annoncés et les visiteurs exclus. Deux conséquences :

- **Les navigations Inertia ne sont pas comptées.** Seul le premier chargement complet est un document HTML ; les pages suivantes de la visite sont du JSON. Sur une application Inertia, préférez le [script](https://quietmetrics.dev/fr/docs/installation), qui les suit.
- **Les pages servies par un cache de page entière ou un CDN placé devant l'application ne sont pas comptées**, puisque la requête ne l'atteint pas.

**Les adresses qui ne correspondent à aucune route sont mesurées quand un groupe mesuré les traite.** Une nouvelle application Laravel Rust termine ses routes `web` par `route.fallback(async || laravel::abort(404))`, qui exécute le groupe `web` : les liens cassés sont alors mesurés, et avec eux les nombreux robots qui sondent les sites (`/wp-login.php`, `/.env`). Pour les écarter, attachez `TrackPageview` à vos routes plutôt qu'au groupe.

Avec `QUIET_METRICS_TRACK_404=true`, une page 404 mesurée envoie en plus un événement `404` avec son chemin. Cette option est désactivée par défaut : chaque événement supplémentaire consomme le quota.

### Événements personnalisés

Injectez le service `QuietMetrics` :

```rust
use laravel::prelude::*;
use quiet_metrics::QuietMetrics;
use serde_json::json;

pub async fn register(metrics: Inject<QuietMetrics>) -> Redirect {
    // Propriétés scalaires : textes, nombres et booléens, 30 clés max. Passez `()` s'il n'y en a pas.
    metrics.event("inscription", json!({ "plan": "pro" }));

    Redirect::to("/bienvenue")
}
```

L'adresse de la page et le visiteur viennent de la requête en cours, `task::background` et `task::spawn` compris. Rien n'est envoyé pour un visiteur exclu, ni pour une page que le navigateur précharge.

Un job ou une commande n'a pas de requête : donnez l'adresse vous-même avec `event_at`.

```rust
use quiet_metrics::QuietMetrics;

async fn renew_subscriptions() -> laravel::Result<()> {
    let metrics = laravel::resolve::<QuietMetrics>().await?;
    metrics.event_at("https://monsite.fr/facturation", "renouvellement", ());

    Ok(())
}
```

### Dans vos tests

Remplacez le service par un faux qui enregistre au lieu d'envoyer. Les pages vues du middleware y passent aussi.

```rust,no_run
use laravel::testing::prelude::*;
use quiet_metrics::QuietMetrics;
use serde_json::json;

async fn a_visitor_signs_up(app: Application) {
    let metrics = app.swap(QuietMetrics::fake());

    app.post("/register").await.assert_redirect();

    metrics.assert_event_sent("inscription");
    metrics.assert_event_not_sent("renouvellement");
    assert_eq!(json!(metrics.events("inscription")[0].props), json!({ "plan": "pro" }));
}
```

Posez-le même quand un test utilise le `client::fake()` du framework : avec les clés du site dans l'environnement de test, celui-ci enregistrerait aussi nos envois.

Autres assertions : `assert_pageview_sent()` et `assert_nothing_sent()`. `pageviews()` et `events("nom")` rendent ce qui a été enregistré, après la minimisation faite à l'envoi.

## S'exclure de la mesure

Un visiteur peut demander à ne plus être compté, sans compte et sans écrire à personne : il visite une page de votre site avec `?qm_ignore=1`, et `?qm_ignore=0` le remet dans la mesure.

```text
https://monsite.fr/?qm_ignore=1     ne plus être compté
https://monsite.fr/?qm_ignore=0     être compté à nouveau
```

Le marqueur est un **cookie propriétaire de votre site**, nommé `qm_ignore` et valant `1` (`path=/`, `samesite=lax`, `secure` en https, cinq ans). Il se pose depuis **n'importe quelle URL**, et pas seulement depuis les routes que vous mesurez. Avec `QUIET_METRICS_OPT_OUT_MIDDLEWARE=false`, seules les routes mesurées le posent.

Il ne contient aucun identifiant (sa valeur est la même chez tout le monde), il n'est jamais transmis à Quiet Metrics, et il n'existe que pour arrêter la mesure : c'est un marqueur de refus, pas un traceur. Le traceur JS lit le même cookie : une seule visite suffit donc pour les deux modes de suivi.

## Preuve de rendu (facultatif)

La mesure côté serveur compte chaque page que le serveur envoie, robots compris. Pour savoir combien de ces pages un vrai navigateur a chargées, appelez la fonction dans le `<head>` de votre gabarit, sur les pages mesurées. Dans une application Inertia, c'est `resources/views/app.html` :

```html
{{ quiet_metrics_proof() }}
```

Elle écrit une balise `<script>` avec un jeton à usage unique ; la page vue serveur porte le même jeton, et le navigateur le renvoie quand il charge la page. Le tableau de bord montre alors les pages vues **confirmées par le navigateur**. La clé secrète est nécessaire ; sans elle, ou pour un visiteur exclu, elle n'écrit rien. Aucun cookie, rien de stocké dans le navigateur. Sans gabarit MiniJinja, `quiet_metrics::proof_tag()` rend la même balise.

C'est un plancher, pas un nombre de personnes : un visiteur dont le navigateur bloque le message (bloqueur de publicité, JavaScript coupé) n'est pas confirmé, et un robot qui exécute JavaScript l'est. Les chiffres habituels ne changent pas. Si le site pose une Content-Security-Policy, autorisez le service dans `script-src` et `connect-src` ; la balise ne porte pas de nonce.

## Continuité de visite

Quand l'empreinte visiteur change en cours de visite (4G puis wifi), la même personne compterait sinon pour deux visiteurs uniques le même jour. Un second **cookie propriétaire de votre site** ferme cet écart : `qm_visit`, valant `1` (`path=/`, `samesite=lax`, `secure` en https), sur une fenêtre glissante de dix minutes repoussée à chaque page mesurée. Chaque hit reporte dans la clé `c` du payload s'il était déjà là.

Sa valeur est constante, la même chez tout le monde : elle n'identifie personne, elle dit seulement qu'une visite est déjà en cours sur ce navigateur. Il n'est jamais écrit chez quelqu'un qui a posé le marqueur d'exclusion, ni quand rien n'est mesuré. Comme le marqueur d'exclusion, il n'est pas chiffré : le traceur JS du même site doit le lire. Vos propres exceptions `EncryptCookies` ne sont pas touchées.

À savoir si votre site est mis en cache : une réponse mesurée porte un en-tête `Set-Cookie`, que certains reverse proxys et CDN prennent comme une raison de ne pas stocker la réponse.

## Crawl SEO

L'onglet SEO de Quiet Metrics n'explore qu'un site qui prouve appartenir au compte qui l'a déclaré. Posez les deux variables et le pont sert cette preuve automatiquement sur `/.well-known/quietmetrics.json` :

```dotenv
QUIET_METRICS_SECRET_KEY=qm_sec_xxxx
QUIET_METRICS_SEO_CRAWL=true
```

Le document vaut `{"site_verification":["<jeton>"]}`, où le jeton est un HMAC-SHA256 calculé avec votre clé **secrète** (jamais la clé elle-même ; la clé publique ne conviendrait pas, puisqu'elle se lit dans le HTML de vos pages). Il ne répond qu'à `GET` et `HEAD`, avec `Content-Type: application/json` et `Cache-Control: no-store`.

Éteint par défaut. Sans `QUIET_METRICS_SEO_CRAWL=true`, ou sans clé secrète, le chemin appartient à votre application, et aucun crawl n'a lieu.

## Comment ça marche

Le provider enregistre un seul middleware global, qui s'exécute hors du groupe `web` : il lit les cookies tels que le navigateur les a envoyés, et voit la réponse finale, pages d'erreur comprises. `TrackPageview` ne fait que marquer la requête comme mesurée.

Le hit part dans une tâche d'arrière-plan du framework, il ne retarde donc jamais la page. Il dispose de deux secondes en tout, ne suit aucune redirection, et 64 au plus attendent en même temps : au-delà, ils sont abandonnés plutôt que gardés en mémoire. Un arrêt progressif du serveur les attend. Tout échec est silencieux : rien n'atteint vos visiteurs ni votre suivi d'erreurs. Seul ce que la plateforme lit est transmis : l'adresse de la page réduite à son origine, à son chemin et aux paramètres `utm_source`, `utm_medium`, `utm_campaign` et `ref` ; le référent réduit à son origine ; l'adresse IP, le User-Agent et la première langue. Si l'application active la fonctionnalité `opentelemetry` du framework, son client HTTP ajoute aussi l'en-tête `traceparent` de la trace en cours. La clé secrète ne quitte jamais le serveur, et n'apparaît dans aucun journal.

## Tests

```bash
cargo test
```

La suite rejoue les vecteurs communs avec le SDK PHP (`tests/fixtures/contract.json`), puis le paquet dans une application Laravel Rust, contre un serveur de capture local.

## Sécurité

Une faille à signaler ? En privé, comme l'explique [SECURITY.md](SECURITY.md).

## Licence

MIT. Un produit [QuietSystems](https://quietsystems.dev) pour [Quiet Metrics](https://quietmetrics.dev).
