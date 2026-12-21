use super::{
    DepartmentId, ExpenseId,
    event::{DepartmentEvent, ExpenseEvent, ExpenseLifecycleEvent, Submission},
};
use crate::authn::UserId;
use crate::authority::{Actor, Authority};
use crate::event_id::GetEventId;
use crate::monkesto::expense::storage::StoredExpenseEvent;
use crate::organization::OrganizationId;
use crate::time::Timestamp;
use disintegrate::serde::prost::Prost;
use disintegrate::{EventStore, StreamItem, StreamQuery, query};
use disintegrate_postgres::{Error as StoreError, PgEventId, PgEventStore};
use futures_util::{Stream, TryStreamExt};
use sqlx::{PgPool, postgres::PgPoolOptions};

type RawEventStore = PgEventStore<ExpenseEvent, Prost<ExpenseEvent, StoredExpenseEvent>>;

pub async fn open(database: &PgPool) -> Result<ExpenseEventStore, StoreError> {
    sqlx::query!("CREATE SCHEMA IF NOT EXISTS expense")
        .execute(database)
        .await?;

    // Disintegrate uses unqualified names for its store objects.
    let pool = PgPoolOptions::new()
        .after_connect(|connection, _| {
            Box::pin(async move {
                sqlx::query!("SET search_path TO expense")
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect_with(database.connect_options().as_ref().clone())
        .await?;

    Ok(ExpenseEventStore(
        PgEventStore::try_new(pool, Prost::default()).await?,
    ))
}

#[derive(Clone)]
pub struct ExpenseEventStore(RawEventStore);

impl ExpenseEventStore {
    pub(super) fn organization(&self, organization_id: OrganizationId) -> OrganizationExpenseStore {
        OrganizationExpenseStore {
            store: self.0.clone(),
            organization_id,
        }
    }
}

#[derive(Clone)]
pub(super) struct OrganizationExpenseStore {
    store: RawEventStore,
    organization_id: OrganizationId,
}

#[derive(Debug, thiserror::Error)]
pub(super) enum CreateDepartmentError {
    #[error("department name must not be blank")]
    InvalidName,
    #[error("department write conflict")]
    Conflict,
    #[error("failed to append department event")]
    Store(#[source] StoreError),
}

#[derive(Debug, thiserror::Error)]
pub(super) enum WithdrawExpenseError {
    #[error("expense not found")]
    NotFound,
    #[error("expense changed while withdrawing")]
    Conflict,
    #[error(transparent)]
    Store(#[from] StoreError),
}

#[derive(Debug, thiserror::Error)]
pub(super) enum DepartmentApproverError {
    #[error("department not found")]
    NotFound,
    #[error("department changed")]
    Conflict,
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl OrganizationExpenseStore {
    pub(super) async fn create_department(
        &self,
        user_id: UserId,
        department_id: DepartmentId,
        name: &str,
        timestamp: Timestamp,
    ) -> Result<PgEventId, CreateDepartmentError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(CreateDepartmentError::InvalidName);
        }

        let organization_id = self.organization_id;
        let department = query!(DepartmentEvent; organization_id == organization_id, department_id == department_id);
        let event = ExpenseEvent::DepartmentCreated {
            organization_id,
            department_id,
            authority: Authority::Direct(Actor::User(user_id)),
            timestamp,
            name: name.to_owned(),
        };
        // Version zero requires this department ID to have no events yet.
        let persisted = self
            .store
            .append(vec![event], department, 0)
            .await
            .map_err(|error| match error {
                StoreError::Concurrency => CreateDepartmentError::Conflict,
                StoreError::Database(ref error)
                    if error
                        .as_database_error()
                        .is_some_and(|error| error.code().as_deref() == Some("40001")) =>
                {
                    CreateDepartmentError::Conflict
                }
                error => CreateDepartmentError::Store(error),
            })?;
        Ok(persisted.event_id())
    }

    pub(super) async fn submit(
        &self,
        expense_id: ExpenseId,
        requester_id: UserId,
        submission: Submission,
        timestamp: Timestamp,
    ) -> Result<(), StoreError> {
        let organization_id = self.organization_id;
        let query = query!(ExpenseLifecycleEvent; organization_id == organization_id, expense_id == expense_id);
        self.store
            .append(
                vec![ExpenseEvent::ExpenseSubmitted {
                    organization_id,
                    expense_id,
                    requester_id,
                    authority: Authority::Direct(Actor::User(requester_id)),
                    timestamp,
                    submission,
                }],
                query,
                0,
            )
            .await?;
        Ok(())
    }

    pub(super) async fn withdraw(
        &self,
        expense_id: ExpenseId,
        user_id: UserId,
        timestamp: Timestamp,
    ) -> Result<(), WithdrawExpenseError> {
        let organization_id = self.organization_id;
        let query = query!(ExpenseLifecycleEvent; organization_id == organization_id, expense_id == expense_id);
        let mut events = self.store.stream(&query);
        let mut version = None;
        while let Some(item) = events.try_next().await? {
            if let StreamItem::Event(event) = item {
                let id = event.id();
                match event.into_inner() {
                    ExpenseLifecycleEvent::ExpenseSubmitted { requester_id, .. } => {
                        if requester_id != user_id {
                            return Err(WithdrawExpenseError::NotFound);
                        }
                        version = Some(id);
                    }
                    ExpenseLifecycleEvent::ExpenseWithdrawn { requester_id, .. } => {
                        return if requester_id == user_id && version.is_some() {
                            Ok(())
                        } else {
                            Err(WithdrawExpenseError::NotFound)
                        };
                    }
                }
            }
        }
        drop(events);
        let version = version.ok_or(WithdrawExpenseError::NotFound)?;
        self.store
            .append(
                vec![ExpenseEvent::ExpenseWithdrawn {
                    organization_id,
                    expense_id,
                    requester_id: user_id,
                    authority: Authority::Direct(Actor::User(user_id)),
                    timestamp,
                }],
                query,
                version,
            )
            .await
            .map_err(|error| match error {
                StoreError::Concurrency => WithdrawExpenseError::Conflict,
                StoreError::Database(ref error)
                    if error
                        .as_database_error()
                        .is_some_and(|error| error.code().as_deref() == Some("40001")) =>
                {
                    WithdrawExpenseError::Conflict
                }
                error => WithdrawExpenseError::Store(error),
            })?;
        Ok(())
    }

    pub(super) fn requester_events(
        &self,
        requester_id: UserId,
        after: PgEventId,
    ) -> impl Stream<Item = Result<StreamItem<PgEventId, ExpenseLifecycleEvent>, StoreError>> + '_
    {
        let organization_id = self.organization_id;
        let query = query!(ExpenseLifecycleEvent; organization_id == organization_id, requester_id == requester_id).change_origin(after);
        async_stream::try_stream! {
            let mut events = self.store.stream(&query);
            while let Some(event) = events.try_next().await? {
                yield event;
            }
        }
    }

    pub(super) async fn set_approver(
        &self,
        department_id: DepartmentId,
        user_id: UserId,
        actor: UserId,
        assigned: bool,
        timestamp: Timestamp,
    ) -> Result<(), DepartmentApproverError> {
        let organization_id = self.organization_id;
        let query = query!(DepartmentEvent; organization_id == organization_id, department_id == department_id);
        let mut events = self.store.stream(&query);
        let mut version = 0;
        let mut exists = false;
        let mut current = false;
        while let Some(item) = events.try_next().await? {
            if let StreamItem::Event(event) = item {
                version = event.id();
                match event.into_inner() {
                    DepartmentEvent::DepartmentCreated { .. } => exists = true,
                    DepartmentEvent::DepartmentApproverAssigned {
                        user_id: assigned_user,
                        ..
                    } if assigned_user == user_id => current = true,
                    DepartmentEvent::DepartmentApproverRemoved {
                        user_id: removed_user,
                        ..
                    } if removed_user == user_id => current = false,
                    _ => {}
                }
            }
        }
        drop(events);
        if !exists {
            return Err(DepartmentApproverError::NotFound);
        }
        if current == assigned {
            return Ok(());
        }
        let authority = Authority::Direct(Actor::User(actor));
        let event = if assigned {
            ExpenseEvent::DepartmentApproverAssigned {
                organization_id,
                department_id,
                user_id,
                authority,
                timestamp,
            }
        } else {
            ExpenseEvent::DepartmentApproverRemoved {
                organization_id,
                department_id,
                user_id,
                authority,
                timestamp,
            }
        };
        self.store
            .append(vec![event], query, version)
            .await
            .map_err(|error| match error {
                StoreError::Concurrency => DepartmentApproverError::Conflict,
                StoreError::Database(ref error)
                    if error
                        .as_database_error()
                        .is_some_and(|error| error.code().as_deref() == Some("40001")) =>
                {
                    DepartmentApproverError::Conflict
                }
                error => DepartmentApproverError::Store(error),
            })?;
        Ok(())
    }

    pub(super) async fn departments(&self) -> Result<Vec<(DepartmentId, String)>, StoreError> {
        let mut departments = Vec::new();
        let events = self.department_events(0);
        futures_util::pin_mut!(events);
        while let Some(item) = events.try_next().await? {
            if let StreamItem::Event(event) = item
                && let DepartmentEvent::DepartmentCreated {
                    department_id,
                    name,
                    ..
                } = event.into_inner()
            {
                departments.push((department_id, name));
            }
        }
        Ok(departments)
    }

    pub(super) fn department_events(
        &self,
        after: PgEventId,
    ) -> impl Stream<Item = Result<StreamItem<PgEventId, DepartmentEvent>, StoreError>> + '_ {
        let query = department_query(self.organization_id).change_origin(after);
        async_stream::try_stream! {
            let mut events = self.store.stream(&query);
            while let Some(event) = events.try_next().await? {
                yield event;
            }
        }
    }
}

fn department_query(organization_id: OrganizationId) -> StreamQuery<PgEventId, DepartmentEvent> {
    query!(DepartmentEvent; organization_id == organization_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use disintegrate::PersistedEvent;

    #[sqlx::test(migrations = false)]
    #[ignore = "requires a PostgreSQL DATABASE_URL for disposable test databases"]
    async fn withdrawal_requires_ownership_and_appends_once(
        database: PgPool,
    ) -> Result<(), axum::BoxError> {
        use crate::expense::event::Delivery;

        let store = open(&database).await?;
        let organization = store.organization(OrganizationId::new());
        let other_organization = store.organization(OrganizationId::new());
        let owner = UserId::new();
        let other = UserId::new();
        let expense = ExpenseId::new();
        let time = Timestamp(chrono::DateTime::UNIX_EPOCH);
        organization
            .submit(
                expense,
                owner,
                Submission {
                    department_id: DepartmentId::new(),
                    amount_cents: 1234,
                    payee: "Jordan Lee".into(),
                    description: "Supplies".into(),
                    delivery: Delivery::Pickup,
                    receipt_file_ids: Vec::new(),
                },
                time,
            )
            .await?;

        assert!(matches!(
            organization.withdraw(expense, other, time).await,
            Err(WithdrawExpenseError::NotFound)
        ));
        assert!(matches!(
            other_organization.withdraw(expense, owner, time).await,
            Err(WithdrawExpenseError::NotFound)
        ));

        let (first, second) = tokio::join!(
            organization.withdraw(expense, owner, time),
            organization.withdraw(expense, owner, time),
        );
        assert!(first.is_ok() || second.is_ok());
        for result in [first, second] {
            match result {
                Ok(()) | Err(WithdrawExpenseError::Conflict) => {}
                Err(error) => return Err(error.into()),
            }
        }
        organization.withdraw(expense, owner, time).await?;

        let replay: Vec<_> = organization
            .requester_events(owner, 0)
            .try_collect()
            .await?;
        assert!(matches!(replay.as_slice(), [
            StreamItem::Event(submitted), StreamItem::Event(withdrawn), StreamItem::End(_)
        ] if matches!(&**submitted, ExpenseLifecycleEvent::ExpenseSubmitted { expense_id, .. } if *expense_id == expense)
          && matches!(&**withdrawn, ExpenseLifecycleEvent::ExpenseWithdrawn { expense_id, requester_id, .. } if *expense_id == expense && *requester_id == owner)));
        let hidden: Vec<_> = organization
            .requester_events(other, 0)
            .try_collect()
            .await?;
        assert!(matches!(hidden.as_slice(), [StreamItem::End(_)]));
        Ok(())
    }

    #[test]
    fn department_queries_are_organization_scoped() {
        let org = OrganizationId::new();
        let event = |organization_id| {
            PersistedEvent::new(
                10,
                DepartmentEvent::DepartmentCreated {
                    organization_id,
                    department_id: DepartmentId::new(),
                    authority: Authority::Direct(Actor::System),
                    timestamp: Timestamp(chrono::DateTime::UNIX_EPOCH),
                    name: "Hospitality".into(),
                },
            )
        };
        let query = department_query(org);
        assert!(query.matches(&event(org)));
        assert!(!query.matches(&event(OrganizationId::new())));
        assert!(!query.change_origin(10).matches(&event(org)));
    }
}
