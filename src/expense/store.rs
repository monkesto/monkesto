use super::event::ExpenseEvent;
use crate::authn::UserId;
use crate::authority::{Actor, Authority};
use crate::event_id::GetEventId;
use crate::monkesto::expense::storage::StoredMileageRecorded;
use crate::organization::OrganizationId;
use crate::time::Timestamp;
use disintegrate::serde::prost::Prost;
use disintegrate::{EventStore, StreamItem, StreamQuery, query};
use disintegrate_postgres::{Error as StoreError, PgEventId, PgEventStore};
use futures_util::{Stream, TryStreamExt};
use rust_decimal::Decimal;
use sqlx::{PgPool, postgres::PgPoolOptions};

type RawEventStore = PgEventStore<ExpenseEvent, Prost<ExpenseEvent, StoredMileageRecorded>>;

pub async fn open(database: &PgPool) -> Result<ExpenseEventStore, StoreError> {
    sqlx::query!("CREATE SCHEMA IF NOT EXISTS expense")
        .execute(database)
        .await?;

    // Disintegrate uses unqualified names for its store objects.
    let pool = PgPoolOptions::new()
        .after_connect(|connection, _| {
            Box::pin(async move {
                sqlx::query!("SET search_path TO expense")
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect_with(database.connect_options().as_ref().clone())
        .await?;

    Ok(ExpenseEventStore(
        PgEventStore::try_new(pool, Prost::default()).await?,
    ))
}

#[derive(Clone)]
pub struct ExpenseEventStore(RawEventStore);

impl ExpenseEventStore {
    pub(super) fn for_organization(
        &self,
        organization_id: OrganizationId,
    ) -> OrganizationExpenseStore {
        OrganizationExpenseStore {
            store: self.0.clone(),
            organization_id,
        }
    }
}

#[derive(Clone)]
pub(super) struct OrganizationExpenseStore {
    store: RawEventStore,
    organization_id: OrganizationId,
}

#[derive(Debug, thiserror::Error)]
pub(super) enum RecordMileageError {
    #[error("distance must be a positive decimal")]
    InvalidDistance,
    #[error("mileage write conflict")]
    Conflict,
    #[error("failed to append mileage event")]
    Store(#[source] StoreError),
}

impl OrganizationExpenseStore {
    pub(super) async fn record_mileage(
        &self,
        user_id: UserId,
        mileage_id: String,
        distance_miles: &str,
        timestamp: Timestamp,
    ) -> Result<PgEventId, RecordMileageError> {
        let distance = Decimal::from_str_exact(distance_miles)
            .map_err(|_| RecordMileageError::InvalidDistance)?;
        if distance <= Decimal::ZERO {
            return Err(RecordMileageError::InvalidDistance);
        }

        let organization_id = self.organization_id;
        let mileage =
            query!(ExpenseEvent; organization_id == organization_id, mileage_id == &mileage_id);
        let event = ExpenseEvent::MileageRecorded {
            organization_id,
            owner_id: user_id,
            mileage_id,
            authority: Authority::Direct(Actor::User(user_id)),
            timestamp,
            distance_miles: distance.to_string(),
        };
        // Version zero requires this mileage ID to have no events yet.
        let persisted = self
            .store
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

    pub(super) fn mileage_events(
        &self,
        owner: Option<UserId>,
        after: PgEventId,
    ) -> impl Stream<Item = Result<StreamItem<PgEventId, ExpenseEvent>, StoreError>> + '_ {
        let query = mileage_query(self.organization_id, owner).change_origin(after);
        async_stream::try_stream! {
            let mut events = self.store.stream(&query);
            while let Some(event) = events.try_next().await? {
                yield event;
            }
        }
    }
}

fn mileage_query(
    organization_id: OrganizationId,
    owner: Option<UserId>,
) -> StreamQuery<PgEventId, ExpenseEvent> {
    match owner {
        Some(owner) => query!(ExpenseEvent; organization_id == organization_id, owner_id == owner),
        None => query!(ExpenseEvent; organization_id == organization_id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use disintegrate::PersistedEvent;

    #[sqlx::test(migrations = false)]
    #[ignore = "requires a PostgreSQL DATABASE_URL for disposable test databases"]
    async fn replays_mileage_with_metadata(database: PgPool) -> Result<(), StoreError> {
        let store = open(&database).await?;
        let organization_id = crate::organization::OrganizationId::new();
        let owner_id = UserId::new();
        let other_owner = UserId::new();

        let mileage = |owner_id, mileage_id: &str| ExpenseEvent::MileageRecorded {
            organization_id,
            owner_id,
            mileage_id: mileage_id.to_owned(),
            authority: Authority::Direct(Actor::System),
            timestamp: Timestamp(chrono::DateTime::UNIX_EPOCH),
            distance_miles: "12.5".to_owned(),
        };
        let expected = mileage(owner_id, "m1");
        let appended = store
            .0
            .append_without_validation(vec![mileage(other_owner, "m2"), expected.clone()])
            .await?;

        let scoped = store.for_organization(organization_id);
        let replay: Vec<_> = scoped
            .mileage_events(Some(owner_id), 0)
            .try_collect()
            .await?;
        let [StreamItem::Event(event), StreamItem::End(_)] = replay.as_slice() else {
            panic!("expected one event for the owner, got {replay:?}");
        };
        assert_eq!(event.id(), appended[1].id());
        assert_eq!(**event, expected);

        Ok(())
    }

    #[test]
    fn admins_see_only_their_organization_and_members_only_their_own_mileage() {
        let org = OrganizationId::new();
        let other_org = OrganizationId::new();
        let user = UserId::new();
        let other_user = UserId::new();
        let event = |org, owner| {
            PersistedEvent::new(
                10,
                ExpenseEvent::MileageRecorded {
                    organization_id: org,
                    owner_id: owner,
                    mileage_id: "mileage".to_owned(),
                    authority: Authority::Direct(Actor::User(owner)),
                    timestamp: Timestamp(chrono::DateTime::UNIX_EPOCH),
                    distance_miles: "12".to_owned(),
                },
            )
        };
        let admin = mileage_query(org, None);
        let member = mileage_query(org, Some(user));
        assert!(admin.matches(&event(org, user)));
        assert!(admin.matches(&event(org, other_user)));
        assert!(!admin.matches(&event(other_org, user)));
        assert!(!admin.matches(&event(other_org, other_user)));
        assert!(member.matches(&event(org, user)));
        assert!(!member.matches(&event(org, other_user)));
        assert!(!member.matches(&event(other_org, user)));
        assert!(!member.matches(&event(other_org, other_user)));
        assert!(!admin.change_origin(10).matches(&event(org, user)));
    }
}
