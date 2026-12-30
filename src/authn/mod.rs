pub mod error;
mod event;
mod layout;
mod me;
pub mod passkey;
mod signin;
mod signout;
mod signup;
mod store;
pub(crate) mod stream;
pub mod user;

use crate::id::Ident;
use std::collections::HashSet;

use crate::authn::error::{AuthnError, UserError, UserResult};
use crate::authn::event::AuthnEvent;
use crate::authn::passkey::error::PasskeyError;
use crate::authn::passkey::{CreatePasskey, DeletePasskey, PasskeyState};
use crate::authn::user::{CreateUser, DEV_USERS, UserState};
use crate::authority::Authority;
use crate::email::Email;
use crate::event_id::GetEventId;
use crate::proto::authn::event::authn::ProtoAuthnEvent;
use crate::time::Timestamp;
use crate::{AppState, id, shutdown};
use async_trait::async_trait;
use axum::Router;
use axum::extract::Extension;
use axum::routing::get;
use axum::routing::post;
use axum_login::tracing::error;
use axum_login::tracing::log::{Level, log};
use axum_login::{AuthnBackend, login_required, tracing};
use disintegrate::serde::prost::Prost;
use disintegrate::{DecisionError, EventListener, PersistedEvent, StreamQuery, query};
use disintegrate_postgres::{
    PgDecisionMaker, PgEventId, PgEventListener, PgEventListenerConfig, PgEventListenerError,
    PgSnapshotter, RetryAction, WithPgSnapshot, decision_maker,
};
pub use layout::layout;
use passkey::corepasskey::CorePasskey;
use rand::RngExt;
use resend_rs::Resend;
use resend_rs::types::CreateEmailBaseOptions;
use sqlx::PgPool;
use std::env;
use std::sync::{Arc, LazyLock};
use std::time::Duration;
pub use store::AuthnEventStore;
use thiserror::Error;
use tokio::sync::watch;
use webauthn_rs::prelude::WebauthnBuilder;
use webauthn_rs::prelude::WebauthnError as WebauthnCoreError;
use webauthn_rs::prelude::{CredentialID, Url, Uuid};

pub type AuthSession = axum_login::AuthSession<AuthnService>;

pub(crate) static ADMINS: LazyLock<HashSet<Email>> = LazyLock::new(|| {
    let admins_string = env::var("ADMINS").unwrap_or_else(|_| "".to_string());
    let mut admins = HashSet::new();

    for admin in admins_string
        .split(',')
        .map(str::trim)
        .filter(|email| !email.is_empty())
    {
        match Email::try_new(admin) {
            Ok(email) => _ = admins.insert(email),
            Err(e) => error!("failed to parse '{admin}' as an admin email: {e}"),
        }
    }

    admins
});

#[derive(Clone)]
pub struct EmailService(EmailDelivery);

#[derive(Clone)]
enum EmailDelivery {
    Email {
        resend_client: Resend,
        resend_email: String,
        site_addr: String,
    },
    Log,
    None,
    #[cfg(test)]
    Capture {
        site_addr: String,
        messages: Arc<std::sync::Mutex<Vec<CapturedEmail>>>,
    },
}

pub(crate) enum EmailBody {
    Text(String),
    Html(String),
}

#[cfg(test)]
#[derive(Debug, PartialEq, Eq)]
pub struct CapturedEmail {
    pub recipient: String,
    pub subject: String,
    pub body: String,
}

impl EmailService {
    pub fn new() -> EmailService {
        let resend_email = env::var("RESEND_EMAIL").expect(
            "Monkesto requires the RESEND_EMAIL var to be set. See the README for further info",
        );

        if resend_email == "LOG" {
            return Self(EmailDelivery::Log);
        } else if resend_email == "NONE" {
            return Self(EmailDelivery::None);
        }

        let api_key = env::var("RESEND_API_KEY").expect(
            "The RESEND_API_KEY environment variable must be set. See the README for further info",
        );

        let site_addr = env::var("RAILWAY_PUBLIC_DOMAIN")
            .ok()
            .map(|f| format!("https://{}", f))
            .unwrap_or_else(|| {
                env::var("BASE_URL").unwrap_or_else(|_| "http://localhost:3000".to_string())
            });

        let resend_client = Resend::new(api_key.as_str());

        Self(EmailDelivery::Email {
            resend_client,
            resend_email,
            site_addr,
        })
    }

    pub(crate) fn enabled(&self) -> bool {
        !matches!(self.0, EmailDelivery::None)
    }

    pub fn verification_required(&self) -> bool {
        self.enabled()
    }

