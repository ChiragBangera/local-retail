//! Double-entry accounting (PRD §16): chart of accounts preset and balanced journals.

use crate::money::Paise;

/// Fixed codes for system accounts the posting rules rely on.
pub mod acct {
    pub const CASH: &str = "1000";
    /// Stitching money taken in cash, kept apart from the shop drawer (Tailoring module §9).
    pub const TAILORING_CASH: &str = "1005";
    /// Tailoring's money that landed in the shop's UPI or bank (tailoring's book) ...
    pub const HELD_BY_SHOP: &str = "1006";
    pub const BANK: &str = "1010";
    pub const UPI_CLEARING: &str = "1020";
    pub const CARD_CLEARING: &str = "1030";
    /// Money from bills printed with a UPI QR until the cashier sees it arrive (UPI QR PRD §8).
    pub const UPI_WAITING: &str = "1040";
    pub const RECEIVABLES: &str = "1100";
    pub const INVENTORY: &str = "1200";
    pub const STOCK_HELD: &str = "1210";
    /// Deposits the shop has paid, such as the shop's rent deposit (opening balances).
    pub const DEPOSITS: &str = "1400";
    pub const INPUT_CGST: &str = "1300";
    pub const INPUT_SGST: &str = "1301";
    pub const INPUT_IGST: &str = "1302";
    pub const PAYABLES: &str = "2000";
    pub const WORKER_PAYABLES: &str = "2010";
    pub const OUTPUT_CGST: &str = "2100";
    pub const OUTPUT_SGST: &str = "2101";
    pub const OUTPUT_IGST: &str = "2102";
    pub const CUSTOMER_ADVANCES: &str = "2200";
    /// ... and the same money in the shop's book, owed to the tailoring business.
    pub const HELD_FOR_TAILORING: &str = "2210";
    /// Loans the shop owes (opening balances).
    pub const LOANS: &str = "2300";
    pub const OWNER_CAPITAL: &str = "3000";
    pub const OWNER_DRAWINGS: &str = "3100";
    pub const RETAINED_EARNINGS: &str = "3200";
    pub const OPENING_BALANCE: &str = "3900";
    pub const SALES: &str = "4000";
    pub const TAILORING_INCOME: &str = "4010";
    /// What vendors pay towards the shop's sales (Promotion PRD §9, vendor-funded sales).
    pub const VENDOR_SUPPORT: &str = "4020";
    pub const SALES_RETURNS: &str = "4100";
    pub const ROUND_OFF: &str = "4900";
    pub const COGS: &str = "5000";
    pub const STITCHING_COST: &str = "5100";
    pub const GIFTS_SAMPLES: &str = "5200";
    /// The 1% a composition shop pays each quarter (CMP-08), from its own pocket.
    pub const COMPOSITION_TAX: &str = "5300";
    pub const STOCK_ADJUSTMENT: &str = "5900";
    /// Difference between the counted cash and the books at end-of-day closing.
    pub const CASH_SHORT_OVER: &str = "5950";
    pub const RENT: &str = "6000";
    pub const SALARY: &str = "6010";
    pub const ELECTRICITY: &str = "6020";
    pub const TRANSPORT: &str = "6030";
    pub const PACKING: &str = "6040";
    pub const REPAIRS: &str = "6050";
    pub const MISC_EXPENSE: &str = "6090";
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountKind {
    Asset,
    Liability,
    Equity,
    Income,
    Expense,
}

impl AccountKind {
    pub fn as_str(self) -> &'static str {
        match self {
            AccountKind::Asset => "asset",
            AccountKind::Liability => "liability",
            AccountKind::Equity => "equity",
            AccountKind::Income => "income",
            AccountKind::Expense => "expense",
        }
    }

    pub fn parse(s: &str) -> Option<AccountKind> {
        Some(match s {
            "asset" => AccountKind::Asset,
            "liability" => AccountKind::Liability,
            "equity" => AccountKind::Equity,
            "income" => AccountKind::Income,
            "expense" => AccountKind::Expense,
            _ => return None,
        })
    }

    /// Whether a debit increases the account's normal balance.
    pub fn debit_normal(self) -> bool {
        matches!(self, AccountKind::Asset | AccountKind::Expense)
    }
}

pub struct AccountSeed {
    pub code: &'static str,
    pub name: &'static str,
    pub kind: AccountKind,
}

