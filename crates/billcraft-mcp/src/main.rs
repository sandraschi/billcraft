#![deny(clippy::unwrap_used)]
#![deny(clippy::expect_used)]
#![deny(clippy::panic)]

use billcraft_core::*;
use chrono::{Local, NaiveDate};
use clap::{Parser, Subcommand};
use craft_biz::bus::Bus;
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "billcraft",
    author,
    version,
    about = "Local-first invoicing (§ 11 UStG numbering and locking), ebInterface 6.1, XRechnung and SEPA. CLI + MCP."
)]
struct Cli {
    #[arg(long)]
    db: Option<PathBuf>,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    Status,
    /// Create a draft. The id is an internal reference; the invoice number
    /// is assigned when the draft is issued.
    CreateInvoice {
        id: String,
        customer_id: String,
        customer_name: String,
        customer_email: String,
        #[arg(long)]
        uid: Option<String>,
        #[arg(long)]
        iban: Option<String>,
        #[arg(long)]
        bic: Option<String>,
        #[arg(long)]
        days: Option<i64>,
    },
    /// Add a line to a draft.
    AddItem {
        invoice_id: String,
        description: String,
        quantity: f64,
        unit_price_cents: i64,
        #[arg(long, default_value = "0.20")]
        tax_rate: f64,
    },
    /// Remove a line from a draft.
    DeleteLine {
        invoice_id: String,
        item_id: String,
    },
    /// Delete a draft (issued invoices are never deleted).
    DeleteDraft {
        id: String,
    },
    /// Supply date or service period, customer kind, tax note, UID, gross prices.
    Details {
        id: String,
        /// Delivery or service date (YYYY-MM-DD).
        #[arg(long)]
        supply_date: Option<String>,
        #[arg(long)]
        service_from: Option<String>,
        #[arg(long)]
        service_to: Option<String>,
        /// business or consumer.
        #[arg(long)]
        customer_kind: Option<String>,
        /// kleinunternehmer, reverse_charge, intra_eu, export, exempt, or none.
        #[arg(long)]
        tax_note: Option<String>,
        /// Customer UID; an empty string clears it.
        #[arg(long)]
        uid: Option<String>,
        /// true: line prices include VAT (shop sales); false: VAT is added.
        #[arg(long)]
        prices_gross: Option<bool>,
    },
    /// Customer address of a draft (required above EUR 400 gross).
    Address {
        id: String,
        street: String,
        postcode: String,
        city: String,
        country: String,
    },
    /// Show an invoice, its lines, the VAT per rate and, for a draft, what is
    /// missing before it can be issued.
    Show {
        id: String,
    },
    /// What a draft still needs before it can be issued.
    Check {
        id: String,
    },
    List {
        #[arg(long)]
        status: Option<String>,
    },
    /// Issue a draft: § 11 checks, next number, lock.
    Issue {
        id: String,
        /// Number series (default RE).
        #[arg(long)]
        series: Option<String>,
        /// Invoice date (YYYY-MM-DD); default the draft's date.
        #[arg(long)]
        date: Option<String>,
    },
    /// Cancel an issued invoice with a Storno (or a draft outright).
    Cancel {
        id: String,
        #[arg(long)]
        reason: String,
        #[arg(long)]
        actor: String,
    },
    /// Copy an invoice into a new draft (correction after a Storno).
    CopyDraft {
        id: String,
        new_id: String,
    },
    MarkPaid {
        id: String,
    },
    FlagOverdue {
        id: String,
    },
    ExportEbinterface {
        id: String,
    },
    /// Printable invoice (HTML; print to PDF from a browser).
    ExportHtml {
        id: String,
        /// Write to this file instead of stdout.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Your company's legal fields; without options it prints them.
    Company {
        #[arg(long)]
        legal_form: Option<String>,
        #[arg(long)]
        seat: Option<String>,
        /// Firmenbuchnummer, for example "FN 123456a".
        #[arg(long)]
        register_number: Option<String>,
        #[arg(long)]
        register_court: Option<String>,
        #[arg(long)]
        kleinunternehmer: Option<bool>,
    },
    /// Number series: list, or create one (for example one per shop).
    Series {
        #[arg(long)]
        create: Option<String>,
        #[arg(long)]
        prefix: Option<String>,
        /// Restart at 1 each year (default true).
        #[arg(long, default_value = "true")]
        yearly: bool,
    },
    /// Store the seller (`seller`) or the buyer (invoice id) used by `export-xrechnung`.
    Party {
        id: String,
        name: String,
        street: String,
        city: String,
        postcode: String,
        country: String,
        email: String,
        #[arg(long)]
        vat_id: Option<String>,
        #[arg(long)]
        phone: Option<String>,
        #[arg(long)]
        iban: Option<String>,
        #[arg(long)]
        buyer_reference: Option<String>,
        /// ISO 6523 scheme, for example 9930.
        #[arg(long)]
        peppol_scheme: Option<String>,
        /// Peppol participant id. Not the email address.
        #[arg(long)]
        peppol_id: Option<String>,
    },
    ExportXrechnung {
        id: String,
    },
    /// Prepare a Peppol package and send it when the access-point env is set.
    PeppolSend {
        id: String,
    },
    /// Not available: SEPA direct debit needs stored mandates, which BillCraft
    /// does not have yet. The command fails with that message and writes nothing.
    ExportSepa {
        invoice_ids: Vec<String>,
        #[arg(long, default_value = "Fleet Organization")]
        creditor_name: String,
        #[arg(long, default_value = "AT021200000123456789")]
        creditor_iban: String,
        #[arg(long, default_value = "BAWAGATW")]
        creditor_bic: String,
        #[arg(long, default_value = "AT99ZZZ00000000001")]
        creditor_id: String,
    },
    SubCreate {
        id: String,
        customer_id: String,
        plan_name: String,
        interval_months: i32,
        amount_cents: i64,
    },
    SubList,
    Stats,
    InboxDrain,
    /// Retention lock (GoBD/BAO): status, hold, release, country profile.
    Retention {
        #[command(subcommand)]
        op: RetentionOp,
    },
    /// Fill an empty file with labelled Northwind Traders sample invoices.
    DemoSeed,
    /// The MCP tools as JSON (the same list `tools/list` returns).
    Tools,
    Mcp,
}

#[derive(Subcommand)]
enum RetentionOp {
    /// Retention state of one invoice.
    Status { id: String },
    /// Set a deletion ban (e.g. open tax audit).
    Hold {
        id: String,
        #[arg(long)]
        actor: String,
        #[arg(long)]
        reason: String,
    },
    /// Release a deletion ban.
    Release {
        id: String,
        #[arg(long)]
        actor: String,
        #[arg(long)]
        reason: String,
    },
    /// Get or set the retention country profile (DE AT UK US).
    Profile {
        #[arg(long)]
        country: Option<String>,
    },
}

fn resolve_db(path: Option<PathBuf>) -> PathBuf {
    if let Some(p) = path {
        return p;
    }
    if let Ok(p) = std::env::var("BILLCRAFT_DB") {
        return PathBuf::from(p);
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let dir = PathBuf::from(local).join("billcraft");
        let _ = std::fs::create_dir_all(&dir);
        return dir.join("billcraft.db");
    }
    PathBuf::from("billcraft.db")
}

/// The craft-biz bus every craft shares: `CRAFT_BIZ_BUS`, else
/// `%LOCALAPPDATA%\craft-biz\bus` (craft-biz `Bus::default_root`), where
/// ShopCraft, StockCraft and TaskCraft read and write. `CRAFT_BUS_DIR`, the
/// variable BillCraft used before, still wins when set.
fn resolve_bus() -> Option<Bus> {
    if let Ok(dir) = std::env::var("CRAFT_BUS_DIR") {
        if !dir.trim().is_empty() {
            return Some(Bus::new(PathBuf::from(dir)));
        }
    }
    Some(Bus::new(Bus::default_root()))
}

fn parse_date(raw: &str, what: &str) -> Result<NaiveDate, String> {
    NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d")
        .map_err(|_| format!("{what} {raw:?} is not YYYY-MM-DD"))
}

fn opt_date(raw: Option<&str>, what: &str) -> Result<Option<NaiveDate>, String> {
    raw.filter(|r| !r.trim().is_empty())
        .map(|r| parse_date(r, what))
        .transpose()
}

/// `none` or an empty string clears the note.
fn tax_note_arg(raw: Option<&str>) -> Result<Option<Option<TaxNote>>, String> {
    match raw.map(str::trim) {
        None => Ok(None),
        Some("" | "none") => Ok(Some(None)),
        Some(n) => TaxNote::parse(n)
            .map(|n| Some(Some(n)))
            .map_err(|e| e.to_string()),
    }
}

/// CLI arguments accept the issued number (RE-2026-00001) or the internal id.
fn rid(store: &BillStore, key: &str) -> String {
    store
        .find_invoice(key)
        .map(|inv| inv.id)
        .unwrap_or_else(|_| key.to_string())
}

fn eur(cents: i64) -> String {
    format_eur_de(cents)
}

fn print_invoice(store: &BillStore, id: &str) -> Result<(), String> {
    let inv = store.find_invoice(id).map_err(|e| e.to_string())?;
    let items = store.get_items(&inv.id).map_err(|e| e.to_string())?;
    let groups = store.tax_breakdown(&inv.id).map_err(|e| e.to_string())?;
    match &inv.number {
        Some(n) => println!("Invoice {n} (id {})", inv.id),
        None => println!("Draft {} (no number until issued)", inv.id),
    }
    if inv.is_storno() {
        println!("Storno of {}", inv.cancels.as_deref().unwrap_or("?"));
    }
    if let Some(s) = &inv.canceled_by {
        println!("Canceled by Storno {s}");
    }
    println!("Customer: {} ({})", inv.customer_name, inv.customer_email);
    println!(
        "Status: {}  Date: {}  Due: {}",
        inv.status.as_str(),
        inv.issue_date,
        inv.due_date
    );
    match (inv.service_from, inv.service_to, inv.supply_date) {
        (Some(f), Some(t), _) => println!("Service period: {f} to {t}"),
        (_, _, Some(d)) => println!("Supply date: {d}"),
        _ => println!("Supply date: not set"),
    }
    if let Some(n) = &inv.tax_note {
        println!("Tax note: {n}");
    }
    if inv.prices_gross {
        println!("Line prices include VAT");
    }
    println!("Items ({}):", items.len());
    for it in &items {
        println!(
            "  #{} [{}]: {} - {}x @ {} ({} % USt) = {}",
            it.position,
            it.id,
            it.description,
            it.quantity,
            eur(it.unit_price_cents),
            (it.tax_rate * 100.0).round(),
            eur(it.total_cents)
        );
    }
    for g in &groups {
        println!(
            "  {} %: net {}  USt {}",
            g.percent_text(),
            eur(g.net_cents),
            eur(g.tax_cents)
        );
    }
    println!(
        "Net {} | USt {} | Gross {}",
        eur(inv.net_cents),
        eur(inv.tax_cents),
        eur(inv.gross_cents)
    );
    if inv.status == InvoiceStatus::Draft {
        let problems = store.issue_problems(&inv.id).map_err(|e| e.to_string())?;
        if problems.is_empty() {
            println!("Ready to issue.");
        } else {
            println!("Before issuing:");
            for p in problems {
                println!("  - {p}");
            }
        }
        print_warnings(&store.issue_warnings(&inv.id).map_err(|e| e.to_string())?);
    }
    Ok(())
}

/// Non-blocking issue warnings, after the blocking problems.
fn print_warnings(warnings: &[String]) {
    if !warnings.is_empty() {
        println!("Check (does not block issuing):");
        for w in warnings {
            println!("  ! {w}");
        }
    }
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    let db_path = resolve_db(cli.db);
    let store = BillStore::open(&db_path)?;
    let bus = resolve_bus();
    let service = BillService::new(store, bus);

    let Some(cmd) = cli.command else {
        println!(
            "BillCraft - local-first invoicing, ebInterface and SEPA. Use --help for subcommands."
        );
        return Ok(());
    };
    let store = service.store();

    match cmd {
        Commands::Status => {
            let stats = store.stats()?;
            println!("Invoices: {}", stats.total_invoices);
            println!("Gross invoiced: {}", eur(stats.total_gross_cents));
            println!("Paid: {}", eur(stats.paid_gross_cents));
            println!("Overdue: {}", eur(stats.overdue_gross_cents));
            println!("MRR: {}", eur(stats.mrr_cents));
        }
        Commands::CreateInvoice {
            id,
            customer_id,
            customer_name,
            customer_email,
            uid,
            iban,
            bic,
            days,
        } => {
            let today = Local::now().date_naive();
            let due = today + chrono::Days::new(days.unwrap_or(14).max(0) as u64);
            let inv = store.create_invoice(
                &id,
                &customer_id,
                &customer_name,
                &customer_email,
                uid.as_deref(),
                iban.as_deref(),
                bic.as_deref(),
                today,
                due,
                None,
            )?;
            println!(
                "Created draft {} for {}. It gets its number when issued.",
                inv.id, inv.customer_name
            );
        }
        Commands::AddItem {
            invoice_id,
            description,
            quantity,
            unit_price_cents,
            tax_rate,
        } => {
            let invoice_id = rid(store, &invoice_id);
            let it = store.add_item(
                &invoice_id,
                &description,
                quantity,
                unit_price_cents,
                tax_rate,
            )?;
            let inv = store.get_invoice(&invoice_id)?;
            println!(
                "Added line {} to {}. Gross now {}",
                it.id,
                invoice_id,
                eur(inv.gross_cents)
            );
        }
        Commands::DeleteLine {
            invoice_id,
            item_id,
        } => {
            let invoice_id = rid(store, &invoice_id);
            store.delete_item(&invoice_id, &item_id)?;
            println!("Removed line {item_id} from {invoice_id}");
        }
        Commands::DeleteDraft { id } => {
            let id = rid(store, &id);
            store.delete_draft(&id)?;
            println!("Deleted draft {id}");
        }
        Commands::Details {
            id,
            supply_date,
            service_from,
            service_to,
            customer_kind,
            tax_note,
            uid,
            prices_gross,
        } => {
            let id = rid(store, &id);
            let details = DraftDetails {
                supply_date: opt_date(supply_date.as_deref(), "supply date")?,
                service_from: opt_date(service_from.as_deref(), "service from")?,
                service_to: opt_date(service_to.as_deref(), "service to")?,
                customer_kind,
                tax_note: tax_note_arg(tax_note.as_deref())?,
                customer_uid: uid.map(|u| Some(u).filter(|u| !u.trim().is_empty())),
                prices_gross,
            };
            store.set_draft_details(&id, &details)?;
            print_invoice(store, &id)?;
        }
        Commands::Address {
            id,
            street,
            postcode,
            city,
            country,
        } => {
            let id = rid(store, &id);
            store.set_customer_address(&id, &street, &postcode, &city, &country)?;
            println!("Stored the customer address of {id}");
        }
        Commands::Show { id } => print_invoice(store, &id)?,
        Commands::Check { id } => {
            let id = rid(store, &id);
            let problems = store.issue_problems(&id)?;
            if problems.is_empty() {
                println!("{id} is ready to issue.");
            } else {
                for p in problems {
                    println!("- {p}");
                }
            }
            print_warnings(&store.issue_warnings(&id)?);
        }
        Commands::List { status } => {
            let filter = status.as_deref().and_then(InvoiceStatus::from_str_opt);
            for i in store.list_invoices(filter)? {
                println!(
                    "{:16} {:24} {:22} {:9} {:>14}",
                    i.number.as_deref().unwrap_or("(draft)"),
                    i.id,
                    i.customer_name,
                    if i.is_storno() {
                        "storno"
                    } else {
                        i.status.as_str()
                    },
                    eur(i.gross_cents)
                );
            }
        }
        Commands::Issue { id, series, date } => {
            let id = rid(store, &id);
            let opts = IssueOptions {
                series,
                issue_date: opt_date(date.as_deref(), "date")?,
            };
            let warnings = store.issue_warnings(&id)?;
            let inv = service.issue_invoice_with(&id, &opts)?;
            println!(
                "Issued {} as {} ({}). It is locked now; corrections go through a Storno.",
                inv.id,
                inv.display_number(),
                eur(inv.gross_cents)
            );
            print_warnings(&warnings);
        }
        Commands::Cancel { id, reason, actor } => {
            let id = rid(store, &id);
            let inv = service.cancel_invoice(&id, &reason, &actor)?;
            if inv.is_storno() {
                println!(
                    "Storno {} ({}) cancels {id}",
                    inv.display_number(),
                    eur(inv.gross_cents)
                );
            } else {
                println!("Draft {id} canceled");
            }
        }
        Commands::CopyDraft { id, new_id } => {
            let id = rid(store, &id);
            let inv = store.copy_as_draft(&id, &new_id)?;
            println!("New draft {} with {} gross", inv.id, eur(inv.gross_cents));
        }
        Commands::MarkPaid { id } => {
            let id = rid(store, &id);
            let inv = service.mark_paid(&id)?;
            println!("Marked {} as paid", inv.display_number());
        }
        Commands::FlagOverdue { id } => {
            let id = rid(store, &id);
            let inv = service.flag_overdue(&id)?;
            println!(
                "Marked {} as overdue and emitted the penalty signal",
                inv.display_number()
            );
        }
        Commands::ExportEbinterface { id } => {
            println!("{}", store.export_ebinterface(&rid(store, &id))?)
        }
        Commands::ExportHtml { id, out } => {
            let id = rid(store, &id);
            let html = store.export_html(&id)?;
            match out {
                Some(path) => {
                    std::fs::write(&path, html)?;
                    println!("Wrote {}", path.display());
                }
                None => println!("{html}"),
            }
        }
        Commands::Company {
            legal_form,
            seat,
            register_number,
            register_court,
            kleinunternehmer,
        } => {
            let mut p = store.company_profile()?;
            let changing = legal_form.is_some()
                || seat.is_some()
                || register_number.is_some()
                || register_court.is_some()
                || kleinunternehmer.is_some();
            if let Some(v) = legal_form {
                p.legal_form = v;
            }
            if let Some(v) = seat {
                p.seat = v;
            }
            if let Some(v) = register_number {
                p.register_number = v;
            }
            if let Some(v) = register_court {
                p.register_court = v;
            }
            if let Some(v) = kleinunternehmer {
                p.kleinunternehmer = v;
            }
            if changing {
                store.set_company_profile(&p)?;
            }
            println!("{}", serde_json::to_string_pretty(&p)?);
        }
        Commands::Series {
            create,
            prefix,
            yearly,
        } => {
            if let Some(id) = create {
                let prefix = prefix.unwrap_or_else(|| id.clone());
                store.create_series(&id, &prefix, yearly)?;
            }
            println!("{}", serde_json::to_string_pretty(&store.list_series()?)?);
        }
        Commands::Party {
            id,
            name,
            street,
            city,
            postcode,
            country,
            email,
            vat_id,
            phone,
            iban,
            buyer_reference,
            peppol_scheme,
            peppol_id,
        } => {
            store.save_xrechnung_party(
                &id,
                &XrParty {
                    name,
                    street,
                    city,
                    postcode,
                    country,
                    email,
                    vat_id,
                    phone,
                    iban,
                    buyer_reference,
                    peppol_scheme,
                    peppol_id,
                },
            )?;
            println!("Stored XRechnung party {id}");
        }
        Commands::ExportXrechnung { id } => {
            println!("{}", store.export_xrechnung(&rid(store, &id))?)
        }
        Commands::PeppolSend { id } => {
            let id = rid(store, &id);
            let out = service.peppol_send(&id)?;
            println!("{} {}", out.status, out.message_id);
            println!("{}", out.detail);
        }
        Commands::ExportSepa {
            invoice_ids,
            creditor_name,
            creditor_iban,
            creditor_bic,
            creditor_id,
        } => {
            let invoice_ids: Vec<String> = invoice_ids.iter().map(|i| rid(store, i)).collect();
            let xml = store.export_sepa_direct_debit(
                &invoice_ids,
                &creditor_name,
                &creditor_iban,
                &creditor_bic,
                &creditor_id,
            )?;
            println!("{xml}");
        }
        Commands::SubCreate {
            id,
            customer_id,
            plan_name,
            interval_months,
            amount_cents,
        } => {
            let next =
                Local::now().date_naive() + chrono::Months::new(interval_months.max(1) as u32);
            let sub = store.create_subscription(
                &id,
                &customer_id,
                &plan_name,
                interval_months,
                amount_cents,
                next,
            )?;
            println!(
                "Created subscription {} for {} at {}/{}mo",
                sub.id,
                sub.customer_id,
                eur(sub.amount_cents),
                sub.interval_months
            );
        }
        Commands::SubList => {
            for s in store.list_subscriptions()? {
                println!(
                    "{:12} {:16} {:14} {} (next: {})",
                    s.id,
                    s.customer_id,
                    s.plan_name,
                    eur(s.amount_cents),
                    s.next_billing_date
                );
            }
        }
        Commands::Stats => println!("{}", serde_json::to_string_pretty(&store.stats()?)?),
        Commands::InboxDrain => {
            let res = service.drain_inbox()?;
            println!(
                "Drained {} events from inbox. Invoices created: {:?}",
                res.processed, res.created_invoices
            );
        }
        Commands::DemoSeed => {
            let n = store.seed_northwind_demo()?;
            println!("Loaded {n} labelled Northwind Traders demo invoices.");
        }
        Commands::Retention { op } => match op {
            RetentionOp::Status { id } => {
                let id = rid(store, &id);
                println!(
                    "{}",
                    serde_json::to_string_pretty(&service.retention_status(&id)?)?
                )
            }
            RetentionOp::Hold { id, actor, reason } => println!(
                "{}",
                serde_json::to_string_pretty(&service.set_legal_hold(&id, &actor, &reason)?)?
            ),
            RetentionOp::Release { id, actor, reason } => println!(
                "{}",
                serde_json::to_string_pretty(&service.release_legal_hold(&id, &actor, &reason)?)?
            ),
            RetentionOp::Profile { country } => {
                let c = match country {
                    Some(code) => service.set_retention_profile(&code)?,
                    None => service.retention_profile()?,
                };
                println!("{}", json!({ "country": c }));
            }
        },
        Commands::Tools => println!("{}", serde_json::to_string_pretty(&tool_defs())?),
        Commands::Mcp => run_mcp_server(&service)?,
    }

    Ok(())
}

fn tool(name: &str, description: &str, props: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": { "type": "object", "properties": props, "required": required },
    })
}

