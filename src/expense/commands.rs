use super::{DepartmentId, store::CreateDepartmentError};
use crate::authn::AuthSession;
use crate::time::{DefaultTimeProvider, TimeProvider};
use crate::{AppState, organization::OrganizationId};
use axum::extract::{Path, State, rejection::FormRejection};
use axum::http::StatusCode;
use axum::{Form, Json};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateDepartmentForm {
    name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CreateDepartmentReceipt {
    event_id: String,
}

pub(super) async fn create_department_post(
    session: AuthSession,
    State(state): State<AppState>,
    Path(organization_id): Path<String>,
    form: Result<Form<CreateDepartmentForm>, FormRejection>,
) -> Result<(StatusCode, Json<CreateDepartmentReceipt>), StatusCode> {
    let user = session.user.ok_or(StatusCode::UNAUTHORIZED)?;
    let organization_id: OrganizationId = organization_id
        .parse()
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    super::require_admin(&state, organization_id, user.id).await?;
    let Form(form) = form.map_err(|rejection| match rejection.status() {
        StatusCode::UNPROCESSABLE_ENTITY => StatusCode::BAD_REQUEST,
        status => status,
    })?;
    let event_id = state
        .expense_store
        .organization(organization_id)
        .create_department(
            user.id,
            DepartmentId::new(),
            &form.name,
            DefaultTimeProvider.get_time(),
        )
        .await
        .map_err(|error| match error {
            CreateDepartmentError::InvalidName => StatusCode::BAD_REQUEST,
            CreateDepartmentError::Conflict => StatusCode::CONFLICT,
            CreateDepartmentError::Store(error) => {
                crate::tracing::error!(%error, "failed to append department event");
                StatusCode::INTERNAL_SERVER_ERROR
            }
        })?;

    Ok((
        StatusCode::CREATED,
        Json(CreateDepartmentReceipt {
            event_id: event_id.to_string(),
        }),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ApproverForm {
    user_id: String,
    assigned: bool,
}

pub(super) async fn set_department_approver(
    session: AuthSession,
    State(state): State<AppState>,
    Path((organization_id, department_id)): Path<(String, String)>,
    Form(form): Form<ApproverForm>,
) -> Result<StatusCode, (StatusCode, &'static str)> {
    use super::store::DepartmentApproverError;

    let actor = session
        .user
        .ok_or((StatusCode::UNAUTHORIZED, "Sign in to manage departments."))?;
    let invalid_id = (
        StatusCode::BAD_REQUEST,
        "Invalid organization, department, or user.",
    );
    let organization_id: OrganizationId = organization_id.parse().map_err(|_| invalid_id)?;
    let department_id = department_id.parse().map_err(|_| invalid_id)?;
    let user_id = form.user_id.parse().map_err(|_| invalid_id)?;
    super::require_admin(&state, organization_id, actor.id)
        .await
        .map_err(|status| (status, "Could not authorize department management."))?;
    if form.assigned {
        let role = state
            .organization_service
            .membership(organization_id, user_id)
            .await
            .map_err(|error| {
                crate::tracing::error!(%error, "failed to check department approver membership");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Could not check organization membership.",
                )
            })?;
        if !super::current_member(role) {
            return Err((
                StatusCode::BAD_REQUEST,
                "Choose a current organization member.",
            ));
        }
    }
    state
        .expense_store
        .organization(organization_id)
        .set_approver(
            department_id,
            user_id,
            actor.id,
            form.assigned,
            DefaultTimeProvider.get_time(),
        )
        .await
        .map_err(|error| match error {
            DepartmentApproverError::NotFound => (StatusCode::NOT_FOUND, "Department not found."),
            DepartmentApproverError::Conflict => {
                (StatusCode::CONFLICT, "The department changed. Try again.")
            }
            DepartmentApproverError::Store(error) => {
                crate::tracing::error!(%error, "failed to update department approver");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Could not update the approver.",
                )
            }
        })?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn set_treasury_access(
    session: AuthSession,
    State(state): State<AppState>,
    Path(organization_id): Path<String>,
    Form(form): Form<ApproverForm>,
) -> Result<StatusCode, (StatusCode, &'static str)> {
    let admin = session.user.ok_or((
        StatusCode::UNAUTHORIZED,
        "Sign in to manage treasury access.",
    ))?;
    let invalid_id = (StatusCode::BAD_REQUEST, "Invalid organization or user.");
    let organization_id: OrganizationId = organization_id.parse().map_err(|_| invalid_id)?;
    let user_id = form.user_id.parse().map_err(|_| invalid_id)?;
    super::require_admin(&state, organization_id, admin.id)
        .await
        .map_err(|status| {
            (
                status,
                "Only organization admins can manage treasury access.",
            )
        })?;
    if form.assigned {
        let role = state
            .organization_service
            .membership(organization_id, user_id)
            .await
            .map_err(|error| {
                (
                    super::review::server_error(error),
                    "Could not check organization membership.",
                )
            })?;
        if !super::current_member(role) {
            return Err((
                StatusCode::BAD_REQUEST,
                "Choose a current organization member.",
            ));
        }
    }
    state
        .expense_store
        .organization(organization_id)
        .set_treasury_access(
            user_id,
            admin.id,
            form.assigned,
            DefaultTimeProvider.get_time(),
        )
        .await
        .map_err(|error| match error {
            disintegrate_postgres::Error::Concurrency => {
                (StatusCode::CONFLICT, "Treasury access changed. Try again.")
            }
            error => (
                super::review::server_error(error),
                "Could not update treasury access.",
            ),
        })?;
    Ok(StatusCode::NO_CONTENT)
}
