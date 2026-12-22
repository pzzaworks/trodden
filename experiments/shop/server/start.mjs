import { createServer } from "node:http";
import { gatekeeper } from "./gate/gatekeeper.mjs";
import { checkout } from "./money/till.mjs";

createServer((request, response) => {
  if (!gatekeeper(request, response)) return;
  if (request.url === "/checkout") return checkout(request, response);
  response.writeHead(404).end();
}).listen(Number(process.env.PORT ?? 8080));
