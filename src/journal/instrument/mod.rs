use crate::proto::DecodeError;
use crate::proto::journal::instrument::instrument::proto_instrument_kind::{
    CardInstrumentKind, CheckInstrumentKind, ElectronicInstrumentKind, ProtoInstrumentKindKind,
};
use crate::proto::journal::instrument::instrument::{ProtoInstrument, ProtoInstrumentKind};
use serde::{Deserialize, Serialize};

pub type InstrumentId = i64;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum InstrumentKind {
    Cash,
    Check { number: Option<String> },
    Card { reference: Option<String> },
    Electronic { reference: Option<String> },
}

impl From<InstrumentKind> for ProtoInstrumentKind {
    fn from(kind: InstrumentKind) -> Self {
        use ProtoInstrumentKindKind as K;

        let kind = match kind {
            InstrumentKind::Cash => K::Cash(()),
            InstrumentKind::Check { number } => K::Check(CheckInstrumentKind { number }),
            InstrumentKind::Card { reference } => K::Card(CardInstrumentKind { reference }),
            InstrumentKind::Electronic { reference } => {
                K::Electronic(ElectronicInstrumentKind { reference })
            }
        };

        ProtoInstrumentKind {
            proto_instrument_kind_kind: Some(kind),
        }
    }
}

impl TryFrom<ProtoInstrumentKind> for InstrumentKind {
    type Error = DecodeError;

    fn try_from(kind: ProtoInstrumentKind) -> Result<Self, Self::Error> {
        let kind = match kind
            .proto_instrument_kind_kind
            .ok_or(DecodeError::EnumRequired)?
        {
            ProtoInstrumentKindKind::Cash(_) => InstrumentKind::Cash,
            ProtoInstrumentKindKind::Check(c) => InstrumentKind::Check { number: c.number },
            ProtoInstrumentKindKind::Card(c) => InstrumentKind::Card {
                reference: c.reference,
            },
            ProtoInstrumentKindKind::Electronic(e) => InstrumentKind::Electronic {
                reference: e.reference,
            },
        };

        Ok(kind)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Instrument {
    pub id: InstrumentId,
    pub kind: InstrumentKind,
    pub amount: i64,
}

impl From<Instrument> for ProtoInstrument {
    fn from(instrument: Instrument) -> Self {
        ProtoInstrument {
            id: instrument.id,
            kind: instrument.kind.into(),
            amount: instrument.amount,
        }
    }
}

impl TryFrom<ProtoInstrument> for Instrument {
    type Error = DecodeError;
    fn try_from(instrument: ProtoInstrument) -> Result<Self, Self::Error> {
        Ok(Instrument {
            id: instrument.id,
            kind: instrument.kind.try_into()?,
            amount: instrument.amount,
        })
    }
}
