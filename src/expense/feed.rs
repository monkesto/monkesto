use super::{event::ExpenseEvent, store::ExpenseEventStore};
use crate::AppState;
use crate::authn::AuthSession;
use crate::monkesto::expense::MileageRecorded;
use axum::extract::{Extension, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::{BoxError, Router, routing::get};
use disintegrate::{EventStore, StreamItem, query};
use disintegrate_postgres::PgEventId;
use futures_util::{Stream, StreamExt, TryStreamExt};
use prost_reflect::{DescriptorPool, DynamicMessage, MessageDescriptor};
use serde::Deserialize;
use std::sync::LazyLock;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

static MILEAGE_RECORDED_DESCRIPTOR: LazyLock<MessageDescriptor> = LazyLock::new(|| {
    DescriptorPool::decode(
        include_bytes!(concat!(env!("OUT_DIR"), "/monkesto-descriptors.bin")).as_slice(),
    )
    .expect("valid compiled Monkesto protobuf descriptors")
    .get_message_by_name("monkesto.expense.MileageRecorded")
    .expect("compiled MileageRecorded descriptor")
});

#[derive(Deserialize)]
struct FeedQuery {
    after: Option<String>,
}

pub(crate) fn router(shutdown: CancellationToken) -> Router<AppState> {
    Router::new()
        .route("/expense/events", get(events))
        .layer(Extension(shutdown))
}

async fn events(
    session: AuthSession,
    State(store): State<ExpenseEventStore>,
    Extension(shutdown): Extension<CancellationToken>,
    headers: HeaderMap,
    Query(FeedQuery { after }): Query<FeedQuery>,
) -> Result<impl IntoResponse, StatusCode> {
    session.user.ok_or(StatusCode::UNAUTHORIZED)?;
    // EventSource keeps the original URL and updates this header on reconnect.
    let cursor = match headers.get("last-event-id") {
        Some(value) => value.to_str().map_err(|_| StatusCode::BAD_REQUEST)?,
        None => after.as_deref().unwrap_or("0"),
    };
    let cursor = cursor
        .parse::<PgEventId>()
        .ok()
        .filter(|id| *id >= 0)
        .ok_or(StatusCode::BAD_REQUEST)?;

    let stream = stream_events(store, cursor).take_until(shutdown.cancelled_owned());
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Sse::new(stream).keep_alive(KeepAlive::new()),
    ))
}

fn stream_events(
    store: ExpenseEventStore,
    mut cursor: PgEventId,
) -> impl Stream<Item = Result<Event, BoxError>> + Send {
    async_stream::try_stream! {
        // Let EventSource open even when there is no mileage to replay.
        yield Event::default().comment("connected");

        loop {
            let query = query!(ExpenseEvent).change_origin(cursor);
            let mut events = store.stream(&query);
            while let Some(item) = events.try_next().await? {
                if let StreamItem::Event(event) = item {
                    cursor = event.id();
                    let ExpenseEvent::MileageRecorded {
                        authority, mileage_id, distance_miles, timestamp, ..
                    } = event.into_inner();
                    let message = MileageRecorded {
                        timestamp: Some(prost_types::Timestamp {
                            seconds: timestamp.timestamp(),
                            nanos: timestamp.timestamp_subsec_nanos() as i32,
                        }),
                        authority: Some(authority.into()),
                        id: mileage_id,
                        distance_miles,
                    };
                    let mut payload = DynamicMessage::new(MILEAGE_RECORDED_DESCRIPTOR.clone());
                    payload.transcode_from(&message)?;
                    yield Event::default()
                        .id(cursor.to_string())
                        .event("MileageRecorded")
                        .json_data(payload)?;
                }
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
    .inspect_err(|error| crate::tracing::warn!(%error, "expense event stream failed"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authn::UserId;
    use crate::authority::{Actor, Authority};
    use crate::expense::store;
    use crate::time::Timestamp;
    use sqlx::PgPool;
    use tokio::time::timeout;

    #[sqlx::test(migrations = false)]
    #[ignore = "requires a PostgreSQL DATABASE_URL for disposable test databases"]
    async fn streams_replay_and_live_events_for_all_owners(
        database: PgPool,
    ) -> Result<(), axum::BoxError> {
        let store = store::open(&database).await?;
        let owner_id: UserId = "zk8m3p5q7r2n4v6x".parse()?;
        let other_owner: UserId = "yj7l2o4p6q8s0u1w".parse()?;
        let timestamp = Timestamp("2026-11-29T12:00:00.125Z".parse()?);
        let mileage = |owner_id, mileage_id: &str| ExpenseEvent::MileageRecorded {
            owner_id,
            mileage_id: mileage_id.to_owned(),
            authority: Authority::Direct(Actor::User(owner_id)),
            timestamp,
            distance_miles: "12.5".to_owned(),
        };
        let history = store
            .append_without_validation(vec![
                mileage(owner_id, "m0"),
                mileage(other_owner, "m3"),
                mileage(owner_id, "m1"),
            ])
            .await?;
        let first = history[0].id();
        let second = history[1].id();
        let third = history[2].id();

        let mut body = Sse::new(stream_events(store.clone(), first))
            .into_response()
            .into_body()
            .into_data_stream();

        let connected = timeout(Duration::from_secs(5), body.try_next())
            .await??
            .expect("initial SSE comment");
        assert_eq!(connected.as_ref(), b": connected\n\n");

        for (id, mileage_id, user_id) in [(second, "m3", other_owner), (third, "m1", owner_id)] {
            let replayed = timeout(Duration::from_secs(5), body.try_next())
                .await??
                .expect("replayed mileage event");
            assert_mileage_event(&replayed, id, mileage_id, user_id)?;
        }

        let live = store
            .append_without_validation(vec![mileage(other_owner, "m2")])
            .await?;
        let live = live[0].id();
        let streamed = timeout(Duration::from_secs(5), body.try_next())
            .await??
            .expect("live mileage event");
        assert_mileage_event(&streamed, live, "m2", other_owner)?;
        Ok(())
    }

    fn assert_mileage_event(
        event: &[u8],
        event_id: PgEventId,
        mileage_id: &str,
        user_id: UserId,
    ) -> Result<(), BoxError> {
        let header = format!("id: {event_id}\nevent: MileageRecorded\ndata: ");
        let data = std::str::from_utf8(event)?
            .strip_prefix(&header)
            .and_then(|event| event.strip_suffix("\n\n"))
            .expect("SSE MileageRecorded framing");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(data)?,
            serde_json::json!({
                "timestamp": "2026-11-29T12:00:00.125Z",
                "authority": { "direct": { "user": user_id.to_string() } },
                "id": mileage_id,
                "distanceMiles": "12.5",
            }),
        );
        Ok(())
    }
}
