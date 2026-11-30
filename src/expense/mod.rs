mod commands;
pub mod event;
mod feed;
pub mod store;
mod view;

use crate::AppState;
use axum::{Router, routing::post};
use tokio_util::sync::CancellationToken;

pub(crate) fn router(shutdown: CancellationToken, site_root: &str) -> Router<AppState> {
    feed::router(shutdown)
        .route("/expense/mileage", post(commands::record_mileage_post))
        .merge(view::router(site_root))
}
