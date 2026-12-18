use super::JewelImportError;
use super::accounting::{AccountKind, JournalKind, add_balance, cents, opening_batches};
use super::extract::{JewelData, JewelJournal, JewelOffering};
use crate::journal::JournalId;
use crate::journal::account::{AccountId, AccountType};
use crate::journal::activity::scope::ActivityScope;
use crate::journal::activity::{ActivityId, ActivityKind};
use crate::journal::cancellation::CancellationId;
use crate::journal::deposit::{Claim, DepositId, Source};
use crate::journal::error::JournalResult;
use crate::journal::event::JournalDomainEvent;
use crate::journal::fund::FundId;
use crate::journal::instrument::{Instrument, InstrumentKind};
use crate::journal::line::Line;
use crate::journal::party::PartyId;
use crate::journal::payment::PaymentId;
use crate::journal::r#return::{ReturnId, ReturnSource};
use crate::journal::transaction::entry::{EntryKind, EntrySide, TransactionEntries};
use crate::journal::transaction::memo::Memo;
use crate::journal::transaction::{FinancialPeriod, TransactionEntry, TransactionId};
use crate::name::Name;
use crate::time::{TimeProvider, Timestamp};
use chrono::Utc;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};

type Balances = BTreeMap<i64, i64>;

pub struct PreparedEvent {
    pub payload: JournalDomainEvent,
    pub timestamp: Timestamp,
}

#[derive(Clone, Default, Serialize)]
pub struct ImportReport {
    pub accounts: usize,
    pub parties: usize,
    pub transactions: usize,
    pub deposits: usize,
    pub payments: usize,
    pub returns: usize,
    pub cancellations: usize,
}

pub struct PreparedImport {
    pub events: Vec<PreparedEvent>,
    pub report: ImportReport,
}

struct ImportedFund {
    fund_id: FundId,
    activity_id: ActivityId,
}

struct ImportedInstrument {
    deposit_id: DepositId,
    bank: i64,
    party: PartyId,
    source_id: i64,
    instrument: Instrument,
    returned: bool,
}

struct ImportedPayment {
    id: PaymentId,
    balances: Balances,
    cancelled: bool,
}

struct Envelope {
    party: PartyId,
    funds: Balances,
    cash: i64,
    check: i64,
    reference: Option<String>,
}

struct EventBuilder {
    journal_id: JournalId,
    events: Vec<PreparedEvent>,
    accounts: HashMap<i64, AccountId>,
    funds: HashMap<i64, ImportedFund>,
    parties: HashMap<i64, PartyId>,
    instruments: Vec<ImportedInstrument>,
    returnable_funds: HashMap<(DepositId, i64), Balances>,
    payments: HashMap<(i64, i64, i64), Vec<ImportedPayment>>,
    bank_fee_party: Option<PartyId>,
}

fn subtract_balances(target: &mut Balances, subtraction: &Balances) -> JournalResult<()> {
    for (&account, &amount) in subtraction {
        let opposite = amount.checked_neg().ok_or_else(|| {
            JewelImportError::InvalidData("The total amount is too large to import".into())
        })?;
        add_balance(target, account, opposite)?;
    }
    target.retain(|_, amount| *amount != 0);
    Ok(())
}

fn sum(amounts: impl IntoIterator<Item = i64>) -> JournalResult<i64> {
    let total: i128 = amounts.into_iter().map(i128::from).sum();
    i64::try_from(total).map_err(|_| {
        JewelImportError::InvalidData("The total amount is too large to import".into()).into()
    })
}

impl EventBuilder {
    fn push(&mut self, payload: JournalDomainEvent, timestamp: Timestamp) {
        self.events.push(PreparedEvent { payload, timestamp });
    }

    fn lines(&self, funds: &Balances, sign: i64) -> JournalResult<Vec<Line>> {
        funds
            .iter()
            .map(|(&account, &amount)| {
                let fund = self
                    .funds
                    .get(&account)
                    .ok_or(JewelImportError::MissingAccount(account))?;
                Ok(Line {
                    amount: amount.checked_mul(sign).ok_or_else(|| {
                        JewelImportError::InvalidData(
                            "The total amount is too large to import".into(),
                        )
                    })?,
                    fund: fund.fund_id,
                    activity: fund.activity_id,
                })
            })
            .collect()
    }

