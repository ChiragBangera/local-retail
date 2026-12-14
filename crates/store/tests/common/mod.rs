//! Test helpers shared by the store's test files.
//!
//! Every product detail must be on the shop's lists (PRD §7.1). Tests about stock, sales, or
//! reports create products with whatever items, sizes, and colours they need, so this adds
//! those values to the lists as the owner would (Products → Lists), then creates the product
//! through the same command the screens use. The lists' own rules are tested in `details.rs`.

#![allow(dead_code)]

use retail_store::catalog::ProductInput;
use retail_store::details::Detail;
use retail_store::setup::User;
use retail_store::{Store, StoreResult};

pub trait Listed {
    /// Adds the product's values that are not on the lists yet, then creates it.
    fn create_product_listed(&mut self, owner: &User, p: &ProductInput) -> StoreResult<i64>;
}

impl Listed for Store {
    fn create_product_listed(&mut self, owner: &User, p: &ProductInput) -> StoreResult<i64> {
        let mut values: Vec<(Detail, String)> = vec![
            (Detail::Brand, p.brand.clone()),
            (Detail::Item, p.item.clone()),
            (Detail::Model(p.brand.clone()), p.model.clone()),
            (Detail::Section, p.department.clone()),
            (Detail::Category, p.category.clone()),
        ];
        for v in &p.variants {
            values.push((Detail::Size, v.size.clone()));
            values.push((Detail::Colour, v.color.clone()));
        }
        for (kind, value) in &p.attributes {
            if !self.detail_kinds()?.iter().any(|k| k.eq_ignore_ascii_case(kind.trim())) {
                self.add_detail_kind(owner, kind)?;
            }
            values.push((Detail::Other(kind.trim().to_string()), value.clone()));
        }
        for (detail, value) in values {
            if !value.trim().is_empty() && self.listed_value(detail.clone(), &value)?.is_none() {
                self.add_detail_value(owner, detail, &value)?;
            }
        }
        self.create_product(owner, p)
    }
}

pub trait SignInByPin {
    /// Signs in the person whose PIN this is. The app has the name picked first
    /// (`Store::sign_in`); a test that only knows the PIN tries each person.
    fn sign_in_pin(&self, pin: &str) -> StoreResult<User>;
}

impl SignInByPin for Store {
    fn sign_in_pin(&self, pin: &str) -> StoreResult<User> {
        for u in self.users()? {
            if let Ok(u) = self.sign_in(u.id, pin) {
                return Ok(u);
            }
        }
        Err(retail_store::StoreError::WrongPin)
    }
}
