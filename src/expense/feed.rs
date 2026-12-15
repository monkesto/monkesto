use super::{event::ExpenseEvent, store::ExpenseEventStore};
use crate::AppState;
use crate::authn::{AuthSession, UserId};
use crate::monkesto::expense::MileageRecorded;
use crate::organization::{MembershipRole, OrganizationId};
use axum::extract::{Extension, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::{BoxError, Router, routing::get};
use disintegrate::{EventStore, StreamItem, query};
use disintegrate_postgres::PgEventId;
use futures_util::{Stream, StreamExt, TryStreamExt};
use prost_reflect::{DescriptorPool, DynamicMessage, MessageDescriptor};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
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
    access: Option<String>,
}

enum FeedScope {
    All(OrganizationId),
    Owner(OrganizationId, UserId),
}

impl FeedScope {
    fn for_member(organization_id: OrganizationId, user_id: UserId, role: MembershipRole) -> Self {
        match role {
            MembershipRole::Admin => Self::All(organization_id),
            MembershipRole::Member => Self::Owner(organization_id, user_id),
        }
    }
    fn query(&self) -> disintegrate::StreamQuery<PgEventId, ExpenseEvent> {
        match *self {
            Self::All(org) => query!(ExpenseEvent; organization_id == org),
            Self::Owner(org, owner) => {
                query!(ExpenseEvent; organization_id == org, owner_id == owner)
            }
        }
    }
}

pub(crate) fn router(shutdown: CancellationToken) -> Router<AppState> {
    Router::new()
        .route("/expense/{organization_id}/access", get(access_context))
        .route("/expense/{organization_id}/events", get(events))
        .layer(Extension(shutdown))
}

fn access_key(org: OrganizationId, user: UserId, revision: PgEventId) -> String {
    hex::encode(Sha256::digest(
        format!("{org}:{user}:{revision}").as_bytes(),
    ))
}

#[derive(Serialize)]
struct AccessContext {
    access: String,
}

async fn access_context(
    session: AuthSession,
    State(state): State<AppState>,
    Path(org): Path<String>,
) -> Result<impl IntoResponse, StatusCode> {
    let user = session.user.ok_or(StatusCode::UNAUTHORIZED)?;
    let org = org.parse().map_err(|_| StatusCode::BAD_REQUEST)?;
    let (role, revision) = state
        .organization_service
        .membership_access(org, user.id)
        .await
        .map_err(|error| {
            crate::tracing::error!(%error, "failed to check expense access");
            StatusCode::INTERNAL_SERVER_ERROR
        })?;
    super::eligible_membership(org, role).ok_or(StatusCode::FORBIDDEN)?;
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        axum::Json(AccessContext {
            access: access_key(org, user.id, revision),
        }),
    ))
}

fn invalid_access(cursor: PgEventId, expected: Option<&str>, current: Option<&str>) -> bool {
    current.is_none()
        || expected.is_some_and(|old| Some(old) != current)
        || (cursor > 0 && expected.is_none())
}

async fn events(
    session: AuthSession,
    State(state): State<AppState>,
    Path(organization_id): Path<String>,
    Extension(shutdown): Extension<CancellationToken>,
    headers: HeaderMap,
    Query(FeedQuery { after, access }): Query<FeedQuery>,
) -> Result<impl IntoResponse, StatusCode> {
    let guard = state
        .authn_service
        .stream_guard(&session.session)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let user = session.user.ok_or(StatusCode::UNAUTHORIZED)?;
    let organization_id: OrganizationId = organization_id
        .parse()
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    let (role, revision) = state
        .organization_service
        .membership_access(organization_id, user.id)
        .await
        .map_err(|error| {
            crate::tracing::error!(%error, "failed to check expense access");
            StatusCode::INTERNAL_SERVER_ERROR
        })?;
    let role = super::eligible_membership(organization_id, role).ok_or(StatusCode::FORBIDDEN)?;
    let scope_access = access_key(organization_id, user.id, revision);
    let scope = FeedScope::for_member(organization_id, user.id, role);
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

    let stream = crate::authn::stream::guard_stream(
        stream_events(
            state.expense_store,
            cursor,
            scope,
            access,
            scope_access,
            move || {
                let service = state.organization_service.clone();
                async move {
                    let (role, revision) =
                        service.membership_access(organization_id, user.id).await?;
                    Ok(super::eligible_membership(organization_id, role)
                        .map(|_| access_key(organization_id, user.id, revision)))
                }
            },
        ),
        guard,
    )
    .take_until(shutdown.cancelled_owned());
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Sse::new(stream).keep_alive(KeepAlive::new()),
    ))
}

