#![deny(clippy::unwrap_used)]
#![deny(clippy::expect_used)]
#![deny(clippy::panic)]

use chrono::{DateTime, Datelike, NaiveDate, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::Path;
use thiserror::Error;

/// Column list matching [`BillStore::row_to_invoice`].
const INVOICE_COLUMNS: &str =
    "id, customer_id, customer_name, customer_email, customer_uid, customer_iban,
    customer_bic, status, issue_date, due_date, currency, net_cents, tax_cents, gross_cents, notes,
    created_at, retention_until, legal_hold, number, series, issued_at, doc_type, cancels,
    canceled_by, supply_date, service_from, service_to, customer_kind, tax_note, prices_gross";

#[derive(Debug, Error)]
pub enum BillStoreError {
    #[error("Database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Invoice not found: {0}")]
    NotFound(String),
    #[error("Invalid status transition: {0}")]
    InvalidStatus(String),
    #[error("RETENTION_LOCKED until {until}: {reason}")]
    RetentionLocked { until: String, reason: String },
    #[error("Validation error: {0}")]
    Validation(String),
    /// The invoice is no longer a draft: lines, header and number are frozen.
    /// Corrections go through a Storno (`cancel_invoice`).
    #[error("LOCKED: {0}")]
    Locked(String),
}

/// Why `export_sepa_direct_debit` refuses. A pain.008 file needs, per debtor,
/// the mandate id and the date the mandate was signed; BillCraft stores neither.
pub const SEPA_DIRECT_DEBIT_UNAVAILABLE: &str = "SEPA direct debit is not available: BillCraft has no stored mandates (mandate id and signature date) yet";

/// Retention country profile. Invoices are Belege: DE 8y, AT 7y
/// (22y for real-estate invoices), UK 6y, US 3y baseline.
/// Stored in `meta.company_country`, default AT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetentionProfile {
    DE,
    AT,
    UK,
    US,
}

impl RetentionProfile {
    pub fn as_str(self) -> &'static str {
        match self {
            RetentionProfile::DE => "DE",
            RetentionProfile::AT => "AT",
            RetentionProfile::UK => "UK",
            RetentionProfile::US => "US",
        }
    }

    pub fn parse(s: &str) -> Result<Self, BillStoreError> {
        match s.trim().to_ascii_uppercase().as_str() {
            "DE" => Ok(RetentionProfile::DE),
            "AT" => Ok(RetentionProfile::AT),
            "UK" | "GB" => Ok(RetentionProfile::UK),
            "US" => Ok(RetentionProfile::US),
            other => Err(BillStoreError::Validation(format!(
                "unknown retention profile {other:?} (DE AT UK US)"
            ))),
        }
    }

    /// End-of-year retention date: 31.12 of (issue year + years).
    pub fn retention_until(
        self,
        issue_date: NaiveDate,
        real_estate: bool,
    ) -> Result<NaiveDate, BillStoreError> {
        let years: i32 = match (self, real_estate) {
            (RetentionProfile::DE, _) => 8,
            (RetentionProfile::AT, true) => 22,
            (RetentionProfile::AT, false) => 7,
            (RetentionProfile::UK, _) => 6,
            (RetentionProfile::US, _) => 3,
        };
        NaiveDate::from_ymd_opt(issue_date.year() + years, 12, 31).ok_or_else(|| {
            BillStoreError::Validation(format!("retention year out of range for {issue_date}"))
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InvoiceStatus {
    Draft,
    Issued,
    Paid,
    Overdue,
    Canceled,
}

impl InvoiceStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Issued => "issued",
            Self::Paid => "paid",
            Self::Overdue => "overdue",
            Self::Canceled => "canceled",
        }
    }

    pub fn from_str_opt(s: &str) -> Option<Self> {
        match s {
            "draft" => Some(Self::Draft),
            "issued" => Some(Self::Issued),
            "paid" => Some(Self::Paid),
            "overdue" => Some(Self::Overdue),
            "canceled" => Some(Self::Canceled),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InvoiceItem {
    pub id: String,
    pub invoice_id: String,
    pub position: i32,
    pub description: String,
    pub quantity: f64,
    pub unit_price_cents: i64,
    pub tax_rate: f64,
    pub total_cents: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Invoice {
    /// Internal key. Drafts have only this; it is not the invoice number.
    pub id: String,
    pub customer_id: String,
    pub customer_name: String,
    pub customer_email: String,
    pub customer_uid: Option<String>,
    pub customer_iban: Option<String>,
    pub customer_bic: Option<String>,
    pub status: InvoiceStatus,
    pub issue_date: NaiveDate,
    pub due_date: NaiveDate,
    pub currency: String,
    pub net_cents: i64,
    pub tax_cents: i64,
    pub gross_cents: i64,
    pub notes: Option<String>,
    pub created_at: DateTime<Utc>,
    pub retention_until: Option<NaiveDate>,
    pub legal_hold: bool,
    /// Running number (`RE-2026-00001`), assigned once by `issue_invoice`.
    pub number: Option<String>,
    /// Number series the number came from (`RE`, `GS`, or `LEGACY`).
    pub series: Option<String>,
    pub issued_at: Option<DateTime<Utc>>,
    /// `invoice` or `storno`.
    pub doc_type: String,
    /// For a Storno: the internal id of the invoice it cancels.
    pub cancels: Option<String>,
    /// For a canceled invoice: the internal id of its Storno.
    pub canceled_by: Option<String>,
    /// Date of delivery or service (Leistungsdatum).
    pub supply_date: Option<NaiveDate>,
    /// Service period, as an alternative to `supply_date`.
    pub service_from: Option<NaiveDate>,
    pub service_to: Option<NaiveDate>,
    /// `business` (default) or `consumer`.
    pub customer_kind: String,
    /// Why no VAT is charged, when it is not: see [`TaxNote`].
    pub tax_note: Option<String>,
    /// Line amounts include VAT (shop sales): the gross is fixed and the VAT
    /// per rate is taken out of it. Otherwise VAT is added to the net.
    pub prices_gross: bool,
}

impl Invoice {
    /// The number when issued, otherwise the internal id.
    pub fn display_number(&self) -> &str {
        self.number.as_deref().unwrap_or(&self.id)
    }

    pub fn is_storno(&self) -> bool {
        self.doc_type == DOC_STORNO
    }
}

pub const DOC_INVOICE: &str = "invoice";
pub const DOC_STORNO: &str = "storno";
/// Series for invoices (yearly reset): `RE-2026-00001`.
pub const SERIES_INVOICE: &str = "RE";
/// Series for Storno documents (yearly reset): `GS-2026-00001`.
pub const SERIES_STORNO: &str = "GS";
/// Series of invoices issued before numbering existed; never assigned again.
pub const SERIES_LEGACY: &str = "LEGACY";
/// Gross limit of a Kleinbetragsrechnung (§ 11 Abs. 6 UStG), in cents.
pub const SMALL_INVOICE_LIMIT_CENTS: i64 = 40_000;
/// Gross limit of a German Kleinbetragsrechnung (§ 33 UStDV), in cents.
pub const SMALL_INVOICE_LIMIT_DE_CENTS: i64 = 25_000;
/// Gross amount above which a business customer's UID is required, in cents
/// (Austria only).
pub const CUSTOMER_UID_LIMIT_CENTS: i64 = 1_000_000;

/// Why an invoice charges no VAT. Stored as its `as_str` text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaxNote {
    /// § 6 Abs. 1 Z 27 UStG.
    Kleinunternehmer,
    /// Reverse charge (§ 19 UStG): the customer owes the tax.
    ReverseCharge,
    /// Tax-free intra-EU supply (Art. 6 Abs. 1 UStG).
    IntraEu,
    /// Tax-free export (§ 7 UStG).
    Export,
    /// Another exemption; the notes should say which.
    Exempt,
}

impl TaxNote {
    pub const ALL: [TaxNote; 5] = [
        TaxNote::Kleinunternehmer,
        TaxNote::ReverseCharge,
        TaxNote::IntraEu,
        TaxNote::Export,
        TaxNote::Exempt,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            TaxNote::Kleinunternehmer => "kleinunternehmer",
            TaxNote::ReverseCharge => "reverse_charge",
            TaxNote::IntraEu => "intra_eu",
            TaxNote::Export => "export",
            TaxNote::Exempt => "exempt",
        }
    }

    pub fn parse(s: &str) -> Result<Self, BillStoreError> {
        TaxNote::ALL
            .into_iter()
            .find(|n| n.as_str() == s.trim())
            .ok_or_else(|| {
                BillStoreError::Validation(format!(
                    "unknown tax note {s:?} (kleinunternehmer, reverse_charge, intra_eu, export, exempt)"
                ))
            })
    }

    /// The sentence printed on the invoice (Austrian wording).
    pub fn printed_text(self) -> &'static str {
        self.printed_text_for(InvoiceRules::At)
    }

    /// The sentence printed on the invoice under the given country's rules.
    /// Only the Kleinunternehmer note cites a national paragraph.
    pub fn printed_text_for(self, rules: InvoiceRules) -> &'static str {
        match self {
            TaxNote::Kleinunternehmer => match rules {
                InvoiceRules::De => "Gemäß § 19 UStG wird keine Umsatzsteuer berechnet.",
                InvoiceRules::At => {
                    "Umsatzsteuerbefreit - Kleinunternehmer gemäß § 6 Abs. 1 Z 27 UStG."
                }
                InvoiceRules::Other => "Kleinunternehmer: keine Umsatzsteuer ausgewiesen.",
            },
            TaxNote::ReverseCharge => {
                "Übergang der Steuerschuld auf den Leistungsempfänger (Reverse Charge)."
            }
            TaxNote::IntraEu => "Steuerfreie innergemeinschaftliche Lieferung.",
            TaxNote::Export => "Steuerfreie Ausfuhrlieferung.",
            TaxNote::Exempt => "Steuerfreier Umsatz.",
        }
    }

    /// EN 16931 VAT category code (UNCL 5305).
    pub fn vat_category(self) -> &'static str {
        match self {
            TaxNote::Kleinunternehmer | TaxNote::Exempt => "E",
            TaxNote::ReverseCharge => "AE",
            TaxNote::IntraEu => "K",
            TaxNote::Export => "G",
        }
    }
}

/// Net and tax of one VAT rate on an invoice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaxGroup {
    /// Rate in basis points: 2000 = 20 %.
    pub rate_bp: i64,
    pub net_cents: i64,
    pub tax_cents: i64,
}

impl TaxGroup {
    pub fn percent_text(&self) -> String {
        if self.rate_bp % 100 == 0 {
            format!("{}", self.rate_bp / 100)
        } else {
            format!("{}.{:02}", self.rate_bp / 100, self.rate_bp % 100)
                .trim_end_matches('0')
                .to_string()
        }
    }
}

/// Rate as basis points (0.2 -> 2000).
pub fn rate_bp(rate: f64) -> i64 {
    (rate * 10_000.0).round() as i64
}

/// `n / d` rounded half away from zero (d > 0).
fn div_round(n: i128, d: i128) -> i64 {
    let q = (n.abs() * 2 + d) / (2 * d);
    (if n < 0 { -q } else { q }) as i64
}

/// Per-rate breakdown, highest rate first. Net prices: net summed per rate,
/// tax once per rate on that net (not per line). Gross prices
/// (`prices_gross`): gross summed per rate, the tax taken out of it once,
/// net = gross - tax, so the total is exactly what the customer paid.
pub fn tax_breakdown(items: &[InvoiceItem], prices_gross: bool) -> Vec<TaxGroup> {
    let mut groups: Vec<TaxGroup> = Vec::new();
    for it in items {
        let bp = rate_bp(it.tax_rate);
        match groups.iter_mut().find(|g| g.rate_bp == bp) {
            Some(g) => g.net_cents += it.total_cents,
            None => groups.push(TaxGroup {
                rate_bp: bp,
                net_cents: it.total_cents,
                tax_cents: 0,
            }),
        }
    }
    for g in &mut groups {
        if prices_gross {
            let gross = g.net_cents;
            g.tax_cents = div_round(
                i128::from(gross) * i128::from(g.rate_bp),
                10_000 + i128::from(g.rate_bp),
            );
            g.net_cents = gross - g.tax_cents;
        } else {
            g.tax_cents = div_round(i128::from(g.net_cents) * i128::from(g.rate_bp), 10_000);
        }
    }
    groups.sort_by_key(|g| std::cmp::Reverse(g.rate_bp));
    groups
}

/// Net amount of each line, in item order. With gross prices the net of a
/// rate is shared out over its lines in proportion to their gross (largest
/// remainder), so the lines add up to the rate's net exactly.
pub fn line_nets(items: &[InvoiceItem], prices_gross: bool) -> Vec<i64> {
    if !prices_gross {
        return items.iter().map(|i| i.total_cents).collect();
    }
    let groups = tax_breakdown(items, true);
    let mut nets = vec![0i64; items.len()];
    for g in &groups {
        let idx: Vec<usize> = (0..items.len())
            .filter(|&i| rate_bp(items[i].tax_rate) == g.rate_bp)
            .collect();
        let gross: i128 = idx.iter().map(|&i| i128::from(items[i].total_cents)).sum();
        if gross == 0 {
            continue;
        }
        let mut parts: Vec<(usize, i64, i128)> = idx
            .iter()
            .map(|&i| {
                let num = i128::from(items[i].total_cents) * i128::from(g.net_cents);
                (i, (num / gross) as i64, (num % gross).abs())
            })
            .collect();
        let mut rest = g.net_cents - parts.iter().map(|p| p.1).sum::<i64>();
        parts.sort_by_key(|p| std::cmp::Reverse(p.2));
        let step = rest.signum();
        let mut k = 0;
        while rest != 0 {
            let n = parts.len();
            parts[k % n].1 += step;
            rest -= step;
            k += 1;
        }
        for (i, share, _) in parts {
            nets[i] = share;
        }
    }
    nets
}

/// Your company: the seller block printed on every invoice. Name, address,
/// UID and contact live in the XRechnung party `seller`; these are the extra
/// § 11 UStG / § 14 UGB fields.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanyProfile {
    /// For example GmbH, FlexCo, AG, OG, KG, e.U., Einzelunternehmen.
    pub legal_form: String,
    /// Sitz der Gesellschaft.
    pub seat: String,
    /// Firmenbuchnummer (FN).
    pub register_number: String,
    /// Firmenbuchgericht.
    pub register_court: String,
    /// § 6 Abs. 1 Z 27 UStG: no VAT on invoices.
    pub kleinunternehmer: bool,
}

impl CompanyProfile {
    /// Entities in the Firmenbuch must print FN, court and seat (§ 14 UGB).
    pub fn needs_register(&self) -> bool {
        let form = self.legal_form.trim().to_ascii_lowercase();
        !self.register_number.trim().is_empty()
            || [
                "gmbh",
                "flexco",
                "flexkapg",
                "ag",
                "og",
                "kg",
                "e.u.",
                "gmbh & co kg",
                "se",
            ]
            .contains(&form.as_str())
    }
}

/// Which national invoice rules apply, chosen by your company's country
/// (table `seller`). Austrian and German rules differ and are never mixed:
/// an Austrian company gets the UStG/UGB checks, a German one the UStG/UStDV
/// ones, any other country only the basic fields and a warning.
///
/// | | AT | DE |
/// |---|---|---|
/// | Kleinbetragsrechnung up to (gross) | EUR 400 (§ 11 Abs. 6 UStG) | EUR 250 (§ 33 UStDV) |
/// | Customer UID above EUR 10,000 | yes (§ 11 Abs. 1 Z 3 lit. i UStG) | no |
/// | Firmenbuch data on the invoice | blocking (§ 14 UGB) | not checked (HGB / GmbHG, warning) |
/// | Kleinunternehmer note | § 6 Abs. 1 Z 27 UStG | § 19 UStG |
///
/// Not legal advice; German rules are only partly implemented.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InvoiceRules {
    /// Austria, also the default while no company country is stored.
    At,
    De,
    /// No national rule set in BillCraft for this country.
    Other,
}

impl InvoiceRules {
    pub fn for_country(country: &str) -> Self {
        match country.trim().to_ascii_uppercase().as_str() {
            "" | "AT" => InvoiceRules::At,
            "DE" => InvoiceRules::De,
            _ => InvoiceRules::Other,
        }
    }

    /// Gross limit of a simplified small-amount invoice, if the country has one.
    pub fn small_invoice_limit_cents(self) -> Option<i64> {
        match self {
            InvoiceRules::At => Some(SMALL_INVOICE_LIMIT_CENTS),
            InvoiceRules::De => Some(SMALL_INVOICE_LIMIT_DE_CENTS),
            InvoiceRules::Other => None,
        }
    }
}

/// EU member states (ISO 3166 alpha-2, with `EL` as used in VAT ids).
const EU_COUNTRIES: [&str; 28] = [
    "AT", "BE", "BG", "CY", "CZ", "DE", "DK", "EE", "EL", "ES", "FI", "FR", "GR", "HR", "HU", "IE",
    "IT", "LT", "LU", "LV", "MT", "NL", "PL", "PT", "RO", "SE", "SI", "SK",
];

/// Optional overrides when issuing.
#[derive(Debug, Clone, Default)]
pub struct IssueOptions {
    /// Number series; default `RE`.
    pub series: Option<String>,
    /// Invoice date; default the draft's date. The due date moves with it.
    pub issue_date: Option<NaiveDate>,
}

/// Header fields a draft can still change.
#[derive(Debug, Clone, Default)]
pub struct DraftDetails {
    pub supply_date: Option<NaiveDate>,
    pub service_from: Option<NaiveDate>,
    pub service_to: Option<NaiveDate>,
    /// `business` or `consumer`.
    pub customer_kind: Option<String>,
    /// `None` keeps the note, `Some(None)` clears it.
    pub tax_note: Option<Option<TaxNote>>,
    pub customer_uid: Option<Option<String>>,
    /// Line amounts include VAT (see [`Invoice::prices_gross`]).
    pub prices_gross: Option<bool>,
}

