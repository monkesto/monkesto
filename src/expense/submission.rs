use super::{
    DepartmentId, ExpenseId,
    event::{Delivery, ExpenseLifecycleEvent, Submission},
    store::ExpenseTransitionError,
};
use crate::{
    AppState,
    authn::AuthSession,
    file::{FileError, FileId, FileReference, MAX_FILE_SIZE},
    organization::{OrganizationError, OrganizationId},
    time::{DefaultTimeProvider, TimeProvider},
};
use axum::{
    BoxError, Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Extension, Multipart, Path, State, multipart::MultipartError},
    http::{StatusCode, header},
    response::{
        IntoResponse, Redirect, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{get, post},
};
use disintegrate::StreamItem;
use futures_util::{StreamExt, TryStreamExt};
use rust_decimal::{Decimal, prelude::ToPrimitive};
use serde::Serialize;
use std::{collections::HashMap, time::Duration};
use tokio_util::sync::CancellationToken;

const MAX_FORM_SIZE: usize = 50 * 1024 * 1024;
const MAX_FIELD_SIZE: usize = 16 * 1024;

pub(super) fn router(shutdown: CancellationToken) -> Router<AppState> {
    Router::new()
        .route(
            "/expense/{organization_id}/",
            get(page)
                .post(submit)
                .layer(DefaultBodyLimit::max(MAX_FORM_SIZE)),
        )
        .route("/expense/{organization_id}/form", get(form_context))
        .route("/expense/{organization_id}/events", get(events))
        .route(
            "/expense/{organization_id}/{expense_id}/withdraw",
            post(withdraw),
        )
        .layer(Extension(shutdown))
}

pub(super) fn organization_id(raw: &str) -> Result<OrganizationId, StatusCode> {
    raw.parse().map_err(|_| StatusCode::BAD_REQUEST)
}

pub(super) async fn organization(
    state: &AppState,
    id: OrganizationId,
) -> Result<crate::organization::Organization, StatusCode> {
    state
        .organization_service
        .get_organization(id)
        .await
        .map_err(|error| match error {
            OrganizationError::OrganizationNotFound(_) => StatusCode::NOT_FOUND,
            error => {
                crate::tracing::error!(%error, "failed to load expense organization");
                StatusCode::INTERNAL_SERVER_ERROR
            }
        })
}

async fn page(
    State(state): State<AppState>,
    Path(raw): Path<String>,
    session: AuthSession,
) -> Result<Response, StatusCode> {
    let id = organization_id(&raw)?;
    organization(&state, id).await?;
    if session.user.is_none() {
        return Ok(Redirect::to(&format!("/signin?next=%2Fexpense%2F{id}%2F")).into_response());
    }
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        super::view::bootstrap().await,
    )
        .into_response())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DepartmentChoice {
    id: String,
    name: String,
    can_approve: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FormContext {
    organization_name: String,
    departments: Vec<DepartmentChoice>,
    can_manage_departments: bool,
    can_review: bool,
}

async fn form_context(
    State(state): State<AppState>,
    Path(raw): Path<String>,
    session: AuthSession,
) -> Result<impl IntoResponse, StatusCode> {
    let user = session.user.ok_or(StatusCode::UNAUTHORIZED)?;
    let id = organization_id(&raw)?;
    let organization = organization(&state, id).await?;
    let departments = state
        .expense_store
        .organization(id)
        .departments()
        .await
        .map_err(|error| {
            crate::tracing::error!(%error, "failed to load expense departments");
            StatusCode::INTERNAL_SERVER_ERROR
        })?;
    let role = state
        .organization_service
        .membership(id, user.id)
        .await
        .map_err(|error| {
            crate::tracing::error!(%error, "failed to load organization membership");
            StatusCode::INTERNAL_SERVER_ERROR
        })?;
    let approver_departments = if super::current_member(role) {
        state
            .expense_store
            .organization(id)
            .approver_departments(user.id)
            .await
            .map_err(super::review::server_error)?
    } else {
        Default::default()
    };
    let can_manage_departments = super::admin_access(id, role).is_some();
    let can_review = !approver_departments.is_empty()
        || (super::current_member(role)
            && state
                .expense_store
                .organization(id)
                .has_treasury_assignment(user.id)
                .await
                .map_err(super::review::server_error)?);
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(FormContext {
            organization_name: organization.name.to_string(),
            departments: departments
                .into_iter()
                .map(|(id, name)| DepartmentChoice {
                    id: id.to_string(),
                    name,
                    can_approve: approver_departments.contains(&id),
                })
                .collect(),
            can_manage_departments,
            can_review,
        }),
    ))
}

