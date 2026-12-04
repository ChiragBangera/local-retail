//! Taking off what was added by mistake (the user, 2026-11-24): a size and colour, or a whole
//! product, that nothing has used yet. Anything with stock, bills, vendor bills, counts, or
//! history stays (the books must still show where things came from); it is stopped instead.
//! "Used" is read from the database itself: any row of any table that points at it, apart
//! from its own barcodes, an empty stock line, and tags waiting to print, which go with it.

use rusqlite::{Connection, params};

use crate::posting::audit;
use crate::setup::{User, require_owner};
use crate::{Store, StoreResult, invalid};

/// The tables (other than `skip`) with rows pointing at row `id` of `target`.
pub(crate) fn pointing_at(conn: &Connection, target: &str, id: i64, skip: &[&str]) -> StoreResult<Vec<String>> {
    let tables: Vec<String> = {
        let mut st = conn.prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'")?;
        st.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?
    };
    let mut out = Vec::new();
    for t in tables {
        if skip.contains(&t.as_str()) {
            continue;
        }
        let cols: Vec<String> = {
            let mut st = conn.prepare("SELECT \"from\" FROM pragma_foreign_key_list(?1) WHERE \"table\" = ?2")?;
            st.query_map(params![t, target], |r| r.get(0))?.collect::<Result<_, _>>()?
        };
        for col in cols {
            let n: i64 = conn.query_row(&format!("SELECT COUNT(*) FROM \"{t}\" WHERE \"{col}\" = ?1"), [id], |r| r.get(0))?;
            if n > 0 {
                out.push(t.clone());
                break;
            }
        }
    }
    Ok(out)
}

/// Whether a size and colour has been used: stock, bills, vendor bills, counts, history.
pub(crate) fn size_used(conn: &Connection, variant_id: i64) -> StoreResult<bool> {
    let stock: (i64, i64) = conn
        .query_row("SELECT COALESCE(SUM(qty), 0), COALESCE(SUM(value), 0) FROM stock_balances WHERE variant_id = ?1", [variant_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    if stock != (0, 0) {
        return Ok(true);
    }
    Ok(!pointing_at(conn, "variants", variant_id, &["barcodes", "stock_balances", "tags_to_print"])?.is_empty())
}

/// Takes off one unused size and colour of `product_id`, inside a change.
pub(crate) fn remove_size_in(tx: &Connection, user: &User, product_id: i64, variant_id: i64) -> StoreResult<()> {
    let of: Option<i64> = rusqlite::OptionalExtension::optional(tx.query_row("SELECT product_id FROM variants WHERE id = ?1", [variant_id], |r| r.get(0)))?;
    if of != Some(product_id) {
        return invalid("That size is not on this product");
    }
    if size_used(tx, variant_id)? {
        return invalid("That size has stock, bills, or history, so it stays. Stop it on the product's page instead, or correct its stock to 0 first if the stock is wrong");
    }
    for table in ["barcodes", "stock_balances", "tags_to_print"] {
        tx.execute(&format!("DELETE FROM {table} WHERE variant_id = ?1"), [variant_id])?;
    }
    tx.execute("DELETE FROM variants WHERE id = ?1", [variant_id])?;
    audit(tx, Some(user.id), "variant.remove", "variant", Some(variant_id), "")
}

impl Store {
    /// Whether a size and colour can be taken off: nothing has used it.
    pub fn size_can_go(&self, variant_id: i64) -> StoreResult<bool> {
        Ok(!size_used(self.conn(), variant_id)?)
    }

    /// Whether a whole product can be deleted: none of its sizes, and nothing else, used it.
    pub fn product_can_go(&self, product_id: i64) -> StoreResult<bool> {
        let vids: Vec<i64> = {
            let mut st = self.conn().prepare("SELECT id FROM variants WHERE product_id = ?1")?;
            st.query_map([product_id], |r| r.get(0))?.collect::<Result<_, _>>()?
        };
        for v in vids {
            if size_used(self.conn(), v)? {
                return Ok(false);
            }
        }
        Ok(pointing_at(self.conn(), "products", product_id, &["variants"])?.is_empty())
    }

    /// Deletes a product added by mistake (owner only, in the activity log): only when nothing
    /// has used it. Returns its name.
    pub fn delete_product(&mut self, owner: &User, product_id: i64) -> StoreResult<String> {
        require_owner(owner)?;
        if !self.product_can_go(product_id)? {
            return invalid("This product has stock, bills, or history, so it stays. Stop selling it instead");
        }
        self.tx(|tx| {
            let name: String = tx.query_row("SELECT name FROM products WHERE id = ?1", [product_id], |r| r.get(0))?;
            let vids: Vec<i64> = {
                let mut st = tx.prepare("SELECT id FROM variants WHERE product_id = ?1")?;
                st.query_map([product_id], |r| r.get(0))?.collect::<Result<_, _>>()?
            };
            for v in vids {
                remove_size_in(tx, owner, product_id, v)?;
            }
            tx.execute("DELETE FROM products WHERE id = ?1", [product_id])?;
            audit(tx, Some(owner.id), "product.delete", "product", Some(product_id), &name)?;
            Ok(name)
        })
    }
}
