use super::{AuthSession, AuthnService, PasskeyId, UserId};
use crate::AppState;
use crate::authn::error::{AuthnError, UserError};
use crate::authn::passkey::PasskeyError;
use crate::authn::passkey::corepasskey::CorePasskey;
use crate::authority::{Actor, Authority};
use crate::email::Email;
use crate::organization::invitation::{InvitationKind, verify_direct_invite};
use crate::organization::{InviteId, OrganizationId};
use crate::theme::theme_with_head;
use crate::time::{DefaultTimeProvider, TimeProvider};
use axum::extract::Form;
use axum::extract::Query;
use axum::extract::{Extension, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use maud::Markup;
use maud::PreEscaped;
use maud::html;
use serde::Deserialize;
use std::str::FromStr;
use std::sync::Arc;
use webauthn_rs::prelude::PasskeyRegistration;
use webauthn_rs::prelude::RegisterPublicKeyCredential;
use webauthn_rs::prelude::Uuid;
use webauthn_rs::prelude::Webauthn;
use webauthn_rs_proto::AuthenticatorSelectionCriteria;
use webauthn_rs_proto::ResidentKeyRequirement;

#[derive(Deserialize)]
pub struct SignupQuery {
    next: Option<String>,
}

pub async fn signup_get(
    Extension(authn_service): Extension<AuthnService>,
    Extension(webauthn_url): Extension<String>,
    query: Query<SignupQuery>,
) -> Markup {
    let next_action = if authn_service.email_service.verification_required() {
        "signup/verify"
    } else {
        "signup"
    };

    theme_with_head(
        Some("Sign up"),
        html! {
            meta name="webauthn_url" content=(webauthn_url);
        },
        html! {
            div class="flex min-h-full flex-col justify-center px-6 py-12 lg:px-8" {
                    div class="sm:mx-auto sm:w-full sm:max-w-sm" {
                        img src="/logo.svg" alt="Monkesto" class="mx-auto h-36 w-auto";
                        h2 class="mt-10 text-center text-2xl/9 font-bold tracking-tight text-gray-900 dark:text-white" {
                            "Sign up"
                        }
                    }

                    div class="mt-10 sm:mx-auto sm:w-full sm:max-w-sm" {
                        form method="POST" action=(next_action) class="space-y-6" {
                            div {
                                label
                                for="email"
                                class="block text-sm/6 font-medium text-gray-900 dark:text-gray-100" {
                                    "Email"
                                }
                                div class="mt-2" {
                                    input
                                    id="email"
                                    name="email"
                                    type="email"
                                    required
                                    class="block w-full rounded-md bg-white px-3 py-1.5 text-base text-gray-900 outline-1 -outline-offset-1 outline-gray-300 placeholder:text-gray-400 focus:outline-2 focus:-outline-offset-2 focus:outline-indigo-600 sm:text-sm/6 dark:bg-white/5 dark:text-white dark:outline-white/10 dark:placeholder:text-gray-500 dark:focus:outline-indigo-500";
                                }
                            }

                            @if let Some(ref next) = query.next {
                                input type="hidden" name="next" value=(next);
                            }

                            div {
                                button
                                type="submit"
                                class="flex w-full justify-center rounded-md bg-indigo-600 px-3 py-1.5 text-sm/6 font-semibold text-white shadow-xs hover:bg-indigo-500 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-indigo-600 dark:bg-indigo-500 dark:shadow-none dark:hover:bg-indigo-400 dark:focus-visible:outline-indigo-500" {
                                    "Continue"
                                }
                            }
                        }

                        p class="mt-6 text-center text-sm/6 text-gray-500 dark:text-gray-400" {
                            "Already have an account? "
                            @let signin_url = query.next.as_ref().map(|n| format!("signin?next={}", n)).unwrap_or_else(|| "signin".to_string());
                            a
                            href=(signin_url)
                            class="font-semibold text-indigo-600 hover:text-indigo-500 dark:text-indigo-400 dark:hover:text-indigo-300" {
                                "Sign in here"
                            }
                        }
                    }
                }
        },
    )
}

#[derive(Deserialize)]
pub struct SignupEmailVerificationQuery {
    email: String,
    next: Option<String>,
}

pub async fn signup_email_verification_get(
    Extension(authn_service): Extension<AuthnService>,
    Extension(webauthn_url): Extension<String>,
    Query(query): Query<SignupEmailVerificationQuery>,
) -> impl IntoResponse {
    if !authn_service.email_service.verification_required() {
        return Redirect::to("/signup").into_response();
    }

    theme_with_head(
        Some("Sign up"),
        html! {
            meta name="webauthn_url" content=(webauthn_url);
        },
        html! {
            div class="flex min-h-full flex-col justify-center px-6 py-12 lg:px-8" {
                    div class="sm:mx-auto sm:w-full sm:max-w-sm" {
                        img src="/logo.svg" alt="Monkesto" class="mx-auto h-36 w-auto";
                        h2 class="mt-10 text-center text-2xl/9 font-bold tracking-tight text-gray-900 dark:text-white" {
                            "Verify Email"
                        }
                    }

                    div class="mt-10 sm:mx-auto sm:w-full sm:max-w-sm" {
                        p {
                            "We sent a 6-digit verification code to " (query.email)". Please enter it below."
                        }

                        br;

                        form method="POST" action="/signup" class="space-y-6" {
                            div {
                                label
                                for="verification_code"
                                class="block text-sm/6 font-medium text-gray-900 dark:text-gray-100" {
                                    "Verification Code"
                                }
                                div class="mt-2" {
                                    input
                                    id="verification_code"
                                    name="verification_code"
                                    required
                                    class="block w-full rounded-md bg-white px-3 py-1.5 text-base text-gray-900 outline-1 -outline-offset-1 outline-gray-300 placeholder:text-gray-400 focus:outline-2 focus:-outline-offset-2 focus:outline-indigo-600 sm:text-sm/6 dark:bg-white/5 dark:text-white dark:outline-white/10 dark:placeholder:text-gray-500 dark:focus:outline-indigo-500";
                                }
                            }

                             input
                                id="email"
                                name="email"
                                type="hidden"
                                value=(query.email);
                            @if let Some(next) = &query.next {
                                input type="hidden" name="next" value=(next);
                            }

                            div {
                                button
                                type="submit"
                                class="flex w-full justify-center rounded-md bg-indigo-600 px-3 py-1.5 text-sm/6 font-semibold text-white shadow-xs hover:bg-indigo-500 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-indigo-600 dark:bg-indigo-500 dark:shadow-none dark:hover:bg-indigo-400 dark:focus-visible:outline-indigo-500" {
                                    "Continue"
                                }
                            }
                        }
                    }
                }
        },
    ).into_response()
}

#[derive(Deserialize)]
pub struct EmailVerificationForm {
    email: Email,
    next: Option<String>,
}

fn verification_path(email: &Email, next: Option<&str>) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.append_pair("email", email.as_ref());
    if let Some(next) = next.filter(|path| super::local_return_path(path)) {
        query.append_pair("next", next);
    }
    format!("/signup/verify?{}", query.finish())
}

