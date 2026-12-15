use crate::authn::user::UserError;
use crate::authn::{EmailService, UserId};
use crate::authority::Authority;
use crate::email::Email;
use crate::event_id::GetEventId;
use crate::organization::MembershipRole;
use crate::organization::event::OrganizationEvent::UserInvitedById;
use crate::organization::event::{InvitationEvent, OrganizationEvent};
use crate::organization::member::MemberState;
use crate::organization::{
    InviteId, OrganizationError, OrganizationId, OrganizationService, OrganizationState,
};
use crate::time::Timestamp;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum_login::tracing::info;
use axum_test::expect_json::__private::serde_trampoline::{Deserialize, Serialize};
use chrono::{DateTime, Duration, Utc};
use disintegrate::{Decision, StateMutate, StateQuery};
use disintegrate_postgres::PgEventId;
use hmac::{Hmac, KeyInit, Mac};
use resend_rs::types::CreateEmailBaseOptions;
use sha2::Sha256;
use thiserror::Error;

pub fn signed_direct_invite_mac(
    key: &[u8],
    organization_id: OrganizationId,
    invite_id: InviteId,
    expires_at: Timestamp,
) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("invalid hmac key");
    mac.update(b"accept-direct-org-invite:v1");
    mac.update(organization_id.as_str().as_bytes());
    mac.update(invite_id.as_str().as_bytes());
    mac.update(&expires_at.timestamp().to_be_bytes());
    mac
}

pub fn signed_direct_invite_path(
    key: &[u8],
    organization_id: OrganizationId,
    invite_id: InviteId,
    expires_at: Timestamp,
) -> String {
    let mac = signed_direct_invite_mac(key, organization_id, invite_id, expires_at);
    let sig = hex::encode(mac.finalize().into_bytes());
    let expires_at_ts = expires_at.timestamp();
    format!(
        "/acceptorginvite?org_id={organization_id}&invite_id={invite_id}&sig={sig}&expires_at={expires_at_ts}"
    )
}

#[derive(Error, Debug)]
pub enum VerifySigError {
    #[error("the signature is improperly encoded")]
    MalformedSignature,
    #[error("the signature does not match the expected signature")]
    InvalidSignature,
    #[error("the expires timestamp is malformed")]
    MalformedTimestamp,
    #[error("the resource has expired")]
    Expired,
}

impl IntoResponse for VerifySigError {
    fn into_response(self) -> axum::response::Response {
        match self {
            VerifySigError::MalformedSignature => StatusCode::BAD_REQUEST.into_response(),
            VerifySigError::InvalidSignature => StatusCode::FORBIDDEN.into_response(),
            VerifySigError::MalformedTimestamp => StatusCode::BAD_REQUEST.into_response(),
            VerifySigError::Expired => StatusCode::GONE.into_response(),
        }
    }
}

