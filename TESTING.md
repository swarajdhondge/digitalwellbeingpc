# Testing Pulse

Test each part at the cheapest level that proves it.

- Pure logic and mappings: unit tests, every case.
- Each real system path (install, alert, tray, service, update): one end-to-end check on that system.
- No test for coverage's sake, and no duplicates.

## The layers

| Layer | What | When it runs |
|---|---|---|
| Unit and integration | `cargo test --workspace --locked`: the rules, the data store, the door calls through a real service, the texts, the update checks | Every PR (CI, on Linux) |
| System tests | Tests marked `#[ignore]`: they need a real desktop session, a second user account with `sudo`, a clean machine, or a second PC. Run them with `cargo test --workspace --locked -- --ignored` on a machine you can spare | By hand, before a release |
| Install checks | The real installer on a clean virtual machine of each system: install, first start, alerts, update, uninstall, nothing left behind | By the maintainer, before a release |

## How to run

```sh
cargo test --workspace --locked                      # everything that runs anywhere
cargo test -p pulse-core --locked                    # one crate
cargo test -p pulse-service --locked -- controls     # tests whose name has "controls"
```

Tests make their own data folders (under `tmp/` in the repository) and never touch your real Pulse data.
The tests of the system parts (`pulse-sys-windows`, `pulse-sys-macos`, `pulse-sys-linux`) build only on their own
system. The rest of the workspace builds and tests on all three.

## Tables

The counting rules, the limit and break rules and the insight rules are tested with plain-text tables in
`crates/pulse-core/tests/tables/`, `rules-tables/` and `insights-tables/`. Each file is one case: the events or rows
that come in and the numbers that must come out. Each folder has a `README.md` that describes the format. To add a case,
copy a file and change the numbers.

## What each part needs

| Component | What can break | Proof |
|---|---|---|
| Screen time counting | Idle or media handling, double counting, day and clock changes | `pulse-core` counting tables and `ported` tests |
| Limits, breaks, bedtime, focus, goals | An alert at the wrong time, a limit that does not hold | `pulse-core` rules tables, `pulse-service` `controls` tests |
| Insights and reports | Totals that disagree, a wrong finding | `pulse-core` insight and report tables |
| Data file | Corrupt or lost rows, plain text on disk, a lost key | `pulse-store` tests |
| Import of Pulse 2.x data | Lost or doubled days | `pulse-store` import tests |
| The door (local API) | A call that answers differently from the spec | `pulse-types` door examples, `pulse-service` tests against `spec/door.md` |
| Command line and MCP | Wrong output, changed data | `pulse-cli` tests |
| Updates | An update that is not checked, a bad signature accepted | `pulse-update` tests |
| Family mode and PIN | A limit that a child can lift | `pulse-service` family tests |
| Texts | A missing key, a broken placeholder | `pulse-texts` tests |
| Tray, alerts, start at login, installers | Not covered by unit tests | Install checks on each system |
| Look of the pages (light and dark) | Layout or colour drift | Compare with the README screenshots |

## Before a release

1. CI is green on the release branch.
2. Run the system tests (`-- --ignored`) on each system.
3. Install the real packages on a clean machine of each system: first start, a few minutes of use, an alert,
   an update from the previous version, and the uninstall. Check that old Pulse 2.x data is imported on Windows.
4. Fix every failure, or write down why it is not a bug.
