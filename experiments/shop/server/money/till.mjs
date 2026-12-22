import { receipt } from "../post/courier.mjs";

const VAT = 0.18;

/** Totals in cents, tax included. */
export function total(lines) {
  const net = lines.reduce((sum, line) => sum + line.cents * line.count, 0);
  return Math.round(net * (1 + VAT));
}

export function checkout(request, response) {
  const body = [];
  request.on("data", (chunk) => body.push(chunk)).on("end", () => {
    const order = JSON.parse(Buffer.concat(body));
    const cents = total(order.lines);
    receipt(order.email, cents);
    response.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify({ cents }));
  });
}