    fn transaction(
        &mut self,
        balances: &Balances,
        memo: &str,
        timestamp: Timestamp,
        period: FinancialPeriod,
        scope: ActivityScope,
        detail: Option<(TransactionId, &[(PartyId, i64)])>,
    ) -> JournalResult<()> {
        let mut entries = Vec::new();
        let mut difference = 0_i128;
        for (&account, &amount) in balances {
            if amount == 0 {
                continue;
            }
            // The projection increases account and fund balances for credits.
            let (entry_kind, signed_amount) = if let Some(&account_id) = self.accounts.get(&account)
            {
                difference += i128::from(amount);
                (EntryKind::Account { account_id }, i128::from(amount))
            } else {
                let fund = self
                    .funds
                    .get(&account)
                    .ok_or(JewelImportError::MissingAccount(account))?;
                difference -= i128::from(amount);
                (
                    EntryKind::Activity {
                        activity_id: fund.activity_id,
                        fund_id: fund.fund_id,
                        scope,
                    },
                    i128::from(amount),
                )
            };
            entries.push(entry(entry_kind, signed_amount, entries.len()));
        }
        if difference != 0 {
            return Err(JewelImportError::InvalidData(format!(
                "Unbalanced Jewel transaction on {} ({memo}): bank and fund totals differ by {difference} cents",
                timestamp.format("%Y-%m-%d")
            )).into());
        }
        if entries.is_empty() {
            return Ok(());
        }

        let transaction_id = if let Some((transaction_id, parties)) = detail {
            for &(party_id, amount) in parties {
                if amount != 0 {
                    entries.push(entry(
                        EntryKind::Party { party_id },
                        i128::from(amount),
                        entries.len(),
                    ));
                }
            }
            transaction_id
        } else {
            TransactionId::new()
        };
        self.push(
            JournalDomainEvent::TransactionCreated {
                transaction_id,
                journal_id: self.journal_id,
                period,
                memo: Some(Memo::try_new(memo.to_owned())?),
                entries: TransactionEntries(entries),
            },
            timestamp,
        );
        Ok(())
    }

    fn journal_transaction(
        &mut self,
        journal: &JewelJournal,
        balances: &Balances,
        scope: ActivityScope,
        detail: Option<(TransactionId, &[(PartyId, i64)])>,
    ) -> JournalResult<()> {
        self.transaction(
            balances,
            &journal.memo,
            journal.date.get_time(),
            FinancialPeriod::from(journal.accounting_date),
            scope,
            detail,
        )
    }

    fn payment(
        &mut self,
        journal: &JewelJournal,
        balances: &Balances,
        payee: PartyId,
    ) -> JournalResult<PaymentId> {
        let bank = journal.z_single_account_id;
        let mut funds = balances.clone();
        let amount = funds.remove(&bank).unwrap_or_default();
        let lines = self.lines(&funds, -1)?;
        let payment_id = PaymentId::new();
        let transaction_id = TransactionId::new();
        self.push(
            JournalDomainEvent::PaymentCreated {
                payment_id,
                journal_id: self.journal_id,
                account_id: self.accounts[&bank],
                payee,
                instrument: Instrument {
                    id: 0,
                    amount: amount.checked_neg().ok_or_else(|| {
                        JewelImportError::InvalidData(
                            "The payment amount is too large to import".into(),
                        )
                    })?,
                    kind: InstrumentKind::Electronic { reference: None },
                },
                lines,
                date: journal.date.date_naive(),
                transaction_id,
                transaction_version: 0,
            },
            journal.date.get_time(),
        );
        self.journal_transaction(
            journal,
            balances,
            ActivityScope::External,
            Some((transaction_id, &[(payee, -amount)])),
        )?;
        Ok(payment_id)
    }

