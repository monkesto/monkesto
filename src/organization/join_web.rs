use super::OrganizationError;
use super::join_code::JoinCodeId;
use crate::authn::{AuthSession, UserId, get_user, post_auth_destination};
use crate::id::Ident;
use crate::theme::theme_with_head;
use crate::time::{DefaultTimeProvider, TimeProvider};
use crate::{AppState, organization_continuation};
use axum::extract::{Form, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::map_response;
use axum::response::{IntoResponse, Redirect, Response};
use axum::{
    Json, Router,
    routing::{get, post},
};
use chrono::Utc;
use maud::html;
use serde::{Deserialize, Serialize};
use tower_sessions::Session;
use url::form_urlencoded;

const JOIN_CSRF: &str = "organization_join_csrf";
const JOIN_INTENT: &str = "organization_join_intent";
const BUTTON: &str = "rounded-md bg-indigo-600 px-4 py-2 text-white";

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route("/join/{code}", get(landing).post(start))
        .route("/join/continue/{nonce}", get(resume).post(complete))
        .route("/organization/join-codes/issue", post(issue))
        .route("/organization/join-codes/revoke", post(revoke))
        .layer(map_response(|mut response: Response| async move {
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, no-store"),
            );
            response.headers_mut().insert(
                header::REFERRER_POLICY,
                HeaderValue::from_static("no-referrer"),
            );
            response
        }))
}

fn with_next(path: &str, next: &str) -> String {
    let query = form_urlencoded::Serializer::new(String::new())
        .append_pair("next", next)
        .finish();
    format!("{path}?{query}")
}

struct JoinWebError(Box<Response>);

impl IntoResponse for JoinWebError {
    fn into_response(self) -> Response {
        *self.0
    }
}

fn web_error(error: impl IntoResponse) -> JoinWebError {
    JoinWebError(Box::new(error.into_response()))
}

fn session_error(error: tower_sessions::session::Error) -> JoinWebError {
    crate::tracing::error!(%error, "organization join session failed");
    web_error(StatusCode::INTERNAL_SERVER_ERROR)
}

async fn csrf(session: &Session) -> Result<String, JoinWebError> {
    if let Some(value) = session.get(JOIN_CSRF).await.map_err(session_error)? {
        return Ok(value);
    }
    let token = Ident::new16().to_string();
    session
        .insert(JOIN_CSRF, &token)
        .await
        .map_err(session_error)?;
    Ok(token)
}

#[derive(Deserialize)]
struct JoinQuery {
    next: Option<String>,
}

