use super::{OrganizationService, access::Access, event::OrganizationEvent};
use crate::{
    AppState,
    authn::{ADMINS, AuthSession},
    monkesto::organization::OrganizationEvent as Message,
};
use axum::{
    Json,
    extract::{Extension, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{
        IntoResponse,
        sse::{Event, KeepAlive, Sse},
    },
};
use disintegrate::{EventStore, StreamItem, query};
use disintegrate_postgres::PgEventId;
use futures_util::{StreamExt, TryStreamExt};
use prost_reflect::{DescriptorPool, DynamicMessage};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

#[derive(Deserialize)]
pub(super) struct FeedQuery {
    after: Option<String>,
    access: Option<String>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Session {
    user_id: String,
    email: String,
    global_admin: bool,
    access: String,
}

async fn history(
    service: &OrganizationService,
    after: PgEventId,
) -> Result<Vec<(PgEventId, OrganizationEvent)>, axum::BoxError> {
    let query = query!(OrganizationEvent).change_origin(after);
    let mut stream = service.event_store.event_store.stream(&query);
    let mut history = Vec::new();
    while let Some(item) = stream.try_next().await? {
        if let StreamItem::Event(event) = item {
            history.push((event.id(), event.into_inner()));
        }
    }
    Ok(history)
}

pub(super) async fn session(
    session: AuthSession,
    State(state): State<AppState>,
) -> Result<impl IntoResponse, StatusCode> {
    let user = session.user.ok_or(StatusCode::UNAUTHORIZED)?;
    let history = history(&state.organization_service, 0)
        .await
        .map_err(|error| {
            crate::tracing::error!(%error, "organization session failed");
            StatusCode::INTERNAL_SERVER_ERROR
        })?;
    let global = ADMINS.contains(&user.email);
    let access =
        Access::from_history(&history, user.id, &user.email, global).key(user.id, &user.email);
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(Session {
            user_id: user.id.to_string(),
            email: user.email.to_string(),
            global_admin: global,
            access,
        }),
    ))
}

pub(super) async fn events(
    session: AuthSession,
    State(state): State<AppState>,
    Extension(shutdown): Extension<CancellationToken>,
    headers: HeaderMap,
    Query(query): Query<FeedQuery>,
) -> Result<impl IntoResponse, StatusCode> {
    let guard = state
        .authn_service
        .stream_guard(&session.session)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let user = session.user.ok_or(StatusCode::UNAUTHORIZED)?;
    let raw = match headers.get("last-event-id") {
        Some(value) => value.to_str().map_err(|_| StatusCode::BAD_REQUEST)?,
        None => query.after.as_deref().unwrap_or("0"),
    };
    let mut cursor = raw
        .parse::<PgEventId>()
        .ok()
        .filter(|n| *n >= 0)
        .ok_or(StatusCode::BAD_REQUEST)?;
    let service = state.organization_service;
    let stream = async_stream::try_stream! {
        let pool = DescriptorPool::decode(include_bytes!(concat!(env!("OUT_DIR"), "/monkesto-descriptors.bin")).as_slice())?;
        let descriptor = pool.get_message_by_name("monkesto.organization.OrganizationEvent").expect("compiled organization event descriptor");
        let mut access_key = query.access;
        let mut history_cache = Vec::new();
        yield Event::default().comment("connected");
        loop {
            // Refresh identity too, so deleted accounts or changed emails cannot retain access.
            let current_user = match service.authn_service.fetch_user(user.id).await {
                Ok(current_user) => current_user,
                Err(_) => { yield Event::default().event("reset").data("{}"); break; }
            };
            let last_read = history_cache.last().map(|(id, _)| *id).unwrap_or(0);
            history_cache.extend(history(&service, last_read).await?);
            let history = &history_cache;
            let access = Access::from_history(history, user.id, &current_user.email, ADMINS.contains(&current_user.email));
            let key = access.key(user.id, &current_user.email);
            let head = history.last().map(|(id, _)| *id).unwrap_or(0);
            if needs_reset(cursor, head, access_key.as_deref(), &key) {
                yield Event::default().event("reset").data("{}"); break;
            }
            access_key = Some(key);
            let mut processed = 0;
            for (id, event) in history {
                if *id <= cursor { continue; }
                if processed == 64 { break; }
                processed += 1;
                cursor = *id;
                if access.visible(event, user.id) {
                    let (kind, mut message) = message(event.clone());
                    if let Some(crate::monkesto::organization::organization_event::Change::MemberAdded(member)) = &mut message.change
                        && let Ok(user) = service.authn_service.fetch_user(member.member_id.parse()?).await { member.email = user.email.to_string(); }
                    let mut payload = DynamicMessage::new(descriptor.clone());
                    payload.transcode_from(&message)?;
                    yield Event::default().id(id.to_string()).event(kind).json_data(payload)?;
                }
            }
            if cursor < head { continue; }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    };
    let stream: std::pin::Pin<
        Box<dyn futures_util::Stream<Item = Result<Event, axum::BoxError>> + Send>,
    > = Box::pin(stream);
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Sse::new(
            crate::authn::stream::guard_stream(stream, guard)
                .take_until(shutdown.cancelled_owned())
                .inspect_err(|error| crate::tracing::warn!(%error, "organization stream failed")),
        )
        .keep_alive(KeepAlive::new()),
    ))
}

