# Changelog

All notable changes to `billcraft` will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## 0.3.1 - 2026-12-31

- Fixed: The programs start on a Windows without the Visual C++ runtime. Before, they needed `VCRUNTIME140.dll` and did not start on a fresh Windows.
- Fixed: No black console window beside the app.
- Shared window library updated to craft-biz v0.3.13: clickable groups in the side bar, warning and error text that is readable on every skin, and AI keys kept in the system credential store instead of a plain text file.
- Fixed: SEPA direct debit export (`pain.008`) is disabled. It built a bank file with an invented mandate id, the invoice date as the mandate signature date, a fixed sequence type, today as the collection date and `NOTPROVIDED` for a missing IBAN or BIC; uploading it would have been an unauthorised collection. `billcraft export-sepa` and `export_sepa_direct_debit` now fail with "SEPA direct debit is not available: BillCraft has no stored mandates (mandate id and signature date) yet" and write nothing; the button in the window is greyed out with the same text. It returns when mandates are stored.
- Fixed: the HTML invoice, the ebInterface export and the XRechnung export refuse a seller IBAN that fails the ISO 13616 mod-97 check, and an XRechnung credit note refuses such a customer IBAN. A valid IBAN is written without spaces and in upper case in the XML exports.
- README: feature matrix added; a "Screenshots" notice that had been pasted into the Quick Start commands is removed there (the notice at the top stays).

## 0.3.0 - 2026-12-22

- Fixed: headings in the standalone window showed as empty boxes, because the window never loaded the shared fonts.
- Fixed: the standalone window never painted its background, so light mode showed dark text on black.
- MCP server: the protocol version is negotiated with the client instead of being hardcoded, so clients on an older protocol can connect.
- Shared window library updated to craft-biz v0.3.7.
- Installer: asks you to close a running app before installing or uninstalling.

### Added (2026-12-14, seller table and rules per country)
- Table `seller` (one row) holds your company: address, UID, contact, IBAN, Peppol id, legal
  form, seat, FN, court, Kleinunternehmer flag. Existing files are migrated on open; the old
  `xrechnung_party` row `seller` and `meta.company_*` rows are kept but no longer read. The API
  (`save_xrechnung_party("seller")`, `company_profile`, `set_company_profile`) is unchanged.
- `InvoiceRules` (AT, DE, other) from your company's country. Issue checks no longer apply
  Austrian rules to a German company or the other way round: DE uses the EUR 250 small-invoice
  limit (§ 33 UStDV), no EUR 10,000 customer-UID rule, no Austrian Firmenbuch block, and the
  § 19 UStG Kleinunternehmer note; other countries get the basic checks only.
- Issue warnings (not blocking), in the CLI (`check`, `show`, `issue`), MCP (`invoice_get`,
  `invoice_check`, `invoice_issue` as `issue_warnings`; `company_get` gains `invoice_rules`) and
  the app's checklist: a customer abroad charged your country's VAT without a tax note (with
  that country's legal references), German rules only partly implemented, no rules for other
  countries, retention profile not matching your company's country.

### Fixed (2026-12-14, demo data)
- The Northwind demo charged 20 % Austrian VAT to business customers in France and Germany.
  They are now tax-free intra-EU supplies with demo UIDs, the Brazilian customer an export.

### Added (2026-12-14)
- XRechnung export of a Storno: a UBL CreditNote (type 381) with positive amounts, a
  BillingReference to the cancelled invoice's number and date, payment terms naming it, and
  the customer's IBAN for the refund when known. Accepted by KoSIT Validator 1.6.3 (XRechnung
  3.0.2, configuration 2026-08-31) together with the existing fixtures.
- `docs/E_INVOICING.md`: plain-language guide to ebInterface, XRechnung and Peppol, who needs
  which (Austria B2G since 2014; Germany B2B receiving since 2025, sending 2027/2028), and what
  BillCraft needs before an XRechnung export. Linked from README and HELP.

### Fixed (2026-12-14, e-invoicing)
- XRechnung: a line with a negative price (discount lines from DealCraft quotes) is written as
  a positive price with a negative quantity. EN 16931 rule BR-27 forbids a negative item price.
- Peppol: the SBDH DOCUMENTID, the SMP lookup and the AS4 Action now use the full Peppol
  document type id (`...Invoice-2::Invoice##<CustomizationID>::2.1`, or the CreditNote one)
  instead of the bare UBL namespace.

### Fixed (2026-12-14)
- `contract.signed` and `timesheet.approved` no longer hardcode 20 % VAT: they read `vat_pct`
  (0, 10, 13, 20) or `reverse_charge` (0 % with the reverse-charge note). Without either they
  still use 20 % but now add a note to the draft to check the rate, like shop orders. A
  `vat_pct` outside those rates is rejected.
- `timesheet.approved` after the day's timesheet invoice was issued no longer fails with
  LOCKED: the hours go to a new draft `INV-TS-<project>-<date>-2` (then `-3`, ...).
- A `timesheet.approved` with a `timesheet_id` that arrives twice is billed once; the line
  names the timesheet. Without a `timesheet_id` a repeated event still adds its hours again.

## [0.2.0] - 2026-12-14

Everything below up to the 0.1.0 release (2026-11-13) ships in 0.2.0.

### Added (2026-12-14, invoice compliance, `docs/INVOICE_COMPLIANCE_PLAN.md`)
- Drafts and issue: invoices are drafts until issued; issuing assigns the next number in a
  series (`RE-2026-00001`, yearly reset; `number_series` table, unique per series), freezes the
  seller and customer data and stamps retention. CLI `issue --series --date`, MCP `invoice_issue`.
