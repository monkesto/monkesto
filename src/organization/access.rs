//! Read authorization is evaluated against current event-derived state, including on replay.
use super::{
    InviteId, Membership, MembershipRole, OrganizationId,
    event::{MemberEvent, OrganizationEvent},
    member::apply_membership_event,
};
use crate::{authn::UserId, email::Email};
use disintegrate_postgres::PgEventId;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct Access {
    pub revision: PgEventId,
    active: HashSet<OrganizationId>,
    memberships: HashMap<OrganizationId, Membership>,
    owns: HashSet<OrganizationId>,
    own_invites: HashSet<(OrganizationId, InviteId)>,
    pending: HashSet<(OrganizationId, InviteId)>,
    global: bool,
}

impl Access {
    pub fn from_history(
        history: &[(PgEventId, OrganizationEvent)],
        user: UserId,
        email: &Email,
        global: bool,
    ) -> Self {
        let mut access = Self {
            global,
            ..Self::default()
        };
        for (id, event) in history {
            let org = organization_id(event);
            match event {
                OrganizationEvent::Created { .. } => {
                    access.active.insert(org);
                }
                OrganizationEvent::Deleted { .. } => {
                    access.active.remove(&org);
                    let owned = access.owns.remove(&org);
                    if access.memberships.remove(&org).is_some()
                        || owned
                        || access.own_invites.iter().any(|(o, _)| *o == org)
                    {
                        access.revision = *id;
                    }
                }
                OrganizationEvent::OwnerAdded { owner_id, .. } if *owner_id == user => {
                    access.owns.insert(org);
                    access.revision = *id;
                }
                OrganizationEvent::OwnerRemoved { owner_id, .. } if *owner_id == user => {
                    access.owns.remove(&org);
                    access.revision = *id;
                }
                OrganizationEvent::UserInvitedById {
                    invitee_id,
                    invite_id,
                    ..
                } if *invitee_id == user => {
                    access.own_invites.insert((org, *invite_id));
                    access.pending.insert((org, *invite_id));
                    access.revision = *id;
                }
                OrganizationEvent::UserInvitedByEmail {
                    invitee_email,
                    invite_id,
                    ..
                } if invitee_email == email => {
                    access.own_invites.insert((org, *invite_id));
                    access.pending.insert((org, *invite_id));
                    access.revision = *id;
                }
                OrganizationEvent::InvitationAccepted { invite_id, .. }
                | OrganizationEvent::InvitationRevoked { invite_id, .. }
                    if access.own_invites.contains(&(org, *invite_id)) =>
                {
                    access.pending.remove(&(org, *invite_id));
                    access.revision = *id;
                }
                _ => {
                    if let Ok(event) = MemberEvent::try_from(event.clone())
                        && event.member_id() == user
                    {
                        let mut membership = access.memberships.remove(&org);
                        apply_membership_event(&mut membership, event);
                        if let Some(membership) = membership {
                            access.memberships.insert(org, membership);
                        }
                        access.revision = *id;
                    }
                }
            }
        }
        if global {
            access.revision = 0;
        }
        access
    }

    pub fn key(&self, user: UserId, email: &Email) -> String {
        hex::encode(Sha256::digest(
            format!("{user}:{email}:{}:{}", self.global, self.revision).as_bytes(),
        ))
    }

    pub fn visible(&self, event: &OrganizationEvent, user: UserId) -> bool {
        if self.global {
            return true;
        }
        let org = organization_id(event);
        if !self.active.contains(&org) {
            return false;
        }
        let member = self.memberships.get(&org);
        if member.is_some_and(|member| member.has_role(MembershipRole::Admin)) {
            return true;
        }
        match event {
            OrganizationEvent::Created { .. } | OrganizationEvent::Deleted { .. } => {
                member.is_some()
                    || self.owns.contains(&org)
                    || self.pending.iter().any(|(o, _)| *o == org)
            }
            OrganizationEvent::MemberAdded { member_id, .. }
            | OrganizationEvent::MemberRemoved { member_id, .. }
            | OrganizationEvent::LegacyMemberAdded { member_id, .. }
            | OrganizationEvent::RoleAssigned { member_id, .. }
            | OrganizationEvent::RoleUnassigned { member_id, .. }
            | OrganizationEvent::MemberRoleChanged { member_id, .. } => {
                self.owns.contains(&org) || (member.is_some() && *member_id == user)
            }
            OrganizationEvent::OwnerAdded { .. } | OrganizationEvent::OwnerRemoved { .. } => {
                self.owns.contains(&org)
            }
            OrganizationEvent::UserInvitedById { invite_id, .. }
            | OrganizationEvent::UserInvitedByEmail { invite_id, .. }
            | OrganizationEvent::InvitationAccepted { invite_id, .. }
            | OrganizationEvent::InvitationRevoked { invite_id, .. } => {
                self.pending.contains(&(org, *invite_id))
            }
            OrganizationEvent::JoinCodePublished { .. }
            | OrganizationEvent::JoinCodeUnpublished { .. } => false,
        }
    }
}

