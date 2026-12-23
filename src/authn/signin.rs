use super::user::DEV_USERS;
use super::{AuthSession, AuthnService, UserId};
use crate::authn::error::{AuthnError, UserError};
use crate::authn::passkey::PasskeyError;
use crate::theme::theme_with_head;
use axum::Json;
use axum::extract::Extension;
use axum::extract::Form;
use axum::extract::Query;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum_login::AuthnBackend;
use maud::html;
use maud::{Markup, PreEscaped};
use serde::Deserialize;
use std::collections::HashMap;
use std::env;
use std::str::FromStr;
use std::sync::{Arc, LazyLock};
use webauthn_rs::prelude::PasskeyAuthentication;
use webauthn_rs::prelude::PublicKeyCredential;
use webauthn_rs::prelude::RequestChallengeResponse;
use webauthn_rs::prelude::Webauthn;

#[derive(Deserialize)]
pub struct SigninQuery {
    next: Option<String>,
}
static DEV_LOGINS: LazyLock<bool> =
    LazyLock::new(|| env::var("DEV_LOGINS").is_ok_and(|val| val.to_lowercase() == "true"));

async fn start_passkey_signin(
    webauthn: &Webauthn,
    authn_service: &AuthnService,
    session: &tower_sessions::Session,
) -> Option<RequestChallengeResponse> {
    let passkeys: Vec<_> = authn_service
        .get_all_credentials()
        .await
        .ok()?
        .into_iter()
        .map(|passkey| passkey.0)
        .collect();
    let (mut challenge, auth_state) = webauthn.start_passkey_authentication(&passkeys).ok()?;
    // Let the browser offer discoverable credentials. The server keeps its own allow list.
    challenge.public_key.allow_credentials.clear();
    session
        .insert("identifierless_auth_state", auth_state)
        .await
        .ok()?;
    Some(challenge)
}

