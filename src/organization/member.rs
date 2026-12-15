use crate::authn::UserId;
use crate::authority::{Actor, Authority};
use crate::event_id::GetEventId;
use crate::organization::event::{MemberEvent, OrganizationEvent};
use crate::organization::invitation::{InvitationKind, InviteState};
use crate::organization::{
    InviteId, OrganizationError, OrganizationId, OrganizationService, OrganizationState,
};
use crate::time::Timestamp;
use axum_test::expect_json::__private::serde_trampoline::{Deserialize, Serialize};
use disintegrate::{Decision, StateMutate, StateQuery};
use disintegrate_postgres::PgEventId;

#[derive(Debug, StateQuery, Clone, Serialize, Deserialize)]
#[state_query(MemberEvent)]
pub struct MemberState {
    #[id]
    pub organization_id: OrganizationId,
    #[id]
    pub member_id: UserId,
    pub role: Option<super::MembershipRole>,
}

impl MemberState {
    pub fn new(organization_id: OrganizationId, member_id: UserId) -> Self {
        Self {
            organization_id,
            member_id,
            role: None,
        }
    }
}

impl StateMutate for MemberState {
    fn mutate(&mut self, event: Self::Event) {
        match event {
            MemberEvent::MemberAdded { role, .. } => {
                self.role = Some(role);
            }
            MemberEvent::MemberRemoved { .. } => {
                self.role = None;
            }
        }
    }
}

impl MemberState {
    pub fn for_authority(organization_id: OrganizationId, authority: Authority) -> Self {
        Self::new(organization_id, authority.user_id().unwrap_or_default())
    }

    pub fn authorize_admin(&self, authority: Authority) -> Result<(), OrganizationError> {
        match authority.actor() {
            Actor::System => Ok(()),
            Actor::User(id)
                if id == self.member_id && self.role == Some(super::MembershipRole::Admin) =>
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
    type StateQuery = (OrganizationState, InviteState, MemberState);
    type Error = OrganizationError;

    fn state_query(&self) -> Self::StateQuery {
        (
            OrganizationState::new(self.organization_id),
            InviteState::new(self.organization_id, self.invite_id),
            MemberState::new(self.organization_id, self.member_id),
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

        if member_state.role.is_some() {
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

        Ok(vec![
            OrganizationEvent::MemberAdded {
                organization_id: self.organization_id,
                member_id: self.member_id,
                role: invite_state.role,
                authority: self.authority,
                timestamp: self.timestamp,
            },
            OrganizationEvent::InvitationAccepted {
                organization_id: self.organization_id,
                invite_id: self.invite_id,
                authority: self.authority,
                timestamp: self.timestamp,
            },
        ])
    }
}

impl OrganizationService {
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

        Ok(self
            .decision_maker
            .make(AddMember {
                organization_id,
                member_id,
                invite_id,
                authority: Authority::Direct(Actor::User(member_id)),
                timestamp,
            })
            .await?
            .event_id())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::organization::MembershipRole;

    #[test]
    fn acceptance_uses_invited_role_and_rejects_existing_admin() {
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
        for role in [MembershipRole::Member, MembershipRole::Admin] {
            state.1.role = role;
            let events = decision.process(&state).unwrap();
            assert!(
                matches!(events[0], OrganizationEvent::MemberAdded { role: actual, .. } if actual == role)
            );
            assert!(
                matches!(events[1], OrganizationEvent::InvitationAccepted { invite_id: id, .. } if id == invite_id)
            );
            for event in events {
                let stored = crate::monkesto::organization::storage::StoredOrganizationEvent::from(
                    event.clone(),
                );
                assert_eq!(OrganizationEvent::try_from(stored).unwrap(), event);
            }
        }
        state.2.role = Some(MembershipRole::Admin);
        assert!(matches!(
            decision.process(&state),
            Err(OrganizationError::ExistingMemberInvited(_))
        ));
    }
}
