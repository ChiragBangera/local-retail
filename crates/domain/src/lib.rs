//! Pure business rules for the shop: no database, no UI, no I/O.
//!
//! Everything that decides money, tax, stock cost, or accounting lives here so it can be
//! tested exhaustively and reused by every screen (PRD §21.2).

pub mod accounting;
pub mod casing;
pub mod costing;
pub mod gst;
pub mod labels;
pub mod money;
pub mod numbering;
pub mod pricing;
pub mod purchase;
pub mod qty;
pub mod sale;
pub mod tags;
pub mod upi;

pub use money::Paise;
pub use qty::Qty;
