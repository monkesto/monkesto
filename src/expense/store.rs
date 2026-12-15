use super::event::ExpenseEvent;
use crate::monkesto::expense::storage::StoredMileageRecorded;
use disintegrate::serde::prost::Prost;
use disintegrate_postgres::{Error, PgEventStore};
use sqlx::{PgPool, postgres::PgPoolOptions};

pub type ExpenseEventStore = PgEventStore<ExpenseEvent, Prost<ExpenseEvent, StoredMileageRecorded>>;

pub async fn open(database: &PgPool) -> Result<ExpenseEventStore, Error> {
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

    PgEventStore::try_new(pool, Prost::default()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authn::UserId;
    use crate::authority::{Actor, Authority};
    use crate::time::Timestamp;
    use disintegrate::{EventStore, StreamItem, query};
    use futures_util::TryStreamExt;

    #[sqlx::test(migrations = false)]
    #[ignore = "requires a PostgreSQL DATABASE_URL for disposable test databases"]
    async fn replays_mileage_with_metadata(database: PgPool) -> Result<(), Error> {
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
            .append_without_validation(vec![mileage(other_owner, "m2"), expected.clone()])
            .await?;

        let query = query!(ExpenseEvent; organization_id == organization_id, owner_id == owner_id);
        let replay: Vec<_> = store.stream(&query).try_collect().await?;
        let [StreamItem::Event(event), StreamItem::End(_)] = replay.as_slice() else {
            panic!("expected one event for the owner, got {replay:?}");
        };
        assert_eq!(event.id(), appended[1].id());
        assert_eq!(**event, expected);

        Ok(())
    }
}