pub async fn signin_get(
    Extension(webauthn): Extension<Arc<Webauthn>>,
    Extension(authn_service): Extension<AuthnService>,
    Extension(webauthn_url): Extension<String>,
    auth_session: AuthSession,
    query: Query<SigninQuery>,
) -> Markup {
    // Clear any previous auth state
    let session = auth_session.session;
    _ = session.remove_value("identifierless_auth_state").await;

    let challenge_data = start_passkey_signin(&webauthn, &authn_service, &session)
        .await
        .and_then(|challenge| serde_json::to_string(&challenge).ok());

    let dev_users = authn_service.get_dev_users().await;

    const SIGNIN_JS: &str = include_str!("signin.js");

    let next = query.next.as_deref();

    theme_with_head(
        Some("Sign in"),
        html! {
            script
                src="https://cdn.jsdelivr.net/npm/js-base64@3.7.4/base64.min.js"
                crossorigin="anonymous" {}
            meta name="webauthn_url" content=(webauthn_url);
            @if let Some(challenge_data) = challenge_data {
                script id="challenge-data" type="application/json" {
                    (PreEscaped(challenge_data))
                }
            }
            script {
                (PreEscaped(SIGNIN_JS))
            }
        },
        html! {
            div class="flex min-h-full flex-col justify-center px-6 py-12 lg:px-8" {

                    div class="sm:mx-auto sm:w-full sm:max-w-sm" {
                        img src="/logo.svg" alt="Monkesto" class="mx-auto h-36 w-auto";

                        h2 class="mt-10 text-center text-2xl/9 font-bold tracking-tight text-gray-900 dark:text-white" {
                            "Sign in"
                        }
                    }

                    div class="mt-10 sm:mx-auto sm:w-full sm:max-w-sm" {

                        div class="space-y-6" {
                            div {
                                button
                                onclick="signin(this)"
                                class="flex w-full justify-center rounded-md bg-indigo-600 px-3 py-1.5 text-sm/6 font-semibold text-white shadow-xs hover:bg-indigo-500 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-indigo-600 dark:bg-indigo-500 dark:shadow-none dark:hover:bg-indigo-400 dark:focus-visible:outline-indigo-500" {
                                    "Sign in with Passkey"
                                }
                            }
                        }

                        form id="auth-form" method="POST" action="signin" style="display: none;" {
                            @if let Some(next) = query.next.clone() {
                                input type="hidden" name="next" value=(next);
                            }
                        }

                        p class="mt-6 text-center text-sm/6 text-gray-500 dark:text-gray-400" {
                            "Don't have an account? "
                            @let signup_url = next.map(|n| format!("signup?next={}", n)).unwrap_or_else(|| "signup".to_string());
                            a
                            href=(signup_url)
                            class="font-semibold text-indigo-600 hover:text-indigo-500 dark:text-indigo-400 dark:hover:text-indigo-300" {
                                "Sign up here"
                            }
                        }

                        div class="mt-6" {
                            p id="flash_message" role="status" class="text-center text-sm/6 text-gray-500 dark:text-gray-400" {}
                        }

                        @if *DEV_LOGINS {
                            div class="mt-10 border-t border-gray-200 dark:border-gray-700" {}
                            p style="margin-top: 1rem; margin-bottom: 1rem;" class="text-center text-xs text-gray-400 dark:text-gray-500" {
                                "Dev Login"
                            }
                            div class="space-y-2" {
                                @for user in dev_users {
                                    form method="POST" action="/signin" {
                                        input type="hidden" name="dev_user_id" value=(user.id.to_string());
                                        @if let Some(next) = next {
                                            input type="hidden" name="next" value=(next);
                                        }
                                        button
                                            type="submit"
                                            class="flex w-full justify-center rounded-md bg-gray-100 px-3 py-1.5 text-sm/6 font-medium text-gray-700 hover:bg-gray-200 dark:bg-gray-800 dark:text-gray-300 dark:hover:bg-gray-700" {
                                            (user.email.to_string())
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
        },
    )
}

fn signin_failure(next: &str, message: &str) -> Response {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("next", next)
        .finish();
    let retry_url = format!("/signin?{query}");
    let page = theme_with_head(
        Some("Sign-in failed"),
        html! {},
        html! {
            main class="mx-auto max-w-md space-y-4 px-6 py-12" {
                h1 class="text-2xl font-bold" { "Couldn’t sign in" }
                p { (message) }
                a href=(retry_url) class="inline-block rounded-md bg-indigo-600 px-4 py-2 font-medium text-white" {
                    "Try signing in again"
                }
            }
        },
    );
    (
        StatusCode::UNAUTHORIZED,
        [(header::CACHE_CONTROL, "no-store")],
        page,
    )
        .into_response()
}

async fn passkey_failure(
    wants_json: bool,
    next: &str,
    message: &str,
    webauthn: &Webauthn,
    authn_service: &AuthnService,
    session: &tower_sessions::Session,
) -> Response {
    if !wants_json {
        return signin_failure(next, message);
    }
    let challenge = start_passkey_signin(webauthn, authn_service, session).await;
    (
        StatusCode::UNAUTHORIZED,
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({ "message": message, "challenge": challenge })),
    )
        .into_response()
}

pub async fn signin_post(
    Extension(webauthn): Extension<Arc<Webauthn>>,
    Extension(authn_service): Extension<AuthnService>,
    mut auth_session: AuthSession,
    headers: HeaderMap,
    form: Form<HashMap<String, String>>,
) -> Result<impl IntoResponse, AuthnError> {
    let next = form.get("next").cloned();
    let redirect_to = super::post_auth_destination(next.as_deref());

    if *DEV_LOGINS && let Some(dev_user_id) = form.get("dev_user_id") {
        let user_id = UserId::from_str(dev_user_id).map_err(UserError::from)?;

        let user = authn_service.fetch_user(user_id).await?;

        if !DEV_USERS.clone().contains_key(&user.email) {
            Err(UserError::EmailDoesntExist(user.email.clone()))?;
        }

        auth_session.login(&user).await.map_err(UserError::from)?;

        return Ok(Redirect::to(redirect_to).into_response());
    }

    let credential_json = form
        .get("credential")
        .ok_or(PasskeyError::MissingCredential)?;

    let credential: PublicKeyCredential =
        serde_json::from_str(credential_json).map_err(UserError::from)?;

    let session = &auth_session.session;
    let wants_json = headers
        .get(header::ACCEPT)
        .is_some_and(|value| value == "application/json");
    let failure = |message| {
        passkey_failure(
            wants_json,
            redirect_to,
            message,
            &webauthn,
            &authn_service,
            session,
        )
    };
    let Some(auth_state) = session
        .get::<PasskeyAuthentication>("identifierless_auth_state")
        .await
        .map_err(UserError::from)?
    else {
        return Ok(failure("This sign-in attempt has expired. Try again.").await);
    };

    _ = session.remove_value("identifierless_auth_state").await;

    const PASSKEY_REJECTED: &str = "We couldn’t verify that passkey. Try again with a passkey you’ve registered with Monkesto.";
    let auth_result = match webauthn.finish_passkey_authentication(&credential, &auth_state) {
        Ok(result) => result,
        Err(error) => {
            crate::tracing::warn!(%error, "Passkey sign-in failed");
            return Ok(failure(PASSKEY_REJECTED).await);
        }
    };

    let Some((user_id, _passkey_id)) = authn_service
        .find_user_by_credential(auth_result.cred_id())
        .await?
    else {
        crate::tracing::warn!(error = %UserError::CredentialNotFound, "Passkey sign-in failed");
        return Ok(failure(PASSKEY_REJECTED).await);
    };

    let user = authn_service
        .get_user(&user_id)
        .await?
        .ok_or(UserError::UserDoesntExist(user_id))?;

    auth_session.login(&user).await.map_err(UserError::from)?;

    if wants_json {
        return Ok((
            [(header::CACHE_CONTROL, "no-store")],
            Json(serde_json::json!({ "next": redirect_to })),
        )
            .into_response());
    }
    Ok(Redirect::to(redirect_to).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn failed_signin_offers_a_retry_to_the_original_destination() {
        let response = signin_failure("/expense/", "We couldn’t verify that passkey.");
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let html = std::str::from_utf8(&bytes).unwrap();
        assert!(html.contains("We couldn’t verify that passkey."));
        assert!(html.contains("href=\"/signin?next=%2Fexpense%2F\""));
    }
}