pub async fn signup_email_verification_post(
    Extension(authn_service): Extension<AuthnService>,
    Form(form): Form<EmailVerificationForm>,
) -> Result<Redirect, UserError> {
    if authn_service.email_service.verification_required() {
        authn_service
            .send_user_verification_code(&form.email, &authn_service.email_service)
            .await?;
        return Ok(Redirect::to(&verification_path(
            &form.email,
            form.next.as_deref(),
        )));
    }

    Ok(Redirect::to("/signup"))
}

#[derive(Deserialize)]
pub struct SignupForm {
    email: Option<Email>,
    next: Option<String>,
    credential: Option<String>,
    verification_code: Option<String>,
    org_id: Option<String>,
    invite_id: Option<String>,
    invite_sig: Option<String>,
    invite_expires_at: Option<i64>,
}

pub async fn signup_post(
    Extension(webauthn): Extension<Arc<Webauthn>>,
    State(state): State<AppState>,
    Extension(webauthn_url): Extension<String>,
    mut auth_session: AuthSession,
    Form(form): Form<SignupForm>,
) -> Result<Response, AuthnError> {
    let authn_service = state.authn_service;

    if let Some(credential_json) = form.credential {
        // handle credential submission

        let credential: RegisterPublicKeyCredential =
            serde_json::from_str(credential_json.as_str()).map_err(PasskeyError::Json)?;

        // Get registration state from session
        let session = &auth_session.session;
        let (email, user_id, webauthn_uuid, reg_state, stored_next) = session
            .get::<(String, UserId, Uuid, PasskeyRegistration, Option<String>)>("reg_state")
            .await
            .map_err(UserError::from)?
            .ok_or(UserError::SessionNotFound)?;

        let next = form.next.or(stored_next);

        // Verify the registration
        let passkey = webauthn
            .finish_passkey_registration(&credential, &reg_state)
            .map_err(PasskeyError::from)?;
        _ = session.remove_value("reg_state").await;

        let passkey_id = PasskeyId::new();

        let email_validated = Email::try_new(&email).map_err(UserError::from)?;

        authn_service
            .create_user(
                user_id,
                email_validated.clone(),
                webauthn_uuid,
                Authority::Direct(Actor::Anonymous),
                DefaultTimeProvider.get_time(),
            )
            .await?;

        let passkey_event_id = authn_service
            .create_passkey(
                passkey_id,
                user_id,
                CorePasskey(passkey),
                Authority::Direct(Actor::User(user_id)),
                DefaultTimeProvider.get_time(),
            )
            .await?;

        // The next request loads the account and its credentials from the projection.
        authn_service.wait_for(passkey_event_id).await;

        // Log in the newly registered user via axum_login
        let user = super::user::UserState {
            id: user_id,
            webauthn_uuid,
            email: email_validated,
        };
        auth_session.login(&user).await.map_err(UserError::from)?;

        let redirect_to = if let Some(org_id) = form.org_id
            && let Some(invite_id) = form.invite_id
            && let Some(invite_sig) = form.invite_sig
            && let Some(invite_expires_at) = form.invite_expires_at
        {
            format!(
                "/acceptorginvite?org_id={org_id}&invite_id={invite_id}&sig={invite_sig}&expires_at={invite_expires_at}",
            )
        } else {
            super::post_auth_destination(next.as_deref()).to_owned()
        };
        Ok(Redirect::to(&redirect_to).into_response())
    } else if let Some(email) = &form.email {
        if authn_service.email_service.verification_required() {
            // a valid org/invite id combo means that the recipient has access to their email
            if let Some(org_id) = &form.org_id
                && let Some(invite_id) = &form.invite_id
                && let Some(invite_sig) = &form.invite_sig
                && let Some(invite_expires_at) = &form.invite_expires_at
            {
                let org_id = OrganizationId::from_str(org_id)?;
                let invite_id = InviteId::from_str(invite_id)?;

                verify_direct_invite(
                    &state.hmac_key,
                    org_id,
                    invite_id,
                    invite_sig,
                    *invite_expires_at,
                )?;

                if let Ok(InvitationKind::Email(invite_email)) = state
                    .organization_service
                    .get_invite(org_id, invite_id)
                    .await
                    .map(|i| i.invitation_kind)
                    && email == &invite_email
                {
                    // invite is valid and matches the expected email
                } else {
                    return Err(AuthnError::InviteReference);
                }
            } else {
                let verification_code: i32 = form
                    .verification_code
                    .ok_or(UserError::MissingVerificationCode)?
                    .parse()
                    .map_err(|_| UserError::InvalidVerificationCode)?;

                if !authn_service
                    .verify_user_code(verification_code, email)
                    .await?
                {
                    Err(UserError::InvalidVerificationCode)?
                }
            }
        }

        // handle email submission
        let exclude_credentials = None;

        let user_id = UserId::new();

        let webauthn_uuid = Uuid::new_v4();

        // Clear any previous registration state
        let session = &auth_session.session;
        _ = session.remove_value("reg_state").await;

        // Start passkey registration
        let (mut ccr, reg_state) = webauthn
            .start_passkey_registration(
                webauthn_uuid,
                email.as_ref(),
                email.as_ref(),
                exclude_credentials,
            )
            .map_err(PasskeyError::from)?;
        ccr.public_key.authenticator_selection = Some(AuthenticatorSelectionCriteria {
            authenticator_attachment: None,
            resident_key: Some(ResidentKeyRequirement::Required),
            require_resident_key: true,
            user_verification: webauthn_rs_proto::UserVerificationPolicy::Required,
        });

        // Store registration state in session (including next for the credential submission step)
        session
            .insert(
                "reg_state",
                (
                    email.as_ref(),
                    user_id,
                    webauthn_uuid,
                    reg_state,
                    &form.next,
                ),
            )
            .await
            .map_err(UserError::from)?;

        let challenge_json = serde_json::to_string(&ccr).map_err(UserError::from)?;

        const SIGNUP_JS: &str = include_str!("signup.js");

        Ok(theme_with_head(
                Some("Create Passkey"),
                html! {
                script
                    src="https://cdn.jsdelivr.net/npm/js-base64@3.7.4/base64.min.js"
                    crossorigin="anonymous" {}
                meta name="webauthn_url" content=(webauthn_url);
                script id="challenge-data" type="application/json" {
                    (PreEscaped(challenge_json))
                }
                script {
                       (PreEscaped(SIGNUP_JS))
                }
            },
                html! {
            div class="flex min-h-full flex-col justify-center px-6 py-12 lg:px-8" {
                div class="sm:mx-auto sm:w-full sm:max-w-sm" {
                    img src="/logo.svg" alt="Monkesto" class="mx-auto h-36 w-auto";
                    h2 class="mt-10 text-center text-2xl/9 font-bold tracking-tight text-gray-900 dark:text-white" {
                        "Create Your Passkey"
                    }
                    p class="mt-2 text-center text-sm/6 text-gray-600 dark:text-gray-400" {
                        "Email: " strong { (email) }
                    }
                }

                div class="mt-10 sm:mx-auto sm:w-full sm:max-w-sm" {
                    // Hidden form for credential submission
                    form id="registration-form" method="POST" action="signup" style="display: none;" {
                        input type="hidden" name="email" value=(email);
                        @if let Some(org_id) = form.org_id && let Some (invite_id) = form.invite_id && let Some(invite_sig) = form.invite_sig && let Some(invite_expires_at) = form.invite_expires_at {
                            input name="org_id" type="hidden" value=(org_id);
                            input name="invite_id" type="hidden" value=(invite_id.as_str());
                            input name="invite_sig" type="hidden" value=(invite_sig.as_str());
                            input name="invite_expires_at" type="hidden" value=(invite_expires_at);
                        }

                        input type="hidden" id="credential-field" name="credential" value="";
                        @if let Some(next) = form.next {
                            input type="hidden" name="next" value=(next);
                        }
                    }

                    div class="text-center" {
                        p id="status_message" class="text-lg text-gray-900 dark:text-white" {
                            "Please follow your device's prompts to create your passkey"
                        }

                        div class="mt-6" {
                            p id="flash_message" class="text-center text-sm/6 text-red-500" {}
                        }
                    }
                }
            }
        }).into_response())
    } else {
        Ok(StatusCode::BAD_REQUEST.into_response())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn email_verification_preserves_a_local_return_destination() {
        let email = Email::try_new("member@example.org").expect("valid email");
        let next = "/join/continue/example";
        let uri = verification_path(&email, Some(next))
            .parse()
            .expect("valid URI");
        let Query(query) = Query::<SignupEmailVerificationQuery>::try_from_uri(&uri)
            .expect("verification query parses");
        assert_eq!(query.email, email.as_ref());
        assert_eq!(query.next.as_deref(), Some(next));

        let uri = verification_path(&email, Some("//outside.example/"))
            .parse()
            .expect("valid URI");
        let Query(query) = Query::<SignupEmailVerificationQuery>::try_from_uri(&uri)
            .expect("verification query parses");
        assert!(query.next.is_none());
    }
}