/// A number series.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NumberSeries {
    pub id: String,
    pub prefix: String,
    pub next_value: i64,
    pub year_reset: bool,
    pub year: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BillRetentionStatus {
    pub invoice_id: String,
    pub retention_until: Option<String>,
    pub legal_hold: bool,
    pub locked: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetentionSummary {
    pub locked: i64,
    pub legal_holds: i64,
    pub expired_not_deleted: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Subscription {
    pub id: String,
    pub customer_id: String,
    pub plan_name: String,
    pub interval_months: i32,
    pub amount_cents: i64,
    pub next_billing_date: NaiveDate,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BillStats {
    pub total_invoices: usize,
    pub total_net_cents: i64,
    pub total_tax_cents: i64,
    pub total_gross_cents: i64,
    pub paid_gross_cents: i64,
    pub overdue_gross_cents: i64,
    pub mrr_cents: i64,
}

pub struct BillStore {
    conn: Connection,
}

impl BillStore {
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self, BillStoreError> {
        let conn = Connection::open(path)?;
        let store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Self, BillStoreError> {
        let conn = Connection::open_in_memory()?;
        let store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&self) -> Result<(), BillStoreError> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS invoices (
                id TEXT PRIMARY KEY,
                customer_id TEXT NOT NULL,
                customer_name TEXT NOT NULL,
                customer_email TEXT NOT NULL,
                customer_uid TEXT,
                customer_iban TEXT,
                customer_bic TEXT,
                status TEXT NOT NULL,
                issue_date TEXT NOT NULL,
                due_date TEXT NOT NULL,
                currency TEXT NOT NULL,
                net_cents INTEGER NOT NULL,
                tax_cents INTEGER NOT NULL,
                gross_cents INTEGER NOT NULL,
                notes TEXT,
                created_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_invoices_status ON invoices(status);
            CREATE INDEX IF NOT EXISTS idx_invoices_customer ON invoices(customer_id);

            CREATE TABLE IF NOT EXISTS invoice_items (
                id TEXT PRIMARY KEY,
                invoice_id TEXT NOT NULL,
                position INTEGER NOT NULL,
                description TEXT NOT NULL,
                quantity REAL NOT NULL,
                unit_price_cents INTEGER NOT NULL,
                tax_rate REAL NOT NULL,
                total_cents INTEGER NOT NULL,
                FOREIGN KEY (invoice_id) REFERENCES invoices(id) ON DELETE CASCADE
            );
            CREATE INDEX IF NOT EXISTS idx_items_invoice ON invoice_items(invoice_id);

            CREATE TABLE IF NOT EXISTS xrechnung_party (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                street TEXT NOT NULL,
                city TEXT NOT NULL,
                postcode TEXT NOT NULL,
                country TEXT NOT NULL,
                email TEXT NOT NULL,
                vat_id TEXT,
                phone TEXT,
                iban TEXT,
                buyer_reference TEXT,
                peppol_scheme TEXT,
                peppol_id TEXT
            );

            CREATE TABLE IF NOT EXISTS peppol_outbox (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                invoice_id TEXT NOT NULL,
                message_id TEXT NOT NULL,
                package TEXT NOT NULL,
                status TEXT NOT NULL,
                endpoint_url TEXT,
                receipt TEXT,
                error TEXT,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS subscriptions (
                id TEXT PRIMARY KEY,
                customer_id TEXT NOT NULL,
                plan_name TEXT NOT NULL,
                interval_months INTEGER NOT NULL,
                amount_cents INTEGER NOT NULL,
                next_billing_date TEXT NOT NULL,
                status TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS retention_events (
                id INTEGER PRIMARY KEY,
                ts TEXT NOT NULL,
                actor TEXT NOT NULL,
                event TEXT NOT NULL,
                invoice_id TEXT REFERENCES invoices(id),
                reason TEXT NOT NULL
            );
            CREATE TRIGGER IF NOT EXISTS retention_events_immutable_u BEFORE UPDATE ON retention_events
            BEGIN SELECT RAISE(ABORT, 'retention events are append-only'); END;
            CREATE TRIGGER IF NOT EXISTS retention_events_immutable_d BEFORE DELETE ON retention_events
            BEGIN SELECT RAISE(ABORT, 'retention events are append-only'); END;",
        )?;
        self.ensure_column("invoices", "retention_until", "TEXT")?;
        self.ensure_column("invoices", "legal_hold", "INTEGER NOT NULL DEFAULT 0")?;
        self.ensure_column("xrechnung_party", "peppol_scheme", "TEXT")?;
        self.ensure_column("xrechnung_party", "peppol_id", "TEXT")?;
        for (column, sql_type) in [
            ("number", "TEXT"),
            ("series", "TEXT"),
            ("issued_at", "TEXT"),
            ("doc_type", "TEXT NOT NULL DEFAULT 'invoice'"),
            ("cancels", "TEXT"),
            ("canceled_by", "TEXT"),
            ("supply_date", "TEXT"),
            ("service_from", "TEXT"),
            ("service_to", "TEXT"),
            ("customer_kind", "TEXT NOT NULL DEFAULT 'business'"),
            ("tax_note", "TEXT"),
            ("seller_snapshot", "TEXT"),
            ("buyer_snapshot", "TEXT"),
            ("prices_gross", "INTEGER NOT NULL DEFAULT 0"),
        ] {
            self.ensure_column("invoices", column, sql_type)?;
        }
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS number_series (
                id TEXT PRIMARY KEY,
                prefix TEXT NOT NULL,
                next_value INTEGER NOT NULL,
                year_reset INTEGER NOT NULL,
                year INTEGER
            );
            INSERT OR IGNORE INTO number_series (id, prefix, next_value, year_reset, year)
                VALUES ('RE', 'RE', 1, 1, NULL), ('GS', 'GS', 1, 1, NULL);
            CREATE UNIQUE INDEX IF NOT EXISTS idx_invoices_number
                ON invoices(series, number) WHERE number IS NOT NULL;",
        )?;
        // Issued before numbering existed: keep the free-text id as the
        // number in the LEGACY series. Nothing is renumbered. The header lock
        // is dropped for this one backfill and created again below.
        self.conn.execute_batch(
            "DROP TRIGGER IF EXISTS invoices_locked_u;
             UPDATE invoices SET number = id, series = 'LEGACY'
                 WHERE status <> 'draft' AND number IS NULL;",
        )?;
        self.backfill_retention()?;
        self.conn.execute_batch(
            "CREATE TRIGGER IF NOT EXISTS items_locked_i BEFORE INSERT ON invoice_items
             WHEN (SELECT status FROM invoices WHERE id = NEW.invoice_id) IS NOT 'draft'
             BEGIN SELECT RAISE(ABORT, 'LOCKED: lines change only on a draft invoice'); END;
             CREATE TRIGGER IF NOT EXISTS items_locked_u BEFORE UPDATE ON invoice_items
             WHEN (SELECT status FROM invoices WHERE id = OLD.invoice_id) IS NOT 'draft'
               OR (SELECT status FROM invoices WHERE id = NEW.invoice_id) IS NOT 'draft'
             BEGIN SELECT RAISE(ABORT, 'LOCKED: lines change only on a draft invoice'); END;
             CREATE TRIGGER IF NOT EXISTS items_locked_d BEFORE DELETE ON invoice_items
             WHEN (SELECT status FROM invoices WHERE id = OLD.invoice_id) IS NOT 'draft'
             BEGIN SELECT RAISE(ABORT, 'LOCKED: lines change only on a draft invoice'); END;
             CREATE TRIGGER IF NOT EXISTS invoices_locked_d BEFORE DELETE ON invoices
             WHEN OLD.status IS NOT 'draft'
             BEGIN SELECT RAISE(ABORT, 'LOCKED: an issued invoice is never deleted; cancel it with a Storno'); END;
             CREATE TRIGGER IF NOT EXISTS invoices_locked_u BEFORE UPDATE ON invoices
             WHEN OLD.status IS NOT 'draft' AND (
                    NEW.status = 'draft'
                 OR NEW.id IS NOT OLD.id
                 OR NEW.customer_id IS NOT OLD.customer_id
                 OR NEW.customer_name IS NOT OLD.customer_name
                 OR NEW.customer_email IS NOT OLD.customer_email
                 OR NEW.customer_uid IS NOT OLD.customer_uid
                 OR NEW.issue_date IS NOT OLD.issue_date
                 OR NEW.due_date IS NOT OLD.due_date
                 OR NEW.currency IS NOT OLD.currency
                 OR NEW.net_cents IS NOT OLD.net_cents
                 OR NEW.tax_cents IS NOT OLD.tax_cents
                 OR NEW.gross_cents IS NOT OLD.gross_cents
                 OR NEW.notes IS NOT OLD.notes
                 OR NEW.number IS NOT OLD.number
                 OR NEW.series IS NOT OLD.series
                 OR NEW.issued_at IS NOT OLD.issued_at
                 OR NEW.doc_type IS NOT OLD.doc_type
                 OR NEW.cancels IS NOT OLD.cancels
                 OR NEW.supply_date IS NOT OLD.supply_date
                 OR NEW.service_from IS NOT OLD.service_from
                 OR NEW.service_to IS NOT OLD.service_to
                 OR NEW.customer_kind IS NOT OLD.customer_kind
                 OR NEW.tax_note IS NOT OLD.tax_note
                 OR NEW.seller_snapshot IS NOT OLD.seller_snapshot
                 OR NEW.buyer_snapshot IS NOT OLD.buyer_snapshot
                 OR NEW.prices_gross IS NOT OLD.prices_gross)
             BEGIN SELECT RAISE(ABORT, 'LOCKED: an issued invoice cannot change; cancel it with a Storno'); END;",
        )?;
        self.migrate_seller()?;
        Ok(())
    }

    /// Your company in one row of table `seller` (id 1): address, UID,
    /// contact, IBAN, Peppol id, legal form, seat, Firmenbuch and the
    /// Kleinunternehmer flag. Before 0.2.1 these lived in the XRechnung party
    /// `seller` and in `meta.company_*`; a file from then is copied over once.
    /// The old rows are left as they were (not deleted) but are no longer read.
    fn migrate_seller(&self) -> Result<(), BillStoreError> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS seller (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                name TEXT NOT NULL DEFAULT '',
                street TEXT NOT NULL DEFAULT '',
                postcode TEXT NOT NULL DEFAULT '',
                city TEXT NOT NULL DEFAULT '',
                country TEXT NOT NULL DEFAULT '',
                email TEXT NOT NULL DEFAULT '',
                vat_id TEXT,
                phone TEXT,
                iban TEXT,
                peppol_scheme TEXT,
                peppol_id TEXT,
                legal_form TEXT NOT NULL DEFAULT '',
                seat TEXT NOT NULL DEFAULT '',
                register_number TEXT NOT NULL DEFAULT '',
                register_court TEXT NOT NULL DEFAULT '',
                kleinunternehmer INTEGER NOT NULL DEFAULT 0,
                updated_at TEXT
            );",
        )?;
        let has_row: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM seller WHERE id = 1)",
            [],
            |r| r.get(0),
        )?;
        if has_row {
            return Ok(());
        }
        let party = self.legacy_party("seller")?;
        let meta = |key: &str| -> Result<Option<String>, BillStoreError> {
            Ok(self
                .conn
                .query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| {
                    r.get::<_, String>(0)
                })
                .optional()?)
        };
        let keys = [
            "company_legal_form",
            "company_seat",
            "company_register_number",
            "company_register_court",
            "company_kleinunternehmer",
        ];
        let mut profile = Vec::new();
        for k in keys {
            profile.push(meta(k)?);
        }
        if party.is_none() && profile.iter().all(Option::is_none) {
            return Ok(());
        }
        let p = party.unwrap_or_default();
        let v = |i: usize| profile[i].clone().unwrap_or_default();
        self.conn.execute(
            "INSERT INTO seller (id, name, street, postcode, city, country, email, vat_id, phone,
                iban, peppol_scheme, peppol_id, legal_form, seat, register_number, register_court,
                kleinunternehmer, updated_at)
             VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            params![
                p.name,
                p.street,
                p.postcode,
                p.city,
                p.country,
                p.email,
                p.vat_id,
                p.phone,
                p.iban,
                p.peppol_scheme,
                p.peppol_id,
                v(0),
                v(1),
                v(2),
                v(3),
                i64::from(v(4) == "1"),
                Utc::now().to_rfc3339()
            ],
        )?;
        Ok(())
    }

    /// Stamp retention dates on already-issued invoices that predate the
    /// retention columns. Drafts stay NULL until they are issued.
    fn backfill_retention(&self) -> Result<(), BillStoreError> {
        let profile = self.company_country()?;
        let mut stmt = self.conn.prepare(
            "SELECT id, issue_date FROM invoices WHERE status <> 'draft' AND retention_until IS NULL",
        )?;
        let rows: Vec<(String, String)> = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        for (id, issue_str) in rows {
            let issue = NaiveDate::parse_from_str(&issue_str, "%Y-%m-%d").map_err(|_| {
                BillStoreError::Validation(format!("bad stored issue_date for {id}"))
            })?;
            let until = profile.retention_until(issue, false)?;
            self.conn.execute(
                "UPDATE invoices SET retention_until = ?1 WHERE id = ?2",
                params![until.to_string(), id],
            )?;
        }
        Ok(())
    }

    /// Retention country profile (default AT).
    pub fn company_country(&self) -> Result<RetentionProfile, BillStoreError> {
        let v: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'company_country'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        match v.as_deref() {
            None => Ok(RetentionProfile::AT),
            Some(s) => RetentionProfile::parse(s),
        }
    }

    pub fn set_company_country(&self, code: &str) -> Result<RetentionProfile, BillStoreError> {
        let p = RetentionProfile::parse(code)?;
        self.conn.execute(
            "INSERT INTO meta (key, value) VALUES ('company_country', ?1) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![p.as_str()],
        )?;
        Ok(p)
    }

    fn ensure_column(
        &self,
        table: &str,
        column: &str,
        sql_type: &str,
    ) -> Result<(), BillStoreError> {
        let pragma = format!("PRAGMA table_info({table})");
        let mut stmt = self.conn.prepare(&pragma)?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(1)?;
            if name == column {
                return Ok(());
            }
        }
        let sql = format!("ALTER TABLE {table} ADD COLUMN {column} {sql_type}");
        self.conn.execute(&sql, [])?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_invoice(
        &self,
        id: &str,
        customer_id: &str,
        customer_name: &str,
        customer_email: &str,
        customer_uid: Option<&str>,
        customer_iban: Option<&str>,
        customer_bic: Option<&str>,
        issue_date: NaiveDate,
        due_date: NaiveDate,
        notes: Option<&str>,
    ) -> Result<Invoice, BillStoreError> {
        let now = Utc::now();
        let inv = Invoice {
            id: id.to_string(),
            customer_id: customer_id.to_string(),
            customer_name: customer_name.to_string(),
            customer_email: customer_email.to_string(),
            customer_uid: customer_uid.map(|s| s.to_string()),
            customer_iban: customer_iban.map(|s| s.to_string()),
            customer_bic: customer_bic.map(|s| s.to_string()),
            status: InvoiceStatus::Draft,
            issue_date,
            due_date,
            currency: "EUR".to_string(),
            net_cents: 0,
            tax_cents: 0,
            gross_cents: 0,
            notes: notes.map(|s| s.to_string()),
            created_at: now,
            retention_until: None,
            legal_hold: false,
            number: None,
            series: None,
            issued_at: None,
            doc_type: DOC_INVOICE.to_string(),
            cancels: None,
            canceled_by: None,
            supply_date: None,
            service_from: None,
            service_to: None,
            customer_kind: "business".to_string(),
            tax_note: None,
            prices_gross: false,
        };

        self.conn.execute(
            "INSERT INTO invoices (
                id, customer_id, customer_name, customer_email, customer_uid, customer_iban,
                customer_bic, status, issue_date, due_date, currency, net_cents, tax_cents,
                gross_cents, notes, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            params![
                inv.id,
                inv.customer_id,
                inv.customer_name,
                inv.customer_email,
                inv.customer_uid,
                inv.customer_iban,
                inv.customer_bic,
                inv.status.as_str(),
                inv.issue_date.to_string(),
                inv.due_date.to_string(),
                inv.currency,
                inv.net_cents,
                inv.tax_cents,
                inv.gross_cents,
                inv.notes,
                inv.created_at.to_rfc3339()
            ],
        )?;

        Ok(inv)
    }

    /// Run `f` inside a savepoint: all of it or nothing. Savepoints nest, so
    /// an atomic step may call another (the demo seed issues invoices).
    fn atomic<T>(
        &self,
        f: impl FnOnce() -> Result<T, BillStoreError>,
    ) -> Result<T, BillStoreError> {
        self.conn.execute_batch("SAVEPOINT billcraft_atomic")?;
        match f() {
            Ok(v) => {
                self.conn.execute_batch("RELEASE billcraft_atomic")?;
                Ok(v)
            }
            Err(e) => {
                let _ = self
                    .conn
                    .execute_batch("ROLLBACK TO billcraft_atomic; RELEASE billcraft_atomic");
                Err(e)
            }
        }
    }

    /// The invoice, if it is still a draft; `Locked` otherwise.
    fn draft(&self, invoice_id: &str) -> Result<Invoice, BillStoreError> {
        let inv = self.get_invoice(invoice_id)?;
        if inv.status != InvoiceStatus::Draft {
            return Err(BillStoreError::Locked(format!(
                "invoice {} is {}; lines and header change only on a draft. Cancel it with a Storno and issue a corrected invoice.",
                inv.display_number(),
                inv.status.as_str()
            )));
        }
        Ok(inv)
    }

    pub fn add_item(
        &self,
        invoice_id: &str,
        description: &str,
        quantity: f64,
        unit_price_cents: i64,
        tax_rate: f64,
    ) -> Result<InvoiceItem, BillStoreError> {
        self.draft(invoice_id)?;
        if !quantity.is_finite() || !tax_rate.is_finite() || !(0.0..1.0).contains(&tax_rate) {
            return Err(BillStoreError::Validation(
                "quantity must be a number and the tax rate between 0 and 1 (0.2 = 20 %)".into(),
            ));
        }
        let total_cents = (quantity * unit_price_cents as f64).round() as i64;

        let pos: i32 = self.conn.query_row(
            "SELECT COALESCE(MAX(position), 0) + 1 FROM invoice_items WHERE invoice_id = ?1",
            params![invoice_id],
            |row| row.get(0),
        )?;
        let mut item_id = format!("{invoice_id}-L{pos:03}");
        let taken: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM invoice_items WHERE id = ?1)",
            params![item_id],
            |row| row.get(0),
        )?;
        if taken {
            item_id = format!(
                "{item_id}-{}",
                Utc::now().timestamp_nanos_opt().unwrap_or(0)
            );
        }

        let item = InvoiceItem {
            id: item_id,
            invoice_id: invoice_id.to_string(),
            position: pos,
            description: description.to_string(),
            quantity,
            unit_price_cents,
            tax_rate,
            total_cents,
        };

        self.conn.execute(
            "INSERT INTO invoice_items (id, invoice_id, position, description, quantity, unit_price_cents, tax_rate, total_cents)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                item.id,
                item.invoice_id,
                item.position,
                item.description,
                item.quantity,
                item.unit_price_cents,
                item.tax_rate,
                item.total_cents
            ],
        )?;

        self.recalculate_invoice_totals(invoice_id)?;
        Ok(item)
    }

    /// Remove a line from a draft.
    pub fn delete_item(&self, invoice_id: &str, item_id: &str) -> Result<(), BillStoreError> {
        self.draft(invoice_id)?;
        let n = self.conn.execute(
            "DELETE FROM invoice_items WHERE id = ?1 AND invoice_id = ?2",
            params![item_id, invoice_id],
        )?;
        if n == 0 {
            return Err(BillStoreError::NotFound(format!("line {item_id}")));
        }
        self.recalculate_invoice_totals(invoice_id)
    }

    /// Delete a draft. Issued invoices are never deleted.
    pub fn delete_draft(&self, invoice_id: &str) -> Result<(), BillStoreError> {
        self.draft(invoice_id)?;
        self.atomic(|| {
            self.conn.execute(
                "DELETE FROM invoice_items WHERE invoice_id = ?1",
                params![invoice_id],
            )?;
            self.conn
                .execute("DELETE FROM invoices WHERE id = ?1", params![invoice_id])?;
            self.conn.execute(
                "DELETE FROM xrechnung_party WHERE id = ?1",
                params![invoice_id],
            )?;
            Ok(())
        })?;
        Ok(())
    }

    /// Add a sentence to a draft's notes. A sentence already in the notes is
    /// not added again.
    pub fn append_draft_note(
        &self,
        invoice_id: &str,
        sentence: &str,
    ) -> Result<(), BillStoreError> {
        let inv = self.draft(invoice_id)?;
        let notes = match inv
            .notes
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
        {
            Some(n) if n.contains(sentence) => return Ok(()),
            Some(n) => format!("{n} {sentence}"),
            None => sentence.to_string(),
        };
        self.conn.execute(
            "UPDATE invoices SET notes = ?1 WHERE id = ?2",
            params![notes, invoice_id],
        )?;
        Ok(())
    }

    /// Net per line, tax once per rate on the net of that rate.
    fn recalculate_invoice_totals(&self, invoice_id: &str) -> Result<(), BillStoreError> {
        let items = self.get_items(invoice_id)?;
        let gross_mode: i64 = self.conn.query_row(
            "SELECT prices_gross FROM invoices WHERE id = ?1",
            params![invoice_id],
            |r| r.get(0),
        )?;
        let groups = tax_breakdown(&items, gross_mode != 0);
        let net: i64 = groups.iter().map(|g| g.net_cents).sum();
        let tax: i64 = groups.iter().map(|g| g.tax_cents).sum();
        let gross = net + tax;

        self.conn.execute(
            "UPDATE invoices SET net_cents = ?1, tax_cents = ?2, gross_cents = ?3 WHERE id = ?4",
            params![net, tax, gross, invoice_id],
        )?;
        Ok(())
    }

    /// Per-rate net and tax of one invoice.
    pub fn tax_breakdown(&self, invoice_id: &str) -> Result<Vec<TaxGroup>, BillStoreError> {
        let inv = self.get_invoice(invoice_id)?;
        Ok(tax_breakdown(
            &self.get_items(invoice_id)?,
            inv.prices_gross,
        ))
    }

    /// Change header fields of a draft: supply date or service period,
    /// customer kind, tax note, customer UID.
    pub fn set_draft_details(
        &self,
        invoice_id: &str,
        details: &DraftDetails,
    ) -> Result<Invoice, BillStoreError> {
        let inv = self.draft(invoice_id)?;
        let supply = details.supply_date.or(inv.supply_date);
        let from = details.service_from.or(inv.service_from);
        let to = details.service_to.or(inv.service_to);
        if let (Some(f), Some(t)) = (from, to) {
            if f > t {
                return Err(BillStoreError::Validation(
                    "service period starts after it ends".into(),
                ));
            }
        }
        let kind = match details.customer_kind.as_deref().map(str::trim) {
            None => inv.customer_kind.clone(),
            Some(k @ ("business" | "consumer")) => k.to_string(),
            Some(other) => {
                return Err(BillStoreError::Validation(format!(
                    "customer kind {other:?} is business or consumer"
                )))
            }
        };
        let note = match details.tax_note {
            None => inv.tax_note.clone(),
            Some(n) => n.map(|n| n.as_str().to_string()),
        };
        let uid = match &details.customer_uid {
            None => inv.customer_uid.clone(),
            Some(u) => u
                .as_deref()
                .map(str::trim)
                .filter(|u| !u.is_empty())
                .map(str::to_string),
        };
        let gross = details.prices_gross.unwrap_or(inv.prices_gross);
        self.conn.execute(
            "UPDATE invoices SET supply_date = ?1, service_from = ?2, service_to = ?3,
                    customer_kind = ?4, tax_note = ?5, customer_uid = ?6, prices_gross = ?7 WHERE id = ?8",
            params![
                supply.map(|d| d.to_string()),
                from.map(|d| d.to_string()),
                to.map(|d| d.to_string()),
                kind,
                note,
                uid,
                i64::from(gross),
                invoice_id
            ],
        )?;
        if gross != inv.prices_gross {
            self.recalculate_invoice_totals(invoice_id)?;
        }
        self.get_invoice(invoice_id)
    }

    /// The customer's address for a draft (kept as the XRechnung buyer party,
    /// whose reference and Peppol id stay as they are).
    pub fn set_customer_address(
        &self,
        invoice_id: &str,
        street: &str,
        postcode: &str,
        city: &str,
        country: &str,
    ) -> Result<(), BillStoreError> {
        let inv = self.draft(invoice_id)?;
        let old = self.get_xrechnung_party(invoice_id)?;
        let party = XrParty {
            name: inv.customer_name.clone(),
            street: street.trim().to_string(),
            city: city.trim().to_string(),
            postcode: postcode.trim().to_string(),
            country: country.trim().to_ascii_uppercase(),
            email: inv.customer_email.clone(),
            vat_id: inv.customer_uid.clone(),
            phone: old.as_ref().and_then(|p| p.phone.clone()),
            iban: inv.customer_iban.clone(),
            buyer_reference: old.as_ref().and_then(|p| p.buyer_reference.clone()),
            peppol_scheme: old.as_ref().and_then(|p| p.peppol_scheme.clone()),
            peppol_id: old.as_ref().and_then(|p| p.peppol_id.clone()),
        };
        self.save_xrechnung_party(invoice_id, &party)
    }

    /// Your company's § 11 UStG / § 14 UGB fields (see [`CompanyProfile`]).
    /// Legal form, seat, Firmenbuch and Kleinunternehmer flag from table `seller`.
    pub fn company_profile(&self) -> Result<CompanyProfile, BillStoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT legal_form, seat, register_number, register_court, kleinunternehmer
                 FROM seller WHERE id = 1",
                [],
                |r| {
                    Ok(CompanyProfile {
                        legal_form: r.get(0)?,
                        seat: r.get(1)?,
                        register_number: r.get(2)?,
                        register_court: r.get(3)?,
                        kleinunternehmer: r.get::<_, i64>(4)? != 0,
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
    }

    /// Store the legal fields in table `seller`; the address stays as it is.
    pub fn set_company_profile(&self, p: &CompanyProfile) -> Result<(), BillStoreError> {
        self.conn.execute(
            "INSERT INTO seller (id, legal_form, seat, register_number, register_court,
                kleinunternehmer, updated_at)
             VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET legal_form = excluded.legal_form, seat = excluded.seat,
                register_number = excluded.register_number,
                register_court = excluded.register_court,
                kleinunternehmer = excluded.kleinunternehmer, updated_at = excluded.updated_at",
            params![
                p.legal_form.trim(),
                p.seat.trim(),
                p.register_number.trim(),
                p.register_court.trim(),
                i64::from(p.kleinunternehmer),
                Utc::now().to_rfc3339()
            ],
        )?;
        Ok(())
    }

    /// Your company's address and contact as an XRechnung party, from table
    /// `seller`. None until a name or address is stored.
    fn seller_party(&self) -> Result<Option<XrParty>, BillStoreError> {
        let party = self
            .conn
            .query_row(
                "SELECT name, street, city, postcode, country, email, vat_id, phone, iban,
                        peppol_scheme, peppol_id
                 FROM seller WHERE id = 1",
                [],
                |row| {
                    Ok(XrParty {
                        name: row.get(0)?,
                        street: row.get(1)?,
                        city: row.get(2)?,
                        postcode: row.get(3)?,
                        country: row.get(4)?,
                        email: row.get(5)?,
                        vat_id: row.get(6)?,
                        phone: row.get(7)?,
                        iban: row.get(8)?,
                        buyer_reference: None,
                        peppol_scheme: row.get(9)?,
                        peppol_id: row.get(10)?,
                    })
                },
            )
            .optional()?;
        Ok(party.filter(|p| {
            !(blank(&p.name) && blank(&p.street) && blank(&p.city) && blank(&p.country))
        }))
    }

    /// Which country's invoice rules apply: your company's country in table
    /// `seller` (Austria when none is stored yet).
    pub fn invoice_rules(&self) -> Result<InvoiceRules, BillStoreError> {
        Ok(InvoiceRules::for_country(
            &self.seller_party()?.map(|p| p.country).unwrap_or_default(),
        ))
    }

    pub fn list_series(&self) -> Result<Vec<NumberSeries>, BillStoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, prefix, next_value, year_reset, year FROM number_series ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(NumberSeries {
                id: r.get(0)?,
                prefix: r.get(1)?,
                next_value: r.get(2)?,
                year_reset: r.get::<_, i64>(3)? != 0,
                year: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// A new number series (for example one per shop). Numbers already given
    /// out are never touched.
    pub fn create_series(
        &self,
        id: &str,
        prefix: &str,
        year_reset: bool,
    ) -> Result<NumberSeries, BillStoreError> {
        let id = id.trim();
        let prefix = prefix.trim();
        let ok = |s: &str| {
            !s.is_empty()
                && s.len() <= 12
                && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        };
        if !ok(id) || !ok(prefix) || id == SERIES_LEGACY {
            return Err(BillStoreError::Validation(
                "series id and prefix: 1-12 letters, digits or '-' (LEGACY is reserved)".into(),
            ));
        }
        self.conn.execute(
            "INSERT INTO number_series (id, prefix, next_value, year_reset, year) VALUES (?1, ?2, 1, ?3, NULL)",
            params![id, prefix, i64::from(year_reset)],
        )?;
        Ok(NumberSeries {
            id: id.to_string(),
            prefix: prefix.to_string(),
            next_value: 1,
            year_reset,
            year: None,
        })
    }

    /// Take the next number of `series` for an invoice dated in `year`.
    /// Call inside the issuing transaction so a rollback leaves no gap.
    fn take_number(&self, series: &str, year: i32) -> Result<String, BillStoreError> {
        let row: Option<(String, i64, i64, Option<i32>)> = self
            .conn
            .query_row(
                "SELECT prefix, next_value, year_reset, year FROM number_series WHERE id = ?1",
                params![series],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((prefix, next, year_reset, stored_year)) = row else {
            return Err(BillStoreError::Validation(format!(
                "unknown number series {series:?}"
            )));
        };
        let yearly = year_reset != 0;
        let value = if yearly && stored_year != Some(year) {
            1
        } else {
            next
        };
        if yearly {
            if let Some(stored) = stored_year {
                if year < stored {
                    return Err(BillStoreError::Validation(format!(
                        "series {series} already runs in {stored}; an invoice dated {year} cannot get a number"
                    )));
                }
            }
        }
        self.conn.execute(
            "UPDATE number_series SET next_value = ?1, year = ?2 WHERE id = ?3",
            params![
                value + 1,
                if yearly { Some(year) } else { stored_year },
                series
            ],
        )?;
        Ok(if yearly {
            format!("{prefix}-{year}-{value:05}")
        } else {
            format!("{prefix}-{value:05}")
        })
    }

    /// Everything a draft still lacks before it can be issued under § 11 UStG,
    /// as readable sentences. Empty means ready.
    pub fn issue_problems(&self, invoice_id: &str) -> Result<Vec<String>, BillStoreError> {
        let inv = self.get_invoice(invoice_id)?;
        let items = self.get_items(invoice_id)?;
        let seller = self.get_xrechnung_party("seller")?;
        let buyer = self.get_xrechnung_party(invoice_id)?;
        let profile = self.company_profile()?;
        Ok(issue_problems(
            &inv,
            &items,
            seller.as_ref(),
            buyer.as_ref(),
            &profile,
            self.invoice_rules()?,
        ))
    }

    /// Non-blocking warnings for a draft (cross-border VAT, rules not
    /// implemented for your country, retention profile). Issuing is still
    /// allowed; see [`issue_warnings`].
    pub fn issue_warnings(&self, invoice_id: &str) -> Result<Vec<String>, BillStoreError> {
        let inv = self.get_invoice(invoice_id)?;
        let items = self.get_items(invoice_id)?;
        let seller = self.get_xrechnung_party("seller")?;
        let buyer = self.get_xrechnung_party(invoice_id)?;
        Ok(issue_warnings(
            &inv,
            &items,
            seller.as_ref(),
            buyer.as_ref(),
            &self.company_profile()?,
            self.invoice_rules()?,
            self.company_country()?,
        ))
    }

    /// Issue a draft: check the § 11 UStG fields, take the next number of
    /// the series, freeze seller and customer, stamp the retention date, all
    /// in one transaction. From then on the invoice is locked.
    pub fn issue_invoice(&self, id: &str, opts: &IssueOptions) -> Result<Invoice, BillStoreError> {
        self.atomic(|| {
            let mut inv = self.draft(id)?;
            if inv.is_storno() {
                return Err(BillStoreError::Validation(
                    "a Storno is issued by cancel_invoice".into(),
                ));
            }
            if let Some(date) = opts.issue_date {
                let terms = inv.due_date.signed_duration_since(inv.issue_date);
                inv.issue_date = date;
                inv.due_date = date + terms;
                self.conn.execute(
                    "UPDATE invoices SET issue_date = ?1, due_date = ?2 WHERE id = ?3",
                    params![inv.issue_date.to_string(), inv.due_date.to_string(), id],
                )?;
            }
            let profile = self.company_profile()?;
            if profile.kleinunternehmer && inv.tax_note.is_none() {
                inv.tax_note = Some(TaxNote::Kleinunternehmer.as_str().to_string());
                self.conn.execute(
                    "UPDATE invoices SET tax_note = ?1 WHERE id = ?2",
                    params![inv.tax_note, id],
                )?;
            }
            let items = self.get_items(id)?;
            let seller = self.get_xrechnung_party("seller")?;
            let buyer = self.get_xrechnung_party(id)?;
            let rules = self.invoice_rules()?;
            let problems = issue_problems(
                &inv,
                &items,
                seller.as_ref(),
                buyer.as_ref(),
                &profile,
                rules,
            );
            if !problems.is_empty() {
                return Err(BillStoreError::Validation(format!(
                    "cannot issue {id}: {}",
                    problems.join("; ")
                )));
            }
            let series = opts
                .series
                .clone()
                .unwrap_or_else(|| SERIES_INVOICE.to_string());
            self.issue_in_series(&inv, &series, seller.as_ref(), buyer.as_ref(), &profile)?;
            Ok(())
        })?;
        self.get_invoice(id)
    }

    /// Number, snapshots, status and retention for a draft that passed its
    /// checks. Runs inside the caller's transaction.
    fn issue_in_series(
        &self,
        inv: &Invoice,
        series: &str,
        seller: Option<&XrParty>,
        buyer: Option<&XrParty>,
        profile: &CompanyProfile,
    ) -> Result<(), BillStoreError> {
        if series == SERIES_LEGACY {
            return Err(BillStoreError::Validation(
                "LEGACY is not a series for new numbers".into(),
            ));
        }
        let last: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT number, issue_date FROM invoices
                 WHERE series = ?1 AND number IS NOT NULL
                 ORDER BY issue_date DESC, number DESC LIMIT 1",
                params![series],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((number, date)) = last {
            if inv.issue_date.to_string() < date {
                return Err(BillStoreError::Validation(format!(
                    "invoice date {} is before {number} of {date} in series {series}; numbers must follow the dates",
                    inv.issue_date
                )));
            }
        }
        let number = self.take_number(series, inv.issue_date.year())?;
        let seller_snapshot = serde_json::to_string(&serde_json::json!({
            "party": seller.map(party_json),
            "profile": profile,
        }))?;
        let buyer_snapshot = serde_json::to_string(&serde_json::json!({
            "name": inv.customer_name,
            "party": buyer.map(party_json),
            "uid": inv.customer_uid,
        }))?;
        let until = self
            .company_country()?
            .retention_until(inv.issue_date, false)?;
        let n = self.conn.execute(
            "UPDATE invoices SET number = ?1, series = ?2, issued_at = ?3, seller_snapshot = ?4,
                    buyer_snapshot = ?5, retention_until = ?6, status = 'issued'
             WHERE id = ?7 AND status = 'draft'",
            params![
                number,
                series,
                Utc::now().to_rfc3339(),
                seller_snapshot,
                buyer_snapshot,
                until.to_string(),
                inv.id
            ],
        )?;
        if n != 1 {
            return Err(BillStoreError::Locked(format!(
                "invoice {} is no longer a draft",
                inv.id
            )));
        }
        Ok(())
    }

    /// Cancel an issued invoice with a Storno: a new document in series `GS`
    /// with the negated lines, pointing at the original. The original stays as
    /// it was, marked canceled. A draft is just set to canceled.
    pub fn cancel_invoice(
        &self,
        id: &str,
        reason: &str,
        actor: &str,
        storno_date: Option<NaiveDate>,
    ) -> Result<Invoice, BillStoreError> {
        Self::check_actor_reason(actor, reason)?;
        let orig = self.get_invoice(id)?;
        if orig.is_storno() {
            return Err(BillStoreError::Validation(
                "a Storno cannot itself be canceled".into(),
            ));
        }
        match orig.status {
            InvoiceStatus::Draft => {
                self.conn.execute(
                    "UPDATE invoices SET status = 'canceled' WHERE id = ?1",
                    params![id],
                )?;
                self.log_retention(actor, "draft_canceled", Some(id), reason)?;
                return self.get_invoice(id);
            }
            InvoiceStatus::Canceled => {
                return Err(BillStoreError::InvalidStatus(format!(
                    "invoice {} is already canceled",
                    orig.display_number()
                )))
            }
            _ => {}
        }
        let storno_id = self.atomic(|| {
            let date = storno_date.unwrap_or_else(|| Utc::now().date_naive()).max(orig.issue_date);
            let mut storno_id = format!("{id}-STORNO");
            let mut n = 2;
            while self.get_invoice(&storno_id).is_ok() {
                storno_id = format!("{id}-STORNO{n}");
                n += 1;
            }
            let orig_number = orig.display_number().to_string();
            let note = format!(
                "Storno zu Rechnung {orig_number} vom {}. Grund: {}",
                orig.issue_date.format("%d.%m.%Y"),
                reason.trim()
            );
            self.conn.execute(
                &format!(
                    "INSERT INTO invoices (id, customer_id, customer_name, customer_email, customer_uid,
                        customer_iban, customer_bic, status, issue_date, due_date, currency, net_cents,
                        tax_cents, gross_cents, notes, created_at, doc_type, cancels, supply_date,
                        service_from, service_to, customer_kind, tax_note, prices_gross)
                     SELECT ?1, customer_id, customer_name, customer_email, customer_uid, customer_iban,
                        customer_bic, 'draft', ?2, ?2, currency, 0, 0, 0, ?3, ?4, '{DOC_STORNO}', id,
                        supply_date, service_from, service_to, customer_kind, tax_note, prices_gross
                     FROM invoices WHERE id = ?5"
                ),
                params![storno_id, date.to_string(), note, Utc::now().to_rfc3339(), id],
            )?;
            for it in self.get_items(id)? {
                self.add_item(
                    &storno_id,
                    &it.description,
                    -it.quantity,
                    it.unit_price_cents,
                    it.tax_rate,
                )?;
            }
            // Customer and seller as frozen on the original.
            let buyer = self.get_xrechnung_party(id)?;
            if let Some(b) = &buyer {
                self.save_xrechnung_party(&storno_id, b)?;
            }
            let seller = self.get_xrechnung_party("seller")?;
            let profile = self.company_profile()?;
            let storno = self.get_invoice(&storno_id)?;
            self.issue_in_series(&storno, SERIES_STORNO, seller.as_ref(), buyer.as_ref(), &profile)?;
            self.conn.execute(
                "UPDATE invoices SET status = 'canceled', canceled_by = ?1 WHERE id = ?2",
                params![storno_id, id],
            )?;
            // The Storno is issued (numbered, locked, exportable) but is not a
            // receivable: status `canceled` keeps it, and the original, out of
            // every `status IN ('issued', 'overdue')` sum, including readers
            // that do not know the doc_type column.
            self.conn.execute(
                "UPDATE invoices SET status = 'canceled' WHERE id = ?1",
                params![storno_id],
            )?;
            self.log_retention(actor, "storno", Some(id), reason)?;
            Ok(storno_id)
        })?;
        self.get_invoice(&storno_id)
    }

    /// A new draft with the header, lines and customer address of `id`, for a
    /// corrected invoice after a Storno.
    pub fn copy_as_draft(&self, id: &str, new_id: &str) -> Result<Invoice, BillStoreError> {
        let src = self.get_invoice(id)?;
        if src.is_storno() {
            return Err(BillStoreError::Validation(
                "copy the original, not the Storno".into(),
            ));
        }
        let today = Utc::now().date_naive();
        let terms = src.due_date.signed_duration_since(src.issue_date);
        self.atomic(|| {
            self.create_invoice(
                new_id,
                &src.customer_id,
                &src.customer_name,
                &src.customer_email,
                src.customer_uid.as_deref(),
                src.customer_iban.as_deref(),
                src.customer_bic.as_deref(),
                today,
                today + terms,
                src.notes.as_deref(),
            )?;
            self.conn.execute(
                "UPDATE invoices SET supply_date = ?1, service_from = ?2, service_to = ?3,
                        customer_kind = ?4, tax_note = ?5, prices_gross = ?6 WHERE id = ?7",
                params![
                    src.supply_date.map(|d| d.to_string()),
                    src.service_from.map(|d| d.to_string()),
                    src.service_to.map(|d| d.to_string()),
                    src.customer_kind,
                    src.tax_note,
                    i64::from(src.prices_gross),
                    new_id
                ],
            )?;
            for it in self.get_items(id)? {
                self.add_item(
                    new_id,
                    &it.description,
                    it.quantity,
                    it.unit_price_cents,
                    it.tax_rate,
                )?;
            }
            if let Some(b) = self.get_xrechnung_party(id)? {
                self.save_xrechnung_party(new_id, &b)?;
            }
            Ok(())
        })?;
        self.get_invoice(new_id)
    }

    pub fn get_invoice(&self, id: &str) -> Result<Invoice, BillStoreError> {
        let sql = format!("SELECT {INVOICE_COLUMNS} FROM invoices WHERE id = ?1");
        self.conn
            .query_row(&sql, params![id], Self::row_to_invoice)
            .optional()?
            .ok_or_else(|| BillStoreError::NotFound(id.to_string()))
    }

    /// The invoice with this number (`RE-2026-00001`) or, failing that, this id.
    pub fn find_invoice(&self, number_or_id: &str) -> Result<Invoice, BillStoreError> {
        let sql = format!(
            "SELECT {INVOICE_COLUMNS} FROM invoices WHERE number = ?1 ORDER BY series LIMIT 1"
        );
        match self
            .conn
            .query_row(&sql, params![number_or_id], Self::row_to_invoice)
            .optional()?
        {
            Some(inv) => Ok(inv),
            None => self.get_invoice(number_or_id),
        }
    }

    pub fn list_invoices(
        &self,
        status: Option<InvoiceStatus>,
    ) -> Result<Vec<Invoice>, BillStoreError> {
        let mut sql = format!("SELECT {INVOICE_COLUMNS} FROM invoices");
        if status.is_some() {
            sql.push_str(" WHERE status = ?1");
        }
        sql.push_str(" ORDER BY issue_date DESC, id DESC");

        let mut stmt = self.conn.prepare(&sql)?;
        let mut out = Vec::new();
        if let Some(st) = status {
            let rows = stmt.query_map(params![st.as_str()], Self::row_to_invoice)?;
            for r in rows {
                out.push(r?);
            }
        } else {
            let rows = stmt.query_map([], Self::row_to_invoice)?;
            for r in rows {
                out.push(r?);
            }
        }
        Ok(out)
    }

    fn row_to_invoice(row: &rusqlite::Row) -> Result<Invoice, rusqlite::Error> {
        let status_str: String = row.get(7)?;
        let status = InvoiceStatus::from_str_opt(&status_str).unwrap_or(InvoiceStatus::Draft);
        let issue_str: String = row.get(8)?;
        let due_str: String = row.get(9)?;
        let created_str: String = row.get(15)?;

        let issue_date = NaiveDate::parse_from_str(&issue_str, "%Y-%m-%d")
            .unwrap_or_else(|_| NaiveDate::from_ymd_opt(2026, 1, 1).unwrap_or_default());
        let due_date = NaiveDate::parse_from_str(&due_str, "%Y-%m-%d")
            .unwrap_or_else(|_| NaiveDate::from_ymd_opt(2026, 1, 1).unwrap_or_default());
        let created_at = DateTime::parse_from_rfc3339(&created_str)
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(|_| Utc::now());
        let date = |i: usize| -> Result<Option<NaiveDate>, rusqlite::Error> {
            let raw: Option<String> = row.get(i)?;
            Ok(raw
                .as_deref()
                .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()))
        };
        let legal_hold: i64 = row.get(17)?;
        let issued_at: Option<String> = row.get(20)?;
        let issued_at = issued_at
            .as_deref()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&Utc));

        Ok(Invoice {
            id: row.get(0)?,
            customer_id: row.get(1)?,
            customer_name: row.get(2)?,
            customer_email: row.get(3)?,
            customer_uid: row.get(4)?,
            customer_iban: row.get(5)?,
            customer_bic: row.get(6)?,
            status,
            issue_date,
            due_date,
            currency: row.get(10)?,
            net_cents: row.get(11)?,
            tax_cents: row.get(12)?,
            gross_cents: row.get(13)?,
            notes: row.get(14)?,
            created_at,
            retention_until: date(16)?,
            legal_hold: legal_hold != 0,
            number: row.get(18)?,
            series: row.get(19)?,
            issued_at,
            doc_type: row.get(21)?,
            cancels: row.get(22)?,
            canceled_by: row.get(23)?,
            supply_date: date(24)?,
            service_from: date(25)?,
            service_to: date(26)?,
            customer_kind: row.get(27)?,
            tax_note: row.get(28)?,
            prices_gross: row.get::<_, i64>(29)? != 0,
        })
    }

    /// Payment status of an issued invoice: issued, paid, overdue.
    /// Issuing goes through [`BillStore::issue_invoice`], canceling through
    /// [`BillStore::cancel_invoice`] (a draft may simply be canceled here).
    pub fn update_status(&self, id: &str, new_status: InvoiceStatus) -> Result<(), BillStoreError> {
        use InvoiceStatus::*;
        let current = self.get_invoice(id)?;
        if current.is_storno() {
            return Err(BillStoreError::InvalidStatus(
                "a Storno has no payment status".into(),
            ));
        }
        let ok = matches!(
            (current.status, new_status),
            (Issued | Paid | Overdue, Issued | Paid | Overdue) | (Draft, Canceled)
        );
        if !ok {
            let hint = match new_status {
                Issued => "issue a draft with issue_invoice",
                Canceled => "cancel an issued invoice with cancel_invoice (Storno)",
                Draft => "an issued invoice never goes back to draft",
                Paid | Overdue => "only an issued invoice can be paid or overdue",
            };
            return Err(BillStoreError::InvalidStatus(format!(
                "{} -> {} is not allowed: {hint}",
                current.status.as_str(),
                new_status.as_str()
            )));
        }
        self.conn.execute(
            "UPDATE invoices SET status = ?1 WHERE id = ?2",
            params![new_status.as_str(), id],
        )?;
        Ok(())
    }

    // ---------- retention (GoBD/BAO) ----------

    fn check_actor_reason(actor: &str, reason: &str) -> Result<(), BillStoreError> {
        if actor.trim().is_empty() {
            return Err(BillStoreError::Validation("actor is empty".into()));
        }
        if actor.chars().count() > 120 {
            return Err(BillStoreError::Validation(
                "actor longer than 120 characters".into(),
            ));
        }
        if reason.trim().is_empty() {
            return Err(BillStoreError::Validation("reason is empty".into()));
        }
        if reason.chars().count() > 500 {
            return Err(BillStoreError::Validation(
                "reason longer than 500 characters".into(),
            ));
        }
        Ok(())
    }

    fn log_retention(
        &self,
        actor: &str,
        event: &str,
        invoice_id: Option<&str>,
        reason: &str,
    ) -> Result<(), BillStoreError> {
        self.conn.execute(
            "INSERT INTO retention_events (ts, actor, event, invoice_id, reason) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                Utc::now().to_rfc3339(),
                actor.trim(),
                event,
                invoice_id,
                reason.trim()
            ],
        )?;
        Ok(())
    }

    pub fn set_legal_hold(
        &self,
        id: &str,
        actor: &str,
        reason: &str,
    ) -> Result<BillRetentionStatus, BillStoreError> {
        Self::check_actor_reason(actor, reason)?;
        self.get_invoice(id)?;
        self.conn.execute(
            "UPDATE invoices SET legal_hold = 1 WHERE id = ?1",
            params![id],
        )?;
        self.log_retention(actor, "hold", Some(id), reason)?;
        self.retention_status(id)
    }

    pub fn release_legal_hold(
        &self,
        id: &str,
        actor: &str,
        reason: &str,
    ) -> Result<BillRetentionStatus, BillStoreError> {
        Self::check_actor_reason(actor, reason)?;
        self.get_invoice(id)?;
        self.conn.execute(
            "UPDATE invoices SET legal_hold = 0 WHERE id = ?1",
            params![id],
        )?;
        self.log_retention(actor, "release", Some(id), reason)?;
        self.retention_status(id)
    }

    pub fn retention_status(&self, id: &str) -> Result<BillRetentionStatus, BillStoreError> {
        let inv = self.get_invoice(id)?;
        Ok(Self::status_of(&inv))
    }

    fn status_of(inv: &Invoice) -> BillRetentionStatus {
        let today = Utc::now().date_naive();
        let (locked, reason) = match inv.retention_until {
            None => (
                false,
                "draft, not yet a Beleg; retention starts at issue".to_string(),
            ),
            Some(until) if inv.legal_hold => {
                (true, format!("legal hold active; locked until {until}"))
            }
            Some(until) if today <= until => (true, format!("retention runs until {until}")),
            Some(_) => (
                false,
                "retention expired; invoice is kept for the audit trail".to_string(),
            ),
        };
        BillRetentionStatus {
            invoice_id: inv.id.clone(),
            retention_until: inv.retention_until.map(|d| d.to_string()),
            legal_hold: inv.legal_hold,
            locked,
            reason,
        }
    }

    /// Refuse any deletion while retention runs or a hold is set.
    /// Drafts (no retention date yet) are deletable; issued invoices are
    /// kept for the audit trail even after expiry.
    pub fn purge_check(&self, id: &str) -> Result<BillRetentionStatus, BillStoreError> {
        let st = self.retention_status(id)?;
        if st.locked {
            let until = st.retention_until.clone().unwrap_or_default();
            return Err(BillStoreError::RetentionLocked {
                until,
                reason: format!("invoice {id} is locked: {}", st.reason),
            });
        }
        Ok(st)
    }

    pub fn retention_summary(&self) -> Result<RetentionSummary, BillStoreError> {
        let locked: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM invoices WHERE legal_hold = 1 OR (retention_until IS NOT NULL AND date('now') <= retention_until)",
            [],
            |r| r.get(0),
        )?;
        let holds: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM invoices WHERE legal_hold = 1",
            [],
            |r| r.get(0),
        )?;
        let expired: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM invoices WHERE legal_hold = 0 AND retention_until IS NOT NULL AND retention_until < date('now')",
            [],
            |r| r.get(0),
        )?;
        Ok(RetentionSummary {
            locked,
            legal_holds: holds,
            expired_not_deleted: expired,
        })
    }

    pub fn get_items(&self, invoice_id: &str) -> Result<Vec<InvoiceItem>, BillStoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, invoice_id, position, description, quantity, unit_price_cents, tax_rate, total_cents
             FROM invoice_items WHERE invoice_id = ?1 ORDER BY position ASC",
        )?;

        let rows = stmt.query_map(params![invoice_id], |row| {
            Ok(InvoiceItem {
                id: row.get(0)?,
                invoice_id: row.get(1)?,
                position: row.get(2)?,
                description: row.get(3)?,
                quantity: row.get(4)?,
                unit_price_cents: row.get(5)?,
                tax_rate: row.get(6)?,
                total_cents: row.get(7)?,
            })
        })?;

        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn create_subscription(
        &self,
        id: &str,
        customer_id: &str,
        plan_name: &str,
        interval_months: i32,
        amount_cents: i64,
        next_billing_date: NaiveDate,
    ) -> Result<Subscription, BillStoreError> {
        let sub = Subscription {
            id: id.to_string(),
            customer_id: customer_id.to_string(),
            plan_name: plan_name.to_string(),
            interval_months,
            amount_cents,
            next_billing_date,
            status: "active".to_string(),
        };

        self.conn.execute(
            "INSERT INTO subscriptions (id, customer_id, plan_name, interval_months, amount_cents, next_billing_date, status)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                sub.id,
                sub.customer_id,
                sub.plan_name,
                sub.interval_months,
                sub.amount_cents,
                sub.next_billing_date.to_string(),
                sub.status
            ],
        )?;

        Ok(sub)
    }

    pub fn list_subscriptions(&self) -> Result<Vec<Subscription>, BillStoreError> {
        let mut stmt = self.conn.prepare("SELECT id, customer_id, plan_name, interval_months, amount_cents, next_billing_date, status FROM subscriptions")?;
        let rows = stmt.query_map([], |row| {
            let next_str: String = row.get(5)?;
            let next_billing_date = NaiveDate::parse_from_str(&next_str, "%Y-%m-%d")
                .unwrap_or_else(|_| NaiveDate::from_ymd_opt(2026, 1, 1).unwrap_or_default());
            Ok(Subscription {
                id: row.get(0)?,
                customer_id: row.get(1)?,
                plan_name: row.get(2)?,
                interval_months: row.get(3)?,
                amount_cents: row.get(4)?,
                next_billing_date,
                status: row.get(6)?,
            })
        })?;

        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn stats(&self) -> Result<BillStats, BillStoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT 
                COUNT(*),
                COALESCE(SUM(net_cents), 0),
                COALESCE(SUM(tax_cents), 0),
                COALESCE(SUM(gross_cents), 0),
                COALESCE(SUM(CASE WHEN status = 'paid' THEN gross_cents ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN status = 'overdue' THEN gross_cents ELSE 0 END), 0)
             FROM invoices",
        )?;

        let (
            total_invoices,
            total_net_cents,
            total_tax_cents,
            total_gross_cents,
            paid_gross_cents,
            overdue_gross_cents,
        ) = stmt.query_row([], |row| {
            Ok((
                row.get::<_, i64>(0)? as usize,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })?;

        let mut sub_stmt = self.conn.prepare(
            "SELECT COALESCE(SUM(CASE WHEN interval_months = 1 THEN amount_cents WHEN interval_months = 12 THEN amount_cents / 12 ELSE amount_cents END), 0)
             FROM subscriptions WHERE status = 'active'"
        )?;
        let mrr_cents: i64 = sub_stmt.query_row([], |row| row.get(0))?;

        Ok(BillStats {
            total_invoices,
            total_net_cents,
            total_tax_cents,
            total_gross_cents,
            paid_gross_cents,
            overdue_gross_cents,
            mrr_cents,
        })
    }

    /// The invoice rules of the seller on this invoice: the country frozen at
    /// issue, or your company's current country for a draft.
    pub fn rules_for(&self, inv: &Invoice) -> Result<InvoiceRules, BillStoreError> {
        Ok(InvoiceRules::for_country(
            &self
                .seller_for(inv)?
                .0
                .map(|p| p.country)
                .unwrap_or_default(),
        ))
    }

    /// Seller party and company profile as frozen at issue (current ones for a
    /// draft or a legacy invoice without snapshot).
    pub fn seller_for(
        &self,
        inv: &Invoice,
    ) -> Result<(Option<XrParty>, CompanyProfile), BillStoreError> {
        let snap: Option<String> = self.conn.query_row(
            "SELECT seller_snapshot FROM invoices WHERE id = ?1",
            params![inv.id],
            |r| r.get(0),
        )?;
        if let Some(v) = snap.and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()) {
            let party = v.get("party").and_then(party_from_json);
            let profile = v
                .get("profile")
                .and_then(|p| serde_json::from_value(p.clone()).ok())
                .unwrap_or_default();
            return Ok((party, profile));
        }
        Ok((self.get_xrechnung_party("seller")?, self.company_profile()?))
    }

    /// Customer party as frozen at issue (current one for a draft).
    pub fn buyer_for(&self, inv: &Invoice) -> Result<Option<XrParty>, BillStoreError> {
        let snap: Option<String> = self.conn.query_row(
            "SELECT buyer_snapshot FROM invoices WHERE id = ?1",
            params![inv.id],
            |r| r.get(0),
        )?;
        if let Some(v) = snap.and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()) {
            return Ok(v.get("party").and_then(party_from_json));
        }
        self.get_xrechnung_party(&inv.id)
    }

    /// The issued invoice for an export; drafts are not invoices yet.
    fn issued_for_export(&self, invoice_id: &str, what: &str) -> Result<Invoice, BillStoreError> {
        let inv = self.find_invoice(invoice_id)?;
        if inv.status == InvoiceStatus::Draft || inv.number.is_none() {
            return Err(BillStoreError::Validation(format!(
                "{what} needs an issued invoice; {invoice_id} is still a draft"
            )));
        }
        Ok(inv)
    }

    /// ebInterface 6.1 (AUSTRIAPRO) for B2B and e-Rechnung an den Bund.
    /// A Storno is a `CreditMemo` with `CancelledOriginalDocument`.
    pub fn export_ebinterface(&self, invoice_id: &str) -> Result<String, BillStoreError> {
        let inv = self.issued_for_export(invoice_id, "ebInterface")?;
        let items = self.get_items(&inv.id)?;
        let groups = tax_breakdown(&items, inv.prices_gross);
        let (seller, profile) = self.seller_for(&inv)?;
        let seller = seller.ok_or_else(|| {
            BillStoreError::Validation("ebInterface needs your company (seller)".into())
        })?;
        let buyer = self.buyer_for(&inv)?;
        let note = inv.tax_note.as_deref().and_then(|n| TaxNote::parse(n).ok());
        let category = |bp: i64| -> &'static str {
            match (bp, note) {
                (0, Some(n)) => n.vat_category(),
                (0, None) => "Z",
                (2000, _) => "S",
                _ => "AA",
            }
        };
        let number = inv.display_number().to_string();
        let mut x = String::new();
        x.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        x.push_str(&format!(
            "<Invoice xmlns=\"http://www.ebinterface.at/schema/6p1/\" GeneratingSystem=\"BillCraft {}\" DocumentType=\"{}\" InvoiceCurrency=\"{}\" Language=\"de\">\n",
            env!("CARGO_PKG_VERSION"),
            if inv.is_storno() { "CreditMemo" } else { "Invoice" },
            xml_escape(&inv.currency)
        ));
        x.push_str(&format!(
            "  <InvoiceNumber>{}</InvoiceNumber>\n",
            xml_escape(&number)
        ));
        x.push_str(&format!(
            "  <InvoiceDate>{}</InvoiceDate>\n",
            inv.issue_date
        ));
        if let Some(orig_id) = &inv.cancels {
            let orig = self.get_invoice(orig_id)?;
            x.push_str("  <CancelledOriginalDocument>\n");
            x.push_str(&format!(
                "    <InvoiceNumber>{}</InvoiceNumber>\n",
                xml_escape(orig.display_number())
            ));
            x.push_str(&format!(
                "    <InvoiceDate>{}</InvoiceDate>\n",
                orig.issue_date
            ));
            x.push_str("    <DocumentType>Invoice</DocumentType>\n");
            x.push_str("  </CancelledOriginalDocument>\n");
        }
        match (inv.service_from, inv.service_to, inv.supply_date) {
            (Some(f), Some(t), _) => x.push_str(&format!(
                "  <Delivery>\n    <Period>\n      <FromDate>{f}</FromDate>\n      <ToDate>{t}</ToDate>\n    </Period>\n  </Delivery>\n"
            )),
            (_, _, Some(d)) => x.push_str(&format!("  <Delivery>\n    <Date>{d}</Date>\n  </Delivery>\n")),
            _ => {}
        }
        // Biller
        x.push_str("  <Biller>\n");
        x.push_str(&format!(
            "    <VATIdentificationNumber>{}</VATIdentificationNumber>\n",
            xml_escape(seller.vat_id.as_deref().unwrap_or("00000000"))
        ));
        if !profile.register_number.trim().is_empty() {
            x.push_str(&format!(
                "    <FurtherIdentification IdentificationType=\"FBNR\">{}</FurtherIdentification>\n",
                xml_escape(profile.register_number.trim())
            ));
        }
        if !profile.register_court.trim().is_empty() {
            x.push_str(&format!(
                "    <FurtherIdentification IdentificationType=\"FBG\">{}</FurtherIdentification>\n",
                xml_escape(profile.register_court.trim())
            ));
        }
        x.push_str(&eb_address(&seller, "    "));
        x.push_str("  </Biller>\n");
        // InvoiceRecipient
        x.push_str("  <InvoiceRecipient>\n");
        x.push_str(&format!(
            "    <VATIdentificationNumber>{}</VATIdentificationNumber>\n",
            xml_escape(inv.customer_uid.as_deref().unwrap_or("00000000"))
        ));
        let recipient = match &buyer {
            Some(b) => b.clone(),
            None => XrParty {
                name: inv.customer_name.clone(),
                street: String::new(),
                city: String::new(),
                postcode: String::new(),
                country: String::new(),
                email: inv.customer_email.clone(),
                vat_id: None,
                phone: None,
                iban: None,
                buyer_reference: None,
                peppol_scheme: None,
                peppol_id: None,
            },
        };
        if let Some(r) = recipient
            .buyer_reference
            .as_deref()
            .filter(|r| !r.trim().is_empty())
        {
            x.push_str(&format!(
                "    <OrderReference>\n      <OrderID>{}</OrderID>\n    </OrderReference>\n",
                xml_escape(r)
            ));
        }
        x.push_str(&eb_address(&recipient, "    "));
        x.push_str(&format!(
            "    <BillersInvoiceRecipientID>{}</BillersInvoiceRecipientID>\n",
            xml_escape(&inv.customer_id)
        ));
        x.push_str("  </InvoiceRecipient>\n");
        // Details
        x.push_str("  <Details>\n    <ItemList>\n");
        let nets = line_nets(&items, inv.prices_gross);
        for (it, net) in items.iter().zip(nets.iter().copied()) {
            let bp = rate_bp(it.tax_rate);
            let g = TaxGroup {
                rate_bp: bp,
                net_cents: 0,
                tax_cents: 0,
            };
            x.push_str("      <ListLineItem>\n");
            x.push_str(&format!(
                "        <PositionNumber>{}</PositionNumber>\n",
                it.position
            ));
            x.push_str(&format!(
                "        <Description>{}</Description>\n",
                xml_escape(&it.description)
            ));
            x.push_str(&format!(
                "        <Quantity Unit=\"C62\">{:.4}</Quantity>\n",
                it.quantity
            ));
            x.push_str(&format!(
                "        <UnitPrice>{}</UnitPrice>\n",
                unit_net_price(it, net, 4)
            ));
            x.push_str(&format!(
                "        <TaxItem>\n          <TaxableAmount>{}</TaxableAmount>\n          <TaxPercent TaxCategoryCode=\"{}\">{}</TaxPercent>\n        </TaxItem>\n",
                money(net),
                category(bp),
                g.percent_text()
            ));
            x.push_str(&format!(
                "        <LineItemAmount>{}</LineItemAmount>\n",
                money(net)
            ));
            x.push_str("      </ListLineItem>\n");
        }
        x.push_str("    </ItemList>\n  </Details>\n");
        // Tax
        x.push_str("  <Tax>\n");
        for g in &groups {
            x.push_str("    <TaxItem>\n");
            x.push_str(&format!(
                "      <TaxableAmount>{}</TaxableAmount>\n",
                money(g.net_cents)
            ));
            x.push_str(&format!(
                "      <TaxPercent TaxCategoryCode=\"{}\">{}</TaxPercent>\n",
                category(g.rate_bp),
                g.percent_text()
            ));
            x.push_str(&format!(
                "      <TaxAmount>{}</TaxAmount>\n",
                money(g.tax_cents)
            ));
            if g.rate_bp == 0 {
                if let Some(n) = note {
                    x.push_str(&format!(
                        "      <Comment>{}</Comment>\n",
                        xml_escape(n.printed_text_for(self.rules_for(&inv)?))
                    ));
                }
            }
            x.push_str("    </TaxItem>\n");
        }
        x.push_str("  </Tax>\n");
        x.push_str(&format!(
            "  <TotalGrossAmount>{}</TotalGrossAmount>\n",
            money(inv.gross_cents)
        ));
        x.push_str(&format!(
            "  <PayableAmount>{}</PayableAmount>\n",
            money(inv.gross_cents)
        ));
        if let Some(iban) = seller.iban.as_deref().filter(|i| !i.trim().is_empty()) {
            if !inv.is_storno() {
                let iban = checked_iban(iban, "seller")?;
                x.push_str("  <PaymentMethod>\n    <UniversalBankTransaction>\n      <BeneficiaryAccount>\n");
                x.push_str(&format!("        <IBAN>{}</IBAN>\n", xml_escape(&iban)));
                x.push_str("      </BeneficiaryAccount>\n");
                x.push_str(&format!(
                    "      <PaymentReference>{}</PaymentReference>\n",
                    xml_escape(&number)
                ));
                x.push_str("    </UniversalBankTransaction>\n  </PaymentMethod>\n");
            }
        }
        if !inv.is_storno() {
            x.push_str(&format!(
                "  <PaymentConditions>\n    <DueDate>{}</DueDate>\n  </PaymentConditions>\n",
                inv.due_date
            ));
        }
        if let Some(c) = inv.notes.as_deref().filter(|c| !c.trim().is_empty()) {
            x.push_str(&format!("  <Comment>{}</Comment>\n", xml_escape(c)));
        }
        x.push_str("</Invoice>\n");
        Ok(x)
    }

    /// A printable invoice (HTML, A4) with the § 11 UStG fields. Drafts carry
    /// a large ENTWURF mark and no number. Print it to PDF from any browser.
    pub fn export_html(&self, invoice_id: &str) -> Result<String, BillStoreError> {
        let inv = self.find_invoice(invoice_id)?;
        let items = self.get_items(&inv.id)?;
        let groups = tax_breakdown(&items, inv.prices_gross);
        let (seller, profile) = self.seller_for(&inv)?;
        let buyer = self.buyer_for(&inv)?;
        let draft = inv.status == InvoiceStatus::Draft;
        let note = inv.tax_note.as_deref().and_then(|n| TaxNote::parse(n).ok());
        let e = |s: &str| html_escape(s);
        let eur = |c: i64| format_eur_de(c);
        let d = |date: NaiveDate| date.format("%d.%m.%Y").to_string();
        let title = if inv.is_storno() {
            "Stornorechnung"
        } else {
            "Rechnung"
        };
        let mut h = String::new();
        h.push_str("<!DOCTYPE html>\n<html lang=\"de\"><head><meta charset=\"utf-8\">\n");
        h.push_str(&format!(
            "<title>{title} {}</title>\n",
            e(if draft {
                "Entwurf"
            } else {
                inv.display_number()
            })
        ));
        h.push_str("<style>@page{size:A4;margin:18mm}body{font-family:Arial,Helvetica,sans-serif;font-size:11pt;color:#111;max-width:180mm;margin:0 auto}\
h1{font-size:18pt;margin:0 0 4mm}table{border-collapse:collapse;width:100%}th,td{padding:4px 6px;text-align:left;vertical-align:top}\
th{border-bottom:1.5px solid #111}td.n,th.n{text-align:right}tr.sum td{border-top:1px solid #111}.small{font-size:9pt;color:#333}\
.head{display:flex;justify-content:space-between;gap:10mm;margin-bottom:10mm}.draft{position:fixed;top:40%;left:10%;font-size:72pt;color:rgba(200,0,0,.18);transform:rotate(-25deg)}</style>\n");
        h.push_str("</head><body>\n");
        if draft {
            h.push_str("<div class=\"draft\">ENTWURF</div>\n");
        }
        h.push_str("<div class=\"head\"><div>");
        match &seller {
            Some(s) => {
                h.push_str(&format!("<strong>{}</strong>", e(&s.name)));
                if !profile.legal_form.trim().is_empty()
                    && !s.name.contains(profile.legal_form.trim())
                {
                    h.push_str(&format!(" ({})", e(profile.legal_form.trim())));
                }
                h.push_str(&format!(
                    "<br>{}<br>{} {}<br>{}",
                    e(&s.street),
                    e(&s.postcode),
                    e(&s.city),
                    e(&s.country)
                ));
                if let Some(uid) = s.vat_id.as_deref().filter(|u| !u.trim().is_empty()) {
                    h.push_str(&format!("<br>UID: {}", e(uid)));
                }
            }
            None => h.push_str("<em>Firma fehlt</em>"),
        }
        h.push_str("</div><div>");
        h.push_str(&format!("<strong>{}</strong>", e(&inv.customer_name)));
        if let Some(b) = &buyer {
            if !b.street.trim().is_empty() {
                h.push_str(&format!(
                    "<br>{}<br>{} {}<br>{}",
                    e(&b.street),
                    e(&b.postcode),
                    e(&b.city),
                    e(&b.country)
                ));
            }
        }
        if let Some(uid) = inv.customer_uid.as_deref().filter(|u| !u.trim().is_empty()) {
            h.push_str(&format!("<br>UID: {}", e(uid)));
        }
        h.push_str("</div></div>\n");
        h.push_str(&format!(
            "<h1>{title} {}</h1>\n",
            e(if draft {
                "(Entwurf, keine Rechnungsnummer)"
            } else {
                inv.display_number()
            })
        ));
        h.push_str("<table class=\"small\"><tr>");
        h.push_str(&format!("<td>Rechnungsdatum: {}</td>", d(inv.issue_date)));
        match (inv.service_from, inv.service_to, inv.supply_date) {
            (Some(f), Some(t), _) => h.push_str(&format!(
                "<td>Leistungszeitraum: {} bis {}</td>",
                d(f),
                d(t)
            )),
            (_, _, Some(s)) if s == inv.issue_date => {
                h.push_str("<td>Rechnungsdatum = Leistungsdatum</td>")
            }
            (_, _, Some(s)) => h.push_str(&format!("<td>Leistungsdatum: {}</td>", d(s))),
            _ => h.push_str("<td>Leistungsdatum: fehlt</td>"),
        }
        if !inv.is_storno() {
            h.push_str(&format!("<td>Zahlbar bis: {}</td>", d(inv.due_date)));
        }
        h.push_str("</tr></table>\n");
        if let Some(orig_id) = &inv.cancels {
            if let Ok(orig) = self.get_invoice(orig_id) {
                h.push_str(&format!(
                    "<p>Storniert Rechnung {} vom {}.</p>\n",
                    e(orig.display_number()),
                    d(orig.issue_date)
                ));
            }
        }
        let (price_head, total_head) = if inv.prices_gross {
            ("Einzelpreis inkl. USt", "Brutto")
        } else {
            ("Einzelpreis", "Netto")
        };
        h.push_str(&format!("<table><tr><th>Pos.</th><th>Beschreibung</th><th class=\"n\">Menge</th><th class=\"n\">{price_head}</th><th class=\"n\">USt</th><th class=\"n\">{total_head}</th></tr>\n"));
        for it in &items {
            let g = TaxGroup {
                rate_bp: rate_bp(it.tax_rate),
                net_cents: 0,
                tax_cents: 0,
            };
            h.push_str(&format!(
                "<tr><td>{}</td><td>{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{} %</td><td class=\"n\">{}</td></tr>\n",
                it.position,
                e(&it.description),
                format_qty(it.quantity).replace('.', ","),
                eur(it.unit_price_cents),
                g.percent_text().replace('.', ","),
                eur(it.total_cents)
            ));
        }
        h.push_str("</table>\n<table style=\"margin-top:6mm;width:60%;margin-left:40%\">\n");
        for g in &groups {
            h.push_str(&format!(
                "<tr><td>Netto {} %</td><td class=\"n\">{}</td></tr><tr><td>USt {} %</td><td class=\"n\">{}</td></tr>\n",
                g.percent_text().replace('.', ","),
                eur(g.net_cents),
                g.percent_text().replace('.', ","),
                eur(g.tax_cents)
            ));
        }
        h.push_str(&format!(
            "<tr class=\"sum\"><td><strong>Gesamtbetrag</strong></td><td class=\"n\"><strong>{}</strong></td></tr>\n</table>\n",
            eur(inv.gross_cents)
        ));
        if let Some(n) = note {
            h.push_str(&format!(
                "<p>{}</p>\n",
                e(n.printed_text_for(self.rules_for(&inv)?))
            ));
        }
        if let Some(c) = inv.notes.as_deref().filter(|c| !c.trim().is_empty()) {
            h.push_str(&format!("<p>{}</p>\n", e(c)));
        }
        if let (Some(s), false) = (&seller, inv.is_storno()) {
            if let Some(iban) = s.iban.as_deref().filter(|i| !i.trim().is_empty()) {
                checked_iban(iban, "seller")?;
                h.push_str(&format!(
                    "<p>Bitte überweisen Sie {} bis {} auf IBAN {} mit der Referenz {}.</p>\n",
                    eur(inv.gross_cents),
                    d(inv.due_date),
                    e(iban),
                    e(inv.display_number())
                ));
            }
        }
        h.push_str("<hr><p class=\"small\">");
        if let Some(s) = &seller {
            h.push_str(&e(&s.name));
            if !s.email.trim().is_empty() {
                h.push_str(&format!(" | {}", e(&s.email)));
            }
            if let Some(p) = s.phone.as_deref().filter(|p| !p.trim().is_empty()) {
                h.push_str(&format!(" | {}", e(p)));
            }
        }
        if !profile.seat.trim().is_empty() {
            h.push_str(&format!(" | Sitz: {}", e(profile.seat.trim())));
        }
        if !profile.register_number.trim().is_empty() {
            h.push_str(&format!(" | {}", e(profile.register_number.trim())));
        }
        if !profile.register_court.trim().is_empty() {
            h.push_str(&format!(", {}", e(profile.register_court.trim())));
        }
        h.push_str("</p>\n</body></html>\n");
        Ok(h)
    }

    /// SEPA direct debit (ISO 20022 pain.008) is not available: always returns
    /// `SEPA_DIRECT_DEBIT_UNAVAILABLE` and builds no file.
    ///
    /// A collection needs the debtor's mandate id and signature date, the
    /// sequence type and a collection date. BillCraft stores no mandates, and
    /// a file with invented ones would be an unauthorised collection.
    pub fn export_sepa_direct_debit(
        &self,
        _invoice_ids: &[String],
        _creditor_name: &str,
        _creditor_iban: &str,
        _creditor_bic: &str,
        _creditor_id: &str,
    ) -> Result<String, BillStoreError> {
        Err(BillStoreError::Validation(
            SEPA_DIRECT_DEBIT_UNAVAILABLE.into(),
        ))
    }

    pub fn save_xrechnung_party(&self, id: &str, party: &XrParty) -> Result<(), BillStoreError> {
        if party.country.len() != 2 {
            return Err(BillStoreError::Validation(
                "XRechnung country is a two-letter code".into(),
            ));
        }
        if id == "seller" {
            self.conn.execute(
                "INSERT INTO seller (id, name, street, city, postcode, country, email, vat_id,
                    phone, iban, peppol_scheme, peppol_id, updated_at)
                 VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                 ON CONFLICT(id) DO UPDATE SET name = excluded.name, street = excluded.street,
                    city = excluded.city, postcode = excluded.postcode, country = excluded.country,
                    email = excluded.email, vat_id = excluded.vat_id, phone = excluded.phone,
                    iban = excluded.iban, peppol_scheme = excluded.peppol_scheme,
                    peppol_id = excluded.peppol_id, updated_at = excluded.updated_at",
                params![
                    party.name,
                    party.street,
                    party.city,
                    party.postcode,
                    party.country.to_ascii_uppercase(),
                    party.email,
                    party.vat_id,
                    party.phone,
                    party.iban,
                    party.peppol_scheme,
                    party.peppol_id,
                    Utc::now().to_rfc3339()
                ],
            )?;
            return Ok(());
        }
        // The customer of an issued invoice is frozen: reference and Peppol id
        // may still be added, the name, address and UID may not change.
        {
            if let Ok(inv) = self.get_invoice(id) {
                if inv.status != InvoiceStatus::Draft {
                    if let Some(old) = self.get_xrechnung_party(id)? {
                        let same = old.name == party.name
                            && old.street == party.street
                            && old.city == party.city
                            && old.postcode == party.postcode
                            && old.country == party.country
                            && old.vat_id == party.vat_id;
                        if !same {
                            return Err(BillStoreError::Locked(format!(
                                "the customer of {} is frozen since it was issued",
                                inv.display_number()
                            )));
                        }
                    }
                }
            }
        }
        self.conn.execute(
            "INSERT INTO xrechnung_party (
                id, name, street, city, postcode, country, email, vat_id, phone, iban, buyer_reference,
                peppol_scheme, peppol_id
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                street = excluded.street,
                city = excluded.city,
                postcode = excluded.postcode,
                country = excluded.country,
                email = excluded.email,
                vat_id = excluded.vat_id,
                phone = excluded.phone,
                iban = excluded.iban,
                buyer_reference = excluded.buyer_reference,
                peppol_scheme = excluded.peppol_scheme,
                peppol_id = excluded.peppol_id",
            params![
                id,
                party.name,
                party.street,
                party.city,
                party.postcode,
                party.country,
                party.email,
                party.vat_id,
                party.phone,
                party.iban,
                party.buyer_reference,
                party.peppol_scheme,
                party.peppol_id
            ],
        )?;
        Ok(())
    }

    /// A stored XRechnung party. `seller` is your company (table `seller`);
    /// any other id is the customer of that invoice.
    pub fn get_xrechnung_party(&self, id: &str) -> Result<Option<XrParty>, BillStoreError> {
        if id == "seller" {
            return self.seller_party();
        }
        self.legacy_party(id)
    }

    /// A row of table `xrechnung_party`. For `seller` only the migration reads
    /// it (the pre-0.2.1 location of your company).
    fn legacy_party(&self, id: &str) -> Result<Option<XrParty>, BillStoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT name, street, city, postcode, country, email, vat_id, phone, iban, buyer_reference,
                    peppol_scheme, peppol_id
             FROM xrechnung_party WHERE id = ?1",
        )?;
        let party = stmt
            .query_row(params![id], |row| {
                Ok(XrParty {
                    name: row.get(0)?,
                    street: row.get(1)?,
                    city: row.get(2)?,
                    postcode: row.get(3)?,
                    country: row.get(4)?,
                    email: row.get(5)?,
                    vat_id: row.get(6)?,
                    phone: row.get(7)?,
                    iban: row.get(8)?,
                    buyer_reference: row.get(9)?,
                    peppol_scheme: row.get(10)?,
                    peppol_id: row.get(11)?,
                })
            })
            .optional()?;
        Ok(party)
    }

    fn xrechnung_party(&self, id: &str) -> Result<XrParty, BillStoreError> {
        self.get_xrechnung_party(id)?
            .ok_or_else(|| BillStoreError::Validation(format!("XRechnung party {id} is missing")))
    }

    /// UBL 2.1 invoice for XRechnung 3.0.2.
    /// Seller is party id `seller`. Buyer is party id equal to the invoice id.
    /// EndpointID is the Peppol participant, not the email address.
    pub fn export_xrechnung(&self, invoice_id: &str) -> Result<String, BillStoreError> {
        let inv = self.issued_for_export(invoice_id, "XRechnung")?;
        let items = self.get_items(&inv.id)?;
        // A Storno goes out as a UBL CreditNote (type 381) that names the
        // invoice it cancels. The Storno stores its amounts negated; a
        // CreditNote states the credited amounts as positive numbers.
        let credit = inv.is_storno();
        let original = if credit {
            let orig = inv.cancels.as_deref().ok_or_else(|| {
                BillStoreError::Validation("Storno does not name the invoice it cancels".into())
            })?;
            Some(self.get_invoice(orig)?)
        } else {
            None
        };
        let (inv, items) = if credit {
            credit_view(inv, items)
        } else {
            (inv, items)
        };
        let (root, root_ns, type_tag, type_code, line_tag, qty_tag) = if credit {
            (
                "CreditNote",
                UBL_CREDIT_NOTE_NS,
                "CreditNoteTypeCode",
                "381",
                "CreditNoteLine",
                "CreditedQuantity",
            )
        } else {
            (
                "Invoice",
                UBL_INVOICE_NS,
                "InvoiceTypeCode",
                "380",
                "InvoiceLine",
                "InvoicedQuantity",
            )
        };
        let note = inv.tax_note.as_deref().and_then(|n| TaxNote::parse(n).ok());
        if items.is_empty() {
            return Err(BillStoreError::Validation(
                "XRechnung needs at least one invoice line".into(),
            ));
        }
        // Names, addresses and UIDs as frozen at issue; contact and routing
        // data (phone, email, Leitweg-ID, Peppol ids) may be added later.
        let seller = with_routing(
            self.seller_for(&inv)?.0,
            self.get_xrechnung_party("seller")?,
        )
        .ok_or_else(|| BillStoreError::Validation("XRechnung party seller is missing".into()))?;
        let buyer = with_routing(self.buyer_for(&inv)?, self.get_xrechnung_party(&inv.id)?)
            .ok_or_else(|| {
                BillStoreError::Validation(format!("XRechnung party {} is missing", inv.id))
            })?;
        let seller_vat = seller
            .vat_id
            .as_deref()
            .ok_or_else(|| BillStoreError::Validation("XRechnung seller needs a VAT id".into()))?;
        let seller_phone = seller.phone.as_deref().ok_or_else(|| {
            BillStoreError::Validation("XRechnung seller needs a phone number".into())
        })?;
        let seller_iban = seller
            .iban
            .as_deref()
            .ok_or_else(|| BillStoreError::Validation("XRechnung seller needs an IBAN".into()))?;
        let seller_iban = checked_iban(seller_iban, "seller")?;
        let buyer_ref = buyer.buyer_reference.as_deref().ok_or_else(|| {
            BillStoreError::Validation("XRechnung buyer needs a buyer reference".into())
        })?;
        let (seller_scheme, seller_endpoint) = require_participant(&seller, "seller")?;
        let (buyer_scheme, buyer_endpoint) = require_participant(&buyer, "buyer")?;
        let currency = &inv.currency;
        let mut xml = String::new();
        xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        xml.push_str(&format!("<ubl:{root} xmlns:ubl=\"{root_ns}\" xmlns:cac=\"urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2\" xmlns:cbc=\"urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2\">\n"));
        xml.push_str(&format!(
            "  <cbc:CustomizationID>{XRECHNUNG_CUSTOMIZATION}</cbc:CustomizationID>\n"
        ));
        xml.push_str(
            "  <cbc:ProfileID>urn:fdc:peppol.eu:2017:poacc:billing:01:1.0</cbc:ProfileID>\n",
        );
        xml.push_str(&format!(
            "  <cbc:ID>{}</cbc:ID>\n",
            xml_escape(inv.display_number())
        ));
        xml.push_str(&format!(
            "  <cbc:IssueDate>{}</cbc:IssueDate>\n",
            inv.issue_date
        ));
        // UBL 2.1 has no document-level due date on a CreditNote.
        if !credit {
            xml.push_str(&format!("  <cbc:DueDate>{}</cbc:DueDate>\n", inv.due_date));
        }
        xml.push_str(&format!("  <cbc:{type_tag}>{type_code}</cbc:{type_tag}>\n"));
        xml.push_str(&format!(
            "  <cbc:DocumentCurrencyCode>{}</cbc:DocumentCurrencyCode>\n",
            xml_escape(currency)
        ));
        xml.push_str(&format!(
            "  <cbc:BuyerReference>{}</cbc:BuyerReference>\n",
            xml_escape(buyer_ref)
        ));
        if let (Some(from), Some(to)) = (inv.service_from, inv.service_to) {
            xml.push_str("  <cac:InvoicePeriod>\n");
            xml.push_str(&format!("    <cbc:StartDate>{from}</cbc:StartDate>\n"));
            xml.push_str(&format!("    <cbc:EndDate>{to}</cbc:EndDate>\n"));
            xml.push_str("  </cac:InvoicePeriod>\n");
        }
        if let Some(orig) = &original {
            // BT-25 / BT-26: the invoice this CreditNote cancels.
            xml.push_str("  <cac:BillingReference>\n    <cac:InvoiceDocumentReference>\n");
            xml.push_str(&format!(
                "      <cbc:ID>{}</cbc:ID>\n",
                xml_escape(orig.display_number())
            ));
            xml.push_str(&format!(
                "      <cbc:IssueDate>{}</cbc:IssueDate>\n",
                orig.issue_date
            ));
            xml.push_str("    </cac:InvoiceDocumentReference>\n  </cac:BillingReference>\n");
        }
        xml.push_str(&party_xml(
            "AccountingSupplierParty",
            &seller,
            true,
            seller_vat,
            seller_phone,
            &seller_scheme,
            &seller_endpoint,
        ));
        let buyer_vat = match note {
            Some(TaxNote::ReverseCharge | TaxNote::IntraEu) => {
                inv.customer_uid.clone().unwrap_or_default()
            }
            _ => String::new(),
        };
        xml.push_str(&party_xml(
            "AccountingCustomerParty",
            &buyer,
            false,
            &buyer_vat,
            "",
            &buyer_scheme,
            &buyer_endpoint,
        ));
        if inv.service_from.is_none() {
            if let Some(day) = inv.supply_date {
                xml.push_str(&format!(
                    "  <cac:Delivery>\n    <cbc:ActualDeliveryDate>{day}</cbc:ActualDeliveryDate>\n  </cac:Delivery>\n"
                ));
            }
        }
        // Invoice: SEPA credit transfer to the seller. CreditNote: the money
        // goes back to the customer, to their IBAN when it is known.
        let refund_iban = inv
            .customer_iban
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let account = if credit {
            refund_iban
                .map(|iban| checked_iban(iban, "customer"))
                .transpose()?
        } else {
            Some(seller_iban)
        };
        xml.push_str("  <cac:PaymentMeans>\n");
        match account {
            Some(iban) => {
                xml.push_str("    <cbc:PaymentMeansCode>58</cbc:PaymentMeansCode>\n");
                xml.push_str("    <cac:PayeeFinancialAccount>\n");
                xml.push_str(&format!("      <cbc:ID>{}</cbc:ID>\n", xml_escape(&iban)));
                xml.push_str("    </cac:PayeeFinancialAccount>\n");
            }
            None => xml.push_str("    <cbc:PaymentMeansCode>1</cbc:PaymentMeansCode>\n"),
        }
        xml.push_str("  </cac:PaymentMeans>\n");
        if let Some(orig) = &original {
            xml.push_str(&format!(
                "  <cac:PaymentTerms>\n    <cbc:Note>{}</cbc:Note>\n  </cac:PaymentTerms>\n",
                xml_escape(&format!(
                    "Storno zu Rechnung {} vom {}. Der Betrag wird erstattet oder verrechnet.",
                    orig.display_number(),
                    orig.issue_date.format("%d.%m.%Y")
                ))
            ));
        }
        xml.push_str(&tax_and_totals(&inv, &items, note, self.rules_for(&inv)?));
        let nets = line_nets(&items, inv.prices_gross);
        for (it, net) in items.iter().zip(nets.iter().copied()) {
            let line = money(net);
            // BR-27: the item price is never negative. A discount line
            // (negative price) is written as a positive price with a negative
            // quantity; the line amount is the same.
            let it = &positive_price(it);
            let price = unit_net_price(it, net, 4);
            let percent = tax_percent(it.tax_rate);
            let qty = format_qty(it.quantity);
            xml.push_str(&format!("  <cac:{line_tag}>\n"));
            xml.push_str(&format!("    <cbc:ID>{}</cbc:ID>\n", it.position));
            xml.push_str(&format!(
                "    <cbc:{qty_tag} unitCode=\"C62\">{qty}</cbc:{qty_tag}>\n"
            ));
            xml.push_str(&format!(
                "    <cbc:LineExtensionAmount currencyID=\"{currency}\">{line}</cbc:LineExtensionAmount>\n"
            ));
            xml.push_str("    <cac:Item>\n");
            xml.push_str(&format!(
                "      <cbc:Name>{}</cbc:Name>\n",
                xml_escape(&it.description)
            ));
            xml.push_str("      <cac:ClassifiedTaxCategory>\n");
            xml.push_str(&format!(
                "        <cbc:ID>{}</cbc:ID>\n",
                ubl_category(rate_bp(it.tax_rate), note)
            ));
            xml.push_str(&format!("        <cbc:Percent>{percent}</cbc:Percent>\n"));
            xml.push_str("        <cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme>\n");
            xml.push_str("      </cac:ClassifiedTaxCategory>\n");
            xml.push_str("    </cac:Item>\n");
            xml.push_str("    <cac:Price>\n");
            xml.push_str(&format!(
                "      <cbc:PriceAmount currencyID=\"{currency}\">{price}</cbc:PriceAmount>\n"
            ));
            xml.push_str("    </cac:Price>\n");
            xml.push_str(&format!("  </cac:{line_tag}>\n"));
        }
        xml.push_str(&format!("</ubl:{root}>\n"));
        Ok(xml)
    }

    /// Labelled Northwind Traders sample invoices, issued through the normal
    /// path (numbers RE-2026-00001 to 00004, one draft). Refuses a file that
    /// already has invoices.
    pub fn seed_northwind_demo(&self) -> Result<usize, BillStoreError> {
        if !self.list_invoices(None)?.is_empty() {
            return Err(BillStoreError::Validation(
                "Northwind demo loads only into an empty invoice file".into(),
            ));
        }
        let day = |y, m, d| {
            NaiveDate::from_ymd_opt(y, m, d)
                .ok_or_else(|| BillStoreError::Validation("bad demo date".into()))
        };
        let note = Some("DEMO. Northwind Traders sample. Not a real customer.");
        self.atomic(|| {
            self.save_xrechnung_party(
                "seller",
                &XrParty {
                    name: "Northwind Traders GmbH".into(),
                    street: "Obere Bahngasse 1".into(),
                    city: "Wien".into(),
                    postcode: "1010".into(),
                    country: "AT".into(),
                    email: "demo@northwind.example".into(),
                    vat_id: Some("ATU00000000".into()),
                    phone: Some("+431000000".into()),
                    iban: Some("AT611904300234573201".into()),
                    buyer_reference: None,
                    peppol_scheme: Some("9930".into()),
                    peppol_id: Some("DEMO-ATU00000000".into()),
                },
            )?;
            self.set_company_profile(&CompanyProfile {
                legal_form: "GmbH".into(),
                seat: "Wien".into(),
                register_number: "FN 000000a (DEMO)".into(),
                register_court: "Handelsgericht Wien".into(),
                kleinunternehmer: false,
            })?;
            // (id, code, name, email, uid, iban, bic, issue, due, address, lines)
            type Line<'a> = (&'a str, f64, i64);
            #[allow(clippy::type_complexity)]
            let demo: [(
                &str,
                &str,
                &str,
                &str,
                Option<&str>,
                Option<&str>,
                Option<&str>,
                NaiveDate,
                NaiveDate,
                (&str, &str, &str, &str),
                Vec<Line>,
            ); 5] = [
                (
                    "NW-10250",
                    "HANAR",
                    "Hanari Carnes",
                    "hanari@demo.northwind.example",
                    None,
                    None,
                    None,
                    day(2026, 6, 1)?,
                    day(2026, 6, 15)?,
                    ("Rua do Paco 67", "05454-876", "Rio de Janeiro", "BR"),
                    vec![("Queso Cabrales", 15.0, 2100)],
                ),
                (
                    "NW-10248",
                    "VINET",
                    "Vins et alcools Chevalier",
                    "vinet@demo.northwind.example",
                    None,
                    Some("FR1420041010050500013M02606"),
                    Some("PSSTFRPP"),
                    day(2026, 7, 4)?,
                    day(2026, 7, 18)?,
                    ("59 rue de l'Abbaye", "51100", "Reims", "FR"),
                    vec![("Chai", 12.0, 1800), ("Chang", 10.0, 1900)],
                ),
                (
                    "NW-10249",
                    "TOMSP",
                    "Toms Spezialitaeten",
                    "toms@demo.northwind.example",
                    None,
                    None,
                    None,
                    day(2026, 7, 5)?,
                    day(2026, 7, 19)?,
                    ("Luisenstr. 48", "44087", "Muenster", "DE"),
                    vec![
                        ("Aniseed Syrup", 10.0, 1000),
                        ("Chef Anton's Cajun Seasoning", 5.0, 2200),
                    ],
                ),
                (
                    "NW-10252",
                    "VICTE",
                    "Victuailles en stock",
                    "victuailles@demo.northwind.example",
                    None,
                    None,
                    None,
                    day(2026, 8, 9)?,
                    day(2026, 8, 23)?,
                    ("2, rue du Commerce", "69004", "Lyon", "FR"),
                    vec![("Uncle Bob's Organic Dried Pears", 4.0, 3000)],
                ),
                (
                    "NW-10251",
                    "ERNSH",
                    "Ernst Handel",
                    "ernst@demo.northwind.example",
                    Some("ATU00000001"),
                    Some("AT483200000012345864"),
                    Some("RLNWATWW"),
                    day(2026, 8, 8)?,
                    day(2026, 8, 22)?,
                    ("Kirchgasse 6", "8010", "Graz", "AT"),
                    vec![
                        ("Ikura", 6.0, 3100),
                        ("Grandma's Boysenberry Spread", 8.0, 2500),
                    ],
                ),
            ];
            for (id, code, name, email, uid, iban, bic, issue, due, addr, lines) in &demo {
                // VAT as the Austrian demo company invoices these goods:
                // domestic 20 %, EU business customers a tax-free intra-EU
                // supply with their (demo) UID, Brazil a tax-free export.
                let (rate, tax_note, foreign_uid) = match (addr.3, *id) {
                    ("AT", _) => (0.20, None, None),
                    ("BR", _) => (0.0, Some(TaxNote::Export), None),
                    (_, "NW-10248") => (0.0, Some(TaxNote::IntraEu), Some("FR00999999999")),
                    (_, "NW-10249") => (0.0, Some(TaxNote::IntraEu), Some("DE999999999")),
                    _ => (0.0, Some(TaxNote::IntraEu), Some("FR00888888888")),
                };
                self.create_invoice(
                    id,
                    code,
                    name,
                    email,
                    uid.or(foreign_uid),
                    *iban,
                    *bic,
                    *issue,
                    *due,
                    note,
                )?;
                for (desc, qty, cents) in lines {
                    self.add_item(id, desc, *qty, *cents, rate)?;
                }
                self.set_customer_address(id, addr.0, addr.1, addr.2, addr.3)?;
                self.set_draft_details(
                    id,
                    &DraftDetails {
                        supply_date: Some(*issue),
                        tax_note: tax_note.map(Some),
                        ..Default::default()
                    },
                )?;
            }
            // Peppol participant of the first buyer, for the XRechnung demo.
            if let Some(mut vinet) = self.get_xrechnung_party("NW-10248")? {
                vinet.buyer_reference = Some("NW-VINET".into());
                vinet.peppol_scheme = Some("9930".into());
                vinet.peppol_id = Some("DEMO-VINET".into());
                self.save_xrechnung_party("NW-10248", &vinet)?;
            }
            // Issue in date order; Ernst Handel stays a draft.
            for id in ["NW-10250", "NW-10248", "NW-10249", "NW-10252"] {
                self.issue_invoice(id, &IssueOptions::default())?;
            }
            self.update_status("NW-10248", InvoiceStatus::Paid)?;
            self.update_status("NW-10250", InvoiceStatus::Overdue)?;
            Ok(())
        })?;
        Ok(5)
    }

    /// Wraps the XRechnung in an SBDH and stores a `prepared` outbox row.
    /// A draft, a zero total, or a missing participant id is refused.
    pub fn peppol_prepare(&self, invoice_id: &str) -> Result<PeppolOutbox, BillStoreError> {
        let inv = self.get_invoice(invoice_id)?;
        if inv.status == InvoiceStatus::Draft {
            return Err(BillStoreError::Validation(
                "Peppol send needs an issued invoice".into(),
            ));
        }
        if inv.gross_cents == 0 {
            return Err(BillStoreError::Validation(
                "Peppol send needs a positive total".into(),
            ));
        }
        let seller = self.xrechnung_party("seller")?;
        let buyer = self.xrechnung_party(invoice_id)?;
        let (seller_scheme, seller_id) = require_participant(&seller, "seller")?;
        let (buyer_scheme, buyer_id) = require_participant(&buyer, "buyer")?;
        let ubl = self.export_xrechnung(invoice_id)?;
        let message_id = peppol_message_id(invoice_id);
        let package = wrap_sbdh(
            &ubl,
            &message_id,
            &format!("{seller_scheme}:{seller_id}"),
            &format!("{buyer_scheme}:{buyer_id}"),
        );
        let created = Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO peppol_outbox (invoice_id, message_id, package, status, endpoint_url, receipt, error, created_at)
             VALUES (?1, ?2, ?3, 'prepared', NULL, NULL, NULL, ?4)",
            params![invoice_id, message_id, package, created],
        )?;
        let id = self.conn.last_insert_rowid();
        self.peppol_outbox(id)
    }

    pub fn peppol_outbox(&self, id: i64) -> Result<PeppolOutbox, BillStoreError> {
        self.conn
            .query_row(
                "SELECT id, invoice_id, message_id, package, status, endpoint_url, receipt, error
                 FROM peppol_outbox WHERE id = ?1",
                params![id],
                |row| {
                    Ok(PeppolOutbox {
                        id: row.get(0)?,
                        invoice_id: row.get(1)?,
                        message_id: row.get(2)?,
                        package: row.get(3)?,
                        status: row.get(4)?,
                        endpoint_url: row.get(5)?,
                        receipt: row.get(6)?,
                        error: row.get(7)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| BillStoreError::NotFound(format!("peppol outbox {id}")))
    }

    pub fn update_peppol_outbox(
        &self,
        id: i64,
        status: &str,
        endpoint_url: Option<&str>,
        receipt: Option<&str>,
        error: Option<&str>,
    ) -> Result<PeppolOutbox, BillStoreError> {
        self.conn.execute(
            "UPDATE peppol_outbox SET status = ?1, endpoint_url = ?2, receipt = ?3, error = ?4 WHERE id = ?5",
            params![status, endpoint_url, receipt, error, id],
        )?;
        self.peppol_outbox(id)
    }
}

#[derive(Debug, Clone, Default)]
pub struct XrParty {
    pub name: String,
    pub street: String,
    pub city: String,
    pub postcode: String,
    pub country: String,
    pub email: String,
    pub vat_id: Option<String>,
    pub phone: Option<String>,
    pub iban: Option<String>,
    pub buyer_reference: Option<String>,
    /// ISO 6523 scheme, for example `9930` or `0204`.
    pub peppol_scheme: Option<String>,
    pub peppol_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeppolOutbox {
    pub id: i64,
    pub invoice_id: String,
    pub message_id: String,
    pub package: String,
    pub status: String,
    pub endpoint_url: Option<String>,
    pub receipt: Option<String>,
    pub error: Option<String>,
}

/// Frozen party (name, address, UID as at issue) with contact and routing
/// fields taken from the current party: phone, email, Leitweg-ID and Peppol
/// ids are transmission data, not invoice content.
fn with_routing(frozen: Option<XrParty>, live: Option<XrParty>) -> Option<XrParty> {
    let Some(mut p) = frozen else {
        return live;
    };
    if let Some(l) = live {
        if !blank(&l.email) {
            p.email = l.email;
        }
        let set = |v: Option<String>| v.filter(|v| !blank(v));
        p.phone = set(l.phone).or(p.phone);
        p.buyer_reference = set(l.buyer_reference).or(p.buyer_reference);
        p.peppol_scheme = set(l.peppol_scheme).or(p.peppol_scheme);
        p.peppol_id = set(l.peppol_id).or(p.peppol_id);
    }
    Some(p)
}

fn party_json(p: &XrParty) -> serde_json::Value {
    serde_json::json!({
        "name": p.name, "street": p.street, "postcode": p.postcode, "city": p.city,
        "country": p.country, "email": p.email, "vat_id": p.vat_id, "phone": p.phone,
        "iban": p.iban, "buyer_reference": p.buyer_reference,
        "peppol_scheme": p.peppol_scheme, "peppol_id": p.peppol_id,
    })
}

fn blank(s: &str) -> bool {
    s.trim().is_empty()
}

/// Blocking checks for issuing, under the rules of your company's country
/// (see [`InvoiceRules`]): Austrian § 11 UStG / § 14 UGB, German § 14 UStG /
/// § 33 UStDV in part, elsewhere only the basic fields. Not legal advice.
fn issue_problems(
    inv: &Invoice,
    items: &[InvoiceItem],
    seller: Option<&XrParty>,
    buyer: Option<&XrParty>,
    profile: &CompanyProfile,
    rules: InvoiceRules,
) -> Vec<String> {
    let mut p = Vec::new();
    if items.is_empty() {
        p.push("add at least one line".to_string());
    }
    if inv.gross_cents <= 0 {
        p.push("the total must be above zero".to_string());
    }
    match seller {
        None => p.push(
            "your company is missing: name, street, postcode, city and country (Company panel)"
                .to_string(),
        ),
        Some(s) => {
            if blank(&s.name)
                || blank(&s.street)
                || blank(&s.postcode)
                || blank(&s.city)
                || blank(&s.country)
            {
                p.push("your company needs name, street, postcode, city and country".to_string());
            }
            if !profile.kleinunternehmer && s.vat_id.as_deref().is_none_or(blank) {
                p.push(
                    match rules {
                        InvoiceRules::At => "your company's UID (ATU...) is missing",
                        InvoiceRules::De => {
                            "your company's USt-IdNr. (DE...) is missing (BillCraft does not store a Steuernummer instead)"
                        }
                        InvoiceRules::Other => "your company's VAT id is missing",
                    }
                    .to_string(),
                );
            }
        }
    }
    if rules == InvoiceRules::At
        && profile.needs_register()
        && (blank(&profile.register_number)
            || blank(&profile.register_court)
            || blank(&profile.seat))
    {
        p.push(format!(
            "a {} prints Firmenbuchnummer, Firmenbuchgericht and seat (§ 14 UGB)",
            if blank(&profile.legal_form) {
                "registered company"
            } else {
                profile.legal_form.trim()
            }
        ));
    }
    if blank(&inv.customer_name) {
        p.push("the customer's name is missing".to_string());
    }
    let limit = rules.small_invoice_limit_cents();
    if limit.is_none_or(|l| inv.gross_cents > l) {
        let ok = buyer.is_some_and(|b| {
            !blank(&b.street) && !blank(&b.postcode) && !blank(&b.city) && !blank(&b.country)
        });
        if !ok {
            p.push(match limit {
                Some(l) => format!(
                    "above {} gross the customer's address is required",
                    format_eur_de(l)
                ),
                None => "the customer's address is required".to_string(),
            });
        }
    }
    let note = inv.tax_note.as_deref().and_then(|n| TaxNote::parse(n).ok());
    if inv.tax_note.is_some() && note.is_none() {
        p.push(format!("unknown tax note {:?}", inv.tax_note));
    }
    let uid_missing = inv.customer_uid.as_deref().is_none_or(blank);
    if matches!(note, Some(TaxNote::ReverseCharge | TaxNote::IntraEu)) && uid_missing {
        p.push("reverse charge and intra-EU supplies need the customer's UID".to_string());
    }
    if rules == InvoiceRules::At
        && inv.customer_kind != "consumer"
        && inv.gross_cents > CUSTOMER_UID_LIMIT_CENTS
        && uid_missing
    {
        p.push("above EUR 10,000 gross a business customer's UID is required (or mark the customer as a consumer)".to_string());
    }
    if inv.supply_date.is_none() && (inv.service_from.is_none() || inv.service_to.is_none()) {
        p.push(
            "set the delivery/service date or the service period (it may equal the invoice date)"
                .to_string(),
        );
    }
    let zero = items.iter().any(|i| rate_bp(i.tax_rate) == 0);
    let charged = items.iter().any(|i| rate_bp(i.tax_rate) != 0);
    if profile.kleinunternehmer && charged {
        p.push("as a Kleinunternehmer every line has 0 % USt".to_string());
    }
    if zero && note.is_none() && !profile.kleinunternehmer {
        p.push("lines with 0 % USt need a tax note (kleinunternehmer, reverse_charge, intra_eu, export, exempt)".to_string());
    }
    if note.is_some() && charged {
        p.push("with a tax note every line has 0 % USt".to_string());
    }
    p
}

/// Things to look at before issuing that do not block it: cross-border VAT,
/// rules BillCraft does not implement for your country, and a retention
/// profile that does not match your company's country. Each warning cites
/// the rules of your company's country only. Not legal advice.
fn issue_warnings(
    inv: &Invoice,
    items: &[InvoiceItem],
    seller: Option<&XrParty>,
    buyer: Option<&XrParty>,
    profile: &CompanyProfile,
    rules: InvoiceRules,
    retention: RetentionProfile,
) -> Vec<String> {
    let mut w = Vec::new();
    let seller_country = seller
        .map(|s| s.country.trim().to_ascii_uppercase())
        .unwrap_or_default();
    match rules {
        InvoiceRules::At => {}
        InvoiceRules::De => w.push(
            "German invoice rules are only partly implemented (§ 14 UStG fields, § 33 UStDV limit of EUR 250, § 19 UStG note). Not checked: a Steuernummer instead of the USt-IdNr., the details of § 14 Abs. 4 UStG; have the Steuerberatung confirm."
                .to_string(),
        ),
        InvoiceRules::Other => w.push(format!(
            "BillCraft has no invoice rules for {}: only the basic fields are checked, not that country's legal requirements.",
            if seller_country.is_empty() { "your country" } else { seller_country.as_str() }
        )),
    }
    if rules != InvoiceRules::At && profile.needs_register() {
        w.push(
            "register data (court, number, seat) on business documents is not checked for this country"
                .to_string(),
        );
    }
    match (rules, retention) {
        (InvoiceRules::At, RetentionProfile::AT) | (InvoiceRules::De, RetentionProfile::DE) => {}
        (InvoiceRules::At | InvoiceRules::De, other) => w.push(format!(
            "your company is in {} but the retention profile is {} (retention years differ); set it with `billcraft retention profile`",
            if rules == InvoiceRules::At { "AT" } else { "DE" },
            other.as_str()
        )),
        _ => {}
    }
    let charged = items.iter().any(|i| rate_bp(i.tax_rate) != 0);
    let buyer_country = buyer
        .map(|b| b.country.trim().to_ascii_uppercase())
        .unwrap_or_default();
    if charged
        && inv.tax_note.is_none()
        && !buyer_country.is_empty()
        && !seller_country.is_empty()
        && buyer_country != seller_country
    {
        let eu = EU_COUNTRIES.contains(&buyer_country.as_str());
        let business = inv.customer_kind != "consumer";
        let rule_text = match (rules, eu) {
            (InvoiceRules::At, true) => {
                "goods are usually a tax-free intra-EU supply (Art. 7 UStG-Binnenmarktregelung, tax note intra_eu), services usually reverse charge (§ 3a Abs. 6 UStG, note per § 11 Abs. 1a UStG, tax note reverse_charge); both need the customer's UID"
            }
            (InvoiceRules::De, true) => {
                "goods are usually a tax-free intra-EU supply (§ 4 Nr. 1 Buchst. b, § 6a UStG, tax note intra_eu), services usually reverse charge (§ 3a Abs. 2, § 13b UStG, note per § 14a UStG, tax note reverse_charge); both need the customer's USt-IdNr."
            }
            (InvoiceRules::At, false) => {
                "goods are usually a tax-free export (§ 6 Abs. 1 Z 1, § 7 UStG, tax note export); for services check the place of supply (§ 3a UStG)"
            }
            (InvoiceRules::De, false) => {
                "goods are usually a tax-free export (§ 4 Nr. 1 Buchst. a, § 6 UStG, tax note export); for services check the place of supply (§ 3a UStG)"
            }
            (InvoiceRules::Other, _) => "check the VAT treatment for a foreign customer",
        };
        if eu && business {
            w.push(format!(
                "business customer in {buyer_country} (EU) is charged {seller_country} VAT: {rule_text}. Check with the Steuerberatung."
            ));
        } else if !eu {
            w.push(format!(
                "customer in {buyer_country} (outside the EU) is charged {seller_country} VAT: {rule_text}. Check with the Steuerberatung."
            ));
        }
    }
    w
}

fn party_from_json(v: &serde_json::Value) -> Option<XrParty> {
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
    Some(XrParty {
        name: s("name")?,
        street: s("street").unwrap_or_default(),
        city: s("city").unwrap_or_default(),
        postcode: s("postcode").unwrap_or_default(),
        country: s("country").unwrap_or_default(),
        email: s("email").unwrap_or_default(),
        vat_id: s("vat_id"),
        phone: s("phone"),
        iban: s("iban"),
        buyer_reference: s("buyer_reference"),
        peppol_scheme: s("peppol_scheme"),
        peppol_id: s("peppol_id"),
    })
}

fn eb_address(p: &XrParty, indent: &str) -> String {
    let mut x = format!("{indent}<Address>\n");
    x.push_str(&format!("{indent}  <Name>{}</Name>\n", xml_escape(&p.name)));
    if !p.street.trim().is_empty() {
        x.push_str(&format!(
            "{indent}  <Street>{}</Street>\n",
            xml_escape(&p.street)
        ));
    }
    x.push_str(&format!("{indent}  <Town>{}</Town>\n", xml_escape(&p.city)));
    x.push_str(&format!(
        "{indent}  <ZIP>{}</ZIP>\n",
        xml_escape(&p.postcode)
    ));
    let country = p.country.trim();
    if country.len() == 2 {
        x.push_str(&format!(
            "{indent}  <Country CountryCode=\"{}\">{}</Country>\n",
            xml_escape(country),
            xml_escape(country)
        ));
    } else {
        x.push_str(&format!(
            "{indent}  <Country>{}</Country>\n",
            xml_escape(country)
        ));
    }
    if let Some(ph) = p.phone.as_deref().filter(|v| !v.trim().is_empty()) {
        x.push_str(&format!("{indent}  <Phone>{}</Phone>\n", xml_escape(ph)));
    }
    if !p.email.trim().is_empty() {
        x.push_str(&format!(
            "{indent}  <Email>{}</Email>\n",
            xml_escape(&p.email)
        ));
    }
    x.push_str(&format!("{indent}</Address>\n"));
    x
}

/// Net unit price as text with up to `decimals` places. Net prices: the
/// stored price. Gross prices: the line's net divided by the quantity.
fn unit_net_price(it: &InvoiceItem, line_net: i64, decimals: usize) -> String {
    let value = if rate_bp(it.tax_rate) == 0 || it.quantity == 0.0 || line_net == it.total_cents {
        it.unit_price_cents as f64 / 100.0
    } else {
        line_net as f64 / 100.0 / it.quantity
    };

    let text = format!("{:.*}", decimals, value);
    let text = text.trim_end_matches('0');
    let text = text
        .strip_suffix('.')
        .map_or(text.to_string(), |t| format!("{t}.00"));
    if text.split('.').nth(1).is_some_and(|f| f.len() == 1) {
        format!("{text}0")
    } else {
        text
    }
}

fn html_escape(s: &str) -> String {
    xml_escape(s).replace('\'', "&#39;")
}

/// 1234567 -> "12.345,67 EUR" (sign first).
pub fn format_eur_de(cents: i64) -> String {
    let neg = cents < 0;
    let c = cents.unsigned_abs();
    let euros = (c / 100).to_string();
    let mut grouped = String::new();
    for (i, ch) in euros.chars().enumerate() {
        if i > 0 && (euros.len() - i).is_multiple_of(3) {
            grouped.push('.');
        }
        grouped.push(ch);
    }
    format!(
        "{}{},{:02} EUR",
        if neg { "-" } else { "" },
        grouped,
        c % 100
    )
}

fn require_participant(party: &XrParty, who: &str) -> Result<(String, String), BillStoreError> {
    let scheme = party
        .peppol_scheme
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let id = party
        .peppol_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let (Some(scheme), Some(id)) = (scheme, id) else {
        return Err(BillStoreError::Validation(format!(
            "{who} needs a Peppol scheme and participant id"
        )));
    };
    if !scheme.chars().all(|c| c.is_ascii_digit()) || !(1..=4).contains(&scheme.len()) {
        return Err(BillStoreError::Validation(format!(
            "{who} Peppol scheme is a 1-4 digit ISO 6523 code"
        )));
    }
    if id.len() > 64 || id.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(BillStoreError::Validation(format!(
            "{who} Peppol id must be 1-64 characters without spaces"
        )));
    }
    Ok((scheme.to_string(), id.to_string()))
}

fn peppol_message_id(invoice_id: &str) -> String {
    let safe: String = invoice_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    format!("billcraft-{safe}-{}@local", Utc::now().timestamp_millis())
}

fn wrap_sbdh(ubl: &str, message_id: &str, sender: &str, receiver: &str) -> String {
    let body = strip_xml_decl(ubl);
    let (standard, root, doc_id) = peppol_document_type(ubl);
    let created = Utc::now().format("%Y-%m-%dT%H:%M:%SZ");
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<StandardBusinessDocument xmlns=\"http://www.unece.org/cefact/namespaces/StandardBusinessDocumentHeader\">\n\
  <StandardBusinessDocumentHeader>\n\
    <HeaderVersion>1.0</HeaderVersion>\n\
    <Sender><Identifier Authority=\"iso6523-actorid-upis\">{sender}</Identifier></Sender>\n\
    <Receiver><Identifier Authority=\"iso6523-actorid-upis\">{receiver}</Identifier></Receiver>\n\
    <DocumentIdentification>\n\
      <Standard>{standard}</Standard>\n\
      <TypeVersion>2.1</TypeVersion>\n\
      <InstanceIdentifier>{message_id}</InstanceIdentifier>\n\
      <Type>{root}</Type>\n\
      <CreationDateAndTime>{created}</CreationDateAndTime>\n\
    </DocumentIdentification>\n\
    <BusinessScope>\n\
      <Scope><Type>DOCUMENTID</Type><InstanceIdentifier>{doc_id}</InstanceIdentifier><Identifier>busdox-docid-qns</Identifier></Scope>\n\
      <Scope><Type>PROCESSID</Type><InstanceIdentifier>urn:fdc:peppol.eu:2017:poacc:billing:01:1.0</InstanceIdentifier><Identifier>cenbii-procid-ubl</Identifier></Scope>\n\
    </BusinessScope>\n\
  </StandardBusinessDocumentHeader>\n\
{body}\n\
</StandardBusinessDocument>\n",
        sender = xml_escape(sender),
        receiver = xml_escape(receiver),
        message_id = xml_escape(message_id),
    )
}

fn strip_xml_decl(xml: &str) -> &str {
    let trimmed = xml.trim_start();
    if let Some(rest) = trimmed.strip_prefix("<?xml") {
        if let Some(end) = rest.find('>') {
            return rest[end + 1..].trim_start();
        }
    }
    trimmed
}

fn money(cents: i64) -> String {
    format!("{:.2}", cents as f64 / 100.0)
}

fn tax_percent(rate: f64) -> String {
    let percent = (rate * 100.0).round();
    if percent.fract() == 0.0 {
        format!("{}", percent as i64)
    } else {
        format!("{percent}")
    }
}

fn format_qty(quantity: f64) -> String {
    if quantity.fract() == 0.0 {
        format!("{}", quantity as i64)
    } else {
        format!("{quantity}")
    }
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The IBAN in compact upper-case form, or a validation error naming `whose`
/// it is. Same rules as `craft_biz::at::validate_iban` (ISO 13616 mod-97,
/// 15 to 34 characters, Austrian IBANs exactly 20); kept here because this
/// crate does not depend on craft-biz.
fn checked_iban(input: &str, whose: &str) -> Result<String, BillStoreError> {
    let bad = |why: &str| BillStoreError::Validation(format!("{whose} IBAN is not valid: {why}"));
    let s: String = input
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_uppercase)
        .collect();
    if s.len() < 15 || s.len() > 34 || !s.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(bad("15 to 34 letters and digits are expected"));
    }
    let head = s.as_bytes();
    let starts_ok = head.first().is_some_and(u8::is_ascii_uppercase)
        && head.get(1).is_some_and(u8::is_ascii_uppercase)
        && head.get(2).is_some_and(u8::is_ascii_digit)
        && head.get(3).is_some_and(u8::is_ascii_digit);
    if !starts_ok {
        return Err(bad(
            "it must start with a country code and two check digits",
        ));
    }
    if s.starts_with("AT") && s.len() != 20 {
        return Err(bad("an Austrian IBAN has 20 characters"));
    }
    let mut rem: u32 = 0;
    for c in s.chars().skip(4).chain(s.chars().take(4)) {
        let v = c.to_digit(36).ok_or_else(|| bad("unexpected character"))?;
        rem = if v >= 10 {
            (rem * 100 + v) % 97
        } else {
            (rem * 10 + v) % 97
        };
    }
    if rem == 1 {
        Ok(s)
    } else {
        Err(bad("the check digits do not match"))
    }
}

