# E-invoicing in BillCraft: ebInterface, XRechnung, Peppol

Plain-language guide, written 2026-12-14. Not legal or tax advice; rules change, check with your
Steuerberatung before relying on a date below.

## The short version

An **e-invoice** is not a PDF. It is a structured XML file that the customer's accounting software
reads without anyone typing it in. BillCraft can write two of these formats and send one of them
over a network:

| What | Is | You need it when |
|---|---|---|
| **ebInterface 6.1** | The Austrian XML invoice format (WKO / AUSTRIAPRO) | You invoice the Austrian federal government (Bund) via e-Rechnung.gv.at, or an Austrian customer such as the ÖBB asks for it |
| **XRechnung 3.0.2** | The German profile of the European norm EN 16931, written as UBL XML | You invoice a German public authority, or a German business customer who wants e-invoices (see dates below) |
| **Peppol** | A delivery network, like e-mail for invoices, with access points and an address book (SMP) | The customer receives invoices over Peppol instead of a portal or e-mail |

ebInterface and XRechnung are **file formats**. Peppol is the **transport**. BillCraft sends
XRechnung files over Peppol.

The printed HTML invoice (Print to PDF in a browser) is still the normal paper/PDF invoice for
customers who do not need an e-invoice.

## Who has to use what (as of December 2026)

**Austria.** Invoices to the federal government have had to be electronic since 1 January 2014,
usually ebInterface uploaded to e-Rechnung.gv.at (Peppol is also accepted there). Between
businesses e-invoices are voluntary; a PDF or paper invoice is fine. The EU's ViDA package brings
mandatory e-invoices for cross-border B2B by 2030.

**Germany.** Every business must be able to **receive** e-invoices since 1 January 2025. Sending
becomes mandatory for domestic B2B invoices from **1 January 2027** for companies with more than
EUR 800,000 turnover in the previous year, and from **1 January 2028** for all. Accepted formats are
EN 16931 formats: XRechnung or ZUGFeRD (PDF with embedded XML). A plain PDF no longer counts after
the transition. Cross-border invoices (for example Vienna to Munich) are currently outside the German
mandate, but a German customer may still ask for XRechnung.

BillCraft writes XRechnung but not ZUGFeRD.

## What BillCraft needs before an XRechnung export

XRechnung is stricter than a printed invoice. Besides the § 11 UStG fields it needs:

- **Your company** (party `seller`): name, address, UID, **phone**, e-mail, **IBAN**, and your
  Peppol id (scheme and participant id, for example `9930` + your UID).
- **The customer** (party with the invoice's id): name, address, a **buyer reference** and their
  Peppol id. For a German authority the buyer reference is the **Leitweg-ID** they give you
  (for example `04011000-12345-03`); for a business it is whatever reference they ask for.

CLI example (mock data), once for your company and once per invoice, then export:

```powershell
billcraft party seller "Joe Mocky e.U." "Gasse 2" Wien 1090 AT office@mocky.example `
  --vat-id ATU12345678 --phone "+43 1 2345678" --iban AT611904300234573201 `
  --peppol-scheme 9915 --peppol-id ATU12345678
billcraft party D-7 "Hannes Mockinger GmbH" "Hauptstr. 1" Berlin 10115 DE ap@mockinger.example `
  --buyer-reference 04011000-12345-03 --peppol-scheme 0204 --peppol-id 04011000-12345-03
billcraft issue D-7
billcraft export-xrechnung RE-2026-00007
```

In the app: the company and customer sections of the draft. A missing value is an error that
names it; nothing is guessed.

## Invoices and Storno

- An issued invoice exports as a UBL **Invoice** (type 380).
- A **Storno** exports as a UBL **CreditNote** (type 381) with positive amounts and a reference
  to the invoice it cancels (number and date). The refund goes to the customer's IBAN when the
  invoice has one. ebInterface exports a Storno as a CreditMemo.
- Discount lines (negative prices, for example from DealCraft quotes) are written as a positive
  price with a negative quantity, because EN 16931 does not allow a negative item price.

## How we know the files are right

- ebInterface exports are checked against the official 6.1 XSD
  (`scripts/validate-ebinterface.py`).
- XRechnung exports are checked with the official **KoSIT validator** 1.6.3 and the XRechnung
  3.0.2 configuration of 2026-08-31. Fixtures: a standard invoice, reverse charge, gross prices,
  an invoice with a discount line, and its Storno as a CreditNote. Run
  `scripts/fetch-kosit-validator.ps1`, then `cargo test -p billcraft-store -- --ignored`.

## Peppol: what is and is not proven

`billcraft peppol-send <number>` wraps the XRechnung in an SBDH envelope with the Peppol document
type (Invoice or CreditNote), looks the receiver up in the SMP, and posts one signed AS4 message,
but only when `BILLCRAFT_AP_CERT`, `BILLCRAFT_AP_KEY` and `BILLCRAFT_SMP_URL` are set. Without
them the package is prepared and nothing is sent.

Not proven yet: a live receipt from the OpenPeppol testbed. BillCraft is not an access point
(no registration, no inbound invoices). Most small firms send through a rented Peppol service
instead; see `mcp-central-docs` `projects/craft-fleet-expansion/PEPPOL.md`.

## Sources

- WKO, E-Rechnung: https://wko.at/e-Rechnung
- WKO, Was ist ebInterface: https://www.wko.at/noe/netzwerke/was-ist-ebinterface
- European Commission, eInvoicing in Austria:
  https://ec.europa.eu/digital-building-blocks/sites/spaces/DIGITAL/pages/467108876/eInvoicing+in+Austria
- DATEV, E-Rechnung ab 2027:
  https://www.datev.de/web/de/unternehmen/loesungen/themen-im-fokus/aktuelle-themen-fuer-unternehmen/e-rechnung-ab-2027
- KoSIT validator: https://github.com/itplr-kosit/validator