/// The MCP tools. `billcraft tools` prints this same list.
fn tool_defs() -> Vec<Value> {
    let id = json!({ "id": { "type": "string", "description": "Invoice id or number" } });
    let s = |d: &str| json!({ "type": "string", "description": d });
    vec![
        tool("bill_stats", "Billing totals: invoiced, paid, overdue, MRR.", json!({}), &[]),
        tool(
            "invoice_list",
            "List invoices, optionally by status (draft, issued, paid, overdue, canceled).",
            json!({ "status": s("Status filter") }),
            &[],
        ),
        tool(
            "invoice_get",
            "One invoice with its lines, VAT per rate and, for a draft, what is missing before it can be issued.",
            id.clone(),
            &["id"],
        ),
        tool(
            "invoice_create",
            "Create a draft. The id is an internal reference (generated when empty); the invoice number comes at issue.",
            json!({
                "customer_name": s("Customer name"),
                "customer_email": s("Customer email"),
                "id": s("Internal reference (optional)"),
                "customer_id": s("Customer code (optional)"),
                "customer_uid": s("Customer UID (optional)"),
                "days": { "type": "integer", "description": "Payment term in days (default 14)" }
            }),
            &["customer_name", "customer_email"],
        ),
        tool(
            "invoice_add_item",
            "Add a line to a draft. tax_rate is a fraction: 0.2 = 20 %.",
            json!({
                "id": s("Draft id"),
                "description": s("Line text"),
                "quantity": { "type": "number" },
                "unit_price_cents": { "type": "integer" },
                "tax_rate": { "type": "number" }
            }),
            &["id", "description", "quantity", "unit_price_cents", "tax_rate"],
        ),
        tool(
            "invoice_delete_line",
            "Remove a line from a draft.",
            json!({ "id": s("Draft id"), "item_id": s("Line id") }),
            &["id", "item_id"],
        ),
        tool(
            "invoice_set_details",
            "Draft header: supply_date or service_from/service_to (YYYY-MM-DD), customer_kind (business|consumer), tax_note (kleinunternehmer|reverse_charge|intra_eu|export|exempt|none), customer_uid, prices_gross.",
            json!({
                "id": s("Draft id"),
                "supply_date": s("YYYY-MM-DD"),
                "service_from": s("YYYY-MM-DD"),
                "service_to": s("YYYY-MM-DD"),
                "customer_kind": s("business or consumer"),
                "tax_note": s("Reason for 0 % USt, or none"),
                "customer_uid": s("Customer UID; empty clears"),
                "prices_gross": { "type": "boolean" }
            }),
            &["id"],
        ),
        tool(
            "invoice_set_address",
            "Customer address of a draft (required above EUR 400 gross).",
            json!({
                "id": s("Draft id"), "street": s("Street"), "postcode": s("Postcode"),
                "city": s("City"), "country": s("Two-letter country code")
            }),
            &["id", "street", "postcode", "city", "country"],
        ),
        tool(
            "invoice_check",
            "What a draft still needs before it can be issued (§ 11 UStG fields).",
            id.clone(),
            &["id"],
        ),
        tool(
            "invoice_issue",
            "Issue a draft: § 11 checks, next number in the series, lock. Irreversible; corrections need a Storno.",
            json!({ "id": s("Draft id"), "series": s("Number series (default RE)"), "issue_date": s("YYYY-MM-DD (default the draft's date)") }),
            &["id"],
        ),
        tool(
            "invoice_cancel",
            "Cancel an issued invoice with a Storno document (GS series), or a draft outright. Irreversible.",
            json!({ "id": s("Invoice id or number"), "reason": s("Why"), "actor": s("Who") }),
            &["id", "reason", "actor"],
        ),
        tool(
            "invoice_copy_as_draft",
            "Copy an invoice into a new draft, for the corrected invoice after a Storno.",
            json!({ "id": s("Invoice id or number"), "new_id": s("New draft id (optional)") }),
            &["id"],
        ),
        tool("invoice_mark_paid", "Mark an issued invoice paid.", id.clone(), &["id"]),
        tool("invoice_flag_overdue", "Mark an issued invoice overdue and emit the dunning signal.", id.clone(), &["id"]),
        tool(
            "invoice_export",
            "Export an invoice: html (printable, also drafts), ebinterface (6.1), xrechnung (UBL 3.0.2). Nothing is sent.",
            json!({ "id": s("Invoice id or number"), "format": s("html, ebinterface or xrechnung") }),
            &["id", "format"],
        ),
        tool("company_get", "Your company: seller party and legal fields (legal form, seat, FN, court, Kleinunternehmer).", json!({}), &[]),
        tool(
            "company_set",
            "Change your company's legal fields; omitted fields stay.",
            json!({
                "legal_form": s("GmbH, FlexCo, e.U., ..."), "seat": s("Sitz"),
                "register_number": s("FN 123456a"), "register_court": s("Handelsgericht Wien"),
                "kleinunternehmer": { "type": "boolean" }
            }),
            &[],
        ),
        tool("series_list", "Number series and their next numbers.", json!({}), &[]),
        tool("bill_retention_status", "Retention state of one invoice", id.clone(), &["id"]),
        tool(
            "bill_retention_hold",
            "Set a deletion ban on an invoice",
            json!({ "id": s("Invoice id"), "actor": s("Who"), "reason": s("Why") }),
            &["id", "actor", "reason"],
        ),
        tool(
            "bill_retention_release",
            "Release a deletion ban on an invoice",
            json!({ "id": s("Invoice id"), "actor": s("Who"), "reason": s("Why") }),
            &["id", "actor", "reason"],
        ),
        tool(
            "bill_retention_profile",
            "Get or set the retention country profile (DE AT UK US)",
            json!({ "country": s("DE, AT, UK or US") }),
            &[],
        ),
        tool("inbox_drain", "Turn bus events (contracts, quotes, timesheets, shop orders) into invoices.", json!({}), &[]),
    ]
}