fn party_xml(
    tag: &str,
    party: &XrParty,
    seller: bool,
    vat_id: &str,
    phone: &str,
    scheme: &str,
    endpoint_id: &str,
) -> String {
    let mut xml = format!("  <cac:{tag}>\n    <cac:Party>\n");
    xml.push_str(&format!(
        "      <cbc:EndpointID schemeID=\"{scheme}\">{}</cbc:EndpointID>\n",
        xml_escape(endpoint_id)
    ));
    xml.push_str("      <cac:PostalAddress>\n");
    xml.push_str(&format!(
        "        <cbc:StreetName>{}</cbc:StreetName>\n",
        xml_escape(&party.street)
    ));
    xml.push_str(&format!(
        "        <cbc:CityName>{}</cbc:CityName>\n",
        xml_escape(&party.city)
    ));
    xml.push_str(&format!(
        "        <cbc:PostalZone>{}</cbc:PostalZone>\n",
        xml_escape(&party.postcode)
    ));
    xml.push_str("        <cac:Country>\n");
    xml.push_str(&format!(
        "          <cbc:IdentificationCode>{}</cbc:IdentificationCode>\n",
        xml_escape(&party.country)
    ));
    xml.push_str("        </cac:Country>\n");
    xml.push_str("      </cac:PostalAddress>\n");
    if seller || !vat_id.is_empty() {
        xml.push_str("      <cac:PartyTaxScheme>\n");
        xml.push_str(&format!(
            "        <cbc:CompanyID>{}</cbc:CompanyID>\n",
            xml_escape(vat_id)
        ));
        xml.push_str("        <cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme>\n");
        xml.push_str("      </cac:PartyTaxScheme>\n");
    }
    xml.push_str("      <cac:PartyLegalEntity>\n");
    xml.push_str(&format!(
        "        <cbc:RegistrationName>{}</cbc:RegistrationName>\n",
        xml_escape(&party.name)
    ));
    xml.push_str("      </cac:PartyLegalEntity>\n");
    if seller {
        xml.push_str("      <cac:Contact>\n");
        xml.push_str(&format!(
            "        <cbc:Name>{}</cbc:Name>\n",
            xml_escape(&party.name)
        ));
        xml.push_str(&format!(
            "        <cbc:Telephone>{}</cbc:Telephone>\n",
            xml_escape(phone)
        ));
        xml.push_str(&format!(
            "        <cbc:ElectronicMail>{}</cbc:ElectronicMail>\n",
            xml_escape(&party.email)
        ));
        xml.push_str("      </cac:Contact>\n");
    }
    xml.push_str("    </cac:Party>\n");
    xml.push_str(&format!("  </cac:{tag}>\n"));
    xml
}

