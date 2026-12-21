# Working rules

These rules apply to every Claude session in this repo, local or cloud.

## Replies

- Keep every reply short: 4 lines or fewer, with one ask at the end. The founder reads replies on his phone.
- Lead with the result. Use short, plain words.
- Use commas, colons or full stops, not em dashes: the founder does not want them in any text.
- Recommend one path. Do not list options you will not take.
- Only claim what you checked in this session.

## Safety

- Never print, log or commit a secret value. Keys live in the environment, not in files.
- Never force-push or rewrite history. Use ordinary merge commits.
- Ask before you delete real data, for example users' tracking data or backups, GitHub releases,
  tags, issues, or branches you did not create. A deletion cannot be undone.
- Fix bugs by root cause. Reproduce first, then fix.

## Code

- Follow the existing design. Make the minimum change.
- Touch only what the task needs.

## Tracker

The owner keeps this repo's open work in a private tracker (stories and tickets), not in this repo.

- If you have the `storyboard` skill, use it: it says where the tickets are and how to move them.
- If not: put the ticket ID you were given in the PR title (`DW-07: ...`), and the ticket ID with the PR link in
  your final report. The tracker moves the ticket to done when the PR merges.
- Do not add TODO lists or tracker files to this repo.

## Shared skills

Agents may have a shared compliance skill linked locally (not committed). Other skills from github.com/anthropics/knowledge-work-plugins are used only when a task needs them.
