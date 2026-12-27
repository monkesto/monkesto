use crate::authn::UserId;
use crate::authority::{Actor, Authority};
use crate::event_id::GetEventId;
use crate::organization::event::{MemberEvent, OrganizationEvent};
use crate::organization::invitation::{InvitationKind, InvitationState};
use crate::organization::{
    InviteId, Membership, MembershipRole, OrganizationError, OrganizationId, OrganizationService,
    OrganizationState,
};
use crate::time::Timestamp;
use axum_test::expect_json::__private::serde_trampoline::{Deserialize, Serialize};
use disintegrate::{Decision, StateMutate, StateQuery};
use disintegrate_postgres::PgEventId;

#[derive(Debug, StateQuery, Clone, Serialize, Deserialize)]
#[state_query(MemberEvent)]
pub struct MembershipState {
    #[id]
    pub organization_id: OrganizationId,
    #[id]
    pub member_id: UserId,
    pub membership: Option<Membership>,
}

impl MembershipState {
    pub fn new(organization_id: OrganizationId, member_id: UserId) -> Self {
        Self {
            organization_id,
            member_id,
            membership: None,
        }
    }
}

impl StateMutate for MembershipState {
    fn mutate(&mut self, event: Self::Event) {
        apply_membership_event(&mut self.membership, event);
    }
}

pub(super) fn apply_membership_event(membership: &mut Option<Membership>, event: MemberEvent) {
    match (membership.as_mut(), event) {
        (_, MemberEvent::MemberAdded { .. }) => *membership = Some(Membership::default()),
        (_, MemberEvent::LegacyMemberAdded { role, .. }) => {
            *membership = Some(Membership {
                roles: role.into_iter().collect(),
            });
        }
        (_, MemberEvent::MemberRemoved { .. }) => *membership = None,
        (Some(member), MemberEvent::MemberRoleChanged { role, .. }) => {
            member.roles = role.into_iter().collect();
        }
        (Some(member), MemberEvent::RoleAssigned { role, .. }) => {
            member.roles.insert(role);
        }
        (Some(member), MemberEvent::RoleUnassigned { role, .. }) => {
            member.roles.remove(&role);
        }
        (None, _) => {}
    }
}

impl MemberEvent {
    pub(crate) fn member_id(&self) -> UserId {
        match self {
            Self::MemberAdded { member_id, .. }
            | Self::LegacyMemberAdded { member_id, .. }
            | Self::MemberRemoved { member_id, .. }
            | Self::MemberRoleChanged { member_id, .. }
            | Self::RoleAssigned { member_id, .. }
            | Self::RoleUnassigned { member_id, .. } => *member_id,
        }
    }
}

impl MembershipState {
    pub fn for_authority(organization_id: OrganizationId, authority: Authority) -> Self {
        Self::new(organization_id, authority.user_id().unwrap_or_default())
    }

    pub fn authorize_admin(&self, authority: Authority) -> Result<(), OrganizationError> {
        match authority.actor() {
            Actor::System => Ok(()),
            Actor::User(id)
                if id == self.member_id
                    && self
                        .membership
                        .as_ref()
                        .is_some_and(|member| member.has_role(MembershipRole::Admin)) =>
            {
                Ok(())
            }
            _ => Err(OrganizationError::AuthorityError(())),
        }
    }
}

pub struct AddMember {
    organization_id: OrganizationId,
    member_id: UserId,
    invite_id: InviteId,
    authority: Authority,
    timestamp: Timestamp,
}

impl Decision for AddMember {
    type Event = OrganizationEvent;
    type StateQuery = (OrganizationState, InvitationState, MembershipState);
    type Error = OrganizationError;

    fn state_query(&self) -> Self::StateQuery {
        (
            OrganizationState::new(self.organization_id),
            InvitationState::new(self.organization_id, self.invite_id),
            MembershipState::new(self.organization_id, self.member_id),
        )
    }