fn args(req: &Value) -> Value {
    req.get("params")
        .and_then(|p| p.get("arguments"))
        .cloned()
        .unwrap_or_else(|| json!({}))
}

fn str_arg(a: &Value, key: &str) -> Result<String, String> {
    opt_arg(a, key).ok_or_else(|| format!("missing string argument {key:?}"))
}

fn opt_arg(a: &Value, key: &str) -> Option<String> {
    a.get(key)
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .filter(|v| !v.trim().is_empty())
}

/// Internal id for a number or an id.
fn resolve(store: &BillStore, a: &Value) -> Result<String, String> {
    let key = str_arg(a, "id")?;
    store
        .find_invoice(&key)
        .map(|i| i.id)
        .map_err(|e| e.to_string())
}

fn invoice_json(store: &BillStore, id: &str) -> Result<Value, String> {
    let inv = store.get_invoice(id).map_err(|e| e.to_string())?;
    let items = store.get_items(id).map_err(|e| e.to_string())?;
    let groups = store.tax_breakdown(id).map_err(|e| e.to_string())?;
    let (problems, warnings) = if inv.status == InvoiceStatus::Draft {
        (
            store.issue_problems(id).map_err(|e| e.to_string())?,
            store.issue_warnings(id).map_err(|e| e.to_string())?,
        )
    } else {
        (Vec::new(), Vec::new())
    };
    Ok(json!({
        "invoice": inv, "items": items, "tax": groups,
        "issue_problems": problems, "issue_warnings": warnings
    }))
}

