use crate::{AppState, authn::AuthSession, organization::OrganizationId};
use axum::{Router, middleware::map_response, response::Html, routing::get};
use axum::{
    extract::{Path as RoutePath, State},
    http::{StatusCode, header},
};
use std::path::Path;
use tower_http::services::ServeFile;

pub(super) fn router<S: Clone + Send + Sync + 'static>(site_root: &str) -> Router<S> {
    Router::new()
        .route("/expense/", get(bootstrap))
        .route("/expense/{organization_id}/", get(bootstrap))
        .route_service(
            "/expense/client.js",
            ServeFile::new(Path::new(site_root).join("expense/client.js")),
        )
        .route_layer(map_response(crate::require_revalidation))
}

async fn bootstrap() -> Html<&'static str> {
    Html(include_str!("bootstrap.html"))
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
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        bootstrap().await,
    ))
}

#[cfg(test)]
mod tests {
    use super::router;
    use axum_test::TestServer;

    #[tokio::test]
    async fn serves_the_expense_shell() {
        let server = TestServer::builder()
            .mock_transport()
            .build(router::<()>("target/site"));

        server
            .get("/expense/")
            .await
            .assert_status_ok()
            .assert_header("cache-control", "no-cache")
            .assert_text(include_str!("bootstrap.html"));
    }
}