    fn vendor_journal(
        &mut self,
        journal: &JewelJournal,
        balances: &Balances,
        vendor: i64,
    ) -> JournalResult<bool> {
        let bank = journal.z_single_account_id;
        if !self.accounts.contains_key(&bank)
            || balances
                .keys()
                .any(|id| *id != bank && !self.funds.contains_key(id))
        {
            return Ok(false);
        }
        let Some(&amount) = balances.get(&bank) else {
            return Ok(false);
        };
        let payee = *self
            .parties
            .get(&vendor)
            .ok_or(JewelImportError::MissingVendor(vendor))?;
        let key = (vendor, bank, journal.sequence_number);
        if amount > 0 {
            let mut reverse = Balances::new();
            subtract_balances(&mut reverse, balances)?;
            if journal.sequence_number > 0
                && let Some(payments) = self.payments.get_mut(&key)
            {
                let mut matches = payments
                    .iter_mut()
                    .filter(|p| !p.cancelled && p.balances == reverse);
                if let Some(payment) = matches.next()
                    && matches.next().is_none()
                {
                    payment.cancelled = true;
                    let payment_id = payment.id;
                    reverse.remove(&bank);
                    let transaction_id = TransactionId::new();
                    self.push(
                        JournalDomainEvent::CancellationCreated {
                            cancellation_id: CancellationId::new(),
                            journal_id: self.journal_id,
                            date: journal.date.date_naive(),
                            payment_id,
                            lines: self.lines(&reverse, -1)?,
                            transaction_id,
                        },
                        journal.date.get_time(),
                    );
                    self.journal_transaction(
                        journal,
                        balances,
                        ActivityScope::External,
                        Some((transaction_id, &[(payee, -amount)])),
                    )?;
                    return Ok(true);
                }
            }
        }

        // Preserve a vendor credit as a signed payment when there is no identified cancellation.
        let id = self.payment(journal, balances, payee)?;
        if amount < 0 && journal.sequence_number > 0 {
            self.payments.entry(key).or_default().push(ImportedPayment {
                id,
                balances: balances.clone(),
                cancelled: false,
            });
        }
        Ok(true)
    }
}

fn entry(entry_kind: EntryKind, amount: i128, index: usize) -> TransactionEntry {
    TransactionEntry {
        entry_id: index as i64,
        amount: amount.unsigned_abs() as u64,
        entry_kind,
        entry_side: if amount < 0 {
            EntrySide::Debit
        } else {
            EntrySide::Credit
        },
    }
}

