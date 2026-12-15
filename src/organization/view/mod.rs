use axum::{Router, middleware::map_response, response::Html, routing::get};
use std::path::Path;
use tower_http::services::ServeFile;

pub(super) fn router<S: Clone + Send + Sync + 'static>(site_root: &str) -> Router<S> {
    Router::new()
        .route("/organization/", get(bootstrap))
        .route("/organization/{organization_id}", get(bootstrap))
        .route_service(
            "/organization/client.js",
            ServeFile::new(Path::new(site_root).join("organization/client.js")),
        )
        .route_layer(map_response(crate::require_revalidation))
}
async fn bootstrap() -> Html<&'static str> {
    Html(include_str!("bootstrap.html"))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn serves_shell_for_entry_and_organization_links() {
        let server = axum_test::TestServer::builder()
            .mock_transport()
            .build(super::router::<()>("target/site"));
        for path in ["/organization/", "/organization/example"] {
            server
                .get(path)
                .await
                .assert_status_ok()
                .assert_header("cache-control", "no-cache")
                .assert_text(include_str!("bootstrap.html"));
        }
    }
}
