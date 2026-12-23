use super::user::DEV_USERS;
use super::{AuthSession, AuthnService, UserId};
use crate::authn::error::{AuthnError, UserError};
use crate::authn::passkey::PasskeyError;
use crate::theme::theme_with_head;
use axum::extract::Extension;
use axum::extract::Form;
use axum::extract::Query;
use axum::http::{StatusCode, header};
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
use webauthn_rs::prelude::Webauthn;

#[derive(Deserialize)]
pub struct SigninQuery {
    next: Option<String>,
}
static DEV_LOGINS: LazyLock<bool> =
    LazyLock::new(|| env::var("DEV_LOGINS").is_ok_and(|val| val.to_lowercase() == "true"));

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

    let challenge_data = if let Ok(wrapped_credentials) = authn_service.get_all_credentials().await
    {
        let all_credentials: Vec<webauthn_rs::prelude::Passkey> =
            wrapped_credentials.into_iter().map(|cred| cred.0).collect();

        match webauthn.start_passkey_authentication(all_credentials.as_slice()) {
            Ok((mut rcr, auth_state)) => {
                // clearing the allow credentials allows for identifier-less login
                rcr.public_key.allow_credentials.clear();
                match session
                    .insert("identifierless_auth_state", auth_state)
                    .await
                {
                    Ok(_) => serde_json::to_string(&rcr).ok(),
                    Err(_) => None,
                }
            }
            Err(_) => None,
        }
    } else {
        None
    };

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
                                onclick="signin()"
                                class="flex w-full justify-center rounded-md bg-indigo-600 px-3 py-1.5 text-sm/6 font-semibold text-white shadow-xs hover:bg-indigo-500 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-indigo-600 dark:bg-indigo-500 dark:shadow-none dark:hover:bg-indigo-400 dark:focus-visible:outline-indigo-500" {
                                    "Sign in with Passkey"
                                }
                            }
                        }

                        // Hidden form for credential submission
                        form id="auth-form" method="POST" action="signin" style="display: none;" {
                            input type="hidden" id="credential-field" name="credential" value="";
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
                            p id="flash_message" class="text-center text-sm/6 text-gray-500 dark:text-gray-400" {}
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

pub async fn signin_post(
    Extension(webauthn): Extension<Arc<Webauthn>>,
    Extension(authn_service): Extension<AuthnService>,
    mut auth_session: AuthSession,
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
    let Some(auth_state) = session
        .get::<PasskeyAuthentication>("identifierless_auth_state")
        .await
        .map_err(UserError::from)?
    else {
        return Ok(signin_failure(
            redirect_to,
            "This sign-in attempt has expired.",
        ));
    };

    _ = session.remove_value("identifierless_auth_state").await;

    const PASSKEY_REJECTED: &str = "We couldn’t verify that passkey. Try again with a passkey you’ve registered with Monkesto.";
    let auth_result = match webauthn.finish_passkey_authentication(&credential, &auth_state) {
        Ok(result) => result,
        Err(error) => {
            crate::tracing::warn!(%error, "Passkey sign-in failed");
            return Ok(signin_failure(redirect_to, PASSKEY_REJECTED));
        }
    };

    let Some((user_id, _passkey_id)) = authn_service
        .find_user_by_credential(auth_result.cred_id())
        .await?
    else {
        crate::tracing::warn!(error = %UserError::CredentialNotFound, "Passkey sign-in failed");
        return Ok(signin_failure(redirect_to, PASSKEY_REJECTED));
    };

    let user = authn_service
        .get_user(&user_id)
        .await?
        .ok_or(UserError::UserDoesntExist(user_id))?;

    auth_session.login(&user).await.map_err(UserError::from)?;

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
