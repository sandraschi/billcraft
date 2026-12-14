# Sample invoices for the Steuerberater review

Prepared 2026-12-14 for the review asked for in `INVOICE_COMPLIANCE_PLAN.md`. All data is the
labelled Northwind Traders demo (`billcraft demo-seed`); company, UID and FN are placeholders.

## Files

Open in a browser; print to PDF if the Steuerberatung wants PDFs.

- `samples/RE-2026-00002-full.html`: invoice over EUR 400 gross, full § 11 UStG field set.
- `samples/RE-2026-00004-kleinbetrag.html`: invoice up to EUR 400 gross, reduced
  Kleinbetragsrechnung layout (§ 11 Abs. 6 UStG).
- `samples/GS-2026-00001-storno.html`: Storno of RE-2026-00003 in its own `GS` series.

To make them again:

```powershell
billcraft --db C:\temp\sample.db demo-seed
billcraft --db C:\temp\sample.db cancel RE-2026-00003 --reason "Falscher Kunde" --actor Sandra
billcraft --db C:\temp\sample.db export-html RE-2026-00002 --out RE-2026-00002.html
```

## Questions for the Steuerberatung

1. **Numbering**: `RE-YYYY-NNNNN` with a yearly reset, Storno in a separate `GS-YYYY-NNNNN`
   series. Is a separate series for Storno documents acceptable to them?
2. **Storno layout**: negative quantities and totals, the cancelled invoice's number and date,
   and a reason. Is that what they expect, or do they want a Gutschrift wording?
3. **Kleinbetragsrechnung**: up to EUR 400 gross the customer address is not required. Do they
   want the full field set printed anyway?
4. **"Rechnungsdatum = Leistungsdatum"** is printed when the supply date equals the invoice
   date. Acceptable wording?
5. **Cross-border customers (known gap)**: the demo invoices charge 20 % Austrian VAT to business
   customers in France and Germany, without their UID. Intra-EU goods to a business are normally
   tax-free (intra-EU supply, both UIDs); B2B services normally go reverse charge. BillCraft
   supports both notes (`details --tax-note intra_eu` / `reverse_charge`) and then requires the
   customer's UID, but the issue checks do **not** yet warn when a business customer outside
   Austria is charged Austrian VAT. Ask: should that be a blocking check, a warning, or left to
   the user? The demo data should be corrected either way.

## What BillCraft checks before issue today

Seller name, address and UID (or Kleinunternehmer flag); FN, court and seat for Firmenbuch
entities; customer address above EUR 400 gross; customer UID above EUR 10,000 gross to a
business and always for reverse charge or intra-EU supply; supply date or service period; at
least one line; net and tax per rate.
