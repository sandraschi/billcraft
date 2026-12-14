# BillCraft: invoice numbering, locking and § 11 UStG fields

Status: implemented 2026-12-14 (see "Implementation notes" at the end). Written as a proposal on
2026-12-13 for Sandra's review; the sections below are that proposal, kept as written.
Not legal or tax advice; the Steuerberatung signs off the final field list.

## What is wrong today

- **Issued invoices can be changed.** `add_item` checks nothing, so lines can be added to an
  invoice that is `issued`, `paid` or `overdue`, and the totals are recalculated.
- **No running invoice number.** The invoice id is whatever string the user or caller types
  (`draft_number` in the app, `id` in the store and MCP). Nothing stops gaps, duplicates
  across series or reuse after a delete.
- **Required fields are missing on the normal invoice.** The `invoices` table has customer
  name, e-mail, UID, IBAN and BIC, but no customer address, no seller block (name, address,
  UID, Firmenbuch data) and no delivery or service date. Seller data only exists as the
  XRechnung `seller` party.

## § 11 UStG field list (invoices over EUR 400 gross, domestic)

Name and address of the seller; name and address of the customer; quantity and usual
description of the goods or service; date of delivery or service period; net amount per tax
rate; tax rate (or the exemption or reverse-charge note); tax amount; issue date; a running
number that identifies the invoice once; the seller's UID. Above EUR 10,000 gross to a
business customer, also the customer's UID. Reverse charge and intra-EU supplies need both
UIDs whatever the amount. Up to EUR 400 gross a Kleinbetragsrechnung may show only seller,
goods/service, date of supply, issue date, gross amount and tax rate. Kleinunternehmer show no VAT and add a note
instead. A GmbH also prints legal form, seat, Firmenbuchgericht and FN (§ 14 UGB).
Sources: usp.gv.at Formerfordernisse einer Rechnung (updated 1 January 2026), WKO
"Rechnung richtig ausstellen", RIS UStG § 11.

## Design

### 1. Draft, then issue

- New invoices are **drafts** with an internal id (UUID v7). Drafts can be edited and
  deleted freely and have **no invoice number**.
- `issue_invoice(id)` is the only way out of draft. In one transaction it checks the
  required fields (below), assigns the next number, freezes the seller and customer blocks
  into the invoice row, stamps `issued_at`, and sets status `issued`.
- After issue, `add_item`, item edits, item deletes and header edits return
  `BillStoreError::Locked`. Allowed afterwards: payment status changes, legal hold,
  export, Peppol send.
- A trigger in SQLite backs this up: `BEFORE INSERT/UPDATE/DELETE ON invoice_items` raises
  when the parent invoice is not a draft, so the MCP server and any other writer are
  covered too.

### 2. Numbering

- Table `number_series(id, prefix, next_value, year_reset)`; default series `RE` with
  yearly reset, format `RE-2026-00001`. A second series (for example `GS` for credit notes,
  or one per shop) is allowed, since the law accepts several number ranges.
- The number is taken inside the `issue_invoice` transaction (`UPDATE ... RETURNING`), so
  two issuers cannot get the same number and a rolled-back issue leaves no gap.
- Unique index on `(series, number)`. Issued invoices can never be deleted, only cancelled.

### 3. Corrections

- `cancel_invoice(id, reason)` creates a **Stornorechnung**: a new issued document in the
  same or the `GS` series, negative lines copied from the original, referencing the original
  number and date. The original stays, marked `canceled`.
- A correction is cancel plus a new draft prefilled from the original.

### 4. Fields to add

| Where | Field | Required when |
|---|---|---|
| company profile (new `seller` table, one row) | name, street, postcode, city, country, UID, legal form, seat, FN, court, Kleinunternehmer flag | always; FN block for entities in the Firmenbuch |
| invoice | customer street, postcode, city, country | over EUR 400 gross |
| invoice | `supply_date` or `service_from` / `service_to` | always (may equal issue date; then print "Rechnungsdatum = Leistungsdatum") |
| invoice | `tax_note` (Kleinunternehmer, reverse charge, intra-EU exemption) | when no VAT is charged |
| invoice | frozen seller snapshot (JSON) | set at issue |
| invoice | `number`, `series`, `issued_at`, `cancels` | set at issue / cancel |

`issue_invoice` validation: seller block complete; seller UID unless Kleinunternehmer;
customer address over EUR 400; customer UID over EUR 10,000 gross for a business customer
and always for reverse charge; supply date or period set; at least one line; per-rate net
and tax sums printed.

### 5. Existing data

- Migration keeps every existing row. Existing invoices with status other than `draft` are
  marked `legacy_issued`: locked from now on, keep their free-text id as `number`, and get a
  `legacy` series so new numbers do not collide. Nothing is renumbered.
- The Northwind demo seed issues through the new path.

## Work

Store, migration and triggers, tests: 1 day. App (issue button, locked view, cancel,
seller profile screen) and MCP tools: 1 day. Print/PDF and ebInterface/XRechnung mapping of
the new fields: half a day. Total 2 to 3 days of agent time, then a Steuerberater look at a
sample invoice.

## Questions for Sandra

1. Series format: `RE-2026-00001` with yearly reset, or one running number forever?
2. Should Kleinbetragsrechnungen (up to EUR 400) get the reduced layout, or always print the
   full field set?
3. Credit notes in their own `GS` series, or in the main series?

## Implementation notes (2026-12-14)

Built by Claude (Opus 5.5) from this plan, with the defaults of the three questions above:
`RE-YYYY-NNNNN` with yearly reset; the reduced Kleinbetragsrechnung up to EUR 400 gross (no
customer address needed); credit notes in their own `GS` series.

