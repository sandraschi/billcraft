# BillCraft 🧾

## Screenshots, Demo Videos & Walkthroughs

> **Under Construction:** Full `egui` screenshots, demo videos, and interactive walkthroughs are currently under construction.

![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)
![Rust 1.90+](https://img.shields.io/badge/rust-1.90%2B-orange?logo=rust)
![MCP stdio](https://img.shields.io/badge/MCP-stdio-purple)
![ArtCraft harness](https://img.shields.io/badge/ArtCraft-harness-green)

**Local-first sovereign invoicing, subscription recurring billing, and European e-invoicing engine.**

Part of the Sovereign Back-Office Suite replacing SaaS spend with zero-cloud-dependency, instant, offline-capable Rust native applications.

## Install

Tell Claude, Cursor, Antigravity, or OpenCode: **Install billcraft from github sandraschi.**

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\install-craft.ps1
```

Installs the Windows app and the CLI (Start Menu shortcut, CLI on the user PATH). `-RegisterClients` also registers the MCP exe with the IDEs that are installed. `-Clients cursor,claude-desktop` limits that list. `-Mcpb` installs the Claude Desktop extension bundle.

## Features

- **Austrian invoice rules (§ 11 UStG)**: invoices start as drafts and get a running number only when issued (`RE-2026-00001`, yearly reset; credit notes in `GS-2026-00001`). Issuing checks the required fields (seller with UID and, for a GmbH, FN and court; customer address above EUR 400 gross; customer UID above EUR 10,000 to a business and always for reverse charge; supply date or service period; a note when no VAT is charged). Issued invoices are locked in the store and by SQLite triggers; a correction is a Storno (credit document) plus a corrected copy. VAT is summed per rate. Prices can be entered net or gross. Not legal or tax advice: have your Steuerberatung check a sample invoice. Details: `docs/INVOICE_COMPLIANCE_PLAN.md`.
- **Printable invoice**: `billcraft export-html <number> --out file.html` (or Print in the window) writes an A4 page with all § 11 fields; print it to PDF from a browser. Drafts carry an ENTWURF mark.
- **Austrian ebInterface 6.1**: Full compliance with Austrian federal e-invoicing standards (`ebInterface:Invoice` XML). Exports of issued invoices and Storno credit memos validate against the official 6.1 schema (`scripts/validate-ebinterface.py`).
- **XRechnung 3.0.2**: UBL invoice from stored seller and buyer parties (`billcraft party`, then `billcraft export-xrechnung`); a Storno exports as a UBL CreditNote (type 381) that references the cancelled invoice. The fixtures (standard, reverse charge, gross prices, discount line, Storno credit note) are accepted by KoSIT Validator 1.6.3 with the configuration of 31 August 2026 (`scripts/fetch-kosit-validator.ps1`, then `cargo test -p billcraft-store -- --ignored`). EndpointID is the participant id.
- **Rules per country**: your company (table `seller`) decides which national rules the issue checks use: Austrian UStG/UGB or, partly, German UStG/UStDV, never mixed. Cross-border VAT and unimplemented rules are warnings, not blocks. See `docs/INVOICE_COMPLIANCE_PLAN.md` (follow-up 3) for the table and what is still to do.
- **Which e-invoice format, and what Peppol is**: plain-language guide in [`docs/E_INVOICING.md`](docs/E_INVOICING.md) (Austrian ebInterface vs German XRechnung, the German 2027/2028 B2B dates, what BillCraft needs before an export).
- **Peppol send**: `billcraft peppol-send <id>` builds the SBDH and posts one AS4 message when `BILLCRAFT_AP_CERT`, `BILLCRAFT_AP_KEY`, and `BILLCRAFT_SMP_URL` are set; the SBDH, SMP lookup and AS4 Action carry the full Peppol document type id (Invoice or CreditNote). A receipt marks it accepted. Without those three, the package is prepared and not sent. BillCraft is not an access point. See `PEPPOL.md` in mcp-central-docs.
- **ISO 20022 SEPA Direct Debit (`pain.008.001.02`)**: disabled. BillCraft has no stored mandates (mandate id and signature date), so `billcraft export-sepa` and the store function fail with that message and write no file, and the button in the window is greyed out. Earlier versions built the file with an invented mandate; do not upload such a file to a bank.
- **Subscription Engine**: Automated monthly and annual recurring invoice generation.
- **Event Bus Integration**: Drains `contract.signed` from `contractcraft`, `timesheet.approved` from `teamcraft` and `quote.accepted` from `dealcraft` (draft invoice with the quote's lines, VAT rates and discount); contracts and timesheets take the VAT from `vat_pct` or `reverse_charge` and otherwise stay drafts with 20 % and a note to check it; emits `invoice.issued`, `invoice.paid`, and `invoice.overdue`.
  ShopCraft channels: `order.paid`, `ticket.issued` and `amazon.invoice_requested` become one invoice per order, issued and marked paid when the event carries the VAT (`vat_cents`, `vat_pct` or `reverse_charge`; the shop's gross total is kept exactly); without a VAT figure the order becomes a draft with 20 % included and a note to check it, and so does an order that fails the issue checks (for example a reverse-charge order without the customer's UID); `b2b.invoice_due` becomes an issued invoice due in 30 days; `ticket.refunded` cancels the ticket's invoice (with a Storno once it is issued) and sends TaskCraft a `task.requested` to book the refund. Informational kinds (`rental.booked`, `ticket.checked_in`, `sub.mandate_created`, `b2b.order_submitted`) are acknowledged; unknown kinds are rejected with a reason instead of being dropped.
- **Tri-Modal Interface**:
  - **L1 CLI**: Scriptable automation.
  - **L2 MCP**: 23 tools over stdio JSON-RPC (`billcraft tools` lists them).
  - **L3 GUI**: High-performance native desktop UI via `egui 0.37`.

## Feature Matrix

Status as read from the code. Implemented: built and covered by a test. Partial: built with the stated limit. Planned: not built.

| Feature | Status | Notes |
|---|---|---|
| Gapless invoice numbering | Implemented | `RE-YYYY-NNNNN` assigned at issue, yearly reset; Storno documents in `GS-YYYY-NNNNN`. |
| Storno (cancel with a credit document) | Implemented | Issued invoices are locked; `cancel_invoice` writes the Storno. |
| Austrian mandatory-field checks (§ 11 UStG) | Implemented | Checked at issue. Not legal or tax advice. |
| Printable invoice (HTML) | Implemented | A4 page; print it to PDF from a browser. |
| IBAN check on exports | Implemented | ISO 13616 mod-97 on the seller IBAN (HTML, ebInterface, XRechnung) and on the customer IBAN of an XRechnung credit note; an invalid IBAN fails the export. |
| ebInterface 6.1 export | Partial (not schema-validated at export) | Sample files are checked against the XSD by `scripts/validate-ebinterface.py`, outside the export. |
| XRechnung 3.0.2 export | Partial (not schema-validated at export) | Fixtures are checked with KoSIT Validator in an ignored test, outside the export. |
| Peppol send | Partial | Sends one AS4 message only when the access-point certificate, key and SMP address are set; otherwise the package is prepared and not sent. |
| Subscriptions | Partial | Subscriptions are stored, listed and counted in the statistics; no code that turns a due subscription into an invoice was found. |
| SEPA direct debit (pain.008) | Planned (disabled: no mandate store) | The export fails with an explicit message and writes no file. |
| ZUGFeRD / Factur-X | Planned | No code. |
| PDF output | Planned | No PDF writer; use the HTML page and print to PDF. |

## Architecture

- `crates/billcraft-store`: Pure SQLite database layer with transactional integrity.
- `crates/billcraft-core`: XML generator (ebInterface 6.1, SEPA pain.008), recurring billing logic, bus handler.
- `crates/billcraft-mcp`: Stdio JSON-RPC MCP server & CLI binary (`billcraft`).
- `crates/billcraft-app`: Native desktop GUI executable (`billcraft-app`).

## Quick Start

```powershell
# Run smoke tests
.\start.ps1 -Smoke

# Launch native desktop app
.\start.ps1

# Run MCP server on stdio
.\start.ps1 -Mcp
```

## License

MIT OR Apache-2.0

## Product Requirements

- [Product Requirements Document (PRD)](docs/PRD.md) - plain-language overview (Part 1) and engineering specification (Part 2).
