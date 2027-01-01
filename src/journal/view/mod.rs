mod discovery;
use crate::{
    AppState,
    authn::AuthSession,
    authority::{Actor, Authority},
    journal::{JournalId, Permissions, event::JournalDomainEvent},
    name::Name,
    organization::{OrganizationId, event::OrganizationEvent},
    time::{DefaultTimeProvider, TimeProvider},
};
use axum::{
    BoxError, Json, Router,
    extract::{Extension, Path, State},
    http::{StatusCode, header},
    response::{
        Html, IntoResponse,
        sse::{Event, KeepAlive, Sse},
    },
    routing::get,
};
use futures_util::StreamExt;
use serde::Deserialize;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub(crate) fn router(shutdown: CancellationToken, site_root: &str) -> Router<AppState> {
    Router::new()
        .merge(discovery::router(shutdown.clone()))
        .route("/journal-next/", get(picker))
        .route("/journal-next/session", get(session_status))
        .route("/journal-next/{org_id}/journal/", get(page).post(create))
        .route("/journal-next/{org_id}/events", get(events))
        .route("/journal-next/{org_id}/fund/", get(page).post(create_fund))
        .route(
            "/journal-next/{org_id}/activity/",
            get(page).post(create_activity),
        )
        .route(
            "/journal-next/{org_id}/account/",
            get(page).post(create_account),
        )
        .route(
            "/journal-next/client.js",
            axum::routing::get_service(tower_http::services::ServeFile::new(
                std::path::Path::new(site_root).join("journal/client.js"),
            ))
            .layer(axum::middleware::map_response(crate::require_revalidation)),
        )
        .layer(Extension(shutdown))
}

async fn access(
    state: &AppState,
    org: OrganizationId,
    user: crate::authn::UserId,
    permission: Permissions,
) -> Result<(), StatusCode> {
    state
        .journal_service
        .validate_permissions(org, Authority::Direct(Actor::User(user)), permission)
        .await
        .map_err(|error| {
            use crate::journal::error::JournalError;
            match error {
                JournalError::Permissions(_) | JournalError::Organization(_) => {
                    StatusCode::FORBIDDEN
                }
                _ => {
                    crate::tracing::warn!(%error, "journal access check failed");
                    StatusCode::INTERNAL_SERVER_ERROR
                }
            }
        })
}

async fn page(
    session: AuthSession,
    State(state): State<AppState>,
    Path(raw): Path<String>,
    axum::extract::OriginalUri(uri): axum::extract::OriginalUri,
) -> axum::response::Response {
    let Some(user) = session.user else {
        let next = uri.path().to_owned();
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("next", &next)
            .finish();
        return (
            [(header::CACHE_CONTROL, "private, no-store")],
            axum::response::Redirect::to(&format!("/signin?{query}")),
        )
            .into_response();
    };
    let Ok(org) = raw.parse() else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if let Err(status) = access(&state, org, user.id, Permissions::READ).await {
        return status.into_response();
    }
    (
        [(header::CACHE_CONTROL, "private, no-store")],
        Html(include_str!("bootstrap.html")),
    )
        .into_response()
}

#[derive(Deserialize)]
struct Create {
    name: String,
}
async fn create(
    session: AuthSession,
    State(state): State<AppState>,
    Path(raw): Path<String>,
    Json(form): Json<Create>,
) -> Result<StatusCode, StatusCode> {
    let user = session.user.ok_or(StatusCode::UNAUTHORIZED)?;
    let org = raw.parse().map_err(|_| StatusCode::BAD_REQUEST)?;
    access(&state, org, user.id, Permissions::CREATE).await?;
    let name = Name::try_new(form.name.trim().to_owned()).map_err(|_| StatusCode::BAD_REQUEST)?;
    state
        .journal_service
        .create_journal(
            org,
            JournalId::new(),
            user.id,
            name,
            Authority::Direct(Actor::User(user.id)),
            DefaultTimeProvider.get_time(),
        )
        .await
        .map_err(|error| {
            crate::tracing::warn!(%error, "journal creation failed");
            StatusCode::INTERNAL_SERVER_ERROR
        })?;
    Ok(StatusCode::CREATED)
}

