#![deny(clippy::unwrap_used)]
#![deny(clippy::expect_used)]
#![deny(clippy::panic)]

use billcraft_core::*;
use chrono::{Days, Local, NaiveDate};
use craft_biz::bus::Bus;
use craft_biz::Money;
use craft_biz_ui::bookend::{self, Bar, Spec};
use craft_biz_ui::kanban::{self, Board, Card, Column};
use craft_biz_ui::menu::Item;
use craft_biz_ui::theme::{self, tokens, Tone};
use craft_biz_ui::widgets;
use eframe::egui::{self, RichText};
use std::path::PathBuf;
use std::sync::LazyLock;

/// BillCraft's German catalog (English is the key; craft-i18n format).
static DE: LazyLock<craft_biz_ui::catalog::Catalog> =
    LazyLock::new(|| craft_biz_ui::catalog::Catalog::german(include_str!("../i18n/de.tsv")));

/// `en` in the selected language.
fn tr(en: &'static str) -> &'static str {
    DE.tr(en)
}

/// An invoice status word (draft, issued, paid, overdue, canceled) in the
/// selected language.
fn tr_status(status: &str) -> String {
    match status {
        "draft" => tr("draft"),
        "issued" => tr("issued"),
        "paid" => tr("paid"),
        "overdue" => tr("overdue"),
        "canceled" => tr("canceled"),
        other => other,
    }
    .to_string()
}

/// `en` in the selected language with its `{name}` placeholders filled.
fn trf(en: &str, args: &[(&str, &dyn std::fmt::Display)]) -> String {
    DE.trf(en, args)
}

pub fn resolve_db(path: Option<PathBuf>) -> PathBuf {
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

pub fn default_db() -> PathBuf {
    resolve_db(None)
}

/// Seed the Northwind Traders demo dataset into `path` if the database has no
/// invoices yet. Safe to call repeatedly (idempotent).
pub fn seed_demo_at(path: &std::path::Path) -> Result<usize, String> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let store = BillStore::open(path).map_err(|e| e.to_string())?;
    let existing = store.list_invoices(None).map_err(|e| e.to_string())?;
    if !existing.is_empty() {
        return Ok(0);
    }
    store.seed_northwind_demo().map_err(|e| e.to_string())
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

pub fn run_smoke_checks() -> Result<(), Box<dyn std::error::Error>> {
    let store = BillStore::open_in_memory()?;
    let inv = store.create_invoice(
        "SMOKE-001",
        "cust_test",
        "Test GmbH",
        "test@test.at",
        Some("ATU99999999"),
        Some("AT000000000000000000"),
        Some("TESTBIC"),
        NaiveDate::from_ymd_opt(2026, 11, 1).unwrap_or_default(),
        NaiveDate::from_ymd_opt(2026, 11, 15).unwrap_or_default(),
        Some("Smoke invoice"),
    )?;
    store.add_item(&inv.id, "Cloud Maintenance", 5.0, 10000, 0.20)?;
    store.save_xrechnung_party(
        "seller",
        &XrParty {
            name: "Smoke Seller e.U.".into(),
            street: "Testgasse 1".into(),
            city: "Wien".into(),
            postcode: "1010".into(),
            country: "AT".into(),
            email: "smoke@example.test".into(),
            vat_id: Some("ATU99999999".into()),
            phone: None,
            iban: None,
            buyer_reference: None,
            peppol_scheme: None,
            peppol_id: None,
        },
    )?;
    store.set_customer_address(&inv.id, "Ring 1", "1010", "Wien", "AT")?;
    store.set_draft_details(
        &inv.id,
        &DraftDetails {
            supply_date: Some(inv.issue_date),
            ..Default::default()
        },
    )?;
    let issued = store.issue_invoice(&inv.id, &IssueOptions::default())?;
    let eb = store.export_ebinterface(&inv.id)?;
    if issued.number.is_none() || !eb.contains(issued.display_number()) {
        return Err(tr("ebInterface export failed smoke verification").into());
    }
    bookend::smoke("BillCraft", env!("CARGO_PKG_VERSION"), "invoices")?;
    println!("smoke: ok (billcraft-app)");
    Ok(())
}

pub struct BillCraftApp {
    service: BillService,
    invoices: Vec<Invoice>,
    subs: Vec<Subscription>,
    stats: BillStats,
    selected_invoice: Option<String>,
    items: Vec<InvoiceItem>,
    preview_title: String,
    preview: Option<String>,
    notice: String,
    bar: Bar,
    dark: bool,
    zoom: f32,
    lang_de: bool,
    draft_number: String,
    draft_name: String,
    draft_email: String,
    draft_iban: String,
    draft_bic: String,
    line_desc: String,
    line_qty: String,
    line_price: String,
    line_tax: String,
    seller_name: String,
    seller_street: String,
    seller_city: String,
    seller_postcode: String,
    seller_country: String,
    seller_email: String,
    seller_vat: String,
    seller_phone: String,
    seller_iban: String,
    seller_scheme: String,
    seller_peppol: String,
    buyer_street: String,
    buyer_city: String,
    buyer_postcode: String,
    buyer_country: String,
    buyer_ref: String,
    buyer_scheme: String,
    buyer_peppol: String,
    sepa_name: String,
    sepa_iban: String,
    sepa_bic: String,
    sepa_id: String,
    sub_id: String,
    sub_customer: String,
    sub_plan: String,
    sub_months: String,
    sub_price: String,
    hold_actor: String,
    hold_reason: String,
    holding: bool,
    filter_status: Option<InvoiceStatus>,
    show_create: bool,
    show_kanban: bool,
    export_dir: PathBuf,
    det_supply: String,
    det_from: String,
    det_to: String,
    det_consumer: bool,
    det_gross: bool,
    det_note: Option<TaxNote>,
    det_uid: String,
    cancel_reason: String,
    cancel_actor: String,
    canceling: bool,
    company: CompanyProfile,
}

type BillApp = BillCraftApp;

impl BillCraftApp {
    pub fn open(db_path: PathBuf) -> Result<Self, String> {
        if let Some(parent) = db_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let store = BillStore::open(&db_path)
            .map_err(|e| format!("Failed to open billcraft DB at {}: {e}", db_path.display()))?;
        let export_dir = db_path
            .parent()
            .map(|p| p.join("exports"))
            .unwrap_or_else(|| PathBuf::from("exports"));
        Ok(Self::new(
            BillService::new(store, resolve_bus()),
            export_dir,
        ))
    }

    pub fn open_default() -> Result<Self, String> {
        Self::open(default_db())
    }

    pub fn set_lang_de(&mut self, de: bool) {
        self.lang_de = de;
        craft_biz_ui::catalog::set_german(de);
    }

    pub fn render_embedded(&mut self, ui: &mut egui::Ui) {
        self.dark = ui.visuals().dark_mode;
        self.render_body(ui, false);
    }

    fn new(service: BillService, export_dir: PathBuf) -> Self {
        let company = service.store().company_profile().unwrap_or_default();
        let seller = service
            .store()
            .get_xrechnung_party("seller")
            .ok()
            .flatten()
            .unwrap_or_else(empty_party);
        let mut app = Self {
            service,
            invoices: Vec::new(),
            subs: Vec::new(),
            stats: empty_stats(),
            selected_invoice: None,
            items: Vec::new(),
            preview_title: String::new(),
            preview: None,
            notice: String::new(),
            bar: Bar::new(),
            dark: true,
            zoom: 1.0,
            lang_de: false,
            draft_number: String::new(),
            draft_name: String::new(),
            draft_email: String::new(),
            draft_iban: String::new(),
            draft_bic: String::new(),
            line_desc: String::new(),
            line_qty: "1".into(),
            line_price: String::new(),
            line_tax: "20".into(),
            seller_name: seller.name,
            seller_street: seller.street,
            seller_city: seller.city,
            seller_postcode: seller.postcode,
            seller_country: if seller.country.is_empty() {
                "AT".into()
            } else {
                seller.country
            },
            seller_email: seller.email,
            seller_vat: seller.vat_id.unwrap_or_default(),
            seller_phone: seller.phone.unwrap_or_default(),
            seller_iban: seller.iban.unwrap_or_default(),
            seller_scheme: seller.peppol_scheme.unwrap_or_default(),
            seller_peppol: seller.peppol_id.unwrap_or_default(),
            buyer_street: String::new(),
            buyer_city: String::new(),
            buyer_postcode: String::new(),
            buyer_country: "AT".into(),
            buyer_ref: String::new(),
            buyer_scheme: String::new(),
            buyer_peppol: String::new(),
            sepa_name: "Northwind Traders".into(),
            sepa_iban: "AT611904300234573201".into(),
            sepa_bic: "BKAUATWW".into(),
            sepa_id: "AT99ZZZ00000000001".into(),
            sub_id: String::new(),
            sub_customer: String::new(),
            sub_plan: String::new(),
            sub_months: "1".into(),
            sub_price: String::new(),
            hold_actor: String::new(),
            hold_reason: String::new(),
            holding: false,
            filter_status: None,
            show_create: false,
            show_kanban: false,
            export_dir,
            det_supply: String::new(),
            det_from: String::new(),
            det_to: String::new(),
            det_consumer: false,
            det_gross: false,
            det_note: None,
            det_uid: String::new(),
            cancel_reason: String::new(),
            cancel_actor: String::new(),
            canceling: false,
            company,
        };
        app.refresh();
        app
    }

    fn paint_menu(&mut self, ui: &mut egui::Ui) {
        let docs = bookend::repo_docs(env!("CARGO_MANIFEST_DIR"));
        let spec = Spec {
            name: "BillCraft",
            version: env!("CARGO_PKG_VERSION"),
            description: "Invoices, ebInterface, pain.008, and XRechnung.",
            repository: "https://github.com/sandraschi/billcraft",
            docs: &docs,
            dark: self.dark,
            zoom: self.zoom,
            lang_de: self.lang_de,
            file: vec![
                Item::action(
                    bookend::t(self.lang_de, "Northwind-Demo laden", "Load Northwind demo"),
                    "app.demo",
                ),
                Item::action(
                    bookend::t(self.lang_de, "Eingang abholen", "Drain inbox"),
                    "app.drain",
                ),
                Item::action(
                    bookend::t(self.lang_de, "Aktualisieren", "Refresh"),
                    "app.refresh",
                ),
            ],
            view: Vec::new(),
            middle: Vec::new(),
        };
        let change = self.bar.show(ui, &spec);
        if let Some(dark) = change.dark {
            self.dark = dark;
        }
        if let Some(zoom) = change.zoom {
            self.zoom = zoom;
        }
        if let Some(lang_de) = change.lang_de {
            self.lang_de = lang_de;
            craft_biz_ui::catalog::set_german(lang_de);
        }
        match change.action.as_deref() {
            Some("app.refresh") => {
                self.refresh();
                self.notice = tr("Refreshed.").into();
            }
            Some("app.demo") => self.load_demo(),
            Some("app.drain") => self.drain_inbox(),
            _ => {}
        }
    }

    fn refresh(&mut self) {
        let store = self.service.store();
        self.invoices = store.list_invoices(self.filter_status).unwrap_or_default();
        self.subs = store.list_subscriptions().unwrap_or_default();
        self.stats = store.stats().unwrap_or_else(|_| empty_stats());
        if self.selected_invoice.is_none() {
            if let Some(first) = self.invoices.first() {
                self.selected_invoice = Some(first.id.clone());
            }
        }
        if let Some(id) = &self.selected_invoice {
            self.items = store.get_items(id).unwrap_or_default();
        } else {
            self.items.clear();
        }
    }

    fn load_seller(&mut self) {
        if let Ok(Some(p)) = self.service.store().get_xrechnung_party("seller") {
            self.seller_name = p.name;
            self.seller_street = p.street;
            self.seller_city = p.city;
            self.seller_postcode = p.postcode;
            self.seller_country = p.country;
            self.seller_email = p.email;
            self.seller_vat = p.vat_id.unwrap_or_default();
            self.seller_phone = p.phone.unwrap_or_default();
            self.seller_iban = p.iban.unwrap_or_default();
            self.seller_scheme = p.peppol_scheme.unwrap_or_default();
            self.seller_peppol = p.peppol_id.unwrap_or_default();
        }
        self.company = self.service.store().company_profile().unwrap_or_default();
    }

    fn select(&mut self, id: String) {
        match self.service.store().get_xrechnung_party(&id) {
            Ok(Some(p)) => {
                self.buyer_street = p.street;
                self.buyer_city = p.city;
                self.buyer_postcode = p.postcode;
                self.buyer_country = p.country;
                self.buyer_ref = p.buyer_reference.unwrap_or_default();
                self.buyer_scheme = p.peppol_scheme.unwrap_or_default();
                self.buyer_peppol = p.peppol_id.unwrap_or_default();
            }
            _ => {
                self.buyer_street.clear();
                self.buyer_city.clear();
                self.buyer_postcode.clear();
                self.buyer_country = "AT".into();
                self.buyer_ref.clear();
                self.buyer_scheme.clear();
                self.buyer_peppol.clear();
            }
        }
        if let Ok(inv) = self.service.store().get_invoice(&id) {
            let day = |d: Option<NaiveDate>| d.map(|d| d.to_string()).unwrap_or_default();
            self.det_supply = day(inv.supply_date);
            self.det_from = day(inv.service_from);
            self.det_to = day(inv.service_to);
            self.det_consumer = inv.customer_kind == "consumer";
            self.det_gross = inv.prices_gross;
            self.det_note = inv.tax_note.as_deref().and_then(|n| TaxNote::parse(n).ok());
            self.det_uid = inv.customer_uid.unwrap_or_default();
        }
        self.canceling = false;
        self.selected_invoice = Some(id);
        self.preview = None;
        self.preview_title.clear();
        self.refresh();
    }

    fn load_demo(&mut self) {
        match self.service.store().seed_northwind_demo() {
            Ok(n) => {
                self.notice = trf(
                    "Loaded {n} Northwind Traders demo invoices. Each note says DEMO.",
                    &[("n", &n)],
                );
                self.load_seller();
                let first = self
                    .service
                    .store()
                    .list_invoices(None)
                    .ok()
                    .and_then(|mut v| {
                        v.sort_by(|a, b| a.id.cmp(&b.id));
                        v.into_iter().next()
                    });
                if let Some(inv) = first {
                    self.select(inv.id);
                } else {
                    self.refresh();
                }
            }
            Err(e) => self.notice = e.to_string(),
        }
    }

    fn drain_inbox(&mut self) {
        match self.service.drain_inbox() {
            Ok(s) => {
                self.notice = trf(
                    "Inbox: {events} events, {drafts} draft invoices.",
                    &[
                        ("events", &s.processed),
                        ("drafts", &s.created_invoices.len()),
                    ],
                );
                self.refresh();
            }
            Err(e) => self.notice = e.to_string(),
        }
    }

    fn create_invoice(&mut self) {
        let mut id = self.draft_number.trim().to_string();
        let name = self.draft_name.trim().to_string();
        let email = self.draft_email.trim().to_string();
        if name.is_empty() || email.is_empty() {
            self.notice = tr("Customer name and email are required.").into();
            return;
        }
        if id.is_empty() {
            id = format!("DRAFT-{}", Local::now().format("%Y%m%d-%H%M%S"));
        }
        let today = Local::now().date_naive();
        let due = today.checked_add_days(Days::new(14)).unwrap_or(today);
        let iban = self.draft_iban.clone();
        let bic = self.draft_bic.clone();
        match self.service.store().create_invoice(
            &id,
            &customer_code(&name),
            &name,
            &email,
            None,
            blank(&iban),
            blank(&bic),
            today,
            due,
            None,
        ) {
            Ok(_) => {
                self.notice = trf(
                    "Draft {id} created. Add lines on the right; the number comes when you issue it.",
                    &[("id", &id)],
                );
                self.draft_number.clear();
                self.draft_name.clear();
                self.draft_email.clear();
                self.draft_iban.clear();
                self.draft_bic.clear();
                self.select(id);
            }
            Err(e) => self.notice = e.to_string(),
        }
    }

    fn add_line(&mut self) {
        let Some(id) = self.selected_invoice.clone() else {
            self.notice = tr("Create or select an invoice first.").into();
            return;
        };
        let desc = self.line_desc.trim().to_string();
        if desc.is_empty() {
            self.notice = tr("A line needs a description.").into();
            return;
        }
        let qty = match parse_qty(&self.line_qty) {
            Ok(q) => q,
            Err(e) => {
                self.notice = e;
                return;
            }
        };
        let cents = match Money::parse_de(&self.line_price) {
            Ok(m) if m.cents() >= 0 => m.cents(),
            Ok(_) => {
                self.notice = tr("Unit price must be zero or more. Use 150,00.").into();
                return;
            }
            Err(e) => {
                self.notice = trf("Unit price: {error}. Use 150,00.", &[("error", &e)]);
                return;
            }
        };
        let tax = match percent_to_rate(&self.line_tax) {
            Ok(r) => r,
            Err(e) => {
                self.notice = e;
                return;
            }
        };
        match self.service.store().add_item(&id, &desc, qty, cents, tax) {
            Ok(_) => {
                self.notice = trf("Line added to {id}.", &[("id", &id)]);
                self.line_desc.clear();
                self.refresh();
            }
            Err(e) => self.notice = e.to_string(),
        }
    }

    fn create_subscription(&mut self) {
        let id = self.sub_id.trim().to_string();
        let customer = self.sub_customer.trim().to_string();
        let plan = self.sub_plan.trim().to_string();
        if id.is_empty() || customer.is_empty() || plan.is_empty() {
            self.notice = tr("Subscription id, customer id, and plan are required.").into();
            return;
        }
        let months: i32 = match self.sub_months.trim().parse() {
            Ok(m) if m > 0 => m,
            _ => {
                self.notice = tr("Interval months must be a positive whole number.").into();
                return;
            }
        };
        let cents = match Money::parse_de(&self.sub_price) {
            Ok(m) if m.cents() > 0 => m.cents(),
            _ => {
                self.notice =
                    tr("Subscription amount must be a positive amount such as 49,00.").into();
                return;
            }
        };
        let today = Local::now().date_naive();
        match self
            .service
            .store()
            .create_subscription(&id, &customer, &plan, months, cents, today)
        {
            Ok(_) => {
                self.notice = trf("Subscription {id} created.", &[("id", &id)]);
                self.sub_id.clear();
                self.sub_plan.clear();
                self.refresh();
            }
            Err(e) => self.notice = e.to_string(),
        }
    }

    fn show_export(&mut self, title: &str, result: Result<String, BillStoreError>) {
        match result {
            Ok(xml) => {
                self.preview_title = title.to_string();
                self.preview = Some(xml);
                self.notice = trf(
                    "{title} is in the panel below. Nothing was sent.",
                    &[("title", &title)],
                );
            }
            Err(e) => {
                self.preview = None;
                self.notice = e.to_string();
            }
        }
    }

    fn save_seller(&mut self) -> Result<(), String> {
        if self.seller_name.trim().is_empty() {
            return Err(tr("Your company name is required for XRechnung.").into());
        }
        let party = XrParty {
            name: self.seller_name.trim().to_string(),
            street: self.seller_street.trim().to_string(),
            city: self.seller_city.trim().to_string(),
            postcode: self.seller_postcode.trim().to_string(),
            country: self.seller_country.trim().to_string(),
            email: self.seller_email.trim().to_string(),
            vat_id: owned_blank(&self.seller_vat),
            phone: owned_blank(&self.seller_phone),
            iban: owned_blank(&self.seller_iban),
            buyer_reference: None,
            peppol_scheme: owned_blank(&self.seller_scheme),
            peppol_id: owned_blank(&self.seller_peppol),
        };
        self.service
            .store()
            .save_xrechnung_party("seller", &party)
            .map_err(|e| e.to_string())
    }

    fn save_buyer(&mut self, id: &str) -> Result<(), String> {
        let inv = self
            .service
            .store()
            .get_invoice(id)
            .map_err(|e| e.to_string())?;
        if self.buyer_street.trim().is_empty() || self.buyer_ref.trim().is_empty() {
            return Err(tr("XRechnung needs the buyer street and a buyer reference.").into());
        }
        let party = XrParty {
            name: inv.customer_name,
            street: self.buyer_street.trim().to_string(),
            city: self.buyer_city.trim().to_string(),
            postcode: self.buyer_postcode.trim().to_string(),
            country: self.buyer_country.trim().to_string(),
            email: inv.customer_email,
            vat_id: inv.customer_uid,
            phone: None,
            iban: inv.customer_iban,
            buyer_reference: Some(self.buyer_ref.trim().to_string()),
            peppol_scheme: owned_blank(&self.buyer_scheme),
            peppol_id: owned_blank(&self.buyer_peppol),
        };
        self.service
            .store()
            .save_xrechnung_party(id, &party)
            .map_err(|e| e.to_string())
    }

    fn send_peppol(&mut self) {
        let Some(id) = self.selected_invoice.clone() else {
            self.notice = tr("Select an invoice first.").into();
            return;
        };
        if let Err(e) = self.save_seller() {
            self.notice = e;
            return;
        }
        if let Err(e) = self.save_buyer(&id) {
            self.notice = e;
            return;
        }
        match self.service.peppol_send(&id) {
            Ok(out) => {
                self.preview_title = format!("Peppol {}", out.status);
                self.preview = Some(out.package);
                self.notice = format!("{} {}. {}", out.status, out.message_id, out.detail);
            }
            Err(e) => {
                self.preview = None;
                self.notice = e.to_string();
            }
        }
    }

    fn export_xrechnung(&mut self) {
        let Some(id) = self.selected_invoice.clone() else {
            self.notice = tr("Select an invoice first.").into();
            return;
        };
        if let Err(e) = self.save_seller() {
            self.notice = e;
            return;
        }
        if let Err(e) = self.save_buyer(&id) {
            self.notice = e;
            return;
        }
        let xml = self.service.store().export_xrechnung(&id);
        self.show_export("XRechnung", xml);
    }

    fn export_ebinterface(&mut self) {
        let Some(id) = self.selected_invoice.clone() else {
            self.notice = tr("Select an invoice first.").into();
            return;
        };
        let xml = self.service.store().export_ebinterface(&id);
        self.show_export("ebInterface", xml);
    }

    fn export_sepa(&mut self) {
        let Some(id) = self.selected_invoice.clone() else {
            self.notice = tr("Select an invoice first.").into();
            return;
        };
        let name = self.sepa_name.clone();
        let iban = self.sepa_iban.clone();
        let bic = self.sepa_bic.clone();
        let creditor = self.sepa_id.clone();
        let xml =
            self.service
                .store()
                .export_sepa_direct_debit(&[id], &name, &iban, &bic, &creditor);
        self.show_export("SEPA direct debit", xml);
    }

    fn paint_create(&mut self, ui: &mut egui::Ui) {
        ui.heading(bookend::t(self.lang_de, "Neue Rechnung", "New invoice"));
        ui.horizontal_wrapped(|ui| {
            labeled(
                ui,
                tr("Reference (optional)"),
                &mut self.draft_number,
                100.0,
            );
            labeled(ui, tr("Customer"), &mut self.draft_name, 140.0);
            labeled(ui, tr("Email"), &mut self.draft_email, 160.0);
        });
        ui.horizontal_wrapped(|ui| {
            labeled(ui, "IBAN", &mut self.draft_iban, 190.0);
            labeled(ui, "BIC", &mut self.draft_bic, 100.0);
            if ui.button(tr("Create invoice")).clicked() {
                self.create_invoice();
            }
            if ui.button(tr("Load Northwind demo")).clicked() {
                self.load_demo();
            }
        });
    }

    fn paint_list(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.heading(bookend::t(self.lang_de, "Rechnungen", "Invoices"));
            ui.separator();
            let mut fbtn = |ui: &mut egui::Ui, st: Option<InvoiceStatus>, lbl: &str| {
                if ui.selectable_label(self.filter_status == st, lbl).clicked() {
                    self.filter_status = st;
                    self.refresh();
                }
            };
            fbtn(ui, None, tr("All"));
            fbtn(ui, Some(InvoiceStatus::Draft), tr("Draft"));
            fbtn(ui, Some(InvoiceStatus::Issued), tr("Issued"));
            fbtn(ui, Some(InvoiceStatus::Paid), tr("Paid"));
            fbtn(ui, Some(InvoiceStatus::Overdue), tr("Overdue"));
        });
        if self.invoices.is_empty() {
            widgets::empty_state(
                ui,
                tr("No Invoices Found"),
                tr("Create a new invoice or click 'Load Northwind demo' to populate sample Austrian & EU invoices."),
            );
            return;
        }
        egui::ScrollArea::both()
            .id_salt("bill_inv_scroll")
            .max_height(260.0)
            .show(ui, |ui| {
                egui::Grid::new("invoice_grid")
                    .striped(true)
                    .min_col_width(68.0)
                    .show(ui, |ui| {
                        ui.label(RichText::new(tr("Number")).strong());
                        ui.label(RichText::new(tr("Customer")).strong());
                        ui.label(RichText::new(tr("Status")).strong());
                        ui.label(RichText::new(tr("Due")).strong());
                        ui.label(RichText::new(tr("Gross")).strong());
                        ui.label("");
                        ui.end_row();
                        let mut select_inv = None;
                        for inv in &self.invoices {
                            let is_sel = self.selected_invoice.as_deref() == Some(inv.id.as_str());
                            let label = match &inv.number {
                                Some(n) => n.clone(),
                                None => trf("draft {id}", &[("id", &inv.id)]),
                            };
                            if ui.selectable_label(is_sel, label).clicked() {
                                select_inv = Some(inv.id.clone());
                            }
                            ui.label(&inv.customer_name);
                            let (tone, st_txt) = match inv.status {
                                _ if inv.is_storno() => (Tone::Info, tr("storno")),
                                InvoiceStatus::Paid => (Tone::Ok, tr("paid")),
                                InvoiceStatus::Issued => (Tone::Info, tr("issued")),
                                InvoiceStatus::Overdue => (Tone::Danger, tr("overdue")),
                                InvoiceStatus::Draft => (Tone::Warn, tr("draft")),
                                InvoiceStatus::Canceled => (Tone::Danger, tr("canceled")),
                            };
                            if inv.legal_hold {
                                widgets::pill(
                                    ui,
                                    &trf("{status} [hold]", &[("status", &st_txt)]),
                                    Tone::Danger,
                                );
                            } else {
                                widgets::pill(ui, st_txt, tone);
                            }
                            ui.label(inv.due_date.to_string());
                            ui.label(Money::from_cents(inv.gross_cents).format_eur());
                            if ui.button(tr("Open")).clicked() {
                                select_inv = Some(inv.id.clone());
                            }
                            ui.end_row();
                        }
                        if let Some(id) = select_inv {
                            self.select(id);
                        }
                    });
            });
    }

    fn paint_kanban(&mut self, ui: &mut egui::Ui) {
        ui.heading(bookend::t(
            self.lang_de,
            "Rechnungs-Pipeline",
            "Invoice Pipeline",
        ));
        if self.invoices.is_empty() {
            widgets::empty_state(
                ui,
                tr("No Invoices Found"),
                tr("Create an invoice or load the Northwind demo to use the board."),
            );
            return;
        }
        let columns = vec![
            Column::new("draft", tr("Draft"), Tone::Warn),
            Column::new("issued", tr("Issued"), Tone::Info),
            Column::new("paid", tr("Paid"), Tone::Ok),
            Column::new("overdue", tr("Overdue"), Tone::Danger),
        ];
        let cards: Vec<Card> = self
            .invoices
            .iter()
            .filter(|inv| inv.status != InvoiceStatus::Canceled && !inv.is_storno())
            .map(|inv| {
                let (col, accent) = match inv.status {
                    InvoiceStatus::Draft => ("draft", Tone::Warn),
                    InvoiceStatus::Issued => ("issued", Tone::Info),
                    InvoiceStatus::Paid => ("paid", Tone::Ok),
                    InvoiceStatus::Overdue => ("overdue", Tone::Danger),
                    InvoiceStatus::Canceled => ("draft", Tone::Danger),
                };
                Card {
                    id: inv.id.clone(),
                    column: col.into(),
                    lane: String::new(),
                    key: inv.display_number().to_string(),
                    title: inv.customer_name.clone(),
                    tags: Vec::new(),
                    accent,
                    badge: Some((Money::from_cents(inv.gross_cents).format_eur(), accent)),
                    assignee: None,
                    meta: vec![trf("Due {date}", &[("date", &inv.due_date)])],
                    blocked: inv.legal_hold.then(|| tr("Legal hold active").into()),
                    done: inv.status == InvoiceStatus::Paid,
                }
            })
            .collect();
        let events = Board::new("billcraft_pipeline", &columns, &cards)
            .add_buttons(false)
            .selected(self.selected_invoice.as_deref())
            .show(ui);
        for ev in events {
            match ev {
                kanban::Event::Select(id) | kanban::Event::Open(id) => self.select(id),
                kanban::Event::Moved { card, to, from, .. } if to != from => {
                    let res = match to.as_str() {
                        "issued" => self.service.issue_invoice(&card).map(|_| ()),
                        "paid" => self.service.mark_paid(&card).map(|_| ()),
                        "overdue" => self.service.flag_overdue(&card).map(|_| ()),
                        _ => Ok(()),
                    };
                    self.notice = match res {
                        Ok(()) => trf(
                            "{card} moved to {to}.",
                            &[("card", &card), ("to", &tr_status(&to))],
                        ),
                        Err(e) => e.to_string(),
                    };
                    self.refresh();
                }
                _ => {}
            }
        }
    }

    fn paint_detail(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.selected_invoice.clone() else {
            ui.heading(bookend::t(self.lang_de, "Rechnung", "Invoice"));
            ui.label(tr(
                "Create an invoice on the left. Its lines and exports show up here.",
            ));
            return;
        };
        let Ok(inv) = self.service.store().get_invoice(&id) else {
            ui.label(tr("That invoice is no longer in the file."));
            return;
        };
        let draft = inv.status == InvoiceStatus::Draft;
        let heading = match (&inv.number, inv.is_storno()) {
            (Some(n), true) => trf("Storno {number}", &[("number", n)]),
            (Some(n), false) => trf("Invoice {number}", &[("number", n)]),
            (None, _) => trf("Draft {id}", &[("id", &id)]),
        };
        ui.heading(heading);
        if let Some(orig) = &inv.cancels {
            ui.label(trf("Cancels invoice {id}.", &[("id", orig)]));
        }
        if let Some(st) = &inv.canceled_by {
            ui.label(trf("Canceled by Storno {id}.", &[("id", st)]));
        }
        ui.label(format!("{} <{}>", inv.customer_name, inv.customer_email));
        ui.label(trf(
            "{status}  due {date}  {amount}",
            &[
                ("status", &tr_status(inv.status.as_str())),
                ("date", &inv.due_date),
                ("amount", &Money::from_cents(inv.gross_cents).format_eur()),
            ],
        ));
        ui.label(trf(
            "Net {net}   USt {tax}",
            &[
                ("net", &Money::from_cents(inv.net_cents).format_eur()),
                ("tax", &Money::from_cents(inv.tax_cents).format_eur()),
            ],
        ));
        if let Some(note) = &inv.notes {
            ui.label(note);
        }
        match inv.retention_until {
            Some(until) => {
                ui.label(format!(
                    "{} {until}",
                    bookend::t(self.lang_de, "Aufbewahrung bis", "Retained until")
                ));
            }
            None => {
                ui.label(bookend::t(
                    self.lang_de,
                    "Entwurf, noch kein Beleg",
                    "Draft, not yet a record",
                ));
            }
        }
        if inv.legal_hold {
            ui.label(bookend::t(
                self.lang_de,
                "Löschsperre aktiv",
                "Legal hold active",
            ));
        }
        if ui
            .button(if inv.legal_hold {
                bookend::t(self.lang_de, "Freigeben...", "Release...")
            } else {
                bookend::t(self.lang_de, "Sperren...", "Hold...")
            })
            .clicked()
        {
            self.holding = !self.holding;
        }
        if self.holding {
            ui.horizontal(|ui| {
                labeled(ui, tr("Actor"), &mut self.hold_actor, 120.0);
                labeled(ui, tr("Reason"), &mut self.hold_reason, 160.0);
                let ready =
                    !self.hold_actor.trim().is_empty() && !self.hold_reason.trim().is_empty();
                if ui
                    .add_enabled(
                        ready,
                        egui::Button::new(if inv.legal_hold {
                            bookend::t(self.lang_de, "Freigeben", "Release")
                        } else {
                            bookend::t(self.lang_de, "Sperren", "Hold")
                        }),
                    )
                    .clicked()
                {
                    let result = if inv.legal_hold {
                        self.service.release_legal_hold(
                            &id,
                            self.hold_actor.trim(),
                            self.hold_reason.trim(),
                        )
                    } else {
                        self.service.set_legal_hold(
                            &id,
                            self.hold_actor.trim(),
                            self.hold_reason.trim(),
                        )
                    };
                    self.notice = match result {
                        Ok(_) => trf("{id} updated.", &[("id", &id)]),
                        Err(e) => e.to_string(),
                    };
                    self.holding = false;
                    self.refresh();
                }
            });
        }
        ui.separator();
        ui.label(RichText::new(tr("Lines")).strong());
        if self.items.is_empty() {
            ui.label(tr("No lines yet."));
        }
        let mut remove = None;
        for item in &self.items {
            ui.horizontal(|ui| {
                ui.label(format!(
                    "{}. {}   {} x {}   {} %   {}",
                    item.position,
                    item.description,
                    trim_qty(item.quantity),
                    Money::from_cents(item.unit_price_cents).format_eur(),
                    (item.tax_rate * 100.0).round(),
                    Money::from_cents(item.total_cents).format_eur()
                ));
                if draft && ui.small_button(tr("Remove")).clicked() {
                    remove = Some(item.id.clone());
                }
            });
        }
        if let Some(item_id) = remove {
            self.notice = match self.service.store().delete_item(&id, &item_id) {
                Ok(()) => tr("Line removed.").into(),
                Err(e) => e.to_string(),
            };
            self.refresh();
        }
        if draft {
            ui.horizontal_wrapped(|ui| {
                labeled(ui, tr("Description"), &mut self.line_desc, 120.0);
                labeled(ui, tr("Qty"), &mut self.line_qty, 40.0);
                labeled(ui, tr("Price"), &mut self.line_price, 68.0);
                labeled(ui, tr("USt %"), &mut self.line_tax, 36.0);
                if ui.button(tr("Add line")).clicked() {
                    self.add_line();
                }
            });
            ui.label(tr("Price is Austrian: 150,00 or 1.250,50."));
            self.paint_draft_details(ui, &id);
        } else {
            ui.label(
                RichText::new(tr(
                    "Issued invoices are locked. To correct one, cancel it with a Storno and issue a new invoice.",
                ))
                .italics(),
            );
        }
        ui.horizontal_wrapped(|ui| {
            if draft {
                if ui.button(tr("Issue")).clicked() {
                    self.notice = match self.service.issue_invoice(&id) {
                        Ok(inv) => trf(
                            "{id} issued as {number}. It is locked now.",
                            &[("id", &id), ("number", &inv.display_number())],
                        ),
                        Err(e) => e.to_string(),
                    };
                    self.select(id.clone());
                }
                if ui.button(tr("Delete draft")).clicked() {
                    self.notice = match self.service.store().delete_draft(&id) {
                        Ok(()) => trf("Draft {id} deleted.", &[("id", &id)]),
                        Err(e) => e.to_string(),
                    };
                    self.selected_invoice = None;
                    self.refresh();
                }
            }
            let open = matches!(
                inv.status,
                InvoiceStatus::Issued | InvoiceStatus::Paid | InvoiceStatus::Overdue
            ) && !inv.is_storno();
            if open && inv.status != InvoiceStatus::Paid && ui.button(tr("Mark paid")).clicked() {
                self.notice = match self.service.mark_paid(&id) {
                    Ok(_) => trf("{id} marked paid.", &[("id", &inv.display_number())]),
                    Err(e) => e.to_string(),
                };
                self.refresh();
            }
            if open
                && inv.status == InvoiceStatus::Issued
                && ui.button(tr("Flag overdue")).clicked()
            {
                self.notice = match self.service.flag_overdue(&id) {
                    Ok(_) => trf("{id} flagged overdue.", &[("id", &inv.display_number())]),
                    Err(e) => e.to_string(),
                };
                self.refresh();
            }
            if open && ui.button(tr("Cancel with Storno...")).clicked() {
                self.canceling = !self.canceling;
            }
            if inv.status == InvoiceStatus::Canceled
                && !inv.is_storno()
                && ui.button(tr("Copy as new draft")).clicked()
            {
                let new_id = format!("DRAFT-{}", Local::now().format("%Y%m%d-%H%M%S"));
                self.notice = match self.service.store().copy_as_draft(&id, &new_id) {
                    Ok(_) => {
                        self.select(new_id.clone());
                        trf(
                            "Draft {id} created from the canceled invoice.",
                            &[("id", &new_id)],
                        )
                    }
                    Err(e) => e.to_string(),
                };
            }
            if ui.button(tr("Print (HTML)")).clicked() {
                self.print_html(&inv);
            }
        });
        if self.canceling {
            ui.horizontal_wrapped(|ui| {
                labeled(ui, tr("Reason"), &mut self.cancel_reason, 160.0);
                labeled(ui, tr("Actor"), &mut self.cancel_actor, 100.0);
                let ready =
                    !self.cancel_reason.trim().is_empty() && !self.cancel_actor.trim().is_empty();
                if ui
                    .add_enabled(ready, egui::Button::new(tr("Issue Storno")))
                    .clicked()
                {
                    self.notice = match self.service.cancel_invoice(
                        &id,
                        self.cancel_reason.trim(),
                        self.cancel_actor.trim(),
                    ) {
                        Ok(st) => {
                            self.cancel_reason.clear();
                            trf(
                                "Storno {number} issued; {id} is canceled.",
                                &[
                                    ("number", &st.display_number()),
                                    ("id", &inv.display_number()),
                                ],
                            )
                        }
                        Err(e) => e.to_string(),
                    };
                    self.canceling = false;
                    self.select(id.clone());
                }
            });
        }
        ui.separator();
        ui.label(RichText::new(tr("Buyer address for XRechnung")).strong());
        ui.horizontal_wrapped(|ui| {
            labeled(ui, tr("Street"), &mut self.buyer_street, 130.0);
            labeled(ui, tr("City"), &mut self.buyer_city, 90.0);
        });
        ui.horizontal_wrapped(|ui| {
            labeled(ui, tr("Postcode"), &mut self.buyer_postcode, 64.0);
            labeled(ui, tr("Country"), &mut self.buyer_country, 38.0);
            labeled(ui, tr("Buyer ref"), &mut self.buyer_ref, 110.0);
        });
        ui.horizontal_wrapped(|ui| {
            labeled(ui, tr("Scheme"), &mut self.buyer_scheme, 48.0);
            labeled(ui, tr("Peppol id"), &mut self.buyer_peppol, 140.0);
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("ebInterface").clicked() {
                self.export_ebinterface();
            }
            if ui.button("XRechnung").clicked() {
                self.export_xrechnung();
            }
            if ui.button(tr("SEPA debit")).clicked() {
                self.export_sepa();
            }
            if ui.button(tr("Send on Peppol")).clicked() {
                self.send_peppol();
            }
        });
        ui.horizontal_wrapped(|ui| {
            labeled(ui, tr("Creditor"), &mut self.sepa_name, 110.0);
            labeled(ui, "IBAN", &mut self.sepa_iban, 150.0);
        });
        ui.horizontal_wrapped(|ui| {
            labeled(ui, "BIC", &mut self.sepa_bic, 85.0);
            labeled(ui, tr("Creditor id"), &mut self.sepa_id, 140.0);
        });
    }

    /// Supply date or period, customer kind, tax note, UID, gross prices,
    /// address, and what is still missing before the draft can be issued.
    fn paint_draft_details(&mut self, ui: &mut egui::Ui, id: &str) {
        ui.add_space(4.0);
        ui.label(RichText::new(tr("Invoice details (§ 11 UStG)")).strong());
        ui.horizontal_wrapped(|ui| {
            labeled(ui, tr("Supply date"), &mut self.det_supply, 86.0);
            labeled(ui, tr("or period from"), &mut self.det_from, 86.0);
            labeled(ui, tr("to"), &mut self.det_to, 86.0);
        });
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.det_consumer, tr("Consumer (no business)"));
            ui.checkbox(&mut self.det_gross, tr("Prices include USt"));
            labeled(ui, tr("Customer UID"), &mut self.det_uid, 110.0);
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("No-VAT reason"));
            let current = self
                .det_note
                .map(tax_note_label)
                .unwrap_or(tr("none (VAT charged)"));
            egui::ComboBox::from_id_salt("bill_tax_note")
                .selected_text(current)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.det_note, None, tr("none (VAT charged)"));
                    for n in TaxNote::ALL {
                        ui.selectable_value(&mut self.det_note, Some(n), tax_note_label(n));
                    }
                });
            if ui.button(tr("Save details")).clicked() {
                self.save_details(id);
            }
        });
        ui.label(tr(
            "Dates as 2026-12-14. The supply date may equal the invoice date.",
        ));
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Customer address"));
            labeled(ui, tr("Street"), &mut self.buyer_street, 120.0);
            labeled(ui, tr("Postcode"), &mut self.buyer_postcode, 54.0);
            labeled(ui, tr("City"), &mut self.buyer_city, 90.0);
            labeled(ui, tr("Country"), &mut self.buyer_country, 30.0);
            if ui.button(tr("Save address")).clicked() {
                self.notice = match self.service.store().set_customer_address(
                    id,
                    &self.buyer_street,
                    &self.buyer_postcode,
                    &self.buyer_city,
                    &self.buyer_country,
                ) {
                    Ok(()) => tr("Address saved.").into(),
                    Err(e) => e.to_string(),
                };
            }
        });
        match self.service.store().issue_problems(id) {
            Ok(problems) if problems.is_empty() => {
                widgets::pill(ui, tr("Ready to issue."), Tone::Ok);
            }
            Ok(problems) => {
                ui.label(RichText::new(tr("Before you can issue:")).strong());
                for p in problems {
                    ui.label(format!("- {p}"));
                }
            }
            Err(e) => {
                ui.label(e.to_string());
            }
        }
        if let Ok(warnings) = self.service.store().issue_warnings(id) {
            if !warnings.is_empty() {
                widgets::pill(ui, tr("Check before issuing"), Tone::Warn);
                ui.label(RichText::new(tr("These do not block issuing:")).strong());
                for w in warnings {
                    ui.label(format!("! {w}"));
                }
            }
        }
    }

    fn save_details(&mut self, id: &str) {
        let date = |raw: &str| -> Result<Option<NaiveDate>, String> {
            let raw = raw.trim();
            if raw.is_empty() {
                return Ok(None);
            }
            NaiveDate::parse_from_str(raw, "%Y-%m-%d")
                .map(Some)
                .map_err(|_| trf("{date} is not a date like 2026-12-14.", &[("date", &raw)]))
        };
        let parsed = (|| -> Result<DraftDetails, String> {
            Ok(DraftDetails {
                supply_date: date(&self.det_supply)?,
                service_from: date(&self.det_from)?,
                service_to: date(&self.det_to)?,
                customer_kind: Some(
                    if self.det_consumer {
                        "consumer"
                    } else {
                        "business"
                    }
                    .into(),
                ),
                tax_note: Some(self.det_note),
                customer_uid: Some(owned_blank(&self.det_uid)),
                prices_gross: Some(self.det_gross),
            })
        })();
        self.notice = match parsed {
            Ok(d) => match self.service.store().set_draft_details(id, &d) {
                Ok(_) => tr("Details saved.").into(),
                Err(e) => e.to_string(),
            },
            Err(e) => e,
        };
        self.refresh();
    }

    /// Write the printable invoice next to the database and say where.
    fn print_html(&mut self, inv: &Invoice) {
        let html = match self.service.store().export_html(&inv.id) {
            Ok(h) => h,
            Err(e) => {
                self.notice = e.to_string();
                return;
            }
        };
        let name: String = inv
            .display_number()
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let path = self.export_dir.join(format!("{name}.html"));
        let written =
            std::fs::create_dir_all(&self.export_dir).and_then(|()| std::fs::write(&path, html));
        self.notice = match written {
            Ok(()) => trf(
                "Saved {path}. Open it in a browser and print to PDF.",
                &[("path", &path.display())],
            ),
            Err(e) => e.to_string(),
        };
    }

    fn paint_company(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new(tr("Your company (saved for XRechnung)"))
            .default_open(self.seller_name.is_empty())
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    labeled(ui, tr("Name"), &mut self.seller_name, 150.0);
                    labeled(ui, tr("Email"), &mut self.seller_email, 150.0);
                });
                ui.horizontal(|ui| {
                    labeled(ui, tr("Street"), &mut self.seller_street, 150.0);
                    labeled(ui, tr("City"), &mut self.seller_city, 100.0);
                });
                ui.horizontal(|ui| {
                    labeled(ui, tr("Postcode"), &mut self.seller_postcode, 70.0);
                    labeled(ui, tr("Country"), &mut self.seller_country, 40.0);
                });
                ui.horizontal(|ui| {
                    labeled(ui, tr("VAT id"), &mut self.seller_vat, 110.0);
                    labeled(ui, tr("Phone"), &mut self.seller_phone, 110.0);
                });
                labeled(ui, "IBAN", &mut self.seller_iban, 220.0);
                ui.horizontal(|ui| {
                    labeled(ui, tr("Scheme"), &mut self.seller_scheme, 50.0);
                    labeled(ui, tr("Peppol id"), &mut self.seller_peppol, 160.0);
                });
                ui.label(tr("Scheme is the ISO 6523 code, such as 9930. The id is the participant, not the email."));
                ui.horizontal(|ui| {
                    labeled(ui, tr("Legal form"), &mut self.company.legal_form, 80.0);
                    labeled(ui, tr("Seat"), &mut self.company.seat, 100.0);
                });
                ui.horizontal(|ui| {
                    labeled(ui, tr("FN"), &mut self.company.register_number, 100.0);
                    labeled(ui, tr("Court"), &mut self.company.register_court, 150.0);
                });
                ui.checkbox(
                    &mut self.company.kleinunternehmer,
                    tr("Kleinunternehmer (no USt on invoices)"),
                );
                if ui.button(tr("Save company")).clicked() {
                    let profile = self.company.clone();
                    self.notice = match self
                        .save_seller()
                        .and_then(|()| {
                            self.service
                                .store()
                                .set_company_profile(&profile)
                                .map_err(|e| e.to_string())
                        }) {
                        Ok(()) => tr("Company saved.").into(),
                        Err(e) => e,
                    };
                }
            });
    }

    fn paint_subscriptions(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new(tr("Subscriptions")).show(ui, |ui| {
            for s in &self.subs {
                ui.label(trf(
                    "{id}  {customer}  {plan}  every {months} mo  {amount}",
                    &[
                        ("id", &s.id),
                        ("customer", &s.customer_id),
                        ("plan", &s.plan_name),
                        ("months", &s.interval_months),
                        ("amount", &Money::from_cents(s.amount_cents).format_eur()),
                    ],
                ));
            }
            ui.horizontal(|ui| {
                labeled(ui, tr("Id"), &mut self.sub_id, 80.0);
                labeled(ui, tr("Customer"), &mut self.sub_customer, 80.0);
                labeled(ui, tr("Plan"), &mut self.sub_plan, 80.0);
            });
            ui.horizontal(|ui| {
                labeled(ui, tr("Months"), &mut self.sub_months, 40.0);
                labeled(ui, tr("Amount"), &mut self.sub_price, 70.0);
                if ui.button(tr("Create subscription")).clicked() {
                    self.create_subscription();
                }
            });
        });
    }
}

