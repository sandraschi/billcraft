# BillCraft: invoice numbering, locking and § 11 UStG fields

Status: proposal, 2026-12-13, for Sandra's review. Nothing here is built yet.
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
