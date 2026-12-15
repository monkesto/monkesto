mod commands;
pub mod event;
mod feed;
pub mod store;
mod view;

use crate::AppState;
use axum::{Router, routing::post};
use tokio_util::sync::CancellationToken;

pub(crate) fn router(shutdown: CancellationToken, site_root: &str) -> Router<AppState> {
    feed::router(shutdown)
        .route(
            "/expense/{organization_id}/mileage",
            post(commands::record_mileage_post),
        )
        .merge(view::router(site_root))
}

/// Global administration does not confer membership in an organization's apps.
async fn require_membership(
    state: &AppState,
    organization_id: crate::organization::OrganizationId,
    user_id: crate::authn::UserId,
) -> Result<crate::organization::MembershipRole, axum::http::StatusCode> {
    state
        .organization_service
        .membership(organization_id, user_id)
        .await
        .map_err(|error| {
            crate::tracing::error!(%error, "failed to check expense membership");
            axum::http::StatusCode::INTERNAL_SERVER_ERROR
        })?
        .ok_or(axum::http::StatusCode::FORBIDDEN)
}