impl eframe::App for BillApp {
    /// This window has no central panel, so the clear colour is its background.
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        theme::apply(ui.ctx(), self.dark);
        self.paint_menu(ui);
        self.render_body(ui, true);
    }
}

impl BillApp {
    fn render_body(&mut self, ui: &mut egui::Ui, standalone: bool) {
        craft_biz_ui::catalog::set_german(self.lang_de);
        let accent = tokens(self.dark).accent;
        ui.horizontal(|ui| {
            ui.heading(RichText::new("BillCraft").strong().color(accent));
            ui.separator();
            ui.label(
                bookend::t(
                    self.lang_de,
                    "Rechnung anlegen, Zeilen hinzufügen, dann exportieren. Nichts geht an eine Bank oder an Peppol.",
                    "Create an invoice, add lines, then export. Nothing is sent to a bank or Peppol.",
                ),
            );
            if standalone {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = if self.dark {
                        bookend::t(self.lang_de, "Helles Thema", "Light theme")
                    } else {
                        bookend::t(self.lang_de, "Dunkles Thema", "Dark theme")
                    };
                    if ui.button(label).clicked() {
                        self.dark = !self.dark;
                        theme::apply(ui.ctx(), self.dark);
                    }
                });
            }
        });
        if !self.notice.is_empty() {
            ui.label(RichText::new(&self.notice).color(accent));
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            widgets::kpi(
                ui,
                bookend::t(self.lang_de, "Fakturiert", "Invoiced"),
                &Money::from_cents(self.stats.total_gross_cents).format_eur(),
                Some((
                    &trf("{n} invoices", &[("n", &self.stats.total_invoices)]),
                    Tone::Info,
                )),
            );
            widgets::kpi(
                ui,
                bookend::t(self.lang_de, "Bezahlt", "Paid"),
                &Money::from_cents(self.stats.paid_gross_cents).format_eur(),
                Some((tr("Settled"), Tone::Ok)),
            );
            widgets::kpi(
                ui,
                bookend::t(self.lang_de, "Überfällig", "Overdue"),
                &Money::from_cents(self.stats.overdue_gross_cents).format_eur(),
                Some((
                    if self.stats.overdue_gross_cents > 0 {
                        tr("Action needed")
                    } else {
                        tr("All clear")
                    },
                    if self.stats.overdue_gross_cents > 0 {
                        Tone::Danger
                    } else {
                        Tone::Ok
                    },
                )),
            );
            widgets::kpi(
                ui,
                "MRR",
                &Money::from_cents(self.stats.mrr_cents).format_eur(),
                Some((
                    &trf("{n} subscriptions", &[("n", &self.subs.len())]),
                    Tone::Info,
                )),
            );
        });
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if ui
                .selectable_label(
                    !self.show_kanban,
                    bookend::t(self.lang_de, "Liste", "Table"),
                )
                .clicked()
            {
                self.show_kanban = false;
            }
            if ui
                .selectable_label(
                    self.show_kanban,
                    bookend::t(self.lang_de, "Kanban-Board", "Pipeline Board"),
                )
                .clicked()
            {
                self.show_kanban = true;
            }
            ui.separator();
            if ui
                .selectable_label(
                    self.show_create,
                    bookend::t(self.lang_de, "+ Neue Rechnung", "+ New Invoice"),
                )
                .clicked()
            {
                self.show_create = !self.show_create;
            }
            if ui.button(tr("Load Northwind demo")).clicked() {
                self.load_demo();
            }
        });
        ui.separator();
        ui.columns(2, |cols| {
            cols[0].vertical(|ui| {
                if self.show_create || self.invoices.is_empty() {
                    widgets::card(ui, |ui| {
                        self.paint_create(ui);
                    });
                    ui.add_space(6.0);
                }
                if self.show_kanban {
                    widgets::card(ui, |ui| {
                        self.paint_kanban(ui);
                    });
                } else {
                    widgets::card(ui, |ui| {
                        self.paint_list(ui);
                    });
                }
                ui.add_space(6.0);
                self.paint_subscriptions(ui);
            });
            cols[1].vertical(|ui| {
                widgets::card(ui, |ui| {
                    self.paint_detail(ui);
                });
                ui.add_space(6.0);
                self.paint_company(ui);
                if let Some(xml) = &self.preview {
                    ui.add_space(6.0);
                    widgets::card(ui, |ui| {
                        ui.label(RichText::new(&self.preview_title).strong());
                        egui::ScrollArea::vertical()
                            .max_height(160.0)
                            .show(ui, |ui| {
                                ui.code(xml);
                            });
                    });
                }
            });
        });
    }
}