impl PreparedImport {
    pub fn new(data: JewelData, journal_id: JournalId) -> JournalResult<Self> {
        let mut builder = EventBuilder {
            journal_id,
            events: Vec::new(),
            accounts: HashMap::new(),
            funds: HashMap::new(),
            parties: HashMap::new(),
            instruments: Vec::new(),
            returnable_funds: HashMap::new(),
            payments: HashMap::new(),
            bank_fee_party: None,
        };
        let mut timestamp = Utc::now();
        for (&account, source) in &data.accounts {
            if !source.active {
                continue;
            }
            let account_kind = AccountKind::try_from(source.account_type)?;
            if (account_kind == AccountKind::Bank) != data.bank_accounts.contains(&account) {
                return Err(JewelImportError::InvalidData(format!(
                    "Jewel account {account} has inconsistent AccountType and Accounts_Bank information"
                )).into());
            }
            if account_kind == AccountKind::BeginningBalance {
                continue;
            }
            timestamp += std::time::Duration::from_millis(1);
            let name = Name::try_new(source.name.clone())?;
            if account_kind == AccountKind::Bank {
                let account_id = AccountId::new();
                builder.accounts.insert(account, account_id);
                builder.events.push(PreparedEvent {
                    payload: JournalDomainEvent::AccountCreated {
                        journal_id,
                        account_id,
                        account_type: AccountType::Asset,
                        name,
                    },
                    timestamp: timestamp.get_time(),
                });
            } else {
                let activity_id = ActivityId::new();
                let fund_id = FundId::new();
                builder.funds.insert(
                    account,
                    ImportedFund {
                        fund_id,
                        activity_id,
                    },
                );
                builder.events.push(PreparedEvent {
                    payload: JournalDomainEvent::ActivityCreated {
                        activity_id,
                        journal_id,
                        activity_name: name.clone(),
                        // Preserve existing activity metadata. Entry sides depend
                        // only on the bank/fund role and signed source amount.
                        activity_kind: if account_kind == AccountKind::ConferenceFund {
                            ActivityKind::Income
                        } else {
                            ActivityKind::Expense
                        },
                    },
                    timestamp: timestamp.get_time(),
                });
                timestamp += std::time::Duration::from_millis(1);
                builder.events.push(PreparedEvent {
                    payload: JournalDomainEvent::FundCreated {
                        fund_id,
                        journal_id,
                        fund_name: name,
                    },
                    timestamp: timestamp.get_time(),
                });
            }
        }
        for (&name_id, source) in &data.names {
            timestamp += std::time::Duration::from_millis(1);
            let party_id = PartyId::new();
            builder.parties.insert(name_id, party_id);
            if builder.bank_fee_party.is_none()
                && source.name.trim().eq_ignore_ascii_case("bank fee")
            {
                builder.bank_fee_party = Some(party_id);
            }
            builder.events.push(PreparedEvent {
                payload: JournalDomainEvent::PartyCreated {
                    party_id,
                    journal_id,
                    name: Name::try_new(source.name.clone())?,
                },
                timestamp: timestamp.get_time(),
            });
        }

        for (date, opening) in &opening_batches(&data)? {
            let period = FinancialPeriod::from(date.and_time(chrono::NaiveTime::MIN).and_utc());
            builder.transaction(
                &opening.balances,
                &format!(
                    "{date} opening balances (Jewel journals {}–{})",
                    opening.first_journal_id, opening.last_journal_id
                ),
                opening.timestamp,
                period,
                ActivityScope::Internal,
                None,
            )?;
        }

        let mut offering_journals = HashMap::new();
        for offering in data.offerings.values() {
            let journal = data.journals.get(&offering.deposit_journal_id).ok_or(
                JewelImportError::MissingJournalEntries(offering.deposit_journal_id),
            )?;
            if JournalKind::try_from(journal.journal_type_id)? != JournalKind::Deposit {
                return Err(JewelImportError::InvalidData(format!(
                    "Offering {} is linked to Jewel journal {}, which is not a deposit",
                    offering.offering_id, offering.deposit_journal_id,
                ))
                .into());
            }
            if offering_journals
                .insert(offering.deposit_journal_id, offering)
                .is_some()
            {
                return Err(JewelImportError::InvalidData(format!(
                    "Several offerings share deposit journal {}",
                    offering.deposit_journal_id,
                ))
                .into());
            }
        }

        let mut journals: Vec<_> = data.journals.values().collect();
        journals.sort_unstable_by_key(|journal| (journal.date, journal.journal_id));
        for journal in journals {
            let kind = JournalKind::try_from(journal.journal_type_id)?;
            if kind == JournalKind::OpeningBalances {
                continue;
            }
            let mut balances = Balances::new();
            for item in data
                .journal_entries
                .get(&journal.journal_id)
                .into_iter()
                .flatten()
            {
                add_balance(&mut balances, item.account_id, cents(item.amount)?)?;
            }
            balances.retain(|_, amount| *amount != 0);
            if let Some(vendor) = journal.vendor_id
                && builder.vendor_journal(journal, &balances, vendor)?
            {
                continue;
            }
            if let Some(offering) = offering_journals.get(&journal.journal_id)
                && builder.offering(&data, journal, offering, &balances)?
            {
                continue;
            }
            let scope = if kind == JournalKind::Transfer
                || balances.keys().all(|id| builder.funds.contains_key(id))
            {
                ActivityScope::Internal
            } else {
                ActivityScope::External
            };
            builder.journal_transaction(journal, &balances, scope, None)?;
        }

        let mut report = ImportReport {
            accounts: builder.accounts.len() + builder.funds.len(),
            ..ImportReport::default()
        };
        for event in &builder.events {
            match event.payload {
                JournalDomainEvent::PartyCreated { .. } => report.parties += 1,
                JournalDomainEvent::TransactionCreated { .. } => report.transactions += 1,
                JournalDomainEvent::DepositCreated { .. } => report.deposits += 1,
                JournalDomainEvent::PaymentCreated { .. } => report.payments += 1,
                JournalDomainEvent::ReturnCreated { .. } => report.returns += 1,
                JournalDomainEvent::CancellationCreated { .. } => report.cancellations += 1,
                _ => {}
            }
        }
        Ok(Self {
            events: builder.events,
            report,
        })
    }
}

