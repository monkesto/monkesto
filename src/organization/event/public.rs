//! Public encoding shared by application-owned organization views.
use super::OrganizationEvent;
use crate::monkesto::organization::OrganizationEvent as Message;

pub(crate) fn message(event: OrganizationEvent) -> (&'static str, Message) {
    use crate::monkesto::organization::organization_event::{self as wire, Change};
    use OrganizationEvent::*;
    let organization_id = crate::organization::access::organization_id(&event).to_string();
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
            roles,
            authority,
            timestamp,
            ..
        } => (
            "UserInvitedById",
            Change::UserInvitedById(wire::InvitedById {
                invite_id: invite_id.to_string(),
                invitee_id: invitee_id.to_string(),
                roles: roles
                    .into_iter()
                    .map(|role| role.as_str().to_owned())
                    .collect(),
            }),
            authority,
            timestamp,
        ),
        UserInvitedByEmail {
            invite_id,
            invitee_email,
            roles,
            authority,
            timestamp,
            ..
        } => (
            "UserInvitedByEmail",
            Change::UserInvitedByEmail(wire::InvitedByEmail {
                invite_id: invite_id.to_string(),
                invitee_email: invitee_email.to_string(),
                roles: roles
                    .into_iter()
                    .map(|role| role.as_str().to_owned())
                    .collect(),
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
            authority,
            timestamp,
            ..
        } => (
            "MemberAdded",
            Change::MemberAdded(wire::MemberAdded {
                member_id: member_id.to_string(),
                legacy_roles: Vec::new(),
                email: String::new(),
            }),
            authority,
            timestamp,
        ),
        LegacyMemberAdded {
            member_id,
            role,
            authority,
            timestamp,
            ..
        } => (
            "MemberAdded",
            Change::MemberAdded(wire::MemberAdded {
                member_id: member_id.to_string(),
                legacy_roles: role
                    .into_iter()
                    .map(|role| role.as_str().to_owned())
                    .collect(),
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
        OwnerAdded {
            owner_id,
            authority,
            timestamp,
            ..
        } => (
            "OwnerAdded",
            Change::OwnerAdded(wire::Owner {
                owner_id: owner_id.to_string(),
            }),
            authority,
            timestamp,
        ),
        OwnerRemoved {
            owner_id,
            authority,
            timestamp,
            ..
        } => (
            "OwnerRemoved",
            Change::OwnerRemoved(wire::Owner {
                owner_id: owner_id.to_string(),
            }),
            authority,
            timestamp,
        ),
        MemberRoleChanged {
            member_id,
            role,
            authority,
            timestamp,
            ..
        } => (
            "MemberRoleChanged",
            Change::MemberRoleChanged(wire::MemberRoleChanged {
                member_id: member_id.to_string(),
                role: role
                    .map(|role| role.as_str())
                    .unwrap_or_default()
                    .to_owned(),
            }),
            authority,
            timestamp,
        ),
        RoleAssigned {
            member_id,
            role,
            authority,
            timestamp,
            ..
        } => (
            "RoleAssigned",
            Change::RoleAssigned(wire::RoleAssignment {
                member_id: member_id.to_string(),
                role: role.as_str().to_owned(),
            }),
            authority,
            timestamp,
        ),
        RoleUnassigned {
            member_id,
            role,
            authority,
            timestamp,
            ..
        } => (
            "RoleUnassigned",
            Change::RoleUnassigned(wire::RoleAssignment {
                member_id: member_id.to_string(),
                role: role.as_str().to_owned(),
            }),
            authority,
            timestamp,
        ),
        JoinCodePublished {
            join_code_id,
            authority,
            timestamp,
            ..
        } => (
            "JoinCodePublished",
            Change::JoinCodePublished(wire::JoinCode {
                join_code_id: join_code_id.to_string(),
                path: format!("/join/{}", join_code_id),
            }),
            authority,
            timestamp,
        ),
        JoinCodeUnpublished {
            join_code_id,
            authority,
            timestamp,
            ..
        } => (
            "JoinCodeUnpublished",
            Change::JoinCodeUnpublished(wire::JoinCode {
                join_code_id: join_code_id.to_string(),
                path: String::new(),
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