- § 11 UStG checks before issue (`check`, `invoice_check`, checklist under the draft in the
  window): seller with UID or Kleinunternehmer flag, FN and court for Firmenbuch entities,
  customer address above EUR 400 gross, customer UID above EUR 10,000 to a business and for
  reverse charge or intra-EU supply, supply date or service period, at least one line.
- Draft details: supply date, service period, business or consumer, tax note (Kleinunternehmer,
  reverse charge, intra-EU, export, exempt), customer UID, gross prices; customer address.
- Storno: `cancel` / `invoice_cancel` / Cancel with Storno creates a credit document in the `GS`
  series with negated lines; `copy-draft` starts the corrected invoice.
- Company legal fields (legal form, seat, FN, court, Kleinunternehmer): `company`,
  `company_get`/`company_set`, Company panel.
- Printable invoice: `export-html` and Print (HTML) in the window.
- VAT per rate on the net; gross-price mode keeps gross totals exact.
- `scripts/validate-ebinterface.py` checks exports against the official ebInterface 6.1 XSD.
- MCP: 23 tools in one list shared with `billcraft tools`; a failing tool call returns an
  error result instead of stopping the server.

### Changed (2026-12-14)
- Issued invoices are locked: lines and header change only on drafts, enforced in the store
  and by SQLite triggers. Existing non-draft invoices are kept, numbered as series `LEGACY`
  and locked; nothing is renumbered.
- ebInterface 6.1 export rewritten to the schema's structure (Biller, InvoiceRecipient,
  FurtherIdentification FN/court, a TaxItem per rate, CreditMemo for a Storno); valid against
  the official XSD. Drafts are no longer exported.
- XRechnung uses the issued number, InvoicePeriod or ActualDeliveryDate, the reverse-charge
  and exemption categories, and the seller and buyer as frozen at issue.
- ShopCraft orders keep the shop's gross total exactly; an order without a VAT figure, or one
  failing the issue checks, stays a draft. A refund of an issued invoice creates a Storno.
- CLI commands take the invoice number or the internal reference.
- The Northwind demo issues its invoices through the new path.

### Security
- 2026-12-12: `rsa` 0.9 to 0.10 in `billcraft-core`, which clears RUSTSEC-2023-0071 (Marvin
  timing side channel). billcraft only signs with RSA (PKCS#1 v1.5, SHA-256, outgoing AS4
  messages) and never decrypts. The signature is unchanged: checked byte for byte against
  OpenSSL 4.1 for the same key and bytes, and a new test verifies the signature under the public
  key and rejects a changed message. `rand` is no longer a test dependency.
- 2026-12-12: `serde_json` 1.0.157 in the lock (RUSTSEC-2026-0649, RUSTSEC-2026-0650).

### Added
- German throughout the app window: field labels, buttons, filters, board columns, status pills, KPIs, empty states and every notice now come from `crates/billcraft-app/i18n/de.tsv` (English-keyed, craft-i18n format) through `craft_biz_ui::catalog`, and follow the language switch (also SMBCraft's). A test fails when a looked-up text has no German entry.

### Changed
- The KoSIT validation of the XRechnung fixture is its own test (`kosit_validator_accepts_xrechnung_export`), ignored by default because it needs the downloaded validator and Java; run it with `cargo test -p billcraft-store -- --ignored`. The export assertions still run in the default suite, which no longer fails on a machine without the validator.

### Added
- `quote.accepted` from dealcraft becomes one draft invoice per quote revision with the quote's lines, VAT rates and discount (EUR only).
- `scripts/fetch-kosit-validator.ps1` fetches KoSIT Validator 1.6.3 and the XRechnung 3.0.2 configuration (2026-08-31) into `target/xrechnung-validator`.
- Retention lock (Ticket 1, GoBD/BAO): invoices carry `retention_until` (DE 8y, AT 7y with 22y real-estate flag, UK 6y, US 3y via `company_country`, default AT) plus `legal_hold`; additive migration with backfill for issued invoices; `update_status` stamps retention once at issue; `purge_check` reports `RETENTION_LOCKED`; new CLI `retention` verbs, MCP tools `bill_retention_status/hold/release/profile`, invoice list `[Sperre]`/`[hold]` marker with detail retention line and hold/release dialog.
- Drafts stay retention-free until they are issued (retention starts at issue, not at draft).

### Changed
- `export_xrechnung` writes the seller, buyer, payment account, tax breakdown, and lines required by XRechnung 3.0.2. The store test runs KoSIT Validator 1.6.3. The fixture was accepted. Missing party data is an error.
- The window has File, Edit, View, Window, and Help. Help opens the five standard dialogs. `--smoke` checks the menu.

## [0.1.0] - 2026-11-10

### Added
- Pure-Rust 4-crate workspace architecture (`billcraft-store`, `billcraft-core`, `billcraft-mcp`, `billcraft-app`).
- Austrian ebInterface 6.1 XML generator compliant with federal e-invoicing standards (`ebInterface:Invoice`).
- ISO 20022 SEPA Direct Debit (`pain.008.001.02`) XML batch payment order generator.
- Recurring subscription billing engine with monthly and annual billing periods.
- Event bus integration (`craft-biz::bus::Bus`):
  - Inbound: drains `contract.signed` from `contractcraft` and `timesheet.approved` from `teamcraft`.
  - Outbound: emits `invoice.issued`, `invoice.paid`, and `invoice.overdue`.
- Stdio FastMCP JSON-RPC server and CLI with 8 tools (`bill_status`, `bill_customer_add`, `bill_customer_list`, `bill_invoice_draft`, `bill_invoice_issue`, `bill_invoice_show`, `bill_ebinterface_export`, `bill_sepa_direct_debit_batch`).
- Native egui 0.37 desktop workstation (`billcraft-app`) with `--smoke` verification.
- Central fleet launcher `mcp-central-docs\starts\billcraft-start.bat`.
