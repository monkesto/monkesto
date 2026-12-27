// Disintegrate's event macro uses manual swaps.
#![allow(clippy::manual_swap)]

pub(crate) mod public;

use crate::authn::UserId;
use crate::authority::Authority;
use crate::email::Email;
use crate::monkesto::organization::storage::StoredOrganizationEvent;
use crate::monkesto::organization::storage::stored_organization_event;
use crate::monkesto::organization::storage::stored_organization_event::PayloadKind;
use crate::name::Name;
use crate::organization::join_code::JoinCodeId;
use crate::organization::{InviteId, MembershipRole, MembershipRoles, OrganizationId};
use crate::proto::DecodeError;
use crate::proto::DecodeError::EnumRequired;
use crate::time::Timestamp;
use disintegrate::Event;

#[derive(Clone, Debug, PartialEq, Eq, Event)]
#[stream(OrgEvent, [Created, Deleted])]
#[stream(OwnershipEvent, [OwnerAdded, OwnerRemoved])]
#[stream(InvitationEvent, [UserInvitedById, UserInvitedByEmail, InvitationAccepted, InvitationRevoked])]
#[stream(MemberEvent, [MemberAdded, LegacyMemberAdded, MemberRemoved, MemberRoleChanged, RoleAssigned, RoleUnassigned])]
#[stream(JoinCodeEvent, [JoinCodePublished, JoinCodeUnpublished])]
pub enum OrganizationEvent {
    Created {
        #[id]
        organization_id: OrganizationId,
        name: Name,
        authority: Authority,
        timestamp: Timestamp,
    },

    Deleted {
        #[id]
        organization_id: OrganizationId,
        authority: Authority,
        timestamp: Timestamp,
    },

    UserInvitedById {
        #[id]
        organization_id: OrganizationId,
        #[id]
        invitee_id: UserId,
        #[id]
        invite_id: InviteId,
        roles: MembershipRoles,
        authority: Authority,
        timestamp: Timestamp,
    },

    // Email invitations also support provisioning an initial admin before account creation.
    // inviting a member by id will still send an invite email
    UserInvitedByEmail {
        #[id]
        organization_id: OrganizationId,
        #[id]
        invitee_email: Email,
        #[id]
        invite_id: InviteId,
        roles: MembershipRoles,
        authority: Authority,
        timestamp: Timestamp,
    },

    InvitationRevoked {
        #[id]
        organization_id: OrganizationId,
        #[id]
        invite_id: InviteId,
        authority: Authority,
        timestamp: Timestamp,
    },

    InvitationAccepted {
        #[id]
        organization_id: OrganizationId,
        #[id]
        invite_id: InviteId,
        authority: Authority,
        timestamp: Timestamp,
    },

    MemberAdded {
        #[id]
        organization_id: OrganizationId,
        #[id]
        member_id: UserId,
        authority: Authority,
        timestamp: Timestamp,
    },

    // Historical events keep the grants attached to the original event ID.
    LegacyMemberAdded {
        #[id]
        organization_id: OrganizationId,
        #[id]
        member_id: UserId,
        role: Option<MembershipRole>,
        authority: Authority,
        timestamp: Timestamp,
    },

    MemberRemoved {
        #[id]
        organization_id: OrganizationId,
        #[id]
        member_id: UserId,
        authority: Authority,
        timestamp: Timestamp,
    },
    OwnerAdded {
        #[id]
        organization_id: OrganizationId,
        #[id]
        owner_id: UserId,
        authority: Authority,
        timestamp: Timestamp,
    },
    OwnerRemoved {
        #[id]
        organization_id: OrganizationId,
        #[id]
        owner_id: UserId,
        authority: Authority,
        timestamp: Timestamp,
    },
    // Retained for replay of historical role replacements.
    MemberRoleChanged {
        #[id]
        organization_id: OrganizationId,
        #[id]
        member_id: UserId,
        role: Option<MembershipRole>,
        authority: Authority,
        timestamp: Timestamp,
    },
    RoleAssigned {
        #[id]
        organization_id: OrganizationId,
        #[id]
        member_id: UserId,
        role: MembershipRole,
        authority: Authority,
        timestamp: Timestamp,
    },
    RoleUnassigned {
        #[id]
        organization_id: OrganizationId,
        #[id]
        member_id: UserId,
        role: MembershipRole,
        authority: Authority,
        timestamp: Timestamp,
    },
    JoinCodePublished {
        #[id]
        organization_id: OrganizationId,
        #[id]
        join_code_id: JoinCodeId,
        authority: Authority,
        timestamp: Timestamp,
    },

