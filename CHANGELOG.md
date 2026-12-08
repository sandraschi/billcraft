# Changelog

All notable changes to `billcraft` will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased] - 2026-11-13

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
