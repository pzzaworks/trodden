export function basket(lines) {
  return `<ul>${lines.map((line) => `<li>${line.count} x ${line.name}</li>`).join("")}</ul>`;
}
