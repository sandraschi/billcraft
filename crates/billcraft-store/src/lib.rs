#![deny(clippy::unwrap_used)]
#![deny(clippy::expect_used)]
#![deny(clippy::panic)]

use chrono::{DateTime, Datelike, NaiveDate, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::Path;
use thiserror::Error;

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
}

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
        self.backfill_retention()?;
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

    pub fn add_item(
        &self,
        invoice_id: &str,
        description: &str,
        quantity: f64,
        unit_price_cents: i64,
        tax_rate: f64,
    ) -> Result<InvoiceItem, BillStoreError> {
        let item_id = format!(
            "{invoice_id}-item-{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        );
        let total_cents = (quantity * unit_price_cents as f64).round() as i64;

        let mut stmt = self.conn.prepare(
            "SELECT COALESCE(MAX(position), 0) + 1 FROM invoice_items WHERE invoice_id = ?1",
        )?;
        let pos: i32 = stmt.query_row(params![invoice_id], |row| row.get(0))?;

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

    fn recalculate_invoice_totals(&self, invoice_id: &str) -> Result<(), BillStoreError> {
        let items = self.get_items(invoice_id)?;
        let mut net = 0i64;
        let mut tax = 0i64;

        for it in items {
            net += it.total_cents;
            let item_tax = (it.total_cents as f64 * it.tax_rate).round() as i64;
            tax += item_tax;
        }
        let gross = net + tax;

        self.conn.execute(
            "UPDATE invoices SET net_cents = ?1, tax_cents = ?2, gross_cents = ?3 WHERE id = ?4",
            params![net, tax, gross, invoice_id],
        )?;
        Ok(())
    }

    pub fn get_invoice(&self, id: &str) -> Result<Invoice, BillStoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, customer_id, customer_name, customer_email, customer_uid, customer_iban,
                    customer_bic, status, issue_date, due_date, currency, net_cents, tax_cents,
                    gross_cents, notes, created_at, retention_until, legal_hold
             FROM invoices WHERE id = ?1",
        )?;

        stmt.query_row(params![id], |row| {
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
            let retention_until: Option<String> = row.get(16)?;
            let retention_until = retention_until
                .as_deref()
                .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
            let legal_hold: i64 = row.get(17)?;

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
                retention_until,
                legal_hold: legal_hold != 0,
            })
        })
        .optional()?
        .ok_or_else(|| BillStoreError::NotFound(id.to_string()))
    }

    pub fn list_invoices(
        &self,
        status: Option<InvoiceStatus>,
    ) -> Result<Vec<Invoice>, BillStoreError> {
        let mut sql = "SELECT id, customer_id, customer_name, customer_email, customer_uid, customer_iban,
                              customer_bic, status, issue_date, due_date, currency, net_cents, tax_cents,
                              gross_cents, notes, created_at, retention_until, legal_hold
                       FROM invoices".to_string();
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
        let retention_until: Option<String> = row.get(16)?;
        let retention_until = retention_until
            .as_deref()
            .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
        let legal_hold: i64 = row.get(17)?;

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
            retention_until,
            legal_hold: legal_hold != 0,
        })
    }

    pub fn update_status(&self, id: &str, new_status: InvoiceStatus) -> Result<(), BillStoreError> {
        let current = self.get_invoice(id)?;
        let rows = self.conn.execute(
            "UPDATE invoices SET status = ?1 WHERE id = ?2",
            params![new_status.as_str(), id],
        )?;
        if rows == 0 {
            return Err(BillStoreError::NotFound(id.to_string()));
        }
        // Issuing turns a draft into a Beleg: stamp the retention date once.
        if current.status != InvoiceStatus::Issued
            && new_status == InvoiceStatus::Issued
            && current.retention_until.is_none()
        {
            let until = self
                .company_country()?
                .retention_until(current.issue_date, false)?;
            self.conn.execute(
                "UPDATE invoices SET retention_until = ?1 WHERE id = ?2",
                params![until.to_string(), id],
            )?;
        }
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

    /// Austrian ebInterface 6.1 generator for sovereign federal/B2B invoicing.
    pub fn export_ebinterface(&self, invoice_id: &str) -> Result<String, BillStoreError> {
        let inv = self.get_invoice(invoice_id)?;
        let items = self.get_items(invoice_id)?;

        let mut xml = String::new();
        xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        xml.push_str("<eb:Invoice xmlns:eb=\"http://www.ebinterface.at/schema/6p1/\"\n");
        xml.push_str("            eb:GeneratingSystem=\"BillCraft Local-First Engine\"\n");
        xml.push_str("            eb:DocumentType=\"Invoice\"\n");
        xml.push_str(&format!("            eb:InvoiceNumber=\"{}\"\n", inv.id));
        xml.push_str(&format!(
            "            eb:InvoiceDate=\"{}\">\n",
            inv.issue_date
        ));

        // Invoice Recipient
        xml.push_str("  <eb:InvoiceRecipient>\n");
        if let Some(uid) = &inv.customer_uid {
            xml.push_str(&format!(
                "    <eb:VATIdentificationNumber>{uid}</eb:VATIdentificationNumber>\n"
            ));
        }
        xml.push_str("    <eb:OrderReference>\n");
        xml.push_str(&format!(
            "      <eb:OrderID>ORDER-{}</eb:OrderID>\n",
            inv.id
        ));
        xml.push_str("    </eb:OrderReference>\n");
        xml.push_str("    <eb:Address>\n");
        xml.push_str(&format!("      <eb:Name>{}</eb:Name>\n", inv.customer_name));
        xml.push_str(&format!(
            "      <eb:Email>{}</eb:Email>\n",
            inv.customer_email
        ));
        xml.push_str("    </eb:Address>\n");
        xml.push_str("  </eb:InvoiceRecipient>\n");

        // Line details
        xml.push_str("  <eb:Details>\n");
        xml.push_str("    <eb:ItemList>\n");
        for it in &items {
            xml.push_str("      <eb:ListLineItem>\n");
            xml.push_str(&format!(
                "        <eb:PositionNumber>{}</eb:PositionNumber>\n",
                it.position
            ));
            xml.push_str(&format!(
                "        <eb:Description>{}</eb:Description>\n",
                it.description
            ));
            xml.push_str(&format!(
                "        <eb:Quantity eb:Unit=\"HUR\">{:.2}</eb:Quantity>\n",
                it.quantity
            ));
            xml.push_str(&format!(
                "        <eb:UnitPrice>{:.2}</eb:UnitPrice>\n",
                it.unit_price_cents as f64 / 100.0
            ));
            xml.push_str(&format!(
                "        <eb:TaxRate>{:.1}</eb:TaxRate>\n",
                it.tax_rate * 100.0
            ));
            xml.push_str(&format!(
                "        <eb:LineItemAmount>{:.2}</eb:LineItemAmount>\n",
                it.total_cents as f64 / 100.0
            ));
            xml.push_str("      </eb:ListLineItem>\n");
        }
        xml.push_str("    </eb:ItemList>\n");
        xml.push_str("  </eb:Details>\n");

        // Tax
        xml.push_str("  <eb:Tax>\n");
        xml.push_str("    <eb:VAT>\n");
        xml.push_str("      <eb:VATItem>\n");
        xml.push_str("        <eb:TaxedAmount>");
        xml.push_str(&format!("{:.2}", inv.net_cents as f64 / 100.0));
        xml.push_str("</eb:TaxedAmount>\n");
        xml.push_str("        <eb:TaxRate>20.0</eb:TaxRate>\n");
        xml.push_str("        <eb:Amount>");
        xml.push_str(&format!("{:.2}", inv.tax_cents as f64 / 100.0));
        xml.push_str("</eb:Amount>\n");
        xml.push_str("      </eb:VATItem>\n");
        xml.push_str("    </eb:VAT>\n");
        xml.push_str("  </eb:Tax>\n");

        // Total
        xml.push_str(&format!(
            "  <eb:TotalGrossAmount>{:.2}</eb:TotalGrossAmount>\n",
            inv.gross_cents as f64 / 100.0
        ));
        xml.push_str(&format!(
            "  <eb:PayableAmount>{:.2}</eb:PayableAmount>\n",
            inv.gross_cents as f64 / 100.0
        ));
        xml.push_str("</eb:Invoice>\n");

        Ok(xml)
    }

    /// Generates ISO 20022 pain.008.001.02 XML for direct bank direct debit collection.
    pub fn export_sepa_direct_debit(
        &self,
        invoice_ids: &[String],
        creditor_name: &str,
        creditor_iban: &str,
        creditor_bic: &str,
        creditor_id: &str,
    ) -> Result<String, BillStoreError> {
        let mut invoices = Vec::new();
        for id in invoice_ids {
            invoices.push(self.get_invoice(id)?);
        }

        let total_cents: i64 = invoices.iter().map(|i| i.gross_cents).sum();
        let count = invoices.len();
        let msg_id = format!("SEPA-DD-{}", Utc::now().format("%Y%m%d%H%M%S"));

        let mut xml = String::new();
        xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        xml.push_str("<Document xmlns=\"urn:iso:std:iso:20022:tech:xsd:pain.008.001.02\">\n");
        xml.push_str("  <CstmrDrctDbtInitn>\n");
        xml.push_str("    <GrpHdr>\n");
        xml.push_str(&format!("      <MsgId>{msg_id}</MsgId>\n"));
        xml.push_str(&format!(
            "      <CreDtTm>{}</CreDtTm>\n",
            Utc::now().format("%Y-%m-%dT%H:%M:%SZ")
        ));
        xml.push_str(&format!("      <NbOfTxs>{count}</NbOfTxs>\n"));
        xml.push_str(&format!(
            "      <CtrlSum>{:.2}</CtrlSum>\n",
            total_cents as f64 / 100.0
        ));
        xml.push_str("      <InitgPty>\n");
        xml.push_str(&format!("        <Nm>{creditor_name}</Nm>\n"));
        xml.push_str("      </InitgPty>\n");
        xml.push_str("    </GrpHdr>\n");

        xml.push_str("    <PmtInf>\n");
        xml.push_str(&format!("      <PmtInfId>{msg_id}-01</PmtInfId>\n"));
        xml.push_str("      <PmtMtd>DD</PmtMtd>\n");
        xml.push_str("      <PmtTpInf>\n");
        xml.push_str("        <SvcLvl><Cd>SEPA</Cd></SvcLvl>\n");
        xml.push_str("        <LclInstrm><Cd>CORE</Cd></LclInstrm>\n");
        xml.push_str("        <SeqTp>RCUR</SeqTp>\n");
        xml.push_str("      </PmtTpInf>\n");
        xml.push_str(&format!(
            "      <ReqdColltnDt>{}</ReqdColltnDt>\n",
            Utc::now().date_naive()
        ));
        xml.push_str("      <Cdtr>\n");
        xml.push_str(&format!("        <Nm>{creditor_name}</Nm>\n"));
        xml.push_str("      </Cdtr>\n");
        xml.push_str("      <CdtrAcct>\n");
        xml.push_str("        <Id><IBAN>");
        xml.push_str(creditor_iban);
        xml.push_str("</IBAN></Id>\n");
        xml.push_str("      </CdtrAcct>\n");
        xml.push_str("      <CdtrAgt>\n");
        xml.push_str("        <FinInstnId><BIC>");
        xml.push_str(creditor_bic);
        xml.push_str("</BIC></FinInstnId>\n");
        xml.push_str("      </CdtrAgt>\n");
        xml.push_str("      <CdtrSchmeId>\n");
        xml.push_str("        <Id><SpcltySchemeId><Id>");
        xml.push_str(creditor_id);
        xml.push_str("</Id></SpcltySchemeId></Id>\n");
        xml.push_str("      </CdtrSchmeId>\n");

        for inv in invoices {
            xml.push_str("      <DrctDbtTxInf>\n");
            xml.push_str("        <PmtId>\n");
            xml.push_str(&format!("          <EndToEndId>{}</EndToEndId>\n", inv.id));
            xml.push_str("        </PmtId>\n");
            xml.push_str(&format!(
                "        <InstdAmt Ccy=\"EUR\">{:.2}</InstdAmt>\n",
                inv.gross_cents as f64 / 100.0
            ));
            xml.push_str("        <DrctDbtTx>\n");
            xml.push_str("          <MndtRltdInf>\n");
            xml.push_str(&format!(
                "            <MndtId>MANDATE-{}</MndtId>\n",
                inv.customer_id
            ));
            xml.push_str(&format!(
                "            <DtOfSgntr>{}</DtOfSgntr>\n",
                inv.issue_date
            ));
            xml.push_str("          </MndtRltdInf>\n");
            xml.push_str("        </DrctDbtTx>\n");
            xml.push_str("        <DbtrAgt>\n");
            xml.push_str(&format!(
                "          <FinInstnId><BIC>{}</BIC></FinInstnId>\n",
                inv.customer_bic.as_deref().unwrap_or("NOTPROVIDED")
            ));
            xml.push_str("        </DbtrAgt>\n");
            xml.push_str("        <Dbtr>\n");
            xml.push_str(&format!("          <Nm>{}</Nm>\n", inv.customer_name));
            xml.push_str("        </Dbtr>\n");
            xml.push_str("        <DbtrAcct>\n");
            xml.push_str(&format!(
                "          <Id><IBAN>{}</IBAN></Id>\n",
                inv.customer_iban.as_deref().unwrap_or("NOTPROVIDED")
            ));
            xml.push_str("        </DbtrAcct>\n");
            xml.push_str("        <RmtInf>\n");
            xml.push_str(&format!("          <Ustrd>Invoice {}</Ustrd>\n", inv.id));
            xml.push_str("        </RmtInf>\n");
            xml.push_str("      </DrctDbtTxInf>\n");
        }

        xml.push_str("    </PmtInf>\n");
        xml.push_str("  </CstmrDrctDbtInitn>\n");
        xml.push_str("</Document>\n");

        Ok(xml)
    }

    pub fn save_xrechnung_party(&self, id: &str, party: &XrParty) -> Result<(), BillStoreError> {
        if party.country.len() != 2 {
            return Err(BillStoreError::Validation(
                "XRechnung country is a two-letter code".into(),
            ));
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

    pub fn get_xrechnung_party(&self, id: &str) -> Result<Option<XrParty>, BillStoreError> {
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
        let inv = self.get_invoice(invoice_id)?;
        let items = self.get_items(invoice_id)?;
        if items.is_empty() {
            return Err(BillStoreError::Validation(
                "XRechnung needs at least one invoice line".into(),
            ));
        }
        let seller = self.xrechnung_party("seller")?;
        let buyer = self.xrechnung_party(invoice_id)?;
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
        let buyer_ref = buyer.buyer_reference.as_deref().ok_or_else(|| {
            BillStoreError::Validation("XRechnung buyer needs a buyer reference".into())
        })?;
        let (seller_scheme, seller_endpoint) = require_participant(&seller, "seller")?;
        let (buyer_scheme, buyer_endpoint) = require_participant(&buyer, "buyer")?;
        let currency = &inv.currency;
        let mut xml = String::new();
        xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        xml.push_str("<ubl:Invoice xmlns:ubl=\"urn:oasis:names:specification:ubl:schema:xsd:Invoice-2\" xmlns:cac=\"urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2\" xmlns:cbc=\"urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2\">\n");
        xml.push_str("  <cbc:CustomizationID>urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0</cbc:CustomizationID>\n");
        xml.push_str(
            "  <cbc:ProfileID>urn:fdc:peppol.eu:2017:poacc:billing:01:1.0</cbc:ProfileID>\n",
        );
        xml.push_str(&format!("  <cbc:ID>{}</cbc:ID>\n", xml_escape(&inv.id)));
        xml.push_str(&format!(
            "  <cbc:IssueDate>{}</cbc:IssueDate>\n",
            inv.issue_date
        ));
        xml.push_str(&format!("  <cbc:DueDate>{}</cbc:DueDate>\n", inv.due_date));
        xml.push_str("  <cbc:InvoiceTypeCode>380</cbc:InvoiceTypeCode>\n");
        xml.push_str(&format!(
            "  <cbc:DocumentCurrencyCode>{}</cbc:DocumentCurrencyCode>\n",
            xml_escape(currency)
        ));
        xml.push_str(&format!(
            "  <cbc:BuyerReference>{}</cbc:BuyerReference>\n",
            xml_escape(buyer_ref)
        ));
        xml.push_str("  <cac:InvoicePeriod>\n");
        xml.push_str(&format!(
            "    <cbc:StartDate>{}</cbc:StartDate>\n",
            inv.issue_date
        ));
        xml.push_str(&format!(
            "    <cbc:EndDate>{}</cbc:EndDate>\n",
            inv.due_date
        ));
        xml.push_str("  </cac:InvoicePeriod>\n");
        xml.push_str(&party_xml(
            "AccountingSupplierParty",
            &seller,
            true,
            seller_vat,
            seller_phone,
            &seller_scheme,
            &seller_endpoint,
        ));
        xml.push_str(&party_xml(
            "AccountingCustomerParty",
            &buyer,
            false,
            "",
            "",
            &buyer_scheme,
            &buyer_endpoint,
        ));
        xml.push_str("  <cac:PaymentMeans>\n");
        xml.push_str("    <cbc:PaymentMeansCode>58</cbc:PaymentMeansCode>\n");
        xml.push_str("    <cac:PayeeFinancialAccount>\n");
        xml.push_str(&format!(
            "      <cbc:ID>{}</cbc:ID>\n",
            xml_escape(seller_iban)
        ));
        xml.push_str("    </cac:PayeeFinancialAccount>\n");
        xml.push_str("  </cac:PaymentMeans>\n");
        xml.push_str(&tax_and_totals(&inv, &items));
        for it in &items {
            let line = money(it.total_cents);
            let price = money(it.unit_price_cents);
            let percent = tax_percent(it.tax_rate);
            let qty = format_qty(it.quantity);
            xml.push_str("  <cac:InvoiceLine>\n");
            xml.push_str(&format!("    <cbc:ID>{}</cbc:ID>\n", it.position));
            xml.push_str(&format!(
                "    <cbc:InvoicedQuantity unitCode=\"HUR\">{qty}</cbc:InvoicedQuantity>\n"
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
            xml.push_str("        <cbc:ID>S</cbc:ID>\n");
            xml.push_str(&format!("        <cbc:Percent>{percent}</cbc:Percent>\n"));
            xml.push_str("        <cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme>\n");
            xml.push_str("      </cac:ClassifiedTaxCategory>\n");
            xml.push_str("    </cac:Item>\n");
            xml.push_str("    <cac:Price>\n");
            xml.push_str(&format!(
                "      <cbc:PriceAmount currencyID=\"{currency}\">{price}</cbc:PriceAmount>\n"
            ));
            xml.push_str("    </cac:Price>\n");
            xml.push_str("  </cac:InvoiceLine>\n");
        }
        xml.push_str("</ubl:Invoice>\n");
        Ok(xml)
    }

    /// Labelled Northwind Traders sample invoices. Refuses a file that already has invoices.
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
        self.save_xrechnung_party(
            "seller",
            &XrParty {
                name: "Northwind Traders".into(),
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
        self.create_invoice(
            "NW-10248",
            "VINET",
            "Vins et alcools Chevalier",
            "vinet@demo.northwind.example",
            None,
            Some("FR1420041010050500013M02606"),
            Some("PSSTFRPP"),
            day(2026, 7, 4)?,
            day(2026, 7, 18)?,
            note,
        )?;
        self.add_item("NW-10248", "Chai", 12.0, 1800, 0.20)?;
        self.add_item("NW-10248", "Chang", 10.0, 1900, 0.20)?;
        self.update_status("NW-10248", InvoiceStatus::Paid)?;
        self.save_xrechnung_party(
            "NW-10248",
            &XrParty {
                name: "Vins et alcools Chevalier".into(),
                street: "59 rue de l'Abbaye".into(),
                city: "Reims".into(),
                postcode: "51100".into(),
                country: "FR".into(),
                email: "vinet@demo.northwind.example".into(),
                vat_id: None,
                phone: None,
                iban: Some("FR1420041010050500013M02606".into()),
                buyer_reference: Some("NW-VINET".into()),
                peppol_scheme: Some("9930".into()),
                peppol_id: Some("DEMO-VINET".into()),
            },
        )?;

        self.create_invoice(
            "NW-10249",
            "TOMSP",
            "Toms Spezialitaeten",
            "toms@demo.northwind.example",
            None,
            None,
            None,
            day(2026, 7, 5)?,
            day(2026, 7, 19)?,
            note,
        )?;
        self.add_item("NW-10249", "Aniseed Syrup", 10.0, 1000, 0.20)?;
        self.add_item("NW-10249", "Chef Anton's Cajun Seasoning", 5.0, 2200, 0.20)?;
        self.update_status("NW-10249", InvoiceStatus::Issued)?;

        self.create_invoice(
            "NW-10250",
            "HANAR",
            "Hanari Carnes",
            "hanari@demo.northwind.example",
            None,
            None,
            None,
            day(2026, 6, 1)?,
            day(2026, 6, 15)?,
            note,
        )?;
        self.add_item("NW-10250", "Queso Cabrales", 15.0, 2100, 0.20)?;
        self.update_status("NW-10250", InvoiceStatus::Overdue)?;

        self.create_invoice(
            "NW-10251",
            "ERNSH",
            "Ernst Handel",
            "ernst@demo.northwind.example",
            Some("ATU00000001"),
            Some("AT483200000012345864"),
            Some("RLNWATWW"),
            day(2026, 8, 8)?,
            day(2026, 8, 22)?,
            note,
        )?;
        self.add_item("NW-10251", "Ikura", 6.0, 3100, 0.20)?;
        self.add_item("NW-10251", "Grandma's Boysenberry Spread", 8.0, 2500, 0.20)?;

        self.create_invoice(
            "NW-10252",
            "VICTE",
            "Victuailles en stock",
            "victuailles@demo.northwind.example",
            None,
            None,
            None,
            day(2026, 8, 9)?,
            day(2026, 8, 23)?,
            note,
        )?;
        self.add_item(
            "NW-10252",
            "Uncle Bob's Organic Dried Pears",
            4.0,
            3000,
            0.20,
        )?;
        self.update_status("NW-10252", InvoiceStatus::Issued)?;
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

#[derive(Debug, Clone)]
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
    let created = Utc::now().format("%Y-%m-%dT%H:%M:%SZ");
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<StandardBusinessDocument xmlns=\"http://www.unece.org/cefact/namespaces/StandardBusinessDocumentHeader\">\n\
  <StandardBusinessDocumentHeader>\n\
    <HeaderVersion>1.0</HeaderVersion>\n\
    <Sender><Identifier Authority=\"iso6523-actorid-upis\">{sender}</Identifier></Sender>\n\
    <Receiver><Identifier Authority=\"iso6523-actorid-upis\">{receiver}</Identifier></Receiver>\n\
    <DocumentIdentification>\n\
      <Standard>urn:oasis:names:specification:ubl:schema:xsd:Invoice-2</Standard>\n\
      <TypeVersion>2.1</TypeVersion>\n\
      <InstanceIdentifier>{message_id}</InstanceIdentifier>\n\
      <Type>Invoice</Type>\n\
      <CreationDateAndTime>{created}</CreationDateAndTime>\n\
    </DocumentIdentification>\n\
    <BusinessScope>\n\
      <Scope><Type>DOCUMENTID</Type><InstanceIdentifier>urn:oasis:names:specification:ubl:schema:xsd:Invoice-2</InstanceIdentifier></Scope>\n\
      <Scope><Type>PROCESSID</Type><InstanceIdentifier>urn:fdc:peppol.eu:2017:poacc:billing:01:1.0</InstanceIdentifier></Scope>\n\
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
    if seller {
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

fn tax_and_totals(inv: &Invoice, items: &[InvoiceItem]) -> String {
    let currency = &inv.currency;
    let mut groups: Vec<(i64, i64, i64)> = Vec::new();
    for item in items {
        let percent = (item.tax_rate * 100.0).round() as i64;
        let tax = (item.total_cents as f64 * item.tax_rate).round() as i64;
        if let Some(group) = groups.iter_mut().find(|group| group.0 == percent) {
            group.1 += item.total_cents;
            group.2 += tax;
        } else {
            groups.push((percent, item.total_cents, tax));
        }
    }
    let mut xml = String::new();
    xml.push_str("  <cac:TaxTotal>\n");
    xml.push_str(&format!(
        "    <cbc:TaxAmount currencyID=\"{currency}\">{}</cbc:TaxAmount>\n",
        money(inv.tax_cents)
    ));
    for (percent, taxable, tax) in &groups {
        xml.push_str("    <cac:TaxSubtotal>\n");
        xml.push_str(&format!(
            "      <cbc:TaxableAmount currencyID=\"{currency}\">{}</cbc:TaxableAmount>\n",
            money(*taxable)
        ));
        xml.push_str(&format!(
            "      <cbc:TaxAmount currencyID=\"{currency}\">{tax_money}</cbc:TaxAmount>\n",
            tax_money = money(*tax)
        ));
        xml.push_str("      <cac:TaxCategory>\n");
        xml.push_str("        <cbc:ID>S</cbc:ID>\n");
        xml.push_str(&format!("        <cbc:Percent>{percent}</cbc:Percent>\n"));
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

    #[test]
    fn test_invoice_creation_and_recalculation() {
        let xr = invoice_fixture_xrechnung();
        assert!(xr.contains("xrechnung_3.0"));
    }

    /// The KoSIT check needs the validator jar and the XRechnung configuration
    /// in target/xrechnung-validator (scripts/fetch-kosit-validator.ps1) and
    /// Java 11+. Run with `cargo test -p billcraft-store -- --ignored`.
    #[test]
    #[ignore = "needs the KoSIT validator: run scripts/fetch-kosit-validator.ps1, then cargo test -p billcraft-store -- --ignored"]
    #[allow(clippy::unwrap_used)]
    fn kosit_validator_accepts_xrechnung_export() {
        let xr = invoice_fixture_xrechnung();
        let dir = std::env::temp_dir().join(format!("billcraft-xr-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let xml_path = dir.join("INV-001.xml");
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
            "{text}"
        );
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

        let eb = store.export_ebinterface("INV-001").unwrap();
        assert!(eb.contains("eb:InvoiceNumber=\"INV-001\""));
        assert!(eb.contains("<eb:VATIdentificationNumber>ATU12345678</eb:VATIdentificationNumber>"));
        assert!(eb.contains("<eb:TotalGrossAmount>1800.00</eb:TotalGrossAmount>"));

        let sepa = store
            .export_sepa_direct_debit(
                &["INV-001".to_string()],
                "Sandra Schipal Fleet",
                "AT021200000123456789",
                "BAWAGATW",
                "AT99ZZZ00000000001",
            )
            .unwrap();
        assert!(sepa.contains("<MsgId>SEPA-DD-"));
        assert!(sepa.contains("<InstdAmt Ccy=\"EUR\">1800.00</InstdAmt>"));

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
        let xr = store.export_xrechnung("INV-001").unwrap();
        assert!(xr.contains("xrechnung_3.0"));
        assert!(xr.contains("<cbc:ID>INV-001</cbc:ID>"));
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
        store
            .update_status("INV-P", InvoiceStatus::Issued)
            .map_err(|e| e.to_string())?;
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
        store
            .update_status("INV-R1", InvoiceStatus::Issued)
            .map_err(|e| e.to_string())?;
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
        store
            .update_status("INV-R2", InvoiceStatus::Issued)
            .map_err(|e| e.to_string())?;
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