fn stream_events<F, Fut>(
    store: ExpenseEventStore,
    mut cursor: PgEventId,
    scope: FeedScope,
    mut expected_access: Option<String>,
    scope_access: String,
    mut check_access: F,
) -> impl Stream<Item = Result<Event, BoxError>> + Send
where
    F: FnMut() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<Option<String>, BoxError>> + Send,
{
    async_stream::try_stream! {
        // Let EventSource open even when there is no mileage to replay.
        yield Event::default().comment("connected");

        'poll: loop {
            let current_access = check_access().await?;
            if invalid_access(cursor, expected_access.as_deref(), current_access.as_deref()) || current_access.as_deref() != Some(scope_access.as_str()) {
                yield Event::default().event("reset").data("{}"); break;
            }
            expected_access = current_access;
            let mut batch_size = 0;
            let query = scope.query().change_origin(cursor);
            let mut events = store.stream(&query);
            while let Some(item) = events.try_next().await? {
                if let StreamItem::End(head) = item && cursor > head {
                    yield Event::default().event("reset").data("{}"); break 'poll;
                }
                if let StreamItem::Event(event) = item {
                    batch_size += 1;
                    cursor = event.id();
                    let ExpenseEvent::MileageRecorded {
                        organization_id, owner_id, authority, mileage_id, distance_miles, timestamp, ..
                    } = event.into_inner();
                    let message = MileageRecorded {
                        organization_id: organization_id.to_string(),
                        owner_id: owner_id.to_string(),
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
                    if batch_size == 64 { break; }
                }
            }
            if batch_size == 64 { continue; }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
    .inspect_err(|error| crate::tracing::warn!(%error, "expense event stream failed"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authority::{Actor, Authority};
    use crate::expense::store;
    use crate::time::Timestamp;
    use axum::body::BodyDataStream;
    use sqlx::PgPool;
    use tokio::time::timeout;

    #[sqlx::test(migrations = false)]
    #[ignore = "requires a PostgreSQL DATABASE_URL for disposable test databases"]
    async fn scopes_replay_and_live_events_to_the_viewer(
        database: PgPool,
    ) -> Result<(), axum::BoxError> {
        let store = store::open(&database).await?;
        let organization_id = OrganizationId::new();
        let owner_id: UserId = "zk8m3p5q7r2n4v6x".parse()?;
        let other_owner: UserId = "yj7l2o4p6q8s0u1w".parse()?;
        let timestamp = Timestamp("2026-11-29T12:00:00.125Z".parse()?);
        let mileage = |owner_id, mileage_id: &str| ExpenseEvent::MileageRecorded {
            organization_id,
            owner_id,
            mileage_id: mileage_id.to_owned(),
            authority: Authority::Direct(Actor::User(owner_id)),
            timestamp,
            distance_miles: "12.5".to_owned(),
        };
        let foreign = ExpenseEvent::MileageRecorded {
            organization_id: OrganizationId::new(),
            owner_id,
            mileage_id: "foreign".to_owned(),
            authority: Authority::Direct(Actor::User(owner_id)),
            timestamp,
            distance_miles: "99".to_owned(),
        };
        let history = store
            .append_without_validation(vec![
                mileage(owner_id, "m0"),
                mileage(other_owner, "m3"),
                mileage(owner_id, "m1"),
                foreign,
            ])
            .await?;
        let first = history[0].id();
        let second = history[1].id();
        let third = history[2].id();

        let [mut admin, mut owner] = [
            FeedScope::All(organization_id),
            FeedScope::Owner(organization_id, owner_id),
        ]
        .map(|scope| {
            Sse::new(stream_events(
                store.clone(),
                first,
                scope,
                Some("test".to_owned()),
                "test".to_owned(),
                || std::future::ready(Ok(Some("test".to_owned()))),
            ))
            .into_response()
            .into_body()
            .into_data_stream()
        });
        for body in [&mut admin, &mut owner] {
            let connected = timeout(Duration::from_secs(5), body.try_next())
                .await??
                .expect("initial SSE comment");
            assert_eq!(connected.as_ref(), b": connected\n\n");
        }
        assert_next_mileage_event(&mut admin, second, "m3", other_owner, organization_id).await?;
        assert_next_mileage_event(&mut admin, third, "m1", owner_id, organization_id).await?;
        assert_next_mileage_event(&mut owner, third, "m1", owner_id, organization_id).await?;

        let live = store
            .append_without_validation(vec![mileage(other_owner, "m2"), mileage(owner_id, "m4")])
            .await?;
        assert_next_mileage_event(&mut admin, live[0].id(), "m2", other_owner, organization_id)
            .await?;
        assert_next_mileage_event(&mut admin, live[1].id(), "m4", owner_id, organization_id)
            .await?;
        assert_next_mileage_event(&mut owner, live[1].id(), "m4", owner_id, organization_id)
            .await?;
        // A replay backlog cannot postpone authorization checks beyond one batch.
        store
            .append_without_validation(
                (0..70)
                    .map(|n| mileage(owner_id, &format!("bulk{n}")))
                    .collect(),
            )
            .await?;
        let checks = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = checks.clone();
        let replay = stream_events(
            store.clone(),
            0,
            FeedScope::All(organization_id),
            Some("before".to_owned()),
            "before".to_owned(),
            move || {
                let key = if counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                    "before"
                } else {
                    "after"
                };
                std::future::ready(Ok(Some(key.to_owned())))
            },
        );
        let bytes = timeout(
            Duration::from_secs(3),
            axum::body::to_bytes(Sse::new(replay).into_response().into_body(), 1_000_000),
        )
        .await??;
        let body = std::str::from_utf8(&bytes)?;
        assert_eq!(body.matches("event: MileageRecorded").count(), 64);
        assert!(body.contains("event: reset"));
        assert_eq!(checks.load(std::sync::atomic::Ordering::SeqCst), 2);

        // Offline resumes and a changed scope during connection setup reset before data.
        for (cursor, expected, scope_key) in [(first, "before", "after"), (0, "after", "before")] {
            let replay = stream_events(
                store.clone(),
                cursor,
                FeedScope::All(organization_id),
                Some(expected.to_owned()),
                scope_key.to_owned(),
                || std::future::ready(Ok(Some("after".to_owned()))),
            );
            let bytes = timeout(
                Duration::from_secs(3),
                axum::body::to_bytes(Sse::new(replay).into_response().into_body(), 4096),
            )
            .await??;
            let body = std::str::from_utf8(&bytes)?;
            assert!(body.contains("event: reset"));
            assert!(!body.contains("event: MileageRecorded"));
        }

        // Access removal is checked even when Expense has no further events.
        let mut checks = 0;
        let idle = stream_events(
            store.clone(),
            0,
            FeedScope::Owner(OrganizationId::new(), owner_id),
            Some("before".to_owned()),
            "before".to_owned(),
            move || {
                checks += 1;
                std::future::ready(Ok(if checks == 1 {
                    Some("before".to_owned())
                } else {
                    None
                }))
            },
        );
        let bytes = timeout(
            Duration::from_secs(3),
            axum::body::to_bytes(Sse::new(idle).into_response().into_body(), 4096),
        )
        .await??;
        assert!(std::str::from_utf8(&bytes)?.contains("event: reset"));
        Ok(())
    }

    async fn assert_next_mileage_event(
        body: &mut BodyDataStream,
        event_id: PgEventId,
        mileage_id: &str,
        user_id: UserId,
        organization_id: OrganizationId,
    ) -> Result<(), BoxError> {
        let event = timeout(Duration::from_secs(5), body.try_next())
            .await??
            .expect("mileage event");
        let header = format!("id: {event_id}\nevent: MileageRecorded\ndata: ");
        let data = std::str::from_utf8(&event)?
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
                "organizationId": organization_id.to_string(),
                "ownerId": user_id.to_string(),
            }),
        );
        Ok(())
    }
}

#[cfg(test)]
mod scope_tests {
    use super::*;

    #[test]
    fn stale_missing_or_revoked_access_cannot_resume() {
        assert!(!invalid_access(0, None, Some("current")));
        assert!(!invalid_access(10, Some("current"), Some("current")));
        assert!(invalid_access(10, None, Some("current")));
        assert!(invalid_access(10, Some("previous"), Some("current")));
        assert!(invalid_access(0, Some("previous"), Some("current")));
        assert!(invalid_access(0, Some("current"), None));
    }

    #[test]
    fn access_revisions_are_bound_to_user_and_organization() {
        let org = OrganizationId::new();
        let user = UserId::new();
        assert_ne!(access_key(org, user, 5), access_key(org, user, 6));
        assert_ne!(
            access_key(org, user, 5),
            access_key(OrganizationId::new(), user, 5)
        );
        assert_ne!(access_key(org, user, 5), access_key(org, UserId::new(), 5));
    }

    use crate::{
        authority::{Actor, Authority},
        time::Timestamp,
    };
    use disintegrate::PersistedEvent;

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
        let admin = FeedScope::for_member(org, user, MembershipRole::Admin).query();
        let member = FeedScope::for_member(org, user, MembershipRole::Member).query();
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
