mod commands;
mod discovery;
pub mod event;
mod feed;
mod review;
pub(crate) mod review_email;
pub mod store;
mod submission;
mod view;

use crate::{
    AppState, id,
    id::Ident,
    organization::{MembershipRole, OrganizationId},
};
use axum::{
    Router,
    middleware::from_fn,
    routing::{get, post},
};
use tokio_util::sync::CancellationToken;

id!(DepartmentId, Ident::new16());
id!(ExpenseId, Ident::new16());

pub(crate) fn router(shutdown: CancellationToken, site_root: &str) -> Router<AppState> {
    feed::router(shutdown.clone())
        .merge(discovery::router(shutdown.clone()))
        .merge(submission::router(shutdown.clone()))
        .merge(review::router(shutdown))
        .route(
            "/expense/{organization_id}/department/",
            get(view::department)
                .layer(from_fn(view::require_session))
                .post(commands::create_department_post),
        )
        .route(
            "/expense/{organization_id}/department/{department_id}/approver",
            post(commands::set_department_approver),
        )
        .route(
            "/expense/{organization_id}/department/treasury-access",
            post(commands::set_treasury_access),
        )
        .merge(view::router(site_root))
}

/// Global administration does not confer membership in an organization's apps.
async fn require_admin(
    state: &AppState,
    organization_id: crate::organization::OrganizationId,
    user_id: crate::authn::UserId,
) -> Result<(), axum::http::StatusCode> {
    admin_access(
        organization_id,
        state
            .organization_service
            .membership(organization_id, user_id)
            .await
            .map_err(|error| {
                crate::tracing::error!(%error, "failed to check expense membership");
                axum::http::StatusCode::INTERNAL_SERVER_ERROR
            })?,
    )
    .map(|_| ())
    .ok_or(axum::http::StatusCode::FORBIDDEN)
}

fn admin_access(org: OrganizationId, role: Option<MembershipRole>) -> Option<MembershipRole> {
    eligible_membership(org, role).filter(|role| *role == MembershipRole::Admin)
}

/// Expense's eligibility policy. All organizations currently have Expense enabled.
/// Future availability checks belong here, with their revision included in access keys.
fn eligible_membership(
    _organization_id: crate::organization::OrganizationId,
    role: Option<crate::organization::MembershipRole>,
) -> Option<crate::organization::MembershipRole> {
    role
}

fn current_member(role: Option<MembershipRole>) -> bool {
    matches!(role, Some(MembershipRole::Admin | MembershipRole::Member))
}
