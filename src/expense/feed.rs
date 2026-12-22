use super::{
    DepartmentId, admin_access, current_member, event::ExpenseSettingsEvent,
    store::OrganizationExpenseStore,
};
use crate::AppState;
use crate::authn::{AuthSession, UserId};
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
use serde::Serialize;
use std::time::Duration;
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};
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

    let authn = state.authn_service.clone();
    let stream = crate::authn::stream::guard_stream(
        stream_events(
            state.expense_store.organization(organization_id),
            move || {
                let service = state.organization_service.clone();
                async move {
                    let roles = service.member_roles(organization_id).await?;
                    if admin_access(organization_id, roles.get(&user.id).copied()).is_none() {
                        return Ok(None);
                    }
                    Ok(Some(
                        roles
                            .into_iter()
                            .filter_map(|(id, role)| current_member(Some(role)).then_some(id))
                            .collect(),
                    ))
                }
            },
            move |ids| {
                let authn = authn.clone();
                async move {
                    Ok(authn
                        .fetch_users(&ids)
                        .await?
                        .into_iter()
                        .map(|user| (user.id, user.email.to_string()))
                        .collect())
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RosterEntry {
    user_id: String,
    email: Option<String>,
    current_member: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ApproverChange {
    department_id: String,
    user_id: String,
}

fn stream_events<F, Fut, G, Users>(
    store: OrganizationExpenseStore,
    mut current_members: F,
    mut user_emails: G,
) -> impl Stream<Item = Result<Event, BoxError>> + Send
where
    F: FnMut() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<Option<HashSet<UserId>>, BoxError>> + Send,
    G: FnMut(Vec<UserId>) -> Users + Send + 'static,
    Users: std::future::Future<Output = Result<HashMap<UserId, String>, BoxError>> + Send,
{
    async_stream::try_stream! {
        // Replay from zero on every connection, including EventSource reconnects.
        let mut cursor = 0;
        let mut assignments: HashSet<(DepartmentId, UserId)> = HashSet::new();
        let mut treasurers = HashSet::new();
        let mut previous_roster = None;
        yield Event::default().comment("connected");
        'poll: loop {
            let Some(members) = current_members().await? else {
                yield Event::default().event("access-ended").data("{}");
                break;
            };
            let mut batch_size = 0;
            let events = store.settings_events(cursor);
            futures_util::pin_mut!(events);
            while let Some(item) = events.try_next().await? {
                if let StreamItem::End(head) = item && cursor > head {
                    yield Event::default().event("reset").data("{}"); break 'poll;
                }
                if let StreamItem::Event(event) = item {
                    batch_size += 1;
                    cursor = event.id();
                    let message = match event.into_inner() {
                        ExpenseSettingsEvent::DepartmentCreated { organization_id, department_id, authority, timestamp, name } => {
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
                            Event::default().event("DepartmentCreated").json_data(payload)?
                        }
                        ExpenseSettingsEvent::DepartmentApproverAssigned { department_id, user_id, .. } => {
                            assignments.insert((department_id, user_id));
                            Event::default().event("DepartmentApproverAssigned").json_data(ApproverChange {
                                department_id: department_id.to_string(), user_id: user_id.to_string(),
                            })?
                        }
                        ExpenseSettingsEvent::DepartmentApproverRemoved { department_id, user_id, .. } => {
                            assignments.remove(&(department_id, user_id));
                            Event::default().event("DepartmentApproverRemoved").json_data(ApproverChange {
                                department_id: department_id.to_string(), user_id: user_id.to_string(),
                            })?
                        }
                        ExpenseSettingsEvent::TreasuryAccessGranted { user_id, .. } => {
                            treasurers.insert(user_id);
                            Event::default().event("TreasuryAccessGranted").json_data(serde_json::json!({ "userId": user_id.to_string() }))?
                        }
                        ExpenseSettingsEvent::TreasuryAccessRemoved { user_id, .. } => {
                            treasurers.remove(&user_id);
                            Event::default().event("TreasuryAccessRemoved").json_data(serde_json::json!({ "userId": user_id.to_string() }))?
                        }
                    };
                    yield message.id(cursor.to_string());
                    if batch_size == 64 { break; }
                }
            }
            if batch_size == 64 { continue; }
            let users: HashSet<_> = members.iter().copied()
                .chain(assignments.iter().map(|(_, user)| *user))
                .chain(treasurers.iter().copied())
                .collect();
            let roster = (members, users);
            if previous_roster.as_ref() != Some(&roster) {
                let emails = user_emails(roster.1.iter().copied().collect()).await?;
                let entries: Vec<_> = roster.1.iter().map(|id| RosterEntry {
                    user_id: id.to_string(),
                    email: emails.get(id).cloned(),
                    current_member: roster.0.contains(id),
                }).collect();
                yield Event::default().event("DepartmentRoster").json_data(entries)?;
                previous_roster = Some(roster);
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
    .inspect_err(|error| crate::tracing::warn!(%error, "expense event stream failed"))
}

#[cfg(test)]
mod scope_tests {
    use super::*;
    use crate::{expense::event::DepartmentEvent, organization::MembershipRole};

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
        let stream = stream_events(
            scoped,
            move || std::future::ready(Ok(std::mem::take(&mut allowed).then(HashSet::new))),
            |_| std::future::ready(Ok(HashMap::new())),
        );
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

    #[sqlx::test(migrations = false)]
    #[ignore = "requires a PostgreSQL DATABASE_URL for disposable test databases"]
    async fn approver_assignment_survives_membership_changes(
        database: sqlx::PgPool,
    ) -> Result<(), BoxError> {
        use crate::{expense::store, time::Timestamp};
        use std::collections::VecDeque;

        let store = store::open(&database).await?;
        let scoped = store.organization(OrganizationId::new());
        let department = DepartmentId::new();
        let actor = UserId::new();
        let approver = UserId::new();
        let time = Timestamp(chrono::DateTime::UNIX_EPOCH);
        scoped
            .create_department(actor, department, "Hospitality", time)
            .await?;
        scoped
            .set_approver(department, approver, actor, true, time)
            .await?;
        scoped
            .set_approver(department, approver, actor, true, time)
            .await?;

        let mut memberships = VecDeque::from([
            HashSet::from([actor, approver]),
            HashSet::from([actor]),
            HashSet::from([actor, approver]),
        ]);
        let stream = stream_events(
            scoped.clone(),
            move || std::future::ready(Ok(memberships.pop_front())),
            move |_| {
                std::future::ready(Ok(HashMap::from([(
                    approver,
                    "approver@example.org".into(),
                )])))
            },
        );
        let body = tokio::time::timeout(
            Duration::from_secs(6),
            axum::body::to_bytes(Sse::new(stream).into_response().into_body(), 8192),
        )
        .await??;
        let body = std::str::from_utf8(&body)?;
        assert_eq!(body.matches("event: DepartmentApproverAssigned").count(), 1);
        assert!(!body.contains("event: DepartmentApproverRemoved"));
        let rosters = body
            .split(
                "event: DepartmentRoster
",
            )
            .skip(1);
        let mut statuses = Vec::new();
        for roster in rosters {
            let data = roster
                .lines()
                .next()
                .unwrap()
                .strip_prefix("data: ")
                .unwrap();
            let entries: Vec<serde_json::Value> = serde_json::from_str(data)?;
            let entry = entries
                .iter()
                .find(|entry| entry["userId"] == approver.to_string())
                .unwrap();
            assert_eq!(entry["email"], "approver@example.org");
            statuses.push(entry["currentMember"].as_bool().unwrap());
        }
        assert_eq!(statuses, [true, false, true]);

        scoped
            .set_approver(department, approver, actor, false, time)
            .await?;
        scoped
            .set_approver(department, approver, actor, false, time)
            .await?;
        let events: Vec<_> = scoped.department_events(0).try_collect().await?;
        assert_eq!(events.iter().filter(|item| matches!(
            item, StreamItem::Event(event) if matches!(&**event, DepartmentEvent::DepartmentApproverRemoved { user_id, .. } if *user_id == approver)
        )).count(), 1);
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