fn tax_note_label(n: TaxNote) -> &'static str {
    match n {
        TaxNote::Kleinunternehmer => tr("Kleinunternehmer"),
        TaxNote::ReverseCharge => tr("Reverse charge"),
        TaxNote::IntraEu => tr("Intra-EU supply"),
        TaxNote::Export => tr("Export"),
        TaxNote::Exempt => tr("Other exemption"),
    }
}

fn empty_party() -> XrParty {
    XrParty {
        name: String::new(),
        street: String::new(),
        city: String::new(),
        postcode: String::new(),
        country: "AT".into(),
        email: String::new(),
        vat_id: None,
        phone: None,
        iban: None,
        buyer_reference: None,
        peppol_scheme: None,
        peppol_id: None,
    }
}

fn empty_stats() -> BillStats {
    BillStats {
        total_invoices: 0,
        total_net_cents: 0,
        total_tax_cents: 0,
        total_gross_cents: 0,
        paid_gross_cents: 0,
        overdue_gross_cents: 0,
        mrr_cents: 0,
    }
}

fn labeled(ui: &mut egui::Ui, name: &str, value: &mut String, width: f32) {
    let lbl = ui.label(name);
    ui.add(egui::TextEdit::singleline(value).desired_width(width))
        .labelled_by(lbl.id);
}

