//! Public encoding shared by application-owned organization views.
use super::OrganizationEvent;
use crate::monkesto::organization::OrganizationEvent as Message;

pub(crate) fn message(event: OrganizationEvent) -> (&'static str, Message) {
    use crate::monkesto::organization::organization_event::{self as wire, Change};
    use OrganizationEvent::*;
    let organization_id = crate::organization::access::organization_id(&event).to_string();
    let role_name = |role| match role {
        crate::organization::MembershipRole::Member => "member".to_owned(),
        crate::organization::MembershipRole::Admin => "admin".to_owned(),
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