    fn process(
        &self,
        (org_state, invite_state, member_state): &Self::StateQuery,
    ) -> Result<Vec<Self::Event>, Self::Error> {
        if !invite_state.status.active() {
            return Err(OrganizationError::InviteNotFound(self.invite_id));
        }

        if !org_state.status.valid() {
            return Err(OrganizationError::OrganizationNotFound(
                self.organization_id,
            ));
        }

        if member_state.membership.is_some() {
            return Err(OrganizationError::ExistingMemberInvited(self.member_id));
        }

        // we can't validate in this handler whether an email invite matches the added user
        if let InvitationKind::User(id) = invite_state.invitation_kind
            && id != self.member_id
        {
            return Err(OrganizationError::IdInviteMismatch {
                expected_id: id,
                found_id: self.member_id,
            });
        }

        let mut events = vec![OrganizationEvent::MemberAdded {
            organization_id: self.organization_id,
            member_id: self.member_id,
            authority: self.authority,
            timestamp: self.timestamp,
        }];
        events.extend(
            invite_state
                .roles
                .iter()
                .map(|&role| OrganizationEvent::RoleAssigned {
                    organization_id: self.organization_id,
                    member_id: self.member_id,
                    role,
                    authority: self.authority,
                    timestamp: self.timestamp,
                }),
        );
        events.push(OrganizationEvent::InvitationAccepted {
            organization_id: self.organization_id,
            invite_id: self.invite_id,
            authority: self.authority,
            timestamp: self.timestamp,
        });
        Ok(events)
    }
}

fn current_membership(
    (organization, member): &(OrganizationState, MembershipState),
) -> Option<Membership> {
    organization
        .status
        .valid()
        .then(|| member.membership.clone())
        .flatten()
}

impl OrganizationService {
    /// Returns the current membership only when the organization exists and is not deleted.
    /// Reads committed events directly, independently of asynchronous projections.
    pub async fn membership(
        &self,
        organization_id: OrganizationId,
        user_id: UserId,
    ) -> Result<Option<Membership>, OrganizationError> {
        Ok(self.membership_access(organization_id, user_id).await?.0)
    }

    /// The revision covers organization lifecycle and this user's membership events.
    pub(crate) async fn membership_access(
        &self,
        organization_id: OrganizationId,
        user_id: UserId,
    ) -> Result<(Option<Membership>, PgEventId), OrganizationError> {
        use disintegrate::{EventStore, IntoState, MultiState, StatePart, StreamItem};
        use futures_util::TryStreamExt;
        let mut states = (
            StatePart::<PgEventId, _>::new(0, OrganizationState::new(organization_id)),
            StatePart::<PgEventId, _>::new(0, MembershipState::new(organization_id, user_id)),
        );
        let query: disintegrate::StreamQuery<PgEventId, OrganizationEvent> = states.query_all();
        let mut events = self.event_store.event_store.stream(&query);
        let mut revision = 0;
        while let Some(item) = events
            .try_next()
            .await
            .map_err(|error| OrganizationError::DisintegrateEvent(Box::new(error)))?
        {
            if let StreamItem::Event(event) = item {
                revision = event.id();
                states.mutate_all(event);
            }
        }
        // The store's End marker is a global watermark, not an access revision.
        Ok((current_membership(&states.into_state()), revision))
    }

