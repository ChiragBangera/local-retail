//! What the owner's phone asks the shop PC to look up: bills of any days, one bill's PDF to
//! send, and products. Each question is answered from the shop's data at that moment, a page
//! at a time; the phone keeps none of it.
//!
//! No customer's mobile number crosses here except the one on the bill being sent, when the
//! owner taps send ([`SharedBill::phone`]).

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
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "a", rename_all = "snake_case")]
pub enum Found {
    Bills(Bills),
    Share(SharedBill),
    Choices(Choices),
    Products(Products),
    Product(Product),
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
