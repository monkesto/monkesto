pub mod user_error;

use crate::authn::passkey::PasskeyError;
use crate::id::ident_error::IdentError;
use crate::organization::invitation::VerifySigError;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum_login::tracing::error;
use disintegrate::{BoxDynError, DecisionError};
use thiserror::Error;
pub use user_error::{UserError, UserResult};

#[derive(Error, Debug)]
pub enum AuthnError {
    #[error(transparent)]
    User(#[from] UserError),
    #[error(transparent)]
    Passkey(#[from] PasskeyError),
    #[error(transparent)]
    Ident(#[from] IdentError),
    #[error(transparent)]
    SignatureVerification(#[from] VerifySigError),
    #[error("tried to signup with an invalid invite reference")]
    InviteReference,
    #[error("got an error from the disintegrate event store: {0}")]
    DisintegrateEvent(BoxDynError),
    #[error("got an error from the disintegrate state store: {0}")]
    DisintegrateState(BoxDynError),
}

impl IntoResponse for AuthnError {
    fn into_response(self) -> axum::response::Response {
        match self {
            Self::DisintegrateState(_) | Self::DisintegrateEvent(_) => {
                error!("{}", self);
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Internal Error, try again later",
                )
                    .into_response()
            }
            Self::User(err) => err.into_response(),
            Self::Passkey(err) => err.into_response(),
            Self::Ident(_) => (StatusCode::BAD_REQUEST, "invalid ident").into_response(),
            Self::InviteReference => {
                (StatusCode::BAD_REQUEST, "invalid invite reference").into_response()
            }
            Self::SignatureVerification(err) => err.into_response(),
        }
    }
}

impl From<DecisionError<AuthnError>> for AuthnError {
    fn from(error: DecisionError<AuthnError>) -> Self {
        match error {
            DecisionError::EventStore(e) => AuthnError::DisintegrateEvent(e),
            DecisionError::StateStore(e) => AuthnError::DisintegrateState(e),
            DecisionError::Domain(e) => e,
        }
    }
}