#[derive(Debug)]
struct SubmitError(StatusCode, &'static str);

impl IntoResponse for SubmitError {
    fn into_response(self) -> Response {
        (self.0, self.1).into_response()
    }
}

impl From<MultipartError> for SubmitError {
    fn from(error: MultipartError) -> Self {
        if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
            Self(
                error.status(),
                "The upload exceeds the 50 MiB request limit.",
            )
        } else {
            Self(StatusCode::BAD_REQUEST, "Could not read the expense form.")
        }
    }
}

fn invalid(message: &'static str) -> SubmitError {
    SubmitError(StatusCode::BAD_REQUEST, message)
}

async fn read_form(mut multipart: Multipart) -> Result<(Submission, Vec<Bytes>), SubmitError> {
    let mut fields = HashMap::new();
    let mut receipts = Vec::new();
    while let Some(mut field) = multipart.next_field().await? {
        match field.name() {
            Some("receipts") if field.file_name() == Some("") => continue,
            Some("receipts") => {
                let mut bytes = Vec::new();
                while let Some(chunk) = field.chunk().await? {
                    if bytes.len() + chunk.len() > MAX_FILE_SIZE {
                        return Err(SubmitError(
                            StatusCode::PAYLOAD_TOO_LARGE,
                            "Each receipt must be 10 MiB or smaller.",
                        ));
                    }
                    bytes.extend_from_slice(&chunk);
                }
                if bytes.is_empty() {
                    return Err(invalid("A receipt file is empty."));
                }
                receipts.push(Bytes::from(bytes));
            }
            Some(
                name @ ("department_id" | "amount" | "payee" | "description" | "delivery"
                | "address"),
            ) if field.file_name().is_none() => {
                let name = name.to_owned();
                let mut bytes = Vec::new();
                while let Some(chunk) = field.chunk().await? {
                    if bytes.len() + chunk.len() > MAX_FIELD_SIZE {
                        return Err(invalid("A form field is too long."));
                    }
                    bytes.extend_from_slice(&chunk);
                }
                let value = String::from_utf8(bytes).map_err(|_| invalid("Invalid form text."))?;
                if fields.insert(name, value.trim().to_owned()).is_some() {
                    return Err(invalid("A form field was submitted more than once."));
                }
            }
            _ => return Err(invalid("Unexpected expense form field.")),
        }
    }

    let mut required = |name, message| {
        fields
            .remove(name)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| invalid(message))
    };
    let department_id = required("department_id", "Choose a department.")?
        .parse()
        .map_err(|_| invalid("Choose a valid department."))?;
    let amount = required("amount", "Enter the amount.")?;
    let amount_cents = amount_cents(&amount)
        .ok_or_else(|| invalid("Enter a positive dollar amount with up to two decimal places."))?;
    let payee = required("payee", "Enter the name to print on the check.")?;
    let description = required("description", "Describe the expense.")?;
    let delivery = match required("delivery", "Choose a delivery method.")?.as_str() {
        "pickup" => Delivery::Pickup,
        "mail" => Delivery::Mail {
            recipient: payee.clone(),
            address: required("address", "Enter the mailing address.")?,
        },
        _ => return Err(invalid("Choose a valid delivery method.")),
    };
    Ok((
        Submission {
            department_id,
            amount_cents,
            payee,
            description,
            delivery,
            receipt_file_ids: Vec::new(),
        },
        receipts,
    ))
}

fn amount_cents(amount: &str) -> Option<i64> {
    let amount = Decimal::from_str_exact(amount).ok()?;
    if amount <= Decimal::ZERO || amount.scale() > 2 {
        return None;
    }
    amount.checked_mul(Decimal::ONE_HUNDRED)?.to_i64()
}