Where it differs from the design above:

- **Seller block**: no new `seller` table. Name, address, UID, IBAN and contact stay in the
  XRechnung party `seller`; legal form, seat, FN, court and the Kleinunternehmer flag are meta
  keys (`company_*`). Both are frozen into `seller_snapshot` at issue.
- **Internal id**: stays the existing string id (generated as `DRAFT-YYYYMMDD-HHMMSS` in the app
  when left empty), not UUID v7. The invoice number is separate and set only at issue.
- **Existing data**: no `legacy_issued` status. Non-draft rows keep their status, get their old
  id as `number` in series `LEGACY`, and are locked like any issued invoice. Nothing is
  renumbered. Tested against a database written by the previous release.
- **Storno**: the credit document has `doc_type = storno`, a `GS` number, negated lines and
  status `canceled` (it is issued and locked, but not a receivable). Original and Storno both
  drop out of every `status IN ('issued', 'overdue')` total, also for crafts that read
  `billcraft.db` directly.
- **Gross prices** (`prices_gross`): added because shop and SMBCraft amounts include VAT. VAT is
  taken out of the gross per rate and the line nets are allocated so the total stays exact
  (EUR 120.00 at 13 % stays EUR 120.00, not 119.99).
- **Print**: an HTML page (A4, German, all § 11 fields) instead of a PDF; print to PDF from
  a browser.
- **XRechnung**: names, addresses and UIDs come from the snapshot taken at issue; phone, e-mail,
  Leitweg-ID and Peppol ids are taken from the current parties, since they are transmission
  data. A Storno is not exported as XRechnung yet (ebInterface CreditMemo and the printed
  Storno work).

Checks: store, core, MCP and app tests; ebInterface exports (invoices, Storno, reverse charge,
gross prices) valid against the official 6.1 XSD; XRechnung fixtures (standard, reverse
charge, gross prices) accepted by KoSIT Validator 1.6.3 with the 2026-08-31 configuration.

Not done: contract, timesheet and quote drafts from the inbox still assume 20 % where the
event has no rate (they stay drafts, to be checked before issue); a Steuerberater review of a
sample invoice.

Follow-up (2026-12-14, Claude Opus 5.5): contract and timesheet events now read `vat_pct` or
`reverse_charge`; without either the draft keeps 20 % and carries a note to check the rate
(quotes always carry a rate per line, so they never assumed one). A timesheet approved after
the day's invoice was issued goes to a new `-2` draft instead of failing on the lock, and a
`timesheet_id` makes a repeated timesheet a no-op. Still open: the Steuerberater review, and a
Storno exported as XRechnung (UBL CreditNote).

Follow-up 2 (2026-12-14, Claude Opus 5.5): a Storno now exports as an XRechnung CreditNote
(type 381, positive amounts, BillingReference to the cancelled invoice), accepted by the KoSIT
validator. Discount lines are written with a positive price and negative quantity (BR-27), and
Peppol packages carry the full document type id. Still open: the Steuerberater review of a sample
invoice, which needs a person; `docs/STEUERBERATER_SAMPLE.md` says what to show.

Follow-up 3 (2026-12-14, Claude Opus 5.5, Sandra's decision "make the table, warn only for
now"):

- **Seller table**: the design's `seller` table now exists (one row, id 1): address, UID,
  contact, IBAN, Peppol id, legal form, seat, FN, court, Kleinunternehmer flag. The existing
  API (`save_xrechnung_party("seller")`, `company_profile`) reads and writes it, so the app, CLI,
  MCP and SMBCraft are unchanged. A file from before is copied over once on open; the old
  `xrechnung_party` row `seller` and the `meta.company_*` rows are left in place, unread.
  The retention profile stays in `meta.company_country`; a mismatch with the company's country
  is a warning.
- **Rules per country** (`InvoiceRules`, chosen by the seller's country; Austrian and German
  rules are never mixed):

  | | AT | DE | other |
  |---|---|---|---|
  | small-invoice limit (gross) | EUR 400, § 11 Abs. 6 UStG | EUR 250, § 33 UStDV | none, address always |
  | customer UID above EUR 10,000 | blocking | not a rule | not a rule |
  | Firmenbuch data | blocking, § 14 UGB | warning only | warning only |
  | Kleinunternehmer note | § 6 Abs. 1 Z 27 UStG | § 19 UStG | generic |
  | rule-set warning | none | "only partly implemented" | "no rules for this country" |

- **Cross-border VAT warning** (not blocking): a customer in another country charged your
  country's VAT without a tax note. Citations follow your country's law only.
- **Demo data** corrected: EU business customers are intra-EU supplies with demo UIDs, Brazil an
  export, Graz domestic 20 %.

**Permafix later (open, do not forget):**

1. Decide with the Steuerberatung which cross-border cases become blocking instead of warnings.
2. German rules in full: Steuernummer as an alternative to the USt-IdNr. (§ 14 Abs. 4 Nr. 2
   UStG), the remaining § 14 Abs. 4 fields, HGB / GmbHG Geschaeftsbrief data, and the German
   e-invoice obligation from 2027/2028 (a domestic B2B invoice from a German company must be
   an e-invoice).
3. Goods vs services per line, so the warning can say which rule applies instead of "usually".
4. Validate customer UIDs (format per country; VIES check optional and online only).
5. Move the retention profile into the `seller` table or derive it from the country.
6. Remove the unread legacy seller rows once all files are migrated (needs Sandra's go).
