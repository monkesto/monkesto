use axum::{Router, response::Html, routing::get};
use std::path::Path;
use tower_http::services::ServeFile;

pub(super) fn router<S: Clone + Send + Sync + 'static>(site_root: &str) -> Router<S> {
    let assets = Path::new(site_root).join("expense");
    Router::new()
        .route("/expense/", get(bootstrap))
        .route_service(
            "/expense/worker.js",
            ServeFile::new(assets.join("worker.js")),
        )
        .route_service(
            "/expense/client.js",
            ServeFile::new(assets.join("client.js")),
        )
}

async fn bootstrap() -> Html<&'static str> {
    Html(include_str!("bootstrap.html"))
}

#[cfg(test)]
mod tests {
    use super::router;
    use axum_test::TestServer;
    use std::collections::BTreeMap;

    #[tokio::test]
    async fn serves_the_bootstrap_for_each_remix_route() -> Result<(), serde_json::Error> {
        let routes: BTreeMap<String, String> = serde_json::from_str(include_str!("routes.json"))?;
        assert!(!routes.is_empty(), "expected at least one Remix route");
        let server = TestServer::builder()
            .mock_transport()
            .build(router::<()>("target/site"));

        for path in routes.values() {
            server
                .get(path)
                .await
                .assert_status_ok()
                .assert_text(include_str!("bootstrap.html"));
        }
        Ok(())
    }
}
