use super::*;
use crate::journal::{
    error::transaction_validation::TransactionValidationError,
    transaction::{
        FinancialPeriod, TransactionId,
        entry::{EntryKind, EntrySide, TransactionEntries, TransactionEntry},
        memo::Memo,
    },
};
use axum::response::Response;

pub(super) struct CreateError(Box<Response>);
impl IntoResponse for CreateError {
    fn into_response(self) -> Response {
        *self.0
    }
}
fn response_error(error: impl IntoResponse) -> CreateError {
    CreateError(Box::new(error.into_response()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateTransaction {
    date: String,
    period: i8,
    memo: Option<String>,
    entries: Vec<CreateEntry>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateEntry {
    journal_id: String,
    amount: String,
    side: i8,
    account_id: Option<String>,
    activity_id: Option<String>,
    fund_id: Option<String>,
}

fn amount(raw: &str) -> Result<u64, TransactionValidationError> {
    use TransactionValidationError::*;
    let raw = raw.trim();
    let mut parts = raw.split('.');
    let whole = parts.next().unwrap_or_default();
    let fraction = parts.next();
    if whole.is_empty() || !whole.bytes().all(|b| b.is_ascii_digit()) || parts.next().is_some() {
        return Err(ParseDecimal(raw.to_owned()));
    }
    let fraction = match fraction {
        None => 0,
        Some(value) if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) => {
            return Err(ParseDecimal(raw.to_owned()));
        }
        Some(value) if value.len() > 2 => return Err(PartialCentValue(raw.to_owned())),
        Some(value) => {
            value
                .parse::<u64>()
                .map_err(|_| ParseDecimal(raw.to_owned()))?
                * if value.len() == 1 { 10 } else { 1 }
        }
    };
    let cents = whole
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(100))
        .and_then(|n| n.checked_add(fraction))
        .filter(|n| *n <= i64::MAX as u64)
        .ok_or_else(|| OutOfRange(raw.to_owned()))?;
    if cents == 0 {
        return Err(NegativeEntryAmount(raw.to_owned()));
    }
    Ok(cents)
}

pub(super) async fn create(
    session: AuthSession,
    State(state): State<AppState>,
    Path(raw): Path<String>,
    Json(form): Json<CreateTransaction>,
) -> Result<impl IntoResponse, CreateError> {
    let user = session
        .user
        .ok_or_else(|| response_error(StatusCode::UNAUTHORIZED))?;
    let org = raw
        .parse()
        .map_err(|_| response_error(StatusCode::BAD_REQUEST))?;
    access(&state, org, user.id, Permissions::CREATE)
        .await
        .map_err(response_error)?;
    let bad = |message: &'static str| response_error((StatusCode::BAD_REQUEST, message));
    let date = chrono::NaiveDate::parse_from_str(&form.date, "%Y-%m-%d")
        .map_err(|_| bad("Choose a valid transaction date."))?;
    let period = FinancialPeriod::try_from(form.period)
        .map_err(|_| bad("Choose a period from January to December."))?;
    let memo = form
        .memo
        .filter(|value| !value.trim().is_empty())
        .map(|value| Memo::try_new(value.trim().to_owned()))
        .transpose()
        .map_err(|_| bad("Memo must be at most 100 bytes."))?;
    let mut entries = Vec::new();
    for (index, row) in form.entries.into_iter().enumerate() {
        let journal_id = row
            .journal_id
            .parse()
            .map_err(|_| bad("Choose a journal for each entry."))?;
        let amount = amount(&row.amount).map_err(response_error)?;
        let entry_side =
            EntrySide::try_from(row.side).map_err(|_| bad("Choose Debit or Credit."))?;
        let entry_kind = match (row.account_id, row.activity_id, row.fund_id) {
            (Some(account), None, None) => EntryKind::Account {
                account_id: account.parse().map_err(|_| bad("Choose an account."))?,
            },
            (None, Some(activity), Some(fund)) => EntryKind::Activity {
                activity_id: activity.parse().map_err(|_| bad("Choose an activity."))?,
                fund_id: fund.parse().map_err(|_| bad("Choose a fund."))?,
            },
            _ => return Err(bad("Each entry needs an account, or an activity and fund.")),
        };
        entries.push(TransactionEntry {
            entry_id: index as i64,
            journal_id,
            amount,
            entry_side,
            entry_kind,
        });
    }
    let id = TransactionId::new();
    state
        .journal_service
        .create_transaction_on_date(
            org,
            id,
            TransactionEntries(entries),
            period,
            date,
            memo,
            Authority::Direct(Actor::User(user.id)),
            DefaultTimeProvider.get_time(),
        )
        .await
        .map_err(response_error)?;
    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({ "id": id.to_string() })),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn amounts_use_exact_positive_whole_cents() {
        assert_eq!(amount("100.01").unwrap(), 10001);
        assert_eq!(amount("0.1").unwrap(), 10);
        assert_eq!(amount("92233720368547758.07").unwrap(), i64::MAX as u64);
        for raw in ["0", "-1", "1e3", "1.001", "1.", "", "92233720368547758.08"] {
            assert!(amount(raw).is_err(), "{raw}");
        }
    }
}
