# BillCraft Help

BillCraft writes and tracks invoices for freelancers and small teams, on your own computer:
drafts, issued, paid and overdue invoices, subscriptions, and European e-invoice formats. It never
e-mails a customer and never touches your bank account.

## Get Started

### First steps

1. **Start the window** with `.\start.ps1` and press Load Northwind demo to look around.
2. **Save your company** (name, VAT id, address) once, with legal form, and for a GmbH or
   other Firmenbuch entry the seat, FN and court. Tick Kleinunternehmer if you charge no VAT.
3. **Create an invoice**: customer, then lines with quantity, price and VAT rate. It is a draft
   with an internal reference and no number yet; change or delete it freely.
4. **Fill in the draft details**: the delivery date or service period, and above EUR 400 gross
   the customer's address. The checklist under the draft says what is still missing.
5. **Issue it**: it gets the next number (`RE-2026-00001`), is locked, and the retention period
   starts.
6. **Mark it paid** when the money arrives, or flag it overdue.
7. **Mistake on an issued invoice?** Cancel it with a Storno (a credit document numbered
   `GS-2026-00001`) and copy it into a new draft to issue the corrected invoice.

## Functions

- **Invoices** with lines, VAT rates, issue, paid, overdue, canceled.
- **Running numbers** per series with yearly reset; issued invoices are locked.
- **Storno** (credit document) for corrections, and copy as a new draft.
- **§ 11 UStG checks** before issue, VAT per rate, net or gross prices, notes for
  Kleinunternehmer, reverse charge, intra-EU supply, export and exempt supplies.
- **Printable invoice** (HTML, A4) to print or save as PDF from the browser.
- **Subscriptions**: recurring monthly or yearly invoices.
- **ebInterface 6.1** export (Austria) and **XRechnung 3.0.2** (UBL) export; a Storno exports as
  an XRechnung CreditNote. Which format you need, and what Peppol is: `docs/E_INVOICING.md`.
- **Peppol send** over AS4 when an access point certificate is configured.
- **SEPA direct debit** batches (`pain.008.001.02`): not available yet. BillCraft has no stored
  mandates (mandate id and signature date), so the export fails with that message.
- **Retention**: retention period stamped at issue, and legal holds with an audit trail.
- **Inbox** for contracts, timesheets, accepted quotes and shop orders from other crafts.

## Usage (GUI, CLI & MCP)

### In the window

The invoice list filters by All, Draft, Issued, Paid and Overdue. Select an invoice to add lines,
issue it, mark it paid, export it or send it on Peppol. Subscriptions and your company details
have their own sections.

### CLI

```powershell
billcraft status
billcraft list
billcraft create-invoice D-1 BAUER "Bauer KG" rechnung@bauer.example
billcraft add-item D-1 "Beratung" 8 12000 --tax-rate 0.20
billcraft address D-1 "Hauptstr. 3" 3100 "St. Poelten" AT
billcraft details D-1 --service-from 2026-12-01 --service-to 2026-12-12
billcraft check D-1
billcraft issue D-1
billcraft export-html RE-2026-00001 --out RE-2026-00001.html
billcraft export-ebinterface RE-2026-00001
billcraft cancel RE-2026-00001 --reason "Falscher Stundensatz" --actor Sandra
billcraft copy-draft D-1 D-2
billcraft company
billcraft series
billcraft inbox-drain
```

`billcraft --help` lists every command; `billcraft <command> --help` its options. Commands
take the invoice number (`RE-2026-00001`) or the internal reference.

### MCP

`billcraft mcp` (or `.\start.ps1 -Mcp`) serves tools such as `invoice_create`,
`invoice_add_item`, `invoice_set_details`, `invoice_set_address`, `invoice_check`,
`invoice_issue`, `invoice_cancel`, `invoice_mark_paid`, `invoice_export` (html, ebinterface,
xrechnung), `company_set` and `inbox_drain`. `billcraft tools` prints the full list. SEPA
batches are a CLI command (`billcraft export-sepa`), not an MCP tool; the command is disabled
and fails with a message until mandates are stored.

## Tips & Tricks

- Prices are Austrian format: `150,00` or `1.250,50`.
- Store the buyer's address and Peppol id before you export XRechnung (`billcraft party`). A
  German authority gives you a Leitweg-ID: that is the buyer reference.
- E-invoices: Austrian federal government wants ebInterface; German authorities, and German
  business customers from 2027/2028, want XRechnung (or ZUGFeRD, which BillCraft does not write).
  Other customers are fine with the printed invoice. Details in `docs/E_INVOICING.md`.
- Use subscriptions for anything billed every month instead of copying invoices.
- Drain the inbox after a shop day; each order becomes one paid invoice.
- `.\start.ps1 -Smoke` checks the app and its menus without opening a window.

## Common Pitfalls & Safety

- **Issuing cannot be undone.** An issued invoice keeps its number and cannot be edited or
  deleted; a Storno is the only way to correct it, and the Storno itself is a permanent
  document too.
- **The checks are not tax advice.** They cover the § 11 UStG fields for domestic invoices;
  have your Steuerberatung look at a sample invoice before you rely on them.
- **Issued invoices are kept for the legal retention period** (Austria 7 years by default; 22 with
  the real-estate flag). A legal hold blocks changes until it is released.
- **Peppol send posts a real message** to the receiver's access point once the certificate, key
  and SMP address are set. Check the invoice first.
- **SEPA files collect money** from your customers' accounts when you upload them to the bank;
  check mandates and amounts. BillCraft does not build them at present. A file made by an
  earlier version carries an invented mandate: do not upload it.
- **Nothing is e-mailed**: send invoices and reminders yourself.
- **Drafts from the inbox** (contracts, timesheets, quotes) need your review before you issue them.
- **Your company's country decides the rules.** An Austrian company is checked against the
  Austrian UStG and UGB, a German one against parts of the German UStG; the two are never mixed.
  Set the country in the company details. German rules are only partly implemented, and other
  countries get only the basic checks; the checklist says so.
- **Warnings do not block.** A customer abroad who is charged your VAT, for example, gets a
  warning with the usual rule (intra-EU supply, reverse charge or export); BillCraft still lets
  you issue. Ask your Steuerberatung when unsure.
- **One database file**: `%LOCALAPPDATA%\billcraft\billcraft.db`.

## Planned Extensions

No open items in `docs/TIERED_PLAN.md` (as of 2026-12-13).

## Other Crafts

- **ContractCraft** (`contract.signed`), **TeamCraft** (`timesheet.approved`) and **SMBCraft**
  time billing become draft invoices when they carry an amount. The VAT comes from the event
  (`vat_pct` 0, 10, 13 or 20, or `reverse_charge`); without it the draft uses 20 % and its notes
  say to check the rate. A timesheet with a `timesheet_id` is billed once even if it arrives twice.
- **DealCraft** accepted quotes (`quote.accepted`) become draft invoices with the quote's lines.
- **ShopCraft** channels (`order.paid`, `ticket.issued`, `amazon.invoice_requested`,
  `b2b.invoice_due`) become invoices.
- **StockCraft** turns issued invoices (`invoice.issued`) into pick lists.
