use super::event::{JoinCodeEvent, OrgEvent, OrganizationEvent};
use super::member::MemberState;
use super::{
    MembershipRole, OrganizationError, OrganizationId, OrganizationService, OrganizationState,
};
use crate::authn::{ADMINS, UserId};
use crate::authority::{Actor, Authority};
use crate::time::Timestamp;
use crate::{id, id::Ident};
use disintegrate::{
    Decision, DecisionError, EventStore, StateMutate, StateQuery, StreamItem, query,
};
use futures_util::TryStreamExt;
use serde::{Deserialize, Serialize};

id!(JoinCodeId, Ident::new16());

impl JoinCodeId {
    pub(super) fn parse(code: &str) -> Result<Self, OrganizationError> {
        match code.parse::<Ident>() {
            Ok(ident @ Ident::Cuid16(_)) => Ok(Self(ident)),
            _ => Err(OrganizationError::JoinCodeUnavailable),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, StateQuery)]
#[state_query(JoinCodeEvent)]
struct JoinCodeState {
    #[id]
    join_code_id: JoinCodeId,
    organization_id: Option<OrganizationId>,
    revoked: bool,
}

impl JoinCodeState {
    fn new(join_code_id: JoinCodeId) -> Self {
        Self {
            join_code_id,
            organization_id: None,
            revoked: false,
        }
    }

