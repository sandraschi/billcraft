#![deny(clippy::unwrap_used)]
#![deny(clippy::expect_used)]
#![deny(clippy::panic)]

pub use billcraft_store::*;
mod peppol;
use chrono::Local;
use craft_biz::bus::{Bus, Event};
use craft_biz::BizError;
pub use peppol::{PeppolOutcome, PeppolTransport, SigningMaterial};
use serde::{Deserialize, Serialize};
use serde_json::json;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum BillCoreError {
    #[error("Store error: {0}")]
    Store(#[from] BillStoreError),
    #[error("Bus error: {0}")]
    Bus(#[from] BizError),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Validation error: {0}")]
    Validation(String),
}

pub struct BillService {
    store: BillStore,
    bus: Option<Bus>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct DrainSummary {
    pub processed: usize,
    pub created_invoices: Vec<String>,
}

impl BillService {
    pub fn new(store: BillStore, bus: Option<Bus>) -> Self {
        Self { store, bus }
    }

    pub fn store(&self) -> &BillStore {
        &self.store
    }

    pub fn bus(&self) -> Option<&Bus> {
        self.bus.as_ref()
    }

    /// Issue a draft with the next `RE` number (see [`BillStore::issue_invoice`]).
    pub fn issue_invoice(&self, id: &str) -> Result<Invoice, BillCoreError> {
        self.issue_invoice_with(id, &IssueOptions::default())
    }

    pub fn issue_invoice_with(
        &self,
        id: &str,
        opts: &IssueOptions,
    ) -> Result<Invoice, BillCoreError> {
        let updated = self.store.issue_invoice(id, opts)?;

        if let Some(bus) = &self.bus {
            let payload = json!({
                "invoice_id": updated.id,
                "invoice_number": updated.number,
                "customer_id": updated.customer_id,
                "customer_name": updated.customer_name,
                "gross_cents": updated.gross_cents,
                "due_date": updated.due_date.to_string(),
            });
            let _ = bus.emit("billcraft", "gaincraft", "invoice.issued", payload);
        }

        Ok(updated)
    }

    /// Cancel an issued invoice with a Storno (or a draft outright). Returns
    /// the Storno, or the canceled draft.
    pub fn cancel_invoice(
        &self,
        id: &str,
        reason: &str,
        actor: &str,
    ) -> Result<Invoice, BillCoreError> {
        Ok(self.store.cancel_invoice(id, reason, actor, None)?)
    }

    pub fn mark_paid(&self, id: &str) -> Result<Invoice, BillCoreError> {
        self.store.update_status(id, InvoiceStatus::Paid)?;
        let updated = self.store.get_invoice(id)?;

        if let Some(bus) = &self.bus {
            let payload = json!({
                "invoice_id": updated.id,
                "customer_id": updated.customer_id,
                "gross_cents": updated.gross_cents,
            });
            let _ = bus.emit("billcraft", "gaincraft", "invoice.paid", payload);
        }

        Ok(updated)
    }

    /// Retention state of one invoice: retain-until date, hold flag, lock.
    pub fn retention_status(&self, id: &str) -> Result<BillRetentionStatus, BillCoreError> {
        Ok(self.store.retention_status(id)?)
    }

    pub fn set_legal_hold(
        &self,
        id: &str,
        actor: &str,
        reason: &str,
    ) -> Result<BillRetentionStatus, BillCoreError> {
        Ok(self.store.set_legal_hold(id, actor, reason)?)
    }

    pub fn release_legal_hold(
        &self,
        id: &str,
        actor: &str,
        reason: &str,
    ) -> Result<BillRetentionStatus, BillCoreError> {
        Ok(self.store.release_legal_hold(id, actor, reason)?)
    }

    pub fn retention_profile(&self) -> Result<String, BillCoreError> {
        Ok(self.store.company_country()?.as_str().to_string())
    }

    pub fn set_retention_profile(&self, code: &str) -> Result<String, BillCoreError> {
        Ok(self.store.set_company_country(code)?.as_str().to_string())
    }

    pub fn flag_overdue(&self, id: &str) -> Result<Invoice, BillCoreError> {
        self.store.update_status(id, InvoiceStatus::Overdue)?;
        let updated = self.store.get_invoice(id)?;

        if let Some(bus) = &self.bus {
            // Emits to gaincraft (penalty) and taskcraft (dunning)
            let payload = json!({
                "invoice_id": updated.id,
                "customer_id": updated.customer_id,
                "customer_name": updated.customer_name,
                "account": updated.customer_id,
                "gross_cents": updated.gross_cents,
                "days_overdue": 14,
                "penalty": -25,
            });
            let _ = bus.emit("billcraft", "gaincraft", "invoice.overdue", payload.clone());
            let _ = bus.emit("billcraft", "taskcraft", "invoice.overdue", payload);
        }

        Ok(updated)
    }

    /// Prepares the Peppol package and sends it when the access-point env is set.
    /// A missing certificate, key, or SMP URL leaves the row at `prepared`.
    pub fn peppol_send(&self, invoice_id: &str) -> Result<PeppolOutcome, BillCoreError> {
        peppol::send_live(&self.store, invoice_id)
    }

    pub fn peppol_send_with<T: PeppolTransport>(
        &self,
        invoice_id: &str,
        transport: &T,
        material: &SigningMaterial,
    ) -> Result<PeppolOutcome, BillCoreError> {
        peppol::send_with(&self.store, invoice_id, transport, material)
    }

    /// Drains the BillCraft inbox.
    ///
    /// - `contract.signed`, `timesheet.approved`: draft invoices at the event's
    ///   `vat_pct` or `reverse_charge`; without either, 20 % and a note to
    ///   check the rate. Never issued automatically. A `timesheet_id` makes a
    ///   repeated timesheet a no-op; an issued day invoice rolls over to `-2`.
    /// - `quote.accepted` (DealCraft): one draft invoice per quote revision with
    ///   the quote's lines, VAT rates and discount; EUR only.
    /// - `order.paid`, `ticket.issued`, `amazon.invoice_requested` (ShopCraft
    ///   channels): one invoice per order, issued and marked paid when the
    ///   event carries the VAT and the § 11 checks pass, else left a draft.
    /// - `b2b.invoice_due`: the same, issued with 30 days to pay.
    /// - `ticket.refunded`: cancels the ticket's invoice (a Storno once issued)
    ///   and asks TaskCraft for a task to book the refund (no amount in the event).
    /// - `rental.booked`, `ticket.checked_in`, `sub.mandate_created`,
    ///   `b2b.order_submitted`: acknowledged, nothing to bill yet.
    /// - anything else: rejected with a reason, so the sender can see it.
    ///
    /// Money fields are required. A missing amount is rejected, not replaced
    /// with a default rate or contract value. Re-delivered shop events find
    /// their invoice and change nothing.
    pub fn drain_inbox(&self) -> Result<DrainSummary, BillCoreError> {
        let mut created = Vec::new();
        let Some(bus) = &self.bus else {
            return Ok(DrainSummary {
                processed: 0,
                created_invoices: created,
            });
        };

        let events = bus.pending("billcraft")?;
        let processed = events.len();

        for ev in events {
            let outcome = match ev.kind.as_str() {
                "contract.signed" => self.apply_contract_signed(&ev.payload),
                "quote.accepted" => self.apply_quote_accepted(&ev.payload),
                "timesheet.approved" => self.apply_timesheet_approved(&ev.payload),
                "order.paid" | "ticket.issued" | "amazon.invoice_requested" => {
                    self.apply_shop_sale(&ev, true)
                }
                "b2b.invoice_due" => self.apply_shop_sale(&ev, false),
                "ticket.refunded" => self.apply_shop_refund(&ev),
                "rental.booked"
                | "ticket.checked_in"
                | "sub.mandate_created"
                | "b2b.order_submitted" => Ok(None),
                other => Err(BillCoreError::Validation(format!(
                    "billcraft does not handle event kind {other}"
                ))),
            };
            match outcome {
                Ok(Some(id)) => {
                    created.push(id);
                    bus.ack("billcraft", &ev.id)?;
                }
                Ok(None) => bus.ack("billcraft", &ev.id)?,
                Err(error) => bus.reject("billcraft", &ev.id, &error.to_string())?,
            }
        }

        Ok(DrainSummary {
            processed,
            created_invoices: created,
        })
    }

    fn apply_contract_signed(
        &self,
        payload: &serde_json::Value,
    ) -> Result<Option<String>, BillCoreError> {
        let contract_id = required_str(payload, "contract_id")?;
        let customer = required_str(payload, "customer")?;
        let value_cents = required_positive_cents(payload, "value_cents")?;
        let (tax_rate, tax_note, vat_known) = event_vat("contract.signed", payload)?;
        let inv_id = format!("INV-{contract_id}");
        if self.store.get_invoice(&inv_id).is_ok() {
            return Ok(None);
        }

        let slug = customer.to_lowercase().replace(' ', "-");
        let email = optional_str(payload, "customer_email")
            .map(str::to_string)
            .unwrap_or_else(|| format!("billing@{slug}.example.invalid"));
        let today = Local::now().date_naive();
        let due = today + chrono::Days::new(14);
        self.store.create_invoice(
            &inv_id,
            &slug,
            customer,
            &email,
            None,
            None,
            None,
            today,
            due,
            Some(&format!("Generated from signed contract {contract_id}")),
        )?;
        self.flag_event_vat(&inv_id, tax_note, vat_known)?;
        self.store.add_item(
            &inv_id,
            "Contract Deliverable Milestone",
            1.0,
            value_cents,
            tax_rate,
        )?;
        Ok(Some(inv_id))
    }

    /// `quote.accepted` from dealcraft: one draft invoice per quote revision
    /// (`INV-<number>-r<rev>`) with the quote's lines and, per VAT rate, a
    /// negative discount line, so the totals match the quote.
    fn apply_quote_accepted(
        &self,
        payload: &serde_json::Value,
    ) -> Result<Option<String>, BillCoreError> {
        let number = required_str(payload, "quote_number")?;
        let rev = payload
            .get("revision")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(1);
        let customer = required_str(payload, "customer")?;
        let currency = optional_str(payload, "currency").unwrap_or("EUR");
        if currency != "EUR" {
            return Err(BillCoreError::Validation(format!(
                "quote {number} is in {currency}; billcraft invoices in EUR only"
            )));
        }
        let lines = payload
            .get("lines")
            .and_then(serde_json::Value::as_array)
            .filter(|l| !l.is_empty())
            .ok_or_else(|| BillCoreError::Validation("lines are required".into()))?;
        let discount_bp = payload
            .get("discount_bp")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0);
        if !(0..=10_000).contains(&discount_bp) {
            return Err(BillCoreError::Validation(
                "discount_bp must be 0-10000".into(),
            ));
        }
        let mut parsed = Vec::new();
        for l in lines {
            let int = |k: &str| {
                l.get(k)
                    .and_then(serde_json::Value::as_i64)
                    .ok_or_else(|| BillCoreError::Validation(format!("line {k} is required")))
            };
            let desc = required_str(l, "description")?;
            let (qty, unit, vat) = (int("qty_milli")?, int("unit_cents")?, int("vat_pct")?);
            if qty <= 0 || unit < 0 || ![0, 10, 13, 20].contains(&vat) {
                return Err(BillCoreError::Validation(format!(
                    "line {desc:?}: bad quantity, price or VAT"
                )));
            }
            parsed.push((desc.to_string(), qty, unit, vat));
        }
        let inv_id = format!("INV-{number}-r{rev}");
        if self.store.get_invoice(&inv_id).is_ok() {
            return Ok(None);
        }
        let slug = customer.to_lowercase().replace(' ', "-");
        let email = optional_str(payload, "customer_email")
            .map(str::to_string)
            .unwrap_or_else(|| format!("billing@{slug}.example.invalid"));
        let today = Local::now().date_naive();
        let due = today + chrono::Days::new(14);
        self.store.create_invoice(
            &inv_id,
            &slug,
            customer,
            &email,
            None,
            None,
            None,
            today,
            due,
            Some(&format!(
                "Generated from accepted quote {number} rev {rev} (dealcraft)"
            )),
        )?;
        // Half-up like dealcraft: per line net, then discount per VAT rate.
        let half_up = |n: i128, d: i128| ((n * 2 + d) / (2 * d)) as i64;
        let mut net_by_rate: std::collections::BTreeMap<i64, i64> = Default::default();
        for (desc, qty, unit, vat) in &parsed {
            self.store.add_item(
                &inv_id,
                desc,
                *qty as f64 / 1000.0,
                *unit,
                *vat as f64 / 100.0,
            )?;
            *net_by_rate.entry(*vat).or_default() +=
                half_up(i128::from(*qty) * i128::from(*unit), 1000);
        }
        if discount_bp > 0 {
            for (vat, net) in net_by_rate {
                let disc = half_up(i128::from(net) * i128::from(discount_bp), 10_000);
                if disc > 0 {
                    self.store.add_item(
                        &inv_id,
                        &format!(
                            "Rabatt {},{:02} % (USt {vat} %)",
                            discount_bp / 100,
                            discount_bp % 100
                        ),
                        1.0,
                        -disc,
                        vat as f64 / 100.0,
                    )?;
                }
            }
        }
        Ok(Some(inv_id))
    }

    fn apply_timesheet_approved(
        &self,
        payload: &serde_json::Value,
    ) -> Result<Option<String>, BillCoreError> {
        let project = required_str(payload, "project")?;
        let hours = payload
            .get("hours")
            .and_then(serde_json::Value::as_f64)
            .filter(|hours| *hours > 0.0)
            .ok_or_else(|| BillCoreError::Validation("hours must be a positive number".into()))?;
        let rate_cents = required_positive_cents(payload, "rate_cents")?;
        let (tax_rate, tax_note, vat_known) = event_vat("timesheet.approved", payload)?;
        // With a timesheet id the line names it, so a timesheet sent twice is
        // billed once. Without one a repeated event adds its hours again.
        let line = match optional_str(payload, "timesheet_id") {
            Some(ts) => format!("Billable Development ({project}, timesheet {ts})"),
            None => format!("Billable Development ({project})"),
        };
        let dedupe = optional_str(payload, "timesheet_id").is_some();
        // Approvals of one project on one day share a draft. Once that draft
        // is issued it is locked, so later approvals go to the next free id
        // (`-2`, `-3`, ...) instead of failing.
        let base = format!("INV-TS-{project}-{}", Local::now().format("%Y%m%d"));
        let mut inv_id = base.clone();
        for n in 1u32.. {
            if n > 1 {
                inv_id = format!("{base}-{n}");
            }
            let Ok(inv) = self.store.get_invoice(&inv_id) else {
                let today = Local::now().date_naive();
                let due = today + chrono::Days::new(30);
                self.store.create_invoice(
                    &inv_id,
                    project,
                    project,
                    &format!("accounts@{}.example.invalid", project.to_lowercase()),
                    None,
                    None,
                    None,
                    today,
                    due,
                    Some(&format!("T&M billable hours for project {project}")),
                )?;
                break;
            };
            if dedupe
                && self
                    .store
                    .get_items(&inv_id)?
                    .iter()
                    .any(|it| it.description == line)
            {
                return Ok(None);
            }
            if inv.status == InvoiceStatus::Draft {
                break;
            }
        }
        self.flag_event_vat(&inv_id, tax_note, vat_known)?;
        self.store
            .add_item(&inv_id, &line, hours, rate_cents, tax_rate)?;
        Ok(Some(inv_id))
    }

    /// Records on a contract or timesheet draft what [`event_vat`] found: the
    /// reverse-charge note, or a note to check the 20 % that was assumed.
    fn flag_event_vat(
        &self,
        inv_id: &str,
        tax_note: Option<TaxNote>,
        vat_known: bool,
    ) -> Result<(), BillCoreError> {
        if let Some(note) = tax_note {
            self.store.set_draft_details(
                inv_id,
                &DraftDetails {
                    tax_note: Some(Some(note)),
                    ..Default::default()
                },
            )?;
        }
        if !vat_known {
            self.store.append_draft_note(inv_id, VAT_ASSUMED_NOTE)?;
        }
        Ok(())
    }

    /// One invoice for a shop order. When the event says which VAT applies
    /// and the invoice passes the § 11 checks, it is issued (and, for orders
    /// paid at checkout, marked paid). Otherwise it stays a draft with a note
    /// saying what to check: no VAT rate is assumed on an issued invoice.
    fn apply_shop_sale(&self, ev: &Event, paid: bool) -> Result<Option<String>, BillCoreError> {
        let p = &ev.payload;
        let (gross_cents, tax_rate, vat_known) = shop_gross_and_rate(&ev.kind, p)?;
        let reverse_charge =
            p.get("reverse_charge").and_then(serde_json::Value::as_bool) == Some(true);
        let reference = shop_reference(ev);
        let inv_id = shop_invoice_id(&ev.source, &reference);
        if self.store.get_invoice(&inv_id).is_ok() {
            return Ok(None);
        }
        let label = shop_label(&ev.source);
        let (customer_id, customer_name, business) = match optional_str(p, "account_code") {
            Some(account) => (account.to_string(), account.to_string(), true),
            None => (
                format!("shop-{}", ev.source),
                optional_str(p, "customer_name")
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("{label} customer")),
                false,
            ),
        };
        let email = optional_str(p, "customer_email").unwrap_or_default();
        let today = Local::now().date_naive();
        let due = if paid {
            today
        } else {
            today + chrono::Days::new(30)
        };
        let mut note = format!("{} {reference} from {}", ev.kind, ev.source);
        if paid {
            note.push_str(". Paid at checkout.");
        }
        if !vat_known {
            note.push_str(
                " USt-Satz vom Shop nicht gemeldet: 20 % eingesetzt, vor dem Ausstellen prüfen.",
            );
        }
        self.store.create_invoice(
            &inv_id,
            &customer_id,
            &customer_name,
            email,
            None,
            None,
            None,
            today,
            due,
            Some(&note),
        )?;
        // Shop totals include VAT: gross prices keep the paid total exact.
        self.store.set_draft_details(
            &inv_id,
            &DraftDetails {
                supply_date: Some(today),
                customer_kind: Some(if business { "business" } else { "consumer" }.into()),
                tax_note: reverse_charge.then_some(Some(TaxNote::ReverseCharge)),
                prices_gross: Some(true),
                ..Default::default()
            },
        )?;
        self.store.add_item(
            &inv_id,
            &format!("{label} order {reference}"),
            1.0,
            gross_cents,
            tax_rate,
        )?;
        if !vat_known {
            return Ok(Some(inv_id));
        }
        match self.issue_invoice(&inv_id) {
            Ok(_) => {
                if paid {
                    self.mark_paid(&inv_id)?;
                }
            }
            // Missing company data, address or UID: keep the draft for a person.
            Err(BillCoreError::Store(BillStoreError::Validation(_))) => {}
            Err(e) => return Err(e),
        }
        Ok(Some(inv_id))
    }

    /// Cancels the refunded ticket's invoice and asks TaskCraft for a task to
    /// book the money back: the event says what was refunded, not how much.
    fn apply_shop_refund(&self, ev: &Event) -> Result<Option<String>, BillCoreError> {
        let reference = shop_reference(ev);
        let inv_id = shop_invoice_id(&ev.source, &reference);
        let found = match self.store.get_invoice(&inv_id) {
            Ok(inv) => {
                if inv.status != InvoiceStatus::Canceled {
                    // A draft is canceled outright; an issued invoice gets a Storno.
                    self.store.cancel_invoice(
                        &inv_id,
                        &format!("{} {reference} refunded in the shop", ev.source),
                        "billcraft-inbox",
                        None,
                    )?;
                }
                true
            }
            Err(_) => false,
        };
        if let Some(bus) = &self.bus {
            let label = shop_label(&ev.source);
            let description = if found {
                format!("{label} refunded {reference}. BillCraft canceled invoice {inv_id} (Storno if it was issued); book the refund payment.")
            } else {
                format!("{label} refunded {reference}. BillCraft has no invoice for it; check the shop and book the refund.")
            };
            bus.emit(
                "billcraft",
                "taskcraft",
                "task.requested",
                json!({
                    "title": format!("Book refund for {label} {reference}"),
                    "description": description,
                    "priority": "high",
                    "labels": ["refund", "billcraft"],
                }),
            )?;
        }
        Ok(None)
    }
}

/// Note on a contract or timesheet draft whose event gave no VAT rate.
const VAT_ASSUMED_NOTE: &str =
    "USt-Satz nicht gemeldet: 20 % eingesetzt, vor dem Ausstellen prüfen.";

/// Tax rate, tax note and whether the sender gave the VAT, for
/// `contract.signed` and `timesheet.approved`. `reverse_charge: true` gives
/// 0 % with the reverse-charge note; `vat_pct` may be 0, 10, 13 or 20.
/// Without either, 20 % is used and the flag is false, so the draft carries
/// a note to check the rate before it is issued. These invoices are never
/// issued automatically.
fn event_vat(
    kind: &str,
    p: &serde_json::Value,
) -> Result<(f64, Option<TaxNote>, bool), BillCoreError> {
    if p.get("reverse_charge").and_then(serde_json::Value::as_bool) == Some(true) {
        return Ok((0.0, Some(TaxNote::ReverseCharge), true));
    }
    match p.get("vat_pct") {
        None | Some(serde_json::Value::Null) => Ok((0.20, None, false)),
        Some(v) => match v.as_i64() {
            Some(pct) if [0, 10, 13, 20].contains(&pct) => Ok((pct as f64 / 100.0, None, true)),
            _ => Err(BillCoreError::Validation(format!(
                "{kind} vat_pct {v} is not 0, 10, 13 or 20"
            ))),
        },
    }
}

/// VAT rates a shop total is snapped to when the event gives the tax in cents
/// (Austria and Germany), so the invoice shows 20% and not 19.998%.
const VAT_RATES: &[f64] = &[0.0, 0.05, 0.07, 0.10, 0.13, 0.19, 0.20];

/// Gross cents, tax rate and whether the shop sent the VAT, for a shop order.
/// Shop totals include VAT. The rate comes from `reverse_charge`, `vat_cents`
/// or `vat_pct`. Without any of them 20 % is used for the draft only and the
/// flag is false, so the invoice is not issued automatically. The total is
/// required.
fn shop_gross_and_rate(
    kind: &str,
    p: &serde_json::Value,
) -> Result<(i64, f64, bool), BillCoreError> {
    let gross = [
        "total_cents",
        "gross_cents",
        "amount_cents",
        "total_fee_cents",
    ]
    .iter()
    .find_map(|k| p.get(*k).and_then(serde_json::Value::as_i64))
    .ok_or_else(|| BillCoreError::Validation(format!("{kind} has no total (total_cents)")))?;
    if gross <= 0 {
        return Err(BillCoreError::Validation(format!(
            "{kind} total must be positive cents"
        )));
    }
    if p.get("reverse_charge").and_then(serde_json::Value::as_bool) == Some(true) {
        return Ok((gross, 0.0, true));
    }
    if let Some(vat) = p.get("vat_cents").and_then(serde_json::Value::as_i64) {
        let net = gross - vat;
        if vat < 0 || net <= 0 {
            return Err(BillCoreError::Validation(format!(
                "{kind} vat_cents {vat} does not fit total {gross}"
            )));
        }
        let rate = vat as f64 / net as f64;
        let rate = VAT_RATES
            .iter()
            .copied()
            .find(|r| (r - rate).abs() < 0.005)
            .unwrap_or(rate);
        return Ok((gross, rate, true));
    }
    let (rate, known) = match p.get("vat_pct").and_then(serde_json::Value::as_f64) {
        Some(pct) if (0.0..100.0).contains(&pct) => (pct / 100.0, true),
        Some(pct) => {
            return Err(BillCoreError::Validation(format!(
                "{kind} vat_pct {pct} is not a percentage"
            )))
        }
        None => (0.20, false),
    };
    Ok((gross, rate, known))
}

/// The shop's own order, booking, subscription or ticket number.
fn shop_reference(ev: &Event) -> String {
    [
        "order_no",
        "order_number",
        "booking_number",
        "sub_number",
        "amazon_order_id",
        "ticket_code",
    ]
    .iter()
    .find_map(|k| optional_str(&ev.payload, k))
    .map(str::to_string)
    .unwrap_or_else(|| ev.id.clone())
}

fn shop_invoice_id(source: &str, reference: &str) -> String {
    format!("INV-SHOP-{source}-{reference}")
}

/// "webshopcraft" -> "Webshop".
fn shop_label(source: &str) -> String {
    let base = source.strip_suffix("craft").unwrap_or(source);
    let mut chars = base.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => "Shop".into(),
    }
}

