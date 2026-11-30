use super::event::ExpenseEvent;
use crate::monkesto::expense::storage::StoredMileageRecorded;
use disintegrate::serde::{Deserializer, prost::Prost};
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

    let store = PgEventStore::try_new(pool.clone(), Prost::default()).await?;
    index_existing_mileage(&pool).await?;
    Ok(store)
}

async fn index_existing_mileage(pool: &PgPool) -> Result<(), Error> {
    // Older rows have a mileage ID in their payload. Disintegrate adds the column at startup.
    let mut tx = pool.begin().await?;
    let rows = sqlx::query!(
        r#"SELECT event_id, payload AS "payload!" FROM expense.event
         WHERE event_type = 'MileageRecorded' AND mileage_id IS NULL
         FOR UPDATE"#,
    )
    .fetch_all(&mut *tx)
    .await?;
    let serde = Prost::<ExpenseEvent, StoredMileageRecorded>::default();
    for row in rows {
        let ExpenseEvent::MileageRecorded { mileage_id, .. } = serde.deserialize(row.payload)?;
        sqlx::query!(
            "UPDATE expense.event SET mileage_id = $1 WHERE event_id = $2",
            mileage_id,
            row.event_id,
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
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
        let owner_id = UserId::new();
        let other_owner = UserId::new();

        let mileage = |owner_id, mileage_id: &str| ExpenseEvent::MileageRecorded {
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

        let query = query!(ExpenseEvent; owner_id == owner_id);
        let replay: Vec<_> = store.stream(&query).try_collect().await?;
        let [StreamItem::Event(event), StreamItem::End(_)] = replay.as_slice() else {
            panic!("expected one event for the owner, got {replay:?}");
        };
        assert_eq!(event.id(), appended[1].id());
        assert_eq!(**event, expected);

        Ok(())
    }
}