impl EventBuilder {
    fn offering(
        &mut self,
        data: &JewelData,
        journal: &JewelJournal,
        offering: &JewelOffering,
        balances: &Balances,
    ) -> JournalResult<bool> {
        let bank = journal.z_single_account_id;
        if !self.accounts.contains_key(&bank) {
            return Ok(false);
        }
        let mut deposit = Vec::new();
        let mut deposit_balances = Balances::new();
        let mut returns = Vec::new();
        let mut selected = HashSet::new();
        let mut remaining_funds = HashMap::new();
        let mut remainder = balances.clone();

        for raw in data
            .envelopes
            .get(&offering.offering_id)
            .into_iter()
            .flatten()
        {
            let mut funds = Balances::new();
            for contribution in data
                .contributions
                .get(&raw.envelope_id)
                .into_iter()
                .flatten()
            {
                add_balance(
                    &mut funds,
                    contribution.account_id,
                    cents(contribution.amount)?,
                )?;
            }
            funds.retain(|_, amount| *amount != 0);
            let cash = cents(raw.cash_total)?;
            let check = cents(raw.check_total)?;
            if funds.is_empty() && cash == 0 && check == 0 {
                continue;
            }
            let Some(&party) = self.parties.get(&raw.name_id) else {
                return Ok(false);
            };
            let reference = raw
                .check_num
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let reversal_reference = reference.and_then(|s| {
                let (number, suffix) = s.rsplit_once(char::is_whitespace)?;
                suffix
                    .eq_ignore_ascii_case("reversal")
                    .then(|| number.trim_end())
            });
            let envelope = Envelope {
                party,
                funds,
                cash,
                check,
                reference: reference.map(str::to_owned),
            };
            let total = sum([cash, check])?;
            if !envelope.funds.keys().all(|id| self.funds.contains_key(id)) {
                return Ok(false);
            }
            if reversal_reference.is_some()
                || cash < 0
                || check < 0
                || offering.offering_source == 2
            {
                let reference = reversal_reference.or(reference);
                let mut reversed_funds = Balances::new();
                subtract_balances(&mut reversed_funds, &envelope.funds)?;
                let amount = total.checked_neg().ok_or_else(|| {
                    JewelImportError::InvalidData("The return amount is too large to import".into())
                })?;
                if amount <= 0
                    || (cash != 0 && check != 0)
                    || (!reversed_funds.is_empty()
                        && (sum(reversed_funds.values().copied())? != amount
                            || reversed_funds.values().any(|&amount| amount < 0)))
                {
                    return Ok(false);
                }
                let mut matches = self.instruments.iter().enumerate().filter(|(_, original)| {
                    if original.returned
                        || original.bank != bank
                        || original.party != party
                        || original.instrument.amount != amount
                    {
                        return false;
                    }
                    let instrument_matches = match &original.instrument.kind {
                        InstrumentKind::Cash => cash < 0 && reference.is_none(),
                        InstrumentKind::Check { number }
                        | InstrumentKind::Electronic { reference: number } => {
                            check < 0
                                && reference.is_none_or(|reference| {
                                    number.as_deref().is_some_and(|number| {
                                        number.eq_ignore_ascii_case(reference)
                                    })
                                })
                        }
                        InstrumentKind::Card { .. } => false,
                    };
                    let source = (original.deposit_id, original.source_id);
                    let funds: &Balances = remaining_funds
                        .get(&source)
                        .unwrap_or(&self.returnable_funds[&source]);
                    instrument_matches
                        && if reversed_funds.is_empty() {
                            funds.values().all(|&amount| amount > 0)
                                && funds.values().copied().map(i128::from).sum::<i128>()
                                    == i128::from(amount)
                        } else {
                            reversed_funds.iter().all(|(id, amount)| {
                                funds.get(id).is_some_and(|original| original >= amount)
                            })
                        }
                });
                let Some((index, original)) = matches.next() else {
                    return Ok(false);
                };
                if matches.next().is_some() || !selected.insert(index) {
                    return Ok(false);
                }
                let source = (original.deposit_id, original.source_id);
                let available = remaining_funds
                    .entry(source)
                    .or_insert_with(|| self.returnable_funds[&source].clone());
                if reversed_funds.is_empty() {
                    reversed_funds.clone_from(available);
                }
                subtract_balances(available, &reversed_funds)?;
                let mut posting = Balances::new();
                subtract_balances(&mut posting, &reversed_funds)?;
                posting.insert(bank, total);
                subtract_balances(&mut remainder, &posting)?;
                returns.push((index, posting));
            } else {
                if total <= 0 || sum(envelope.funds.values().copied())? != total {
                    return Ok(false);
                }
                for (&account, &amount) in &envelope.funds {
                    add_balance(&mut deposit_balances, account, amount)?;
                }
                add_balance(&mut deposit_balances, bank, total)?;
                deposit.push(envelope);
            }
        }
        subtract_balances(&mut remainder, &deposit_balances)?;

        // A separate fee is supported only after the original instruments account
        // for the reversals and the residual postings describe a bank withdrawal.
        if !remainder.is_empty()
            && (returns.is_empty()
                || remainder.get(&bank).is_none_or(|&amount| amount >= 0)
                || remainder.iter().any(|(id, &amount)| {
                    *id != bank && (amount >= 0 || !self.funds.contains_key(id))
                })
                || sum(remainder
                    .iter()
                    .filter_map(|(id, &amount)| (*id != bank).then_some(amount)))?
                    != remainder[&bank])
        {
            return Ok(false);
        }

        self.returnable_funds.extend(remaining_funds);
        if !deposit.is_empty() {
            self.deposit(journal, offering, deposit, &deposit_balances)?;
        }
        for (index, posting) in returns {
            let original = &mut self.instruments[index];
            original.returned = true;
            let ImportedInstrument {
                deposit_id,
                instrument,
                party,
                source_id,
                ..
            } = original;
            let (deposit_id, instrument, party, source_id) =
                (*deposit_id, instrument.clone(), *party, *source_id);
            let mut funds = posting.clone();
            funds.remove(&bank);
            let transaction_id = TransactionId::new();
            let amount = instrument.amount;
            self.push(
                JournalDomainEvent::ReturnCreated {
                    return_id: ReturnId::new(),
                    journal_id: self.journal_id,
                    deposit_id,
                    instrument,
                    sources: vec![ReturnSource::new(source_id, self.lines(&funds, -1)?)],
                    date: journal.date.date_naive(),
                    transaction_id,
                },
                journal.date.get_time(),
            );
            self.journal_transaction(
                journal,
                &posting,
                ActivityScope::External,
                Some((transaction_id, &[(party, amount)])),
            )?;
        }
        if !remainder.is_empty() {
            let payee = if let Some(party) = self.bank_fee_party {
                party
            } else {
                let party = PartyId::new();
                self.push(
                    JournalDomainEvent::PartyCreated {
                        party_id: party,
                        journal_id: self.journal_id,
                        name: Name::try_new("bank fee".to_owned())?,
                    },
                    journal.date.get_time(),
                );
                self.bank_fee_party = Some(party);
                party
            };
            self.payment(journal, &remainder, payee)?;
        }
        Ok(true)
    }

