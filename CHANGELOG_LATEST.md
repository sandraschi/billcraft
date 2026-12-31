# BillCraft v0.3.1

## New in 0.3.1

- Fixed: the SEPA direct debit export is switched off. It wrote a bank file with invented mandate data. It returns once mandates can be stored.
- Fixed: invoices and XML exports refuse an IBAN that fails its check digits.
- Fixed: The programs start on a Windows without the Visual C++ runtime. Before, they needed `VCRUNTIME140.dll` and did not start on a fresh Windows.
- Fixed: No black console window beside the app.
- Shared window library updated to craft-biz v0.3.13: clickable groups in the side bar, warning and error text that is readable on every skin, and AI keys kept in the system credential store instead of a plain text file.

## New in 0.3.0

- Fixed: headings in the standalone window showed as empty boxes, because the window never loaded the shared fonts.
- Fixed: the standalone window never painted its background, so light mode showed dark text on black.
- Your company data lives in one `seller` table; existing files are migrated when opened.
- Invoice rules follow your company's country (Austria, Germany, basic checks elsewhere) and are never mixed.
- Warnings, not blocks, for example when a customer abroad is charged your country's VAT without a tax note.
- XRechnung export of a cancelled invoice as a CreditNote.
- XRechnung: discount lines no longer carry a negative price (rule BR-27). Peppol uses the full document type id.
- Contract and timesheet events bring their own VAT rate instead of a fixed 20 %; a timesheet that arrives twice is billed once.
- Demo invoices to business customers in France and Germany no longer charge Austrian VAT.
- New guide to ebInterface, XRechnung and Peppol: `docs/E_INVOICING.md`.
- MCP server: the protocol version is negotiated with the client instead of being hardcoded, so clients on an older protocol can connect.
- Shared window library updated to craft-biz v0.3.7.
- Installer: asks you to close a running app before installing or uninstalling.

## Downloads (Windows x64)

- `billcraft-0.3.1-setup.exe`: installer for your user account, no admin rights needed.
- `billcraft-app.exe`: the desktop window.
- `billcraft.exe`: command line and MCP server.
- `billcraft-v0.3.1.mcpb`: extension for Claude Desktop.
- `billcraft-0.3.1-windows-x64-portable.zip`: the same programs in one folder.
- `SHA256SUMS.txt`: checksums.

The files are not code-signed. If Windows SmartScreen warns, choose More info > Run anyway.

---

Earlier releases:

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
