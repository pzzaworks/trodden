const queue = [];

/** Queues a receipt; the postman empties the queue every 30 seconds. */
export function receipt(to, cents) {
  queue.push({ to, subject: "Your receipt", cents, tries: 0 });
}

export function postman(send) {
  for (const letter of queue.splice(0)) {
    if (!send(letter) && letter.tries < 4) queue.push({ ...letter, tries: letter.tries + 1 });
  }
}