    fn deposit(
        &mut self,
        journal: &JewelJournal,
        offering: &JewelOffering,
        envelopes: Vec<Envelope>,
        balances: &Balances,
    ) -> JournalResult<()> {
        let bank = journal.z_single_account_id;
        let deposit_id = DepositId::new();
        let transaction_id = TransactionId::new();
        let mut instruments = Vec::new();
        let mut sources = Vec::new();
        let mut parties = Vec::new();
        let online = offering.offering_source == 5;
        let mut cash_envelopes = envelopes.iter().filter(|env| env.cash > 0 && !online);
        let single_cash = cash_envelopes.next().is_some() && cash_envelopes.next().is_none();
        let cash_total = if online {
            0
        } else {
            sum(envelopes.iter().map(|env| env.cash))?
        };
        if cash_total > 0 {
            instruments.push(Instrument {
                id: 0,
                kind: InstrumentKind::Cash,
                amount: cash_total,
            });
        }
        for (index, envelope) in envelopes.into_iter().enumerate() {
            let source_id = index as i64;
            let amount = sum([envelope.cash, envelope.check])?;
            let mut claims = Vec::new();
            if !online && envelope.cash > 0 {
                claims.push(Claim {
                    id: 0,
                    instrument: 0,
                    amount: envelope.cash,
                });
                if single_cash {
                    self.instruments.push(ImportedInstrument {
                        deposit_id,
                        bank,
                        party: envelope.party,
                        source_id,
                        instrument: instruments[0].clone(),
                        returned: false,
                    });
                }
            }
            let non_cash = if online { amount } else { envelope.check };
            if non_cash > 0 {
                let id = instruments.len() as i64;
                let kind = if online {
                    InstrumentKind::Electronic {
                        reference: envelope.reference,
                    }
                } else {
                    InstrumentKind::Check {
                        number: envelope.reference,
                    }
                };
                let instrument = Instrument {
                    id,
                    kind,
                    amount: non_cash,
                };
                claims.push(Claim {
                    id: claims.len() as i64,
                    instrument: id,
                    amount: non_cash,
                });
                self.instruments.push(ImportedInstrument {
                    deposit_id,
                    bank,
                    party: envelope.party,
                    source_id,
                    instrument: instrument.clone(),
                    returned: false,
                });
                instruments.push(instrument);
            }
            sources.push(Source {
                id: source_id,
                from: envelope.party,
                lines: self.lines(&envelope.funds, 1)?,
                claims,
            });
            if single_cash || non_cash > 0 {
                self.returnable_funds
                    .insert((deposit_id, source_id), envelope.funds);
            }
            parties.push((envelope.party, -amount));
        }
        let timestamp = journal.date.get_time();
        let journal_id = self.journal_id;
        for event in [
            JournalDomainEvent::DepositCreated {
                deposit_id,
                journal_id,
            },
            JournalDomainEvent::DepositInstrumentsAdded {
                deposit_id,
                journal_id,
                instruments,
            },
            JournalDomainEvent::DepositSourcesAdded {
                deposit_id,
                journal_id,
                sources,
            },
            JournalDomainEvent::DepositSubmitted {
                deposit_id,
                journal_id,
                transaction_id,
                account_id: self.accounts[&bank],
                date: journal.date.date_naive(),
                transaction_version: 0,
            },
        ] {
            self.push(event, timestamp);
        }
        self.journal_transaction(
            journal,
            balances,
            ActivityScope::External,
            Some((transaction_id, &parties)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::extract::{
        JewelAccount, JewelContribution, JewelCurrency, JewelEnvelope, JewelJournalItem, JewelName,
        StandardJewelStats,
    };
    use super::*;

    use crate::proto::journal::event::journal_event::ProtoJournalDomainEvent;
    use prost::Message;

    #[test]
    fn import_keeps_journal_postings_across_deposits_returns_and_vendor_payments() {
        let date = Utc::now();
        let mut data = JewelData {
            currency: JewelCurrency::USD,
            accounts: [(1, "Bank"), (2, "Giving"), (3, "Expenses")]
                .map(|(id, name)| {
                    (
                        id,
                        JewelAccount {
                            account_id: id,
                            account_type: if id == 1 { 1 } else { 3 },
                            name: name.into(),
                            parent_id: None,
                            tax_deductible: false,
                            local_income: false,
                            local_expense: false,
                            permanent: false,
                            active: true,
                        },
                    )
                })
                .into(),
            bank_accounts: HashSet::from([1]),
            names: [(
                1,
                JewelName {
                    name_id: 1,
                    name: "Donor and vendor".into(),
                    last_name: String::new(),
                    first_name: None,
                    address: None,
                    cell_phone: None,
                    home_phone: None,
                    work_phone: None,
                    email_address: None,
                    get_receipt: false,
                    donor: true,
                    active: true,
                },
            )]
            .into(),
            offerings: BTreeMap::new(),
            contributions: HashMap::new(),
            envelopes: HashMap::new(),
            journals: BTreeMap::new(),
            journal_entries: BTreeMap::new(),
            allocations: BTreeMap::new(),
            standard_stats: StandardJewelStats {
                monthly_budget_giving: Vec::new(),
                monthly_tithe: Vec::new(),
                monthly_top_expenses: Vec::new(),
                monthly_online_vs_offline_giving: Vec::new(),
                monthly_budget_allocations: Vec::new(),
            },
        };
        for (id, postings, vendor) in [
            (1, vec![(1, 100.0), (2, 100.0)], None),
            (2, vec![(1, -105.0), (2, -100.0), (3, -5.0)], None),
            (3, vec![(1, 20.0), (2, 20.0)], None),
            (4, vec![(1, -10.0), (3, -10.0)], Some(1)),
            (5, vec![(1, 10.0), (3, 10.0)], Some(1)),
        ] {
            data.journals.insert(
                id,
                JewelJournal {
                    journal_id: id,
                    accounting_date: date,
                    date,
                    journal_type_id: if vendor.is_some() { 4 } else { 2 },
                    sequence_number: 7,
                    vendor_id: vendor,
                    memo: id.to_string(),
                    z_single_account_id: 1,
                },
            );
            data.journal_entries.insert(
                id,
                postings
                    .into_iter()
                    .enumerate()
                    .map(|(index, (account_id, amount))| JewelJournalItem {
                        journal_item_id: index as i64,
                        journal_id: id,
                        account_id,
                        amount,
                    })
                    .collect(),
            );
        }
        for (id, total, number) in [
            (1, 100.0, "33"),
            (2, -100.0, "33 reversal"),
            (3, 19.0, "34"),
        ] {
            data.offerings.insert(
                id,
                JewelOffering {
                    offering_id: id,
                    date,
                    offering_total: total,
                    deposit_journal_id: id,
                    archive_id: 0,
                    offering_source: if id == 2 { 2 } else { 1 },
                },
            );
            data.envelopes.insert(
                id,
                vec![JewelEnvelope {
                    envelope_id: id,
                    offering_id: id,
                    name_id: 1,
                    cash_total: 0.0,
                    check_total: total,
                    check_num: Some(number.into()),
                    check_reversed: id == 1,
                }],
            );
            data.contributions.insert(
                id,
                vec![JewelContribution {
                    contribution_id: id,
                    envelope_id: id,
                    account_id: 2,
                    amount: total,
                }],
            );
        }

        let import = PreparedImport::new(data, JournalId::new()).expect("valid Jewel fixture");
        assert_eq!(import.report.transactions, 6);
        assert_eq!(import.report.deposits, 1);
        assert_eq!(import.report.returns, 1);
        assert_eq!(import.report.payments, 2);
        assert_eq!(import.report.cancellations, 1);
        assert_eq!(import.report.parties, 2);

        let mut bank_movements = BTreeMap::new();
        let mut fund_movements = BTreeMap::new();
        for event in import.events {
            let bytes = ProtoJournalDomainEvent::from(event.payload.clone()).encode_to_vec();
            let message = ProtoJournalDomainEvent::decode(bytes.as_slice())
                .expect("decode generated journal event");
            let decoded =
                JournalDomainEvent::try_from(message).expect("decode journal event fields");
            assert_eq!(decoded, event.payload);

            if let JournalDomainEvent::TransactionCreated {
                entries,
                memo: Some(memo),
                ..
            } = event.payload
            {
                for entry in entries.iter() {
                    let amount = i64::try_from(entry.amount).expect("fixture amount");
                    let projected = if entry.entry_side == EntrySide::Credit {
                        amount
                    } else {
                        -amount
                    };
                    let key = memo.as_ref().to_owned();
                    match entry.entry_kind {
                        EntryKind::Account { .. } => {
                            *bank_movements.entry(key).or_default() += projected
                        }
                        EntryKind::Activity { .. } => {
                            *fund_movements.entry(key).or_default() += projected
                        }
                        EntryKind::Party { .. } => {}
                    }
                }
            }
        }
        assert_eq!(
            bank_movements,
            BTreeMap::from([
                ("1".into(), 10000),
                ("2".into(), -10500),
                ("3".into(), 2000),
                ("4".into(), -1000),
                ("5".into(), 1000),
            ])
        );
        assert_eq!(bank_movements, fund_movements);
    }
}