async fn submit(
    State(state): State<AppState>,
    Path(raw): Path<String>,
    session: AuthSession,
    multipart: Multipart,
) -> Result<StatusCode, SubmitError> {
    let user = session.user.ok_or(SubmitError(
        StatusCode::UNAUTHORIZED,
        "Sign in to submit an expense.",
    ))?;
    let id =
        organization_id(&raw).map_err(|status| SubmitError(status, "Invalid organization."))?;
    organization(&state, id)
        .await
        .map_err(|status| SubmitError(status, "Could not open this organization."))?;
    let (mut submission, receipts) = read_form(multipart).await?;
    let store = state.expense_store.organization(id);
    let departments = store.departments().await.map_err(|error| {
        crate::tracing::error!(%error, "failed to check submitted department");
        SubmitError(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Could not check the department.",
        )
    })?;
    if !departments
        .iter()
        .any(|(id, _)| *id == submission.department_id)
    {
        return Err(invalid("Choose a department from this organization."));
    }

    let expense_id = ExpenseId::new();
    let files = state.file_service.organization(id);
    let reference = FileReference {
        service: "expense".into(),
        key: format!("submissions/{expense_id}"),
    };
    for bytes in receipts {
        let file_id = FileId::new();
        let result = async {
            files.create_file(file_id).await?;
            files.store_file(file_id, bytes).await?;
            files.retain_file(file_id, &reference).await
        }
        .await;
        if let Err(error) = result {
            // The expense has not been written, so its references can be released.
            for retained in submission.receipt_file_ids {
                if let Err(error) = files.release_file(retained, &reference).await {
                    crate::tracing::warn!(%error, %retained, "could not release receipt after upload failure");
                }
            }
            return Err(match error {
                FileError::UnsupportedMediaType => {
                    invalid("Receipts must be PDF, JPEG, or PNG files.")
                }
                FileError::TooLarge => SubmitError(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "Each receipt must be 10 MiB or smaller.",
                ),
                error => {
                    crate::tracing::error!(%error, %file_id, "could not store expense receipt");
                    SubmitError(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Could not upload a receipt. The expense was not submitted.",
                    )
                }
            });
        }
        submission.receipt_file_ids.push(file_id);
    }

    let auto_approve = match super::review::eligible_departments(&state, id, user.id).await {
        Ok(departments) => departments.contains(&submission.department_id),
        Err(error) => {
            crate::tracing::error!(%error, "could not check automatic approval");
            for receipt in submission.receipt_file_ids {
                if let Err(error) = files.release_file(receipt, &reference).await {
                    crate::tracing::warn!(%error, %receipt, "could not release receipt after submission check");
                }
            }
            return Err(SubmitError(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not check approver eligibility. The expense was not submitted.",
            ));
        }
    };
    store
        .submit(
            expense_id,
            user.id,
            submission,
            DefaultTimeProvider.get_time(),
            auto_approve,
        )
        .await
        .map_err(|error| {
            // An error at commit can leave the outcome uncertain. Keep the references
            // so a committed expense still has its receipts.
            crate::tracing::error!(%error, %expense_id, "could not confirm expense submission");
            SubmitError(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not confirm submission. Check My Requests before trying again.",
            )
        })?;
    Ok(StatusCode::CREATED)
}

