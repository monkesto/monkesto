mod commands;
pub mod event;
mod feed;
pub mod store;

use crate::AppState;
use axum::{Router, routing::post};
use tokio_util::sync::CancellationToken;

pub(crate) fn router(shutdown: CancellationToken) -> Router<AppState> {
    feed::router(shutdown).route("/expense/mileage", post(commands::record_mileage_post))
}