fn needs_reset(cursor: PgEventId, head: PgEventId, previous: Option<&str>, current: &str) -> bool {
    previous.is_some_and(|old| old != current)
        || (cursor > 0 && previous.is_none())
        || cursor > head
}

fn message(event: OrganizationEvent) -> (&'static str, Message) {
    use crate::monkesto::organization::organization_event::{self as wire, Change};
    use OrganizationEvent::*;
    let organization_id = super::access::organization_id(&event).to_string();
    let role_name = |role| match role {
        super::MembershipRole::Member => "member".to_owned(),
        super::MembershipRole::Admin => "admin".to_owned(),
    };
    let (kind, change, authority, timestamp) = match event {
        Created {
            name,
            authority,
            timestamp,
            ..
        } => (
            "Created",
            Change::Created(wire::Created {
                name: name.to_string(),
            }),
            authority,
            timestamp,
        ),
        Deleted {
            authority,
            timestamp,
            ..
        } => (
            "Deleted",
            Change::Deleted(wire::Deleted {}),
            authority,
            timestamp,
        ),
        UserInvitedById {
            invite_id,
            invitee_id,
            role,
            authority,
            timestamp,
            ..
        } => (
            "UserInvitedById",
            Change::UserInvitedById(wire::InvitedById {
                invite_id: invite_id.to_string(),
                invitee_id: invitee_id.to_string(),
                role: role_name(role),
            }),
            authority,
            timestamp,
        ),
        UserInvitedByEmail {
            invite_id,
            invitee_email,
            role,
            authority,
            timestamp,
            ..
        } => (
            "UserInvitedByEmail",
            Change::UserInvitedByEmail(wire::InvitedByEmail {
                invite_id: invite_id.to_string(),
                invitee_email: invitee_email.to_string(),
                role: role_name(role),
            }),
            authority,
            timestamp,
        ),
        InvitationAccepted {
            invite_id,
            authority,
            timestamp,
            ..
        } => (
            "InvitationAccepted",
            Change::InvitationAccepted(wire::InvitationEnded {
                invite_id: invite_id.to_string(),
            }),
            authority,
            timestamp,
        ),
        InvitationRevoked {
            invite_id,
            authority,
            timestamp,
            ..
        } => (
            "InvitationRevoked",
            Change::InvitationRevoked(wire::InvitationEnded {
                invite_id: invite_id.to_string(),
            }),
            authority,
            timestamp,
        ),
        MemberAdded {
            member_id,
            role,
            authority,
            timestamp,
            ..
        } => (
            "MemberAdded",
            Change::MemberAdded(wire::MemberAdded {
                member_id: member_id.to_string(),
                role: role_name(role),
                email: String::new(),
            }),
            authority,
            timestamp,
        ),
        MemberRemoved {
            member_id,
            authority,
            timestamp,
            ..
        } => (
            "MemberRemoved",
            Change::MemberRemoved(wire::MemberRemoved {
                member_id: member_id.to_string(),
            }),
            authority,
            timestamp,
        ),
    };
    (
        kind,
        Message {
            organization_id,
            authority: Some(authority.into()),
            timestamp: Some(prost_types::Timestamp {
                seconds: timestamp.timestamp(),
                nanos: timestamp.timestamp_subsec_nanos() as i32,
            }),
            change: Some(change),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resumes_only_with_a_current_access_revision_and_valid_cursor() {
        assert!(!needs_reset(0, 10, None, "current"));
        assert!(!needs_reset(0, 10, Some("current"), "current"));
        assert!(!needs_reset(7, 10, Some("current"), "current"));
        assert!(!needs_reset(10, 10, Some("current"), "current"));
        assert!(needs_reset(7, 10, None, "current"));
        assert!(needs_reset(7, 10, Some("previous"), "current"));
        assert!(needs_reset(0, 10, Some("previous"), "current"));
        assert!(needs_reset(11, 10, Some("current"), "current"));
        assert!(needs_reset(1, 0, Some("current"), "current"));
    }

    use crate::{
        authority::{Actor, Authority},
        name::Name,
        organization::{InviteId, MembershipRole, OrganizationId},
        time::Timestamp,
    };

    #[test]
    fn wire_events_keep_source_kind_and_public_fields() {
        let org = OrganizationId::new();
        let invite = InviteId::new();
        let user = crate::authn::UserId::new();
        let authority = Authority::Direct(Actor::User(user));
        let timestamp = Timestamp("2026-12-15T12:00:00Z".parse().unwrap());
        let events = [
            OrganizationEvent::Created {
                organization_id: org,
                name: Name::try_new("Example".to_owned()).unwrap(),
                authority,
                timestamp,
            },
            OrganizationEvent::Deleted {
                organization_id: org,
                authority,
                timestamp,
            },
            OrganizationEvent::UserInvitedById {
                organization_id: org,
                invite_id: invite,
                invitee_id: user,
                role: MembershipRole::Admin,
                authority,
                timestamp,
            },
            OrganizationEvent::UserInvitedByEmail {
                organization_id: org,
                invite_id: invite,
                invitee_email: crate::email::Email::try_new("invitee@example.com").unwrap(),
                role: MembershipRole::Member,
                authority,
                timestamp,
            },
            OrganizationEvent::InvitationAccepted {
                organization_id: org,
                invite_id: invite,
                authority,
                timestamp,
            },
            OrganizationEvent::InvitationRevoked {
                organization_id: org,
                invite_id: invite,
                authority,
                timestamp,
            },
            OrganizationEvent::MemberAdded {
                organization_id: org,
                member_id: user,
                role: MembershipRole::Admin,
                authority,
                timestamp,
            },
            OrganizationEvent::MemberRemoved {
                organization_id: org,
                member_id: user,
                authority,
                timestamp,
            },
        ];
        let pool = DescriptorPool::decode(
            include_bytes!(concat!(env!("OUT_DIR"), "/monkesto-descriptors.bin")).as_slice(),
        )
        .unwrap();
        let descriptor = pool
            .get_message_by_name("monkesto.organization.OrganizationEvent")
            .unwrap();
        for event in events {
            let (kind, message) = message(event);
            assert!(!kind.is_empty());
            let mut payload = DynamicMessage::new(descriptor.clone());
            payload.transcode_from(&message).unwrap();
            let value = serde_json::to_value(payload).unwrap();
            assert_eq!(value["organizationId"], org.to_string());
            assert_eq!(value["timestamp"], "2026-12-15T12:00:00Z");
            assert_eq!(value["authority"]["direct"]["user"], user.to_string());
        }
    }
}
