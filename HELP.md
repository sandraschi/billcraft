# BillCraft Help

BillCraft writes and tracks invoices for freelancers and small teams, on your own computer:
drafts, issued, paid and overdue invoices, subscriptions, and European e-invoice formats. It never
e-mails a customer and never touches your bank account.

## Get Started

### First steps

1. **Start the window** with `.\start.ps1` and press Load Northwind demo to look around.
2. **Save your company** (name, VAT id, address) once; XRechnung needs it.
3. **Create an invoice**: customer, then lines with quantity, price and VAT rate.
4. **Issue it**; the number is fixed and the retention period starts.
5. **Mark it paid** when the money arrives, or flag it overdue.

## Functions

- **Invoices** with lines, VAT rates, issue, paid, overdue, canceled.
- **Subscriptions**: recurring monthly or yearly invoices.
- **ebInterface 6.1** export (Austria) and **XRechnung 3.0.2** (UBL) export.
- **Peppol send** over AS4 when an access point certificate is configured.
- **SEPA direct debit** batches (`pain.008.001.02`).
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
billcraft export-ebinterface <id>
billcraft inbox-drain
```

`billcraft --help` lists every command; `billcraft <command> --help` its options.

### MCP

`billcraft mcp` (or `.\start.ps1 -Mcp`) serves tools such as `invoice_create`,
`invoice_add_item`, `invoice_issue`, `invoice_mark_paid`, `xrechnung_export`, `sepa_export` and
`inbox_drain`.

## Tips & Tricks

- Prices are Austrian format: `150,00` or `1.250,50`.
- Store the buyer's address and Peppol id before you export XRechnung.
- Use subscriptions for anything billed every month instead of copying invoices.
- Drain the inbox after a shop day; each order becomes one paid invoice.
- `.\start.ps1 -Smoke` checks the app and its menus without opening a window.

## Common Pitfalls & Safety

- **Issued invoices are kept for the legal retention period** (Austria 7 years by default; 22 with
  the real-estate flag). A legal hold blocks changes until it is released.
- **Peppol send posts a real message** to the receiver's access point once the certificate, key
  and SMP address are set. Check the invoice first.
- **SEPA files collect money** from your customers' accounts when you upload them to the bank;
  check mandates and amounts.
- **Nothing is e-mailed**: send invoices and reminders yourself.
- **Drafts from the inbox** (contracts, timesheets, quotes) need your review before you issue them.
- **One database file**: `%LOCALAPPDATA%\billcraft\billcraft.db`.

## Planned Extensions

No open items in `docs/TIERED_PLAN.md` (as of 2026-12-13).

## Other Crafts

- **ContractCraft** (`contract.signed`), **TeamCraft** (`timesheet.approved`) and **SMBCraft**
  time billing become draft invoices when they carry an amount.
- **DealCraft** accepted quotes (`quote.accepted`) become draft invoices with the quote's lines.
- **ShopCraft** channels (`order.paid`, `ticket.issued`, `amazon.invoice_requested`,
  `b2b.invoice_due`) become invoices.
- **StockCraft** turns issued invoices (`invoice.issued`) into pick lists.