const UBL_INVOICE_NS: &str = "urn:oasis:names:specification:ubl:schema:xsd:Invoice-2";
const UBL_CREDIT_NOTE_NS: &str = "urn:oasis:names:specification:ubl:schema:xsd:CreditNote-2";
const XRECHNUNG_CUSTOMIZATION: &str =
    "urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0";

/// Peppol document type id of a UBL document BillCraft wrote: namespace,
/// root element, CustomizationID and UBL version, for example
/// `urn:oasis:...:Invoice-2::Invoice##urn:cen.eu:...:xrechnung_3.0::2.1`.
/// Returns the namespace, the root name and the id.
pub fn peppol_document_type(ubl: &str) -> (&'static str, &'static str, String) {
    let (ns, root) = if ubl.contains("<ubl:CreditNote") {
        (UBL_CREDIT_NOTE_NS, "CreditNote")
    } else {
        (UBL_INVOICE_NS, "Invoice")
    };
    (
        ns,
        root,
        format!("{ns}::{root}##{XRECHNUNG_CUSTOMIZATION}::2.1"),
    )
}

/// A Storno with its amounts turned positive, as a CreditNote states them.
/// The Storno stores negated quantities (and so negated line totals).
fn credit_view(mut inv: Invoice, mut items: Vec<InvoiceItem>) -> (Invoice, Vec<InvoiceItem>) {
    inv.net_cents = -inv.net_cents;
    inv.tax_cents = -inv.tax_cents;
    inv.gross_cents = -inv.gross_cents;
    for it in &mut items {
        it.quantity = -it.quantity;
        it.total_cents = -it.total_cents;
    }
    (inv, items)
}