    pub(crate) async fn send(
        &self,
        recipient: &str,
        subject: &str,
        idempotency_key: Option<&str>,
        body: impl FnOnce(&str) -> EmailBody,
        log_delivery: impl FnOnce(),
    ) -> resend_rs::Result<()> {
        match &self.0 {
            EmailDelivery::Email {
                resend_client,
                resend_email,
                site_addr,
            } => {
                let mail = CreateEmailBaseOptions::new(resend_email, [recipient], subject);
                let mail = match body(site_addr) {
                    EmailBody::Text(text) => mail.with_text(&text),
                    EmailBody::Html(html) => mail.with_html(&html),
                };
                let mail = match idempotency_key {
                    Some(key) => mail.with_idempotency_key(key),
                    None => mail.into(),
                };
                resend_client.emails.send(mail).await?;
            }
            EmailDelivery::Log => log_delivery(),
            EmailDelivery::None => {}
            #[cfg(test)]
            EmailDelivery::Capture {
                site_addr,
                messages,
            } => {
                let (EmailBody::Text(body) | EmailBody::Html(body)) = body(site_addr);
                messages.lock().unwrap().push(CapturedEmail {
                    recipient: recipient.into(),
                    subject: subject.into(),
                    body,
                });
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn disabled() -> Self {
        Self(EmailDelivery::None)
    }

    #[cfg(test)]
    pub(crate) fn capture(
        site_addr: &str,
        messages: Arc<std::sync::Mutex<Vec<CapturedEmail>>>,
    ) -> Self {
        Self(EmailDelivery::Capture {
            site_addr: site_addr.into(),
            messages,
        })
    }
}

/// Errors that occur during WebAuthn router initialization/configuration.
/// These are startup-time errors, not request-handling errors.
#[derive(Error, Debug)]
pub enum AuthConfigError {
    #[error("WebAuthn initialization failed: {0}")]
    WebauthnInit(#[from] WebauthnCoreError),
    #[error("Invalid URL for WebAuthn origin: {0}")]
    InvalidUrl(#[from] url::ParseError),
    #[error("BASE_URL must have a valid host for WebAuthn rp_id")]
    InvalidHost,
}

#[derive(Debug, Error)]
pub enum AuthConnectError {
    #[error(transparent)]
    Sqlx(#[from] sqlx::Error),
    #[error("disintegrate error: {0}")]
    Disintegrate(String),
}

id!(UserId, Ident::new16());
id!(PasskeyId, Ident::new16());

type PgAuthnDecisionMaker =
    PgDecisionMaker<AuthnEvent, Prost<AuthnEvent, ProtoAuthnEvent>, WithPgSnapshot>;

#[derive(Clone)]
pub struct AuthnService {
    query: StreamQuery<PgEventId, AuthnEvent>,
    projection_pool: PgPool,
    decision_maker: PgAuthnDecisionMaker,
    current_event: watch::Sender<PgEventId>,
    email_service: EmailService,
}

impl AuthnService {
    pub async fn try_new(
        pool: PgPool,
        event_store: &AuthnEventStore,
        email_service: EmailService,
    ) -> Result<Self, AuthConnectError> {
        sqlx::query!(
            r#"
            CREATE TABLE IF NOT EXISTS authn.users (
                id TEXT PRIMARY KEY,
                email TEXT NOT NULL,
                webauthn_uuid UUID NOT NULL
            )
        "#
        )
        .execute(&pool)
        .await?;

        sqlx::query!(
            r#"
            CREATE TABLE IF NOT EXISTS authn.passkeys (
                id TEXT PRIMARY KEY,
                user_id TEXT NOT NULL,
                passkey BYTEA NOT NULL,
                credential_id BYTEA NOT NULL
            )
        "#
        )
        .execute(&pool)
        .await?;

        sqlx::query!(
            r#"
            CREATE TABLE IF NOT EXISTS authn.verification_codes (
                email TEXT NOT NULL PRIMARY KEY ,
                code int4 NOT NULL,
                timestamp TIMESTAMP NOT NULL DEFAULT now()
            )
            "#
        )
        .execute(&pool)
        .await?;

        let snapshotter = PgSnapshotter::try_new(pool.clone(), 10)
            .await
            .map_err(|error| AuthConnectError::Disintegrate(error.to_string()))?;
        let decision_maker = decision_maker(
            event_store.event_store.clone(),
            WithPgSnapshot::new(snapshotter),
        );

        let (sender, receiver) = watch::channel(0);

        Box::leak(Box::new(receiver));

        Ok(Self {
            query: query!(AuthnEvent),
            projection_pool: pool,
            decision_maker,
            current_event: sender,
            email_service,
        })
    }

    pub async fn send_user_verification_code(
        &self,
        email: &Email,
        email_verifier: &EmailService,
    ) -> Result<(), UserError> {
        if !email_verifier.enabled() {
            log!(
                Level::Warn,
                "send_user_verification_code called with no email verifier"
            );
            return Ok(());
        }

        let code = rand::rng().random_range(100_000..999_999);
        sqlx::query!(
                r#"
                INSERT INTO authn.verification_codes (email, code) VALUES ($1, $2)
                ON CONFLICT(email) DO UPDATE SET code = EXCLUDED.code, timestamp = EXCLUDED.timestamp
                "#,
                email as &Email,
                code
            )
            .execute(&self.projection_pool)
            .await?;

        email_verifier.send(
            email.as_ref(),
            "Monkesto: Your sign-in code",
            None,
            |_| EmailBody::Html(format!(
                    r#"
                    <!DOCTYPE html>
                    <html>
                    <head><meta charset="UTF-8"></head>
                    <body style="font-family: sans-serif; padding: 2rem;">
                        <h2>Monkesto verification code</h2>
                        <p style="font-size: 1.2rem;">Your code is: <strong style="font-size: 1.5rem; letter-spacing: 0.25rem;">{code}</strong></p>
                        <p>This code expires in <strong>15 minutes</strong>.</p>
                        <hr>
                        <p style="color: #666;">If you didn't request this code, you can ignore this email.</p>
                    </body>
                    </html>
                    "#
            )),
            || log!(Level::Info, "verification code for {}: {}", email, code),
        ).await?;

        Ok(())
    }

    pub async fn verify_user_code(&self, code: i32, email: &Email) -> Result<bool, UserError> {
        let db_code = sqlx::query_scalar!(
            r#"
            SELECT code from authn.verification_codes where email = $1 AND timestamp >= NOW() - INTERVAL '15 minutes';
            "#,
            email as &Email
        )
        .fetch_optional(&self.projection_pool)
            .await?;

        if let Some(db_code) = db_code
            && db_code == code
        {
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub async fn purge_outdated_verification_codes(self) {
        let mut timer = tokio::time::interval(Duration::from_mins(15));

        loop {
            timer.tick().await;
            let res = sqlx::query!(
                r#"
            DELETE FROM authn.verification_codes WHERE timestamp < NOW() - INTERVAL '15 minutes'
            "#
            )
            .execute(&self.projection_pool)
            .await;

            if res.is_err() {
                log!(Level::Warn, "failed to purge outdated verification codes");
            }
        }
    }

    pub async fn create_user(
        &self,
        user_id: UserId,
        email: Email,
        webauthn_uuid: Uuid,
        authority: Authority,
        timestamp: Timestamp,
    ) -> Result<PgEventId, UserError> {
        Ok(self
            .decision_maker
            .make(CreateUser::new(
                user_id,
                email,
                webauthn_uuid,
                authority,
                timestamp,
            ))
            .await?
            .event_id())
    }

    pub async fn create_passkey(
        &self,
        passkey_id: PasskeyId,
        user_id: UserId,
        passkey: CorePasskey,
        authority: Authority,
        timestamp: Timestamp,
    ) -> Result<PgEventId, DecisionError<AuthnError>> {
        Ok(self
            .decision_maker
            .make(CreatePasskey::new(
                passkey_id, user_id, passkey, authority, timestamp,
            ))
            .await?
            .event_id())
    }

    pub async fn delete_passkey(
        &self,
        passkey_id: PasskeyId,
        user_id: UserId,
        authority: Authority,
        timestamp: Timestamp,
    ) -> Result<PgEventId, AuthnError> {
        Ok(self
            .decision_maker
            .make(DeletePasskey::new(
                passkey_id, user_id, authority, timestamp,
            ))
            .await?
            .event_id())
    }

    pub async fn get_all_credentials(&self) -> Result<Vec<CorePasskey>, PasskeyError> {
        let passkeys = sqlx::query_scalar!(
            r#"
            SELECT passkey as "passkey: CorePasskey" FROM authn.passkeys
        "#
        )
        .fetch_all(&self.projection_pool)
        .await?;

        Ok(passkeys)
    }

    pub async fn email_exists(&self, email: &Email) -> UserResult<bool> {
        Ok(sqlx::query_scalar!(
            r#"
            SELECT EXISTS(SELECT 1 FROM authn.users WHERE email = $1) as "exists!"
        "#,
            email.as_ref()
        )
        .fetch_one(&self.projection_pool)
        .await?)
    }

    pub async fn fetch_user(&self, user_id: UserId) -> UserResult<UserState> {
        let user = sqlx::query_as!(
            UserState,
            r#"
            SELECT id as "id: UserId", email as "email: Email", webauthn_uuid FROM authn.users WHERE id = $1
        "#,
            user_id as UserId
        )
        .fetch_optional(&self.projection_pool)
        .await?;

        if let Some(user) = user {
            Ok(user)
        } else {
            Err(UserError::UserDoesntExist(user_id))
        }
    }

    pub async fn fetch_users(&self, ids: &[UserId]) -> UserResult<Vec<UserState>> {
        let users = sqlx::query_as!(
            UserState,
            r#"
            SELECT id as "id: UserId", email as "email: Email", webauthn_uuid FROM authn.users WHERE id = ANY($1)
        "#,
            ids as &[UserId]
        )
            .fetch_all(&self.projection_pool)
            .await?;

        Ok(users)
    }

    pub async fn lookup_user_id(&self, email: &Email) -> UserResult<UserId> {
        let id = sqlx::query_scalar!(
            r#"
            SELECT id as "id: UserId" FROM authn.users WHERE email = $1
        "#,
            email as &Email
        )
        .fetch_optional(&self.projection_pool)
        .await?;

        if let Some(id) = id {
            Ok(id)
        } else {
            Err(UserError::EmailDoesntExist(email.clone()))
        }
    }

    /// Returns dev users for displaying in the dev login form.
    pub async fn get_dev_users(&self) -> Vec<UserState> {
        let mut users = Vec::new();
        for (email, (_, _)) in DEV_USERS.clone() {
            if let Ok(user_id) = self.lookup_user_id(&email).await
                && let Ok(user) = self.fetch_user(user_id).await
            {
                users.push(user);
            }
        }
        users
    }

    pub async fn get_user_passkeys(
        &self,
        user_id: UserId,
    ) -> Result<Vec<PasskeyState>, PasskeyError> {
        let passkeys = sqlx::query_as!(
            PasskeyState,
            r#"
            SELECT id as "id: PasskeyId", user_id as "user_id: UserId", passkey as "passkey: CorePasskey" FROM authn.passkeys WHERE user_id = $1
        "#,
        user_id as UserId)
            .fetch_all(&self.projection_pool)
            .await?;

        Ok(passkeys)
    }

    pub async fn find_user_by_credential(
        &self,
        credential_id: &CredentialID,
    ) -> Result<Option<(UserId, PasskeyId)>, PasskeyError> {
        Ok(sqlx::query_as!(
            PasskeyState,
            r#"
            SELECT user_id as "user_id: UserId", id as "id: PasskeyId", passkey as "passkey: CorePasskey" FROM authn.passkeys WHERE credential_id = $1
        "#,
        credential_id.as_ref())
            .fetch_optional(&self.projection_pool)
            .await?
            .map(|pk: PasskeyState| (pk.user_id, pk.id)))
    }

    pub async fn wait_for(&self, event_id: PgEventId) {
        self.current_event
            .subscribe()
            .wait_for(|curr_id| *curr_id >= event_id)
            .await
            .expect("auth service eventid sender closed");
    }
}

impl AuthnBackend for AuthnService {
    type User = UserState;
    type Credentials = ();
    type Error = UserError;

    async fn authenticate(&self, _creds: Self::Credentials) -> UserResult<Option<UserState>> {
        // Auth is handled separately by webauthn
        // We call session.login() directly after webauthn verifies the user
        Ok(None)
    }

    async fn get_user(&self, user_id: &axum_login::UserId<Self>) -> UserResult<Option<UserState>> {
        Ok(Some(self.fetch_user(*user_id).await?))
    }
}

#[async_trait]
impl EventListener<PgEventId, AuthnEvent> for AuthnService {
    type Error = sqlx::Error;

    fn id(&self) -> &'static str {
        "users/passkeys"
    }

    fn query(&self) -> &StreamQuery<PgEventId, AuthnEvent> {
        &self.query
    }

    async fn handle(
        &self,
        event: PersistedEvent<PgEventId, AuthnEvent>,
    ) -> Result<(), Self::Error> {
        let event_id = event.id();
        match event.into_inner() {
            AuthnEvent::UserCreated {
                user_id,
                email,
                webauthn_uuid,
                ..
            } => {
                sqlx::query!(
                    r#"
                    INSERT INTO authn.users (id, email, webauthn_uuid) VALUES($1, $2, $3) ON CONFLICT DO NOTHING
                "#,
                    user_id as UserId,
                    email as Email,
                    webauthn_uuid
                )
                .execute(&self.projection_pool)
                .await?;
            }
            AuthnEvent::UserDeleted { user_id, .. } => {
                sqlx::query!(
                    r#"
                    DELETE FROM authn.users where id = $1
                "#,
                    user_id as UserId
                )
                .execute(&self.projection_pool)
                .await?;
            }
            AuthnEvent::PasskeyCreated {
                passkey_id,
                user_id,
                passkey,
                ..
            } => {
                sqlx::query!(r#"
                    INSERT INTO authn.passkeys (id, user_id, passkey, credential_id) VALUES($1, $2, $3, $4) ON CONFLICT DO NOTHING
                "#,
                passkey_id as PasskeyId,
                user_id as UserId,
                passkey.as_ref() as &CorePasskey,
                passkey.cred_id().as_ref())
                    .execute(&self.projection_pool)
                    .await?;
            }
            AuthnEvent::PasskeyDeleted { passkey_id, .. } => {
                sqlx::query!(
                    r#"
                    DELETE FROM authn.passkeys where id = $1
                "#,
                    passkey_id as PasskeyId
                )
                .execute(&self.projection_pool)
                .await?;
            }
        }

        self.current_event
            .send(event_id)
            .expect("auth eventid sender closed");

        Ok(())
    }
}

pub(crate) async fn event_listener(event_store: AuthnEventStore, service: AuthnService) {
    PgEventListener::builder(event_store.event_store)
        .register_listener(
            service,
            PgEventListenerConfig::poller(Duration::from_secs(60))
                .with_notifier()
                .fetch_size(100)
                .with_retry(handle_event_listener_retry),
        )
        .start_with_shutdown(shutdown())
        .await
        .expect("event listener failed");
}

pub fn get_user(session: AuthSession) -> Result<UserState, UserError> {
    session.user.ok_or(UserError::SessionNotFound)
}

fn local_return_path(path: &str) -> bool {
    path.starts_with('/')
        && !path.starts_with("//")
        && !path.contains('\\')
        && path.parse::<axum::http::Uri>().is_ok()
}

pub(crate) fn post_auth_destination(next: Option<&str>) -> &str {
    next.filter(|path| local_return_path(path))
        .unwrap_or("/expense/")
}

pub(crate) fn handle_event_listener_retry(
    error: PgEventListenerError<sqlx::Error>,
    _attempts: usize,
) -> RetryAction {
    tracing::error!(?error, "read model listener failed");
    RetryAction::Abort
}

pub fn router(authn_service: AuthnService) -> Result<Router<AppState>, AuthConfigError> {
    // Get base URL from environment variable, defaulting to localhost:3000
    let base_url = env::var("RAILWAY_PUBLIC_DOMAIN")
        .ok()
        .map(|f| format!("https://{}", f))
        .unwrap_or_else(|| {
            env::var("BASE_URL").unwrap_or_else(|_| "http://localhost:3000".to_string())
        });

    let webauthn_url = format!("{}/", base_url);

    // Parse the base URL to extract rp_id and rp_origin for WebAuthn security
    let rp_origin = Url::parse(&base_url)?;
    let rp_id = rp_origin.host_str().ok_or(AuthConfigError::InvalidHost)?;

    // Create WebAuthn instance and passkey storage
    let webauthn = Arc::new(
        WebauthnBuilder::new(rp_id, &rp_origin)?
            .rp_name("Monkesto")
            .build()?,
    );

    // Protected routes (require login)
    let protected_routes = Router::new()
        .route("/me", get(me::me_get))
        .route("/passkey", post(passkey::create_passkey_post))
        .route("/passkey/{id}/delete", post(passkey::delete_passkey_post))
        .route("/signout", get(signout::signout_get))
        .route("/signout", post(signout::signout_post))
        .route_layer(login_required!(AuthnService, login_url = "/signin"));

    // Public routes (no login required)
    let public_routes = Router::new()
        .route("/signin", get(signin::signin_get).post(signin::signin_post))
        .route("/signup", get(signup::signup_get).post(signup::signup_post))
        .route(
            "/signup/verify",
            get(signup::signup_email_verification_get).post(signup::signup_email_verification_post),
        );

    Ok(public_routes
        .merge(protected_routes)
        .layer(Extension(webauthn_url))
        .layer(Extension(webauthn))
        .layer(Extension(authn_service)))
}
