use super::store::RecordMileageError;
use crate::authn::AuthSession;
use crate::id::Ident;
use crate::time::{DefaultTimeProvider, TimeProvider};
use crate::{AppState, organization::OrganizationId};
use axum::extract::{Path, State, rejection::FormRejection};
use axum::http::StatusCode;
use axum::{Form, Json};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RecordMileageForm {
    distance_miles: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RecordMileageReceipt {
    event_id: String,
}

pub(super) async fn record_mileage_post(
    session: AuthSession,
    State(state): State<AppState>,
    Path(organization_id): Path<String>,
    form: Result<Form<RecordMileageForm>, FormRejection>,
) -> Result<(StatusCode, Json<RecordMileageReceipt>), StatusCode> {
    let user = session.user.ok_or(StatusCode::UNAUTHORIZED)?;
    let organization_id: OrganizationId = organization_id
        .parse()
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    super::require_membership(&state, organization_id, user.id).await?;
    let Form(form) = form.map_err(|rejection| match rejection.status() {
        StatusCode::UNPROCESSABLE_ENTITY => StatusCode::BAD_REQUEST,
        status => status,
    })?;
    let event_id = state
        .expense_store
        .for_organization(organization_id)
        .record_mileage(
            user.id,
            Ident::new16().to_string(),
            &form.distance_miles,
            DefaultTimeProvider.get_time(),
        )
        .await
        .map_err(|error| match error {
            RecordMileageError::InvalidDistance => StatusCode::BAD_REQUEST,
            RecordMileageError::Conflict => StatusCode::CONFLICT,
            RecordMileageError::Store(error) => {
                crate::tracing::error!(%error, "failed to append mileage event");
                StatusCode::INTERNAL_SERVER_ERROR
            }
        })?;

    Ok((
        StatusCode::CREATED,
        Json(RecordMileageReceipt {
            event_id: event_id.to_string(),
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{authn::UserId, expense::store, time::Timestamp};
    use sqlx::PgPool;

    #[sqlx::test(migrations = false)]
    #[ignore = "requires a PostgreSQL DATABASE_URL for disposable test databases"]
    async fn rejects_existing_and_concurrent_mileage_ids(
        database: PgPool,
    ) -> Result<(), axum::BoxError> {
        let store = store::open(&database).await?;
        let organization_id = OrganizationId::new();
        let scoped = store.for_organization(organization_id);
        let timestamp = Timestamp(chrono::DateTime::UNIX_EPOCH);
        let first_user = UserId::new();
        let second_user = UserId::new();
        let existing_id = Ident::new16();
        scoped
            .record_mileage(first_user, existing_id.to_string(), "12.5", timestamp)
            .await?;
        assert!(matches!(
            scoped
                .record_mileage(second_user, existing_id.to_string(), "7", timestamp)
                .await,
            Err(RecordMileageError::Conflict)
        ));

        let shared_id = Ident::new16();
        let results = tokio::join!(
            scoped.record_mileage(first_user, shared_id.to_string(), "8", timestamp),
            scoped.record_mileage(second_user, shared_id.to_string(), "9", timestamp),
        );
        assert!(
            matches!(
                results,
                (Ok(_), Err(RecordMileageError::Conflict))
                    | (Err(RecordMileageError::Conflict), Ok(_))
            ),
            "expected one committed event and one conflict, got {results:?}"
        );
        // Mileage IDs are unique within an organization, not across tenants.
        store
            .for_organization(OrganizationId::new())
            .record_mileage(first_user, existing_id.to_string(), "3", timestamp)
            .await?;
        let count = sqlx::query_scalar!(r#"SELECT count(*) AS "count!" FROM expense.event"#)
            .fetch_one(&database)
            .await?;
        assert_eq!(count, 3);
        Ok(())
    }
}