pub fn verify_direct_invite(
    key: &[u8],
    organization_id: OrganizationId,
    invite_id: InviteId,
    hex_signature: &str,
    expires_at: i64,
) -> Result<(), VerifySigError> {
    let sig = hex::decode(hex_signature).map_err(|_| VerifySigError::MalformedSignature)?;

    let expires_at =
        DateTime::from_timestamp(expires_at, 0).ok_or(VerifySigError::MalformedTimestamp)?;

    if expires_at <= Utc::now() {
        return Err(VerifySigError::Expired);
    }

    signed_direct_invite_mac(key, organization_id, invite_id, Timestamp(expires_at))
        .verify_slice(&sig)
        .map_err(|_| VerifySigError::MalformedSignature)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum InvitationKind {
    Email(Email),
    User(UserId),
}

impl Default for InvitationKind {
    fn default() -> Self {
        Self::User(UserId::default())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub enum InvitationStatus {
    #[default]
    NotFound,
    Active,
    Accepted,
    Revoked,
}

impl InvitationStatus {
    pub fn found(&self) -> bool {
        match self {
            InvitationStatus::NotFound => false,
            InvitationStatus::Active | InvitationStatus::Accepted | InvitationStatus::Revoked => {
                true
            }
        }
    }
    pub fn active(&self) -> bool {
        self == &Self::Active
    }
}

#[derive(Debug, StateQuery, Clone, Serialize, Deserialize, Default)]
#[state_query(InvitationEvent)]
pub struct InviteState {
    #[id]
    pub invite_id: InviteId,
    #[id]
    pub organization_id: OrganizationId,
    pub invitation_kind: InvitationKind,
    pub status: InvitationStatus,
    pub role: MembershipRole,
}

impl InviteState {
    pub fn new(organization_id: OrganizationId, invite_id: InviteId) -> Self {
        Self {
            organization_id,
            invite_id,
            ..Default::default()
        }
    }
}

impl StateMutate for InviteState {
    fn mutate(&mut self, event: Self::Event) {
        match event {
            InvitationEvent::UserInvitedById {
                invitee_id, role, ..
            } => {
                self.invitation_kind = InvitationKind::User(invitee_id);
                self.status = InvitationStatus::Active;
                self.role = role;
            }
            InvitationEvent::UserInvitedByEmail {
                invitee_email,
                role,
                ..
            } => {
                self.invitation_kind = InvitationKind::Email(invitee_email);
                self.status = InvitationStatus::Active;
                self.role = role;
            }
            InvitationEvent::InvitationAccepted { .. } => self.status = InvitationStatus::Accepted,
            InvitationEvent::InvitationRevoked { .. } => self.status = InvitationStatus::Revoked,
        }
    }
}

pub struct InviteUserById {
    pub organization_id: OrganizationId,
    pub invite_id: InviteId,
    pub invitee_id: UserId,
    pub role: MembershipRole,
    pub(super) global_admin: bool,
    pub authority: Authority,
    pub timestamp: Timestamp,
}

impl Decision for InviteUserById {
    type Event = OrganizationEvent;
    type StateQuery = (OrganizationState, InviteState, MemberState, MemberState);
    type Error = OrganizationError;

    fn state_query(&self) -> Self::StateQuery {
        (
            OrganizationState::new(self.organization_id),
            InviteState::new(self.organization_id, self.invite_id),
            MemberState::for_authority(self.organization_id, self.authority),
            MemberState::new(self.organization_id, self.invitee_id),
        )
    }

    fn process(
        &self,
        (org_state, invite_state, actor, member_state): &Self::StateQuery,
    ) -> Result<Vec<Self::Event>, Self::Error> {
        if invite_state.status.found() {
            return Err(OrganizationError::InviteIdConflict(self.invite_id));
        }

        if !org_state.status.valid() {
            return Err(OrganizationError::OrganizationNotFound(
                self.organization_id,
            ));
        }

        if member_state.role.is_some() {
            return Err(OrganizationError::ExistingMemberInvited(self.invitee_id));
        }

        if !self.global_admin {
            actor.authorize_admin(self.authority)?;
        }

        Ok(vec![UserInvitedById {
            organization_id: self.organization_id,
            invitee_id: self.invitee_id,
            invite_id: self.invite_id,
            role: self.role,
            authority: self.authority,
            timestamp: self.timestamp,
        }])
    }
}

/// this should only ever be used when the
/// invitee does not have a monkesto account
///
/// we can't directly check if the user is an existing member in the
/// Decision without making user events a subset of organization events
pub struct InviteUserByEmail {
    pub organization_id: OrganizationId,
    pub invite_id: InviteId,
    pub invitee_email: Email,
    pub role: MembershipRole,
    pub(super) global_admin: bool,
    pub authority: Authority,
    pub timestamp: Timestamp,
}

impl Decision for InviteUserByEmail {
    type Event = OrganizationEvent;
    type StateQuery = (OrganizationState, InviteState, MemberState);
    type Error = OrganizationError;
    fn state_query(&self) -> Self::StateQuery {
        (
            OrganizationState::new(self.organization_id),
            InviteState::new(self.organization_id, self.invite_id),
            MemberState::for_authority(self.organization_id, self.authority),
        )
    }

    fn process(
        &self,
        (org_state, invite_state, actor): &Self::StateQuery,
    ) -> Result<Vec<Self::Event>, Self::Error> {
        if invite_state.status.found() {
            return Err(OrganizationError::InviteIdConflict(self.invite_id));
        }

        if !org_state.status.valid() {
            return Err(OrganizationError::OrganizationNotFound(
                self.organization_id,
            ));
        }

        if !self.global_admin {
            actor.authorize_admin(self.authority)?;
        }

        Ok(vec![OrganizationEvent::UserInvitedByEmail {
            organization_id: self.organization_id,
            invitee_email: self.invitee_email.clone(),
            invite_id: self.invite_id,
            role: self.role,
            authority: self.authority,
            timestamp: self.timestamp,
        }])
    }
}

pub struct RevokeInvite {
    pub organization_id: OrganizationId,
    pub invite_id: InviteId,
    pub(super) global_admin: bool,
    pub authority: Authority,
    pub timestamp: Timestamp,
}

impl Decision for RevokeInvite {
    type Event = OrganizationEvent;
    type StateQuery = (OrganizationState, InviteState, MemberState);
    type Error = OrganizationError;

    fn state_query(&self) -> Self::StateQuery {
        (
            OrganizationState::new(self.organization_id),
            InviteState::new(self.organization_id, self.invite_id),
            MemberState::for_authority(self.organization_id, self.authority),
        )
    }

    fn process(
        &self,
        (org_state, invite_state, actor): &Self::StateQuery,
    ) -> Result<Vec<Self::Event>, Self::Error> {
        if !invite_state.status.active() {
            return Err(OrganizationError::InviteNotFound(self.invite_id));
        }

        if !org_state.status.valid() {
            return Err(OrganizationError::OrganizationNotFound(
                self.organization_id,
            ));
        }

        if !self.global_admin {
            actor.authorize_admin(self.authority)?;
        }

        Ok(vec![OrganizationEvent::InvitationRevoked {
            organization_id: self.organization_id,
            invite_id: self.invite_id,
            authority: self.authority,
            timestamp: self.timestamp,
        }])
    }
}

pub struct Invite {
    pub organization_id: OrganizationId,
    pub invite_id: InviteId,
    pub invitation_kind: InvitationKind,
}

impl OrganizationService {
    pub async fn get_invite(
        &self,
        organization_id: OrganizationId,
        invite_id: InviteId,
    ) -> Result<Invite, OrganizationError> {
        let invitation_kind = if let Some(invitee_id) = sqlx::query_scalar!(
            r#"SELECT invitee_id as "invitee_id: UserId" FROM pending_direct_id_organization_invitations WHERE organization_id = $1 AND invite_id = $2"#,
            organization_id as OrganizationId,
            invite_id as InviteId
        ).fetch_optional(&self.projection_pool).await? {
            InvitationKind::User(invitee_id)
        } else if let Some(invitee_email) = sqlx::query_scalar!(
            r#"SELECT invitee_email as "invitee_email: Email" FROM pending_direct_email_organization_invitations WHERE organization_id = $1 AND invite_id = $2"#,
            organization_id as OrganizationId,
            invite_id as InviteId
        ).fetch_optional(&self.projection_pool).await? {
            InvitationKind::Email(invitee_email)
        } else {
            return Err(OrganizationError::InviteNotFound(invite_id))
        };

        Ok(Invite {
            organization_id,
            invite_id,
            invitation_kind,
        })
    }

    pub async fn get_pending_invitations(
        &self,
        user_id: UserId,
    ) -> Result<Vec<(OrganizationId, InviteId)>, OrganizationError> {
        let invitee_email = self.authn_service.fetch_user(user_id).await?.email;

        let mut invitations = Vec::new();

        let id_invites = sqlx::query!(
            r#"SELECT organization_id as "organization_id: OrganizationId", invite_id as "invite_id: InviteId" FROM pending_direct_id_organization_invitations WHERE invitee_id = $1"#,
            user_id as UserId
        ).fetch_all(&self.projection_pool).await?;

        let email_invites = sqlx::query!(
            r#"SELECT organization_id as "organization_id: OrganizationId", invite_id as "invite_id: InviteId" FROM pending_direct_email_organization_invitations WHERE invitee_email = $1"#,
            invitee_email as Email
        ).fetch_all(&self.projection_pool).await?;

        for id_invite in id_invites {
            invitations.push((id_invite.organization_id, id_invite.invite_id));
        }

        for email_invite in email_invites {
            invitations.push((email_invite.organization_id, email_invite.invite_id));
        }

        Ok(invitations)
    }

    #[expect(clippy::too_many_arguments)]
    pub async fn invite_user(
        &self,
        hmac_key: &[u8],
        organization_id: OrganizationId,
        invite_id: InviteId,
        invitee_email: Email,
        role: MembershipRole,
        authority: Authority,
        timestamp: Timestamp,
    ) -> Result<PgEventId, OrganizationError> {
        let org_name = self.get_organization(organization_id).await?.name;

        let (invitor_email, global_admin) = if let Some(invitor_id) = authority.user_id() {
            let user = self.authn_service.fetch_user(invitor_id).await?;
            (
                user.email.to_string(),
                crate::authn::ADMINS.contains(&user.email),
            )
        } else {
            ("System".to_owned(), false)
        };

        let invitee_id = match self.authn_service.lookup_user_id(&invitee_email).await {
            Ok(invitee_id) => Some(invitee_id),
            Err(UserError::EmailDoesntExist(..)) => None,
            Err(e) => return Err(e.into()),
        };

        // if the invitee has already registered, invite by id
        // otherwise, invite by email
        let event_id = if let Some(invitee_id) = invitee_id {
            self.decision_maker
                .make(InviteUserById {
                    organization_id,
                    invite_id,
                    invitee_id,
                    role,
                    global_admin,
                    authority,
                    timestamp,
                })
                .await?
                .event_id()
        } else {
            self.decision_maker
                .make(InviteUserByEmail {
                    organization_id,
                    invite_id,
                    invitee_email: invitee_email.clone(),
                    role,
                    global_admin,
                    authority,
                    timestamp,
                })
                .await?
                .event_id()
        };

        self.send_invitation(
            hmac_key,
            organization_id,
            invite_id,
            &invitee_email,
            org_name.as_ref(),
            &invitor_email,
        )
        .await?;

        Ok(event_id)
    }

    pub(super) async fn send_invitation(
        &self,
        hmac_key: &[u8],
        organization_id: OrganizationId,
        invite_id: InviteId,
        invitee_email: &Email,
        org_name: &str,
        invitor_email: &str,
    ) -> Result<(), OrganizationError> {
        let invite_path = signed_direct_invite_path(
            hmac_key,
            organization_id,
            invite_id,
            Timestamp(Utc::now() + Duration::days(7)),
        );

        // send an invitation link to the invitee's email
        match self.email_service.clone() {
            EmailService::Email {
                resend_client,
                resend_email,
                site_addr,
            } => {
                let to = [invitee_email.as_ref()];
                let subject = format!(
                    "Monkesto: you were invited to the {} organization",
                    org_name
                );

                let email_html = format!(
                    r#"
                    <!DOCTYPE html>
                    <html>
                    <head><meta charset="UTF-8"></head>
                    <body style="font-family: sans-serif; padding: 2rem;">
                        <h2>You have been invited to {org_name} by {invitor_email}</h2>
                        <p style="font-size: 1.2rem;">Click <a href="{site_addr}{invite_path}">here</a> to accept.</p>
                        <hr>
                        <p style="color: #666;">If you didn't expect this invitation, you can ignore this email.</p>
                    </body>
                    </html>
                    "#
                );

                let email = CreateEmailBaseOptions::new(resend_email, to, subject)
                    .with_html(email_html.as_str());
                resend_client.emails.send(email).await?;
            }
            EmailService::Log => {
                info!(
                    "{invitor_email} invited {invitee_email} to org {organization_id}. Go to {invite_path} to accept."
                );
            }
            EmailService::None => {}
        }

        Ok(())
    }

    pub async fn revoke_invitation(
        &self,
        organization_id: OrganizationId,
        invite_id: InviteId,
        authority: Authority,
        timestamp: Timestamp,
    ) -> Result<PgEventId, OrganizationError> {
        let global_admin = if let Some(id) = authority.user_id() {
            crate::authn::ADMINS.contains(&self.authn_service.fetch_user(id).await?.email)
        } else {
            false
        };
        Ok(self
            .decision_maker
            .make(RevokeInvite {
                organization_id,
                invite_id,
                global_admin,
                authority,
                timestamp,
            })
            .await?
            .event_id())
    }
}