    fn active_organization(&self) -> Result<OrganizationId, OrganizationError> {
        self.organization_id
            .filter(|_| !self.revoked)
            .ok_or(OrganizationError::JoinCodeUnavailable)
    }
}

impl StateMutate for JoinCodeState {
    fn mutate(&mut self, event: JoinCodeEvent) {
        match event {
            JoinCodeEvent::JoinCodePublished {
                organization_id, ..
            } => {
                self.organization_id = Some(organization_id);
            }
            JoinCodeEvent::JoinCodeUnpublished { .. } => self.revoked = true,
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum JoinCodeDecisionError {
    #[error(transparent)]
    Organization(#[from] OrganizationError),
    #[error("the requested change is already in effect")]
    Unchanged,
}

impl From<DecisionError<JoinCodeDecisionError>> for OrganizationError {
    fn from(error: DecisionError<JoinCodeDecisionError>) -> Self {
        match error {
            DecisionError::Domain(JoinCodeDecisionError::Organization(error)) => error,
            DecisionError::Domain(JoinCodeDecisionError::Unchanged) => Self::JoinCodeConflict,
            DecisionError::EventStore(error) => Self::DisintegrateEvent(error),
            DecisionError::StateStore(error) => Self::DisintegrateState(error),
        }
    }
}

struct ManageJoinCode {
    organization_id: OrganizationId,
    join_code_id: JoinCodeId,
    authority: Authority,
    global_admin: bool,
    timestamp: Timestamp,
    action: JoinCodeAction,
}

enum JoinCodeAction {
    Issue,
    Revoke,
}

impl Decision for ManageJoinCode {
    type Event = OrganizationEvent;
    type StateQuery = (OrganizationState, JoinCodeState, MemberState);
    type Error = JoinCodeDecisionError;

    fn state_query(&self) -> Self::StateQuery {
        (
            OrganizationState::new(self.organization_id),
            JoinCodeState::new(self.join_code_id),
            MemberState::for_authority(self.organization_id, self.authority),
        )
    }

    fn process(
        &self,
        (organization, code, admin): &Self::StateQuery,
    ) -> Result<Vec<Self::Event>, Self::Error> {
        if !self.global_admin {
            admin.authorize_admin(self.authority)?;
        }
        if !organization.status.valid() {
            return Err(OrganizationError::OrganizationNotFound(self.organization_id).into());
        }

        if matches!(self.action, JoinCodeAction::Issue) {
            if code.organization_id.is_some() {
                return Err(OrganizationError::JoinCodeConflict.into());
            }
            Ok(vec![OrganizationEvent::JoinCodePublished {
                organization_id: self.organization_id,
                join_code_id: self.join_code_id,
                authority: self.authority,
                timestamp: self.timestamp,
            }])
        } else {
            if code.organization_id != Some(self.organization_id) {
                return Err(OrganizationError::JoinCodeUnavailable.into());
            }
            if code.revoked {
                return Err(JoinCodeDecisionError::Unchanged);
            }
            Ok(vec![OrganizationEvent::JoinCodeUnpublished {
                organization_id: self.organization_id,
                join_code_id: self.join_code_id,
                authority: self.authority,
                timestamp: self.timestamp,
            }])
        }
    }
}

struct JoinWithCode {
    organization_id: OrganizationId,
    join_code_id: JoinCodeId,
    user_id: UserId,
    timestamp: Timestamp,
}

impl Decision for JoinWithCode {
    type Event = OrganizationEvent;
    type StateQuery = (OrganizationState, JoinCodeState, MemberState);
    type Error = JoinCodeDecisionError;

    fn state_query(&self) -> Self::StateQuery {
        (
            OrganizationState::new(self.organization_id),
            JoinCodeState::new(self.join_code_id),
            MemberState::new(self.organization_id, self.user_id),
        )
    }

    fn process(
        &self,
        (organization, code, member): &Self::StateQuery,
    ) -> Result<Vec<Self::Event>, Self::Error> {
        if !organization.status.valid() || code.active_organization()? != self.organization_id {
            return Err(OrganizationError::JoinCodeUnavailable.into());
        }
        if member.role.is_some() {
            return Err(JoinCodeDecisionError::Unchanged);
        }
        Ok(vec![OrganizationEvent::MemberAdded {
            organization_id: self.organization_id,
            member_id: self.user_id,
            role: MembershipRole::Pending,
            authority: Authority::Direct(Actor::User(self.user_id)),
            timestamp: self.timestamp,
        }])
    }
}

impl OrganizationService {
    async fn is_global_admin(&self, user_id: UserId) -> Result<bool, OrganizationError> {
        Ok(ADMINS.contains(&self.authn_service.fetch_user(user_id).await?.email))
    }

    pub(super) async fn issue_join_code(
        &self,
        organization_id: OrganizationId,
        user_id: UserId,
        timestamp: Timestamp,
    ) -> Result<JoinCodeId, OrganizationError> {
        let join_code_id = JoinCodeId::new();
        self.decision_maker
            .make(ManageJoinCode {
                organization_id,
                join_code_id,
                authority: Authority::Direct(Actor::User(user_id)),
                global_admin: self.is_global_admin(user_id).await?,
                timestamp,
                action: JoinCodeAction::Issue,
            })
            .await?;
        Ok(join_code_id)
    }

    pub(super) async fn revoke_join_code(
        &self,
        organization_id: OrganizationId,
        join_code_id: JoinCodeId,
        user_id: UserId,
        timestamp: Timestamp,
    ) -> Result<(), OrganizationError> {
        let global_admin = self.is_global_admin(user_id).await?;
        loop {
            match self
                .decision_maker
                .make(ManageJoinCode {
                    organization_id,
                    join_code_id,
                    authority: Authority::Direct(Actor::User(user_id)),
                    global_admin,
                    timestamp,
                    action: JoinCodeAction::Revoke,
                })
                .await
            {
                Ok(_) | Err(DecisionError::Domain(JoinCodeDecisionError::Unchanged)) => {
                    return Ok(());
                }
                Err(error) if is_concurrency_error(&error) => continue,
                Err(error) => return Err(error.into()),
            }
        }
    }

    pub(super) async fn resolve_join_code(
        &self,
        join_code_id: JoinCodeId,
    ) -> Result<OrganizationId, OrganizationError> {
        let query = query!(JoinCodeEvent; join_code_id == join_code_id);
        let mut stream = self.event_store.event_store.stream(&query);
        let mut code = JoinCodeState::new(join_code_id);
        while let Some(item) = stream
            .try_next()
            .await
            .map_err(|error| OrganizationError::DisintegrateEvent(Box::new(error)))?
        {
            if let StreamItem::Event(event) = item {
                code.mutate(event.into_inner());
            }
        }
        let organization_id = code.active_organization()?;
        let query = query!(OrgEvent; organization_id == organization_id);
        let mut stream = self.event_store.event_store.stream(&query);
        let mut organization = OrganizationState::new(organization_id);
        while let Some(item) = stream
            .try_next()
            .await
            .map_err(|error| OrganizationError::DisintegrateEvent(Box::new(error)))?
        {
            if let StreamItem::Event(event) = item {
                organization.mutate(event.into_inner());
            }
        }
        if organization.status.valid() {
            Ok(organization_id)
        } else {
            Err(OrganizationError::JoinCodeUnavailable)
        }
    }

    pub(super) async fn join_with_code(
        &self,
        join_code_id: JoinCodeId,
        user_id: UserId,
        timestamp: Timestamp,
    ) -> Result<OrganizationId, OrganizationError> {
        let organization_id = self.resolve_join_code(join_code_id).await?;
        // The decision validates the code stream, the organization and the membership
        // together. A concurrent join or revocation forces the command to reload them.
        loop {
            match self
                .decision_maker
                .make(JoinWithCode {
                    organization_id,
                    join_code_id,
                    user_id,
                    timestamp,
                })
                .await
            {
                Ok(_) | Err(DecisionError::Domain(JoinCodeDecisionError::Unchanged)) => {
                    return Ok(organization_id);
                }
                Err(error) if is_concurrency_error(&error) => continue,
                Err(error) => return Err(error.into()),
            }
        }
    }
}

fn is_concurrency_error(error: &DecisionError<JoinCodeDecisionError>) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::name::Name;
    use crate::time::{DefaultTimeProvider, TimeProvider};
    use disintegrate::EventStore;
    use disintegrate_postgres::{PgSnapshotter, WithPgSnapshot, decision_maker};

    #[sqlx::test(migrations = false)]
    #[ignore = "requires a PostgreSQL DATABASE_URL for disposable test databases"]
    async fn shared_link_creates_one_pending_membership_and_can_be_revoked(
        pool: sqlx::PgPool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let store = super::super::OrganizationEventStore::try_new(pool.clone()).await?;
        let events = store.event_store;
        let snapshots = PgSnapshotter::try_new(pool, 10).await?;
        let decisions = decision_maker(events.clone(), WithPgSnapshot::new(snapshots));
        let organization_id = OrganizationId::new();
        let admin = UserId::new();
        let member = UserId::new();
        let timestamp = DefaultTimeProvider.get_time();
        let authority = Authority::Direct(Actor::User(admin));

        events
            .append_without_validation(vec![
                OrganizationEvent::Created {
                    organization_id,
                    name: Name::try_new("Gentry".to_owned())?,
                    authority,
                    timestamp,
                },
                OrganizationEvent::MemberAdded {
                    organization_id,
                    member_id: admin,
                    role: MembershipRole::Admin,
                    authority,
                    timestamp,
                },
            ])
            .await?;

        let join_code_id = JoinCodeId::new();
        let manage = |action| ManageJoinCode {
            organization_id,
            join_code_id,
            authority,
            global_admin: false,
            timestamp,
            action,
        };
        let join = |user_id| JoinWithCode {
            organization_id,
            join_code_id,
            user_id,
            timestamp,
        };
        decisions.make(manage(JoinCodeAction::Issue)).await?;

        let code_query = query!(JoinCodeEvent; join_code_id == join_code_id);
        let Some(StreamItem::Event(first)) = events.stream(&code_query).try_next().await? else {
            panic!("expected the issuance event");
        };
        assert!(matches!(
            first.into_inner(),
            JoinCodeEvent::JoinCodePublished { organization_id: target, join_code_id: stored, .. }
            if target == organization_id && stored == join_code_id
        ));

        let (first, second) =
            tokio::join!(decisions.make(join(member)), decisions.make(join(member)));
        let (committed, duplicate) = match (first, second) {
            (Ok(committed), Err(duplicate)) | (Err(duplicate), Ok(committed)) => {
                (committed, duplicate)
            }
            _ => panic!("expected one committed join"),
        };
        assert_eq!(committed.len(), 1);
        assert!(matches!(committed[0].clone().into_inner(),
            OrganizationEvent::MemberAdded { role: MembershipRole::Pending, member_id, .. }
            if member_id == member
        ));
        assert!(
            is_concurrency_error(&duplicate)
                || matches!(
                    duplicate,
                    DecisionError::Domain(JoinCodeDecisionError::Unchanged)
                )
        );
        assert!(matches!(
            decisions.make(join(member)).await,
            Err(DecisionError::Domain(JoinCodeDecisionError::Unchanged))
        ));
        assert!(matches!(
            decisions.make(join(admin)).await,
            Err(DecisionError::Domain(JoinCodeDecisionError::Unchanged))
        ));
        let second_code = JoinCodeId::new();
        decisions
            .make(ManageJoinCode {
                join_code_id: second_code,
                ..manage(JoinCodeAction::Issue)
            })
            .await?;
        decisions.make(manage(JoinCodeAction::Revoke)).await?;
        decisions
            .make(JoinWithCode {
                join_code_id: second_code,
                ..join(UserId::new())
            })
            .await?;
        assert!(matches!(
            decisions.make(join(UserId::new())).await,
            Err(DecisionError::Domain(JoinCodeDecisionError::Organization(
                OrganizationError::JoinCodeUnavailable
            )))
        ));
        assert!(matches!(
            decisions.make(manage(JoinCodeAction::Issue)).await,
            Err(DecisionError::Domain(JoinCodeDecisionError::Organization(
                OrganizationError::JoinCodeConflict
            )))
        ));
        Ok(())
    }
}