    JoinCodeUnpublished {
        #[id]
        organization_id: OrganizationId,
        #[id]
        join_code_id: JoinCodeId,
        authority: Authority,
        timestamp: Timestamp,
    },
}

impl From<OrganizationEvent> for StoredOrganizationEvent {
    fn from(organization_event: OrganizationEvent) -> Self {
        let (payload, authority, timestamp) = match organization_event {
            OrganizationEvent::Created {
                organization_id,
                name,
                authority,
                timestamp,
            } => {
                let payload = PayloadKind::Created(stored_organization_event::Created {
                    organization_id: organization_id.into(),
                    name: name.to_string(),
                });

                (payload, authority, timestamp)
            }

            OrganizationEvent::Deleted {
                organization_id,
                authority,
                timestamp,
            } => {
                let payload = PayloadKind::Deleted(stored_organization_event::Deleted {
                    organization_id: organization_id.into(),
                });

                (payload, authority, timestamp)
            }
            OrganizationEvent::UserInvitedById {
                organization_id,
                invitee_id,
                invite_id,
                roles,
                authority,
                timestamp,
            } => {
                let payload =
                    PayloadKind::UserInvitedById(stored_organization_event::UserInvitedById {
                        organization_id: organization_id.into(),
                        invitee_id: invitee_id.into(),
                        invite_id: invite_id.into(),
                        role: None,
                        roles: roles
                            .into_iter()
                            .map(|role| stored_role(role) as i32)
                            .collect(),
                    });

                (payload, authority, timestamp)
            }
            OrganizationEvent::UserInvitedByEmail {
                organization_id,
                invitee_email,
                invite_id,
                roles,
                authority,
                timestamp,
            } => {
                let payload = PayloadKind::UserInvitedByEmail(
                    stored_organization_event::UserInvitedByEmail {
                        organization_id: organization_id.into(),
                        invitee_email: invitee_email.to_string(),
                        invite_id: invite_id.into(),
                        role: None,
                        roles: roles
                            .into_iter()
                            .map(|role| stored_role(role) as i32)
                            .collect(),
                    },
                );

                (payload, authority, timestamp)
            }
            OrganizationEvent::InvitationRevoked {
                organization_id,
                invite_id,
                authority,
                timestamp,
            } => {
                let payload =
                    PayloadKind::InvitationRevoked(stored_organization_event::InvitationRevoked {
                        organization_id: organization_id.into(),
                        invite_id: invite_id.into(),
                    });

                (payload, authority, timestamp)
            }
            OrganizationEvent::InvitationAccepted {
                organization_id,
                invite_id,
                authority,
                timestamp,
            } => (
                PayloadKind::InvitationAccepted(stored_organization_event::InvitationAccepted {
                    organization_id: organization_id.into(),
                    invite_id: invite_id.into(),
                }),
                authority,
                timestamp,
            ),
            OrganizationEvent::MemberAdded {
                organization_id,
                member_id,
                authority,
                timestamp,
            } => (
                PayloadKind::MemberAdded(stored_organization_event::MemberAdded {
                    organization_id: organization_id.into(),
                    member_id: member_id.into(),
                    role: None,
                }),
                authority,
                timestamp,
            ),
            OrganizationEvent::LegacyMemberAdded {
                organization_id,
                member_id,
                role,
                authority,
                timestamp,
            } => {
                let payload = PayloadKind::MemberAdded(stored_organization_event::MemberAdded {
                    organization_id: organization_id.into(),
                    member_id: member_id.into(),
                    role: Some(stored_legacy_role(role)),
                });

                (payload, authority, timestamp)
            }
            OrganizationEvent::MemberRemoved {
                organization_id,
                member_id,
                authority,
                timestamp,
            } => {
                let payload =
                    PayloadKind::MemberRemoved(stored_organization_event::MemberRemoved {
                        organization_id: organization_id.into(),
                        member_id: member_id.into(),
                    });

                (payload, authority, timestamp)
            }
            OrganizationEvent::OwnerAdded {
                organization_id,
                owner_id,
                authority,
                timestamp,
            } => (
                PayloadKind::OwnerAdded(stored_organization_event::OwnerAdded {
                    organization_id: organization_id.into(),
                    owner_id: owner_id.into(),
                }),
                authority,
                timestamp,
            ),
            OrganizationEvent::OwnerRemoved {
                organization_id,
                owner_id,
                authority,
                timestamp,
            } => (
                PayloadKind::OwnerRemoved(stored_organization_event::OwnerRemoved {
                    organization_id: organization_id.into(),
                    owner_id: owner_id.into(),
                }),
                authority,
                timestamp,
            ),
            OrganizationEvent::MemberRoleChanged {
                organization_id,
                member_id,
                role,
                authority,
                timestamp,
            } => (
                PayloadKind::MemberRoleChanged(stored_organization_event::MemberRoleChanged {
                    organization_id: organization_id.into(),
                    member_id: member_id.into(),
                    role: stored_legacy_role(role),
                }),
                authority,
                timestamp,
            ),
            OrganizationEvent::RoleAssigned {
                organization_id,
                member_id,
                role,
                authority,
                timestamp,
            } => (
                PayloadKind::RoleAssigned(stored_organization_event::RoleAssignment {
                    organization_id: organization_id.into(),
                    member_id: member_id.into(),
                    role: stored_role(role) as i32,
                }),
                authority,
                timestamp,
            ),
            OrganizationEvent::RoleUnassigned {
                organization_id,
                member_id,
                role,
                authority,
                timestamp,
            } => (
                PayloadKind::RoleUnassigned(stored_organization_event::RoleAssignment {
                    organization_id: organization_id.into(),
                    member_id: member_id.into(),
                    role: stored_role(role) as i32,
                }),
                authority,
                timestamp,
            ),
            OrganizationEvent::JoinCodePublished {
                organization_id,
                join_code_id,
                authority,
                timestamp,
            } => (
                PayloadKind::JoinCodePublished(stored_organization_event::JoinCodePublished {
                    organization_id: organization_id.into(),
                    join_code_id: join_code_id.to_string(),
                }),
                authority,
                timestamp,
            ),
            OrganizationEvent::JoinCodeUnpublished {
                organization_id,
                join_code_id,
                authority,
                timestamp,
            } => (
                PayloadKind::JoinCodeUnpublished(stored_organization_event::JoinCodeUnpublished {
                    organization_id: organization_id.into(),
                    join_code_id: join_code_id.to_string(),
                }),
                authority,
                timestamp,
            ),
        };

        StoredOrganizationEvent {
            authority: authority.into(),
            timestamp: timestamp.into(),
            payload_kind: Some(payload),
        }
    }
}

