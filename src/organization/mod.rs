use crate::authn::EmailService;
use crate::authn::error::AuthnError;
use crate::authn::user::UserError;
use crate::authn::{AuthnService, UserId};
use crate::authority::{Actor, Authority};
use crate::email::{Email, EmailError};
use crate::event_id::GetEventId;
use crate::id::Ident;
use crate::id::ident_error::IdentError;
use crate::monkesto::organization::storage::StoredOrganizationEvent;
use crate::name::{Name, NameError};
use crate::organization::event::OrgEvent;
use crate::organization::event::OrganizationEvent;
use crate::organization::invitation::VerifySigError;
use crate::status::Status;
use crate::time::Timestamp;
use crate::{AppState, id, shutdown};
use async_trait::async_trait;
use axum::Router;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum_login::tracing::error;
use axum_test::expect_json::__private::serde_trampoline::{Deserialize, Serialize};
use disintegrate::serde::prost::Prost;
use disintegrate::{
    BoxDynError, Decision, DecisionError, EventListener, PersistedEvent, StateMutate, StateQuery,
    StreamQuery, query,
};
use disintegrate_postgres::{
    PgDecisionMaker, PgEventId, PgEventListener, PgEventListenerConfig, PgEventStore,
    PgSnapshotter, WithPgSnapshot, decision_maker,
};
use sqlx::PgPool;
use std::backtrace::Backtrace;
use std::time::Duration;
use thiserror::Error;
use tokio::spawn;
use tokio::sync::watch;

mod access;
mod commands;
pub(crate) mod event;
mod feed;
pub mod invitation;
mod join_code;
mod join_web;
mod member;
mod ownership;
mod view;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MembershipRole {
    Member,
    Admin,
}

impl MembershipRole {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Member => "member",
            Self::Admin => "admin",
        }
    }
}

pub type MembershipRoles = std::collections::BTreeSet<MembershipRole>;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Membership {
    pub roles: MembershipRoles,
}

impl Membership {
    pub fn has_role(&self, role: MembershipRole) -> bool {
        self.roles.contains(&role)
    }
}

id!(OrganizationId, Ident::new16());
id!(InviteId, Ident::new16());

type PgOrganizationDecisionMaker = PgDecisionMaker<
    OrganizationEvent,
    Prost<OrganizationEvent, StoredOrganizationEvent>,
    WithPgSnapshot,
>;

pub(super) type PgAuthnOrganizationStore =
    PgEventStore<OrganizationEvent, Prost<OrganizationEvent, StoredOrganizationEvent>>;

pub(super) fn router(
    shutdown: tokio_util::sync::CancellationToken,
    site_root: &str,
) -> Router<AppState> {
    Router::new()
        .route("/organization/session", get(feed::session))
        .route("/organization/events", get(feed::events))
        .route(
            "/organization/invitations/accept",
            post(commands::accept_invitation),
        )
        .route(
            "/organization/invitations/revoke",
            post(commands::revoke_invitation),
        )
        .route(
            "/organization/{organization_id}/owners",
            post(ownership::change_owner),
        )
        .route(
            "/organization/{organization_id}/own-role",
            post(ownership::assign_own_role),
        )
        .merge(view::router(site_root))
        .layer(axum::Extension(shutdown))
        .route("/createorg", post(commands::create_organization))
        .route("/inviteorgmember", post(commands::invite_user))
        .route("/acceptorginvite", get(commands::accept_org_invitation_get))
        .merge(join_web::router())
}

