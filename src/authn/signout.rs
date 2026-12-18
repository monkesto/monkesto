use axum::extract::Form;
use axum::response::IntoResponse;
use axum::response::Redirect;
use maud::Markup;
use maud::html;

use std::collections::HashMap;

use super::AuthSession;
use crate::theme::theme_with_head;

pub async fn signout_get() -> Markup {
    theme_with_head(
        Some("Sign out"),
        html! {},
        html! {
            div class="flex min-h-full flex-col justify-center px-6 py-12 lg:px-8" {
                div class="sm:mx-auto sm:w-full sm:max-w-sm" {
                    img src="/logo.svg" alt="Monkesto" class="mx-auto h-36 w-auto";

                    h2 class="mt-10 text-center text-2xl/9 font-bold tracking-tight text-gray-900 dark:text-white" {
                        "Sign out"
                    }

                    p class="mt-4 text-center text-sm text-gray-600 dark:text-gray-400" {
                        "Are you sure you want to sign out?"
                    }

                }

                div class="mt-10 sm:mx-auto sm:w-full sm:max-w-sm" {
                    div class="space-y-4" {
                        form method="POST" action="signout" {
                            button
                            type="submit"
                            class="flex w-full justify-center rounded-md bg-red-600 px-3 py-1.5 text-sm/6 font-semibold text-white shadow-xs hover:bg-red-500 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-red-600 dark:bg-red-500 dark:shadow-none dark:hover:bg-red-400 dark:focus-visible:outline-red-500" {
                                "Yes, sign out"
                            }
                        }

                        a
                        href="passkey"
                        class="flex w-full justify-center rounded-md bg-gray-600 px-3 py-1.5 text-sm/6 font-semibold text-white shadow-xs hover:bg-gray-500 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-gray-600 dark:bg-gray-500 dark:shadow-none dark:hover:bg-gray-400 dark:focus-visible:outline-gray-500" {
                            "Cancel"
                        }
                    }
                }
            }
        },
    )
}

pub async fn signout_post(
    mut auth_session: AuthSession,
    _form: Form<HashMap<String, String>>,
) -> Result<impl IntoResponse, axum::http::StatusCode> {
    auth_session.logout().await.map_err(|error| {
        crate::tracing::error!(%error, "failed to sign out");
        axum::http::StatusCode::INTERNAL_SERVER_ERROR
    })?;

    // Clear any other auth-related session data
    let session = &auth_session.session;
    _ = session.remove_value("identifierless_auth_state").await;
    _ = session.remove_value("reg_state").await;

    Ok(Redirect::to("/signin"))
}
