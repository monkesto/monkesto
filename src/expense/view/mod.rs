use crate::{AppState, authn::AuthSession, organization::OrganizationId};
use axum::{
    Router,
    extract::{Path as RoutePath, Request, State},
    http::{StatusCode, Uri, header},
    middleware::{Next, from_fn, map_response},
    response::{Html, IntoResponse, Redirect, Response},
    routing::get,
};
use std::path::Path;
use tower_http::services::ServeFile;

pub(super) fn router(site_root: &str) -> Router<AppState> {
    Router::new()
        .route("/expense/", get(bootstrap).layer(from_fn(require_session)))
        .route(
            "/expense/client.js",
            axum::routing::get_service(ServeFile::new(
                Path::new(site_root).join("expense/client.js"),
            ))
            .layer(map_response(crate::require_revalidation)),
        )
        .route("/expense/session", get(session_status))
}

pub(super) async fn require_session(
    session: AuthSession,
    request: Request,
    next: Next,
) -> Response {
    if session.user.is_none() {
        return signin_redirect(request.uri());
    }
    next.run(request).await
}

fn signin_redirect(uri: &Uri) -> Response {
    let destination = uri
        .path_and_query()
        .map_or("/expense/", |value| value.as_str());
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("next", destination)
        .finish();
    (
        [(header::CACHE_CONTROL, "private, no-store")],
        Redirect::to(&format!("/signin?{query}")),
    )
        .into_response()
}

async fn session_status(session: AuthSession) -> impl IntoResponse {
    let status = if session.user.is_some() {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::UNAUTHORIZED
    };
    ([(header::CACHE_CONTROL, "private, no-store")], status)
}

pub(super) async fn bootstrap() -> impl IntoResponse {
    (
        [(header::CACHE_CONTROL, "private, no-store")],
        Html(include_str!("bootstrap.html")),
    )
}

pub(super) async fn department(
    session: AuthSession,
    State(state): State<AppState>,
    RoutePath(organization_id): RoutePath<String>,
) -> Result<impl axum::response::IntoResponse, StatusCode> {
    let user = session.user.ok_or(StatusCode::UNAUTHORIZED)?;
    let organization_id: OrganizationId = organization_id
        .parse()
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    super::require_admin(&state, organization_id, user.id).await?;
    Ok(bootstrap().await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_out_navigation_preserves_the_expense_destination() {
        let uri: Uri = "/expense/example/review/?view=all".parse().unwrap();
        let response = signin_redirect(&uri);
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(
            response.headers()[header::LOCATION],
            "/signin?next=%2Fexpense%2Fexample%2Freview%2F%3Fview%3Dall"
        );
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-store"
        );
    }
}
