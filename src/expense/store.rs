use super::{
    DepartmentId, ExpenseId,
    event::{
        DepartmentEvent, ExpenseEvent, ExpenseLifecycleEvent, ExpenseSettingsEvent, Submission,
        TreasuryEvent,
    },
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
use std::collections::HashSet;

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

    let store = PgEventStore::try_new(pool.clone(), Prost::default()).await?;
    crate::event_store::stabilize_epoch(&pool).await?;
    let mut tx = database.begin().await?;
    sqlx::raw_sql(include_str!("review_email.sql"))
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(ExpenseEventStore(store))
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
pub(super) enum ExpenseTransitionError {
    #[error("expense not found")]
    NotFound,
    #[error("expense is no longer pending or changed concurrently")]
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

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum RequestStatus {
    Pending,
    Withdrawn,
    Approved,
    Fulfilled,
    Rejected { reason: String },
}

pub(super) struct ExpenseRequest {
    pub requester_id: UserId,
    pub timestamp: Timestamp,
    pub submission: Submission,
    pub status: RequestStatus,
    pub version: PgEventId,
}

pub(super) fn apply_expense_event(
    requests: &mut std::collections::HashMap<ExpenseId, ExpenseRequest>,
    version: PgEventId,
    event: ExpenseLifecycleEvent,
) {
    let (id, status) = match event {
        ExpenseLifecycleEvent::ExpenseSubmitted {
            expense_id,
            requester_id,
            timestamp,
            submission,
            ..
        } => {
            requests.insert(
                expense_id,
                ExpenseRequest {
                    requester_id,
                    timestamp,
                    submission,
                    status: RequestStatus::Pending,
                    version,
                },
            );
            return;
        }
        ExpenseLifecycleEvent::ExpenseWithdrawn { expense_id, .. } => {
            (expense_id, RequestStatus::Withdrawn)
        }
        ExpenseLifecycleEvent::ExpenseApproved { expense_id, .. }
        | ExpenseLifecycleEvent::ExpenseFulfillmentUndone { expense_id, .. } => {
            (expense_id, RequestStatus::Approved)
        }
        ExpenseLifecycleEvent::ExpenseApprovalRevoked { expense_id, .. } => {
            (expense_id, RequestStatus::Pending)
        }
        ExpenseLifecycleEvent::ExpenseFulfilled { expense_id, .. } => {
            (expense_id, RequestStatus::Fulfilled)
        }
        ExpenseLifecycleEvent::ExpenseRejected {
            expense_id, reason, ..
        } => (expense_id, RequestStatus::Rejected { reason }),
    };
    if let Some(request) = requests.get_mut(&id) {
        request.status = status;
        request.version = version;
    }
}

pub(super) enum ReviewDecision {
    Approve,
    Reject(String),
    RevokeApproval,
    MarkCheckWritten,
    UndoFulfillment,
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
        auto_approve: bool,
    ) -> Result<(), StoreError> {
        let organization_id = self.organization_id;
        let query = self.expense_query(expense_id);
        let mut events = vec![ExpenseEvent::ExpenseSubmitted {
            organization_id,
            expense_id,
            requester_id,
            authority: Authority::Direct(Actor::User(requester_id)),
            timestamp,
            submission,
        }];
        if auto_approve {
            events.push(ExpenseEvent::ExpenseApproved {
                organization_id,
                expense_id,
                requester_id,
                authority: Authority::Direct(Actor::System),
                timestamp,
                approver_id: requester_id,
                automatic: true,
            });
        }
        self.store.append(events, query, 0).await?;
        Ok(())
    }

    fn expense_query(
        &self,
        expense_id: ExpenseId,
    ) -> StreamQuery<PgEventId, ExpenseLifecycleEvent> {
        let organization_id = self.organization_id;
        query!(ExpenseLifecycleEvent; organization_id == organization_id, expense_id == expense_id)
    }

    pub(super) async fn expense(
        &self,
        expense_id: ExpenseId,
    ) -> Result<Option<ExpenseRequest>, StoreError> {
        let query = self.expense_query(expense_id);
        let mut events = self.store.stream(&query);
        let mut requests = std::collections::HashMap::new();
        while let Some(item) = events.try_next().await? {
            if let StreamItem::Event(event) = item {
                apply_expense_event(&mut requests, event.id(), event.into_inner());
            }
        }
        Ok(requests.remove(&expense_id))
    }

    pub(super) async fn withdraw(
        &self,
        expense_id: ExpenseId,
        user_id: UserId,
        timestamp: Timestamp,
    ) -> Result<(), ExpenseTransitionError> {
        let request = self
            .expense(expense_id)
            .await?
            .filter(|request| request.requester_id == user_id)
            .ok_or(ExpenseTransitionError::NotFound)?;
        match request.status {
            RequestStatus::Withdrawn => return Ok(()),
            RequestStatus::Pending => {}
            _ => return Err(ExpenseTransitionError::Conflict),
        }
        self.append_transition(
            expense_id,
            request.version,
            vec![ExpenseEvent::ExpenseWithdrawn {
                organization_id: self.organization_id,
                expense_id,
                requester_id: user_id,
                authority: Authority::Direct(Actor::User(user_id)),
                timestamp,
            }],
        )
        .await
    }

    pub(super) async fn record_review(
        &self,
        expense_id: ExpenseId,
        request: ExpenseRequest,
        actor: UserId,
        decision: ReviewDecision,
        timestamp: Timestamp,
    ) -> Result<(), ExpenseTransitionError> {
        let organization_id = self.organization_id;
        let requester_id = request.requester_id;
        let authority = Authority::Direct(Actor::User(actor));
        let approval = || ExpenseEvent::ExpenseApproved {
            organization_id,
            expense_id,
            requester_id,
            authority,
            timestamp,
            approver_id: actor,
            automatic: false,
        };
        let fulfilled = || ExpenseEvent::ExpenseFulfilled {
            organization_id,
            expense_id,
            requester_id,
            authority,
            timestamp,
        };
        let events = match (decision, &request.status) {
            (ReviewDecision::Approve, RequestStatus::Pending) => vec![approval()],
            (ReviewDecision::Reject(reason), RequestStatus::Pending) => {
                vec![ExpenseEvent::ExpenseRejected {
                    organization_id,
                    expense_id,
                    requester_id,
                    authority,
                    timestamp,
                    reason,
                }]
            }
            (ReviewDecision::RevokeApproval, RequestStatus::Approved) => {
                vec![ExpenseEvent::ExpenseApprovalRevoked {
                    organization_id,
                    expense_id,
                    requester_id,
                    authority,
                    timestamp,
                }]
            }
            (ReviewDecision::MarkCheckWritten, RequestStatus::Pending) => {
                vec![approval(), fulfilled()]
            }
            (ReviewDecision::MarkCheckWritten, RequestStatus::Approved) => vec![fulfilled()],
            (ReviewDecision::UndoFulfillment, RequestStatus::Fulfilled) => {
                vec![ExpenseEvent::ExpenseFulfillmentUndone {
                    organization_id,
                    expense_id,
                    requester_id,
                    authority,
                    timestamp,
                }]
            }
            _ => return Err(ExpenseTransitionError::Conflict),
        };
        self.append_transition(expense_id, request.version, events)
            .await
    }

    async fn append_transition(
        &self,
        expense_id: ExpenseId,
        version: PgEventId,
        events: Vec<ExpenseEvent>,
    ) -> Result<(), ExpenseTransitionError> {
        self.store
            .append(events, self.expense_query(expense_id), version)
            .await
            .map_err(|error| match error {
                StoreError::Concurrency => ExpenseTransitionError::Conflict,
                StoreError::Database(ref error)
                    if error
                        .as_database_error()
                        .is_some_and(|error| error.code().as_deref() == Some("40001")) =>
                {
                    ExpenseTransitionError::Conflict
                }
                error => ExpenseTransitionError::Store(error),
            })?;
        Ok(())
    }

    pub(super) fn lifecycle_events(
        &self,
        after: PgEventId,
    ) -> impl Stream<Item = Result<StreamItem<PgEventId, ExpenseLifecycleEvent>, StoreError>> + '_
    {
        let organization_id = self.organization_id;
        let query =
            query!(ExpenseLifecycleEvent; organization_id == organization_id).change_origin(after);
        async_stream::try_stream! {
            let mut events = self.store.stream(&query);
            while let Some(event) = events.try_next().await? {
                yield event;
            }
        }
    }

    pub(super) async fn department_approvers(
        &self,
        department_id: DepartmentId,
    ) -> Result<HashSet<UserId>, StoreError> {
        let organization_id = self.organization_id;
        let query = query!(DepartmentEvent; organization_id == organization_id, department_id == department_id);
        let mut events = self.store.stream(&query);
        let mut approvers = HashSet::new();
        while let Some(item) = events.try_next().await? {
            if let StreamItem::Event(event) = item {
                match event.into_inner() {
                    DepartmentEvent::DepartmentApproverAssigned { user_id, .. } => {
                        approvers.insert(user_id);
                    }
                    DepartmentEvent::DepartmentApproverRemoved { user_id, .. } => {
                        approvers.remove(&user_id);
                    }
                    DepartmentEvent::DepartmentCreated { .. } => {}
                }
            }
        }
        Ok(approvers)
    }

    pub(super) async fn approver_departments(
        &self,
        user: UserId,
    ) -> Result<HashSet<DepartmentId>, StoreError> {
        let mut departments = HashSet::new();
        let events = self.department_events(0);
        futures_util::pin_mut!(events);
        while let Some(item) = events.try_next().await? {
            if let StreamItem::Event(event) = item {
                match event.into_inner() {
                    DepartmentEvent::DepartmentApproverAssigned {
                        department_id,
                        user_id,
                        ..
                    } if user_id == user => {
                        departments.insert(department_id);
                    }
                    DepartmentEvent::DepartmentApproverRemoved {
                        department_id,
                        user_id,
                        ..
                    } if user_id == user => {
                        departments.remove(&department_id);
                    }
                    _ => {}
                }
            }
        }
        Ok(departments)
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

    fn treasury_query(&self, user_id: UserId) -> StreamQuery<PgEventId, TreasuryEvent> {
        let organization_id = self.organization_id;
        query!(TreasuryEvent; organization_id == organization_id, user_id == user_id)
    }

    async fn treasury_assignment(&self, user_id: UserId) -> Result<(bool, PgEventId), StoreError> {
        let query = self.treasury_query(user_id);
        let mut stream = self.store.stream(&query);
        let mut assigned = false;
        let mut version = 0;
        while let Some(item) = stream.try_next().await? {
            if let StreamItem::Event(event) = item {
                version = event.id();
                assigned = matches!(
                    event.into_inner(),
                    TreasuryEvent::TreasuryAccessGranted { .. }
                );
            }
        }
        Ok((assigned, version))
    }

    pub(super) async fn has_treasury_assignment(
        &self,
        user_id: UserId,
    ) -> Result<bool, StoreError> {
        Ok(self.treasury_assignment(user_id).await?.0)
    }

    pub(super) async fn set_treasury_access(
        &self,
        user_id: UserId,
        admin: UserId,
        assigned: bool,
        timestamp: Timestamp,
    ) -> Result<(), StoreError> {
        let (current, version) = self.treasury_assignment(user_id).await?;
        if current == assigned {
            return Ok(());
        }
        let organization_id = self.organization_id;
        let authority = Authority::Direct(Actor::User(admin));
        let event = if assigned {
            ExpenseEvent::TreasuryAccessGranted {
                organization_id,
                user_id,
                authority,
                timestamp,
            }
        } else {
            ExpenseEvent::TreasuryAccessRemoved {
                organization_id,
                user_id,
                authority,
                timestamp,
            }
        };
        self.store
            .append(vec![event], self.treasury_query(user_id), version)
            .await?;
        Ok(())
    }

    pub(super) fn settings_events(
        &self,
        after: PgEventId,
    ) -> impl Stream<Item = Result<StreamItem<PgEventId, ExpenseSettingsEvent>, StoreError>> + '_
    {
        let organization_id = self.organization_id;
        let query =
            query!(ExpenseSettingsEvent; organization_id == organization_id).change_origin(after);
        async_stream::try_stream! {
            let mut events = self.store.stream(&query);
            while let Some(event) = events.try_next().await? {
                yield event;
            }
        }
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
                false,
            )
            .await?;

        assert!(matches!(
            organization.withdraw(expense, other, time).await,
            Err(ExpenseTransitionError::NotFound)
        ));
        assert!(matches!(
            other_organization.withdraw(expense, owner, time).await,
            Err(ExpenseTransitionError::NotFound)
        ));

        let (first, second) = tokio::join!(
            organization.withdraw(expense, owner, time),
            organization.withdraw(expense, owner, time),
        );
        assert!(first.is_ok() || second.is_ok());
        for result in [first, second] {
            match result {
                Ok(()) | Err(ExpenseTransitionError::Conflict) => {}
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

    #[sqlx::test(migrations = false)]
    #[ignore = "requires a PostgreSQL DATABASE_URL for disposable test databases"]
    async fn records_automatic_approval_and_rejects_stale_decisions(
        database: PgPool,
    ) -> Result<(), axum::BoxError> {
        use crate::expense::event::Delivery;

        let store = open(&database).await?;
        let organization = store.organization(OrganizationId::new());
        let owner = UserId::new();
        let approver = UserId::new();
        let time = Timestamp(chrono::DateTime::UNIX_EPOCH);
        let submission = Submission {
            department_id: DepartmentId::new(),
            amount_cents: 1234,
            payee: "Jordan Lee".into(),
            description: "Supplies".into(),
            delivery: Delivery::Pickup,
            receipt_file_ids: Vec::new(),
        };
        let automatic = ExpenseId::new();
        organization
            .submit(automatic, owner, submission.clone(), time, true)
            .await?;
        let replay: Vec<_> = organization
            .requester_events(owner, 0)
            .try_collect()
            .await?;
        assert!(matches!(replay.as_slice(), [
            StreamItem::Event(submitted), StreamItem::Event(approved), StreamItem::End(_)
        ] if matches!(&**submitted, ExpenseLifecycleEvent::ExpenseSubmitted { expense_id, .. } if *expense_id == automatic)
          && matches!(&**approved, ExpenseLifecycleEvent::ExpenseApproved { expense_id, approver_id, automatic: true, .. } if *expense_id == automatic && *approver_id == owner)));
        assert!(matches!(
            organization.withdraw(automatic, owner, time).await,
            Err(ExpenseTransitionError::Conflict)
        ));

        let pending = ExpenseId::new();
        organization
            .submit(pending, owner, submission, time, false)
            .await?;
        let current = organization.expense(pending).await?.unwrap();
        let stale = organization.expense(pending).await?.unwrap();
        let reason = "Please provide a receipt.";
        organization
            .record_review(
                pending,
                current,
                approver,
                ReviewDecision::Reject(reason.into()),
                time,
            )
            .await?;
        assert!(matches!(
            organization
                .record_review(pending, stale, approver, ReviewDecision::Approve, time)
                .await,
            Err(ExpenseTransitionError::Conflict)
        ));
        assert_eq!(
            organization.expense(pending).await?.unwrap().status,
            RequestStatus::Rejected {
                reason: reason.into()
            }
        );
        Ok(())
    }

    #[sqlx::test(migrations = false)]
    #[ignore = "requires a PostgreSQL DATABASE_URL for disposable test databases"]
    async fn check_written_can_be_undone_and_conflicts_with_revocation(
        database: PgPool,
    ) -> Result<(), axum::BoxError> {
        use crate::expense::event::Delivery;

        let store = open(&database).await?;
        let organization = store.organization(OrganizationId::new());
        let owner = UserId::new();
        let approver = UserId::new();
        let time = Timestamp(chrono::DateTime::UNIX_EPOCH);
        let submission = Submission {
            department_id: DepartmentId::new(),
            amount_cents: 1234,
            payee: "Jordan Lee".into(),
            description: "Supplies".into(),
            delivery: Delivery::Pickup,
            receipt_file_ids: Vec::new(),
        };

        let pending = ExpenseId::new();
        organization
            .submit(pending, owner, submission.clone(), time, false)
            .await?;
        let request = organization.expense(pending).await?.unwrap();
        organization
            .record_review(
                pending,
                request,
                approver,
                ReviewDecision::MarkCheckWritten,
                time,
            )
            .await?;
        let replay: Vec<_> = organization
            .requester_events(owner, 0)
            .try_collect()
            .await?;
        assert!(matches!(replay.as_slice(), [
            StreamItem::Event(submitted), StreamItem::Event(approved), StreamItem::Event(fulfilled), StreamItem::End(_)
        ] if matches!(&**submitted, ExpenseLifecycleEvent::ExpenseSubmitted { expense_id, .. } if *expense_id == pending)
          && matches!(&**approved, ExpenseLifecycleEvent::ExpenseApproved { expense_id, approver_id, automatic: false, .. } if *expense_id == pending && *approver_id == approver)
          && matches!(&**fulfilled, ExpenseLifecycleEvent::ExpenseFulfilled { expense_id, .. } if *expense_id == pending)));
        let request = organization.expense(pending).await?.unwrap();
        assert_eq!(request.status, RequestStatus::Fulfilled);
        assert!(matches!(
            organization
                .record_review(
                    pending,
                    request,
                    approver,
                    ReviewDecision::RevokeApproval,
                    time
                )
                .await,
            Err(ExpenseTransitionError::Conflict)
        ));

        let fulfilled = organization.expense(pending).await?.unwrap();
        let stale = organization.expense(pending).await?.unwrap();
        organization
            .record_review(
                pending,
                fulfilled,
                approver,
                ReviewDecision::UndoFulfillment,
                time,
            )
            .await?;
        assert_eq!(
            organization.expense(pending).await?.unwrap().status,
            RequestStatus::Approved
        );
        assert!(matches!(
            organization
                .record_review(
                    pending,
                    stale,
                    approver,
                    ReviewDecision::UndoFulfillment,
                    time
                )
                .await,
            Err(ExpenseTransitionError::Conflict)
        ));
        let treasury = UserId::new();
        let other_organization = store.organization(OrganizationId::new());
        assert!(!organization.has_treasury_assignment(treasury).await?);
        organization
            .set_treasury_access(treasury, approver, true, time)
            .await?;
        organization
            .set_treasury_access(treasury, approver, true, time)
            .await?;
        assert!(organization.has_treasury_assignment(treasury).await?);
        assert!(!other_organization.has_treasury_assignment(treasury).await?);
        organization
            .set_treasury_access(treasury, approver, false, time)
            .await?;
        assert!(!organization.has_treasury_assignment(treasury).await?);

        let approved = ExpenseId::new();
        organization
            .submit(approved, owner, submission, time, true)
            .await?;
        let for_treasury = organization.expense(approved).await?.unwrap();
        let for_approver = organization.expense(approved).await?.unwrap();
        let (fulfilled, revoked) = tokio::join!(
            organization.record_review(
                approved,
                for_treasury,
                approver,
                ReviewDecision::MarkCheckWritten,
                time
            ),
            organization.record_review(
                approved,
                for_approver,
                approver,
                ReviewDecision::RevokeApproval,
                time
            ),
        );
        let status = organization.expense(approved).await?.unwrap().status;
        match (fulfilled, revoked) {
            (Ok(()), Err(ExpenseTransitionError::Conflict)) => {
                assert_eq!(status, RequestStatus::Fulfilled)
            }
            (Err(ExpenseTransitionError::Conflict), Ok(())) => {
                assert_eq!(status, RequestStatus::Pending)
            }
            result => panic!("expected precisely one transition to commit: {result:?}"),
        }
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