/// Retail-ready preset (PRD §16.2). All are core system accounts.
pub fn preset_accounts() -> Vec<AccountSeed> {
    use AccountKind::*;
    use acct::*;
    let a = |code, name, kind| AccountSeed { code, name, kind };
    vec![
        a(CASH, "Cash in shop", Asset),
        a(TAILORING_CASH, "Tailoring cash", Asset),
        a(HELD_BY_SHOP, "Tailoring money in the shop's account", Asset),
        a(BANK, "Bank account", Asset),
        a(UPI_CLEARING, "UPI received (not yet in bank)", Asset),
        a(CARD_CLEARING, "Card received (not yet in bank)", Asset),
        a(UPI_WAITING, "UPI waiting for confirmation", Asset),
        a(RECEIVABLES, "Customer dues", Asset),
        a(INVENTORY, "Stock value", Asset),
        a(STOCK_HELD, "Stock held (returns to check, damaged)", Asset),
        a(INPUT_CGST, "Input CGST", Asset),
        a(INPUT_SGST, "Input SGST", Asset),
        a(INPUT_IGST, "Input IGST", Asset),
        a(DEPOSITS, "Deposits paid", Asset),
        a(PAYABLES, "Vendor dues", Liability),
        a(WORKER_PAYABLES, "Tailor and cutter dues", Liability),
        a(OUTPUT_CGST, "Output CGST", Liability),
        a(OUTPUT_SGST, "Output SGST", Liability),
        a(OUTPUT_IGST, "Output IGST", Liability),
        a(CUSTOMER_ADVANCES, "Customer advances", Liability),
        a(HELD_FOR_TAILORING, "Money held for tailoring", Liability),
        a(LOANS, "Loans taken", Liability),
        a(OWNER_CAPITAL, "Owner capital", Equity),
        a(OWNER_DRAWINGS, "Owner drawings (own use)", Equity),
        a(RETAINED_EARNINGS, "Retained earnings", Equity),
        a(OPENING_BALANCE, "Opening balance adjustment", Equity),
        a(SALES, "Sales", Income),
        a(TAILORING_INCOME, "Tailoring income", Income),
        a(VENDOR_SUPPORT, "Vendor support for sales", Income),
        a(SALES_RETURNS, "Sales returns", Income),
        a(ROUND_OFF, "Round off", Income),
        a(COGS, "Cost of goods sold", Expense),
        a(STITCHING_COST, "Stitching and cutting charges", Expense),
        a(GIFTS_SAMPLES, "Gifts and samples", Expense),
        a(COMPOSITION_TAX, "GST paid under Composition", Expense),
        a(STOCK_ADJUSTMENT, "Stock loss and adjustments", Expense),
        a(CASH_SHORT_OVER, "Cash short or over", Expense),
        a(RENT, "Rent", Expense),
        a(SALARY, "Salary", Expense),
        a(ELECTRICITY, "Electricity", Expense),
        a(TRANSPORT, "Transport", Expense),
        a(PACKING, "Packing material", Expense),
        a(REPAIRS, "Repairs", Expense),
        a(MISC_EXPENSE, "Other expenses", Expense),
    ]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalLine {
    pub account: String,
    pub debit: Paise,
    pub credit: Paise,
    pub memo: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Journal {
    pub lines: Vec<JournalLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JournalError {
    #[error("The entry is empty")]
    Empty,
    #[error("Debits ({debit}) and credits ({credit}) do not match")]
    Unbalanced { debit: Paise, credit: Paise },
    #[error("A line has a negative amount")]
    Negative,
}

impl Journal {
    pub fn new() -> Journal {
        Journal::default()
    }

    /// Adds a debit; zero amounts are skipped and negative amounts become credits.
    pub fn debit(&mut self, account: &str, amount: Paise, memo: &str) -> &mut Self {
        self.push(account, amount, memo, true)
    }

    /// Adds a credit; zero amounts are skipped and negative amounts become debits.
    pub fn credit(&mut self, account: &str, amount: Paise, memo: &str) -> &mut Self {
        self.push(account, amount, memo, false)
    }

    fn push(&mut self, account: &str, amount: Paise, memo: &str, debit: bool) -> &mut Self {
        if amount.is_zero() {
            return self;
        }
        let as_debit = debit != amount.is_negative();
        let v = amount.abs();
        self.lines.push(JournalLine {
            account: account.to_string(),
            debit: if as_debit { v } else { Paise::ZERO },
            credit: if as_debit { Paise::ZERO } else { v },
            memo: memo.to_string(),
        });
        self
    }

    pub fn total_debit(&self) -> Paise {
        self.lines.iter().map(|l| l.debit).sum()
    }

    pub fn total_credit(&self) -> Paise {
        self.lines.iter().map(|l| l.credit).sum()
    }

    pub fn validate(&self) -> Result<(), JournalError> {
        if self.lines.is_empty() {
            return Err(JournalError::Empty);
        }
        if self.lines.iter().any(|l| l.debit.is_negative() || l.credit.is_negative()) {
            return Err(JournalError::Negative);
        }
        let (d, c) = (self.total_debit(), self.total_credit());
        if d != c {
            return Err(JournalError::Unbalanced { debit: d, credit: c });
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PaymentMode {
    Cash,
    Upi,
    Card,
    Bank,
}

impl PaymentMode {
    pub const ALL: [PaymentMode; 4] = [PaymentMode::Cash, PaymentMode::Upi, PaymentMode::Card, PaymentMode::Bank];

    pub fn account(self) -> &'static str {
        match self {
            PaymentMode::Cash => acct::CASH,
            PaymentMode::Upi => acct::UPI_CLEARING,
            PaymentMode::Card => acct::CARD_CLEARING,
            PaymentMode::Bank => acct::BANK,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            PaymentMode::Cash => "cash",
            PaymentMode::Upi => "upi",
            PaymentMode::Card => "card",
            PaymentMode::Bank => "bank",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PaymentMode::Cash => "Cash",
            PaymentMode::Upi => "UPI",
            PaymentMode::Card => "Card",
            PaymentMode::Bank => "Bank transfer",
        }
    }

    pub fn parse(s: &str) -> Option<PaymentMode> {
        PaymentMode::ALL.into_iter().find(|m| m.as_str() == s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_balances_and_flips_negative() {
        let mut j = Journal::new();
        j.debit(acct::CASH, Paise(1_000), "sale").credit(acct::SALES, Paise(1_020), "sale").credit(acct::ROUND_OFF, Paise(-20), "round");
        assert_eq!(j.validate(), Ok(()));
        assert_eq!(j.lines[2].debit, Paise(20));
        let mut bad = Journal::new();
        bad.debit(acct::CASH, Paise(1), "");
        assert!(matches!(bad.validate(), Err(JournalError::Unbalanced { .. })));
        assert_eq!(Journal::new().validate(), Err(JournalError::Empty));
    }

    #[test]
    fn preset_codes_unique() {
        let p = preset_accounts();
        let mut codes: Vec<_> = p.iter().map(|a| a.code).collect();
        codes.sort();
        codes.dedup();
        assert_eq!(codes.len(), p.len());
    }
}
