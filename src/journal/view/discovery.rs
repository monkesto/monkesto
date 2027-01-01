//! Journal organization discovery, filtered by current Journal READ access.
use crate::{
    AppState,
    authn::{AuthSession, UserId},
    organization::{OrganizationId, event::OrganizationEvent},
};
use axum::{
    Router,
    extract::{Extension, State},
    http::{StatusCode, header},
    response::{
        IntoResponse,
        sse::{Event, KeepAlive, Sse},
    },
    routing::get,
};
use disintegrate_postgres::PgEventId;
use futures_util::{StreamExt, TryStreamExt};
use prost_reflect::{DescriptorPool, DynamicMessage};
use std::{collections::HashSet, time::Duration};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct Discovery {
    active: HashSet<OrganizationId>,
    memberships: HashSet<OrganizationId>,
    revision: PgEventId,
}
impl Discovery {
    fn replay(history: &[(PgEventId, OrganizationEvent)], user: UserId) -> Self {
        let mut state = Self::default();
        for (id, event) in history {
            match event {
                OrganizationEvent::Created {
                    organization_id, ..
                } => {
                    state.active.insert(*organization_id);
                }
                OrganizationEvent::Deleted {
                    organization_id, ..
                } => {
                    state.active.remove(organization_id);
                    if state.memberships.remove(organization_id) {
                        state.revision = *id;
                    }
                }
                OrganizationEvent::MemberAdded {
                    organization_id,
                    member_id,
                    ..
                }
                | OrganizationEvent::LegacyMemberAdded {
                    organization_id,
                    member_id,
                    ..
                } if *member_id == user => {
                    state.memberships.insert(*organization_id);
                    state.revision = *id;
                }
                OrganizationEvent::MemberRoleChanged { member_id, .. }
                | OrganizationEvent::RoleAssigned { member_id, .. }
                | OrganizationEvent::RoleUnassigned { member_id, .. }
                    if *member_id == user =>
                {
                    state.revision = *id
                }
                OrganizationEvent::MemberRemoved {
                    organization_id,
                    member_id,
                    ..
                } if *member_id == user => {
                    state.memberships.remove(organization_id);
                    state.revision = *id;
                }
                _ => {}
            }
        }
        state
    }
    fn eligible(&self, org: OrganizationId) -> bool {
        self.active.contains(&org) && self.memberships.contains(&org)
    }
    fn visible(&self, event: &OrganizationEvent, user: UserId) -> bool {
        match event {
            OrganizationEvent::Created {
                organization_id, ..
            }
            | OrganizationEvent::Deleted {
                organization_id, ..
            } => self.eligible(*organization_id),
            OrganizationEvent::MemberAdded {
                organization_id,
                member_id,
                ..
            }
            | OrganizationEvent::LegacyMemberAdded {
                organization_id,
                member_id,
                ..
            }
            | OrganizationEvent::RoleAssigned {
                organization_id,
                member_id,
                ..
            }
            | OrganizationEvent::RoleUnassigned {
                organization_id,
                member_id,
                ..
            }
            | OrganizationEvent::MemberRoleChanged {
                organization_id,
                member_id,
                ..
            }
            | OrganizationEvent::MemberRemoved {
                organization_id,
                member_id,
                ..
            } => *member_id == user && self.eligible(*organization_id),
            _ => false,
        }
    }
}

pub(super) fn router(shutdown: CancellationToken) -> Router<AppState> {
    Router::new()
        .route("/journal-next/organizations/events", get(events))
        .layer(Extension(shutdown))
}

