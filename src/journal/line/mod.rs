use crate::journal::activity::ActivityId;
use crate::journal::fund::FundId;
use crate::proto::DecodeError;
use crate::proto::DecodeError::FieldRequired;
use crate::proto::journal::line::line::ProtoLine;
use axum_test::expect_json::__private::serde_trampoline::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub amount: i64,
    pub fund: FundId,
    pub activity: ActivityId,
}

impl From<Line> for ProtoLine {
    fn from(line: Line) -> Self {
        ProtoLine {
            amount: line.amount,
            fund: Some(line.fund.into()),
            activity: Some(line.activity.into()),
        }
    }
}

impl TryFrom<ProtoLine> for Line {
    type Error = DecodeError;

    fn try_from(line: ProtoLine) -> Result<Self, Self::Error> {
        Ok(Line {
            amount: line.amount,
            fund: line.fund.try_into()?,
            activity: line.activity.try_into()?,
        })
    }
}

impl TryFrom<Option<ProtoLine>> for Line {
    type Error = DecodeError;
    fn try_from(line: Option<ProtoLine>) -> Result<Self, Self::Error> {
        line.ok_or(FieldRequired)?.try_into()
    }
}