#[derive(Debug, Error)]
pub enum OrganizationError {
    #[error(transparent)]
    Authn(#[from] AuthnError),
    #[error(transparent)]
    Ident(#[from] IdentError),
    #[error(transparent)]
    Email(#[from] EmailError),
    #[error(transparent)]
    Name(#[from] NameError),
    #[error(transparent)]
    SignatureVerification(#[from] VerifySigError),
    #[error("an organization with the id {0} already exists")]
    OrganizationIdConflict(OrganizationId),
    #[error("could not find an organization with the id {0}")]
    OrganizationNotFound(OrganizationId),
    #[error("cn invite with the id {0} already exists")]
    InviteIdConflict(InviteId),
    #[error("could not find an invite with the id {0}")]
    InviteNotFound(InviteId),
    #[error("This join link is unavailable.")]
    JoinCodeUnavailable,
    #[error("Could not issue a join link. Please try again.")]
    JoinCodeConflict,
    #[error("organization administration requires appropriate permissions")]
    AuthorityError(()),
    #[error("The user {0} is not a member of this organization.")]
    MemberNotFound(UserId),
    #[error("Only active organization members can be owners.")]
    OwnershipRequiresMembership,
    #[error("Add another owner before removing the last owner.")]
    LastOrganizationOwner,
    #[error("can't invite an active member")]
    ExistingMemberInvited(UserId),
    #[error("attempted to add user {expected_id} with {found_id}'s invitation ")]
    IdInviteMismatch {
        expected_id: UserId,
        found_id: UserId,
    },
    #[error("got an error from the disintegrate event store: {0}")]
    DisintegrateEvent(BoxDynError),
    #[error("got an error from the disintegrate state store: {0}")]
    DisintegrateState(BoxDynError),
    #[error("the authn service returned an error {0}")]
    User(#[from] UserError),
    #[error("sqlx returned an error: {source}, backtrace {:#?}", backtrace)]
    Sqlx {
        #[from]
        source: sqlx::Error,
        backtrace: Backtrace,
    },
    #[error("failed to send an email with resend: {0}")]
    Resend(#[from] resend_rs::Error),
}

impl IntoResponse for OrganizationError {
    fn into_response(self) -> Response {
        use OrganizationError::*;

        match self {
            DisintegrateEvent(_) | DisintegrateState(_) | Sqlx { .. } | Resend(_) => {
                error!("{}", self);
                StatusCode::INTERNAL_SERVER_ERROR.into_response()
            }
            OrganizationIdConflict(_) | InviteIdConflict(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Id collision, try again.",
            )
                .into_response(),
            OrganizationNotFound(_) | InviteNotFound(_) | MemberNotFound(_) => {
                (StatusCode::CONFLICT, "tried to fetch an invalid resource").into_response()
            }
            JoinCodeUnavailable => (StatusCode::NOT_FOUND, self.to_string()).into_response(),
            JoinCodeConflict => (StatusCode::CONFLICT, self.to_string()).into_response(),
            AuthorityError(_) => (
                StatusCode::UNAUTHORIZED,
                "Organization administration requires appropriate permissions",
            )
                .into_response(),
            OwnershipRequiresMembership | LastOrganizationOwner => {
                (StatusCode::CONFLICT, self.to_string()).into_response()
            }
            ExistingMemberInvited(_) => (
                StatusCode::CONFLICT,
                "The user is already a member of this organization",
            )
                .into_response(),
            IdInviteMismatch { .. } => (
                StatusCode::BAD_REQUEST,
                "The invitation was issued to a different user",
            )
                .into_response(),
            User(e) => e.into_response(),
            Ident(_) => (StatusCode::BAD_REQUEST, "Invalid ident").into_response(),
            Authn(e) => e.into_response(),
            Email(_) => (StatusCode::BAD_REQUEST, "Invalid email").into_response(),
            Name(_) => (StatusCode::BAD_REQUEST, "Invalid name").into_response(),
            SignatureVerification(e) => e.into_response(),
        }
    }
}

impl From<DecisionError<OrganizationError>> for OrganizationError {
    fn from(error: DecisionError<OrganizationError>) -> Self {
        match error {
            DecisionError::EventStore(e) => Self::DisintegrateEvent(e),
            DecisionError::StateStore(e) => Self::DisintegrateState(e),
            DecisionError::Domain(e) => e,
        }
    }
}

fn is_concurrency_error<E>(error: &DecisionError<E>) -> bool {
    use disintegrate_postgres::Error;
    let source = match error {
        DecisionError::StateStore(source) | DecisionError::EventStore(source) => source,
        DecisionError::Domain(_) => return false,
    };
    match source.downcast_ref::<Error>() {
        Some(Error::Concurrency) => true,
        Some(Error::Database(error)) => error
            .as_database_error()
            .is_some_and(|error| error.code().as_deref() == Some("40001")),
        _ => false,
    }
}

#[derive(Clone)]
pub struct OrganizationEventStore {
    pub(super) event_store: PgAuthnOrganizationStore,
}

impl OrganizationEventStore {
    pub async fn try_new(pool: PgPool) -> Result<Self, disintegrate_postgres::Error> {
        let event_store = PgEventStore::try_new(
            pool.clone(),
            Prost::<OrganizationEvent, StoredOrganizationEvent>::default(),
        )
        .await?;
        crate::event_store::stabilize_epoch(&pool).await?;
        Ok(Self { event_store })
    }
}

#[derive(Clone)]
pub struct OrganizationService {
    event_store: OrganizationEventStore,
    query: StreamQuery<PgEventId, OrganizationEvent>,
    projection_pool: PgPool,
    decision_maker: PgOrganizationDecisionMaker,
    current_event: watch::Sender<PgEventId>,
    email_service: EmailService,
    authn_service: AuthnService,
}

#[derive(Debug)]
pub struct Organization {
    pub organization_id: OrganizationId,
    pub name: Name,
}

impl OrganizationService {
    pub async fn try_new(
        pool: PgPool,
        event_store: &OrganizationEventStore,
        authn_service: AuthnService,
    ) -> Result<Self, disintegrate_postgres::Error> {
        let snapshotter = PgSnapshotter::try_new(pool.clone(), 10).await?;
        let decision_maker = decision_maker(
            event_store.event_store.clone(),
            WithPgSnapshot::new(snapshotter),
        );

        let (sender, receiver) = watch::channel(0);

        Box::leak(Box::new(receiver));

        let service = Self {
            event_store: event_store.clone(),
            query: query!(OrganizationEvent),
            projection_pool: pool,
            decision_maker,
            current_event: sender,
            email_service: EmailService::new(),
            authn_service,
        };

        spawn(event_listener(event_store.clone(), service.clone()));

        Ok(service)
    }

    pub async fn get_organization(
        &self,
        organization_id: OrganizationId,
    ) -> Result<Organization, OrganizationError> {
        sqlx::query_as!(
            Organization,
            r#"SELECT organization_id as "organization_id: OrganizationId", name as "name: Name" FROM organization.organizations WHERE organization_id = $1"#,
            organization_id as OrganizationId,
        ).fetch_optional(&self.projection_pool)
            .await?
            .ok_or(OrganizationError::OrganizationNotFound(organization_id))
    }

    #[expect(clippy::too_many_arguments)]
    pub async fn create_organization(
        &self,
        organization_id: OrganizationId,
        admin_invite_id: InviteId,
        admin_email: Email,
        name: Name,
        authority: Authority,
        timestamp: Timestamp,
        hmac_key: &[u8],
    ) -> Result<PgEventId, OrganizationError> {
        let invitor = match authority.actor() {
            Actor::System => "System".to_owned(),
            Actor::User(id) => {
                let user = self.authn_service.fetch_user(id).await?;
                if !crate::authn::ADMINS.contains(&user.email) {
                    return Err(OrganizationError::AuthorityError(()));
                }
                user.email.to_string()
            }
            Actor::Anonymous => return Err(OrganizationError::AuthorityError(())),
        };
        let event_id = self
            .decision_maker
            .make(CreateOrganization {
                organization_id,
                admin_email: admin_email.clone(),
                invite_id: admin_invite_id,
                name: name.clone(),
                authority,
                timestamp,
            })
            .await?
            .event_id();
        self.send_invitation(
            hmac_key,
            organization_id,
            admin_invite_id,
            &admin_email,
            name.as_ref(),
            &invitor,
        )
        .await?;
        Ok(event_id)
    }

    pub async fn delete_organization(
        &self,
        organization_id: OrganizationId,
        authority: Authority,
        timestamp: Timestamp,
    ) -> Result<PgEventId, OrganizationError> {
        Ok(self
            .decision_maker
            .make(DeleteOrganization {
                organization_id,
                authority,
                timestamp,
            })
            .await?
            .event_id())
    }

    pub async fn wait_for(&self, event_id: PgEventId) {
        self.current_event
            .subscribe()
            .wait_for(|curr_id| *curr_id >= event_id)
            .await
            .expect("organization service eventid sender closed");
    }
}

#[derive(Debug, StateQuery, Clone, Serialize, Deserialize, Default)]
#[state_query(OrgEvent)]
pub struct OrganizationState {
    #[id]
    pub organization_id: OrganizationId,
    pub status: Status,
}

impl OrganizationState {
    pub fn new(organization_id: OrganizationId) -> Self {
        Self {
            organization_id,
            ..Default::default()
        }
    }
}

impl StateMutate for OrganizationState {
    fn mutate(&mut self, event: OrgEvent) {
        match event {
            OrgEvent::Created { .. } => {
                self.status = Status::Valid;
            }

            OrgEvent::Deleted { .. } => {
                self.status = Status::Deleted;
            }
        }
    }
}

#[derive(Debug)]
pub struct CreateOrganization {
    organization_id: OrganizationId,
    admin_email: Email,
    invite_id: InviteId,
    name: Name,
    authority: Authority,
    timestamp: Timestamp,
}

impl Decision for CreateOrganization {
    type Event = OrganizationEvent;
    type StateQuery = OrganizationState;
    type Error = OrganizationError;

    fn state_query(&self) -> Self::StateQuery {
        OrganizationState::new(self.organization_id)
    }

    fn process(&self, organization: &Self::StateQuery) -> Result<Vec<Self::Event>, Self::Error> {
        if organization.status.found() {
            return Err(OrganizationError::OrganizationIdConflict(
                self.organization_id,
            ));
        }

        if matches!(self.authority.actor(), Actor::Anonymous) {
            return Err(OrganizationError::AuthorityError(()));
        }

        Ok(vec![
            OrganizationEvent::Created {
                organization_id: self.organization_id,
                name: self.name.clone(),
                authority: self.authority,
                timestamp: self.timestamp,
            },
            OrganizationEvent::UserInvitedByEmail {
                organization_id: self.organization_id,
                invitee_email: self.admin_email.clone(),
                invite_id: self.invite_id,
                roles: MembershipRoles::from([MembershipRole::Admin]),
                authority: self.authority,
                timestamp: self.timestamp,
            },
        ])
    }
}

#[derive(Debug)]
struct DeleteOrganization {
    organization_id: OrganizationId,
    authority: Authority,
    timestamp: Timestamp,
}

impl Decision for DeleteOrganization {
    type Event = OrganizationEvent;
    type StateQuery = (OrganizationState, ownership::Owners);
    type Error = OrganizationError;
    fn state_query(&self) -> Self::StateQuery {
        (
            OrganizationState::new(self.organization_id),
            ownership::Owners::new(self.organization_id),
        )
    }

    fn process(
        &self,
        (org_state, owners): &Self::StateQuery,
    ) -> Result<Vec<Self::Event>, Self::Error> {
        if !org_state.status.valid() {
            return Err(OrganizationError::OrganizationNotFound(
                self.organization_id,
            ));
        }

        match self.authority.actor() {
            Actor::System => {}
            Actor::User(id) if owners.contains(id) => {}
            _ => return Err(OrganizationError::AuthorityError(())),
        }

        Ok(vec![OrganizationEvent::Deleted {
            organization_id: self.organization_id,
            authority: self.authority,
            timestamp: self.timestamp,
        }])
    }
}

#[async_trait]
impl EventListener<PgEventId, OrganizationEvent> for OrganizationService {
    type Error = sqlx::Error;

    fn id(&self) -> &'static str {
        "organizations"
    }

    fn query(&self) -> &StreamQuery<PgEventId, OrganizationEvent> {
        &self.query
    }

    async fn handle(
        &self,
        event: PersistedEvent<PgEventId, OrganizationEvent>,
    ) -> Result<(), Self::Error> {
        let event_id = event.id();
        let conn = self.projection_pool.clone();
        match event.into_inner() {
            OrganizationEvent::Created {
                organization_id,
                name,
                ..
            } => {
                sqlx::query!(
                    r#"INSERT INTO organization.organizations (organization_id, name) VALUES ($1, $2) ON CONFLICT DO NOTHING"#,
                    organization_id as OrganizationId,
                    name as Name,
                ).execute(&conn).await?;
            }
            OrganizationEvent::Deleted {
                organization_id, ..
            } => {
                sqlx::query!(
                    r#"DELETE FROM organization.organizations WHERE organization_id = $1"#,
                    organization_id as OrganizationId,
                )
                .execute(&conn)
                .await?;
            }
            OrganizationEvent::UserInvitedById {
                organization_id,
                invitee_id,
                invite_id,
                ..
            } => {
                sqlx::query!(
                    r#"INSERT INTO organization.pending_direct_id_organization_invitations (organization_id, invite_id, invitee_id) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING"#,
                    organization_id as OrganizationId,
                    invite_id as InviteId,
                    invitee_id as UserId,
                ).execute(&conn).await?;
            }
            OrganizationEvent::UserInvitedByEmail {
                organization_id,
                invitee_email,
                invite_id,
                ..
            } => {
                sqlx::query!(
                    r#"INSERT INTO organization.pending_direct_email_organization_invitations (organization_id, invite_id, invitee_email) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING"#,
                    organization_id as OrganizationId,
                    invite_id as InviteId,
                    invitee_email as Email,
                ).execute(&conn).await?;
            }
            OrganizationEvent::InvitationRevoked {
                organization_id,
                invite_id,
                ..
            } => {
                sqlx::query!(r#"DELETE FROM organization.pending_direct_id_organization_invitations WHERE organization_id = $1 AND invite_id = $2"#,
                    organization_id as OrganizationId,
                    invite_id as InviteId
                ).execute(&conn).await?;

                sqlx::query!(r#"DELETE FROM organization.pending_direct_email_organization_invitations WHERE organization_id = $1 AND invite_id = $2"#,
                    organization_id as OrganizationId,
                    invite_id as InviteId
                ).execute(&conn).await?;
            }
            OrganizationEvent::MemberAdded {
                organization_id,
                member_id,
                ..
            } => {
                insert_member(&conn, organization_id, member_id, None).await?;
            }
            OrganizationEvent::LegacyMemberAdded {
                organization_id,
                member_id,
                role,
                ..
            } => {
                insert_member(&conn, organization_id, member_id, role).await?;
            }
            OrganizationEvent::MemberRoleChanged {
                organization_id,
                member_id,
                role,
                ..
            } => {
                let roles: Vec<_> = role
                    .into_iter()
                    .map(|role| role.as_str().to_owned())
                    .collect();
                sqlx::query!(
                    "UPDATE organization.organization_members SET roles = $3 WHERE organization_id = $1 AND member_id = $2",
                    organization_id as OrganizationId,
                    member_id as UserId,
                    &roles,
                ).execute(&conn).await?;
            }
            OrganizationEvent::RoleAssigned {
                organization_id,
                member_id,
                role,
                ..
            } => {
                sqlx::query!(
                    "UPDATE organization.organization_members SET roles = array_append(roles, $3) WHERE organization_id = $1 AND member_id = $2 AND NOT ($3 = ANY(roles))",
                    organization_id as OrganizationId,
                    member_id as UserId,
                    role.as_str(),
                ).execute(&conn).await?;
            }
            OrganizationEvent::RoleUnassigned {
                organization_id,
                member_id,
                role,
                ..
            } => {
                sqlx::query!(
                    "UPDATE organization.organization_members SET roles = array_remove(roles, $3) WHERE organization_id = $1 AND member_id = $2",
                    organization_id as OrganizationId,
                    member_id as UserId,
                    role.as_str(),
                ).execute(&conn).await?;
            }
            OrganizationEvent::InvitationAccepted {
                organization_id,
                invite_id,
                ..
            } => {
                sqlx::query!("DELETE FROM organization.pending_direct_id_organization_invitations WHERE organization_id = $1 AND invite_id = $2", organization_id as OrganizationId, invite_id as InviteId).execute(&conn).await?;
                sqlx::query!("DELETE FROM organization.pending_direct_email_organization_invitations WHERE organization_id = $1 AND invite_id = $2", organization_id as OrganizationId, invite_id as InviteId).execute(&conn).await?;
            }
            OrganizationEvent::MemberRemoved {
                organization_id,
                member_id,
                ..
            } => {
                sqlx::query!(r#"DELETE FROM organization.organization_members WHERE organization_id = $1 AND member_id = $2"#,
                organization_id as OrganizationId,
                member_id as UserId
                ).execute(&conn).await?;
            }
            OrganizationEvent::JoinCodePublished { .. }
            | OrganizationEvent::JoinCodeUnpublished { .. }
            | OrganizationEvent::OwnerAdded { .. }
            | OrganizationEvent::OwnerRemoved { .. } => {}
        }

        self.current_event
            .send(event_id)
            .expect("organization eventid sender closed");

        Ok(())
    }
}

async fn insert_member(
    pool: &PgPool,
    organization_id: OrganizationId,
    member_id: UserId,
    legacy_role: Option<MembershipRole>,
) -> Result<(), sqlx::Error> {
    let roles: Vec<_> = legacy_role
        .into_iter()
        .map(|role| role.as_str().to_owned())
        .collect();
    sqlx::query!(
        "INSERT INTO organization.organization_members (organization_id, member_id, roles) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
        organization_id as OrganizationId,
        member_id as UserId,
        &roles,
    ).execute(pool).await?;
    Ok(())
}

pub(crate) async fn event_listener(
    event_store: OrganizationEventStore,
    service: OrganizationService,
) {
    PgEventListener::builder(event_store.event_store)
        .register_listener(
            service,
            PgEventListenerConfig::poller(Duration::from_secs(60))
                .with_notifier()
                .fetch_size(100)
                .with_retry(crate::authn::handle_event_listener_retry),
        )
        .start_with_shutdown(shutdown())
        .await
        .expect("event listener failed");
}

#[cfg(test)]
mod admin_tests {
    use super::*;

    fn timestamp() -> Timestamp {
        Timestamp("2026-12-15T12:00:00Z".parse().unwrap())
    }

    #[test]
    fn creation_invites_initial_admin_and_events_round_trip() {
        let organization_id = OrganizationId::new();
        let creator_id = UserId::new();
        let admin_email = Email::try_new("admin@example.com").unwrap();
        let decision = CreateOrganization {
            organization_id,
            admin_email: admin_email.clone(),
            invite_id: InviteId::new(),
            name: Name::try_new("Example".to_owned()).unwrap(),
            authority: Authority::Direct(Actor::User(creator_id)),
            timestamp: timestamp(),
        };
        let events = decision.process(&decision.state_query()).unwrap();
        assert_eq!(events.len(), 2);
        assert!(matches!(events[0], OrganizationEvent::Created { .. }));
        assert!(matches!(events[1], OrganizationEvent::UserInvitedByEmail {
            ref invitee_email, ref roles, ..
        } if *invitee_email == admin_email && *roles == MembershipRoles::from([MembershipRole::Admin])));
        for event in events {
            let stored = StoredOrganizationEvent::from(event.clone());
            assert_eq!(OrganizationEvent::try_from(stored).unwrap(), event);
        }
    }

    #[test]
    fn invitations_and_revocation_allow_global_or_organization_admins() {
        use invitation::{InvitationStatus, InviteUserByEmail, InviteUserById, RevokeInvite};
        let organization_id = OrganizationId::new();
        let actor_id = UserId::new();
        let authority = Authority::Direct(Actor::User(actor_id));
        let invite_id = InviteId::new();
        let mut by_id = InviteUserById {
            organization_id,
            invite_id,
            invitee_id: UserId::new(),
            roles: MembershipRoles::from([MembershipRole::Member]),
            global_admin: false,
            authority,
            timestamp: timestamp(),
        };
        let mut by_email = InviteUserByEmail {
            organization_id,
            invite_id,
            invitee_email: Email::try_new("new@example.com".to_owned()).unwrap(),
            roles: MembershipRoles::from([MembershipRole::Member]),
            global_admin: false,
            authority,
            timestamp: timestamp(),
        };
        let mut revoke = RevokeInvite {
            organization_id,
            invite_id,
            global_admin: false,
            authority,
            timestamp: timestamp(),
        };
        for (role, global_admin) in [
            (None, false),
            (Some(MembershipRole::Member), false),
            (Some(MembershipRole::Admin), false),
            (None, true),
            (Some(MembershipRole::Member), true),
        ] {
            by_id.global_admin = global_admin;
            by_email.global_admin = global_admin;
            revoke.global_admin = global_admin;
            let allowed = global_admin || role == Some(MembershipRole::Admin);
            let mut state = by_id.state_query();
            state.0.status = Status::Valid;
            state.2.membership = role.map(|role| Membership {
                roles: MembershipRoles::from([role]),
            });
            assert_eq!(by_id.process(&state).is_ok(), allowed);
            let mut state = by_email.state_query();
            state.0.status = Status::Valid;
            state.2.membership = role.map(|role| Membership {
                roles: MembershipRoles::from([role]),
            });
            assert_eq!(by_email.process(&state).is_ok(), allowed);
            state.1.status = InvitationStatus::Active;
            assert_eq!(revoke.process(&state).is_ok(), allowed);
        }
    }

    #[test]
    fn deletion_requires_ownership() {
        let organization_id = OrganizationId::new();
        let user_id = UserId::new();
        let decision = DeleteOrganization {
            organization_id,
            authority: Authority::Direct(Actor::User(user_id)),
            timestamp: timestamp(),
        };
        let mut state = decision.state_query();
        state.0.status = Status::Valid;
        assert!(matches!(
            decision.process(&state),
            Err(OrganizationError::AuthorityError(()))
        ));
        state.1.mutate(event::OwnershipEvent::OwnerAdded {
            organization_id,
            owner_id: user_id,
            authority: decision.authority,
            timestamp: timestamp(),
        });
        assert!(decision.process(&state).is_ok());
        state.1.mutate(event::OwnershipEvent::OwnerRemoved {
            organization_id,
            owner_id: user_id,
            authority: decision.authority,
            timestamp: timestamp(),
        });
        assert!(decision.process(&state).is_err());
    }
}
