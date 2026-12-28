//! What the owner's phone asks the shop PC to look up: bills of any days, one bill's PDF to
//! send, products, who owes, and stitching. Each question is answered from the shop's data at that moment, a page
//! at a time; the phone keeps none of it.
//!
//! A customer's mobile number crosses here only when the owner taps WhatsApp: the one on the
//! bill being sent ([`SharedBill::phone`]), or the one of the customer being reminded
//! ([`Reminder::phone`]). No list or page carries one.

use serde::{Deserialize, Serialize};

use crate::Ticket;

/// Which days' bills. The shop PC's clock says what today is, not the phone's.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Days {
    #[default]
    Today,
    /// Today and the six days before it.
    Week,
    /// Both `YYYY-MM-DD`, both included.
    Range { from: String, to: String },
    All,
}

/// What to look for among the products; an empty field is any.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Pick {
    pub brand: String,
    pub item: String,
    pub sub_item: String,
    pub search: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Facet {
    Brand,
    Item,
    SubItem,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "q", rename_all = "snake_case")]
pub enum Question {
    /// `older` continues after an earlier page. A search looks at every day.
    Bills { days: Days, search: String, older: Option<String> },
    /// The bill's PDF, to send to the customer.
    Share { key: String },
    Choices { by: Facet, pick: Pick },
    Products { pick: Pick, skip: u32 },
    Product { key: String },
    /// Everyone who owes, the longest unpaid first. This and the two below only when the PC
    /// said so in its welcome.
    Dues { skip: u32 },
    /// One customer who owes, and what for.
    Owes { key: String },
    /// The reminder to send them, asked for when the owner taps WhatsApp.
    Reminder { key: String },
    /// Stitching orders, from the first down to at least `down_to`. This and those below only
    /// when the PC said so in its welcome.
    Stitching { list: OrderList, search: String, down_to: u32 },
    Order { key: String },
    /// Customers to measure; with nothing typed, the latest at the tailoring counter.
    People { search: String },
    /// What is stitched and measured, with this customer's last numbers (none for no customer).
    Garments { customer: String },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "a", rename_all = "snake_case")]
pub enum Found {
    Bills(Bills),
    Share(SharedBill),
    Choices(Choices),
    Products(Products),
    Product(Product),
    Dues(Dues),
    Owes(Owes),
    Reminder(Reminder),
    Stitching(Stitching),
    Order(OrderSheet),
    People(People),
    Garments(Garments),
    /// It is not there any more.
    Nothing,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Bills {
    /// Bills on hold now, on the first page of today only.
    pub held: Vec<Ticket>,
    pub bills: Vec<BillRow>,
    /// Of all the days asked, not of this page: the bills that are still sales, and their
    /// money less what came back.
    pub count: i64,
    pub total: String,
    pub older: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct BillRow {
    pub key: String,
    pub number: String,
    /// "Today", "Yesterday" or "Sat 20 Dec 2026", for the heading above its bills.
    pub day: String,
    pub time: String,
    pub customer: String,
    pub items: String,
    pub paid: String,
    /// "Cancelled", "Part returned"; empty for most bills.
    pub tag: String,
    pub due: bool,
    pub cancelled: bool,
    pub total: String,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SharedBill {
    pub file: String,
    /// A line to go with the PDF.
    pub words: String,
    /// The customer's mobile with the country code, digits only; empty when the bill has none.
    pub phone: String,
    #[serde(with = "text")]
    pub pdf: Vec<u8>,
}

impl std::fmt::Debug for SharedBill {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SharedBill({} bytes)", self.pdf.len())
    }
}

/// The PDF as base 64, a third larger than its bytes; a list of numbers would be four times.
mod text {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        STANDARD.decode(String::deserialize(d)?).map_err(D::Error::custom)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Choices {
    /// The shop's own words for the three lists: "Brand", "Item", "Sub-item".
    pub names: [String; 3],
    /// A name and how many products it has.
    pub choices: Vec<(String, i64)>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Products {
    pub products: Vec<ProductRow>,
    /// All that match, not only this page.
    pub count: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProductRow {
    pub key: String,
    pub brand: String,
    /// The product without its brand: "Formal Shirt 8820".
    pub name: String,
    pub stock: String,
    pub price: String,
    pub none_left: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Product {
    pub row: ProductRow,
    pub sizes: Vec<SizeRow>,
    /// The shop's own details: ("Fabric", "Cotton").
    pub details: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SizeRow {
    pub size: String,
    pub colour: String,
    pub stock: String,
    pub price: String,
    pub none_left: bool,
    /// Pieces still at an older price.
    pub older: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Dues {
    /// Of everyone who owes, not of this page.
    pub total: String,
    pub count: i64,
    pub rows: Vec<DueRow>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DueRow {
    pub key: String,
    pub name: String,
    pub amount: String,
    /// How long the oldest of it has waited: "Today", "45 days".
    pub since: String,
    /// The day they were last reminded of it, "Today" or "12 Dec"; empty when never.
    pub reminded: String,
    /// Long enough for a reminder, by the shop's own setting.
    pub late: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Owes {
    pub row: DueRow,
    /// Oldest first; what is left on them adds up to the row's amount.
    pub bills: Vec<DueBill>,
    pub can_message: bool,
    /// Why not, in two or three words, when it cannot.
    pub why_not: String,
    pub reminded_today: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DueBill {
    /// The bill, as its row in Bills has it; empty for old dues, which have no bill to open.
    pub key: String,
    pub title: String,
    pub day: String,
    pub left: String,
    /// The whole bill, when part of it is paid; empty otherwise.
    pub total: String,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Reminder {
    /// The customer's mobile with the country code, digits only.
    pub phone: String,
    pub words: String,
}

impl std::fmt::Debug for Reminder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Reminder(redacted)")
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OrderList {
    #[default]
    ToStitch,
    Ready,
    MoneyLeft,
    All,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Stitching {
    /// How many wait in each list, whichever is asked for.
    pub to_stitch: i64,
    pub ready: i64,
    pub money_left: i64,
    /// All in the list asked for, not only the rows here.
    pub count: i64,
    pub rows: Vec<OrderRow>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrderRow {
    pub key: String,
    pub number: String,
    pub customer: String,
    /// "2 × Pant, Shirt".
    pub garments: String,
    /// "To stitch", "Ready", "Handed over", "Cancelled".
    pub state: String,
    /// "Today", "Late · 12 Dec", "Ready", or the day it was handed over.
    pub day: String,
    /// "late", "soon", "good", or empty.
    pub tone: String,
    /// "₹500", "Paid", "No charge".
    pub left: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrderSheet {
    pub row: OrderRow,
    pub jobs: Vec<OrderJob>,
    pub dates: Vec<(String, String)>,
    /// The total, each payment, and what is left.
    pub money: Vec<(String, String)>,
    pub notes: String,
    /// What to ask [`Question::Share`] for; empty while there is no stitching bill.
    pub bill: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrderJob {
    pub key: String,
    pub title: String,
    pub garment: String,
    pub detail: String,
    pub measured: Vec<(String, String)>,
    /// The boxes to correct it in.
    pub points: Vec<String>,
    pub can_measure: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct People {
    pub people: Vec<Person>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Person {
    pub key: String,
    pub name: String,
    /// The last four digits of their mobile, to tell two of one name apart.
    pub ending: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Garments {
    pub garments: Vec<Garment>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Garment {
    pub key: String,
    pub name: String,
    pub points: Vec<String>,
    /// The customer's last numbers as they are kept, and the day.
    pub last: Vec<(String, String)>,
    pub last_day: String,
}