async fn events(
    session: AuthSession,
    State(state): State<AppState>,
    Extension(shutdown): Extension<CancellationToken>,
) -> Result<impl IntoResponse, StatusCode> {
    let user = session.user.ok_or(StatusCode::UNAUTHORIZED)?;
    let guard = state
        .authn_service
        .stream_guard(&session.session)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let service = state.organization_service.clone();
    let stream = async_stream::try_stream! {
        let pool = DescriptorPool::decode(include_bytes!(concat!(env!("OUT_DIR"), "/monkesto-descriptors.bin")).as_slice())?;
        let descriptor = pool.get_message_by_name("monkesto.organization.OrganizationEvent").expect("organization descriptor");
        let mut history: Vec<(PgEventId, OrganizationEvent)> = Vec::new();
        let mut cursor = 0;
        let mut revision = None;
        let mut replaying = true;
        yield Event::default().comment("connected");
        loop {
            let last = history.last().map(|(id, _)| *id).unwrap_or(0);
            history.extend(service.membership_history(user.id, last).await?);
            let mut discovery = Discovery::replay(&history, user.id);
            let candidates: Vec<_> = discovery.memberships.iter().copied().collect();
            for org in candidates {
                match super::access(&state, org, user.id, crate::journal::Permissions::READ).await {
                    Ok(()) => {},
                    Err(StatusCode::FORBIDDEN) => { discovery.memberships.remove(&org); },
                    Err(_) => Err(std::io::Error::other("Could not check journal access"))?,
                }
            }
            if revision.is_some_and(|previous| previous != discovery.revision) {
                yield Event::default().event("reset").data("{}");
                break;
            }
            revision = Some(discovery.revision);
            let start = cursor;
            for (id, event) in history.iter().filter(|(id, _)| *id > start).take(64) {
                cursor = *id;
                if discovery.visible(event, user.id) {
                    let (kind, message) = crate::organization::event::public::message(event.clone());
                    let mut payload = DynamicMessage::new(descriptor.clone()); payload.transcode_from(&message)?;
                    yield Event::default().id(id.to_string()).event(kind).json_data(payload)?;
                }
            }
            if history.last().is_some_and(|(id, _)| *id > cursor) { continue; }
            if replaying {
                replaying = false;
                yield Event::default().event("replayed").data("{}");
            }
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
                .inspect_err(
                    |error| crate::tracing::warn!(%error, "journal discovery feed failed"),
                ),
        )
        .keep_alive(KeepAlive::new()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        authority::{Actor, Authority},
        email::Email,
        name::Name,
        organization::InviteId,
        time::Timestamp,
    };

    struct Fixture {
        org: OrganizationId,
        user: UserId,
        authority: Authority,
        time: Timestamp,
    }
    impl Fixture {
        fn new() -> Self {
            let user = UserId::new();
            Self {
                org: OrganizationId::new(),
                user,
                authority: Authority::Direct(Actor::User(user)),
                time: Timestamp(chrono::DateTime::UNIX_EPOCH),
            }
        }
        fn created(&self) -> OrganizationEvent {
            OrganizationEvent::Created {
                organization_id: self.org,
                name: Name::try_new("Example".to_owned()).unwrap(),
                authority: self.authority,
                timestamp: self.time,
            }
        }
        fn added(&self) -> OrganizationEvent {
            OrganizationEvent::MemberAdded {
                organization_id: self.org,
                member_id: self.user,
                authority: self.authority,
                timestamp: self.time,
            }
        }
        fn removed(&self) -> OrganizationEvent {
            OrganizationEvent::MemberRemoved {
                organization_id: self.org,
                member_id: self.user,
                authority: self.authority,
                timestamp: self.time,
            }
        }
        fn deleted(&self) -> OrganizationEvent {
            OrganizationEvent::Deleted {
                organization_id: self.org,
                authority: self.authority,
                timestamp: self.time,
            }
        }
    }

    #[test]
    fn only_current_members_discover_organizations_and_own_membership_history() {
        let f = Fixture::new();
        let other = Fixture::new();
        let invitation = OrganizationEvent::UserInvitedByEmail {
            organization_id: f.org,
            invite_id: InviteId::new(),
            invitee_email: Email::try_new("private@example.com").unwrap(),
            roles: Default::default(),
            authority: f.authority,
            timestamp: f.time,
        };
        let history = vec![
            (1, f.created()),
            (2, other.created()),
            (3, other.added()),
            (4, invitation.clone()),
            (5, f.added()),
        ];
        let state = Discovery::replay(&history, f.user);
        let visible: Vec<_> = history
            .iter()
            .filter(|(_, event)| state.visible(event, f.user))
            .map(|(id, _)| *id)
            .collect();
        assert_eq!(visible, [1, 5]);
        let nonmember = Discovery::replay(&history, UserId::new());
        assert!(
            history
                .iter()
                .all(|(_, event)| !nonmember.visible(event, f.user))
        );
    }

    #[test]
    fn access_changes_reset_even_if_the_final_role_is_the_same() {
        let f = Fixture::new();
        let mut history = vec![(1, f.created()), (2, f.added())];
        let before = Discovery::replay(&history, f.user).revision;
        history.push((3, f.removed()));
        let removed = Discovery::replay(&history, f.user);
        assert!(!removed.eligible(f.org));
        assert_ne!(before, removed.revision);
        history.push((4, f.added()));
        let rejoined = Discovery::replay(&history, f.user);
        assert!(rejoined.eligible(f.org));
        assert_ne!(before, rejoined.revision);
        history.push((5, f.added()));
        assert_ne!(
            rejoined.revision,
            Discovery::replay(&history, f.user).revision
        );
        history.push((6, f.deleted()));
        assert!(!Discovery::replay(&history, f.user).eligible(f.org));
    }

    #[test]
    fn unrelated_organizations_do_not_invalidate_discovery() {
        let f = Fixture::new();
        let other = Fixture::new();
        let mut history = vec![(1, f.created()), (2, f.added())];
        let before = Discovery::replay(&history, f.user).revision;
        history.extend([
            (3, other.created()),
            (4, other.added()),
            (5, other.deleted()),
        ]);
        assert_eq!(before, Discovery::replay(&history, f.user).revision);
    }

    #[test]
    fn memberships_in_missing_or_deleted_organizations_are_not_eligible() {
        let f = Fixture::new();
        assert!(!Discovery::replay(&[(1, f.added())], f.user).eligible(f.org));
        let state = Discovery::replay(
            &[(1, f.created()), (2, f.added()), (3, f.deleted())],
            f.user,
        );
        assert!(!state.eligible(f.org));
        assert!(!state.visible(&f.created(), f.user));
    }
}