async fn withdraw(
    State(state): State<AppState>,
    Path((raw_org, raw_expense)): Path<(String, String)>,
    session: AuthSession,
) -> Result<StatusCode, StatusCode> {
    let user = session.user.ok_or(StatusCode::UNAUTHORIZED)?;
    let id = organization_id(&raw_org)?;
    let expense_id = raw_expense.parse().map_err(|_| StatusCode::BAD_REQUEST)?;
    organization(&state, id).await?;
    state
        .expense_store
        .organization(id)
        .withdraw(expense_id, user.id, DefaultTimeProvider.get_time())
        .await
        .map_err(|error| match error {
            ExpenseTransitionError::NotFound => StatusCode::NOT_FOUND,
            ExpenseTransitionError::Conflict => StatusCode::CONFLICT,
            ExpenseTransitionError::Store(error) => {
                crate::tracing::error!(%error, %expense_id, "failed to withdraw expense");
                StatusCode::INTERNAL_SERVER_ERROR
            }
        })?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RequestSummary {
    id: String,
    timestamp: String,
    department_id: String,
    department_name: String,
    amount: String,
    payee: String,
    description: String,
    delivery: &'static str,
}

async fn events(
    State(state): State<AppState>,
    Path(raw): Path<String>,
    Extension(shutdown): Extension<CancellationToken>,
    session: AuthSession,
) -> Result<impl IntoResponse, StatusCode> {
    let user = session.user.ok_or(StatusCode::UNAUTHORIZED)?;
    let id = organization_id(&raw)?;
    organization(&state, id).await?;
    let guard = state
        .authn_service
        .stream_guard(&session.session)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let store = state.expense_store.organization(id);
    let stream = async_stream::try_stream! {
        yield Event::default().comment("connected");
        let mut cursor = 0;
        let mut replaying = true;
        let mut departments: HashMap<DepartmentId, String> = store.departments().await?.into_iter().collect();
        'poll: loop {
            let events = store.requester_events(user.id, cursor);
            futures_util::pin_mut!(events);
            let mut batch_size = 0;
            while let Some(item) = events.try_next().await? {
                match item {
                    StreamItem::End(head) if cursor > head => {
                        // Rebuild if the underlying store was reset.
                        cursor = 0;
                        replaying = true;
                        yield Event::default().event("reset").data("{}");
                        continue 'poll;
                    }
                    StreamItem::End(head) => cursor = head,
                    StreamItem::Event(event) => {
                        cursor = event.id();
                        match event.into_inner() {
                            ExpenseLifecycleEvent::ExpenseWithdrawn { expense_id, .. } => {
                                yield Event::default().event("ExpenseWithdrawn").json_data(serde_json::json!({ "id": expense_id.to_string() }))?;
                            }
                            ExpenseLifecycleEvent::ExpenseApproved { expense_id, .. } => {
                                yield Event::default().event("ExpenseApproved").json_data(serde_json::json!({ "id": expense_id.to_string() }))?;
                            }
                            ExpenseLifecycleEvent::ExpenseRejected { expense_id, reason, .. } => {
                                yield Event::default().event("ExpenseRejected").json_data(serde_json::json!({ "id": expense_id.to_string(), "reason": reason }))?;
                            }
                            ExpenseLifecycleEvent::ExpenseApprovalRevoked { expense_id, .. } => {
                                yield Event::default().event("ExpenseApprovalRevoked").json_data(serde_json::json!({ "id": expense_id.to_string() }))?;
                            }
                            ExpenseLifecycleEvent::ExpenseFulfilled { expense_id, .. } => {
                                yield Event::default().event("ExpenseFulfilled").json_data(serde_json::json!({ "id": expense_id.to_string() }))?;
                            }
                            ExpenseLifecycleEvent::ExpenseFulfillmentUndone { expense_id, .. } => {
                                yield Event::default().event("ExpenseFulfillmentUndone").json_data(serde_json::json!({ "id": expense_id.to_string() }))?;
                            }
                            ExpenseLifecycleEvent::ExpenseSubmitted { expense_id, timestamp, submission, .. } => {
                                if !departments.contains_key(&submission.department_id) {
                                    departments = store.departments().await?.into_iter().collect();
                                }
                                let summary = RequestSummary {
                                    id: expense_id.to_string(),
                                    timestamp: timestamp.to_rfc3339(),
                                    department_id: submission.department_id.to_string(),
                                    department_name: departments.get(&submission.department_id).cloned().unwrap_or_else(|| "Department unavailable".into()),
                                    amount: format!("{:.2}", Decimal::new(submission.amount_cents, 2)),
                                    payee: submission.payee,
                                    description: submission.description,
                                    delivery: match submission.delivery { Delivery::Pickup => "Pickup", Delivery::Mail { .. } => "Mail" },
                                };
                                yield Event::default().event("ExpenseSubmitted").json_data(summary)?;
                            }
                        }
                        batch_size += 1;
                        if batch_size == 64 { break; }
                    }
                }
            }
            if batch_size == 64 { continue; }
            if replaying {
                replaying = false;
                yield Event::default().event("replayed").data("{}");
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    };
    let stream = crate::authn::stream::guard_stream(stream, guard)
        .take_until(shutdown.cancelled_owned())
        .inspect_err(
            |error: &BoxError| crate::tracing::warn!(%error, "expense requester stream failed"),
        );
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Sse::new(stream).keep_alive(KeepAlive::new()),
    ))
}
