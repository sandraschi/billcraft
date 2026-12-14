# Sample invoices for the Steuerberater review

Prepared 2026-12-14 for the review asked for in `INVOICE_COMPLIANCE_PLAN.md`. All data is the
labelled Northwind Traders demo (`billcraft demo-seed`); company, UID and FN are placeholders.

## Files

Open in a browser; print to PDF if the Steuerberatung wants PDFs.

- `samples/RE-2026-00002-full.html`: invoice over EUR 400 gross to a French business,
  tax-free intra-EU supply with both UIDs, full § 11 UStG field set.
- `samples/RE-2026-00004-kleinbetrag.html`: invoice up to EUR 400 gross, reduced
  Kleinbetragsrechnung layout (§ 11 Abs. 6 UStG), also intra-EU.
- `samples/GS-2026-00001-storno.html`: Storno of RE-2026-00003 in its own `GS` series.

The demo company is an Austrian GmbH. Its Graz customer is invoiced with 20 % USt (left as a
draft), EU business customers as tax-free intra-EU supplies, the Brazilian one as an export.
Until 2026-12-14 the demo charged 20 % Austrian VAT to the French and German customers; that
was wrong and is fixed.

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
5. **Cross-border customers**: when a customer in another country is charged your own country's
   VAT and no tax note is set, BillCraft shows a **warning** (it does not block issuing). For an
   Austrian company it cites Art. 7 UStG-Binnenmarktregelung (intra-EU goods), § 3a Abs. 6 and
   § 11 Abs. 1a UStG (reverse charge for services) and § 6 Abs. 1 Z 1, § 7 UStG (export); for a
   German company § 4 Nr. 1 Buchst. b, § 6a, § 3a Abs. 2, § 13b, § 14a and § 6 UStG. Ask: are the
   citations right, and which cases should become blocking?
6. **Rules per country**: the checks follow the company's country and never mix Austrian and
   German rules (see `InvoiceRules` in the store and the table in `INVOICE_COMPLIANCE_PLAN.md`).
   German rules are only partly implemented. Ask the Steuerberatung which German checks are
   missing if German companies are to use BillCraft.

## What BillCraft checks before issue today

For an Austrian company (blocking): seller name, address and UID (or Kleinunternehmer flag);
FN, court and seat for Firmenbuch entities (§ 14 UGB); customer address above EUR 400 gross;
customer UID above EUR 10,000 gross to a business and always for reverse charge or intra-EU
supply; supply date or service period; at least one line; net and tax per rate.

For a German company: the same basic fields, the customer address above EUR 250 gross
(§ 33 UStDV), no EUR 10,000 rule and no Firmenbuch block, and a warning that German rules are
only partly checked.

Warnings (not blocking): cross-border VAT, rules not implemented for the country, and a
retention profile that does not match the company's country.
