use super::{admin_access, event::DepartmentEvent, store::OrganizationExpenseStore};
use crate::AppState;
use crate::authn::AuthSession;
use crate::monkesto::expense::DepartmentCreated;
use crate::organization::OrganizationId;
use axum::extract::{Extension, Path, State};
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::{BoxError, Router, routing::get};
use disintegrate::StreamItem;
use futures_util::{Stream, StreamExt, TryStreamExt};
use prost_reflect::{DescriptorPool, DynamicMessage, MessageDescriptor};
use std::sync::LazyLock;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

static DEPARTMENT_CREATED_DESCRIPTOR: LazyLock<MessageDescriptor> = LazyLock::new(|| {
    DescriptorPool::decode(
        include_bytes!(concat!(env!("OUT_DIR"), "/monkesto-descriptors.bin")).as_slice(),
    )
    .expect("valid compiled Monkesto protobuf descriptors")
    .get_message_by_name("monkesto.expense.DepartmentCreated")
    .expect("compiled DepartmentCreated descriptor")
});

pub(crate) fn router(shutdown: CancellationToken) -> Router<AppState> {
    Router::new()
        .route("/expense/{organization_id}/department/events", get(events))
        .layer(Extension(shutdown))
}

async fn events(
    session: AuthSession,
    State(state): State<AppState>,
    Path(organization_id): Path<String>,
    Extension(shutdown): Extension<CancellationToken>,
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
    super::require_admin(&state, organization_id, user.id).await?;

    let stream = crate::authn::stream::guard_stream(
        stream_events(
            state.expense_store.organization(organization_id),
            move || {
                let service = state.organization_service.clone();
                async move {
                    let role = service.membership(organization_id, user.id).await?;
                    Ok(admin_access(organization_id, role).is_some())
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
    store: OrganizationExpenseStore,
    mut check_access: F,
) -> impl Stream<Item = Result<Event, BoxError>> + Send
where
    F: FnMut() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<bool, BoxError>> + Send,
{
    async_stream::try_stream! {
        // Replay from zero on every connection, including EventSource reconnects.
        let mut cursor = 0;
        yield Event::default().comment("connected");
        'poll: loop {
            if !check_access().await? {
                yield Event::default().event("access-ended").data("{}");
                break;
            }
            let mut batch_size = 0;
            let events = store.department_events(cursor);
            futures_util::pin_mut!(events);
            while let Some(item) = events.try_next().await? {
                if let StreamItem::End(head) = item && cursor > head {
                    yield Event::default().event("reset").data("{}"); break 'poll;
                }
                if let StreamItem::Event(event) = item {
                    batch_size += 1;
                    cursor = event.id();
                    let DepartmentEvent::DepartmentCreated {
                        organization_id, authority, department_id, name, timestamp, ..
                    } = event.into_inner();
                    let message = DepartmentCreated {
                        organization_id: organization_id.to_string(),
                        timestamp: Some(prost_types::Timestamp {
                            seconds: timestamp.timestamp(),
                            nanos: timestamp.timestamp_subsec_nanos() as i32,
                        }),
                        authority: Some(authority.into()),
                        id: department_id.to_string(),
                        name,
                    };
                    let mut payload = DynamicMessage::new(DEPARTMENT_CREATED_DESCRIPTOR.clone());
                    payload.transcode_from(&message)?;
                    yield Event::default()
                        .id(cursor.to_string())
                        .event("DepartmentCreated")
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
mod scope_tests {
    use super::*;
    use crate::{authn::UserId, organization::MembershipRole};

    #[sqlx::test(migrations = false)]
    #[ignore = "requires a PostgreSQL DATABASE_URL for disposable test databases"]
    async fn replays_departments_for_one_organization_and_closes_on_access_loss(
        database: sqlx::PgPool,
    ) -> Result<(), BoxError> {
        use crate::{
            expense::{DepartmentId, store},
            time::Timestamp,
        };

        let store = store::open(&database).await?;
        let scoped = store.organization(OrganizationId::new());
        let other = store.organization(OrganizationId::new());
        let user = UserId::new();
        let time = Timestamp(chrono::DateTime::UNIX_EPOCH);
        let first = DepartmentId::new();
        let second = DepartmentId::new();
        scoped
            .create_department(user, first, " Hospitality ", time)
            .await?;
        other
            .create_department(user, DepartmentId::new(), "Foreign", time)
            .await?;
        scoped
            .create_department(user, second, "Hospitality", time)
            .await?;

        let mut allowed = true;
        let stream = stream_events(scoped, move || {
            std::future::ready(Ok(std::mem::take(&mut allowed)))
        });
        let body = tokio::time::timeout(
            Duration::from_secs(5),
            axum::body::to_bytes(Sse::new(stream).into_response().into_body(), 8192),
        )
        .await??;
        let body = std::str::from_utf8(&body)?;
        assert_eq!(body.matches("event: DepartmentCreated").count(), 2);
        assert_eq!(body.matches(r#""name":"Hospitality""#).count(), 2);
        assert!(body.contains(&first.to_string()));
        assert!(body.contains(&second.to_string()));
        assert!(!body.contains("Foreign"));
        assert!(body.contains("event: access-ended"));
        Ok(())
    }

    #[test]
    fn department_access_requires_organization_admin() {
        let org = OrganizationId::new();
        assert!(admin_access(org, Some(MembershipRole::Admin)).is_some());
        assert!(admin_access(org, Some(MembershipRole::Member)).is_none());
        assert!(admin_access(org, Some(MembershipRole::Pending)).is_none());
        assert!(admin_access(org, None).is_none());
    }
}
