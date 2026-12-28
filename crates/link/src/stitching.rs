//! What the owner saves in Tailoring from the phone: measurements, and what is measured. Every
//! message carries what the phone was `shown`, so the PC refuses to put it over something
//! changed there since; and saying one twice, when its answer was lost, changes nothing.

use serde::{Deserialize, Serialize};

/// A point and its number: ("Length", "42½").
pub type Numbers = Vec<(String, String)>;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "c", rename_all = "snake_case")]
pub enum Change {
    /// A customer the shop has, by key, or a new one with a name and a mobile.
    Measure { customer: String, name: String, phone: String, garment: String, shown: Numbers, taken: Numbers },
    /// A garment on an order.
    MeasureJob { order: String, job: String, shown: Numbers, taken: Numbers },
    /// A garment's name and points, each with the name it had (empty for a new one); no key for
    /// a new garment.
    Garment { garment: String, was: String, points_were: Vec<String>, name: String, points: Vec<(String, String)> },
    RemoveGarment { garment: String, name: String },
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Saved {
    pub ok: bool,
    /// In a few words, when it is not.
    pub why: String,
    /// The customer, order or garment.
    pub key: String,
}
