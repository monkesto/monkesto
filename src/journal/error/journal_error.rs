use crate::authn::UserId;
use crate::authn::user::UserError;
use crate::email::EmailError;
use crate::id::ident_error::IdentError;
use crate::journal::account::{AccountId, AccountTypeFromIntError};
use crate::journal::activity::ActivityId;
use crate::journal::activity::kind::ActivityKindFromIntError;
use crate::journal::cancellation::CancellationId;
use crate::journal::deposit::{DepositId, DepositValidationError};
use crate::journal::error::transaction_validation::TransactionValidationError;
use crate::journal::file::FileId;
use crate::journal::fund::FundId;
use crate::journal::jewel::JewelImportError;
use crate::journal::party::PartyId;
use crate::journal::payment::PaymentId;
use crate::journal::r#return::{ReturnId, ReturnValidationError};
use crate::journal::service::{EventType, StreamType};
use crate::journal::transaction::memo::MemoError;
use crate::journal::transaction::{FinancialPeriodFromIntError, TransactionId};
use crate::journal::{JournalId, PermissionDecodeError, Permissions};
use crate::name::NameError;
use crate::proto::DecodeError;
use aws_sdk_s3::error::SdkError;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum_login::tracing::error;
use std::backtrace::Backtrace;
use thiserror::Error;

#[derive(Error, Debug)]
pub enum JournalError {
    #[error("a journal already exists with the id {0}")]
    IdCollision(JournalId),

    #[error("an account already exists with the id {0}")]
    AccountIdCollision(AccountId),

    #[error("an activity already exists with the id {0}")]
    ActivityIdCollision(ActivityId),

    #[error("a fund already exists with the id {0}")]
    FundIdCollision(FundId),

    #[error("a transaction already exists with the id {0}")]
    TransactionIdCollision(TransactionId),

    #[error("a file already exists with the id {0}")]
    FileIdCollision(FileId),

    #[error("a party already exists with the id {0}")]
    PartyIdCollision(PartyId),

    #[error("a deposit already exists with the id {0}")]
    DepositIdCollision(DepositId),

    #[error("a payment already exists with the id {0}")]
    PaymentIdCollision(PaymentId),

    #[error("a return already exists with the id {0}")]
    ReturnIdCollision(ReturnId),

    #[error("a cancellation already exists with the id {0}")]
    CancellationIdCollision(CancellationId),

    #[error("invalid journal: {0}")]
    InvalidJournal(JournalId),

    #[error("invalid account: {0}")]
    InvalidAccount(AccountId),

    #[error("invalid activity: {0}")]
    InvalidActivity(ActivityId),

    #[error("invalid fund: {0}")]
    InvalidFund(FundId),

    #[error("invalid transaction: {0}")]
    InvalidTransaction(TransactionId),