impl TryFrom<StoredOrganizationEvent> for OrganizationEvent {
    type Error = DecodeError;

    fn try_from(event: StoredOrganizationEvent) -> Result<Self, Self::Error> {
        let authority = event.authority.try_into()?;
        let timestamp = event.timestamp.try_into()?;

        let event = match event.payload_kind.ok_or(EnumRequired)? {
            PayloadKind::Created(ev) => OrganizationEvent::Created {
                organization_id: ev.organization_id.try_into()?,
                name: Name::try_new(ev.name)?,
                authority,
                timestamp,
            },
            PayloadKind::Deleted(ev) => OrganizationEvent::Deleted {
                organization_id: ev.organization_id.try_into()?,
                authority,
                timestamp,
            },
            PayloadKind::UserInvitedById(ev) => OrganizationEvent::UserInvitedById {
                organization_id: ev.organization_id.try_into()?,
                invitee_id: ev.invitee_id.try_into()?,
                invite_id: ev.invite_id.try_into()?,
                roles: invitation_roles(ev.roles, ev.role)?,
                authority,
                timestamp,
            },
            PayloadKind::UserInvitedByEmail(ev) => OrganizationEvent::UserInvitedByEmail {
                organization_id: ev.organization_id.try_into()?,
                invitee_email: Email::try_new(ev.invitee_email)?,
                invite_id: ev.invite_id.try_into()?,
                roles: invitation_roles(ev.roles, ev.role)?,
                authority,
                timestamp,
            },
            PayloadKind::InvitationRevoked(ev) => OrganizationEvent::InvitationRevoked {
                organization_id: ev.organization_id.try_into()?,
                invite_id: ev.invite_id.try_into()?,
                authority,
                timestamp,
            },
            PayloadKind::InvitationAccepted(ev) => OrganizationEvent::InvitationAccepted {
                organization_id: ev.organization_id.try_into()?,
                invite_id: ev.invite_id.try_into()?,
                authority,
                timestamp,
            },
            PayloadKind::MemberAdded(ev) => {
                let organization_id = ev.organization_id.try_into()?;
                let member_id = ev.member_id.try_into()?;
                match ev.role {
                    Some(role) => OrganizationEvent::LegacyMemberAdded {
                        organization_id,
                        member_id,
                        role: legacy_role(role)?,
                        authority,
                        timestamp,
                    },
                    None => OrganizationEvent::MemberAdded {
                        organization_id,
                        member_id,
                        authority,
                        timestamp,
                    },
                }
            }
            PayloadKind::MemberRemoved(ev) => OrganizationEvent::MemberRemoved {
                organization_id: ev.organization_id.try_into()?,
                member_id: ev.member_id.try_into()?,
                authority,
                timestamp,
            },
            PayloadKind::OwnerAdded(ev) => OrganizationEvent::OwnerAdded {
                organization_id: ev.organization_id.try_into()?,
                owner_id: ev.owner_id.try_into()?,
                authority,
                timestamp,
            },
            PayloadKind::OwnerRemoved(ev) => OrganizationEvent::OwnerRemoved {
                organization_id: ev.organization_id.try_into()?,
                owner_id: ev.owner_id.try_into()?,
                authority,
                timestamp,
            },
            PayloadKind::MemberRoleChanged(ev) => OrganizationEvent::MemberRoleChanged {
                organization_id: ev.organization_id.try_into()?,
                member_id: ev.member_id.try_into()?,
                role: legacy_role(ev.role)?,
                authority,
                timestamp,
            },
            PayloadKind::RoleAssigned(ev) => OrganizationEvent::RoleAssigned {
                organization_id: ev.organization_id.try_into()?,
                member_id: ev.member_id.try_into()?,
                role: legacy_role(ev.role)?.ok_or(EnumRequired)?,
                authority,
                timestamp,
            },
            PayloadKind::RoleUnassigned(ev) => OrganizationEvent::RoleUnassigned {
                organization_id: ev.organization_id.try_into()?,
                member_id: ev.member_id.try_into()?,
                role: legacy_role(ev.role)?.ok_or(EnumRequired)?,
                authority,
                timestamp,
            },
            PayloadKind::JoinCodePublished(ev) => OrganizationEvent::JoinCodePublished {
                organization_id: ev.organization_id.try_into()?,
                join_code_id: JoinCodeId::parse(&ev.join_code_id)
                    .map_err(|_| DecodeError::Deserialize)?,
                authority,
                timestamp,
            },
            PayloadKind::JoinCodeUnpublished(ev) => OrganizationEvent::JoinCodeUnpublished {
                organization_id: ev.organization_id.try_into()?,
                join_code_id: JoinCodeId::parse(&ev.join_code_id)
                    .map_err(|_| DecodeError::Deserialize)?,
                authority,
                timestamp,
            },
        };

        Ok(event)
    }
}

