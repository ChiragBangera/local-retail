//! The database owns the original draft. Payment fields, review proposals and
//! single-use approvals belong to the unlocked session and the exact hold.
use super::*;
use retail_store::sales::{HeldKey, review::Grant};
use review::Request;

pub(super) struct Held {
    pub key: HeldKey,
    pub form: Form,
    original_total: SharedString,
    pub status: Status,
}

pub(super) enum Status {
    Draft,
    Waiting(Box<Request>),
    Approved(Box<Grant>),
    Declined,
    Expired,
}

impl Held {
    pub fn waiting(&self) -> Option<&Request> {
        match &self.status {
            Status::Waiting(r) => Some(r),
            _ => None,
        }
    }

    pub fn take_request(&mut self) -> Option<Request> {
        if self.waiting().is_some()
            && let Status::Waiting(r) = std::mem::replace(&mut self.status, Status::Draft)
        {
            return Some(*r);
        }
        None
    }

    fn total(&self) -> SharedString {
        match &self.status {
            Status::Approved(g) if !g.expired() => fmt::money_short(g.payable()),
            _ => self.original_total.clone(),
        }
    }

    fn badge(&self) -> (&'static str, &'static str) {
        match &self.status {
            Status::Draft => ("", ""),
            Status::Waiting(_) => ("Pending", "info"),
            Status::Approved(g) if !g.expired() => ("Approved", "success"),
            Status::Declined => ("Declined", "warning"),
            _ => ("Expired", "warning"),
        }
    }
}

pub(super) fn update(c: &Shared, st: &State) {
    let ui = c.ui();
    let b = ui.global::<Bill>();
    if !b.get_held_open() {
        return;
    }
    let rows = c.store.borrow().held_bills();
    let rows = match rows {
        Ok(rows) => rows,
        Err(e) => {
            b.set_held_open(false);
            return c.error(&e);
        }
    };
    let s = st.borrow();
    b.set_held(fmt::model(
        rows.into_iter()
            .map(|h| {
                let session = s.held.iter().find(|v| v.key.id == h.id);
                let (tag, kind) = session.map(Held::badge).unwrap_or_default();
                let title = match session {
                    Some(held) => format!("{} · {}", held.total(), h.label),
                    None => h.label,
                };
                let at = h.at.get(11..16).unwrap_or("");
                let lock = if h.at_lock { " · At lock" } else { "" };
                let by = if h.by.is_empty() {
                    String::new()
                } else {
                    format!("{} · ", h.by)
                };
                crate::ListRow {
                    id: h.id as i32,
                    title: title.into(),
                    sub: format!("{by}{at}{lock}").into(),
                    tag: tag.into(),
                    kind: kind.into(),
                    ..Default::default()
                }
            })
            .collect(),
    ));
}

// Only detach after the store has committed the hold.
fn stash(c: &Shared, st: &State, key: HeldKey) {
    let form = Form::read(c, st);
    let mut s = st.borrow_mut();
    let status = if let Some(request) = s.request.take() {
        Status::Waiting(Box::new(request))
    } else if let Some(g) = s.grant.take() {
        Status::Approved(Box::new(g))
    } else {
        Status::Draft
    };
    let original_total = c.ui().global::<Bill>().get_total();
    s.held.push(Held {
        key,
        form,
        original_total,
        status,
    });
}

pub(super) fn wire(ctx: &Shared, st: &State) {
    let ui = ctx.ui();
    let b = ui.global::<Bill>();
    let (c, s) = (ctx.clone(), st.clone());
    b.on_hold(move || {
        let Some(user) = c.user() else { return };
        if s.borrow().cart.is_empty() || s.borrow().editing.is_some() {
            return;
        }
        let result = c
            .store
            .borrow_mut()
            .hold_counter_bill(&user, &s.borrow().cart);
        match result {
            Ok(key) => {
                let pending = s.borrow().request.is_some();
                stash(&c, &s, key);
                reset(&c, &s);
                if pending {
                    review::publish_next(&c, &s);
                }
                c.toast("Bill held", "success");
            }
            Err(e) => c.error(&e),
        }
    });

    let (c, s) = (ctx.clone(), st.clone());
    b.on_open_held(move || {
        c.ui().global::<Bill>().set_held_open(true);
        update(&c, &s);
    });

    let (c, s) = (ctx.clone(), st.clone());
    b.on_cancel_request(move |id| {
        let request = s
            .borrow_mut()
            .held
            .iter_mut()
            .find(|h| h.key.id == i64::from(id))
            .and_then(Held::take_request);
        if let Some(r) = request {
            r.log(&c, "Cancelled");
            review::publish_next(&c, &s);
        }
    });

    let (c, s) = (ctx.clone(), st.clone());
    b.on_resume(move |id| {
        let Some(user) = c.user() else { return };
        let id = i64::from(id);
        if s.borrow().editing.is_some()
            || s.borrow()
                .held
                .iter()
                .any(|h| h.key.id == id && h.waiting().is_some())
        {
            return;
        }
        let result = c
            .store
            .borrow_mut()
            .switch_held_bill(&user, id, &s.borrow().cart);
        let (key, cart, swapped) = match result {
            Ok(parts) => parts,
            Err(e) => return c.error(&e),
        };
        let previous = {
            let mut state = s.borrow_mut();
            state
                .held
                .iter()
                .position(|h| h.key.id == id)
                .map(|i| state.held.remove(i))
        };
        if let Some(other) = swapped {
            stash(&c, &s, other);
            c.toast("Current bill held", "success");
        }
        reset_inputs(&c, &s);
        s.borrow_mut().cart = cart;
        if let Some(h) = previous.filter(|h| h.key == key) {
            h.form.restore(&c, &s);
            if let Status::Approved(g) = h.status
                && !g.expired()
            {
                let mut state = s.borrow_mut();
                state.cart = g.cart().clone();
                state.grant = Some(*g);
            }
        }
        let ui = c.ui();
        let b = ui.global::<Bill>();
        b.set_finished(false);
        b.set_held_open(false);
        refresh(&c, &s);
    });
}
