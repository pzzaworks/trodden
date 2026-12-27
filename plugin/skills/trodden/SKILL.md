---
name: trodden
description: Use when the user points back to earlier work in this project, such as "where were we", "why is it done this way" or "did we try that before", or when a task needs files you cannot place yet. Looks up what earlier agent sessions here found out, decided and gave up on.
---

# Trodden

Earlier sessions in this project left logs, and `trodden` reads them. Use plain English words from the code for the search, whatever language the user writes in.

- `trodden trail <words>` shows the earlier talks that hold all of these words: what was asked, what changed, and what it ended with. Without words, it shows the latest five.
- `trodden decisions` lists what was settled here, the newest last. With `--dropped` it lists what was tried and given up.
- `trodden map <words>` names the few files that fit these words best, with the names in them.

Start with one or two words, and add more when too much comes back. What you find was true when it was written, so check it against the code before you build on it. When it answers the user's question, say which day it is from.

If the command is not found, tell the user that the plugin needs the program, and point to https://trodden.pzza.works/guide.
