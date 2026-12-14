# BillCraft — AGENTS.md

Local-first sovereign invoicing, subscription recurring billing, and European e-invoicing engine.

## Crates

- `crates/billcraft-store`: Pure SQLite database layer (`Invoices`, `Subscriptions`, `Customers`).
- `crates/billcraft-core`: ebInterface 6.1 XML, SEPA Direct Debit pain.008 XML, recurring billing engine.
- `crates/billcraft-mcp`: Stdio JSON-RPC FastMCP server & CLI binary (`billcraft`).
- `crates/billcraft-app`: Native desktop GUI executable (`billcraft-app`) via `egui 0.37`.

## Bus Events

- Inbound: `contract.signed` (ContractCraft), `timesheet.approved` (TeamCraft), `quote.accepted` (DealCraft)
- Outbound: `invoice.issued`, `invoice.paid`, `invoice.overdue`

## Smoke Test

```powershell
.\start.ps1 -Smoke
```


## Documentation preservation and hooks

On 2026-11-20 a README "standardization" sweep across the fleet deleted project descriptions,
status sections and user warnings in nine repos. Full rules:
`mcp-central-docs/standards/CONTENT_PRESERVATION_STANDARD.md`.

- Applying any standard or template restructures; it never deletes. Move content (within the file
  or to `docs/` with a link), do not drop it. Never remove what the project is, what it is based on,
  its status (what works, what does not, what is not built) or warnings to users.
- Remove content only when Sandra explicitly asks for that removal, in this repo.
- Never add claims you have not verified (release downloads, versions, test counts, features).
- Only standards with `status: active` may be applied across repos. A change across several repos is
  done on one repo first and approved by Sandra; its commits name the tool and carry a `Sweep-Id:` line.
- `.githooks/commit-msg` blocks a commit that deletes a Markdown file, removes 20% of its lines
  (15 or more) or removes 3 or more headings. A removal Sandra asked for passes with
  `Docs-Removal-Approved: <who and why>` in the message. Enable once per clone:
  `git config core.hooksPath .githooks`. Never use `--no-verify`; if a hook blocks you, stop and ask.

## Line endings and branches

- LF line endings only, in every file. CRLF/LF mismatches trip the commit hooks; check
  `.gitattributes` before adding a new file type.
- One trunk: work on `main`. No leftover agent branches or WIP branches; merge or delete a
  short-lived branch in the same session that made it.
- Agent commits name the agent, its model and the IDE or surface it ran from, have a description
  body, and carry a noreply `Co-authored-by:` line.
