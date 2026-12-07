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

mod commands;
mod event;
pub mod invitation;
mod member;

id!(OrganizationId, Ident::new16());
id!(InviteId, Ident::new16());

type PgOrganizationDecisionMaker = PgDecisionMaker<
    OrganizationEvent,
    Prost<OrganizationEvent, StoredOrganizationEvent>,
    WithPgSnapshot,
>;

pub(super) type PgAuthnOrganizationStore =
    PgEventStore<OrganizationEvent, Prost<OrganizationEvent, StoredOrganizationEvent>>;

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route("/createorg", post(commands::create_organization))
        .route("/inviteorgmember", post(commands::invite_user))
        .route("/acceptorginvite", get(commands::accept_org_invitation_get))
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
    #[error("only the owner of an organization can invite members or delete it")]
    AuthorityError(()),
    #[error("can't create an organization with another user as the owner")]
    OwnerDelegation {
        creator_id: UserId,
        owner_id: UserId,
    },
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
            OrganizationNotFound(_) | InviteNotFound(_) => {
                (StatusCode::CONFLICT, "tried to fetch an invalid resource").into_response()
            }
            AuthorityError(_) => (
                StatusCode::UNAUTHORIZED,
                "Only the organization owner can invite members or delete the organization",
            )
                .into_response(),
            OwnerDelegation { .. } => (
                StatusCode::BAD_REQUEST,
                "Can't create an organization with another user as the owner",
            )
                .into_response(),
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

#[derive(Clone)]
pub struct OrganizationEventStore {
    pub(super) event_store: PgAuthnOrganizationStore,
}

impl OrganizationEventStore {
    pub async fn try_new(pool: PgPool) -> Result<Self, disintegrate_postgres::Error> {
        let event_store = PgEventStore::try_new(
            pool,
            Prost::<OrganizationEvent, StoredOrganizationEvent>::default(),
        )
        .await?;
        Ok(Self { event_store })
    }
}

#[derive(Clone)]
pub struct OrganizationService {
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
    pub owner: UserId,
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
            r#"SELECT organization_id as "organization_id: OrganizationId", owner as "owner: UserId", name as "name: Name" FROM organizations WHERE organization_id = $1"#,
            organization_id as OrganizationId,
        ).fetch_optional(&self.projection_pool)
            .await?
            .ok_or(OrganizationError::OrganizationNotFound(organization_id))
    }

    pub async fn create_organization(
        &self,
        organization_id: OrganizationId,
        owner_id: UserId,
        name: Name,
        authority: Authority,
        timestamp: Timestamp,
    ) -> Result<PgEventId, OrganizationError> {
        // ensure the owner exists
        self.authn_service.fetch_user(owner_id).await?;

        Ok(self
            .decision_maker
            .make(CreateOrganization {
                organization_id,
                owner_id,
                name,
                authority,
                timestamp,
            })
            .await?
            .event_id())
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
    pub owner_id: UserId,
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
            OrgEvent::Created { owner_id, .. } => {
                self.status = Status::Valid;
                self.owner_id = owner_id;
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
    owner_id: UserId,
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

        if let Some(creator_id) = self.authority.user_id()
            && creator_id != self.owner_id
        {
            return Err(OrganizationError::OwnerDelegation {
                creator_id,
                owner_id: self.owner_id,
            });
        }

        Ok(vec![OrganizationEvent::Created {
            organization_id: self.organization_id,
            name: self.name.clone(),
            owner_id: self.owner_id,
            authority: self.authority,
            timestamp: self.timestamp,
        }])
    }
}

#[derive(Debug)]
pub struct DeleteOrganization {
    organization_id: OrganizationId,
    authority: Authority,
    timestamp: Timestamp,
}

impl Decision for DeleteOrganization {
    type Event = OrganizationEvent;
    type StateQuery = OrganizationState;
    type Error = OrganizationError;
    fn state_query(&self) -> Self::StateQuery {
        OrganizationState::new(self.organization_id)
    }

    fn process(&self, org_state: &Self::StateQuery) -> Result<Vec<Self::Event>, Self::Error> {
        if !org_state.status.valid() {
            return Err(OrganizationError::OrganizationNotFound(
                self.organization_id,
            ));
        }

        match self.authority.actor() {
            Actor::User(user_id) => {
                if user_id != org_state.owner_id {
                    return Err(OrganizationError::AuthorityError(()));
                }
            }
            Actor::System => {}
            Actor::Anonymous => return Err(OrganizationError::AuthorityError(())),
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
                owner_id,
                name,
                ..
            } => {
                sqlx::query!(
                    r#"INSERT INTO organizations (organization_id, owner, name) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING"#,
                    organization_id as OrganizationId,
                    owner_id as UserId,
                    name as Name,
                ).execute(&conn).await?;
            }
            OrganizationEvent::Deleted {
                organization_id, ..
            } => {
                sqlx::query!(
                    r#"DELETE FROM organizations WHERE organization_id = $1"#,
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
                    r#"INSERT INTO pending_direct_id_organization_invitations (organization_id, invite_id, invitee_id) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING"#,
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
                    r#"INSERT INTO pending_direct_email_organization_invitations (organization_id, invite_id, invitee_email) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING"#,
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
                sqlx::query!(r#"DELETE FROM pending_direct_id_organization_invitations WHERE organization_id = $1 AND invite_id = $2"#,
                    organization_id as OrganizationId,
                    invite_id as InviteId
                ).execute(&conn).await?;

                sqlx::query!(r#"DELETE FROM pending_direct_email_organization_invitations WHERE organization_id = $1 AND invite_id = $2"#,
                    organization_id as OrganizationId,
                    invite_id as InviteId
                ).execute(&conn).await?;
            }
            OrganizationEvent::MemberAdded {
                organization_id,
                member_id,
                invite_id,
                ..
            } => {
                sqlx::query!(r#"INSERT INTO organization_members (organization_id, member_id) VALUES ($1, $2) ON CONFLICT DO NOTHING "#,
                organization_id as OrganizationId,
                member_id as UserId
                ).execute(&conn).await?;

                // delete the invitation now that it has been accepted
                sqlx::query!(r#"DELETE FROM pending_direct_id_organization_invitations WHERE organization_id = $1 AND invite_id = $2"#,
                    organization_id as OrganizationId,
                    invite_id as InviteId
                ).execute(&conn).await?;

                sqlx::query!(r#"DELETE FROM pending_direct_email_organization_invitations WHERE organization_id = $1 AND invite_id = $2"#,
                    organization_id as OrganizationId,
                    invite_id as InviteId
                ).execute(&conn).await?;
            }
            OrganizationEvent::MemberRemoved {
                organization_id,
                member_id,
                ..
            } => {
                sqlx::query!(r#"DELETE FROM organization_members WHERE organization_id = $1 AND member_id = $2"#,
                organization_id as OrganizationId,
                member_id as UserId
                ).execute(&conn).await?;
            }
        }

        self.current_event
            .send(event_id)
            .expect("organization eventid sender closed");

        Ok(())
    }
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
