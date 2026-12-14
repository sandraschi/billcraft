# BillCraft PRD

## Part 1: What BillCraft Is (For Founders & Friends)

Getting paid should be the easiest part of running a small business, yet creating legally compliant invoices, keeping invoice numbers strictly sequential, tracking who has paid and who is two weeks overdue, and issuing proper credit notes somehow always turns into a Friday-afternoon chore.

**BillCraft** is a straightforward, local desktop invoicing app built for freelancers and small teams. You pick a customer, add your line items or approved billable hours, and BillCraft generates a clean, legally formatted invoice with automatic numbering, tax calculation, and clear payment terms.

It keeps an honest ledger of drafts, sent invoices, paid invoices, and polite payment reminders — and when an invoice is paid or finalized, it hands the numbers straight over to your bookkeeping app so you never have to type the same invoice twice.

**What BillCraft deliberately does not do:** It never emails a customer or sends a dunning letter automatically without your review, and it does not touch your bank account directly.

---

## Part 2: Engineering & Acceptance Specification

Status 13 November 2026. This file is the PRD. The fleet page that graded the app A- is an assessment, and that grade is withdrawn.

## What it does

- SQLite invoices, items, customers, subscriptions.
- Issue, mark paid, flag overdue. Issuing emits `invoice.issued` toward GainCraft.
- Invoice compliance (0.2.0, `docs/INVOICE_COMPLIANCE_PLAN.md`): drafts get a running number only at issue (`RE-YYYY-NNNNN`, yearly reset; Storno in `GS`); issued invoices are locked in the store and by SQLite triggers; issue checks the § 11 UStG fields and freezes seller and buyer data; corrections are a Storno plus a new draft. Tested; a Steuerberater review of a sample invoice is still open.
- `export_ebinterface` writes an ebInterface 6.1-shaped document. Tested.
- `export_sepa_direct_debit` writes pain.008.001.02. Tested.
- `export_xrechnung` writes a UBL 2.1 invoice for XRechnung 3.0.2 from the invoice lines plus a stored seller party (`seller`) and a buyer party (the invoice id). CLI: `party`, then `export-xrechnung`. The ignored store test `kosit_validator_accepts_xrechnung_export` runs KoSIT Validator 1.6.3 with the 2026-08-31 configuration (fetch it with `scripts/fetch-kosit-validator.ps1`, then `cargo test -p billcraft-store -- --ignored`). That fixture was accepted. EndpointID is the Peppol participant id, not the email. A Storno exports as a UBL CreditNote (type 381) referencing the cancelled invoice; that fixture, and one with a discount line, are accepted by the same validator. Plain-language guide: `docs/E_INVOICING.md`. A missing party, VAT id, phone, IBAN, buyer reference, or participant id is an error.
- `peppol-send` wraps that invoice in an SBDH and posts one AS4 message when `BILLCRAFT_AP_CERT`, `BILLCRAFT_AP_KEY`, and `BILLCRAFT_SMP_URL` are all set. A receipt for that message id marks the outbox `accepted`. Anything else marks it `failed`. If any of the three is missing, the package stays `prepared` and nothing is sent. The window button calls the same function. This is a sender that uses the firm's own access-point certificate. It does not register an access point and it does not receive invoices. A live OpenPeppol testbed receipt is still the proof that a buyer got the invoice. What Peppol is, and what is the rented SaaS around it, is in `mcp-central-docs` `projects/craft-fleet-expansion/PEPPOL.md`.
- `drain_inbox` drafts an invoice from `contract.signed` or `timesheet.approved` only when the event carries a positive cent amount (VAT from `vat_pct` or `reverse_charge`, else 20 % with a note to check it; never issued automatically), and from `quote.accepted` (dealcraft) with the quote's lines, VAT rates and discount, EUR only, once per quote revision.
- Retention lock (Ticket 1, GoBD/BAO): `retention_until` stamped once at issue (DE 8y, AT 7y with 22y real-estate flag, UK 6y, US 3y via `company_country`, default AT) plus `legal_hold` with append-only audit table. Drafts are retention-free until issued. CLI `retention` verbs, MCP tools `bill_retention_status/hold/release/profile`, app list marker and detail dialog. Subscriptions are billing config, not Belege: no retention rows.
- The window menu is File, Edit, View, Window, and Help. `--smoke` checks it.

## What it does not do yet

- Claim a buyer received an invoice before a live OpenPeppol testbed receipt.
- Operate a Peppol access point: no SML registration, no inbound invoices.
- Replace Stripe Billing or Chargebee.
- DATEV handoff (Ticket 2), original-format e-invoice vault (Ticket 3), Verfahrensdokumentation generator (Ticket 4).

## Done when

The bus drain, the KoSIT fixture, and the offline AS4 stub are in. A live testbed receipt is not. Access-point operation is not. See `BACKOFFICE_THIN_RUNT_PLAN.md` and `PEPPOL.md`.
