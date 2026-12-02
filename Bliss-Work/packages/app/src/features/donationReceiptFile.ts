import type { BillingDonationReceiptDTO } from "@taskboard/shared";

/**
 * Client-side donation receipt: a small standalone HTML file built from the backend's receipt record
 * (GET /donations/{id}/receipt). No dependency, no network. The document is a record of a payment the backend
 * has already verified; the browser never decides what it says.
 */

const escapeHtml = (value: string): string =>
  value.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c] ?? c);

function money(amountMinor: number, currency: string): string {
  try {
    return new Intl.NumberFormat("en-US", { style: "currency", currency }).format(amountMinor / 100);
  } catch {
    return `${(amountMinor / 100).toFixed(2)} ${currency}`;
  }
}

function when(iso: string | null): string {
  const date = iso ? new Date(iso) : null;
  if (!date || Number.isNaN(date.getTime())) return "";
  return date.toISOString().replace("T", " ").replace(/\.\d+Z$/, " UTC").replace(/Z$/, " UTC");
}

/** Label/value rows in display order; empty values are dropped. */
export function receiptRows(receipt: BillingDonationReceiptDTO): [string, string][] {
  const rows: [string, string | null | undefined][] = [
    ["Receipt number", receipt.receiptNumber],
    ["Status", receipt.status === "completed" ? "Successful" : receipt.status.replace(/_/g, " ")],
    ["Amount", money(receipt.amountMinor, receipt.currency)],
    [
      "Amount refunded",
      receipt.amountRefundedMinor > 0 ? money(receipt.amountRefundedMinor, receipt.currency) : null,
    ],
    ["Date paid", when(receipt.paidAt)],
    ["Transaction reference", receipt.transactionReference],
    ["Donor", receipt.donor.name],
    ["Donor email", receipt.donor.email],
    ["Organization", receipt.organizationName],
    ["Issued by", receipt.issuer],
  ];
  return rows.filter((row): row is [string, string] => Boolean(row[1]));
}

export function buildReceiptHtml(receipt: BillingDonationReceiptDTO): string {
  const body = receiptRows(receipt)
    .map(([label, value]) => `<tr><th scope="row">${escapeHtml(label)}</th><td>${escapeHtml(value)}</td></tr>`)
    .join("\n");
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Donation receipt ${escapeHtml(receipt.receiptNumber)}</title>
<style>
body{font:15px/1.5 system-ui,sans-serif;max-width:560px;margin:40px auto;padding:0 16px;color:#111}
h1{font-size:20px}table{width:100%;border-collapse:collapse}
th,td{text-align:left;padding:8px 0;border-bottom:1px solid #ddd;vertical-align:top}th{width:40%;color:#555;font-weight:500}
</style>
</head>
<body>
<h1>Donation receipt</h1>
<table>
${body}
</table>
</body>
</html>
`;
}

export function receiptFileName(receipt: BillingDonationReceiptDTO): string {
  const safe = receipt.receiptNumber.replace(/[^A-Za-z0-9._-]+/g, "_").slice(0, 64) || receipt.donationId;
  return `blisswork-donation-receipt-${safe}.html`;
}

/** Triggers a browser download of the receipt. Returns the file name used. */
export function downloadReceipt(receipt: BillingDonationReceiptDTO): string {
  const blob = new Blob([buildReceiptHtml(receipt)], { type: "text/html;charset=utf-8" });
  const url = URL.createObjectURL(blob);
  const name = receiptFileName(receipt);
  const link = document.createElement("a");
  link.href = url;
  link.download = name;
  link.rel = "noopener";
  document.body.appendChild(link);
  link.click();
  link.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 10_000);
  return name;
}
