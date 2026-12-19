//! Expense owns organization discovery and applies its application eligibility policy.
use crate::{
    AppState,
    authn::{AuthSession, UserId},
    organization::{MembershipRole, OrganizationId, event::OrganizationEvent},
};
use axum::{
    Json, Router,
    extract::{Extension, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{
        IntoResponse,
        sse::{Event, KeepAlive, Sse},
    },
    routing::get,
};
use disintegrate_postgres::PgEventId;
use futures_util::{StreamExt, TryStreamExt};
use prost_reflect::{DescriptorPool, DynamicMessage};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct Discovery {
    active: HashSet<OrganizationId>,
    roles: HashMap<OrganizationId, MembershipRole>,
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
                    if state.roles.contains_key(organization_id) {
                        state.revision = *id;
                    }
                }
                OrganizationEvent::MemberAdded {
                    organization_id,
                    member_id,
                    role,
                    ..
                } if *member_id == user => {
                    state.roles.insert(*organization_id, *role);
                    state.revision = *id;
                }
                OrganizationEvent::MemberRemoved {
                    organization_id,
                    member_id,
                    ..
                } if *member_id == user => {
                    state.roles.remove(organization_id);
                    state.revision = *id;
                }
                _ => {}
            }
        }
        state
    }
    fn eligible(&self, org: OrganizationId) -> bool {
        self.active.contains(&org)
            && super::eligible_membership(org, self.roles.get(&org).copied()).is_some()
    }
    fn eligible_organizations(&self) -> impl Iterator<Item = OrganizationId> + '_ {
        self.roles.keys().copied().filter(|org| self.eligible(*org))
    }
    fn context(&self, user: UserId, selected: Option<OrganizationId>) -> Context {
        let mut eligible = self.eligible_organizations();
        let first = eligible.next();
        Context {
            access: self.key(user),
            has_organizations: first.is_some(),
            only_organization_id: if eligible.next().is_none() {
                first.map(|org| org.to_string())
            } else {
                None
            },
            selected_available: selected.map(|org| self.eligible(org)),
        }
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
            | OrganizationEvent::MemberRemoved {
                organization_id,
                member_id,
                ..
            } => *member_id == user && self.eligible(*organization_id),
            _ => false,
        }
    }
    fn key(&self, user: UserId) -> String {
        // Include current eligible organizations so app availability can affect discovery.
        // When flags are introduced, also include their durable revision to catch toggles offline.
        let mut eligible: Vec<_> = self
            .eligible_organizations()
            .map(|org| org.to_string())
            .collect();
        eligible.sort();
        hex::encode(Sha256::digest(
            format!("{user}:{}:{}", self.revision, eligible.join(",")).as_bytes(),
        ))
    }
}

#[derive(Deserialize)]
struct DiscoveryQuery {
    after: Option<String>,
    access: Option<String>,
    selected: Option<String>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Context {
    access: String,
    has_organizations: bool,
    only_organization_id: Option<String>,
    selected_available: Option<bool>,
}

pub(super) fn router(shutdown: CancellationToken) -> Router<AppState> {
    Router::new()
        .route("/expense/organizations/access", get(context))
        .route("/expense/organizations/events", get(events))
        .layer(Extension(shutdown))
}

async fn context(
    session: AuthSession,
    State(state): State<AppState>,
    Query(query): Query<DiscoveryQuery>,
) -> Result<impl IntoResponse, StatusCode> {
    let user = session.user.ok_or(StatusCode::UNAUTHORIZED)?;
    let selected = query
        .selected
        .map(|id| id.parse::<OrganizationId>())
        .transpose()
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    let history = state
        .organization_service
        .membership_history(user.id, 0)
        .await
        .map_err(|error| {
            crate::tracing::error!(%error, "expense discovery failed");
            StatusCode::INTERNAL_SERVER_ERROR
        })?;
    let discovery = Discovery::replay(&history, user.id);
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(discovery.context(user.id, selected)),
    ))
}

