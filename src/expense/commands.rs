use super::event::ExpenseEvent;
use super::store::ExpenseEventStore;
use crate::authn::{AuthSession, UserId};
use crate::authority::{Actor, Authority};
use crate::event_id::GetEventId;
use crate::id::Ident;
use crate::time::{DefaultTimeProvider, TimeProvider};
use crate::{AppState, organization::OrganizationId};
use axum::extract::{Path, State, rejection::FormRejection};
use axum::http::StatusCode;
use axum::{Form, Json};
use disintegrate::{EventStore, query};
use disintegrate_postgres::{Error as StoreError, PgEventId};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error)]
enum RecordMileageError {
    #[error("distance must be a positive decimal")]
    InvalidDistance,
    #[error("mileage write conflict")]
    Conflict,
    #[error("failed to append mileage event")]
    Store(#[source] StoreError),
}

async fn record_mileage(
    store: &ExpenseEventStore,
    organization_id: OrganizationId,
    user_id: UserId,
    mileage_id: Ident,
    distance_miles: &str,
) -> Result<PgEventId, RecordMileageError> {
    let distance =
        Decimal::from_str_exact(distance_miles).map_err(|_| RecordMileageError::InvalidDistance)?;
    if distance <= Decimal::ZERO {
        return Err(RecordMileageError::InvalidDistance);
    }

    let mileage_id = mileage_id.to_string();
    let mileage =
        query!(ExpenseEvent; organization_id == organization_id, mileage_id == &mileage_id);
    let event = ExpenseEvent::MileageRecorded {
        organization_id,
        owner_id: user_id,
        mileage_id,
        authority: Authority::Direct(Actor::User(user_id)),
        timestamp: DefaultTimeProvider.get_time(),
        distance_miles: distance.to_string(),
    };
    // Version zero requires this mileage ID to have no events yet.
    let persisted = store
        .append(vec![event], mileage, 0)
        .await
        .map_err(|error| match error {
            StoreError::Concurrency => RecordMileageError::Conflict,
            StoreError::Database(ref error)
                if error
                    .as_database_error()
                    .is_some_and(|error| error.code().as_deref() == Some("40001")) =>
            {
                RecordMileageError::Conflict
            }
            error => RecordMileageError::Store(error),
        })?;
    Ok(persisted.event_id())
}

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
    let event_id = record_mileage(
        &state.expense_store,
        organization_id,
        user.id,
        Ident::new16(),
        &form.distance_miles,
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
    use crate::expense::store;
    use sqlx::PgPool;

    #[sqlx::test(migrations = false)]
    #[ignore = "requires a PostgreSQL DATABASE_URL for disposable test databases"]
    async fn rejects_existing_and_concurrent_mileage_ids(
        database: PgPool,
    ) -> Result<(), axum::BoxError> {
        let store = store::open(&database).await?;
        let organization_id = OrganizationId::new();
        let first_user = UserId::new();
        let second_user = UserId::new();
        let existing_id = Ident::new16();
        record_mileage(&store, organization_id, first_user, existing_id, "12.5").await?;
        assert!(matches!(
            record_mileage(&store, organization_id, second_user, existing_id, "7").await,
            Err(RecordMileageError::Conflict)
        ));

        let shared_id = Ident::new16();
        let results = tokio::join!(
            record_mileage(&store, organization_id, first_user, shared_id, "8"),
            record_mileage(&store, organization_id, second_user, shared_id, "9"),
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
        record_mileage(&store, OrganizationId::new(), first_user, existing_id, "3").await?;
        let count = sqlx::query_scalar!(r#"SELECT count(*) AS "count!" FROM expense.event"#)
            .fetch_one(&database)
            .await?;
        assert_eq!(count, 3);
        Ok(())
    }
}
