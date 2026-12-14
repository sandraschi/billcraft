# billcraft v0.2.0

Austrian invoices and SEPA batches. Not a Registrierkasse. Local, one SQLite file. Windows x64.

## Downloads

- `billcraft-app.exe`: the desktop window.
- `billcraft.exe`: CLI and MCP server.
- `billcraft-0.2.0-setup.exe`: per-user installer (no admin rights).
- `billcraft-v0.2.0.mcpb`: MCP bundle.
- `SHA256SUMS.txt`: checksums. The exes are unsigned: Windows SmartScreen may ask, choose
  "More info" then "Run anyway".

## Changed behaviour: read before upgrading

- **Invoices are drafts until you issue them.** Issuing checks the § 11 UStG fields, gives
  the invoice the next number (`RE-2026-00001`, yearly reset) and locks it. Before your first
  issue, fill in your company (legal form, and for a Firmenbuch entry seat, FN and court).
- **Issued invoices cannot be edited or deleted.** Corrections go through a Storno (credit
  document, `GS-2026-00001`) and a corrected copy.
- **Existing invoices are kept.** Issued, paid and overdue invoices from 0.1.0 keep their id
  as their number in series `LEGACY` and are locked from now on. Nothing is renumbered.
- The checks are not tax advice: have your Steuerberatung look at a sample invoice.

## What is new

- § 11 UStG checklist under each draft; delivery date or service period; customer address
  (required above EUR 400 gross); tax notes for Kleinunternehmer, reverse charge, intra-EU
  supply, export and exempt supplies; VAT per rate; prices entered net or gross.
- Printable invoice (HTML, A4, German) to print or save as PDF from the browser.
- ebInterface 6.1 export rewritten to the schema; invoices and Storno credit memos validate
  against the official XSD. XRechnung uses the issued number and the data frozen at issue.
- Peppol send of XRechnung invoices over AS4 when an access point certificate is configured.
- Retention lock (AT 7 years by default) with legal holds and an audit trail.
- Invoice pipeline board (drag and drop), KPI cards and status filter.
- German throughout the window, following the language switch.
- From other crafts: ShopCraft orders become invoices (gross total kept exactly; without a
  VAT figure they stay drafts), DealCraft accepted quotes become drafts.
- MCP: 23 tools (`billcraft tools` lists them); a failing call no longer stops the server.
- Security: `rsa` 0.10 (RUSTSEC-2023-0071), `serde_json` 1.0.157.