/// The same line with a non-negative unit price: a negative price becomes a
/// positive price with the quantity negated, so the line total is unchanged.
fn positive_price(it: &InvoiceItem) -> InvoiceItem {
    let mut it = it.clone();
    if it.unit_price_cents < 0 {
        it.unit_price_cents = -it.unit_price_cents;
        it.quantity = -it.quantity;
    }
    it
}

fn ubl_category(bp: i64, note: Option<TaxNote>) -> &'static str {
    match (bp, note) {
        (0, Some(n)) => n.vat_category(),
        (0, None) => "Z",
        _ => "S",
    }
}

fn tax_and_totals(
    inv: &Invoice,
    items: &[InvoiceItem],
    note: Option<TaxNote>,
    rules: InvoiceRules,
) -> String {
    let currency = &inv.currency;
    let groups = tax_breakdown(items, inv.prices_gross);
    let mut xml = String::new();
    xml.push_str("  <cac:TaxTotal>\n");
    xml.push_str(&format!(
        "    <cbc:TaxAmount currencyID=\"{currency}\">{}</cbc:TaxAmount>\n",
        money(inv.tax_cents)
    ));
    for g in &groups {
        let category = ubl_category(g.rate_bp, note);
        xml.push_str("    <cac:TaxSubtotal>\n");
        xml.push_str(&format!(
            "      <cbc:TaxableAmount currencyID=\"{currency}\">{}</cbc:TaxableAmount>\n",
            money(g.net_cents)
        ));
        xml.push_str(&format!(
            "      <cbc:TaxAmount currencyID=\"{currency}\">{}</cbc:TaxAmount>\n",
            money(g.tax_cents)
        ));
        xml.push_str("      <cac:TaxCategory>\n");
        xml.push_str(&format!("        <cbc:ID>{category}</cbc:ID>\n"));
        xml.push_str(&format!(
            "        <cbc:Percent>{}</cbc:Percent>\n",
            g.percent_text()
        ));
        if category != "S" && category != "Z" {
            if let Some(n) = note {
                xml.push_str(&format!(
                    "        <cbc:TaxExemptionReason>{}</cbc:TaxExemptionReason>\n",
                    xml_escape(n.printed_text_for(rules))
                ));
            }
        }
        xml.push_str("        <cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme>\n");
        xml.push_str("      </cac:TaxCategory>\n");
        xml.push_str("    </cac:TaxSubtotal>\n");
    }
    xml.push_str("  </cac:TaxTotal>\n");
    xml.push_str("  <cac:LegalMonetaryTotal>\n");
    xml.push_str(&format!(
        "    <cbc:LineExtensionAmount currencyID=\"{currency}\">{}</cbc:LineExtensionAmount>\n",
        money(inv.net_cents)
    ));
    xml.push_str(&format!(
        "    <cbc:TaxExclusiveAmount currencyID=\"{currency}\">{}</cbc:TaxExclusiveAmount>\n",
        money(inv.net_cents)
    ));
    xml.push_str(&format!(
        "    <cbc:TaxInclusiveAmount currencyID=\"{currency}\">{}</cbc:TaxInclusiveAmount>\n",
        money(inv.gross_cents)
    ));
    xml.push_str(&format!(
        "    <cbc:PayableAmount currencyID=\"{currency}\">{}</cbc:PayableAmount>\n",
        money(inv.gross_cents)
    ));
    xml.push_str("  </cac:LegalMonetaryTotal>\n");
    xml
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal Austrian seller, if none is stored yet.
    fn seller_for_test(store: &BillStore) -> Result<(), String> {
        if store
            .get_xrechnung_party("seller")
            .map_err(|e| e.to_string())?
            .is_none()
        {
            store
                .save_xrechnung_party(
                    "seller",
                    &XrParty {
                        name: "Test Seller e.U.".into(),
                        street: "Testgasse 1".into(),
                        city: "Wien".into(),
                        postcode: "1010".into(),
                        country: "AT".into(),
                        email: "seller@example.test".into(),
                        vat_id: Some("ATU12345678".into()),
                        phone: Some("+431111".into()),
                        iban: Some("AT611904300234573201".into()),
                        buyer_reference: None,
                        peppol_scheme: None,
                        peppol_id: None,
                    },
                )
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Seller, supply date = invoice date, issue.
    fn issue_for_test(store: &BillStore, id: &str) -> Result<Invoice, String> {
        seller_for_test(store)?;
        let inv = store.get_invoice(id).map_err(|e| e.to_string())?;
        store
            .set_draft_details(
                id,
                &DraftDetails {
                    supply_date: Some(inv.issue_date),
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?;
        store
            .issue_invoice(id, &IssueOptions::default())
            .map_err(|e| e.to_string())
    }

    fn draft_for_test(
        store: &BillStore,
        id: &str,
        date: (i32, u32, u32),
        lines: &[(f64, i64, f64)],
    ) -> Result<(), String> {
        let d = NaiveDate::from_ymd_opt(date.0, date.1, date.2).ok_or("date")?;
        store
            .create_invoice(
                id,
                "c1",
                "Kunde GmbH",
                "k@example.test",
                None,
                None,
                None,
                d,
                d + chrono::Days::new(14),
                None,
            )
            .map_err(|e| e.to_string())?;
        for (qty, cents, rate) in lines {
            store
                .add_item(id, "Arbeit", *qty, *cents, *rate)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    #[test]
    fn issued_invoice_is_locked_in_store_and_in_sqlite() -> Result<(), String> {
        let store = BillStore::open_in_memory().map_err(|e| e.to_string())?;
        draft_for_test(&store, "A", (2026, 3, 1), &[(1.0, 10000, 0.20)])?;
        issue_for_test(&store, "A")?;
        match store.add_item("A", "more", 1.0, 100, 0.20) {
            Err(BillStoreError::Locked(_)) => {}
            other => return Err(format!("add_item on issued: {other:?}")),
        }
        let raw = |sql: &str| store.conn.execute(sql, []).map_err(|e| e.to_string());
        for sql in [
            "INSERT INTO invoice_items (id, invoice_id, position, description, quantity, unit_price_cents, tax_rate, total_cents) VALUES ('x', 'A', 9, 'sneak', 1, 1, 0.2, 1)",
            "UPDATE invoice_items SET unit_price_cents = 1 WHERE invoice_id = 'A'",
            "DELETE FROM invoice_items WHERE invoice_id = 'A'",
            "UPDATE invoices SET gross_cents = 1 WHERE id = 'A'",
            "UPDATE invoices SET number = 'RE-X' WHERE id = 'A'",
            "UPDATE invoices SET status = 'draft' WHERE id = 'A'",
            "DELETE FROM invoices WHERE id = 'A'",
        ] {
            match raw(sql) {
                Err(e) if e.contains("LOCKED") => {}
                other => return Err(format!("{sql}: expected LOCKED, got {other:?}")),
            }
        }
        // Payment status and legal hold still change.
        store
            .update_status("A", InvoiceStatus::Paid)
            .map_err(|e| e.to_string())?;
        store
            .set_legal_hold("A", "tester", "audit")
            .map_err(|e| e.to_string())?;
        if store.update_status("A", InvoiceStatus::Draft).is_ok()
            || store.update_status("A", InvoiceStatus::Canceled).is_ok()
        {
            return Err("back to draft or plain cancel must fail".into());
        }
        // A draft can still be edited and deleted.
        draft_for_test(&store, "B", (2026, 3, 2), &[(1.0, 500, 0.20)])?;
        let line = store.get_items("B").map_err(|e| e.to_string())?;
        store
            .delete_item("B", &line[0].id)
            .map_err(|e| e.to_string())?;
        store.delete_draft("B").map_err(|e| e.to_string())?;
        if store.get_invoice("B").is_ok() {
            return Err("draft should be gone".into());
        }
        if store.delete_draft("A").is_ok() {
            return Err("issued invoice must not be deleted".into());
        }
        Ok(())
    }

    #[test]
    fn numbers_run_per_series_and_reset_each_year() -> Result<(), String> {
        let store = BillStore::open_in_memory().map_err(|e| e.to_string())?;
        for (id, date) in [
            ("D1", (2026, 1, 10)),
            ("D2", (2026, 1, 11)),
            ("D3", (2027, 1, 2)),
        ] {
            draft_for_test(&store, id, date, &[(1.0, 1000, 0.20)])?;
        }
        let n = |id: &str| -> Result<String, String> {
            Ok(issue_for_test(&store, id)?.number.unwrap_or_default())
        };
        if n("D1")? != "RE-2026-00001" || n("D2")? != "RE-2026-00002" || n("D3")? != "RE-2027-00001"
        {
            return Err("unexpected numbers".into());
        }
        // A draft dated before the last issued invoice of the series is refused,
        // and the failed attempt uses up no number.
        draft_for_test(&store, "OLD", (2026, 12, 1), &[(1.0, 1000, 0.20)])?;
        if issue_for_test(&store, "OLD").is_ok() {
            return Err("an earlier date must not get the next number".into());
        }
        draft_for_test(&store, "D4", (2027, 1, 3), &[(1.0, 1000, 0.20)])?;
        if n("D4")? != "RE-2027-00002" {
            return Err("rollback should leave no gap".into());
        }
        // Issuing with a new date moves the due date with it.
        let inv = store
            .issue_invoice(
                "OLD",
                &IssueOptions {
                    issue_date: NaiveDate::from_ymd_opt(2027, 2, 1),
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?;
        if inv.number.as_deref() != Some("RE-2027-00003")
            || inv.due_date != NaiveDate::from_ymd_opt(2027, 2, 15).ok_or("date")?
        {
            return Err(format!("re-dated issue: {:?} {}", inv.number, inv.due_date));
        }
        store
            .create_series("SHOP", "WS", false)
            .map_err(|e| e.to_string())?;
        draft_for_test(&store, "S1", (2027, 2, 2), &[(1.0, 1000, 0.20)])?;
        store
            .set_draft_details(
                "S1",
                &DraftDetails {
                    supply_date: NaiveDate::from_ymd_opt(2027, 2, 2),
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?;
        let s1 = store
            .issue_invoice(
                "S1",
                &IssueOptions {
                    series: Some("SHOP".into()),
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?;
        if s1.number.as_deref() != Some("WS-00001") {
            return Err(format!("shop series: {:?}", s1.number));
        }
        if store
            .find_invoice("WS-00001")
            .map_err(|e| e.to_string())?
            .id
            != "S1"
        {
            return Err("find by number".into());
        }
        Ok(())
    }

    #[test]
    fn issue_checks_the_section_11_fields() -> Result<(), String> {
        let store = BillStore::open_in_memory().map_err(|e| e.to_string())?;
        // 600 EUR net + 20 %: above the small-invoice limit.
        draft_for_test(
            &store,
            "P",
            (2026, 5, 4),
            &[(1.0, 60000, 0.20), (1.0, 0, 0.0)],
        )?;
        let problems = store
            .issue_problems("P")
            .map_err(|e| e.to_string())?
            .join(" | ");
        for expect in [
            "your company is missing",
            "customer's address",
            "delivery/service date",
            "0 % USt need a tax note",
        ] {
            if !problems.contains(expect) {
                return Err(format!("missing {expect:?} in {problems}"));
            }
        }
        if store.issue_invoice("P", &IssueOptions::default()).is_ok() {
            return Err("incomplete draft must not be issued".into());
        }
        seller_for_test(&store)?;
        store
            .set_customer_address("P", "Hauptplatz 1", "8010", "Graz", "at")
            .map_err(|e| e.to_string())?;
        store
            .set_draft_details(
                "P",
                &DraftDetails {
                    service_from: NaiveDate::from_ymd_opt(2026, 4, 1),
                    service_to: NaiveDate::from_ymd_opt(2026, 4, 30),
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?;
        let left = store.issue_problems("P").map_err(|e| e.to_string())?;
        if left.len() != 1 || !left[0].contains("tax note") {
            return Err(format!("only the 0 % line should be left: {left:?}"));
        }
        // Registered company: FN, court and seat.
        store
            .set_company_profile(&CompanyProfile {
                legal_form: "GmbH".into(),
                ..Default::default()
            })
            .map_err(|e| e.to_string())?;
        if !store
            .issue_problems("P")
            .map_err(|e| e.to_string())?
            .iter()
            .any(|p| p.contains("Firmenbuch"))
        {
            return Err("GmbH needs FN".into());
        }
        // Over 10,000 EUR gross a business customer's UID is required.
        draft_for_test(&store, "BIG", (2026, 5, 5), &[(1.0, 900000, 0.20)])?;
        if !store
            .issue_problems("BIG")
            .map_err(|e| e.to_string())?
            .iter()
            .any(|p| p.contains("UID is required"))
        {
            return Err("UID over 10k".into());
        }
        store
            .set_draft_details(
                "BIG",
                &DraftDetails {
                    customer_kind: Some("consumer".into()),
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?;
        if store
            .issue_problems("BIG")
            .map_err(|e| e.to_string())?
            .iter()
            .any(|p| p.contains("UID is required"))
        {
            return Err("consumer needs no UID".into());
        }
        // Reverse charge: 0 % lines and the customer's UID.
        draft_for_test(&store, "RC", (2026, 5, 6), &[(1.0, 10000, 0.0)])?;
        store
            .set_draft_details(
                "RC",
                &DraftDetails {
                    tax_note: Some(Some(TaxNote::ReverseCharge)),
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?;
        if !store
            .issue_problems("RC")
            .map_err(|e| e.to_string())?
            .iter()
            .any(|p| p.contains("reverse charge"))
        {
            return Err("reverse charge needs UID".into());
        }
        // Kleinunternehmer: no UID needed, 0 % lines, note set at issue.
        let ku = BillStore::open_in_memory().map_err(|e| e.to_string())?;
        seller_for_test(&ku)?;
        ku.set_company_profile(&CompanyProfile {
            kleinunternehmer: true,
            ..Default::default()
        })
        .map_err(|e| e.to_string())?;
        draft_for_test(&ku, "K", (2026, 5, 7), &[(2.0, 5000, 0.0)])?;
        let k = issue_for_test(&ku, "K")?;
        if k.tax_note.as_deref() != Some("kleinunternehmer") || k.tax_cents != 0 {
            return Err(format!("Kleinunternehmer invoice: {:?}", k.tax_note));
        }
        Ok(())
    }

    #[test]
    fn tax_is_computed_per_rate_not_per_line() -> Result<(), String> {
        let store = BillStore::open_in_memory().map_err(|e| e.to_string())?;
        // Three lines of 0.05 net at 10 %: per line 0.005 -> 0.01 each (0.03),
        // per rate 0.15 * 10 % = 0.015 -> 0.02.
        draft_for_test(
            &store,
            "T",
            (2026, 6, 1),
            &[
                (1.0, 5, 0.10),
                (1.0, 5, 0.10),
                (1.0, 5, 0.10),
                (1.0, 1000, 0.20),
            ],
        )?;
        let inv = store.get_invoice("T").map_err(|e| e.to_string())?;
        let groups = store.tax_breakdown("T").map_err(|e| e.to_string())?;
        if inv.tax_cents != 202
            || groups.len() != 2
            || groups[0].rate_bp != 2000
            || groups[1].tax_cents != 2
        {
            return Err(format!("tax {} groups {groups:?}", inv.tax_cents));
        }
        if div_round(-15, 10) != -2 || div_round(15, 10) != 2 || div_round(14, 10) != 1 {
            return Err("half away from zero".into());
        }
        if format_eur_de(-123456789) != "-1.234.567,89 EUR" || format_eur_de(5) != "0,05 EUR" {
            return Err(format_eur_de(-123456789));
        }
        Ok(())
    }

    #[test]
    fn gross_prices_keep_the_paid_total_exact() -> Result<(), String> {
        let store = BillStore::open_in_memory().map_err(|e| e.to_string())?;
        // 120.00 at 13 %: no whole-cent net gives exactly 120.00 with VAT on
        // the net, so a shop sale is booked with gross prices.
        draft_for_test(&store, "G", (2026, 6, 2), &[(1.0, 12000, 0.13)])?;
        let net_mode = store.get_invoice("G").map_err(|e| e.to_string())?;
        if net_mode.gross_cents == 12000 {
            return Err("net mode was expected to add VAT on top".into());
        }
        let inv = store
            .set_draft_details(
                "G",
                &DraftDetails {
                    prices_gross: Some(true),
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?;
        if inv.gross_cents != 12000 || inv.tax_cents != 1381 || inv.net_cents != 10619 {
            return Err(format!("gross mode {inv:?}"));
        }
        // Several lines at two rates: line nets add up to each rate's net.
        draft_for_test(
            &store,
            "M",
            (2026, 6, 3),
            &[(3.0, 999, 0.20), (1.0, 1001, 0.20), (2.0, 333, 0.10)],
        )?;
        store
            .set_draft_details(
                "M",
                &DraftDetails {
                    prices_gross: Some(true),
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?;
        let items = store.get_items("M").map_err(|e| e.to_string())?;
        let groups = tax_breakdown(&items, true);
        let nets = line_nets(&items, true);
        let net20: i64 = nets[0] + nets[1];
        if net20 != groups[0].net_cents || nets[2] != groups[1].net_cents {
            return Err(format!("{nets:?} vs {groups:?}"));
        }
        let m = store.get_invoice("M").map_err(|e| e.to_string())?;
        if m.gross_cents != 2997 + 1001 + 666 {
            return Err(format!("gross {}", m.gross_cents));
        }
        Ok(())
    }

    #[test]
    fn storno_cancels_an_issued_invoice_with_a_credit_document() -> Result<(), String> {
        let store = BillStore::open_in_memory().map_err(|e| e.to_string())?;
        draft_for_test(&store, "X", (2026, 7, 1), &[(2.0, 10000, 0.20)])?;
        issue_for_test(&store, "X")?;
        if store.cancel_invoice("X", " ", "tester", None).is_ok() {
            return Err("empty reason".into());
        }
        let st = store
            .cancel_invoice(
                "X",
                "Falscher Kunde",
                "tester",
                NaiveDate::from_ymd_opt(2026, 7, 3),
            )
            .map_err(|e| e.to_string())?;
        if st.number.as_deref() != Some("GS-2026-00001")
            || st.gross_cents != -24000
            || st.cancels.as_deref() != Some("X")
            || !st.is_storno()
            || st.status != InvoiceStatus::Canceled
        {
            return Err(format!("storno: {st:?}"));
        }
        // Neither the original nor its Storno is a receivable any more, also
        // for readers that only look at the status column.
        let open: i64 = store
            .conn
            .query_row(
                "SELECT COALESCE(SUM(gross_cents), 0) FROM invoices WHERE status IN ('issued', 'overdue')",
                [],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if open != 0 {
            return Err(format!("open receivables after Storno: {open}"));
        }
        let orig = store.get_invoice("X").map_err(|e| e.to_string())?;
        if orig.status != InvoiceStatus::Canceled
            || orig.canceled_by.as_deref() != Some(st.id.as_str())
            || orig.gross_cents != 24000
            || orig.number.as_deref() != Some("RE-2026-00001")
        {
            return Err(format!("original: {orig:?}"));
        }
        if store.cancel_invoice("X", "again", "tester", None).is_ok()
            || store
                .cancel_invoice(&st.id, "storno of storno", "tester", None)
                .is_ok()
            || store.update_status(&st.id, InvoiceStatus::Paid).is_ok()
        {
            return Err("double cancel / storno status must fail".into());
        }
        let eb = store
            .export_ebinterface(&st.id)
            .map_err(|e| e.to_string())?;
        if !eb.contains("DocumentType=\"CreditMemo\"")
            || !eb.contains("<CancelledOriginalDocument>")
            || !eb.contains("<TotalGrossAmount>-240.00</TotalGrossAmount>")
        {
            return Err(eb);
        }
        // The Storno's XRechnung CreditNote is checked in
        // storno_exports_as_xrechnung_credit_note; here the test buyer has
        // no XRechnung party, so the export names what is missing.
        match store.export_xrechnung(&st.id) {
            Err(BillStoreError::Validation(m)) if m.contains("party") => {}
            other => return Err(format!("storno XRechnung without buyer party: {other:?}")),
        }
        let html = store.export_html(&st.id).map_err(|e| e.to_string())?;
        if !html.contains("Stornorechnung GS-2026-00001")
            || !html.contains("Storniert Rechnung RE-2026-00001")
        {
            return Err("storno print".into());
        }
        // Correction: copy the original as a new draft.
        let copy = store.copy_as_draft("X", "X2").map_err(|e| e.to_string())?;
        if copy.status != InvoiceStatus::Draft || copy.gross_cents != 24000 || copy.number.is_some()
        {
            return Err(format!("copy: {copy:?}"));
        }
        // A draft is simply canceled, without a Storno.
        draft_for_test(&store, "Y", (2026, 7, 4), &[(1.0, 100, 0.20)])?;
        let y = store
            .cancel_invoice("Y", "not needed", "tester", None)
            .map_err(|e| e.to_string())?;
        if y.status != InvoiceStatus::Canceled || y.canceled_by.is_some() {
            return Err("draft cancel".into());
        }
        Ok(())
    }

    #[test]
    fn xrechnung_uses_frozen_names_and_current_routing() -> Result<(), String> {
        let store = BillStore::open_in_memory().map_err(|e| e.to_string())?;
        let party = |name: &str, email: &str, vat: Option<&str>| XrParty {
            name: name.into(),
            street: "Testgasse 1".into(),
            city: "Wien".into(),
            postcode: "1010".into(),
            country: "AT".into(),
            email: email.into(),
            vat_id: vat.map(Into::into),
            phone: None,
            iban: None,
            buyer_reference: None,
            peppol_scheme: None,
            peppol_id: None,
        };
        let mut seller = party("Frozen Seller GmbH", "s@example.test", Some("ATU12345678"));
        seller.iban = Some("AT611904300234573201".into());
        store
            .save_xrechnung_party("seller", &seller)
            .map_err(|e| e.to_string())?;
        draft_for_test(&store, "XR-1", (2026, 11, 2), &[(1.0, 10_000, 0.2)])?;
        store
            .save_xrechnung_party("XR-1", &party("Kunde GmbH", "k@example.test", None))
            .map_err(|e| e.to_string())?;
        store
            .set_draft_details(
                "XR-1",
                &DraftDetails {
                    supply_date: NaiveDate::from_ymd_opt(2026, 11, 2),
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?;
        let issued = store
            .issue_invoice("XR-1", &IssueOptions::default())
            .map_err(|e| e.to_string())?;
        let number = issued.number.ok_or("number")?;

        // After issue: the company is renamed, and the phone, Leitweg-ID and
        // Peppol ids needed for XRechnung are filled in.
        seller.name = "Renamed Seller GmbH".into();
        seller.phone = Some("+43 1 2345678".into());
        seller.peppol_scheme = Some("9914".into());
        seller.peppol_id = Some("ATU12345678".into());
        store
            .save_xrechnung_party("seller", &seller)
            .map_err(|e| e.to_string())?;
        let mut buyer = party("Kunde GmbH", "k@example.test", None);
        buyer.buyer_reference = Some("04011000-12345-67".into());
        buyer.peppol_scheme = Some("0204".into());
        buyer.peppol_id = Some("04011000-12345-67".into());
        store
            .save_xrechnung_party("XR-1", &buyer)
            .map_err(|e| e.to_string())?;

        let xml = store.export_xrechnung(&number).map_err(|e| e.to_string())?;
        assert!(xml.contains("Frozen Seller GmbH"), "{xml}");
        assert!(!xml.contains("Renamed Seller GmbH"));
        assert!(xml.contains("04011000-12345-67"));
        assert!(xml.contains("+43 1 2345678"));
        assert!(xml.contains(&format!("<cbc:ID>{number}</cbc:ID>")));
        Ok(())
    }

    /// An Austrian party with everything XRechnung asks for and the given IBAN.
    fn party_with_iban(iban: Option<&str>) -> XrParty {
        XrParty {
            name: "Test Seller e.U.".into(),
            street: "Testgasse 1".into(),
            city: "Wien".into(),
            postcode: "1010".into(),
            country: "AT".into(),
            email: "seller@example.test".into(),
            vat_id: Some("ATU12345678".into()),
            phone: Some("+43 1 2345678".into()),
            iban: iban.map(Into::into),
            buyer_reference: Some("04011000-12345-67".into()),
            peppol_scheme: Some("9914".into()),
            peppol_id: Some("ATU12345678".into()),
        }
    }

    /// Issued invoice `id` from a seller with `seller_iban` to a customer with
    /// `customer_iban`.
    fn issued_with_ibans(
        store: &BillStore,
        id: &str,
        seller_iban: &str,
        customer_iban: Option<&str>,
    ) -> Result<(), String> {
        store
            .save_xrechnung_party("seller", &party_with_iban(Some(seller_iban)))
            .map_err(|e| e.to_string())?;
        let day = NaiveDate::from_ymd_opt(2026, 11, 2).ok_or("date")?;
        store
            .create_invoice(
                id,
                "c1",
                "Kunde GmbH",
                "k@example.test",
                None,
                customer_iban,
                None,
                day,
                day + chrono::Days::new(14),
                None,
            )
            .map_err(|e| e.to_string())?;
        store
            .add_item(id, "Arbeit", 1.0, 10_000, 0.2)
            .map_err(|e| e.to_string())?;
        store
            .save_xrechnung_party(id, &party_with_iban(None))
            .map_err(|e| e.to_string())?;
        issue_for_test(store, id)?;
        Ok(())
    }

    #[test]
    fn sepa_direct_debit_is_refused_until_mandates_exist() -> Result<(), String> {
        let store = BillStore::open_in_memory().map_err(|e| e.to_string())?;
        issued_with_ibans(
            &store,
            "DD-1",
            "AT611904300234573201",
            Some("DE75512108001245126199"),
        )?;
        let out = store.export_sepa_direct_debit(
            &["DD-1".to_string()],
            "Test Seller e.U.",
            "AT611904300234573201",
            "BKAUATWW",
            "AT99ZZZ00000000001",
        );
        match out {
            Ok(xml) => Err(format!("a direct debit file was built:\n{xml}")),
            Err(e) => {
                let msg = e.to_string();
                if msg.contains(SEPA_DIRECT_DEBIT_UNAVAILABLE) && !msg.contains('<') {
                    Ok(())
                } else {
                    Err(msg)
                }
            }
        }
    }

    #[test]
    fn exports_refuse_a_seller_iban_that_fails_the_check() -> Result<(), String> {
        let store = BillStore::open_in_memory().map_err(|e| e.to_string())?;
        // Last digit of a valid IBAN changed: the mod-97 check fails.
        issued_with_ibans(&store, "IB-1", "AT611904300234573202", None)?;
        for (what, out) in [
            ("ebInterface", store.export_ebinterface("IB-1")),
            ("HTML", store.export_html("IB-1")),
            ("XRechnung", store.export_xrechnung("IB-1")),
        ] {
            match out {
                Ok(_) => return Err(format!("{what} wrote an IBAN that fails the check")),
                Err(e) => {
                    let msg = e.to_string();
                    if !msg.contains("seller IBAN is not valid") {
                        return Err(format!("{what}: {msg}"));
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn credit_note_refuses_a_customer_iban_that_fails_the_check() -> Result<(), String> {
        let store = BillStore::open_in_memory().map_err(|e| e.to_string())?;
        issued_with_ibans(
            &store,
            "IB-2",
            "AT611904300234573201",
            Some("DE75512108001245126190"),
        )?;
        // The invoice itself is paid to the seller: the customer IBAN is not written.
        store.export_xrechnung("IB-2").map_err(|e| e.to_string())?;
        let storno = store
            .cancel_invoice(
                "IB-2",
                "Falscher Kunde",
                "tester",
                NaiveDate::from_ymd_opt(2026, 11, 20),
            )
            .map_err(|e| e.to_string())?;
        match store.export_xrechnung(&storno.id) {
            Ok(_) => Err("the credit note wrote an IBAN that fails the check".into()),
            Err(e) => {
                let msg = e.to_string();
                if msg.contains("customer IBAN is not valid") {
                    Ok(())
                } else {
                    Err(msg)
                }
            }
        }
    }

    #[test]
    fn exports_write_a_valid_iban_in_compact_form() -> Result<(), String> {
        let store = BillStore::open_in_memory().map_err(|e| e.to_string())?;
        issued_with_ibans(&store, "IB-3", "at61 1904 3002 3457 3201", None)?;
        let eb = store
            .export_ebinterface("IB-3")
            .map_err(|e| e.to_string())?;
        if !eb.contains("<IBAN>AT611904300234573201</IBAN>") {
            return Err(format!("ebInterface IBAN not compact:\n{eb}"));
        }
        let xr = store.export_xrechnung("IB-3").map_err(|e| e.to_string())?;
        if !xr.contains("<cbc:ID>AT611904300234573201</cbc:ID>") {
            return Err(format!("XRechnung IBAN not compact:\n{xr}"));
        }
        store.export_html("IB-3").map_err(|e| e.to_string())?;
        Ok(())
    }

    #[test]
    fn customer_is_frozen_and_html_shows_the_fields() -> Result<(), String> {
        let store = BillStore::open_in_memory().map_err(|e| e.to_string())?;
        draft_for_test(&store, "H", (2026, 8, 1), &[(1.0, 50000, 0.20)])?;
        let draft_html = store.export_html("H").map_err(|e| e.to_string())?;
        if !draft_html.contains("ENTWURF") {
            return Err("draft mark".into());
        }
        store
            .set_customer_address("H", "Ring 1", "1010", "Wien", "AT")
            .map_err(|e| e.to_string())?;
        issue_for_test(&store, "H")?;
        if store
            .set_customer_address("H", "Other 2", "1010", "Wien", "AT")
            .is_ok()
        {
            return Err("address of an issued invoice must not change".into());
        }
        let mut party = store
            .get_xrechnung_party("H")
            .map_err(|e| e.to_string())?
            .ok_or("party")?;
        party.buyer_reference = Some("PO-7".into());
        store
            .save_xrechnung_party("H", &party)
            .map_err(|e| e.to_string())?;
        party.street = "Changed 3".into();
        match store.save_xrechnung_party("H", &party) {
            Err(BillStoreError::Locked(_)) => {}
            other => return Err(format!("frozen customer: {other:?}")),
        }
        let html = store.export_html("H").map_err(|e| e.to_string())?;
        for expect in [
            "Rechnung RE-2026-00001",
            "Ring 1",
            "UID: ATU12345678",
            "Rechnungsdatum = Leistungsdatum",
            "600,00 EUR",
            "USt 20 %",
        ] {
            if !html.contains(expect) {
                return Err(format!("html lacks {expect:?}"));
            }
        }
        if html.contains("ENTWURF") {
            return Err("issued invoice shows ENTWURF".into());
        }
        Ok(())
    }

    /// Writes sample ebInterface files for the XSD check in
    /// scripts/validate-ebinterface.py (run by hand, needs Python + lxml).
    #[test]
    fn ebinterface_samples_for_schema_check() -> Result<(), String> {
        let store = BillStore::open_in_memory().map_err(|e| e.to_string())?;
        store.seed_northwind_demo().map_err(|e| e.to_string())?;
        draft_for_test(&store, "RC", (2026, 9, 1), &[(3.0, 12000, 0.0)])?;
        store
            .set_draft_details(
                "RC",
                &DraftDetails {
                    tax_note: Some(Some(TaxNote::ReverseCharge)),
                    customer_uid: Some(Some("DE123456789".into())),
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?;
        store
            .set_customer_address("RC", "Allee 5", "10115", "Berlin", "DE")
            .map_err(|e| e.to_string())?;
        issue_for_test(&store, "RC")?;
        let st = store
            .cancel_invoice("NW-10249", "demo storno", "tester", None)
            .map_err(|e| e.to_string())?;
        draft_for_test(
            &store,
            "GR",
            (2026, 9, 2),
            &[(3.0, 999, 0.20), (1.0, 12000, 0.13)],
        )?;
        store
            .set_draft_details(
                "GR",
                &DraftDetails {
                    prices_gross: Some(true),
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?;
        issue_for_test(&store, "GR")?;
        let dir = std::env::temp_dir().join("billcraft-ebinterface-samples");
        let _ = std::fs::create_dir_all(&dir);
        for id in ["NW-10248", "NW-10250", "RC", "GR", st.id.as_str()] {
            let xml = store.export_ebinterface(id).map_err(|e| e.to_string())?;
            if xml.contains("eb:") || !xml.contains("<Biller>") {
                return Err(format!("{id}: old ebInterface shape"));
            }
            std::fs::write(dir.join(format!("{id}.xml")), xml).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    #[test]
    fn test_invoice_creation_and_recalculation() {
        let xr = invoice_fixture_xrechnung();
        assert!(xr.contains("xrechnung_3.0"));
    }

    /// An issued invoice with a discount line (negative price) and its
    /// Storno; returns both XRechnung documents (Invoice, CreditNote).
    #[allow(clippy::unwrap_used)]
    fn storno_fixture_xrechnung() -> (String, String) {
        let store = BillStore::open_in_memory().unwrap();
        store
            .create_invoice(
                "DISC-001",
                "cust_acme",
                "ACME Corp GmbH",
                "finance@acme.at",
                None,
                Some("DE75512108001245126199"),
                None,
                NaiveDate::from_ymd_opt(2026, 11, 2).unwrap(),
                NaiveDate::from_ymd_opt(2026, 11, 16).unwrap(),
                None,
            )
            .unwrap();
        store
            .add_item("DISC-001", "Wartung", 2.0, 150000, 0.20)
            .unwrap();
        store
            .add_item("DISC-001", "Rabatt 5 % (USt 20 %)", 1.0, -15000, 0.20)
            .unwrap();
        let party =
            |name: &str, vat: Option<&str>, reference: Option<&str>, scheme: &str, id: &str| {
                XrParty {
                    name: name.into(),
                    street: "Testgasse 1".into(),
                    city: "Berlin".into(),
                    postcode: "10115".into(),
                    country: "DE".into(),
                    email: "x@info.de".into(),
                    vat_id: vat.map(str::to_string),
                    phone: Some("+49 1234-5678".into()),
                    iban: Some("DE79000000001234567890".into()),
                    buyer_reference: reference.map(str::to_string),
                    peppol_scheme: Some(scheme.into()),
                    peppol_id: Some(id.into()),
                }
            };
        store
            .save_xrechnung_party(
                "seller",
                &party(
                    "BillCraft Test Seller",
                    Some("DE123456789"),
                    None,
                    "9930",
                    "DE123456789",
                ),
            )
            .unwrap();
        store
            .save_xrechnung_party(
                "DISC-001",
                &party(
                    "ACME Corp GmbH",
                    None,
                    Some("04011000-12345-03"),
                    "0204",
                    "04011000-12345-03",
                ),
            )
            .unwrap();
        store
            .set_draft_details(
                "DISC-001",
                &DraftDetails {
                    supply_date: NaiveDate::from_ymd_opt(2026, 10, 30),
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .issue_invoice("DISC-001", &IssueOptions::default())
            .unwrap();
        let invoice = store.export_xrechnung("DISC-001").unwrap();
        let st = store
            .cancel_invoice(
                "DISC-001",
                "Falscher Kunde",
                "tester",
                NaiveDate::from_ymd_opt(2026, 11, 20),
            )
            .unwrap();
        let credit = store.export_xrechnung(&st.id).unwrap();
        (invoice, credit)
    }

    #[test]
    fn storno_exports_as_xrechnung_credit_note() -> Result<(), String> {
        let (invoice, credit) = storno_fixture_xrechnung();
        // BR-27: no negative item price, also for the discount line.
        if invoice.contains("<cbc:PriceAmount currencyID=\"EUR\">-") {
            return Err("negative item price in the invoice".into());
        }
        for needle in [
            "<ubl:CreditNote xmlns:ubl=\"urn:oasis:names:specification:ubl:schema:xsd:CreditNote-2\"",
            "<cbc:CreditNoteTypeCode>381</cbc:CreditNoteTypeCode>",
            "<cbc:ID>GS-2026-00001</cbc:ID>",
            "<cac:InvoiceDocumentReference>\n      <cbc:ID>RE-2026-00001</cbc:ID>\n      <cbc:IssueDate>2026-11-02</cbc:IssueDate>",
            // 2 x 1500.00 - 150.00 = 2850.00 net, 570.00 VAT, 3420.00 gross.
            "<cbc:PayableAmount currencyID=\"EUR\">3420.00</cbc:PayableAmount>",
            "<cbc:CreditedQuantity unitCode=\"C62\">2</cbc:CreditedQuantity>",
            "<cbc:CreditedQuantity unitCode=\"C62\">-1</cbc:CreditedQuantity>",
            // The refund goes to the customer's IBAN.
            "<cbc:ID>DE75512108001245126199</cbc:ID>",
            "</ubl:CreditNote>",
        ] {
            if !credit.contains(needle) {
                return Err(format!("missing {needle:?} in\n{credit}"));
            }
        }
        if credit.contains("<cbc:DueDate>") || credit.contains("-150.00</cbc:PriceAmount>") {
            return Err(format!("due date or negative price in\n{credit}"));
        }
        let (ns, root, id) = peppol_document_type(&credit);
        if ns != UBL_CREDIT_NOTE_NS
            || root != "CreditNote"
            || id != "urn:oasis:names:specification:ubl:schema:xsd:CreditNote-2::CreditNote##urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0::2.1"
        {
            return Err(format!("document type {id}"));
        }
        Ok(())
    }

    /// The KoSIT check needs the validator jar and the XRechnung configuration
    /// in target/xrechnung-validator (scripts/fetch-kosit-validator.ps1) and
    /// Java 11+. Run with `cargo test -p billcraft-store -- --ignored`.
    #[test]
    #[ignore = "needs the KoSIT validator: run scripts/fetch-kosit-validator.ps1, then cargo test -p billcraft-store -- --ignored"]
    #[allow(clippy::unwrap_used)]
    fn kosit_validator_accepts_xrechnung_export() {
        let dir = std::env::temp_dir().join(format!("billcraft-xr-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let (discount, credit_note) = storno_fixture_xrechnung();
        for (name, xr) in [
            ("INV-001", invoice_fixture_xrechnung()),
            ("RC-001", reverse_charge_fixture_xrechnung()),
            ("GR-001", gross_prices_fixture_xrechnung()),
            ("DISC-001", discount),
            ("GS-001", credit_note),
        ] {
            let xml_path = dir.join(format!("{name}.xml"));
            std::fs::write(&xml_path, &xr).unwrap();
            let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/xrechnung-validator");
            assert!(
                root.is_dir(),
                "KoSIT validator missing at {}: run scripts/fetch-kosit-validator.ps1",
                root.display()
            );
            let canon = std::fs::canonicalize(&root).unwrap();
            let canon_text = canon.to_string_lossy().to_string();
            let root = std::path::PathBuf::from(
                canon_text
                    .strip_prefix(r"\\?\")
                    .unwrap_or(canon_text.as_str()),
            );
            let jar = root.join("validator-1.6.3-standalone.jar");
            let scenarios = root.join("config").join("scenarios.xml");
            let repo = root.join("config");
            assert!(
                jar.is_file(),
                "KoSIT validator jar missing at {}",
                jar.display()
            );
            let output = std::process::Command::new("java")
                .arg("-jar")
                .arg(&jar)
                .arg("-s")
                .arg(&scenarios)
                .arg("-r")
                .arg(&repo)
                .arg("-o")
                .arg(&dir)
                .arg("-p")
                .arg(&xml_path)
                .output()
                .unwrap();
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                output.status.success() && text.contains("Validation successful"),
                "{name}: {text}"
            );
        }
    }

    /// Gross prices at two rates: derived net line prices and per-rate VAT.
    #[allow(clippy::unwrap_used)]
    fn gross_prices_fixture_xrechnung() -> String {
        let store = BillStore::open_in_memory().unwrap();
        let party =
            |name: &str, vat: Option<&str>, reference: Option<&str>, peppol: &str| XrParty {
                name: name.into(),
                street: "Gasse 3".into(),
                city: "Wien".into(),
                postcode: "1090".into(),
                country: "AT".into(),
                email: "x@example.at".into(),
                vat_id: vat.map(str::to_string),
                phone: Some("+43 1 1234".into()),
                iban: Some("AT611904300234573201".into()),
                buyer_reference: reference.map(str::to_string),
                peppol_scheme: Some("9930".into()),
                peppol_id: Some(peppol.into()),
            };
        store
            .save_xrechnung_party(
                "seller",
                &party("Shop e.U.", Some("ATU12345678"), None, "ATU12345678"),
            )
            .unwrap();
        draft_for_test(
            &store,
            "GR-001",
            (2026, 11, 3),
            &[(3.0, 999, 0.20), (1.0, 12000, 0.13), (2.0, 333, 0.10)],
        )
        .unwrap();
        store
            .save_xrechnung_party(
                "GR-001",
                &party("Kunde GmbH", None, Some("PO-1"), "ATU87654321"),
            )
            .unwrap();
        store
            .set_draft_details(
                "GR-001",
                &DraftDetails {
                    supply_date: NaiveDate::from_ymd_opt(2026, 11, 3),
                    prices_gross: Some(true),
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .issue_invoice("GR-001", &IssueOptions::default())
            .unwrap();
        let xr = store.export_xrechnung("GR-001").unwrap();
        assert!(xr.contains("<cbc:PayableAmount currencyID=\"EUR\">156.63</cbc:PayableAmount>"));
        xr
    }

    /// Reverse charge (AE): 0 % lines, both UIDs, exemption reason.
    #[allow(clippy::unwrap_used)]
    fn reverse_charge_fixture_xrechnung() -> String {
        let store = BillStore::open_in_memory().unwrap();
        let party =
            |name: &str, vat: Option<&str>, reference: Option<&str>, peppol: &str| XrParty {
                name: name.into(),
                street: "Strasse 1".into(),
                city: "Berlin".into(),
                postcode: "10115".into(),
                country: "DE".into(),
                email: "x@example.de".into(),
                vat_id: vat.map(str::to_string),
                phone: Some("+49 30 1234".into()),
                iban: Some("DE79000000001234567890".into()),
                buyer_reference: reference.map(str::to_string),
                peppol_scheme: Some("0204".into()),
                peppol_id: Some(peppol.into()),
            };
        store
            .save_xrechnung_party(
                "seller",
                &party("Seller GmbH", Some("DE123456789"), None, "991-11111-11"),
            )
            .unwrap();
        draft_for_test(&store, "RC-001", (2026, 11, 2), &[(5.0, 12000, 0.0)]).unwrap();
        store
            .save_xrechnung_party(
                "RC-001",
                &party("Buyer AG", None, Some("991-22222-22"), "991-22222-22"),
            )
            .unwrap();
        store
            .set_draft_details(
                "RC-001",
                &DraftDetails {
                    supply_date: NaiveDate::from_ymd_opt(2026, 10, 31),
                    tax_note: Some(Some(TaxNote::ReverseCharge)),
                    customer_uid: Some(Some("DE987654321".into())),
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .issue_invoice("RC-001", &IssueOptions::default())
            .unwrap();
        let xr = store.export_xrechnung("RC-001").unwrap();
        assert!(xr.contains("<cbc:ID>AE</cbc:ID>"));
        assert!(xr.contains("<cbc:CompanyID>DE987654321</cbc:CompanyID>"));
        xr
    }

    /// INV-001 with ebInterface, SEPA and XRechnung exports checked; returns
    /// the XRechnung XML.
    #[allow(clippy::unwrap_used)]
    fn invoice_fixture_xrechnung() -> String {
        let store = BillStore::open_in_memory().unwrap();
        let inv = store
            .create_invoice(
                "INV-001",
                "cust_acme",
                "ACME Corp GmbH",
                "finance@acme.at",
                Some("ATU12345678"),
                Some("AT89370400440532013000"),
                Some("RLBWWATW"),
                NaiveDate::from_ymd_opt(2026, 11, 1).unwrap(),
                NaiveDate::from_ymd_opt(2026, 11, 15).unwrap(),
                Some("Standard payment terms 14 days"),
            )
            .unwrap();

        assert_eq!(inv.status, InvoiceStatus::Draft);
        assert_eq!(inv.gross_cents, 0);

        store
            .add_item(
                "INV-001",
                "Architecture Consulting (hrs)",
                10.0,
                15000,
                0.20,
            )
            .unwrap();
        let fetched = store.get_invoice("INV-001").unwrap();
        assert_eq!(fetched.net_cents, 150000); // 1,500.00 EUR
        assert_eq!(fetched.tax_cents, 30000); // 300.00 EUR (20% USt)
        assert_eq!(fetched.gross_cents, 180000); // 1,800.00 EUR

        assert!(
            store.export_ebinterface("INV-001").is_err(),
            "a draft is not exported"
        );
        store
            .save_xrechnung_party(
                "seller",
                &XrParty {
                    name: "BillCraft Test Seller".into(),
                    street: "Testgasse 1".into(),
                    city: "Wien".into(),
                    postcode: "1010".into(),
                    country: "DE".into(),
                    email: "seller@email.de".into(),
                    vat_id: Some("DE123456789".into()),
                    phone: Some("+49 1234-5678".into()),
                    iban: Some("DE79000000001234567890".into()),
                    buyer_reference: None,
                    peppol_scheme: Some("9930".into()),
                    peppol_id: Some("DE123456789".into()),
                },
            )
            .unwrap();
        store
            .save_xrechnung_party(
                "INV-001",
                &XrParty {
                    name: "ACME Corp GmbH".into(),
                    street: "Kaeufergasse 2".into(),
                    city: "Wien".into(),
                    postcode: "1020".into(),
                    country: "DE".into(),
                    email: "buyer@info.de".into(),
                    vat_id: None,
                    phone: None,
                    iban: None,
                    buyer_reference: Some("04011000-12345-03".into()),
                    peppol_scheme: Some("0204".into()),
                    peppol_id: Some("04011000-12345-03".into()),
                },
            )
            .unwrap();
        store
            .set_draft_details(
                "INV-001",
                &DraftDetails {
                    supply_date: NaiveDate::from_ymd_opt(2026, 10, 30),
                    ..Default::default()
                },
            )
            .unwrap();
        let issued = store
            .issue_invoice("INV-001", &IssueOptions::default())
            .unwrap();
        assert_eq!(issued.number.as_deref(), Some("RE-2026-00001"));
        let eb = store.export_ebinterface("INV-001").unwrap();
        assert!(eb.contains("<InvoiceNumber>RE-2026-00001</InvoiceNumber>"));
        assert!(eb.contains("<VATIdentificationNumber>ATU12345678</VATIdentificationNumber>"));
        assert!(eb.contains("<TotalGrossAmount>1800.00</TotalGrossAmount>"));

        // No mandate store yet: the direct debit export refuses.
        let sepa = store.export_sepa_direct_debit(
            &["INV-001".to_string()],
            "Sandra Schipal Fleet",
            "AT021200000123456789",
            "BAWAGATW",
            "AT99ZZZ00000000001",
        );
        assert!(
            matches!(&sepa, Err(e) if e.to_string().contains(SEPA_DIRECT_DEBIT_UNAVAILABLE)),
            "{sepa:?}"
        );

        let xr = store.export_xrechnung("INV-001").unwrap();
        assert!(xr.contains("xrechnung_3.0"));
        assert!(xr.contains("<cbc:ID>RE-2026-00001</cbc:ID>"));
        assert!(xr.contains("<cbc:ActualDeliveryDate>2026-10-30</cbc:ActualDeliveryDate>"));
        assert!(xr.contains("<cbc:PayableAmount currencyID=\"EUR\">1800.00</cbc:PayableAmount>"));
        assert!(xr.contains("Architecture Consulting (hrs)"));
        xr
    }

    #[test]
    fn northwind_demo_fills_an_empty_file_once() -> Result<(), String> {
        let store = BillStore::open_in_memory().map_err(|e| e.to_string())?;
        let n = store.seed_northwind_demo().map_err(|e| e.to_string())?;
        if n != 5 {
            return Err(format!("expected 5 invoices, got {n}"));
        }
        if store.seed_northwind_demo().is_ok() {
            return Err("a second demo load should fail".into());
        }
        let ernst = store.get_invoice("NW-10251").map_err(|e| e.to_string())?;
        if ernst.customer_name != "Ernst Handel" || ernst.status != InvoiceStatus::Draft {
            return Err("Ernst Handel draft missing".into());
        }
        let note = ernst.notes.unwrap_or_default();
        if !note.contains("DEMO") {
            return Err("demo note missing".into());
        }
        // The demo teaches the right VAT: no Austrian VAT abroad, and no
        // cross-border warnings on any of its invoices.
        for id in ["NW-10250", "NW-10248", "NW-10249", "NW-10252"] {
            let inv = store.get_invoice(id).map_err(|e| e.to_string())?;
            let w = store.issue_warnings(id).map_err(|e| e.to_string())?;
            if inv.tax_cents != 0 || inv.tax_note.is_none() || !w.is_empty() {
                return Err(format!(
                    "{id}: tax {} note {:?} warnings {w:?}",
                    inv.tax_cents, inv.tax_note
                ));
            }
        }
        if ernst.tax_cents == 0
            || !store
                .issue_warnings("NW-10251")
                .map_err(|e| e.to_string())?
                .is_empty()
        {
            return Err("Ernst Handel is domestic 20 % without warnings".into());
        }
        Ok(())
    }

    /// Austrian and German rules are kept apart: the same draft is checked
    /// differently depending on your company's country, and a foreign
    /// customer charged domestic VAT gets a warning that cites the right law.
    #[test]
    fn rules_follow_the_seller_country_and_warn_on_cross_border_vat() -> Result<(), String> {
        let store = BillStore::open_in_memory().map_err(|e| e.to_string())?;
        let seller = |country: &str, vat: &str| XrParty {
            name: "Joe Mocky GmbH".into(),
            street: "Gasse 1".into(),
            city: if country == "AT" { "Wien" } else { "Berlin" }.into(),
            postcode: "1090".into(),
            country: country.into(),
            email: "joe@example.test".into(),
            vat_id: Some(vat.into()),
            ..Default::default()
        };
        store
            .save_xrechnung_party("seller", &seller("AT", "ATU12345678"))
            .map_err(|e| e.to_string())?;
        store
            .set_company_profile(&CompanyProfile {
                legal_form: "GmbH".into(),
                ..Default::default()
            })
            .map_err(|e| e.to_string())?;
        // EUR 300 gross to a business in France: Austrian rules, no address
        // needed (Kleinbetragsrechnung), FN block missing, cross-border warning.
        draft_for_test(&store, "X", (2026, 9, 1), &[(1.0, 25000, 0.20)])?;
        store
            .set_draft_details(
                "X",
                &DraftDetails {
                    supply_date: NaiveDate::from_ymd_opt(2026, 9, 1),
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?;
        store
            .set_customer_address("X", "Rue 1", "75001", "Paris", "FR")
            .map_err(|e| e.to_string())?;
        if store.invoice_rules().map_err(|e| e.to_string())? != InvoiceRules::At {
            return Err("AT seller".into());
        }
        let p = store.issue_problems("X").map_err(|e| e.to_string())?;
        if !p.iter().any(|m| m.contains("§ 14 UGB")) || p.iter().any(|m| m.contains("address")) {
            return Err(format!("AT problems {p:?}"));
        }
        let w = store.issue_warnings("X").map_err(|e| e.to_string())?;
        if w.len() != 1
            || !w[0].contains("FR (EU)")
            || !w[0].contains("UStG-Binnenmarktregelung")
            || w[0].contains("§ 6a")
        {
            return Err(format!("AT warnings {w:?}"));
        }
        // The same company in Germany: German limit (EUR 250, so the address
        // is needed), no Austrian FN block, German citations, retention hint.
        store
            .save_xrechnung_party("seller", &seller("DE", "DE123456789"))
            .map_err(|e| e.to_string())?;
        let p = store.issue_problems("X").map_err(|e| e.to_string())?;
        if p.iter().any(|m| m.contains("UGB")) || p.iter().any(|m| m.contains("address")) {
            return Err(format!("DE problems {p:?}"));
        }
        store.delete_draft("X").map_err(|e| e.to_string())?;
        draft_for_test(&store, "Y", (2026, 9, 2), &[(1.0, 25000, 0.20)])?;
        let p = store.issue_problems("Y").map_err(|e| e.to_string())?;
        if !p.iter().any(|m| m.contains("250,00 EUR")) {
            return Err(format!("DE small-invoice limit {p:?}"));
        }
        store
            .set_customer_address("Y", "Rue 1", "75001", "Paris", "FR")
            .map_err(|e| e.to_string())?;
        let w = store.issue_warnings("Y").map_err(|e| e.to_string())?;
        let all = w.join(" | ");
        if !all.contains("§ 6a UStG")
            || all.contains("Binnenmarktregelung")
            || !all.contains("retention profile is AT")
            || !all.contains("only partly implemented")
        {
            return Err(format!("DE warnings {w:?}"));
        }
        // Intra-EU note set: no VAT warning any more.
        store
            .set_draft_details(
                "Y",
                &DraftDetails {
                    tax_note: Some(Some(TaxNote::IntraEu)),
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?;
        if store
            .issue_warnings("Y")
            .map_err(|e| e.to_string())?
            .iter()
            .any(|m| m.contains("charged"))
        {
            return Err("warning despite the intra-EU note".into());
        }
        if TaxNote::Kleinunternehmer
            .printed_text_for(InvoiceRules::De)
            .contains("§ 6")
            || TaxNote::Kleinunternehmer
                .printed_text_for(InvoiceRules::At)
                .contains("§ 19")
        {
            return Err("Kleinunternehmer note cites the other country".into());
        }
        Ok(())
    }

    /// A file from before the seller table: the XRechnung party `seller` and
    /// the `meta.company_*` rows are copied into table `seller` once, and the
    /// old rows stay where they were.
    #[test]
    fn seller_table_takes_over_the_old_seller_rows() -> Result<(), String> {
        let path = std::env::temp_dir().join(format!("billcraft-seller-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let store = BillStore::open(&path).map_err(|e| e.to_string())?;
            // Simulate the pre-0.2.1 layout.
            store
                .conn
                .execute_batch(
                    "DELETE FROM seller;
                     INSERT INTO xrechnung_party (id, name, street, city, postcode, country, email, vat_id)
                       VALUES ('seller', 'Alt GmbH', 'Gasse 3', 'Graz', '8010', 'AT', 'a@example.test', 'ATU11111111');
                     INSERT INTO meta (key, value) VALUES ('company_legal_form', 'GmbH'), ('company_seat', 'Graz'),
                       ('company_register_number', 'FN 1a'), ('company_register_court', 'LG Graz'),
                       ('company_kleinunternehmer', '0');",
                )
                .map_err(|e| e.to_string())?;
        }
        let store = BillStore::open(&path).map_err(|e| e.to_string())?;
        let s = store
            .get_xrechnung_party("seller")
            .map_err(|e| e.to_string())?
            .ok_or("seller not migrated")?;
        let p = store.company_profile().map_err(|e| e.to_string())?;
        if s.name != "Alt GmbH"
            || s.vat_id.as_deref() != Some("ATU11111111")
            || p.seat != "Graz"
            || p.register_number != "FN 1a"
        {
            return Err(format!("{s:?} {p:?}"));
        }
        let legacy: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM xrechnung_party WHERE id = 'seller'",
                [],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if legacy != 1 {
            return Err("the old seller row was removed".into());
        }
        // Writes go to the new table only.
        store
            .save_xrechnung_party(
                "seller",
                &XrParty {
                    name: "Neu GmbH".into(),
                    ..s
                },
            )
            .map_err(|e| e.to_string())?;
        let rows: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM seller", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        let name = store
            .get_xrechnung_party("seller")
            .map_err(|e| e.to_string())?
            .map(|p| p.name)
            .unwrap_or_default();
        drop(store);
        let _ = std::fs::remove_file(&path);
        if rows != 1 || name != "Neu GmbH" {
            return Err(format!("rows {rows} name {name}"));
        }
        Ok(())
    }

    #[test]
    fn peppol_prepare_wraps_an_issued_invoice_and_refuses_a_missing_id() -> Result<(), String> {
        let store = BillStore::open_in_memory().map_err(|e| e.to_string())?;
        store
            .create_invoice(
                "INV-P",
                "buyer",
                "Buyer GmbH",
                "buyer@example.test",
                None,
                None,
                None,
                NaiveDate::from_ymd_opt(2026, 11, 1).ok_or("date")?,
                NaiveDate::from_ymd_opt(2026, 11, 15).ok_or("date")?,
                None,
            )
            .map_err(|e| e.to_string())?;
        store
            .add_item("INV-P", "Work", 1.0, 10000, 0.20)
            .map_err(|e| e.to_string())?;
        issue_for_test(&store, "INV-P")?;
        let party = |scheme: &str, id: &str, reference: Option<&str>| XrParty {
            name: "Party".into(),
            street: "Street 1".into(),
            city: "Wien".into(),
            postcode: "1010".into(),
            country: "AT".into(),
            email: "party@example.test".into(),
            vat_id: Some("ATU12345678".into()),
            phone: Some("+431111".into()),
            iban: Some("AT611904300234573201".into()),
            buyer_reference: reference.map(str::to_string),
            peppol_scheme: Some(scheme.into()),
            peppol_id: Some(id.into()),
        };
        store
            .save_xrechnung_party("seller", &party("9930", "ATU12345678", None))
            .map_err(|e| e.to_string())?;
        store
            .save_xrechnung_party(
                "INV-P",
                &party("0204", "04011000-12345-03", Some("04011000-12345-03")),
            )
            .map_err(|e| e.to_string())?;
        let row = store.peppol_prepare("INV-P").map_err(|e| e.to_string())?;
        if row.status != "prepared" {
            return Err(row.status);
        }
        if !row.package.contains("StandardBusinessDocument")
            || !row.package.contains("9930:ATU12345678")
            || !row.package.contains("0204:04011000-12345-03")
            || !row
                .package
                .contains("urn:fdc:peppol.eu:2017:poacc:billing:01:1.0")
            || row.package.contains("schemeID=\"EM\"")
        {
            return Err("SBDH package is missing the participant ids".into());
        }
        store
            .save_xrechnung_party(
                "seller",
                &XrParty {
                    peppol_scheme: None,
                    peppol_id: None,
                    ..party("9930", "ATU12345678", None)
                },
            )
            .map_err(|e| e.to_string())?;
        if store.peppol_prepare("INV-P").is_ok() {
            return Err("missing participant id should fail".into());
        }
        Ok(())
    }

    #[test]
    fn retention_stamped_on_issue_and_profile_matrix() -> Result<(), String> {
        let store = BillStore::open_in_memory().map_err(|e| e.to_string())?;
        store
            .create_invoice(
                "INV-R1",
                "buyer",
                "Buyer GmbH",
                "buyer@example.test",
                None,
                None,
                None,
                NaiveDate::from_ymd_opt(2026, 11, 1).ok_or("date")?,
                NaiveDate::from_ymd_opt(2026, 11, 15).ok_or("date")?,
                None,
            )
            .map_err(|e| e.to_string())?;
        store
            .add_item("INV-R1", "Work", 1.0, 10000, 0.20)
            .map_err(|e| e.to_string())?;
        // Drafts are not Belege yet: no retention date, purgeable.
        let draft = store.get_invoice("INV-R1").map_err(|e| e.to_string())?;
        if draft.retention_until.is_some() || draft.legal_hold {
            return Err("draft should carry no retention".into());
        }
        let st = store.purge_check("INV-R1").map_err(|e| e.to_string())?;
        if st.locked {
            return Err("draft should not be locked".into());
        }
        // Default profile is AT (7y).
        if store.company_country().map_err(|e| e.to_string())? != RetentionProfile::AT {
            return Err("default profile should be AT".into());
        }
        store.set_company_country("DE").map_err(|e| e.to_string())?;
        issue_for_test(&store, "INV-R1")?;
        let issued = store.get_invoice("INV-R1").map_err(|e| e.to_string())?;
        if issued.retention_until != NaiveDate::from_ymd_opt(2034, 12, 31) {
            return Err(format!(
                "DE retention should run to 2034-12-31, got {:?}",
                issued.retention_until
            ));
        }
        match store.purge_check("INV-R1") {
            Err(BillStoreError::RetentionLocked { until, .. }) if until == "2034-12-31" => {}
            other => return Err(format!("expected RETENTION_LOCKED, got {other:?}")),
        }
        // Profile matrix on a fixed issue date.
        let d = NaiveDate::from_ymd_opt(2026, 1, 15).ok_or("date")?;
        let end = |p: RetentionProfile, re: bool| {
            p.retention_until(d, re)
                .map_err(|e| e.to_string())
                .map(|x| x.to_string())
        };
        if end(RetentionProfile::DE, false)? != "2034-12-31" {
            return Err("DE should be 8y".into());
        }
        if end(RetentionProfile::AT, false)? != "2033-12-31" {
            return Err("AT should be 7y".into());
        }
        if end(RetentionProfile::AT, true)? != "2048-12-31" {
            return Err("AT real estate should be 22y".into());
        }
        if end(RetentionProfile::UK, false)? != "2032-12-31" {
            return Err("UK should be 6y".into());
        }
        if end(RetentionProfile::US, false)? != "2029-12-31" {
            return Err("US should be 3y".into());
        }
        if RetentionProfile::parse("XX").is_ok() {
            return Err("unknown profile should fail".into());
        }
        Ok(())
    }

    #[test]
    fn retention_hold_blocks_and_release_restores_schedule() -> Result<(), String> {
        let store = BillStore::open_in_memory().map_err(|e| e.to_string())?;
        store
            .create_invoice(
                "INV-R2",
                "buyer",
                "Buyer GmbH",
                "buyer@example.test",
                None,
                None,
                None,
                NaiveDate::from_ymd_opt(2026, 11, 1).ok_or("date")?,
                NaiveDate::from_ymd_opt(2026, 11, 15).ok_or("date")?,
                None,
            )
            .map_err(|e| e.to_string())?;
        store
            .add_item("INV-R2", "Work", 1.0, 10000, 0.20)
            .map_err(|e| e.to_string())?;
        issue_for_test(&store, "INV-R2")?;
        let held = store
            .set_legal_hold("INV-R2", "auditor", "Bp 2026")
            .map_err(|e| e.to_string())?;
        if !held.locked || !held.legal_hold {
            return Err("hold should lock".into());
        }
        if store.purge_check("INV-R2").is_ok() {
            return Err("purge under hold should fail".into());
        }
        let freed = store
            .release_legal_hold("INV-R2", "auditor", "done")
            .map_err(|e| e.to_string())?;
        if freed.legal_hold {
            return Err("release should clear the flag".into());
        }
        // The schedule still runs: retention to 2033-12-31 under AT.
        if !freed.locked || freed.retention_until.as_deref() != Some("2033-12-31") {
            return Err(format!("schedule should survive release: {freed:?}"));
        }
        if store.set_legal_hold("INV-R2", " ", "x").is_ok() {
            return Err("empty actor should fail".into());
        }
        Ok(())
    }

    #[test]
    fn retention_backfills_pre_column_invoices() -> Result<(), String> {
        let path = std::env::temp_dir().join(format!("billcraft-ret-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let conn = rusqlite::Connection::open(&path).map_err(|e| e.to_string())?;
            conn.execute_batch(
                "CREATE TABLE invoices (id TEXT PRIMARY KEY, customer_id TEXT NOT NULL, customer_name TEXT NOT NULL, customer_email TEXT NOT NULL, customer_uid TEXT, customer_iban TEXT, customer_bic TEXT, status TEXT NOT NULL, issue_date TEXT NOT NULL, due_date TEXT NOT NULL, currency TEXT NOT NULL, net_cents INTEGER NOT NULL, tax_cents INTEGER NOT NULL, gross_cents INTEGER NOT NULL, notes TEXT, created_at TEXT NOT NULL);
                 INSERT INTO invoices (id, customer_id, customer_name, customer_email, status, issue_date, due_date, currency, net_cents, tax_cents, gross_cents, created_at) VALUES ('INV-OLD', 'c', 'Old GmbH', 'old@example.test', 'issued', '2024-05-10', '2024-05-24', 'EUR', 10000, 2000, 12000, '2024-05-10T00:00:00Z');",
            )
            .map_err(|e| e.to_string())?;
        }
        let store = BillStore::open(&path).map_err(|e| e.to_string())?;
        let inv = store.get_invoice("INV-OLD").map_err(|e| e.to_string())?;
        // Backfilled under the default AT profile: 7y to end of 2031.
        if inv.retention_until != NaiveDate::from_ymd_opt(2031, 12, 31) {
            return Err(format!(
                "backfill should stamp 2031-12-31, got {:?}",
                inv.retention_until
            ));
        }
        drop(store);
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ext}", path.display()));
        }
        Ok(())
    }
}
