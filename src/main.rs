#![feature(error_generic_member_access)]

#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

mod authn;
mod authority;
mod authz;
mod dollars;
mod email;
mod entitlement;
mod event_id;
mod event_store;
pub mod expense;
pub mod file;
mod id;
mod journal;
pub mod name;
mod notfoundpage;
pub mod object_store;
pub mod organization;
pub mod proto;
mod seed;
mod status;
mod theme;
mod time;

mod monkesto {
    // Prost generates an `authority` module for the nested types in `Authority`.
    #[allow(clippy::module_inception)]
    pub mod authority {
        include!(concat!(env!("OUT_DIR"), "/monkesto.authority.rs"));
    }

    pub mod journal {
        include!(concat!(env!("OUT_DIR"), "/monkesto.journal.rs"));
    }

    pub mod expense {
        include!(concat!(env!("OUT_DIR"), "/monkesto.expense.rs"));

        pub(crate) mod storage {
            include!(concat!(env!("OUT_DIR"), "/monkesto.expense.storage.rs"));
        }
    }

    pub mod organization {
        include!(concat!(env!("OUT_DIR"), "/monkesto.organization.rs"));
        pub mod storage {
            include!(concat!(
                env!("OUT_DIR"),
                "/monkesto.organization.storage.rs"
            ));
        }
    }
}

use crate::authn::{AuthnEventStore, AuthnService};
use crate::authz::{AuthzEventStore, AuthzService, RoleIndex};
use crate::expense::store::ExpenseEventStore;
use crate::file::FileService;
use crate::journal::service::JournalService;
use crate::object_store::ObjectStore;
use crate::organization::{OrganizationEventStore, OrganizationService};
use axum::Router;
use axum::extract::FromRef;
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::map_response;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use axum_login::tracing::Span;
use axum_login::tracing::log::{Level, log};
use axum_login::{AuthManagerLayerBuilder, tracing};
use journal::{account, transaction};
use seed::seed_dev_data;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::env;
use std::path::PathBuf;
use std::time::Duration;
use tokio::signal;
use tokio_util::sync::CancellationToken;
use tower_http::services::ServeFile;
use tower_http::trace::{DefaultMakeSpan, MakeSpan, TraceLayer};
use tower_sessions::SessionManagerLayer;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

#[derive(Clone)]
struct AppState {
    authn_service: AuthnService,
    journal_service: JournalService,
    authz_service: AuthzService,
    expense_store: ExpenseEventStore,
    file_service: FileService,
    organization_service: OrganizationService,
    hmac_key: [u8; 32],
}

impl AppState {
    fn new(
        authn_service: AuthnService,
        authz_service: AuthzService,
        journal_service: JournalService,
        expense_store: ExpenseEventStore,
        file_service: FileService,
        organization_service: OrganizationService,
    ) -> Self {
        let encoded_hmac_key = env::var("HMAC_KEY")
            .expect("A 32 byte hex-encoded HMAC_KEY is needed for link signing");
        let mut hmac_key = [0u8; 32];
        hex::decode_to_slice(encoded_hmac_key.as_bytes(), &mut hmac_key)
            .expect("HMAC_KEY must be exactly 64 hex characters");

        Self {
            authn_service,
            journal_service,
            authz_service,
            expense_store,
            file_service,
            organization_service,
            hmac_key,
        }
    }
}

impl FromRef<AppState> for AuthzService {
    fn from_ref(state: &AppState) -> Self {
        state.authz_service.clone()
    }
}

impl FromRef<AppState> for FileService {
    fn from_ref(state: &AppState) -> Self {
        state.file_service.clone()
    }
}

type StateType = AppState;
type BackendType = AuthnService;

fn organization_continuation(
    organization_id: organization::OrganizationId,
    next: Option<&str>,
) -> Option<&str> {
    // These products' organization routes are composed below. Require an exact
    // route for the organization the user joined before handing control to it.
    next.filter(|path| {
        *path == format!("/organization/{organization_id}")
            || *path == format!("/expense/{organization_id}/")
    })
}