fn call_tool(service: &BillService, name: &str, a: &Value) -> Result<Value, String> {
    let store = service.store();
    let e = |e: BillCoreError| e.to_string();
    let se = |e: BillStoreError| e.to_string();
    Ok(match name {
        "bill_stats" => json!(store.stats().map_err(se)?),
        "invoice_list" => {
            let filter = opt_arg(a, "status")
                .as_deref()
                .and_then(InvoiceStatus::from_str_opt);
            json!(store.list_invoices(filter).map_err(se)?)
        }
        "invoice_get" | "invoice_check" => {
            let id = resolve(store, a)?;
            if name == "invoice_check" {
                json!({
                    "id": id,
                    "issue_problems": store.issue_problems(&id).map_err(se)?,
                    "issue_warnings": store.issue_warnings(&id).map_err(se)?,
                })
            } else {
                invoice_json(store, &id)?
            }
        }
        "invoice_create" => {
            let customer = str_arg(a, "customer_name")?;
            let email = str_arg(a, "customer_email")?;
            let today = Local::now().date_naive();
            let id = opt_arg(a, "id")
                .unwrap_or_else(|| format!("DRAFT-{}", Local::now().format("%Y%m%d-%H%M%S%3f")));
            let code = opt_arg(a, "customer_id").unwrap_or_else(|| {
                customer
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .take(24)
                    .collect()
            });
            let days = a.get("days").and_then(Value::as_i64).unwrap_or(14).max(0);
            store
                .create_invoice(
                    &id,
                    &code,
                    &customer,
                    &email,
                    opt_arg(a, "customer_uid").as_deref(),
                    None,
                    None,
                    today,
                    today + chrono::Days::new(days as u64),
                    None,
                )
                .map_err(se)?;
            invoice_json(store, &id)?
        }
        "invoice_add_item" => {
            let id = resolve(store, a)?;
            let num = |k: &str| {
                a.get(k)
                    .and_then(Value::as_f64)
                    .ok_or_else(|| format!("missing number argument {k:?}"))
            };
            let cents = a
                .get("unit_price_cents")
                .and_then(Value::as_i64)
                .ok_or("missing integer argument \"unit_price_cents\"")?;
            store
                .add_item(
                    &id,
                    &str_arg(a, "description")?,
                    num("quantity")?,
                    cents,
                    num("tax_rate")?,
                )
                .map_err(se)?;
            invoice_json(store, &id)?
        }
        "invoice_delete_line" => {
            let id = resolve(store, a)?;
            store
                .delete_item(&id, &str_arg(a, "item_id")?)
                .map_err(se)?;
            invoice_json(store, &id)?
        }
        "invoice_set_details" => {
            let id = resolve(store, a)?;
            let details = DraftDetails {
                supply_date: opt_date(opt_arg(a, "supply_date").as_deref(), "supply_date")?,
                service_from: opt_date(opt_arg(a, "service_from").as_deref(), "service_from")?,
                service_to: opt_date(opt_arg(a, "service_to").as_deref(), "service_to")?,
                customer_kind: opt_arg(a, "customer_kind"),
                tax_note: tax_note_arg(a.get("tax_note").and_then(Value::as_str))?,
                customer_uid: a
                    .get("customer_uid")
                    .and_then(Value::as_str)
                    .map(|u| Some(u.to_string()).filter(|u| !u.trim().is_empty())),
                prices_gross: a.get("prices_gross").and_then(Value::as_bool),
            };
            store.set_draft_details(&id, &details).map_err(se)?;
            invoice_json(store, &id)?
        }
        "invoice_set_address" => {
            let id = resolve(store, a)?;
            store
                .set_customer_address(
                    &id,
                    &str_arg(a, "street")?,
                    &str_arg(a, "postcode")?,
                    &str_arg(a, "city")?,
                    &str_arg(a, "country")?,
                )
                .map_err(se)?;
            invoice_json(store, &id)?
        }
        "invoice_issue" => {
            let id = resolve(store, a)?;
            let opts = IssueOptions {
                series: opt_arg(a, "series"),
                issue_date: opt_date(opt_arg(a, "issue_date").as_deref(), "issue_date")?,
            };
            let warnings = store.issue_warnings(&id).map_err(se)?;
            let mut v = json!(service.issue_invoice_with(&id, &opts).map_err(e)?);
            v["issue_warnings"] = json!(warnings);
            v
        }
        "invoice_cancel" => {
            let id = resolve(store, a)?;
            json!(service
                .cancel_invoice(&id, &str_arg(a, "reason")?, &str_arg(a, "actor")?)
                .map_err(e)?)
        }
        "invoice_copy_as_draft" => {
            let id = resolve(store, a)?;
            let new_id = opt_arg(a, "new_id").unwrap_or_else(|| format!("{id}-K"));
            store.copy_as_draft(&id, &new_id).map_err(se)?;
            invoice_json(store, &new_id)?
        }
        "invoice_mark_paid" => json!(service.mark_paid(&resolve(store, a)?).map_err(e)?),
        "invoice_flag_overdue" => json!(service.flag_overdue(&resolve(store, a)?).map_err(e)?),
        "invoice_export" => {
            let id = resolve(store, a)?;
            let text = match str_arg(a, "format")?.to_ascii_lowercase().as_str() {
                "html" => store.export_html(&id),
                "ebinterface" => store.export_ebinterface(&id),
                "xrechnung" => store.export_xrechnung(&id),
                other => {
                    return Err(format!(
                        "unknown format {other:?} (html, ebinterface, xrechnung)"
                    ))
                }
            }
            .map_err(se)?;
            json!({ "id": id, "content": text })
        }
        "company_get" => json!({
            "seller": store.get_xrechnung_party("seller").map_err(se)?.map(|p| json!({
                "name": p.name, "street": p.street, "postcode": p.postcode, "city": p.city,
                "country": p.country, "email": p.email, "vat_id": p.vat_id, "phone": p.phone, "iban": p.iban
            })),
            "profile": store.company_profile().map_err(se)?,
            "invoice_rules": store.invoice_rules().map_err(se)?,
        }),
        "company_set" => {
            let mut p = store.company_profile().map_err(se)?;
            if let Some(v) = a.get("legal_form").and_then(Value::as_str) {
                p.legal_form = v.to_string();
            }
            if let Some(v) = a.get("seat").and_then(Value::as_str) {
                p.seat = v.to_string();
            }
            if let Some(v) = a.get("register_number").and_then(Value::as_str) {
                p.register_number = v.to_string();
            }
            if let Some(v) = a.get("register_court").and_then(Value::as_str) {
                p.register_court = v.to_string();
            }
            if let Some(v) = a.get("kleinunternehmer").and_then(Value::as_bool) {
                p.kleinunternehmer = v;
            }
            store.set_company_profile(&p).map_err(se)?;
            json!(p)
        }
        "series_list" => json!(store.list_series().map_err(se)?),
        "bill_retention_status" => {
            json!(service.retention_status(&str_arg(a, "id")?).map_err(e)?)
        }
        "bill_retention_hold" => json!(service
            .set_legal_hold(
                &str_arg(a, "id")?,
                &str_arg(a, "actor")?,
                &str_arg(a, "reason")?
            )
            .map_err(e)?),
        "bill_retention_release" => json!(service
            .release_legal_hold(
                &str_arg(a, "id")?,
                &str_arg(a, "actor")?,
                &str_arg(a, "reason")?
            )
            .map_err(e)?),
        "bill_retention_profile" => {
            let c = match opt_arg(a, "country") {
                Some(code) => service.set_retention_profile(&code).map_err(e)?,
                None => service.retention_profile().map_err(e)?,
            };
            json!({ "country": c })
        }
        "inbox_drain" => json!(service.drain_inbox().map_err(e)?),
        other => return Err(format!("unknown tool {other:?}")),
    })
}

