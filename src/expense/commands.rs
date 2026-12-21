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
