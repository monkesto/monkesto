use super::{event::ExpenseEvent, store::ExpenseEventStore};
use crate::AppState;
use crate::authn::AuthSession;
use crate::monkesto::expense::MileageRecorded;
use axum::extract::{Extension, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::{Router, routing::get};
use base64::{Engine, engine::general_purpose::STANDARD};
use disintegrate::{EventStore, StreamItem, query};
use disintegrate_postgres::{Error, PgEventId};
use futures_util::{Stream, StreamExt, TryStreamExt};
use prost::Message;
use serde::Deserialize;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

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
) -> impl Stream<Item = Result<Event, Error>> + Send {
    async_stream::try_stream! {
        loop {
            let query = query!(ExpenseEvent).change_origin(cursor);
            let mut events = store.stream(&query);
            while let Some(item) = events.try_next().await? {
                if let StreamItem::Event(event) = item {
                    cursor = event.id();
                    let ExpenseEvent::MileageRecorded {
                        authority, payload, timestamp, ..
                    } = event.into_inner();
                    let message = MileageRecorded {
                        timestamp: Some(prost_types::Timestamp {
                            seconds: timestamp.timestamp(),
                            nanos: timestamp.timestamp_subsec_nanos() as i32,
                        }),
                        authority: Some(authority.into()),
                        id: payload.id,
                        distance_miles: payload.distance_miles,
                    };
                    yield Event::default()
                        .id(cursor.to_string())
                        .event("MileageRecorded")
                        .data(STANDARD.encode(message.encode_to_vec()));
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
    use crate::expense::{event::MileageRecordedPayload, store};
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
            authority: Authority::Direct(Actor::User(owner_id)),
            timestamp,
            payload: MileageRecordedPayload {
                id: mileage_id.to_owned(),
                distance_miles: "12.5".to_owned(),
            },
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

        let expected_replay = [
            (
                second,
                "CgsIwKew2AYQwLLNOxIUChIKEHlqN2wybzRwNnE4czB1MXcaAm0zIgQxMi41",
            ),
            (
                third,
                "CgsIwKew2AYQwLLNOxIUChIKEHprOG0zcDVxN3IybjR2NngaAm0xIgQxMi41",
            ),
        ];
        for (id, data) in expected_replay {
            let replayed = timeout(Duration::from_secs(5), body.try_next())
                .await??
                .expect("replayed mileage event");
            assert_eq!(
                replayed.as_ref(),
                format!("id: {id}\nevent: MileageRecorded\ndata: {data}\n\n").as_bytes()
            );
        }

        let live = store
            .append_without_validation(vec![mileage(other_owner, "m2")])
            .await?;
        let live = live[0].id();
        let streamed = timeout(Duration::from_secs(5), body.try_next())
            .await??
            .expect("live mileage event");
        assert_eq!(
            streamed.as_ref(),
            format!(
                "id: {live}\nevent: MileageRecorded\n\
                 data: CgsIwKew2AYQwLLNOxIUChIKEHlqN2wybzRwNnE4czB1MXcaAm0yIgQxMi41\n\n"
            )
            .as_bytes()
        );
        Ok(())
    }
}