fn blank(value: &str) -> Option<&str> {
    let t = value.trim();
    if t.is_empty() {
        None
    } else {
        Some(t)
    }
}

fn owned_blank(value: &str) -> Option<String> {
    blank(value).map(str::to_string)
}

fn customer_code(name: &str) -> String {
    let code: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(24)
        .collect();
    if code.is_empty() {
        "customer".into()
    } else {
        code
    }
}

fn parse_qty(raw: &str) -> Result<f64, String> {
    let q: f64 = raw
        .trim()
        .replace(',', ".")
        .parse()
        .map_err(|_| tr("quantity is not a number").to_string())?;
    if !q.is_finite() || q <= 0.0 {
        return Err(tr("quantity must be greater than zero").into());
    }
    Ok(q)
}

fn percent_to_rate(raw: &str) -> Result<f64, String> {
    let p: f64 = raw
        .trim()
        .replace(',', ".")
        .parse()
        .map_err(|_| tr("tax percent is not a number").to_string())?;
    if !(0.0..=100.0).contains(&p) {
        return Err(tr("tax percent must be between 0 and 100").into());
    }
    Ok(p / 100.0)
}

fn trim_qty(q: f64) -> String {
    if (q - q.round()).abs() < 1e-9 {
        format!("{}", q.round() as i64)
    } else {
        format!("{q}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Text that reads the same in German, so it needs no catalog entry.
    const SAME_IN_GERMAN: &[&str] = &["Status", "Name", "Id", "USt %"];

    #[test]
    fn german_catalog_is_clean_and_covers_every_looked_up_text() -> Result<(), String> {
        if !DE.problems().is_empty() {
            return Err(format!("de.tsv: {:?}", DE.problems()));
        }
        let code = include_str!("lib.rs");
        let code = code.split("#[cfg(test)]").next().unwrap_or(code);
        let mut missing = Vec::new();
        for call in ["tr(\"", "trf(\""] {
            for (i, _) in code.match_indices(call) {
                let rest = &code[i + call.len()..];
                let Some(end) = rest.find('"') else { continue };
                let en = rest[..end].replace("\\'", "'");
                if !DE.has(&en) && !SAME_IN_GERMAN.contains(&en.as_str()) {
                    missing.push(en);
                }
            }
        }
        if missing.is_empty() {
            Ok(())
        } else {
            Err(format!("no German for: {missing:?}"))
        }
    }

    #[test]
    fn tax_percent_and_customer_code() -> Result<(), String> {
        if (percent_to_rate("20")? - 0.2).abs() > 1e-9 {
            return Err("20 percent".into());
        }
        if percent_to_rate("101").is_ok() {
            return Err("101 should fail".into());
        }
        if (parse_qty("1,5")? - 1.5).abs() > 1e-9 {
            return Err("quantity".into());
        }
        if customer_code("ACME GmbH") != "ACMEGmbH" || customer_code("...") != "customer" {
            return Err("customer code".into());
        }
        Ok(())
    }
}