    /// Current memberships for an organization's roster, read from committed events.
    pub(crate) async fn members(
        &self,
        organization_id: OrganizationId,
    ) -> Result<std::collections::HashMap<UserId, Membership>, OrganizationError> {
        use disintegrate::{EventStore, StreamItem, query};
        use futures_util::TryStreamExt;
        let query: disintegrate::StreamQuery<PgEventId, OrganizationEvent> =
            query!(super::event::OrgEvent; organization_id == organization_id)
                .cast::<OrganizationEvent>()
                .union(
                    &query!(MemberEvent; organization_id == organization_id)
                        .cast::<OrganizationEvent>(),
                );
        let mut events = self.event_store.event_store.stream(&query);
        let mut active = false;
        let mut members = std::collections::HashMap::new();
        while let Some(item) = events
            .try_next()
            .await
            .map_err(|error| OrganizationError::DisintegrateEvent(Box::new(error)))?
        {
            if let StreamItem::Event(event) = item {
                match event.into_inner() {
                    OrganizationEvent::Created { .. } => active = true,
                    OrganizationEvent::Deleted { .. } => {
                        active = false;
                        members.clear();
                    }
                    event if active => {
                        if let Ok(event) = MemberEvent::try_from(event) {
                            let user_id = event.member_id();
                            let mut membership = members.remove(&user_id);
                            apply_membership_event(&mut membership, event);
                            if let Some(membership) = membership {
                                members.insert(user_id, membership);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(members)
    }

    /// Lifecycle history and only this user's membership history for application discovery.
    pub(crate) async fn membership_history(
        &self,
        user_id: UserId,
        after: PgEventId,
    ) -> Result<Vec<(PgEventId, OrganizationEvent)>, OrganizationError> {
        use disintegrate::{EventStore, StreamItem};
        use futures_util::TryStreamExt;
        // Lifecycle events have no user identifier, so union their query with memberships.
        let query: disintegrate::StreamQuery<PgEventId, OrganizationEvent> =
            disintegrate::query!(super::event::OrgEvent)
                .cast::<OrganizationEvent>()
                .union(
                    &disintegrate::query!(MemberEvent; member_id == user_id)
                        .cast::<OrganizationEvent>(),
                )
                .change_origin(after);
        let mut stream = self.event_store.event_store.stream(&query);
        let mut history = Vec::new();
        while let Some(item) = stream
            .try_next()
            .await
            .map_err(|error| OrganizationError::DisintegrateEvent(Box::new(error)))?
        {
            if let StreamItem::Event(event) = item {
                history.push((event.id(), event.into_inner()));
            }
        }
        Ok(history)
    }

    pub async fn accept_invite(
        &self,
        organization_id: OrganizationId,
        invite_id: InviteId,
        expected_user_id: UserId,
        timestamp: Timestamp,
    ) -> Result<PgEventId, OrganizationError> {
        let invitation = self.get_invite(organization_id, invite_id).await?;

        let member_id = match invitation.invitation_kind {
            InvitationKind::Email(email) => self.authn_service.lookup_user_id(&email).await?,
            InvitationKind::User(id) => id,
        };

        if expected_user_id != member_id {
            return Err(OrganizationError::IdInviteMismatch {
                expected_id: expected_user_id,
                found_id: member_id,
            });
        }

        loop {
            match self
                .decision_maker
                .make(AddMember {
                    organization_id,
                    member_id,
                    invite_id,
                    authority: Authority::Direct(Actor::User(member_id)),
                    timestamp,
                })
                .await
            {
                Ok(events) => return Ok(events.event_id()),
                Err(error) if super::is_concurrency_error(&error) => continue,
                Err(error) => return Err(error.into()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acceptance_assigns_offered_roles_and_rejects_existing_members() {
        let organization_id = OrganizationId::new();
        let member_id = UserId::new();
        let invite_id = InviteId::new();
        let decision = AddMember {
            organization_id,
            member_id,
            invite_id,
            authority: Authority::Direct(Actor::User(member_id)),
            timestamp: Timestamp("2026-12-15T12:00:00Z".parse().unwrap()),
        };
        let mut state = decision.state_query();
        state.0.status = crate::status::Status::Valid;
        state.1.status = super::super::invitation::InvitationStatus::Active;
        state.1.invitation_kind = InvitationKind::User(member_id);
        for roles in [
            vec![],
            vec![MembershipRole::Admin],
            vec![MembershipRole::Member, MembershipRole::Admin],
        ] {
            state.1.roles = roles.iter().copied().collect();
            let events = decision.process(&state).unwrap();
            assert!(matches!(events[0], OrganizationEvent::MemberAdded { .. }));
            assert!(
                matches!(events.last().unwrap(), OrganizationEvent::InvitationAccepted { invite_id: id, .. } if *id == invite_id)
            );
            let assigned: Vec<_> = events[1..events.len() - 1]
                .iter()
                .map(|event| {
                    let OrganizationEvent::RoleAssigned { role, .. } = event else {
                        panic!("expected a role assignment");
                    };
                    *role
                })
                .collect();
            assert_eq!(assigned, roles);
            for event in events {
                let stored = crate::monkesto::organization::storage::StoredOrganizationEvent::from(
                    event.clone(),
                );
                assert_eq!(OrganizationEvent::try_from(stored).unwrap(), event);
            }
        }
        state.2.membership = Some(Membership::default());
        assert!(matches!(
            decision.process(&state),
            Err(OrganizationError::ExistingMemberInvited(_))
        ));
    }
}

#[cfg(test)]
mod membership_tests {
    use super::*;
    use crate::{name::Name, organization::MembershipRole};
    use disintegrate::{IntoState, MultiState, PersistedEvent, StatePart};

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
                time: Timestamp("2026-12-15T12:00:00Z".parse().unwrap()),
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
            OrganizationEvent::LegacyMemberAdded {
                organization_id: self.org,
                member_id: self.user,
                role: Some(role),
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
        fn replay(&self, events: Vec<OrganizationEvent>) -> Option<Membership> {
            // Use the same filtered state parts as EventSourcedStateStore::load.
            let mut states = (
                StatePart::<PgEventId, _>::new(0, OrganizationState::new(self.org)),
                StatePart::<PgEventId, _>::new(0, MembershipState::new(self.org, self.user)),
            );
            for (id, event) in (1..).zip(events) {
                states.mutate_all(PersistedEvent::new(id, event));
            }
            current_membership(&states.into_state())
        }
    }

    #[test]
    fn returns_member_and_admin_roles() {
        let f = Fixture::new();
        for role in [MembershipRole::Member, MembershipRole::Admin] {
            assert_eq!(
                f.replay(vec![f.created(), f.added(role)]),
                Some(Membership {
                    roles: [role].into_iter().collect()
                })
            );
        }
    }

    #[test]
    fn unassigning_last_role_and_rejoining_leave_roleless_membership() {
        let f = Fixture::new();
        let added = OrganizationEvent::MemberAdded {
            organization_id: f.org,
            member_id: f.user,
            authority: f.authority,
            timestamp: f.time,
        };
        let unassigned = OrganizationEvent::RoleUnassigned {
            organization_id: f.org,
            member_id: f.user,
            role: MembershipRole::Admin,
            authority: f.authority,
            timestamp: f.time,
        };
        assert_eq!(
            f.replay(vec![
                f.created(),
                f.added(MembershipRole::Admin),
                unassigned
            ]),
            Some(Membership::default())
        );
        assert_eq!(
            f.replay(vec![
                f.created(),
                f.added(MembershipRole::Admin),
                f.removed(),
                added
            ]),
            Some(Membership::default())
        );
    }

    #[test]
    fn nonexistent_organization_or_nonmember_has_no_membership() {
        let f = Fixture::new();
        assert_eq!(f.replay(vec![]), None);
        assert_eq!(f.replay(vec![f.created()]), None);
        // A membership alone cannot establish that the organization exists.
        assert_eq!(f.replay(vec![f.added(MembershipRole::Admin)]), None);
    }

    #[test]
    fn removed_member_has_no_membership_until_added_again() {
        let f = Fixture::new();
        assert_eq!(
            f.replay(vec![
                f.created(),
                f.added(MembershipRole::Admin),
                f.removed()
            ]),
            None
        );
        assert_eq!(
            f.replay(vec![
                f.created(),
                f.added(MembershipRole::Admin),
                f.removed(),
                f.added(MembershipRole::Member)
            ]),
            Some(Membership {
                roles: [MembershipRole::Member].into_iter().collect()
            })
        );
    }

    #[test]
    fn deleted_organization_has_no_membership() {
        let f = Fixture::new();
        assert_eq!(
            f.replay(vec![
                f.created(),
                f.added(MembershipRole::Admin),
                f.deleted()
            ]),
            None
        );
    }

    #[test]
    fn other_users_and_organizations_do_not_grant_access() {
        let f = Fixture::new();
        let other_user = Fixture {
            org: f.org,
            ..Fixture::new()
        };
        let other_org = Fixture {
            user: f.user,
            ..Fixture::new()
        };
        assert_eq!(
            f.replay(vec![
                f.created(),
                other_user.added(MembershipRole::Admin),
                other_org.created(),
                other_org.added(MembershipRole::Admin)
            ]),
            None
        );
        assert_eq!(
            f.replay(vec![
                f.created(),
                f.added(MembershipRole::Member),
                other_user.removed(),
                other_org.deleted()
            ]),
            Some(Membership {
                roles: [MembershipRole::Member].into_iter().collect()
            })
        );
    }
}