fn main() {
    if let Some(defaults) = env::var_os("DEFAULT_ENV_FILE").map(PathBuf::from) {
        if let Err(error) = dotenvy::from_path(".env")
            && !error.not_found()
        {
            panic!("failed to load .env");
        }
        dotenvy::from_path(&defaults)
            .unwrap_or_else(|_| panic!("failed to load {}", defaults.display()));
    }
    if env::var("RUST_LOG").is_err() {
        unsafe {
            // The Tokio runtime and its threads have yet to start.
            env::set_var("RUST_LOG", "DEBUG");
        }
    }
    run();
}

#[tokio::main]
async fn run() {
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer())
        .with(tracing_subscriber::filter::LevelFilter::from_level(
            axum_login::tracing::Level::INFO,
        ))
        .init();

    let addr = env::var("SITE_ADDR").unwrap_or("0.0.0.0:3000".to_string());

    let database_url = env::var("DATABASE_URL").expect("failed to fetch database url");

    let public_pool = PgPool::connect(&database_url)
        .await
        .expect("failed to create pgpool");

    sqlx::query!("CREATE SCHEMA IF NOT EXISTS authz")
        .execute(&public_pool)
        .await
        .expect("failed to create the authz schema");

    sqlx::query!("CREATE SCHEMA IF NOT EXISTS authn")
        .execute(&public_pool)
        .await
        .expect("failed to create the authn schema");

    sqlx::query!("CREATE SCHEMA IF NOT EXISTS journal")
        .execute(&public_pool)
        .await
        .expect("failed to create the journal schema");

    let authn_pool = PgPoolOptions::new()
        .after_connect(|connection, _| {
            Box::pin(async move {
                sqlx::query!("SET search_path TO authn")
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect(&database_url)
        .await
        .expect("failed to create an authz pool");

    let session_store = tower_sessions_sqlx_store::PostgresStore::new(authn_pool.clone());
    session_store
        .migrate()
        .await
        .expect("failed to migrate session store");
    let session_layer = SessionManagerLayer::new(session_store);

    let auth_event_store = AuthnEventStore::try_new(authn_pool.clone())
        .await
        .expect("failed to create an auth event store");
    let auth_service = AuthnService::try_new(
        authn_pool.clone(),
        &auth_event_store,
        authn::EmailService::new(),
    )
    .await
    .expect("failed to create a projection pool");

    tokio::spawn(auth_service.clone().purge_outdated_verification_codes());

    tokio::spawn(authn::event_listener(
        auth_event_store.clone(),
        auth_service.clone(),
    ));

    // Disintegrate uses unqualified object names and cannot target a schema directly, so
    // authz needs a schema-scoped pool. Ideally, the backend would qualify its objects with
    // a configured schema, allowing isolated event stores to share a pool.
    let authz_pool = PgPoolOptions::new()
        .after_connect(|connection, _| {
            Box::pin(async move {
                sqlx::query!("SET search_path TO authz")
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect(&database_url)
        .await
        .expect("failed to create an authz pool");

    let authz_event_store = AuthzEventStore::try_new(authz_pool.clone())
        .await
        .expect("failed to create an authz event store");

    let role_index = RoleIndex::try_new(authz_pool, authz_event_store.clone())
        .await
        .expect("failed to create the role index");

    let authz_service = AuthzService::new(authz_event_store, role_index);

    let object_store = ObjectStore::new().await;
    let file_service = FileService::new(public_pool.clone(), object_store.clone());
    let expense_store = expense::store::open(&public_pool)
        .await
        .expect("failed to create the expense event store");

    sqlx::migrate!("./migrations")
        .run(&public_pool)
        .await
        .expect("failed to migrate the database");

    let organization_pool = PgPoolOptions::new()
        .after_connect(|connection, _| {
            Box::pin(async move {
                sqlx::query!("SET search_path TO organization")
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect(&database_url)
        .await
        .expect("failed to create an organization pool");

    let organization_event_store = OrganizationEventStore::try_new(organization_pool.clone())
        .await
        .expect("failed to create organization event store");
    let organization_service = OrganizationService::try_new(
        organization_pool,
        &organization_event_store,
        auth_service.clone(),
    )
    .await
    .expect("failed to create organization service");

    let journal_pool = PgPoolOptions::new()
        .connect(&database_url)
        .await
        .expect("failed to create a journal pool");

    let journal_service = JournalService::try_new(
        journal_pool.clone(),
        organization_service.clone(),
        object_store,
    )
    .await
    .expect("failed to create journal service");

    let state = AppState::new(
        auth_service.clone(),
        authz_service,
        journal_service,
        expense_store,
        file_service,
        organization_service,
    );

    seed_dev_data(&state)
        .await
        .expect("Failed to seed dev data");

    // use the service's user_store so that the data syncs
    let auth_layer = AuthManagerLayerBuilder::new(auth_service.clone(), session_layer)
        .with_data_key(authn::stream::AUTH_SESSION_KEY)
        .build();

    let webauthn_routes =
        authn::router(auth_service.clone()).expect("Failed to initialize WebAuthn routes");

    let journal_routes = journal::router()
        .merge(account::router())
        .merge(transaction::router())
        .merge(authz::router());

    // the dockerfile defines this for production deployments
    let site_root = env::var("SITE_ROOT").unwrap_or_else(|_| "target/site".to_string());

    let shutdown_token = CancellationToken::new();
    tokio::spawn(expense::review_email::run(
        public_pool.clone(),
        state.clone(),
        shutdown_token.clone(),
    ));
    let app = Router::new()
        .route_service(
            "/monkesto.css",
            ServeFile::new(format!("{}/pkg/monkesto.css", site_root)),
        )
        .route_layer(map_response(require_revalidation))
        .route("/favicon.ico", get(serve_favicon))
        .route("/logo.svg", get(serve_logo))
        .route("/", get(Redirect::to("/expense/")))
        .merge(webauthn_routes)
        .merge(journal_routes)
        .merge(journal::view::router(shutdown_token.clone(), &site_root))
        .merge(expense::router(shutdown_token.clone(), &site_root))
        .merge(organization::router(shutdown_token.clone(), &site_root))
        .fallback(notfoundpage::not_found_page)
        .layer(auth_layer)
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(|request: &axum::extract::Request| {
                    if request.uri().path().starts_with("/join/") {
                        tracing::debug_span!("request", method = %request.method(), uri = "/join/<redacted>")
                    } else {
                        DefaultMakeSpan::new().make_span(request)
                    }
                })
                .on_response(|response: &Response<_>, latency: Duration, _span: &Span| {
                    tracing::info!(
                        status = %response.status(),
                        latency_μs = latency.as_micros(),
                        "response"
                    );
                }),
        );

    let app = app.with_state(state);

    // run our app with hyper
    log!(Level::Info, "listening on http://{}", addr);
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .expect("failed to bind the tcp address");

    axum::serve(listener, app.into_make_service())
        .with_graceful_shutdown(async move {
            shutdown().await;
            shutdown_token.cancel();
        })
        .await
        .expect("failed to serve on the address");
}

async fn require_revalidation(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    response
}

async fn serve_favicon() -> impl IntoResponse {
    const FAVICON_BYTES: &[u8] = include_bytes!("favicon.ico");
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "image/x-icon")],
        FAVICON_BYTES,
    )
}

async fn serve_logo() -> impl IntoResponse {
    const LOGO_SVG: &str = include_str!("logo.svg");
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "image/svg+xml")],
        LOGO_SVG,
    )
}

async fn shutdown() {
    signal::ctrl_c()
        .await
        .expect("failed to listen for an interrupt signal")
}