async fn landing(
    State(state): State<AppState>,
    auth: AuthSession,
    Path(code): Path<String>,
    Query(query): Query<JoinQuery>,
) -> Result<Response, JoinWebError> {
    let id = JoinCodeId::parse(&code).map_err(web_error)?;
    let organization_id = state
        .organization_service
        .resolve_join_code(id)
        .await
        .map_err(web_error)?;
    let next = organization_continuation(organization_id, query.next.as_deref());
    let organization = state
        .organization_service
        .get_organization(organization_id)
        .await
        .map_err(|error| match error {
            OrganizationError::OrganizationNotFound(_) => {
                web_error(OrganizationError::JoinCodeUnavailable)
            }
            error => web_error(error),
        })?;
    if let Some(user) = &auth.user
        && state
            .organization_service
            .membership(organization_id, user.id)
            .await
            .map_err(web_error)?
            .is_some()
    {
        return Ok(Redirect::to(post_auth_destination(next)).into_response());
    }

    let csrf = csrf(&auth.session).await?;
    let title = format!("Request to join {}", organization.name);
    Ok(theme_with_head(Some(&title), html! {}, html! {
        main class="mx-auto max-w-md space-y-5 px-4 py-12" {
            h1 class="text-2xl font-semibold" { (title) }
            form method="post" action=(format!("/join/{code}")) class="flex flex-wrap gap-3 items-center" {
                input type="hidden" name="csrf" value=(csrf);
                @if let Some(next) = next {
                    input type="hidden" name="next" value=(next);
                }
                @if let Some(user) = &auth.user {
                    p class="w-full text-sm" { "Signed in as " (user.email) }
                    button type="submit" class=(BUTTON) name="action" value="join" { "Request membership and continue" }
                } @else {
                    p class="w-full text-sm" { "Sign in or create an account to request membership and continue." }
                    button type="submit" class=(BUTTON) name="action" value="signin" { "Sign in" }
                    button type="submit" class="rounded-md border px-4 py-2" name="action" value="signup" { "Create an account" }
                }
            }
        }
    }).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum JoinAction {
    Join,
    Signin,
    Signup,
}

#[derive(Deserialize)]
struct StartForm {
    csrf: String,
    next: Option<String>,
    action: JoinAction,
}

#[derive(Deserialize, Serialize)]
struct JoinIntent {
    nonce: String,
    join_code_id: JoinCodeId,
    next: Option<String>,
    expires_at: i64,
}

async fn start(
    State(state): State<AppState>,
    auth: AuthSession,
    Path(code): Path<String>,
    Form(form): Form<StartForm>,
) -> Result<Redirect, JoinWebError> {
    check_csrf(&auth.session, &form.csrf).await?;

    let join_code_id = JoinCodeId::parse(&code).map_err(web_error)?;
    if let Some(user) = &auth.user {
        return request_membership(
            &state,
            &auth.session,
            user.id,
            join_code_id,
            form.next.as_deref(),
        )
        .await;
    }

    let organization_id = state
        .organization_service
        .resolve_join_code(join_code_id)
        .await
        .map_err(web_error)?;
    let next = organization_continuation(organization_id, form.next.as_deref());
    let auth_path = match form.action {
        JoinAction::Signup => "/signup",
        JoinAction::Signin | JoinAction::Join => "/signin",
    };
    let intent = JoinIntent {
        nonce: Ident::new16().to_string(),
        join_code_id,
        next: next.map(str::to_owned),
        expires_at: (Utc::now() + chrono::Duration::hours(1)).timestamp(),
    };
    let resume_path = format!("/join/continue/{}", intent.nonce);
    auth.session
        .insert(JOIN_INTENT, &intent)
        .await
        .map_err(session_error)?;
    Ok(Redirect::to(&with_next(auth_path, &resume_path)))
}

async fn load_intent(auth: &AuthSession, nonce: &str) -> Result<JoinIntent, JoinWebError> {
    let Some(intent) = auth
        .session
        .get::<JoinIntent>(JOIN_INTENT)
        .await
        .map_err(session_error)?
        .filter(|intent| intent.nonce == nonce && intent.expires_at > Utc::now().timestamp())
    else {
        return Err(web_error((
            StatusCode::GONE,
            "This join session ended. Open your original join link to try again.",
        )));
    };
    Ok(intent)
}

async fn resume(
    State(state): State<AppState>,
    auth: AuthSession,
    Path(nonce): Path<String>,
) -> Result<Response, JoinWebError> {
    let intent = load_intent(&auth, &nonce).await?;
    let resume_path = format!("/join/continue/{nonce}");
    let Some(user) = &auth.user else {
        return Ok(Redirect::to(&with_next("/signin", &resume_path)).into_response());
    };
    let organization_id = state
        .organization_service
        .resolve_join_code(intent.join_code_id)
        .await
        .map_err(web_error)?;
    if state
        .organization_service
        .membership(organization_id, user.id)
        .await
        .map_err(web_error)?
        .is_some()
    {
        return Ok(
            Redirect::to(post_auth_destination(organization_continuation(
                organization_id,
                intent.next.as_deref(),
            )))
            .into_response(),
        );
    }
    let csrf = csrf(&auth.session).await?;
    // The original form authorized the request. Returning from sign-in stays read-only.
    Ok(theme_with_head(
        Some("Requesting membership"),
        html! {},
        html! {
            main class="mx-auto max-w-md px-4 py-12" {
                form id="complete-join" method="post" action=(resume_path) {
                    input type="hidden" name="csrf" value=(csrf);
                    button type="submit" class=(BUTTON) { "Continue" }
                }
            }
            script { "document.getElementById('complete-join').requestSubmit();" }
        },
    )
    .into_response())
}

#[derive(Deserialize)]
struct CompleteForm {
    csrf: String,
}

async fn complete(
    State(state): State<AppState>,
    auth: AuthSession,
    Path(nonce): Path<String>,
    Form(form): Form<CompleteForm>,
) -> Result<Redirect, JoinWebError> {
    check_csrf(&auth.session, &form.csrf).await?;
    let intent = load_intent(&auth, &nonce).await?;
    let user = auth
        .user
        .as_ref()
        .ok_or_else(|| web_error(StatusCode::UNAUTHORIZED))?;
    request_membership(
        &state,
        &auth.session,
        user.id,
        intent.join_code_id,
        intent.next.as_deref(),
    )
    .await
}

async fn request_membership(
    state: &AppState,
    session: &Session,
    user_id: UserId,
    join_code_id: JoinCodeId,
    next: Option<&str>,
) -> Result<Redirect, JoinWebError> {
    let organization_id = state
        .organization_service
        .join_with_code(join_code_id, user_id, DefaultTimeProvider.get_time())
        .await
        .map_err(web_error)?;
    session
        .remove_value(JOIN_INTENT)
        .await
        .map_err(session_error)?;
    Ok(Redirect::to(post_auth_destination(
        organization_continuation(organization_id, next),
    )))
}

async fn check_csrf(session: &Session, token: &str) -> Result<(), JoinWebError> {
    if session
        .get::<String>(JOIN_CSRF)
        .await
        .map_err(session_error)?
        .as_deref()
        != Some(token)
    {
        return Err(web_error(StatusCode::FORBIDDEN));
    }
    Ok(())
}

#[derive(Deserialize)]
struct IssueForm {
    organization_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct IssuedLink {
    path: String,
    join_code_id: String,
}

async fn issue(
    State(state): State<AppState>,
    headers: HeaderMap,
    auth: AuthSession,
    Form(form): Form<IssueForm>,
) -> Result<Json<IssuedLink>, JoinWebError> {
    require_admin_form(&headers)?;
    let user = get_user(auth).map_err(web_error)?;
    let organization_id = form
        .organization_id
        .parse()
        .map_err(|_| web_error(StatusCode::BAD_REQUEST))?;
    let issued = state
        .organization_service
        .issue_join_code(organization_id, user.id, DefaultTimeProvider.get_time())
        .await
        .map_err(web_error)?;
    Ok(Json(IssuedLink {
        path: format!("/join/{issued}"),
        join_code_id: issued.to_string(),
    }))
}

#[derive(Deserialize)]
struct RevokeForm {
    organization_id: String,
    join_code_id: String,
}

async fn revoke(
    State(state): State<AppState>,
    headers: HeaderMap,
    auth: AuthSession,
    Form(form): Form<RevokeForm>,
) -> Result<StatusCode, JoinWebError> {
    require_admin_form(&headers)?;
    let user = get_user(auth).map_err(web_error)?;
    let organization_id = form
        .organization_id
        .parse()
        .map_err(|_| web_error(StatusCode::BAD_REQUEST))?;
    let id =
        JoinCodeId::parse(&form.join_code_id).map_err(|_| web_error(StatusCode::BAD_REQUEST))?;
    state
        .organization_service
        .revoke_join_code(organization_id, id, user.id, DefaultTimeProvider.get_time())
        .await
        .map_err(web_error)?;
    Ok(StatusCode::OK)
}

fn require_admin_form(headers: &HeaderMap) -> Result<(), JoinWebError> {
    // The admin page sends a header that a cross-origin form cannot supply.
    if headers.get("x-monkesto-request") == Some(&HeaderValue::from_static("1")) {
        Ok(())
    } else {
        Err(web_error(StatusCode::FORBIDDEN))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::organization::OrganizationId;

    #[test]
    fn continuation_stays_in_the_target_organization() {
        let target = OrganizationId::new();
        let other = OrganizationId::new();
        let expense = format!("/expense/{target}/");
        let home = format!("/organization/{target}");
        assert_eq!(
            organization_continuation(target, Some(&expense)),
            Some(expense.as_str())
        );
        assert_eq!(
            organization_continuation(target, Some(&home)),
            Some(home.as_str())
        );
        for next in [
            None,
            Some("https://outside.example/"),
            Some("//outside.example/"),
            Some(&format!("/expense/{other}/")),
        ] {
            assert_eq!(
                post_auth_destination(organization_continuation(target, next)),
                post_auth_destination(None)
            );
        }
    }
}