    #[error(transparent)]
    TransactionValidation(#[from] TransactionValidationError),

    #[error("The user doesn't have the {:?} permission", .0)]
    Permissions(Permissions),

    #[error("The user {0} already has access to this journal")]
    UserAlreadyHasAccess(UserId),

    #[error("The user {0} doesn't have access to this journal")]
    UserDoesntHaveAccess(UserId),

    #[error("Failed to create an Ident: {0}")]
    IdentCreation(#[from] IdentError),

    #[error("sqlx returned an error: {0}; backtrace {:#?}", backtrace)]
    Sqlx {
        #[from]
        source: sqlx::Error,
        backtrace: Backtrace,
    },

    #[error("failed to construct permissions from an integer: {0}")]
    PermissionDecode(#[from] PermissionDecodeError),

    #[error("failed to decode an event: {0}")]
    EventDecode(#[from] DecodeError),

    #[error("an S3 transaction failed: {0}")]
    S3(String),

    #[error("invalid file: {0}")]
    InvalidFile(FileId),

    #[error("invalid party: {0}")]
    InvalidParty(PartyId),

    #[error("invalid deposit: {0}")]
    InvalidDeposit(DepositId),

    #[error("invalid payment: {0}")]
    InvalidPayment(PaymentId),

    #[error("invalid return: {0}")]
    InvalidReturn(ReturnId),

    #[error("invalid cancellation: {0}")]
    InvalidCancellation(CancellationId),

    #[error("failed to import from a jewel database: {0}")]
    JewelImport(#[from] JewelImportError),

    #[error("failed to create a memo: {0}")]
    Memo(#[from] MemoError),

    #[error("failed to create a name: {0}")]
    Name(#[from] NameError),

    #[error("got an error from the user store: {0}")]
    User(#[from] UserError),

    #[error(transparent)]
    Email(#[from] EmailError),

    #[error("tried to remove or update the permissions of the journal owner ({0})")]
    OwnerModification(UserId),

    #[error(transparent)]
    ActivityKindFromInt(#[from] ActivityKindFromIntError),

    #[error(transparent)]
    AccountTypeFromInt(#[from] AccountTypeFromIntError),

    #[error("multiple entries in the same donation have the id {0}")]
    #[expect(unused)]
    DonationEntryIdCollision(i64),

    #[error(transparent)]
    DepositValidation(#[from] DepositValidationError),

    #[error(transparent)]
    FinancialPeriodFromInt(#[from] FinancialPeriodFromIntError),

    #[error(
        "encountered an unexpected event when building a statequery\n stream type: {:?}\n event type: {:?}",
        stream_type,
        event_type
    )]
    UnexpectedEventType {
        stream_type: StreamType,
        event_type: EventType,
    },

    #[error(transparent)]
    ReturnValidation(#[from] ReturnValidationError),
}

impl<E, R> From<SdkError<E, R>> for JournalError {
    fn from(value: SdkError<E, R>) -> Self {
        Self::S3(value.to_string())
    }
}

pub type JournalResult<T> = Result<T, JournalError>;

impl IntoResponse for JournalError {
    fn into_response(self) -> Response {
        use JournalError::*;
        match self {
            EventDecode(_)
            | PermissionDecode(_)
            | Sqlx { .. }
            | S3(_)
            | UnexpectedEventType { .. } => {
                error!("{}", self);
                StatusCode::INTERNAL_SERVER_ERROR.into_response()
            }
            IdCollision(_)
            | AccountIdCollision(_)
            | ActivityIdCollision(_)
            | FundIdCollision(_)
            | TransactionIdCollision(_)
            | FileIdCollision(_)
            | PartyIdCollision(_)
            | DepositIdCollision(_)
            | PaymentIdCollision(_)
            | ReturnIdCollision(_)
            | CancellationIdCollision(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Id collision, try again.",
            )
                .into_response(),
            InvalidJournal(_)
            | InvalidAccount(_)
            | InvalidActivity(_)
            | InvalidFund(_)
            | InvalidTransaction(_)
            | InvalidFile(_)
            | InvalidParty(_)
            | InvalidDeposit(_)
            | InvalidPayment(_)
            | InvalidReturn(_)
            | InvalidCancellation(_) => {
                (StatusCode::CONFLICT, "tried to fetch an invalid resource").into_response()
            }
            TransactionValidation(e) => e.into_response(),
            Permissions(perms) => (
                StatusCode::UNAUTHORIZED,
                format!("The {:?} permission is required", perms),
            )
                .into_response(),
            UserAlreadyHasAccess(_) => (
                StatusCode::CONFLICT,
                "The user already has access to this journal",
            )
                .into_response(),
            UserDoesntHaveAccess(_) => (
                StatusCode::CONFLICT,
                "The user doesn't have access to this journal",
            )
                .into_response(),
            JewelImport(e) => e.into_response(),
            IdentCreation(_) => (StatusCode::BAD_REQUEST, "Invalid id").into_response(),
            Memo(_) => (
                StatusCode::BAD_REQUEST,
                "Memos must have a maximum of 100 characters",
            )
                .into_response(),
            Name(_) => (
                StatusCode::BAD_REQUEST,
                "Names must have a maximum of 64 characters",
            )
                .into_response(),
            User(e) => e.into_response(),
            Email(_) => (StatusCode::BAD_REQUEST, "Invalid email").into_response(),
            OwnerModification(_) => (
                StatusCode::BAD_REQUEST,
                "Can't update the permissions of or remove the journal owner",
            )
                .into_response(),
            ActivityKindFromInt(_) => {
                (StatusCode::BAD_REQUEST, "Invalid activity kind").into_response()
            }
            AccountTypeFromInt(_) => {
                (StatusCode::BAD_REQUEST, "Invalid account type").into_response()
            }
            DonationEntryIdCollision(_) => (
                StatusCode::BAD_REQUEST,
                "Multiple donation entries have the same id",
            )
                .into_response(),
            DepositValidation(e) => e.into_response(),
            FinancialPeriodFromInt(_) => {
                (StatusCode::BAD_REQUEST, "Invalid period").into_response()
            }
            ReturnValidation(e) => e.into_response(),
        }
    }
}
