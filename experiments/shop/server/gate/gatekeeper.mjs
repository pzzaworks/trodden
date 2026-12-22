import { readFileSync } from "node:fs";

const { attempts, windowSeconds } = JSON.parse(readFileSync(new URL("../../config/doors.json", import.meta.url)));
const visits = new Map();

/** Lets a signed-in visitor through, at most `attempts` times per window. */
export function gatekeeper(request, response) {
  const badge = request.headers["x-badge"];
  if (!badge) {
    response.writeHead(401).end();
    return false;
  }
  const now = Date.now();
  const recent = (visits.get(badge) ?? []).filter((at) => now - at < windowSeconds * 1000);
  visits.set(badge, [...recent, now]);
  if (recent.length >= attempts) {
    response.writeHead(429).end();
    return false;
  }
  return true;
}