// Membership history detects removal/rejoin even when both happen between polls.
async fn revision(
    state: &AppState,
    org: OrganizationId,
    user: crate::authn::UserId,
) -> Result<i64, BoxError> {
    let history = state
        .organization_service
        .membership_history(user, 0)
        .await?;
    Ok(access_revision(&history, org))
}

fn access_revision(history: &[(i64, OrganizationEvent)], org: OrganizationId) -> i64 {
    history
        .iter()
        .filter_map(|(id, event)| {
            let event_org = match event {
                OrganizationEvent::Created {
                    organization_id, ..
                }
                | OrganizationEvent::Deleted {
                    organization_id, ..
                }
                | OrganizationEvent::MemberAdded {
                    organization_id, ..
                }
                | OrganizationEvent::LegacyMemberAdded {
                    organization_id, ..
                }
                | OrganizationEvent::MemberRemoved {
                    organization_id, ..
                }
                | OrganizationEvent::MemberRoleChanged {
                    organization_id, ..
                }
                | OrganizationEvent::RoleAssigned {
                    organization_id, ..
                }
                | OrganizationEvent::RoleUnassigned {
                    organization_id, ..
                } => organization_id,
                _ => return None,
            };
            (*event_org == org).then_some(*id)
        })
        .max()
        .unwrap_or(0)
}

