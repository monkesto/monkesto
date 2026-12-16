# Expense discovery

Gentry's local church workflow is the first target. Use the Conference report to anticipate what Expense may need to support later. See the [File design](file.md) for supporting documents.

## Gentry check requests

- A requester can seek reimbursement or ask the church to pay a vendor directly. One check request has one payee and up to nine invoice lines, potentially across different accounts. The form captures the request and due dates, delivery details, and invoice number, date, amount, account, and project. The instructions say to supply accounting details when known. [Check request form](https://drive.google.com/file/d/1x9GEkehim80cFdsF-l8MsrWGtsNWvwG1/view) · [Form instructions](https://drive.google.com/file/d/1Q7RcFp63Ji5mEelACqqN0KEkrWkNVen5/view)
- The requester attaches receipts or invoices and gives the form to a department leader for approval before treasury writes the check. Department leaders may approve their own requests. The cover letter calls for forwarding the request within 60 days of the receipt or invoice and describes weekly processing. Special projects can require a second signature, and the approval list records treasury final approvers and exceptions. [Process cover letter](https://docs.google.com/document/d/1ZFn5wskSegoxnx2UYrLjkRKgtC2nw5S7/edit) · [Approval listing](https://docs.google.com/spreadsheets/d/1SSiGHqogo5ILpxMwwtTnTf74GxKxs11R/edit)
- The [Check prototype](../../check/DESIGN.md) implements public intake with supporting files, one fund per request, fund approval, and confirmation that a physical check was written. The paper form's multi-account lines are a Gentry requirement to validate against practice. Monkesto's [Payment design](payment.md) already describes one payee and several accounting lines.

**Open question.** Who approves a request with lines charged to accounts that have different approvers?

## Conference pastor's monthly report

Pastor Alex sent a blank 2026 template and a completed example. The workbook combines a daily ministry log, leave and attendance reporting, baptisms and deaths, expense claims, and payroll's office-use fields. Expense is relevant to the financial portion. [Alex's December 2 email](https://mail.google.com/mail/u/?authuser=ryan.hiebert%40gentryadventist.org#all/1a2381e95c18d9b4)

- The financial portion distinguishes regular district mileage from preapproved out-of-district travel and records items such as tolls, airfare, lodging, and per diem. That suggests leaving room for claims expressed in miles or days alongside fixed amounts.
- The reporting period groups claims into a monthly payroll submission. The template instructs pastors to send the Excel report and PDF receipts to payroll. Payroll has its own categories and accounting codes. [Conference workbook and example attached to Alex's email](https://mail.google.com/mail/u/?authuser=ryan.hiebert%40gentryadventist.org#all/1a2381e95c18d9b4)

**Open question.** Can Conference payroll accept the expense portion separately, or does it need the full pastor's workbook?