fn stored_role(role: MembershipRole) -> crate::monkesto::organization::storage::MembershipRole {
    use crate::monkesto::organization::storage::MembershipRole as StoredRole;
    match role {
        MembershipRole::Member => StoredRole::Member,
        MembershipRole::Admin => StoredRole::Admin,
    }
}

fn stored_legacy_role(role: Option<MembershipRole>) -> i32 {
    role.map_or(
        crate::monkesto::organization::storage::MembershipRole::Pending,
        stored_role,
    ) as i32
}

fn legacy_role(role: i32) -> Result<Option<MembershipRole>, DecodeError> {
    use crate::monkesto::organization::storage::MembershipRole as StoredRole;
    Ok(
        match StoredRole::try_from(role).map_err(|_| EnumRequired)? {
            StoredRole::Member => Some(MembershipRole::Member),
            StoredRole::Admin => Some(MembershipRole::Admin),
            StoredRole::Pending => None,
        },
    )
}

fn invitation_roles(roles: Vec<i32>, legacy: Option<i32>) -> Result<MembershipRoles, DecodeError> {
    match legacy {
        Some(role) if roles.is_empty() => Ok(legacy_role(role)?.into_iter().collect()),
        _ => roles
            .into_iter()
            .map(|role| legacy_role(role)?.ok_or(EnumRequired))
            .collect(),
    }
}