async fn events(
    session: AuthSession,
    State(state): State<AppState>,
    Path(raw): Path<String>,
    Extension(shutdown): Extension<CancellationToken>,
) -> Result<impl IntoResponse, StatusCode> {
    let user = session.user.ok_or(StatusCode::UNAUTHORIZED)?;
    let org: OrganizationId = raw.parse().map_err(|_| StatusCode::BAD_REQUEST)?;
    access(&state, org, user.id, Permissions::READ).await?;
    let guard = state
        .authn_service
        .stream_guard(&session.session)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let stream = async_stream::try_stream! {
        let pool = prost_reflect::DescriptorPool::decode(include_bytes!(concat!(env!("OUT_DIR"), "/monkesto-descriptors.bin")).as_slice())?;
        let descriptor = pool.get_message_by_name("monkesto.journal.JournalEvent").expect("journal descriptor");
        let initial_revision = revision(&state, org, user.id).await?;
        let mut cursor = 0i64;
        let mut replaying = true;
        let mut context_sent = false;
        loop {
            match access(&state, org, user.id, Permissions::READ).await {
                Ok(()) => {},
                Err(StatusCode::FORBIDDEN) => { yield Event::default().event("access-ended").data("{}"); break; },
                Err(_) => Err(std::io::Error::other("Could not check journal access"))?,
            }
            if revision(&state, org, user.id).await? != initial_revision {
                yield Event::default().event("reset").data("{}"); break;
            }
            if !context_sent {
                let organization = state.organization_service.get_organization(org).await?;
                yield Event::default().event("organization").json_data(serde_json::json!({"id": org.to_string(), "name": organization.name.to_string()}))?;
                context_sent = true;
            }
            let rows = sqlx::query!(r#"SELECT event_id, payload as "payload: JournalDomainEvent" FROM journal_events WHERE organization_id = $1 AND stream_type IN (1, 2, 3, 4) AND event_id > $2 ORDER BY event_id LIMIT 64"#, org.to_string(), cursor)
                .fetch_all(state.journal_service.pool()).await?;
            let count = rows.len();
            for row in rows {
                // Recheck immediately before each domain event is delivered.
                if access(&state, org, user.id, Permissions::READ).await.is_err() {
                    yield Event::default().event("access-ended").data("{}"); return;
                }
                if revision(&state, org, user.id).await? != initial_revision {
                    yield Event::default().event("reset").data("{}"); return;
                }
                cursor = row.event_id;
                let event = row.payload;
                use crate::monkesto::journal::{JournalEvent, JournalCreated, JournalDeleted, AccountCreated, AccountRenamed, AccountDeleted, ActivityCreated, FundCreated, journal_event::Change};
                let (id, account_id, activity_id, fund_id, kind, change) = match event {
                    JournalDomainEvent::JournalCreated { journal_id, name, .. } => (journal_id.to_string(), String::new(), String::new(), String::new(), "JournalCreated", Change::Created(JournalCreated { name: name.to_string() })),
                    JournalDomainEvent::JournalDeleted { journal_id, .. } => (journal_id.to_string(), String::new(), String::new(), String::new(), "JournalDeleted", Change::Deleted(JournalDeleted {})),
                    JournalDomainEvent::AccountCreated { account_id, name, account_type, .. } => (String::new(), account_id.to_string(), String::new(), String::new(), "AccountCreated", Change::AccountCreated(AccountCreated { name: name.to_string(), account_type: account_type as i32 })),
                    JournalDomainEvent::AccountRenamed { account_id, name, .. } => (String::new(), account_id.to_string(), String::new(), String::new(), "AccountRenamed", Change::AccountRenamed(AccountRenamed { name: name.to_string() })),
                    JournalDomainEvent::AccountDeleted { account_id, .. } => (String::new(), account_id.to_string(), String::new(), String::new(), "AccountDeleted", Change::AccountDeleted(AccountDeleted {})),
                    JournalDomainEvent::ActivityCreated { activity_id, activity_name, activity_kind, .. } => (String::new(), String::new(), activity_id.to_string(), String::new(), "ActivityCreated", Change::ActivityCreated(ActivityCreated { name: activity_name.to_string(), kind: activity_kind as i32 })),
                    JournalDomainEvent::FundCreated { fund_id, fund_name, .. } => (String::new(), String::new(), String::new(), fund_id.to_string(), "FundCreated", Change::FundCreated(FundCreated { name: fund_name.to_string() })),
                    _ => continue,
                };
                let message = JournalEvent { organization_id: org.to_string(), journal_id: id, account_id, activity_id, fund_id, change: Some(change) };
                let mut payload = prost_reflect::DynamicMessage::new(descriptor.clone());
                payload.transcode_from(&message)?;
                yield Event::default().event(kind).json_data(payload)?;
            }
            if count == 64 { continue; }
            if replaying {
                replaying = false;
                let can_create = access(&state, org, user.id, Permissions::CREATE).await.is_ok();
                yield Event::default().event("capabilities").json_data(serde_json::json!({"canCreate": can_create}))?;
                yield Event::default().event("replayed").data("{}");
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    };
    let stream: std::pin::Pin<
        Box<dyn futures_util::Stream<Item = Result<Event, BoxError>> + Send>,
    > = Box::pin(stream);
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Sse::new(
            crate::authn::stream::guard_stream(stream, guard)
                .take_until(shutdown.cancelled_owned()),
        )
        .keep_alive(KeepAlive::new()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn membership_interruption_changes_revision_even_after_rejoining() {
        let org = OrganizationId::new();
        let user = crate::authn::UserId::new();
        let event = OrganizationEvent::MemberRemoved {
            organization_id: org,
            member_id: user,
            authority: Authority::Direct(Actor::System),
            timestamp: DefaultTimeProvider.get_time(),
        };
        assert_eq!(access_revision(&[], org), 0);
        assert_eq!(access_revision(&[(4, event.clone())], org), 4);
        let rejoined = OrganizationEvent::MemberAdded {
            organization_id: org,
            member_id: user,
            authority: Authority::Direct(Actor::System),
            timestamp: DefaultTimeProvider.get_time(),
        };
        assert_eq!(
            access_revision(&[(4, event.clone()), (5, rejoined)], org),
            5
        );
        assert_eq!(access_revision(&[(4, event)], OrganizationId::new()), 0);
    }
}

async fn picker(session: AuthSession) -> axum::response::Response {
    if session.user.is_none() {
        return (
            [(header::CACHE_CONTROL, "private, no-store")],
            axum::response::Redirect::to("/signin?next=%2Fjournal-next%2F"),
        )
            .into_response();
    }
    (
        [(header::CACHE_CONTROL, "private, no-store")],
        Html(include_str!("bootstrap.html")),
    )
        .into_response()
}

async fn session_status(session: AuthSession) -> impl IntoResponse {
    (
        [(header::CACHE_CONTROL, "private, no-store")],
        if session.user.is_some() {
            StatusCode::NO_CONTENT
        } else {
            StatusCode::UNAUTHORIZED
        },
    )
}

#[derive(Deserialize)]
struct CreateAccount {
    name: String,
    account_type: i8,
}

async fn create_account(
    session: AuthSession,
    State(state): State<AppState>,
    Path(raw): Path<String>,
    Json(form): Json<CreateAccount>,
) -> Result<StatusCode, StatusCode> {
    use crate::journal::account::{AccountId, AccountType};
    let user = session.user.ok_or(StatusCode::UNAUTHORIZED)?;
    let org = raw.parse().map_err(|_| StatusCode::BAD_REQUEST)?;
    access(&state, org, user.id, Permissions::CREATE).await?;
    let name = Name::try_new(form.name.trim().to_owned()).map_err(|_| StatusCode::BAD_REQUEST)?;
    let account_type =
        AccountType::try_from(form.account_type).map_err(|_| StatusCode::BAD_REQUEST)?;
    state
        .journal_service
        .create_account(
            org,
            AccountId::new(),
            name,
            account_type,
            Authority::Direct(Actor::User(user.id)),
            DefaultTimeProvider.get_time(),
        )
        .await
        .map_err(|error| {
            crate::tracing::warn!(%error, "account creation failed");
            StatusCode::INTERNAL_SERVER_ERROR
        })?;
    Ok(StatusCode::CREATED)
}

#[derive(Deserialize)]
struct CreateActivity {
    name: String,
    kind: i8,
}

async fn create_activity(
    session: AuthSession,
    State(state): State<AppState>,
    Path(raw): Path<String>,
    Json(form): Json<CreateActivity>,
) -> Result<StatusCode, StatusCode> {
    use crate::journal::activity::{ActivityId, ActivityKind};
    let user = session.user.ok_or(StatusCode::UNAUTHORIZED)?;
    let org = raw.parse().map_err(|_| StatusCode::BAD_REQUEST)?;
    access(&state, org, user.id, Permissions::CREATE).await?;
    let name = Name::try_new(form.name.trim().to_owned()).map_err(|_| StatusCode::BAD_REQUEST)?;
    let kind = ActivityKind::try_from(form.kind).map_err(|_| StatusCode::BAD_REQUEST)?;
    state
        .journal_service
        .create_activity(
            org,
            ActivityId::new(),
            name,
            kind,
            Authority::Direct(Actor::User(user.id)),
            DefaultTimeProvider.get_time(),
        )
        .await
        .map_err(|error| {
            crate::tracing::warn!(%error, "activity creation failed");
            StatusCode::INTERNAL_SERVER_ERROR
        })?;
    Ok(StatusCode::CREATED)
}

async fn create_fund(
    session: AuthSession,
    State(state): State<AppState>,
    Path(raw): Path<String>,
    Json(form): Json<Create>,
) -> Result<StatusCode, StatusCode> {
    use crate::journal::fund::FundId;
    let user = session.user.ok_or(StatusCode::UNAUTHORIZED)?;
    let org = raw.parse().map_err(|_| StatusCode::BAD_REQUEST)?;
    access(&state, org, user.id, Permissions::CREATE).await?;
    let name = Name::try_new(form.name.trim().to_owned()).map_err(|_| StatusCode::BAD_REQUEST)?;
    state
        .journal_service
        .create_fund(
            org,
            FundId::new(),
            name,
            Authority::Direct(Actor::User(user.id)),
            DefaultTimeProvider.get_time(),
        )
        .await
        .map_err(|error| {
            crate::tracing::warn!(%error, "fund creation failed");
            StatusCode::INTERNAL_SERVER_ERROR
        })?;
    Ok(StatusCode::CREATED)
}
