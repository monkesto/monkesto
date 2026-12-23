use super::event::{OrganizationEvent, OwnershipEvent};
use super::member::MemberState;
use super::{MembershipRole, OrganizationError, OrganizationId, OrganizationState};
use crate::AppState;
use crate::authn::{ADMINS, AuthSession, UserId, get_user};
use crate::authority::{Actor, Authority};
use crate::time::{DefaultTimeProvider, TimeProvider, Timestamp};
use axum::extract::{Form, Path, State};
use axum::http::StatusCode;
use disintegrate::{Decision, StateMutate, StateQuery};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, StateQuery, Clone, Serialize, Deserialize)]
#[state_query(OwnershipEvent)]
pub(super) struct Owners {
    #[id]
    organization_id: OrganizationId,
    users: HashSet<UserId>,
}

impl Owners {
    pub(super) fn new(organization_id: OrganizationId) -> Self {
        Self {
            organization_id,
            users: HashSet::new(),
        }
    }

    pub(super) fn contains(&self, user: UserId) -> bool {
        self.users.contains(&user)
    }
}

impl StateMutate for Owners {
    fn mutate(&mut self, event: OwnershipEvent) {
        match event {
            OwnershipEvent::OwnerAdded { owner_id, .. } => {
                self.users.insert(owner_id);
            }
            OwnershipEvent::OwnerRemoved { owner_id, .. } => {
                self.users.remove(&owner_id);
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum OwnerAction {
    Add,
    Remove,
}

#[derive(Deserialize)]
pub(super) struct OwnerForm {
    owner_id: String,
    action: OwnerAction,
}

struct ChangeOwner {
    organization_id: OrganizationId,
    owner_id: UserId,
    actor: UserId,
    site_admin: bool,
    action: OwnerAction,
    timestamp: Timestamp,
}

impl Decision for ChangeOwner {
    type Event = OrganizationEvent;
    type StateQuery = (OrganizationState, Owners, MemberState);
    type Error = OrganizationError;

    fn state_query(&self) -> Self::StateQuery {
        (
            OrganizationState::new(self.organization_id),
            Owners::new(self.organization_id),
            MemberState::new(self.organization_id, self.owner_id),
        )
    }

    fn process(
        &self,
        (organization, owners, member): &Self::StateQuery,
    ) -> Result<Vec<Self::Event>, Self::Error> {
        if !organization.status.valid() {
            return Err(OrganizationError::OrganizationNotFound(
                self.organization_id,
            ));
        }
        let authority = Authority::Direct(Actor::User(self.actor));
        let event = match self.action {
            OwnerAction::Add => {
                if !self.site_admin && !owners.contains(self.actor) {
                    return Err(OrganizationError::AuthorityError(()));
                }
                if !matches!(
                    member.role,
                    Some(MembershipRole::Member | MembershipRole::Admin)
                ) {
                    return Err(OrganizationError::OwnershipRequiresMembership);
                }
                if owners.contains(self.owner_id) {
                    return Ok(Vec::new());
                }
                OrganizationEvent::OwnerAdded {
                    organization_id: self.organization_id,
                    owner_id: self.owner_id,
                    authority,
                    timestamp: self.timestamp,
                }
            }
            OwnerAction::Remove => {
                if !owners.contains(self.actor) {
                    return Err(OrganizationError::AuthorityError(()));
                }
                if !owners.contains(self.owner_id) {
                    return Ok(Vec::new());
                }
                if owners.users.len() == 1 {
                    return Err(OrganizationError::LastOrganizationOwner);
                }
                OrganizationEvent::OwnerRemoved {
                    organization_id: self.organization_id,
                    owner_id: self.owner_id,
                    authority,
                    timestamp: self.timestamp,
                }
            }
        };
        Ok(vec![event])
    }
}

pub(super) async fn change_owner(
    session: AuthSession,
    State(state): State<AppState>,
    Path(organization_id): Path<String>,
    Form(form): Form<OwnerForm>,
) -> Result<StatusCode, OrganizationError> {
    let actor = get_user(session)?;
    let organization_id = organization_id.parse()?;
    let service = state.organization_service;
    let events = service
        .decision_maker
        .make(ChangeOwner {
            organization_id,
            owner_id: form.owner_id.parse()?,
            actor: actor.id,
            site_admin: ADMINS.contains(&actor.email),
            action: form.action,
            timestamp: DefaultTimeProvider.get_time(),
        })
        .await?;
    if let Some(event) = events.last() {
        service.wait_for(event.id()).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum AssignableRole {
    Member,
    Admin,
}

#[derive(Deserialize)]
pub(super) struct RoleForm {
    role: AssignableRole,
}

struct AssignOwnRole {
    organization_id: OrganizationId,
    actor: UserId,
    role: MembershipRole,
    timestamp: Timestamp,
}

impl Decision for AssignOwnRole {
    type Event = OrganizationEvent;
    type StateQuery = (OrganizationState, Owners, MemberState);
    type Error = OrganizationError;

    fn state_query(&self) -> Self::StateQuery {
        (
            OrganizationState::new(self.organization_id),
            Owners::new(self.organization_id),
            MemberState::new(self.organization_id, self.actor),
        )
    }

    fn process(
        &self,
        (organization, owners, member): &Self::StateQuery,
    ) -> Result<Vec<Self::Event>, Self::Error> {
        if !organization.status.valid() {
            return Err(OrganizationError::OrganizationNotFound(
                self.organization_id,
            ));
        }
        if !owners.contains(self.actor) {
            return Err(OrganizationError::AuthorityError(()));
        }
        if !matches!(
            member.role,
            Some(MembershipRole::Member | MembershipRole::Admin)
        ) {
            return Err(OrganizationError::OwnershipRequiresMembership);
        }
        if member.role == Some(self.role) {
            return Ok(Vec::new());
        }
        Ok(vec![OrganizationEvent::MemberRoleChanged {
            organization_id: self.organization_id,
            member_id: self.actor,
            role: self.role,
            authority: Authority::Direct(Actor::User(self.actor)),
            timestamp: self.timestamp,
        }])
    }
}

pub(super) async fn assign_own_role(
    session: AuthSession,
    State(state): State<AppState>,
    Path(organization_id): Path<String>,
    Form(form): Form<RoleForm>,
) -> Result<StatusCode, OrganizationError> {
    let actor = get_user(session)?;
    let organization_id = organization_id.parse()?;
    let role = match form.role {
        AssignableRole::Member => MembershipRole::Member,
        AssignableRole::Admin => MembershipRole::Admin,
    };
    let service = state.organization_service;
    let events = service
        .decision_maker
        .make(AssignOwnRole {
            organization_id,
            actor: actor.id,
            role,
            timestamp: DefaultTimeProvider.get_time(),
        })
        .await?;
    if let Some(event) = events.last() {
        service.wait_for(event.id()).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monkesto::organization::storage::StoredOrganizationEvent;
    use crate::status::Status;

    fn timestamp() -> Timestamp {
        Timestamp("2026-12-23T12:00:00Z".parse().unwrap())
    }

    #[sqlx::test(migrations = false)]
    #[ignore = "requires a PostgreSQL DATABASE_URL for disposable test databases"]
    async fn concurrent_removals_leave_one_owner(
        pool: sqlx::PgPool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        use crate::name::Name;
        use disintegrate::EventStore;
        use disintegrate_postgres::{PgSnapshotter, WithPgSnapshot, decision_maker};

        let events = super::super::OrganizationEventStore::try_new(pool.clone())
            .await?
            .event_store;
        let decisions = decision_maker(
            events.clone(),
            WithPgSnapshot::new(PgSnapshotter::try_new(pool, 10).await?),
        );
        let organization_id = OrganizationId::new();
        let first = UserId::new();
        let second = UserId::new();
        let site_admin = UserId::new();
        let authority = Authority::Direct(Actor::User(site_admin));
        let timestamp = timestamp();
        events
            .append_without_validation(vec![
                OrganizationEvent::Created {
                    organization_id,
                    name: Name::try_new("Ownership test".into())?,
                    authority,
                    timestamp,
                },
                OrganizationEvent::MemberAdded {
                    organization_id,
                    member_id: first,
                    role: MembershipRole::Member,
                    authority,
                    timestamp,
                },
                OrganizationEvent::MemberAdded {
                    organization_id,
                    member_id: second,
                    role: MembershipRole::Member,
                    authority,
                    timestamp,
                },
            ])
            .await?;

        let change = |actor, owner_id, site_admin, action| ChangeOwner {
            organization_id,
            actor,
            owner_id,
            site_admin,
            action,
            timestamp,
        };
        for owner_id in [first, second] {
            decisions
                .make(change(site_admin, owner_id, true, OwnerAction::Add))
                .await?;
        }
        let self_assignment = decisions
            .make(AssignOwnRole {
                organization_id,
                actor: first,
                role: MembershipRole::Admin,
                timestamp,
            })
            .await?;
        assert_eq!(self_assignment.len(), 1);

        let (left, right) = tokio::join!(
            decisions.make(change(first, first, false, OwnerAction::Remove)),
            decisions.make(change(second, second, false, OwnerAction::Remove)),
        );
        assert_ne!(left.is_ok(), right.is_ok());
        let remaining = if left.is_ok() { second } else { first };
        let remove_last = decisions
            .make(change(remaining, remaining, false, OwnerAction::Remove))
            .await;
        assert!(matches!(
            remove_last,
            Err(disintegrate::DecisionError::Domain(
                OrganizationError::LastOrganizationOwner
            ))
        ));
        Ok(())
    }

    #[test]
    fn owners_and_site_admins_can_add_active_members() {
        let mut decision = ChangeOwner {
            organization_id: OrganizationId::new(),
            owner_id: UserId::new(),
            actor: UserId::new(),
            site_admin: false,
            action: OwnerAction::Add,
            timestamp: timestamp(),
        };
        let mut state = decision.state_query();
        state.0.status = Status::Valid;
        state.2.role = Some(MembershipRole::Member);
        assert!(matches!(
            decision.process(&state),
            Err(OrganizationError::AuthorityError(()))
        ));

        decision.site_admin = true;
        state.2.role = Some(MembershipRole::Pending);
        assert!(matches!(
            decision.process(&state),
            Err(OrganizationError::OwnershipRequiresMembership)
        ));
        state.2.role = Some(MembershipRole::Member);
        let first = decision.process(&state).unwrap().remove(0);
        assert!(
            matches!(first, OrganizationEvent::OwnerAdded { owner_id, .. } if owner_id == decision.owner_id)
        );
        assert_eq!(
            OrganizationEvent::try_from(StoredOrganizationEvent::from(first.clone())).unwrap(),
            first
        );

        state.1.mutate(OwnershipEvent::OwnerAdded {
            organization_id: decision.organization_id,
            owner_id: decision.owner_id,
            authority: Authority::Direct(Actor::User(decision.actor)),
            timestamp: decision.timestamp,
        });
        assert!(decision.process(&state).unwrap().is_empty());

        let owner = decision.owner_id;
        decision.owner_id = UserId::new();
        state.2 = MemberState::new(decision.organization_id, decision.owner_id);
        state.2.role = Some(MembershipRole::Admin);
        assert!(
            decision.process(&state).is_ok(),
            "a site admin can add a co-owner"
        );
        decision.site_admin = false;
        decision.actor = owner;
        assert!(
            decision.process(&state).is_ok(),
            "an owner can add a co-owner"
        );
    }

    #[test]
    fn removal_requires_ownership_and_leaves_an_owner() {
        let owner = UserId::new();
        let mut decision = ChangeOwner {
            organization_id: OrganizationId::new(),
            owner_id: owner,
            actor: UserId::new(),
            site_admin: true,
            action: OwnerAction::Remove,
            timestamp: timestamp(),
        };
        let mut state = decision.state_query();
        state.0.status = Status::Valid;
        state.1.users.insert(owner);
        assert!(matches!(
            decision.process(&state),
            Err(OrganizationError::AuthorityError(()))
        ));
        decision.actor = owner;
        assert!(matches!(
            decision.process(&state),
            Err(OrganizationError::LastOrganizationOwner)
        ));

        state.1.users.insert(UserId::new());
        let removed = decision.process(&state).unwrap().remove(0);
        assert!(
            matches!(removed, OrganizationEvent::OwnerRemoved { owner_id, .. } if owner_id == owner)
        );
        assert_eq!(
            OrganizationEvent::try_from(StoredOrganizationEvent::from(removed.clone())).unwrap(),
            removed
        );
    }

    #[test]
    fn self_assignment_requires_ownership_and_changes_only_the_role() {
        let decision = AssignOwnRole {
            organization_id: OrganizationId::new(),
            actor: UserId::new(),
            role: MembershipRole::Admin,
            timestamp: timestamp(),
        };
        let mut state = decision.state_query();
        state.0.status = Status::Valid;
        state.2.role = Some(MembershipRole::Member);
        assert!(matches!(
            decision.process(&state),
            Err(OrganizationError::AuthorityError(()))
        ));
        state.1.users.insert(decision.actor);
        let events = decision.process(&state).unwrap();
        assert!(
            matches!(&events[..], [OrganizationEvent::MemberRoleChanged {
            member_id, role: MembershipRole::Admin, authority, ..
        }] if *member_id == decision.actor && authority.user_id() == Some(decision.actor))
        );
        assert_eq!(state.1.users.len(), 1);
    }
}