/// Newest MCP revision this server speaks.
const PROTOCOL_VERSION: &str = "2026-07-28";
/// Revisions this server can answer in. On `initialize` the client's requested version is
/// echoed when listed, else [`PROTOCOL_VERSION`] (MCP version negotiation, as in devcraft).
/// Claude Code rejected a fixed 2026-07-28 reply ("protocol version is not supported"), BUG-098.
const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &[
    PROTOCOL_VERSION,
    "2025-11-25",
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
];

fn negotiate_protocol(params: Option<&serde_json::Value>) -> &'static str {
    let asked = params
        .and_then(|p| p.get("protocolVersion"))
        .and_then(serde_json::Value::as_str);
    SUPPORTED_PROTOCOL_VERSIONS
        .iter()
        .copied()
        .find(|v| Some(*v) == asked)
        .unwrap_or(PROTOCOL_VERSION)
}

/// Handle one JSON-RPC line; `None` for notifications.
fn handle(service: &BillService, line: &str) -> Option<Value> {
    let Ok(req) = serde_json::from_str::<Value>(line) else {
        return Some(
            json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "Parse error" } }),
        );
    };
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let id = req.get("id").cloned();
    let result = match method {
        "initialize" => json!({
            "protocolVersion": negotiate_protocol(req.get("params")),
            "serverInfo": { "name": "billcraft-mcp", "version": env!("CARGO_PKG_VERSION") },
            "capabilities": { "tools": {} }
        }),
        "tools/list" => json!({ "tools": tool_defs() }),
        "tools/call" => {
            let name = req
                .get("params")
                .and_then(|p| p.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            // A failing tool answers with isError; the server keeps running.
            match call_tool(service, name, &args(&req)) {
                Ok(v) => json!({ "content": [{ "type": "text",
                    "text": serde_json::to_string_pretty(&v).unwrap_or_default() }] }),
                Err(msg) => json!({ "isError": true, "content": [{ "type": "text", "text": msg }] }),
            }
        }
        _ => {
            return id.map(|id| {
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "Method not found" } })
            })
        }
    };
    id.map(|id| json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn run_mcp_server(service: &BillService) -> Result<(), Box<dyn std::error::Error>> {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(resp) = handle(service, &line) {
            writeln!(stdout, "{}", serde_json::to_string(&resp)?)?;
            stdout.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(service: &BillService, name: &str, args: Value) -> Value {
        let line = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": name, "arguments": args } })
        .to_string();
        handle(service, &line).unwrap_or(Value::Null)
    }

    fn text(resp: &Value) -> String {
        resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    #[test]
    fn mcp_lists_every_tool_and_survives_errors() -> Result<(), String> {
        let store = BillStore::open_in_memory().map_err(|e| e.to_string())?;
        let service = BillService::new(store, None);
        let list = handle(
            &service,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
        )
        .ok_or("no list")?;
        let tools = list["result"]["tools"].as_array().ok_or("tools")?;
        if tools.len() != tool_defs().len() || tools.len() < 20 {
            return Err(format!("{} tools", tools.len()));
        }
        // Every listed tool is handled (none falls through to "unknown tool").
        for t in tools {
            let name = t["name"].as_str().unwrap_or_default();
            let resp = call(&service, name, json!({}));
            if text(&resp).contains("unknown tool") {
                return Err(format!("{name} is listed but not handled"));
            }
        }
        // An error is a tool result, not the end of the server.
        let bad = call(&service, "invoice_issue", json!({ "id": "nope" }));
        if bad["result"]["isError"] != json!(true) {
            return Err(format!("{bad}"));
        }
        let created = call(
            &service,
            "invoice_create",
            json!({ "id": "M1", "customer_name": "Hannes Mockinger", "customer_email": "h@example.test" }),
        );
        if !text(&created).contains("\"status\": \"draft\"") {
            return Err(text(&created));
        }
        let added = call(
            &service,
            "invoice_add_item",
            json!({ "id": "M1", "description": "Beratung", "quantity": 2, "unit_price_cents": 10000, "tax_rate": 0.2 }),
        );
        if !text(&added).contains("your company is missing") {
            return Err(text(&added));
        }
        Ok(())
    }
}

#[cfg(test)]
mod bug098_negotiate_tests {
    use super::*;

    #[test]
    fn initialize_echoes_a_supported_client_version() {
        let p = |v: &str| serde_json::json!({ "protocolVersion": v });
        assert_eq!(negotiate_protocol(Some(&p("2024-11-05"))), "2024-11-05");
        assert_eq!(negotiate_protocol(Some(&p("2025-06-18"))), "2025-06-18");
        assert_eq!(negotiate_protocol(Some(&p("1999-01-01"))), PROTOCOL_VERSION);
        assert_eq!(negotiate_protocol(None), PROTOCOL_VERSION);
    }
}