pub(super) fn organization_id(event: &OrganizationEvent) -> OrganizationId {
    match event {
        OrganizationEvent::Created {
            organization_id, ..
        }
        | OrganizationEvent::Deleted {
            organization_id, ..
        }
        | OrganizationEvent::UserInvitedById {
            organization_id, ..
        }
        | OrganizationEvent::UserInvitedByEmail {
            organization_id, ..
        }
        | OrganizationEvent::InvitationAccepted {
            organization_id, ..
        }
        | OrganizationEvent::InvitationRevoked {
            organization_id, ..
        }
        | OrganizationEvent::MemberAdded {
            organization_id, ..
        }
        | OrganizationEvent::LegacyMemberAdded {
            organization_id, ..
        }
        | OrganizationEvent::RoleAssigned {
            organization_id, ..
        }
        | OrganizationEvent::RoleUnassigned {
            organization_id, ..
        }
        | OrganizationEvent::MemberRemoved {
            organization_id, ..
        }
        | OrganizationEvent::OwnerAdded {
            organization_id, ..
        }
        | OrganizationEvent::OwnerRemoved {
            organization_id, ..
        }
        | OrganizationEvent::MemberRoleChanged {
            organization_id, ..
        }
        | OrganizationEvent::JoinCodePublished {
            organization_id, ..
        }
        | OrganizationEvent::JoinCodeUnpublished {
            organization_id, ..
        } => *organization_id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        authority::{Actor, Authority},
        name::Name,
        time::Timestamp,
    };

    struct Fixture {
        org: OrganizationId,
        user: UserId,
        other: UserId,
        email: Email,
        authority: Authority,
        time: Timestamp,
    }
    impl Fixture {
        fn new() -> Self {
            let user = UserId::new();
            Self {
                org: OrganizationId::new(),
                user,
                other: UserId::new(),
                email: Email::try_new("member@example.com").unwrap(),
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
        fn member(&self, user: UserId, role: MembershipRole) -> OrganizationEvent {
            OrganizationEvent::LegacyMemberAdded {
                organization_id: self.org,
                member_id: user,
                role: Some(role),
                authority: self.authority,
                timestamp: self.time,
            }
        }
        fn invite(&self, id: InviteId, email: Email) -> OrganizationEvent {
            OrganizationEvent::UserInvitedByEmail {
                organization_id: self.org,
                invitee_email: email,
                invite_id: id,
                roles: [MembershipRole::Admin].into_iter().collect(),
                authority: self.authority,
                timestamp: self.time,
            }
        }
        fn access(&self, history: &[(PgEventId, OrganizationEvent)]) -> Access {
            Access::from_history(history, self.user, &self.email, false)
        }
    }

    #[test]
    fn members_see_organization_history_and_only_their_own_membership() {
        let f = Fixture::new();
        let history = vec![
            (1, f.created()),
            (2, f.member(f.other, MembershipRole::Admin)),
            (
                3,
                f.invite(
                    InviteId::new(),
                    Email::try_new("private@example.com").unwrap(),
                ),
            ),
            (4, f.member(f.user, MembershipRole::Member)),
        ];
        let access = f.access(&history);
        let visible: Vec<_> = history
            .iter()
            .filter(|(_, e)| access.visible(e, f.user))
            .map(|(id, _)| *id)
            .collect();
        assert_eq!(visible, [1, 4]);
        assert_eq!(access.revision, 4);
        let mut history = history;
        history.push((
            5,
            OrganizationEvent::RoleAssigned {
                organization_id: f.org,
                member_id: f.user,
                role: MembershipRole::Admin,
                authority: f.authority,
                timestamp: f.time,
            },
        ));
        let access = f.access(&history);
        assert!(history.iter().all(|(_, e)| access.visible(e, f.user)));
        assert_eq!(access.revision, 5);
        history.push((
            6,
            OrganizationEvent::RoleUnassigned {
                organization_id: f.org,
                member_id: f.user,
                role: MembershipRole::Admin,
                authority: f.authority,
                timestamp: f.time,
            },
        ));
        let access = f.access(&history);
        assert_eq!(access.revision, 6);
        assert!(!access.visible(&history[2].1, f.user));
        assert!(access.visible(&history[3].1, f.user));
    }

    #[test]
    fn pending_invitees_see_only_their_invitation_and_org_context() {
        let f = Fixture::new();
        let invite = InviteId::new();
        let mut history = vec![
            (1, f.created()),
            (2, f.invite(invite, f.email.clone())),
            (3, f.member(f.other, MembershipRole::Admin)),
        ];
        let access = f.access(&history);
        assert!(access.visible(&history[0].1, f.user));
        assert!(access.visible(&history[1].1, f.user));
        assert!(!access.visible(&history[2].1, f.user));
        history.push((
            4,
            OrganizationEvent::InvitationRevoked {
                organization_id: f.org,
                invite_id: invite,
                authority: f.authority,
                timestamp: f.time,
            },
        ));
        let access = f.access(&history);
        assert_eq!(access.revision, 4);
        assert!(history.iter().all(|(_, e)| !access.visible(e, f.user)));
    }

    #[test]
    fn removal_deletion_and_rejoining_invalidate_even_an_offline_client() {
        let f = Fixture::new();
        let mut history = vec![
            (1, f.created()),
            (2, f.member(f.user, MembershipRole::Admin)),
        ];
        let before = f.access(&history).key(f.user, &f.email);
        history.push((
            3,
            OrganizationEvent::MemberRemoved {
                organization_id: f.org,
                member_id: f.user,
                authority: f.authority,
                timestamp: f.time,
            },
        ));
        let removed = f.access(&history);
        assert!(history.iter().all(|(_, e)| !removed.visible(e, f.user)));
        assert_ne!(before, removed.key(f.user, &f.email));
        history.push((4, f.member(f.user, MembershipRole::Admin)));
        assert_ne!(before, f.access(&history).key(f.user, &f.email));
        history.push((
            5,
            OrganizationEvent::Deleted {
                organization_id: f.org,
                authority: f.authority,
                timestamp: f.time,
            },
        ));
        assert!(
            history
                .iter()
                .all(|(_, e)| !f.access(&history).visible(e, f.user))
        );
        let global = Access::from_history(&history, f.user, &f.email, true);
        assert!(history.iter().all(|(_, e)| global.visible(e, f.user)));
        assert_ne!(global.key(f.user, &f.email), before);
    }

    #[test]
    fn invitation_acceptance_changes_access_and_other_orgs_stay_private() {
        let f = Fixture::new();
        let other = Fixture::new();
        let invite = InviteId::new();
        let mut history = vec![
            (1, f.created()),
            (2, other.created()),
            (
                3,
                OrganizationEvent::UserInvitedById {
                    organization_id: f.org,
                    invite_id: invite,
                    invitee_id: f.user,
                    roles: [MembershipRole::Member].into_iter().collect(),
                    authority: f.authority,
                    timestamp: f.time,
                },
            ),
        ];
        let before = f.access(&history).key(f.user, &f.email);
        assert!(!f.access(&history).visible(&history[1].1, f.user));
        history.extend([
            (4, f.member(f.user, MembershipRole::Member)),
            (
                5,
                OrganizationEvent::InvitationAccepted {
                    organization_id: f.org,
                    invite_id: invite,
                    authority: f.authority,
                    timestamp: f.time,
                },
            ),
        ]);
        let access = f.access(&history);
        assert_ne!(access.key(f.user, &f.email), before);
        assert!(!access.visible(&history[1].1, f.user));
        assert!(!access.visible(&history[2].1, f.user));
        assert!(access.visible(&history[3].1, f.user));
    }
}