fn required_str<'a>(payload: &'a serde_json::Value, key: &str) -> Result<&'a str, BillCoreError> {
    payload
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| BillCoreError::Validation(format!("{key} is required")))
}

fn optional_str<'a>(payload: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    payload
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn required_positive_cents(payload: &serde_json::Value, key: &str) -> Result<i64, BillCoreError> {
    let cents = payload
        .get(key)
        .and_then(serde_json::Value::as_i64)
        .ok_or_else(|| BillCoreError::Validation(format!("{key} is required")))?;
    if cents <= 0 {
        return Err(BillCoreError::Validation(format!(
            "{key} must be positive cents"
        )));
    }
    Ok(cents)
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_biz::bus::EventState;
    use serde_json::json;
    use std::fs;

    #[test]
    fn quote_accepted_becomes_one_draft_invoice() -> Result<(), String> {
        let root = std::env::temp_dir().join(format!("billcraft-quote-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let bus = Bus::new(&root);
        let accepted = json!({
            "quote_number": "Q-2026-001",
            "revision": 1,
            "deal_id": 7,
            "customer": "Mock Software GmbH",
            "customer_email": "hannes@mock-software.example",
            "currency": "EUR",
            "discount_bp": 500,
            "lines": [
                { "description": "Wartung", "qty_milli": 2000, "unit_cents": 150000, "vat_pct": 20 },
                { "description": "Fachbuch", "qty_milli": 1000, "unit_cents": 9990, "vat_pct": 10 }
            ],
            "net_cents": 294490,
            "vat_cents": 57949,
            "gross_cents": 352439
        });
        for _ in 0..2 {
            bus.emit("dealcraft", "billcraft", "quote.accepted", accepted.clone())
                .map_err(|e| e.to_string())?;
        }
        let mut usd = accepted.clone();
        usd["quote_number"] = json!("Q-2026-002");
        usd["currency"] = json!("USD");
        bus.emit("dealcraft", "billcraft", "quote.accepted", usd)
            .map_err(|e| e.to_string())?;
        let store = BillStore::open_in_memory().map_err(|e| e.to_string())?;
        let service = BillService::new(store, Some(bus));
        let summary = service.drain_inbox().map_err(|e| e.to_string())?;
        assert_eq!(summary.processed, 3);
        assert_eq!(
            summary.created_invoices,
            vec!["INV-Q-2026-001-r1".to_string()]
        );
        let inv = service
            .store()
            .get_invoice("INV-Q-2026-001-r1")
            .map_err(|e| e.to_string())?;
        assert_eq!(inv.status, InvoiceStatus::Draft);
        assert_eq!(inv.gross_cents, 352_439, "same totals as the quote");
        let failed = service
            .bus()
            .ok_or("bus")?
            .history("billcraft", EventState::Failed, 10)
            .map_err(|e| e.to_string())?;
        assert_eq!(failed.len(), 1, "non-EUR quotes are refused");
        assert!(failed[0].error.as_deref().unwrap_or("").contains("EUR"));
        Ok(())
    }

    #[test]
    fn drain_creates_drafts_and_rejects_missing_amounts() -> Result<(), String> {
        let root = std::env::temp_dir().join(format!("billcraft-bus-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let bus = Bus::new(&root);
        bus.emit(
            "contractcraft",
            "billcraft",
            "contract.signed",
            json!({
                "contract_id": "C-9",
                "customer": "Ada GmbH",
                "value_cents": 150000
            }),
        )
        .map_err(|e| e.to_string())?;
        bus.emit(
            "teamcraft",
            "billcraft",
            "timesheet.approved",
            json!({
                "project": "Helm",
                "hours": 2.0,
                "rate_cents": 10000
            }),
        )
        .map_err(|e| e.to_string())?;
        bus.emit(
            "contractcraft",
            "billcraft",
            "contract.signed",
            json!({"contract_id": "C-missing"}),
        )
        .map_err(|e| e.to_string())?;

        let store = BillStore::open_in_memory().map_err(|e| e.to_string())?;
        let service = BillService::new(store, Some(bus));
        let summary = service.drain_inbox().map_err(|e| e.to_string())?;
        if summary.processed != 3 {
            return Err(format!("processed {}", summary.processed));
        }
        if summary.created_invoices.len() != 2 {
            return Err(format!("created {}", summary.created_invoices.len()));
        }

        let contract = service
            .store()
            .get_invoice("INV-C-9")
            .map_err(|e| e.to_string())?;
        if contract.status != InvoiceStatus::Draft || contract.gross_cents != 180_000 {
            return Err(format!("contract draft gross {}", contract.gross_cents));
        }

        let timesheet_id = summary
            .created_invoices
            .iter()
            .find(|id| id.starts_with("INV-TS-Helm-"))
            .ok_or("missing timesheet invoice")?;
        let timesheet = service
            .store()
            .get_invoice(timesheet_id)
            .map_err(|e| e.to_string())?;
        if timesheet.status != InvoiceStatus::Draft || timesheet.gross_cents != 24_000 {
            return Err(format!("timesheet draft gross {}", timesheet.gross_cents));
        }
        if service.store().get_invoice("INV-C-missing").is_ok() {
            return Err("missing amount still created an invoice".into());
        }

        let bus = service.bus().ok_or("bus dropped")?;
        let pending = bus.pending("billcraft").map_err(|e| e.to_string())?;
        if !pending.is_empty() {
            return Err(format!("inbox still has {}", pending.len()));
        }
        let failed = bus
            .history("billcraft", EventState::Failed, 10)
            .map_err(|e| e.to_string())?;
        if failed.len() != 1 {
            return Err(format!("failed {}", failed.len()));
        }

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn contract_and_timesheet_vat_dedupe_and_rollover() -> Result<(), String> {
        let root = std::env::temp_dir().join(format!("billcraft-tsvat-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let store = BillStore::open_in_memory().map_err(|e| e.to_string())?;
        store
            .save_xrechnung_party(
                "seller",
                &XrParty {
                    name: "Joe Mocky e.U.".into(),
                    street: "Gasse 2".into(),
                    city: "Wien".into(),
                    postcode: "1090".into(),
                    country: "AT".into(),
                    email: "joe@example.test".into(),
                    vat_id: Some("ATU12345678".into()),
                    phone: None,
                    iban: None,
                    buyer_reference: None,
                    peppol_scheme: None,
                    peppol_id: None,
                },
            )
            .map_err(|e| e.to_string())?;
        let service = BillService::new(store, Some(Bus::new(&root)));
        let bus = service.bus().ok_or("bus")?;
        let emit = |source: &str, kind: &str, payload: serde_json::Value| {
            bus.emit(source, "billcraft", kind, payload)
                .map(|_| ())
                .map_err(|e| e.to_string())
        };
        let ts1 = json!({"project": "Helm", "hours": 1.0, "rate_cents": 10000,
                         "vat_pct": 13, "timesheet_id": "T-1"});
        emit("teamcraft", "timesheet.approved", ts1.clone())?;
        emit("teamcraft", "timesheet.approved", ts1)?;
        emit(
            "contractcraft",
            "contract.signed",
            json!({"contract_id": "C-RC", "customer": "Hannes Mockinger GmbH",
                   "value_cents": 50000, "reverse_charge": true}),
        )?;
        emit(
            "contractcraft",
            "contract.signed",
            json!({"contract_id": "C-NO", "customer": "Ada GmbH", "value_cents": 10000}),
        )?;
        emit(
            "contractcraft",
            "contract.signed",
            json!({"contract_id": "C-BAD", "customer": "Ada GmbH",
                   "value_cents": 10000, "vat_pct": 19}),
        )?;
        service.drain_inbox().map_err(|e| e.to_string())?;

        let base = format!("INV-TS-Helm-{}", Local::now().format("%Y%m%d"));
        let ts = service
            .store()
            .get_invoice(&base)
            .map_err(|e| e.to_string())?;
        if ts.gross_cents != 11_300 {
            return Err(format!(
                "timesheet sent twice billed {} cents",
                ts.gross_cents
            ));
        }
        let rc = service
            .store()
            .get_invoice("INV-C-RC")
            .map_err(|e| e.to_string())?;
        if rc.tax_cents != 0 || rc.tax_note.as_deref() != Some("reverse_charge") {
            return Err(format!("reverse charge contract {rc:?}"));
        }
        if rc.notes.unwrap_or_default().contains(VAT_ASSUMED_NOTE) {
            return Err("reverse charge contract flagged as unknown VAT".into());
        }
        let no = service
            .store()
            .get_invoice("INV-C-NO")
            .map_err(|e| e.to_string())?;
        if no.gross_cents != 12_000 || !no.notes.unwrap_or_default().contains(VAT_ASSUMED_NOTE) {
            return Err("contract without a rate has no check note".into());
        }
        if service.store().get_invoice("INV-C-BAD").is_ok() {
            return Err("vat_pct 19 was accepted".into());
        }

        // Issue the day's timesheet invoice; the next approval must not fail.
        service
            .store()
            .set_draft_details(
                &base,
                &DraftDetails {
                    supply_date: Some(Local::now().date_naive()),
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?;
        service.issue_invoice(&base).map_err(|e| e.to_string())?;
        emit(
            "teamcraft",
            "timesheet.approved",
            json!({"project": "Helm", "hours": 1.0, "rate_cents": 10000,
                   "vat_pct": 13, "timesheet_id": "T-1"}),
        )?;
        emit(
            "teamcraft",
            "timesheet.approved",
            json!({"project": "Helm", "hours": 2.0, "rate_cents": 10000, "timesheet_id": "T-2"}),
        )?;
        let summary = service.drain_inbox().map_err(|e| e.to_string())?;
        let next = format!("{base}-2");
        if summary.created_invoices != vec![next.clone()] {
            return Err(format!(
                "second drain created {:?}",
                summary.created_invoices
            ));
        }
        let rolled = service
            .store()
            .get_invoice(&next)
            .map_err(|e| e.to_string())?;
        if rolled.status != InvoiceStatus::Draft
            || rolled.gross_cents != 24_000
            || !rolled.notes.unwrap_or_default().contains(VAT_ASSUMED_NOTE)
        {
            return Err(format!("rolled-over draft {}", rolled.gross_cents));
        }
        let failed = bus
            .history("billcraft", EventState::Failed, 10)
            .map_err(|e| e.to_string())?;
        if failed.len() != 1 {
            return Err(format!("failed events {failed:?}"));
        }
        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn refund_of_an_issued_shop_invoice_gets_a_storno() -> Result<(), String> {
        let root = std::env::temp_dir().join(format!("billcraft-refund-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let bus = Bus::new(&root);
        for (kind, payload) in [
            (
                "ticket.issued",
                json!({"ticket_code": "T-9", "total_cents": 12_000, "vat_pct": 13}),
            ),
            ("ticket.refunded", json!({"ticket_code": "T-9"})),
        ] {
            bus.emit("ticketshopcraft", "billcraft", kind, payload)
                .map_err(|e| e.to_string())?;
        }
        let store = BillStore::open_in_memory().map_err(|e| e.to_string())?;
        store
            .save_xrechnung_party(
                "seller",
                &XrParty {
                    name: "Tickets e.U.".into(),
                    street: "Gasse 2".into(),
                    city: "Wien".into(),
                    postcode: "1090".into(),
                    country: "AT".into(),
                    email: "t@example.test".into(),
                    vat_id: Some("ATU12345678".into()),
                    phone: None,
                    iban: None,
                    buyer_reference: None,
                    peppol_scheme: None,
                    peppol_id: None,
                },
            )
            .map_err(|e| e.to_string())?;
        let service = BillService::new(store, Some(Bus::new(&root)));
        service.drain_inbox().map_err(|e| e.to_string())?;
        let id = "INV-SHOP-ticketshopcraft-T-9";
        let orig = service.store().get_invoice(id).map_err(|e| e.to_string())?;
        let storno_id = orig.canceled_by.clone().ok_or("no storno")?;
        let storno = service
            .store()
            .get_invoice(&storno_id)
            .map_err(|e| e.to_string())?;
        // 120.00 gross at 13 %: 106.19 net + 13.81 USt (VAT out of the gross).
        if orig.status != InvoiceStatus::Canceled
            || orig.gross_cents != 12_000
            || orig.tax_cents != 1_381
            || storno.gross_cents != -12_000
            || !storno.number.unwrap_or_default().starts_with("GS-")
        {
            return Err(format!("orig {orig:?}"));
        }
        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn drain_books_shop_orders_once_and_rejects_unknown_kinds() -> Result<(), String> {
        let root = std::env::temp_dir().join(format!("billcraft-shop-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let bus = Bus::new(&root);
        let emit = |source: &str, kind: &str, payload: serde_json::Value| {
            bus.emit(source, "billcraft", kind, payload)
                .map(|_| ())
                .map_err(|e| e.to_string())
        };
        let order = json!({
            "order_no": "W-1001", "total_cents": 24_800, "vat_cents": 4_133,
            "customer_name": "Joe Mocky", "customer_email": "joe@example.invalid"
        });
        emit("webshopcraft", "order.paid", order.clone())?;
        emit("webshopcraft", "order.paid", order)?;
        emit(
            "wholesalecraft",
            "b2b.invoice_due",
            json!({"order_number": "B-7", "account_code": "ACME", "total_cents": 50_000, "reverse_charge": true}),
        )?;
        emit(
            "ticketshopcraft",
            "ticket.issued",
            json!({"ticket_code": "T-1", "code": "GALA", "quantity": 2, "total_cents": 6_000}),
        )?;
        emit(
            "ticketshopcraft",
            "ticket.refunded",
            json!({"ticket_code": "T-1", "code": "GALA"}),
        )?;
        emit(
            "rentalshopcraft",
            "rental.booked",
            json!({"booking_number": "R-1"}),
        )?;
        emit("webshopcraft", "order.lost", json!({}))?;
        emit("subshopcraft", "order.paid", json!({"sub_number": "S-1"}))?;

        let store = BillStore::open_in_memory().map_err(|e| e.to_string())?;
        store
            .save_xrechnung_party(
                "seller",
                &XrParty {
                    name: "Shop Test e.U.".into(),
                    street: "Testgasse 1".into(),
                    city: "Wien".into(),
                    postcode: "1010".into(),
                    country: "AT".into(),
                    email: "shop@example.test".into(),
                    vat_id: Some("ATU12345678".into()),
                    phone: None,
                    iban: None,
                    buyer_reference: None,
                    peppol_scheme: None,
                    peppol_id: None,
                },
            )
            .map_err(|e| e.to_string())?;
        let service = BillService::new(store, Some(Bus::new(&root)));
        let summary = service.drain_inbox().map_err(|e| e.to_string())?;
        if summary.created_invoices.len() != 3 {
            return Err(format!("created {:?}", summary.created_invoices));
        }
        let web = service
            .store()
            .get_invoice("INV-SHOP-webshopcraft-W-1001")
            .map_err(|e| e.to_string())?;
        // 248.00 gross with 41.33 VAT: 206.67 net at 20%.
        if web.status != InvoiceStatus::Paid
            || web.net_cents != 20_667
            || web.gross_cents != 24_800
            || web.customer_name != "Joe Mocky"
            || web.number.as_deref() != Some(&format!("RE-{}-00001", web.issue_date.format("%Y")))
        {
            return Err(format!("web invoice {web:?}"));
        }
        let b2b = service
            .store()
            .get_invoice("INV-SHOP-wholesalecraft-B-7")
            .map_err(|e| e.to_string())?;
        // Reverse charge without the customer's UID is not issued: it waits
        // as a draft with the tax note set.
        if b2b.status != InvoiceStatus::Draft
            || b2b.gross_cents != 50_000
            || b2b.customer_name != "ACME"
            || b2b.tax_note.as_deref() != Some("reverse_charge")
        {
            return Err(format!("b2b invoice {b2b:?}"));
        }
        let ticket = service
            .store()
            .get_invoice("INV-SHOP-ticketshopcraft-T-1")
            .map_err(|e| e.to_string())?;
        // No VAT in the ticket event: a draft (never issued), canceled on refund.
        if ticket.status != InvoiceStatus::Canceled
            || ticket.number.is_some()
            || !ticket.notes.unwrap_or_default().contains("nicht gemeldet")
        {
            return Err(format!("refunded ticket {:?}", ticket.status));
        }
        let tasks = Bus::new(&root)
            .pending("taskcraft")
            .map_err(|e| e.to_string())?;
        if tasks.len() != 1 || tasks[0].kind != "task.requested" {
            return Err(format!("taskcraft inbox {tasks:?}"));
        }
        let failed = Bus::new(&root)
            .history("billcraft", EventState::Failed, 10)
            .map_err(|e| e.to_string())?;
        let mut reasons: Vec<String> = failed.into_iter().filter_map(|e| e.error).collect();
        reasons.sort();
        if reasons.len() != 2
            || !reasons[0].contains("does not handle event kind order.lost")
            || !reasons[1].contains("order.paid has no total")
        {
            return Err(format!("failed {reasons:?}"));
        }
        let _ = fs::remove_dir_all(&root);
        Ok(())
    }
}