async fn events(
    session: AuthSession,
    State(state): State<AppState>,
    Extension(shutdown): Extension<CancellationToken>,
    headers: HeaderMap,
    Query(query): Query<DiscoveryQuery>,
) -> Result<impl IntoResponse, StatusCode> {
    let user = session.user.ok_or(StatusCode::UNAUTHORIZED)?;
    let guard = state
        .authn_service
        .stream_guard(&session.session)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let cursor = match headers.get("last-event-id") {
        Some(value) => value.to_str().map_err(|_| StatusCode::BAD_REQUEST)?,
        None => query.after.as_deref().unwrap_or("0"),
    };
    let mut cursor = cursor
        .parse::<PgEventId>()
        .ok()
        .filter(|id| *id >= 0)
        .ok_or(StatusCode::BAD_REQUEST)?;
    let service = state.organization_service;
    let stream = async_stream::try_stream! {
        let pool = DescriptorPool::decode(include_bytes!(concat!(env!("OUT_DIR"), "/monkesto-descriptors.bin")).as_slice())?;
        let descriptor = pool.get_message_by_name("monkesto.organization.OrganizationEvent").expect("organization descriptor");
        let mut history: Vec<(PgEventId, OrganizationEvent)> = Vec::new();
        let mut expected = query.access;
        yield Event::default().comment("connected");
        loop {
            let last = history.last().map(|(id, _)| *id).unwrap_or(0);
            history.extend(service.membership_history(user.id, last).await?);
            let discovery = Discovery::replay(&history, user.id);
            let key = discovery.key(user.id);
            if expected.as_ref().is_some_and(|old| *old != key) || (cursor > 0 && expected.is_none()) || cursor > history.last().map(|(id, _)| *id).unwrap_or(0) {
                yield Event::default().event("reset").data("{}"); break;
            }
            expected = Some(key);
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
                    |error| crate::tracing::warn!(%error, "expense discovery feed failed"),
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
        fn added(&self, role: MembershipRole) -> OrganizationEvent {
            OrganizationEvent::MemberAdded {
                organization_id: self.org,
                member_id: self.user,
                role,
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
            role: MembershipRole::Member,
            authority: f.authority,
            timestamp: f.time,
        };
        for role in [
            MembershipRole::Member,
            MembershipRole::Admin,
            MembershipRole::Pending,
        ] {
            let history = vec![
                (1, f.created()),
                (2, other.created()),
                (3, other.added(MembershipRole::Admin)),
                (4, invitation.clone()),
                (5, f.added(role)),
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
    }

    #[test]
    fn discovery_only_suggests_an_organization_when_exactly_one_is_eligible() {
        let first = Fixture::new();
        let second = Fixture {
            user: first.user,
            ..Fixture::new()
        };
        let mut history = vec![(1, first.created()), (2, second.created())];
        let context = |history: &[_]| {
            Discovery::replay(history, first.user).context(first.user, Some(second.org))
        };
        let empty = context(&history);
        assert!(!empty.has_organizations);
        assert_eq!(empty.only_organization_id, None);
        history.push((3, first.added(MembershipRole::Pending)));
        let single = context(&history);
        assert!(single.has_organizations);
        assert_eq!(single.only_organization_id, Some(first.org.to_string()));
        assert_eq!(single.selected_available, Some(false));
        history.push((4, second.added(MembershipRole::Member)));
        let multiple = context(&history);
        assert!(multiple.has_organizations);
        assert_eq!(multiple.only_organization_id, None);
        assert_eq!(multiple.selected_available, Some(true));
        history.push((5, first.deleted()));
        assert_eq!(
            context(&history).only_organization_id,
            Some(second.org.to_string())
        );
    }

    #[test]
    fn access_changes_reset_even_if_the_final_role_is_the_same() {
        let f = Fixture::new();
        let mut history = vec![(1, f.created()), (2, f.added(MembershipRole::Admin))];
        let before = Discovery::replay(&history, f.user).key(f.user);
        history.push((3, f.removed()));
        let removed = Discovery::replay(&history, f.user);
        assert!(!removed.eligible(f.org));
        assert_ne!(before, removed.key(f.user));
        history.push((4, f.added(MembershipRole::Admin)));
        let rejoined = Discovery::replay(&history, f.user);
        assert!(rejoined.eligible(f.org));
        assert_ne!(before, rejoined.key(f.user));
        history.push((5, f.added(MembershipRole::Member)));
        assert_ne!(
            rejoined.key(f.user),
            Discovery::replay(&history, f.user).key(f.user)
        );
        history.push((6, f.deleted()));
        assert!(!Discovery::replay(&history, f.user).eligible(f.org));
    }

    #[test]
    fn unrelated_organizations_do_not_invalidate_discovery() {
        let f = Fixture::new();
        let other = Fixture::new();
        let mut history = vec![(1, f.created()), (2, f.added(MembershipRole::Member))];
        let before = Discovery::replay(&history, f.user).key(f.user);
        history.extend([
            (3, other.created()),
            (4, other.added(MembershipRole::Admin)),
            (5, other.deleted()),
        ]);
        assert_eq!(before, Discovery::replay(&history, f.user).key(f.user));
    }

    #[test]
    fn memberships_in_missing_or_deleted_organizations_are_not_eligible() {
        let f = Fixture::new();
        assert!(!Discovery::replay(&[(1, f.added(MembershipRole::Admin))], f.user).eligible(f.org));
        let state = Discovery::replay(
            &[
                (1, f.created()),
                (2, f.added(MembershipRole::Admin)),
                (3, f.deleted()),
            ],
            f.user,
        );
        assert!(!state.eligible(f.org));
        assert!(!state.visible(&f.created(), f.user));
    }
}
