# The door

Status: written, then changed by a review. Door version 1 is not released yet, so those changes need no new door version. Proposed names and paths are marked "to confirm in an earlier step".

The door is the local API of the service. Every face goes through it: the tray, the main screen, the command
line, MCP, dashboards and tools. The helper uses it too. This file fixes the door for both run modes and all four
systems. The Rust types in `crates/pulse-types` are the same thing in code. The test in
`crates/pulse-types/tests/door_examples.rs` reads this file and proves that the two cannot drift.

How to read it. Sections A to D set the rules of the door. Section E lists every call and every event, each with one
JSON example. Section F fixes time and identity. Section G is the privacy rule. Section H is the intent table: it
shows which calls serve which face.

Words as in the plan: **service**, **helper**, **face**, **door**, **system part**. A **call** is a request that
gets one answer. An **event** is a message that the service sends to a subscriber. A **command** is a message that
the service sends to the helper.

## A. Transport

One door per run mode. Windows uses a named pipe. macOS and Linux use a Unix socket.

| | Windows | macOS | Linux |
|---|---------|-------|-------|
| User mode | `\\.\pipe\pulse3-user-<SID>` | `~/Library/Application Support/Pulse/pulse3.sock` | `~/.local/share/pulse/pulse3.sock` |
| System mode | `\\.\pipe\pulse3-system` | `/Library/Application Support/Pulse/run/pulse3.sock` | `/var/opt/pulse/run/pulse3.sock` |

All six names are proposals. They are to confirm in. They follow the folders of.

- In user mode, `<SID>` is the Windows SID text of the user. It is only a name. It never appears in a message.
- In system mode on macOS and Linux, the socket sits in a `run` folder inside the data folder. The data folder
  allows only "enter" for other users (mode 0711). The `run` folder is open to all users (mode 0755). The files
  of the data folder stay private to root (mode 0600). an earlier step proves this on macOS.
- User mode: only this user may open the door. Windows: the pipe access list names only this user and SYSTEM, and
  remote clients are refused. macOS and Linux: the folder is mode 0700 and the socket is mode 0600.
- System mode: every user of the PC may open the door. The service reads who calls (section C) and gives each
  caller only that user's data. On Windows the system pipe refuses remote clients too.
- The service makes the pipe with "first instance" set, so no other program can take its name. A client checks the
  server: in user mode it must run as the same user, in system mode as SYSTEM or root.
- A stale socket file is removed at service start, only if no service answers on it.

Messages:

- JSON-RPC 2.0. UTF-8. One JSON object per line, ended by one line feed (`\n`). No batch arrays.
- One line is at most `MAX_LINE_BYTES` = 1048576 bytes (1 MB). A longer line gets `invalid_request`, and the
  service closes the connection.
- Every `params` is a JSON object, also when it is empty (`{}`). Every `result` is a JSON object.
- The service answers the calls of one connection in the order it received them. Events may come between answers.
- A message with no `id` is a notification. Events and commands are notifications. They get no JSON-RPC answer.

Constants of the door (the test checks these numbers against the code):

| Name | Value | Meaning |
|------|-------|---------|
| `DOOR_VERSION` | 1 | the door version of this build |
| `MAX_LINE_BYTES` | 1048576 | the longest line |
| `EVENT_BUFFER` | 256 | events that wait for one subscriber |
| `CONFIRM_EXPIRY_SECONDS` | 300 | how long a confirm request waits |
| `USAGE_CHANGED_MIN_INTERVAL_MS` | 5000 | the shortest time between two `usage.changed` events |
| `MAX_RANGE_DAYS` | 366 | the longest range of days in a read call |

Limits of the connections (security review H3 and M2; the numbers are in `crates/pulse-service/src/conn.rs` and `msg.rs`):

- At most 128 connections are open at once (`MAX_OPEN`). When the limit is reached, the oldest connection that has not sent a whole
  line is closed, so a new client gets in. In user mode a new client is refused when every connection has spoken. In system mode
  the oldest connection of the user who has the most connections is closed instead, so a user or a helper that comes new is never
  refused.
- System mode: one user has at most 16 open connections (`MAX_OPEN_PER_USER`; the user is the one that the system gave for the
  connection). The 17th connection of a user closes that user's oldest one, so one user cannot use up the places of the others,
  and a helper that comes back always gets in.
- The lines that wait for the service are bounded: at most 64 lines for one connection (`MAX_QUEUED_LINES_PER_CONN`) and 64 MiB
  for all connections together (`MAX_QUEUED_BYTES`). A line over the limit is not queued. The client gets `busy` with
  `retry_after_ms` 100 (the `id` of the request, or null) and the connection stays open.

## B. Versioning and the first call

The first call on every connection is `hello`. It carries `door_version` (an integer, it starts at 1), the client
kind and the version of the client program.

Client kinds: `tray`, `screen`, `cli`, `mcp`, `dashboard`, `helper`, `tool`.

- The answer holds the newest `door_version` of the service, the service version, the run mode and the caller
  that the service recognised (section C).
- The service answers door version N and N-1. In door version 1 this means only 1.
- The service refuses a door version that is higher than its own, lower than N-1, or zero. The error is
  `door_version_not_supported`. Its data lists the supported versions. The connection stays open, so the client
  may try `hello` again with another version.
- A client kind that is not in the list is refused with `bad_params`.
- The version of the client program (`client_version`) is for support and for the "who is connected" view. It is
  not a reason to refuse. The service never writes it with any usage data.
- Any call before `hello` gets `hello_required`. A second `hello` on one connection gets `bad_params` with the
  reason `already_said_hello`.
- A connection uses the door version that the client named in `hello`.

The rule for change:

1. Inside one door version, a field may be added. A new field in a result or an event is always an addition.
   A new field in a request is always optional.
2. A removed field, a changed meaning, a changed type or a new required field needs a new door version.
3. When a new door version starts, the service keeps the old one working for one major release.
4. A face must ignore the fields and the words that it does not know. During an update, a tray of release N can
   talk to a service of release N+1, and it must not fail on a new field. The Rust types do this in every normal
   build. A test build with the Cargo feature `strict` refuses unknown fields, so a typo in an example of this file
   is found. The tests of `pulse-types` run once in each way.
5. A new value for a list of words (alert kinds, capability items, topics, error codes) is an addition. Every
   word list of the Rust types has the value `Unknown`: a word that the build does not know reads as `Unknown`,
   and the face shows nothing for it. A service that gets `Unknown` in a request refuses it with `bad_params`.

How optional fields are written:

- In a request, an optional field may be left out. Left out means "no value".
- In a result or an event, an optional field is always there. It holds `null` when it has no value. A reader
  accepts both.

## C. Callers

The service decides who is calling. The decision never comes from a field of the message.

| Caller | How the service knows it | Built in |
|--------|-------------------------|----------|
| `os_user` | It reads the OS user from the pipe or socket itself. | stage 1 |
| `pin_session` | A parent typed the PIN (`pin.open`). The session is bound to one user and one connection. | stage 5 |
| `linked_device` | Another PC that linked with this one proved a key. | stage 6 |
| `read_key` | A read-only key for dashboards and scripts, bound to one user. | stage 6 |
| `helper` | The helper that the service started, proven by a one-time start token. | stage 1 |

- **os_user.** Windows: the service impersonates the client of the pipe and reads the token. macOS: `getpeereid`.
  Linux: `SO_PEERCRED`. The service maps the system id of the user to a Pulse user id (a UUID). The system id is
  the SID on Windows, the GeneratedUID on macOS, and the uid plus the user name on Linux. It is never the bare uid,
  because a uid can be used again for a new user, who would then get the data of the old one. In user mode, the OS
  user must be the user that runs the service. In system mode, the service creates the mapping the first time it
  sees a user. The caller also shows `admin`. **Admin** means an elevated token on Windows, and uid 0 on macOS
  and Linux. The word has no other meaning in this file.
- **pin_session.** In family mode a parent opens a session with the PIN. The session is bound to the user that it
  controls. It keeps the OS user identity of the connection. It is built: `pin.open` changes the caller of the
  connection that typed the PIN, `pin.close` changes it back, and the session ends by itself after the unlock time (`family.set` `unlock_minutes`, 10 minutes by default) after `pin.open`, whatever the
  calls on the connection (`pin.open` has the rest). The caller `pin_session` is never read from a message.
- **linked_device.** A linked PC acts for the one user it is linked to. It may read and use the few remote
  controls (section E.3). It is stage 6.
- **read_key.** A key made by the person, shown once. It may only read. It reaches the door over the HTTP bridge
  (section E.7). It is stage 6.
- **helper.** The helper proves itself in `helper.hello` with its `proof`. There are two proofs:
  1. `start_token`. The service creates a random start token for each helper that it starts itself. The token is
     256 bits, works once, works for 60 seconds, and is tied to the session. The service passes it in the
     environment of the helper process, never on the command line.
  2. `peer`. Used where the service cannot start a helper in a desktop session. The helper is started by the
     system (launchd or systemd), and the service checks the program on the other end of the socket. The peer user
     id must be the owner of the session. The peer program must sit in the root-owned program folder (Linux:
     `/proc/<pid>/exe`; macOS: the audit token of the peer plus its code signature).
  What the service checks for `peer` (`crates/pulse-service/src/peer.rs`): the user of the connection is not root and
  is the owner of the session (the session number that the helper tells is the uid on Linux; on macOS the user also owns
  `/dev/console`); the program of the process on the other end, as the system tells it, sits inside the program folder of
  Pulse; and that file and folder belong to root and nobody else may write them. The user id alone is never enough: a copy of
  the helper in a folder that the user may write runs with the right user id, and is refused (`not_allowed`, reasons
  `peer_program_outside`, `peer_program_not_closed`). The code signature of the peer on macOS is added by.
  The helper calls `hello` (client kind `helper`) and then `helper.hello`. In both proofs the service also checks
  that the OS user of the connection is the user of that session. After a good `helper.hello`, the connection is
  a `helper` connection. Before it, the connection is an `os_user` connection. Which system uses which proof is in
  the table of section E.6. The tokens and the peer checks are to confirm in.
- **Stage 1 builds only `os_user` and `helper`.** The others are specified here so that adding them changes no
  existing call. A call that lists `pin_session`, `linked_device` or `read_key` simply never sees them in stage 1.
- Every read call is bound to the user of the caller. No call takes a user parameter, except one: a read call may take
  the optional field `person`, the Pulse id of a person of flag 2 (a family member) that a family link gives the
  caller's own person (`spec/linking.md` 11.4). Any other value, and any use of `person` on a call that is not a read,
  gets `not_allowed`. The field is optional, so every existing caller is unchanged (rule B.1). A parent in a PIN session
  reads and changes the data of the child that the session is bound to. A linked device and a read key are bound
  the same way.

**Family lock.** Every call has a line `Family lock: yes` or `no`. When family mode is on, an `os_user` caller
(the child) may not use a call with `Family lock: yes`. The service answers `pin_required`. A `pin_session` caller
may. When family mode is off, the lock has no effect. Family mode is stage 5.

The lock is applied once, where every call of every connection passes, before the call runs. So it holds for the faces, for the
`pulse` command, for a `tool` in developer mode and for any program that the child writes: they are all `os_user`. An `mcp`
change is not stopped by the lock: it waits for a confirm (section E.4) and `confirm.answer` has the lock, so the child cannot
approve what an AI asked for. The parent answers in the screen, in a PIN session. The answer of the tray menu is refused in
family mode (`pin_required`), because the tray menu has no PIN. One exception to "every call with `Family lock: yes`":
a `settings.set` that holds only the notes of the window itself (`window_state`, `first_run_completed`,
`close_to_tray_hint_shown`, `import_notice_closed`) is not locked. They are not rules, and the screen writes them without a
person at the keys. Any other field in the call brings the lock back. A read call is never locked: the child sees every rule.

**Client kinds.** The caller says who it is. The client kind says which program it is. The service applies both.

| Client kind | Session, read and events calls | Change calls | `confirm.answer` | `service.stop` | Helper calls |
|-------------|--------------------------------|--------------|------------------|----------------|--------------|
| `tray` | yes | yes | yes | yes | no |
| `screen` | yes | yes | yes | no | no |
| `cli` | yes | yes | yes, only with `input` = `typed` | yes | no |
| `mcp` | yes | no: returns `needs_confirm` | no | no | no |
| `dashboard` | yes | no | no | no | no |
| `tool` | yes | no (see developer mode, section E.7) | no | no | no |
| `helper` | `hello` only | no | no | no | yes |

An `mcp` client never changes anything directly (section E.4). A `dashboard` client is also held by the forwarder
(section E.7). A `tool` is any other program. Developer mode (stage 6) can let a `tool` use change calls.

**Honest limit.** All programs of one user are the same `os_user` for the service. The client kind is a promise
of the program. It stops the faces of Pulse and an AI that works through `pulse mcp`. It does not stop a person
who writes their own program. Stage 5 adds the PIN session so that a child cannot do this. The line "an AI
never confirms its own change" holds for every tool of Pulse. It cannot hold against a program that lies about
its kind.

## D. Errors

A failed call gets a JSON-RPC error object. It has `code` (a number), `name` (the stable word), `message` (a
plain sentence) and, for some errors, `data`. A program uses the `name`. The `message` is for people. The
service may add detail after the plain message.

| Code | Name | When | Plain message | `data` |
|------|------|------|---------------|--------|
| -32700 | `parse_error` | The line is not valid JSON. | The message is not valid JSON. | none |
| -32600 | `invalid_request` | The JSON is not a JSON-RPC 2.0 request, or the line is too long. | The message is not a valid JSON-RPC 2.0 request. | none |
| -32601 | `unknown_method` | The call does not exist, or does not exist in this door version. | This call does not exist. | none |
| -32602 | `bad_params` | A parameter is missing, has the wrong type, or is out of range. | The parameters are wrong. | `reason` |
| -32603 | `internal` | The service had a fault. Nothing was changed. | Pulse had an internal error. Nothing was changed. | none |
| -32001 | `not_allowed` | The caller or the client kind may not use this call. | This caller may not use this call. | `reason` |
| -32002 | `needs_confirm` | An `mcp` client asked for a change. Nothing changed yet. | A person must confirm this change first. | `confirm_id`, `summary`, `expires_at` |
| -32003 | `door_version_not_supported` | `hello` named a door version that the service does not answer. | This door version is not supported. | `supported_door_versions` |
| -32004 | `not_available` | This PC cannot do it. The system part says no. | This is not available on this PC. | `capability` |
| -32005 | `busy` | The service cannot take the call now. | The service is busy. Try again. | `retry_after_ms` |
| -32006 | `data_not_ready` | An import of old data is running, or a restore of a backup runs. | The data is not ready yet. An import is running. | none |
| -32007 | `pin_required` | Family mode is on and the call needs a PIN session. | The parent's PIN is needed for this change. | none |
| -32008 | `hello_required` | A call came before `hello`. | Call hello first on this connection. | none |
| -32009 | `unknown_confirm` | The confirm id does not exist, or the request has closed. | This confirm request does not exist or has closed. | none |
| -32010 | `code_wrong` | `link.accept`: the code did not match (the other PC refused it), or `link.start` was refused by the family rule. The code is dead. | The code did not match. It is dead now. | none |
| -32011 | `code_expired` | `link.accept`: no PC shows a code that is still good (it ended after 10 minutes, or nobody started one). | The code is too old, or no PC shows it. | none |
| -32012 | `no_way` | `link.start` or `link.accept`: no way is on that can reach the other PC, or the other PC did not answer in 30 seconds. | No way to reach the other PC is on. | none |
| -32013 | `link_limit` | A group holds at most 10 PCs. | One group holds 10 PCs at most. | none |

- `needs_confirm` is an error object, not a result. It is not a failure: it tells the AI what happens next.
- `not_available` always names the `capability` item of the system part (section E.1, `capabilities.get`). A call
  that needs a system part that says `no` returns it, and never returns an empty result.
- While `data_not_ready` holds, `hello`, `status.get`, `capabilities.get`, `door.describe`, `events.subscribe`,
  `import.state` and `service.stop` still work. Every other call returns `data_not_ready`. The `import.progress` event tells
  how far the import is.
  The same holds while a restore runs (`backup.restore`): from the check of the backup to the end of the swap.
  The restore ends with the answer of `backup.restore`, and then `rules.changed`, `settings.changed` and `usage.changed`.
- A read call never returns "no data" when it means "the helper is missing". Section E.5 describes
  `helper.missing`. A rule treats a missing helper as a rule state.

The one example of an error is the `needs_confirm` answer of an `mcp` client:

Example: error response
```json
{
  "jsonrpc": "2.0",
  "id": 7,
  "error": {
    "code": -32002,
    "name": "needs_confirm",
    "message": "A person must confirm this change first.",
    "data": {
      "confirm_id": "c7d2f0aa51e84b3f9a6c",
      "summary": "Set a limit of 60 minutes a day for Discord, and warn when it is reached.",
      "expires_at": { "utc_ms": 1797150900000, "offset_min": 60 }
    }
  }
}
```

## E. The calls

Each call below has: its name, the callers that may use it, the family lock, its parameters, its result, its
errors and one example of a request and one of an answer. Each event has one example.

Rules for every call:

- Every call may also return `invalid_request`, `hello_required`, `not_allowed`, `pin_required`, `busy`,
  `data_not_ready` and `internal`. The lists below name only the errors that are special to a call.
- A call that needs a capability that this PC lacks returns `not_available` with the capability item.
- A change call that an `mcp` client makes returns `needs_confirm`. Section E.4 tells how.
- Calls use the user of the caller (section C). No call has a `user` parameter.
- **Order.** On one connection, the answer to a change call comes before the event that the change causes
  (`rules.changed`, `settings.changed`). The caller reads the new value from the answer, and the event confirms it.
- Days are local dates, times are stamps (section F). A range of days has `from` and `to`, both days are in the
  range, and `from` must not be after `to`. The longest range is `MAX_RANGE_DAYS` days. A longer range gets
  `bad_params`.
- The examples use one user, `4f1c2b7e-9a3d-4e58-8c61-0d2f7a9b3e10`, and the local time zone UTC+1 (offset 60).

### E.1 Session calls: hello, status, capabilities

#### `hello`

Callers: os_user, pin_session, linked_device, read_key, helper
Family lock: no

- Parameters: `door_version` (integer), `client` (a client kind), `client_version` (text).
- Result: `door_version` (the newest of the service), `service_version`, `run_mode` (`user` or `system`),
  `caller` with `kind`, `user` (the Pulse user id, or null for a system account) and `admin`.
- Errors: `door_version_not_supported`, `bad_params`.

Example: hello request
```json
{ "jsonrpc": "2.0", "id": 1, "method": "hello",
  "params": { "door_version": 1, "client": "tray", "client_version": "3.0.0" } }
```

Example: hello response
```json
{ "jsonrpc": "2.0", "id": 1,
  "result": { "door_version": 1, "service_version": "3.0.0", "run_mode": "user",
    "caller": { "kind": "os_user", "user": "4f1c2b7e-9a3d-4e58-8c61-0d2f7a9b3e10", "admin": false } } }
```

#### `status.get`

Callers: os_user, pin_session, linked_device, read_key
Family lock: no

- Parameters: none.
- Result: `state` (`starting`, `importing`, `running`, `stopping` or `key_lost`), `service_version`, `door_version`,
  `run_mode`, `data_folder`, `started_at`, `last_saved` (the latest "last seen" write of any tracker, or null),
  `trackers` (one entry for each of `screen_time`, `app_usage` and `sound`, each with `state` `ok`, `stale`,
  `error` or `off`, `last_seen` and `last_error`) and `helpers` (one entry for each desktop session that has
  a helper or should have one: `session_id`, `user`, `present`, `since`) and `family` (an earlier step: family mode as this
  connection sees it, `null` while the state is `key_lost`; fields below).
- `family`: `on` (family mode is on for this user), `light` (the light version: family mode cannot hold, `family.set` is refused),
  `child_is_admin` (full install, family mode off, and the account of the caller is an administrator: it cannot hold on this
  account), `pin_session` (this connection is a PIN session), `wait_seconds` (after many wrong PINs: the seconds until the next
  try; 0 when none) and `unlock_minutes` (how long a PIN session lasts after the PIN: 5, 10, 30, or 0 for "until I lock it"; 10 by default).
- `tracking` (2.x `ScreenViewModel.TrackingState`): what the screen time counter does now. `active` (counting), `idle` (past the
  idle time and nothing keeps the time running) or `paused` (the screen is locked, the PC sleeps or the person is signed out).
  `null` while nothing is counted: no helper in the session, or the state is `key_lost`. A face that opens in the middle of a
  session reads it here and then follows `session.changed`.
- `key_lost`: the data file exists and no key file opens it (data-format 2.6). The service stays up and
  keeps the door. Only `hello`, `status.get`, `events.subscribe` and `service.stop` answer. Every other call answers
  `data_not_ready`. Nothing is tracked and nothing is written. The screen shows the "key file lost" state. What the person
  can do next is the product text of stage 2 or 5.
- A tracker is `stale` when it has not reported for more than three times its normal period.
- `last_error` is a short fault text. It never holds an app name, a site or a time of use (section G).
- `helpers` lists only the sessions of the caller's user. In system mode a caller never sees the sessions of
  another user.

Example: status.get request
```json
{ "jsonrpc": "2.0", "id": 2, "method": "status.get", "params": {} }
```

Example: status.get response
```json
{ "jsonrpc": "2.0", "id": 2,
  "result": { "state": "running", "service_version": "3.0.0", "door_version": 1, "run_mode": "user",
    "data_folder": "C:\\Users\\anna\\AppData\\Local\\Pulse3",
    "started_at": { "utc_ms": 1797145200000, "offset_min": 60 }, "last_saved": { "utc_ms": 1797150540000, "offset_min": 60 },
    "trackers": [
      { "tracker": "screen_time", "state": "ok", "last_seen": { "utc_ms": 1797150540000, "offset_min": 60 }, "last_error": null },
      { "tracker": "app_usage", "state": "ok", "last_seen": { "utc_ms": 1797150540000, "offset_min": 60 }, "last_error": null },
      { "tracker": "sound", "state": "ok", "last_seen": { "utc_ms": 1797150540000, "offset_min": 60 }, "last_error": null } ],
    "helpers": [ { "session_id": "1", "user": "4f1c2b7e-9a3d-4e58-8c61-0d2f7a9b3e10", "present": true, "since": { "utc_ms": 1797145200000, "offset_min": 60 } } ],
    "family": { "on": false, "light": true, "child_is_admin": false, "pin_session": false, "unlock_minutes": 10, "wait_seconds": 0 },
    "tracking": "active" } }
```

#### `capabilities.get`

Callers: os_user, pin_session, linked_device, read_key
Family lock: no

- Parameters: none.
- Result: `items`, one entry for each item of the system part contract. Each entry has `item`,
  `state` (`yes`, `limited` or `no`), `reason` and `missing`. For `limited`, `reason` is a sentence a person can
  read and `missing` names what is missing (for example "the Pulse add-on"). For `yes`, both are null. For `no`,
  the helper sends neither; the service may add a `reason` (for example "No helper in this session.").
- The items are the 19 items of `spec/system-part.md` section 2, and `crates/pulse-sys` has the same list with the
  same names: `front_app_events`, `front_app_name`, `idle_notice`, `idle_counter`, `session_events`, `local_offset`,
  `fullscreen_state`, `sound_level`, `sound_device`, `sound_app`, `show_alert`, `alert_click`, `tray`,
  `start_at_login`, `minimize_app`, `close_app`, `screen_lock`, `screen_grey`, `os_focus` (an earlier step: the system's
  focus mode, system part 2.13). The door lists a 20th item, `websites`, that the service answers itself (section E.8). There is no key store item: the key
  is a file in the data folder.
- `idle_notice` is `yes` on every system. `idle_counter` is `no` on KDE (system-part 2.3).
- The list is the answer of the helper (`sys.capabilities`). The helper sends it again when an item changes.
- The service merges the lists of the helpers of the caller's own sessions only. If a session has no helper,
  every item that needs a helper shows `no` with the reason "no helper in this session".

Example: capabilities.get request
```json
{ "jsonrpc": "2.0", "id": 3, "method": "capabilities.get", "params": {} }
```

Example: capabilities.get response
```json
{ "jsonrpc": "2.0", "id": 3,
  "result": { "items": [
    { "item": "front_app_events", "state": "yes", "reason": null, "missing": null },
    { "item": "idle_notice", "state": "yes", "reason": null, "missing": null },
    { "item": "idle_counter", "state": "no", "reason": "This desktop gives no idle counter.", "missing": null },
    { "item": "sound_app", "state": "limited", "reason": "The system shows which app plays sound only for apps that use the main audio path.", "missing": "the audio path of the app" },
    { "item": "close_app", "state": "no", "reason": "Closing apps is built in stage 5.", "missing": null } ] } }
```

#### `door.describe`

Callers: os_user, pin_session, linked_device, read_key
Family lock: no

- Parameters: none.
- Result: `door_version` and `calls`: every call a client may make (helper-only calls are left out), each with
  `name`, `class` (`session`, `read`, `change`, `confirm`, `events`, `admin`, `helper` or `site`), `callers`,
  `family_lock` and a one-line `summary`.
- It serves the "Make my own dashboard" prompt (section H) and any tool that wants to list the door.
- This list is the same as the headings of this section. The test checks it.

Example: door.describe request
```json
{ "jsonrpc": "2.0", "id": 4, "method": "door.describe", "params": {} }
```

Example: door.describe response
```json
{ "jsonrpc": "2.0", "id": 4,
  "result": { "door_version": 1, "calls": [
    { "name": "usage.today", "class": "read", "callers": ["os_user", "pin_session", "linked_device", "read_key"],
      "family_lock": false, "summary": "Today: screen time, goal progress, top apps, category split." },
    { "name": "goal.set", "class": "change", "callers": ["os_user", "pin_session", "linked_device"],
      "family_lock": true, "summary": "Set or remove the daily screen time goal." } ] } }
```

#### `service.stop`

Callers: os_user, pin_session
Family lock: yes

- Parameters: none.
- Result: `saved_at`. The service saves its data, sends the answer, sends `service.stopping` to subscribers and
  exits. This is `pulse stop` of 2.x.
- In user mode, any `os_user` of the service may stop it. In system mode, only a caller with `admin` true (uid 0
  or an elevated token) may stop it. Any other caller gets `not_allowed`. Stage 5 also makes the service restart itself where limits must
  hold.
- Allowed client kinds: `tray` and `cli`.

Example: service.stop request
```json
{ "jsonrpc": "2.0", "id": 5, "method": "service.stop", "params": {} }
```

Example: service.stop response
```json
{ "jsonrpc": "2.0", "id": 5, "result": { "saved_at": { "utc_ms": 1797150600000, "offset_min": 60 } } }
```

### E.2 Read calls

All read calls: the callers are `os_user`, `pin_session`, `linked_device` and `read_key`. The family lock is `no`.
All are allowed for every client kind except `helper`.
Every read call also takes the optional field `person` (section C). It is not in the parameter lists below. A PC with no
family link has no person to name, so every value of `person` gets `not_allowed` there.

#### `usage.today`

Callers: os_user, pin_session, linked_device, read_key
Family lock: no

- Parameters: `pcs` (optional, see below).
- `pcs` (optional an addition): which PCs the numbers cover. `["all"]` is this PC and every linked PC of the
  same person; otherwise a list of member ids (the `member` of `link.list`, or this PC's own member id) is those PCs.
  With no `pcs` the answer is for this PC alone, as before (the rows of every device that is "this PC", flag 1 or 2).
  Screen time of several PCs is the union of their screen intervals (a minute that is active on two PCs counts once;
  linking 8.2), app time is the sum per app through the confirmed aliases (linking 10). A day with a 2.x number and no
  intervals counts the largest of the chosen PCs. An id that is not an active PC of the same person (not a member, a
  removed member, a child's or a parent's PC) gives `bad_params` with the reason `pc_unknown`. Before any PC is linked,
  `["all"]` is this PC. The open row of this PC counts only when this PC is one of the chosen.
- Result: `day` (today, local), `as_of`, `screen_seconds` (the live value), `goal` (null when no goal is set;
  otherwise `goal_minutes`, `percent` as a whole number cut down, `over`, `over_seconds`), `top_apps` (the top 5,
  as in `usage.apps`), `categories` (`work_seconds`, `entertainment_seconds`, `other_seconds`) and four numbers of the
  facts card (the rules of 2.6.0):
  - `breaks_taken`: the screen rows of today sorted by start; each gap of 15 minutes or more from the end of one row to the
    start of the next is one break (`ScreenViewModel.UpdateQuickStats`).
  - `app_switches`, `average_focus_seconds` and `longest_focus_seconds`: `AppUsageMetrics.Calculate` over the app rows of
    today. Rows of one app that are at most 2 seconds apart are one stretch. `app_switches` is the number of stretches
    minus one (not below 0). `average_focus_seconds` is the mean length of a stretch in seconds, not rounded.
    `longest_focus_seconds` is the longest stretch in whole seconds, cut. A day with no rows gives 0 for all three.
  - The open row counts up to now.
  - `last_break_ms` (an addition): when the last break of today ended, in UTC ms: the start of the screen row that follows
    the last gap of 15 minutes or more (the same gaps as `breaks_taken`). `null` when no break was taken today (also while the person
    is still away: the break ends when the screen comes back). A face counts the time since it.
- `front_app` (2.x `AppUsageViewModel.CurrentAppName` and `CurrentAppDuration`): the app in front now, as `app` (the key),
  `name` and `since` (the start of its stretch; the face counts the time since). It is the open app row of this PC, so it is
  `null` while nothing is counted (idle, locked, no helper, or the app is not trackable) and for `pcs` that do not include this
  PC. A screen opened in the middle of a session shows it at once and then follows `front_app.changed`. It never holds a window
  title (section G): only the key and the name of the app, which `usage.apps` gives too.
- `screen_sessions` and `longest_session_seconds` (2.x `ScreenViewModel.UpdateQuickStats`, "Sessions" and "Longest session"): the
  screen rows of today sorted by start; a row joins the session before it when it starts less than 5 minutes after the end of
  that session (a gap of exactly 5 minutes splits; an overlap joins). `screen_sessions` is the number of such sessions (0 for a
  day with no rows; 2.x shows at least 1). `longest_session_seconds` is the longest of them in whole seconds, cut, counted as
  the sum of the lengths of its rows, never the gaps, and never more than `screen_seconds`. The open row counts up to now.
- The numbers follow data.md section 7 of the 2.x notes. `usage.changed` carries this same result.

Example: usage.today request
```json
{ "jsonrpc": "2.0", "id": 10, "method": "usage.today", "params": {} }
```

Example: usage.today response
```json
{ "jsonrpc": "2.0", "id": 10,
  "result": { "day": "2026-12-13", "as_of": { "utc_ms": 1797150600000, "offset_min": 60 }, "screen_seconds": 5400,
    "goal": { "goal_minutes": 240, "percent": 37, "over": false, "over_seconds": 0 },
    "top_apps": [
      { "app": "code", "name": "Visual Studio Code", "seconds": 2700, "category": "work", "percent": 60.0, "percent_of_max": 100.0 },
      { "app": "chrome", "name": "Google Chrome", "seconds": 1800, "category": "uncategorized", "percent": 40.0, "percent_of_max": 66.7 } ],
    "categories": { "work_seconds": 2700, "entertainment_seconds": 0, "other_seconds": 1800 },
    "breaks_taken": 0, "app_switches": 1, "average_focus_seconds": 2250.0, "longest_focus_seconds": 2700,
    "front_app": { "app": "chrome", "name": "Google Chrome", "since": { "utc_ms": 1797148800000, "offset_min": 60 } },
    "screen_sessions": 1, "longest_session_seconds": 5400, "last_break_ms": null } }
```

#### `usage.range`

Callers: os_user, pin_session, linked_device, read_key
Family lock: no

- Parameters: `from`, `to` (days), `pcs` (optional, see `usage.today`).
- Result: `from`, `to`, `days` (one entry for every day of the range, in order, each with `day`, `screen_seconds` and
  `goal_minutes`; a day with no data counts 0), `total_seconds` and `earliest_day` (2.x `EarliestWeekStart` is the week of
  it): the first local day that holds any time (screen, apps, sound or focus) of the PCs of `pcs`, whatever the range; `null`
  when there is none. Today counts when only the open row holds time. A face uses it to stop the buttons "previous week".
- `goal_minutes` (an addition) is the daily goal that was in force on that day, in minutes; `null` when there was no goal.
  The service keeps the goal of each day: a change of the goal (`goal.set`, a control, a linked PC's remote control) writes one entry
  for the day of the change into the setting `device.goal.history` (`spec/data-format.md` 3.5), and the days before it keep the goal that
  was set then (the examples below: the goal of 240 minutes was set on 2026-12-13, so the days before it have `null`). A day of Pulse 2 has the goal that the import carried from 2.x (the goal setting), until the goal is changed for the
  first time; then the 2.x goal is the one "from the start" of the history. The last entry of the history is read from the goal setting,
  so a goal that came by another way (a bundle of a linked PC) holds from the day of the last entry on. The same field is in the days of
  `usage.week` and `usage.days`.
- Errors: `bad_params` for a bad date, `from` after `to`, or a range longer than `MAX_RANGE_DAYS`.

Example: usage.range request
```json
{ "jsonrpc": "2.0", "id": 11, "method": "usage.range", "params": { "from": "2026-12-11", "to": "2026-12-13" } }
```

Example: usage.range response
```json
{ "jsonrpc": "2.0", "id": 11,
  "result": { "from": "2026-12-11", "to": "2026-12-13", "total_seconds": 41400, "earliest_day": "2026-12-01",
    "days": [ { "day": "2026-12-11", "screen_seconds": 16200, "goal_minutes": null },
              { "day": "2026-12-12", "screen_seconds": 19800, "goal_minutes": null },
              { "day": "2026-12-13", "screen_seconds": 5400, "goal_minutes": 240 } ] } }
```

#### `usage.days`

Callers: os_user, pin_session, linked_device, read_key
Family lock: no

(an addition: a new call; the).

- Parameters: `from`, `to` (days), `pcs` (optional, see `usage.today`). The range is at most `MAX_RANGE_DAYS` days, as for `usage.range`.
- Result: `from`, `to` and `days`: one entry for every day of the range, in order, each with
  - `day`, `screen_seconds` and `goal_minutes`, as in `usage.range`;
  - `first_screen` and `last_screen`: the start of the first screen row and the end of the last screen row of the day (stamps); `null` for a day
    with no screen row;
  - `breaks_taken`: the gaps of 15 minutes or more between the screen rows of the day (the rule of `usage.today`);
  - `longest_stretch_seconds` and `longest_stretch_start`: the longest screen session of the day (rows less than 5 minutes apart are one
    session; the time of the rows only, never the gaps) in whole seconds, and the start of it; `0` and `null` for a day with no screen row;
  - `hours`: always 24 whole seconds, the screen time in each local hour of the day, hour 0 first (a row is cut at the local hours of
    its own offset; on a day of a clock change the hour that did not happen holds 0);
  - `app_switches`: the stretches of one app minus one (the rule of `usage.today`).
- The rows of the PCs of `pcs` are joined: a minute that two PCs show counts once. A day of Pulse 2 that has a total and no rows has
  `screen_seconds` and zeros for the facts that need rows (the hours add up to 0). Today counts the open row up to now. One call
  gives a month.
- Errors: `bad_params` as for `usage.range`.

Example: usage.days request
```json
{ "jsonrpc": "2.0", "id": 12, "method": "usage.days", "params": { "from": "2026-12-12", "to": "2026-12-13" } }
```

Example: usage.days response
```json
{ "jsonrpc": "2.0", "id": 12,
  "result": { "from": "2026-12-12", "to": "2026-12-13",
    "days": [
      { "day": "2026-12-12", "screen_seconds": 19800, "goal_minutes": null,
        "first_screen": { "utc_ms": 1797062400000, "offset_min": 60 }, "last_screen": { "utc_ms": 1797082200000, "offset_min": 60 },
        "breaks_taken": 0, "longest_stretch_seconds": 19800, "longest_stretch_start": { "utc_ms": 1797062400000, "offset_min": 60 },
        "hours": [ 0, 0, 0, 0, 0, 0, 0, 0, 0, 3600, 3600, 3600, 3600, 3600, 1800, 0, 0, 0, 0, 0, 0, 0, 0, 0 ], "app_switches": 0 },
      { "day": "2026-12-13", "screen_seconds": 5400, "goal_minutes": 240,
        "first_screen": { "utc_ms": 1797145200000, "offset_min": 60 }, "last_screen": { "utc_ms": 1797150600000, "offset_min": 60 },
        "breaks_taken": 0, "longest_stretch_seconds": 5400, "longest_stretch_start": { "utc_ms": 1797145200000, "offset_min": 60 },
        "hours": [ 0, 0, 0, 0, 0, 0, 0, 0, 3600, 1800, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0 ], "app_switches": 1 } ] } }
```

#### `usage.week`

Callers: os_user, pin_session, linked_device, read_key
Family lock: no

- Parameters: `date` (optional; any day of the wanted week; the default is today), `pcs` (optional, see `usage.today`).
- Result: the week from Monday to Sunday as data.md section 7 defines it: `week_start`, `week_end`, `days`
  (always 7, Monday first), `total_seconds`, `average_seconds` (the total divided by 7, always 7, not rounded),
  `last_week_seconds`, `change_percent` ((this - last) / last * 100, and 0 if last week is 0), `improved` (true
  when this week is less than last week), `focus_sessions_completed`, `focus_seconds` and `categories` (an earlier step: the
  time of the week by the category of the app, `work_seconds`, `entertainment_seconds` and `other_seconds`, each in whole
  seconds, cut; 2.x `GetFocusVsLeisureTime` over the week, with today live).
- `average_seconds` stays the total divided by 7, also for a week that is not over: 2.6.0 does the same
  (`WeeklyReport.AverageDailyTime`). The face may not divide by the days that have data.
- A day that has not come yet counts 0.
- `pulse week` prints the comparison only when `last_week_seconds` is more than 0, and prints "same as last
  week" when the change is less than 1 percent. That is the job of the face.

Example: usage.week request
```json
{ "jsonrpc": "2.0", "id": 12, "method": "usage.week", "params": { "date": "2026-12-13" } }
```

Example: usage.week response
```json
{ "jsonrpc": "2.0", "id": 12,
  "result": { "week_start": "2026-12-07", "week_end": "2026-12-13",
    "days": [ { "day": "2026-12-07", "screen_seconds": 18000, "goal_minutes": null }, { "day": "2026-12-08", "screen_seconds": 21600, "goal_minutes": null },
              { "day": "2026-12-09", "screen_seconds": 19800, "goal_minutes": null }, { "day": "2026-12-10", "screen_seconds": 25200, "goal_minutes": null },
              { "day": "2026-12-11", "screen_seconds": 16200, "goal_minutes": null }, { "day": "2026-12-12", "screen_seconds": 19800, "goal_minutes": null },
              { "day": "2026-12-13", "screen_seconds": 5400, "goal_minutes": 240 } ],
    "total_seconds": 126000, "average_seconds": 18000.0, "last_week_seconds": 120000,
    "change_percent": 5.0, "improved": false, "focus_sessions_completed": 3, "focus_seconds": 5400,
    "categories": { "work_seconds": 3300, "entertainment_seconds": 0, "other_seconds": 1800 } } }
```

#### `usage.apps`

Callers: os_user, pin_session, linked_device, read_key
Family lock: no

- Parameters: `from`, `to` (days), `top` (optional; the default is 5; at most 100; at least 1), `pcs` (optional, see `usage.today`).
- Result: `from`, `to`, `total_seconds` (the sum of the apps shown) and `apps`. Each app has `app` (the
  normalized key), `name` (the display name), `seconds`, `category` (`uncategorized`, `work` or `entertainment`),
  `percent` (share of the apps shown) and `percent_of_max` (share of the largest app).
- Grouping, order and truncation follow data.md section 7: seconds are cut down, groups with 0 seconds are
  dropped, the sort is by seconds from high to low, ties keep first-seen order.
- `app_switches`, `average_focus_seconds` and `longest_focus_seconds`: `AppUsageMetrics.Calculate` over the app rows of the
  whole range `from` to `to` (2.x runs it on the selected week), with the rules of `usage.today` (rows of one app at most 2
  seconds apart are one stretch; switches are stretches minus one, not below 0; the average is not rounded; the longest is cut
  to whole seconds; no rows give 0 for all three). They do not depend on `top`, and a range that holds today counts the open row
  up to now. For `pcs` with other PCs the rows of this PC only are used.

Example: usage.apps request
```json
{ "jsonrpc": "2.0", "id": 13, "method": "usage.apps", "params": { "from": "2026-12-13", "to": "2026-12-13", "top": 5 } }
```

Example: usage.apps response
```json
{ "jsonrpc": "2.0", "id": 13,
  "result": { "from": "2026-12-13", "to": "2026-12-13", "total_seconds": 4500,
    "apps": [
      { "app": "code", "name": "Visual Studio Code", "seconds": 2700, "category": "work", "percent": 60.0, "percent_of_max": 100.0 },
      { "app": "chrome", "name": "Google Chrome", "seconds": 1800, "category": "uncategorized", "percent": 40.0, "percent_of_max": 66.7 } ],
    "app_switches": 1, "average_focus_seconds": 2250.0, "longest_focus_seconds": 2700 } }
```

#### `apps.icon`

Callers: os_user, pin_session, linked_device, read_key
Family lock: no

- Parameters: `app` (the normalized key of an app, as `usage.apps` gives it).
- Result: `app`, `found` and, when found, `type` (`image/png` or `image/svg+xml`), `data` (the image bytes as base64 text)
  and `size` (the length of the image in bytes). When Pulse has no icon for the app, `found` is false and `type`, `data`
  and `size` are null: a face draws the first letter of the name. It is not an error.
- The icon is the icon of the program itself, as 2.x shows it in the dashboard, App usage, Limits and Focus. It is read by
  the helper (section E.6, `sys.app_icon`) the first time the app is in front, and kept in the memory of the service (at most
  512 icons and 8 MB, the oldest goes first) and in a file of the data folder (`icons/`), so it also shows after a restart.
  An app that was never in front since Pulse 3 was installed has none. The answer holds image bytes only: never a path, and
  never the name of a file. It is a read call, so a dashboard in the locked box may use it (section E.7); it is not an MCP tool.
- Errors: `bad_params`.

Example: apps.icon request
```json
{ "jsonrpc": "2.0", "id": 14, "method": "apps.icon", "params": { "app": "code" } }
```

Example: apps.icon response
```json
{ "jsonrpc": "2.0", "id": 14,
  "result": { "app": "code", "found": true, "type": "image/png", "data": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGOQn9v/HwAEdQJL48WM8wAAAABJRU5ErkJggg==", "size": 70 } }
```

#### `usage.sites`

Callers: os_user, pin_session, linked_device, read_key
Family lock: no

- Parameters: `from`, `to` (days), `top` (optional, as `usage.apps`).
- Result: `enabled` (false when website tracking is off; then `sites` is empty) and `sites`, each with `hostname`
  (never a full address), `browser`, `seconds` and `percent`.
- Website tracking is opt-in and off by default.

Example: usage.sites request
```json
{ "jsonrpc": "2.0", "id": 14, "method": "usage.sites", "params": { "from": "2026-12-13", "to": "2026-12-13", "top": 5 } }
```

Example: usage.sites response
```json
{ "jsonrpc": "2.0", "id": 14,
  "result": { "enabled": true, "sites": [
    { "hostname": "github.com", "browser": "msedge", "seconds": 900, "percent": 75.0 },
    { "hostname": "youtube.com", "browser": "msedge", "seconds": 300, "percent": 25.0 } ] } }
```

#### `usage.sound`

Callers: os_user, pin_session, linked_device, read_key
Family lock: no

- Parameters: `from`, `to` (days).
- Result: `threshold_db` (the harmful line now in force), `totals` (`listening_seconds`, `harmful_seconds`) and
  `sessions`, one for each listening session in the range: `start`, `end`, `listening_seconds`,
  `harmful_seconds`, `avg_volume` (0 to 1), `est_max_db`, `device_name`, `device_kind` (`headphones`,
  `earphones`, `headsets`, `speakers` or `other`) and `harmful`.
- `days` (an addition): the totals of each local day that has a session in the range, oldest first: `day`, `listening_seconds`,
  `harmful_seconds`, `est_max_db` (the loudest `est_max_db` of the sessions of the day) and `avg_volume` (the mean of `avg_volume` of the
  sessions, each weighted by its listening time; the plain mean when no session listened). A session counts for the local day on which it
  starts. A day with no session is not in the list.
- A session has no app name. The app that plays is used only by the sound meter, never stored with a row.

Example: usage.sound request
```json
{ "jsonrpc": "2.0", "id": 15, "method": "usage.sound", "params": { "from": "2026-12-12", "to": "2026-12-12" } }
```

Example: usage.sound response
```json
{ "jsonrpc": "2.0", "id": 15,
  "result": { "threshold_db": 75.0, "totals": { "listening_seconds": 1200, "harmful_seconds": 300 },
    "sessions": [ { "start": { "utc_ms": 1797102000000, "offset_min": 60 }, "end": { "utc_ms": 1797105600000, "offset_min": 60 }, "listening_seconds": 1200, "harmful_seconds": 300,
      "avg_volume": 0.62, "est_max_db": 78.5, "device_name": "Headphones", "device_kind": "headphones", "harmful": true } ],
    "days": [ { "day": "2026-12-12", "listening_seconds": 1200, "harmful_seconds": 300, "est_max_db": 78.5, "avg_volume": 0.62 } ] } }
```

#### `usage.timeline`

Callers: os_user, pin_session, linked_device, read_key
Family lock: no

- Parameters: `day`.
- Result: `day`, `segments` and `tracking_off`. `segments` are the active stretches of that day (30 seconds or more),
  each with `start` and `seconds`, in time order. `tracking_off` are the spans that the service counted with no helper (the P2
  rule of `helper.missing`: the time counts as use of the apps that have a Block limit), in the same form; the list is empty
  when no helper was missing for more than 60 s.

Example: usage.timeline request
```json
{ "jsonrpc": "2.0", "id": 16, "method": "usage.timeline", "params": { "day": "2026-12-13" } }
```

Example: usage.timeline response
```json
{ "jsonrpc": "2.0", "id": 16,
  "result": { "day": "2026-12-13", "segments": [ { "start": { "utc_ms": 1797145200000, "offset_min": 60 }, "seconds": 3600 }, { "start": { "utc_ms": 1797148800000, "offset_min": 60 }, "seconds": 1800 } ], "tracking_off": [] } }
```

#### `focus.current`

Callers: os_user, pin_session, linked_device, read_key
Family lock: no

- Parameters: none.
- Result: `session`, null when no focus session runs. Otherwise `id` (the row id `<dev>:<seq>` as text, section F),
  `start`, `planned_minutes`, `enforcement`
  (`warn`, `block` or `hide`), `remaining_seconds`, `warnings`, `overrides` and `allowed_apps`.

Example: focus.current request
```json
{ "jsonrpc": "2.0", "id": 17, "method": "focus.current", "params": {} }
```

Example: focus.current response
```json
{ "jsonrpc": "2.0", "id": 17,
  "result": { "session": { "id": "1:42", "start": { "utc_ms": 1797149400000, "offset_min": 60 }, "planned_minutes": 25, "enforcement": "warn",
    "remaining_seconds": 300, "warnings": 1, "overrides": 0, "allowed_apps": ["code"] } } }
```

#### `focus.list`

Callers: os_user, pin_session, linked_device, read_key
Family lock: no

- Parameters: `from`, `to` (days).
- Result: `sessions`, each with `id`, `day`, `start`, `end` (null while it runs), `planned_minutes`,
  `enforcement`, `completed`, `warnings` and `overrides`.

Example: focus.list request
```json
{ "jsonrpc": "2.0", "id": 18, "method": "focus.list", "params": { "from": "2026-12-12", "to": "2026-12-13" } }
```

Example: focus.list response
```json
{ "jsonrpc": "2.0", "id": 18,
  "result": { "sessions": [ { "id": "1:41", "day": "2026-12-12", "start": { "utc_ms": 1797080400000, "offset_min": 60 }, "end": { "utc_ms": 1797081900000, "offset_min": 60 },
    "planned_minutes": 25, "enforcement": "warn", "completed": true, "warnings": 2, "overrides": 1 } ] } }
```

#### `import.state`

Callers: os_user, pin_session, linked_device, read_key
Family lock: no

- Parameters: none.
- Result: `state` (`none` when no import has run, `running`, `done` or `failed`), `progress` (while `running`: `phase`,
  `done_rows` and `total_rows` as in `import.progress`; otherwise null) and `message` (one plain sentence about
  the last import, as `import_log` keeps it, or null) and, optional, `skipped`: the names of the old folders that
  could not be read and were skipped (data-format 6.8; for example `Digital Wellbeing`). The field is left out when no
  folder was skipped. The first screen reads it to tell the person that one old folder was not imported. Also optional, `pulse2_present`: true when a Pulse 2 data folder exists on this PC; left out when false. The Data sheet asks "also delete my Pulse 2 data?" only when it is true.
  When **every** old folder could not be read at the first start (the project notes  data-format 6.8), the service
  still starts with an empty data file. `state` is then `failed`, `skipped` names the folders, and `message` is one plain
  sentence (the old history could not be read, the old file was not changed, Pulse started empty). A `failed` state with a
  non-empty `skipped` is a notice on the main screen (texts `Unread_Title`, `Unread_Body`), not the page "Pulse could not copy
  your Pulse 2 data". `import.start` and `backup.restore` import a good copy later; no new call exists for it.
- It works while an import runs (see section D). The event `import.progress` gives the same progress without polling.

Example: import.state request
```json
{ "jsonrpc": "2.0", "id": 23, "method": "import.state", "params": {} }
```

Example: import.state response
```json
{ "jsonrpc": "2.0", "id": 23,
  "result": { "state": "running", "progress": { "phase": "converting", "done_rows": 120000, "total_rows": 480000 }, "message": null } }
```

#### `update.status`

Callers: os_user, pin_session, linked_device, read_key
Family lock: no

- Parameters: none.
- Result: `state` (`unavailable`, `idle`, `checking`, `available`, `downloading`, `ready`, `installing` or `failed`),
  `current_version` (the installed package; the same number that `pulse version --json` prints for the program and for the
  service), `available_version` (the newer version while one is found, else null), `last_checked` (a stamp, or null when no
  check ran since the service started), `reason` (for `unavailable`: `dev_build`, `store`, `no_source`, `system_updater` or `init_failed`; else null; `store` is the Microsoft Store version, which the Store updates) and
  `message` (for `failed`: one plain sentence with no path and no address; else null).
- The state moves like this: `idle`, `checking`, then `available` (the mode "only when I check", or while the download
  starts), `downloading`, `ready`, and after `update.install` `installing`. A check that finds nothing ends in `idle`.
  A check or download that fails ends in `failed`. Every move is also the event `update.changed`, so a face reads this
  call once and then follows the event.

Example: update.status request
```json
{ "jsonrpc": "2.0", "id": 24, "method": "update.status", "params": {} }
```

Example: update.status response
```json
{ "jsonrpc": "2.0", "id": 24,
  "result": { "state": "ready", "current_version": "3.0.0", "available_version": "3.1.0",
    "last_checked": { "utc_ms": 1797150600000, "offset_min": 60 }, "reason": null, "message": null } }
```

#### `rules.get`

Callers: os_user, pin_session, linked_device, read_key
Family lock: no

- Parameters: none.
- Result: all rules in one answer. `goal` (`minutes`, null for no goal; `notify`; `remind_every_minutes`, 0 means
  once a day), `limits` (one entry for each app limit: `app`, `name`, `enabled`, `daily_minutes` with 0 meaning no
  cap, `schedule` null or `start_minute` and `end_minute` as minutes after local midnight, `enforcement`,
  `remind_every_minutes` with null meaning 15, `used_seconds_today`, `updated`), `break` (`enabled`,
  `interval_minutes`, `sound`), `winddown` (`enabled`, `start_minute`, `end_minute`, `show_notification`,
  `show_visual_cue`, `visual_style` `amber`, `purple` or `dim`, `visual_opacity`, `lock`), `focus` (`enforcement`,
  `default_minutes`, `block_entertainment`, `allow_work_apps`, `sound_on_complete`, `os_focus_integration`) and
  `hearing` (`alerts_enabled`, `threshold_db`, `device_kind_override` `auto`, `headphones`, `earphones`,
  `headsets` or `speakers`, and, `threshold_min_db` and `threshold_max_db`: the range that `hearing.set` takes, 60 to 95 dB, so
  that the slider of a face and the code agree).
- The defaults are those of 2.x (data.md section 3). `rules.changed` carries this same result.
- `set_by`: each of `goal`, `break`, `winddown`, `focus`, `hearing` and each entry of `limits` has the field
  `set_by` with the value `parent` when a parent set the rule in family mode (a PIN session, or an AI change that the
  parent confirmed). A rule with no mark has no field. A change made with family mode off removes the mark. The child sees
  the mark: the screen says "Set by a parent". `rules.changed` has no `set_by`; a face reads `rules.get` again.
Example: rules.get request
```json
{ "jsonrpc": "2.0", "id": 19, "method": "rules.get", "params": {} }
```

Example: rules.get response
```json
{ "jsonrpc": "2.0", "id": 19,
  "result": {
    "goal": { "minutes": 240, "notify": true, "remind_every_minutes": 0 },
    "limits": [ { "app": "discord", "name": "Discord", "enabled": true, "daily_minutes": 60, "schedule": null,
      "enforcement": "block", "remind_every_minutes": null, "used_seconds_today": 0, "updated": { "utc_ms": 1797148800000, "offset_min": 60 } } ],
    "break": { "enabled": true, "interval_minutes": 20, "sound": true },
    "winddown": { "enabled": true, "start_minute": 1260, "end_minute": 420, "show_notification": true,
      "show_visual_cue": true, "visual_style": "amber", "visual_opacity": 0.3, "lock": true },
    "focus": { "enforcement": "warn", "default_minutes": 25, "block_entertainment": true, "allow_work_apps": true,
      "sound_on_complete": true, "os_focus_integration": true },
    "hearing": { "alerts_enabled": true, "threshold_db": 75.0, "device_kind_override": "auto", "threshold_min_db": 60.0, "threshold_max_db": 95.0 } } }
```

#### `settings.get`

Callers: os_user, pin_session, linked_device, read_key
Family lock: no

- Parameters: none.
- Result: `theme` (`light`, `dark` or `auto`), `launch_at_startup`, `close_to_tray`, `close_to_tray_hint_shown`,
  `language` (a tag such as "zh-Hans"; empty means follow the system), `update_mode` (`automatic`,
  `download_and_ask` or `manual`), `website_tracking`, `retention_months` (0 means keep forever),
  `first_run_completed`, `window_state`, `import_notice_closed`, `last_backup`, `last_safety_copy` and `ai_last_used`.
- `ai_last_used` (an addition) is the time of the last call of an `mcp` client (an AI) at this door, or `null` when none ever made one. The service cannot see whether an AI app lists Pulse, so a face says "connected" only from this time. `settings.set` does not write it.
- `last_backup` and `last_safety_copy` (an addition) are stamps, or `null`. `last_backup` is the time of the last backup that
  the person made with `backup.create` (the setting `device.backup.last_made_ms`, scope M); it is `null` when none was made. The daily
  safety copies and the copy that a restore keeps are not backups of the person. `last_safety_copy` is the time of the last daily safety
  copy (`meta` key `last_copy_ms`); it is `null` before the first copy, and after "forget today" until the next one. Neither is a field of
  `settings.set`.
- `import_notice_closed` is true after the person closed the notice about the import of the old data, so the
  notice shows once. A new `import.start` sets it to false again. It is the key `device.ui.import_notice_closed`.
- `window_state` is the place and size of the main window, as one text that only the screen shell reads and writes
  (the format is in `spec/data-format.md` 3.5, key `device.ui.window_state`). Empty means no state is
  saved. The service keeps the text and does not read it.
- The goal, break, wind-down, focus and hearing settings are in `rules.get`.
- `settings.changed` carries this same result.

Example: settings.get request
```json
{ "jsonrpc": "2.0", "id": 20, "method": "settings.get", "params": {} }
```

Example: settings.get response
```json
{ "jsonrpc": "2.0", "id": 20,
  "result": { "theme": "dark", "launch_at_startup": true, "close_to_tray": true, "close_to_tray_hint_shown": false,
    "language": "", "update_mode": "download_and_ask", "website_tracking": false, "retention_months": 12,
    "first_run_completed": true, "window_state": "", "import_notice_closed": false,
    "last_backup": null, "last_safety_copy": { "utc_ms": 1797145200000, "offset_min": 60 }, "ai_last_used": null } }
```

#### `categories.get`

Callers: os_user, pin_session, linked_device, read_key
Family lock: no

- Parameters: none.
- Result: `categories`, one entry for each app that has a category: `app`, `name`, `category` and `source`
  (`manual` or `auto_suggested`).

Example: categories.get request
```json
{ "jsonrpc": "2.0", "id": 21, "method": "categories.get", "params": {} }
```

Example: categories.get response
```json
{ "jsonrpc": "2.0", "id": 21,
  "result": { "categories": [
    { "app": "code", "name": "Visual Studio Code", "category": "work", "source": "auto_suggested" },
    { "app": "discord", "name": "Discord", "category": "entertainment", "source": "manual" } ] } }
```

#### `alerts.recent`

Callers: os_user, pin_session, linked_device, read_key
Family lock: no

- Parameters: `limit` (optional; the default is 20; at most 100).
- Result: `alerts`, newest first. Each has `id` (random text that cannot be guessed, never a counter),
  `kind` (section E.5), `title_key` and `body_key` (the text keys of
  2.x), `args` (the values for the text, for example the app name), `click` (the click target, a name), `state`
  (`raised` or `cleared`), `raised_at`, `cleared_at` and `buttons` (an addition: the buttons of the alert, each with an `id` and
  the `text_key` of its label; empty for an alert with none; section E.5 lists the ids).
- The service keeps the latest 100 alerts in memory. They are not written to the data file. After a restart the
  list is empty, and a click on an old toast still works (see `sys.alert_clicked`).

Example: alerts.recent request
```json
{ "jsonrpc": "2.0", "id": 22, "method": "alerts.recent", "params": { "limit": 10 } }
```

Example: alerts.recent response
```json
{ "jsonrpc": "2.0", "id": 22,
  "result": { "alerts": [
    { "id": "f3a9c0d1e2b44c57", "kind": "break", "title_key": "Shell_TimeBreak", "body_key": "Break_FollowRule", "args": {},
      "click": "break_overlay", "state": "cleared", "raised_at": { "utc_ms": 1797149400000, "offset_min": 60 }, "cleared_at": { "utc_ms": 1797149520000, "offset_min": 60 }, "buttons": [] },
    { "id": "9b27d4e86a105c3f", "kind": "limit", "title_key": "Notify_AppLimitTitle", "body_key": "Notify_AppLimitWarn",
      "args": { "app": "Discord" }, "click": "limits", "state": "raised", "raised_at": { "utc_ms": 1797149100000, "offset_min": 60 }, "cleared_at": null,
      "buttons": [ { "id": "more_time", "text_key": "Ctl_MoreTime" } ] } ] } }
```

#### `insights.list`

Callers: os_user, pin_session
Family lock: no

- Parameters: `date` (optional; any day of the wanted week). With no `date` the week is this week, or the week before
  when this week has fewer than 3 days with screen time (on a Monday, for example). With a `date` it is the week of that
  day, and the list is empty when that week has too few days.
- Result: `week_start` (the Monday), `week_end` (the Sunday) and `insights`: at most 3, in the fixed order of
  `spec/insights.md` section 4, with the insights that the person dismissed in the last 7 days left out. Each insight has
  `id` (a word of that section), `text_key` and `args` (the key of the sentence and its named values; `spec/insights.md`
  section 5), `text` (the sentence in the language of the person) and `action`.
- `action` is null when the insight has no action. Otherwise it has `control` (`time_limit`, `block`, `bedtime`,
  `focus_session` or `break`), `call` (the change call that `insights.act` will run) and `params` (the parameters of that
  call, with the numbers of the spec). A face shows the control and its number; it never builds the call itself.
- The rules read the closed rows and the daily totals. They run when this call is made, and on no timer.

Example: insights.list request
```json
{ "jsonrpc": "2.0", "id": 160, "method": "insights.list", "params": {} }
```

Example: insights.list response
```json
{ "jsonrpc": "2.0", "id": 160,
  "result": { "week_start": "2026-12-07", "week_end": "2026-12-13",
    "insights": [
      { "id": "limit_passed", "text_key": "Insight_LimitPassed", "args": { "app": "Beta", "minutes": "180", "days": "7" },
        "text": "Beta went over its limit of 180 min on 7 days.",
        "action": { "control": "block", "call": "limit.put", "params": { "app": "beta", "daily_minutes": 180, "enforcement": "block" } } },
      { "id": "goal_streak", "text_key": "Insight_GoalStreak", "args": { "minutes": "240", "days": "7" },
        "text": "The screen-time goal of 240 min was passed on 7 days in a row.",
        "action": { "control": "time_limit", "call": "limit.put", "params": { "app": "beta", "daily_minutes": 180, "enforcement": "warn" } } },
      { "id": "late_night", "text_key": "Insight_LateNight", "args": { "days": "3", "minutes": "60", "time": "21:00" },
        "text": "On 3 days the screen was on 60 min or more after the wind-down time of 21:00.",
        "action": { "control": "bedtime", "call": "winddown.set", "params": { "enabled": true } } } ] } }
```

#### `controls.get`

Callers: os_user, pin_session, linked_device, read_key
Family lock: no

- Parameters: none.
- Result: the five simple controls, each one switch and one number. They are one view of the rules of
  `rules.get`, not new rules.
  - `time_limits` and `blocks`: one entry for each limit. A limit whose level is `warn` is a time limit. A limit whose
    level is `block` or `hide` is a block. Each entry has `control` (`time_limit` or `block`), `target_kind` (`app`:
    limits are on apps only), `target` (the key of the limit in `rules.get`: an app key), `name`, `enabled` (the switch), `minutes` (the number: minutes a day; 0 means no cap, and
    the limit then has a schedule), `used_seconds_today`, `reached` (the limit holds now, and "more time" has not set it
    aside) and `more_time_available` (`limit.more_time` can be called for it now: the limit is reached and less than 1 hour of "more time" is taken today).
  - `bedtime`: `enabled` (the switch), `start_minute` (the number: the time that bedtime starts), `end_minute` (where
    it ends; it is shown, it is not a control) and `lock` (an earlier question: the bedtime acts at its start only when
    this is true; it is a switch for each bedtime, false for a bedtime that the import took from 2.x, which never locked the
    screen, and true for a bedtime made in Pulse 3; `winddown.set` field `lock` changes it; it is the same as `winddown.lock`
    of `rules.get`).
    Bedtime acts at its START, never at its end. In the full version the service warns, then
    locks the screen 30 s later (`do.screen_action` `lock`). With `lock` false the full version does not warn about a lock and does not lock; the start notice (`show_notification`, throttled) and the border (`show_visual_cue`, `visual_opacity`) of the wind-down alert are raised as in 2.x, whatever `lock` is, and the grey of the light version stays. In the light version it greys the screen at the start
    where the capability list says `screen_grey`, and ungreys it when the window ends. A service that starts inside the
    window acts at the next start only.
  - `focus_session`: `enabled` (the switch: a session runs now) and `minutes` (the number: the length of a session that
    starts now; it is the default length of the focus setting).
  - `break`: `enabled` (the switch) and `minutes` (the number: the minutes between two reminders).
- The goal is not a control. It stays in `rules.get` and `goal.set`.
- A limit that came from Pulse 2 with a schedule, a reminder time or the level `hide` shows here with its number, and keeps
  those extras. `rules.get` shows the extras.

Example: controls.get request
```json
{ "jsonrpc": "2.0", "id": 170, "method": "controls.get", "params": {} }
```

Example: controls.get response
```json
{ "jsonrpc": "2.0", "id": 170,
  "result": {
    "time_limits": [ { "control": "time_limit", "target_kind": "app", "target": "steam", "name": "Steam",
      "enabled": true, "minutes": 90, "used_seconds_today": 0, "reached": false, "more_time_available": false } ],
    "blocks": [ { "control": "block", "target_kind": "app", "target": "discord", "name": "Discord",
      "enabled": true, "minutes": 60, "used_seconds_today": 0, "reached": false, "more_time_available": false } ],
    "bedtime": { "enabled": true, "start_minute": 1320, "end_minute": 420, "lock": true },
    "focus_session": { "enabled": false, "minutes": 25 },
    "break": { "enabled": true, "minutes": 20 } } }
```

### E.3 Change calls

Every change call changes the rules, the settings or the data of the caller's user. The answer is the new value.
After a change, the service sends `rules.changed` or `settings.changed` to subscribers. A change that changes
nothing still answers with the current value.

- A call from an `mcp` client changes nothing. It returns `needs_confirm` (section E.4).
- A call from a `linked_device` is a "remote control" (overview, "More than one PC"). A linked device may only use
  the few controls: the calls whose callers list `linked_device`. The service runs each one as a `control`
  of `spec/linking.md` 6.7, through the same code as a local call, and raises an alert of the kind `linked_change` that
  names the sending PC. A read call, or any call that is not in the list, sent as a `control` is refused with
  `not_allowed` and counted: there is no remote read. In family mode a call with `Family lock: yes` also needs
  `pin_session` true in the `control`, else `pin_required`.
- The family lock column shows which calls need a PIN session when family mode is on.

#### `goal.set`

Callers: os_user, pin_session, linked_device
Family lock: yes

- Parameters: `minutes` (0 removes the goal; otherwise 1 to 1440), `notify` (optional), `remind_every_minutes`
  (optional; 0 means once a day, or 5, 15, 30, 60).
- Result: the goal rule (`minutes`, `notify`, `remind_every_minutes`). `minutes` is null when no goal is set.
- As in 2.x, setting or removing the goal clears the "last reminder" time, so the goal alert can fire again today.
- A `minutes` above 1440 is cut to 1440. It is not an error. This is the 2.x rule (`SetGoal_ClampsToBounds`: 2000
  gives 1440, 0 gives no goal), and the answer shows the value that was kept.

Example: goal.set request
```json
{ "jsonrpc": "2.0", "id": 30, "method": "goal.set", "params": { "minutes": 240, "notify": true, "remind_every_minutes": 0 } }
```

Example: goal.set response
```json
{ "jsonrpc": "2.0", "id": 30, "result": { "minutes": 240, "notify": true, "remind_every_minutes": 0 } }
```

#### `limit.put`

Callers: os_user, pin_session, linked_device
Family lock: yes

- Parameters: `app` (the normalized key), `daily_minutes` (0 to 1440; 0 means no cap), and optional `name`
  (accepted and ignored: the service stores its own name for the app, the display name, so that no request can
  put words into an alert), `enabled` (the default is true), `schedule` (`start_minute` and
  `end_minute`, minutes after local midnight; the window may wrap past midnight), `enforcement` (`warn`, `block`
  or `hide`; the default is `warn`), `remind_every_minutes` (0, 5, 15, 30 or 60; the default is 15).
- Result: the limit as `rules.get` shows it.
- It creates the limit of the app or replaces it as a whole.
- In stage 1, `block` does what 2.x does: it asks the helper to minimize the app. Real blocking is stage 5.
- Errors: `bad_params` when `daily_minutes` is 0 and there is no schedule (reason `no_cap_no_schedule`).
- Limits are on apps only. An `app` that starts with `category:` gives `bad_params` with the reason
  `unknown_category`, and one that starts with `site:` gives `bad_params` with the reason `unknown_site`. Nothing is saved.

Example: limit.put request
```json
{ "jsonrpc": "2.0", "id": 31, "method": "limit.put",
  "params": { "app": "discord", "daily_minutes": 60, "name": "Discord", "enforcement": "block" } }
```

Example: limit.put response
```json
{ "jsonrpc": "2.0", "id": 31,
  "result": { "app": "discord", "name": "Discord", "enabled": true, "daily_minutes": 60, "schedule": null,
    "enforcement": "block", "remind_every_minutes": null, "used_seconds_today": 0, "updated": { "utc_ms": 1797150600000, "offset_min": 60 } } }
```

#### `limit.delete`

Callers: os_user, pin_session, linked_device
Family lock: yes

- Parameters: `app`.
- Result: `deleted` (false when the app had no limit).

Example: limit.delete request
```json
{ "jsonrpc": "2.0", "id": 32, "method": "limit.delete", "params": { "app": "discord" } }
```

Example: limit.delete response
```json
{ "jsonrpc": "2.0", "id": 32, "result": { "deleted": true } }
```

#### `break.set`

Callers: os_user, pin_session, linked_device
Family lock: yes

- Parameters, all optional: `enabled`, `interval_minutes` (15, 20, 30, 45 or 60), `sound`.
- Result: the break rule (`enabled`, `interval_minutes`, `sound`).
- A change restarts the break timer, as in 2.x.

Example: break.set request
```json
{ "jsonrpc": "2.0", "id": 33, "method": "break.set", "params": { "enabled": true, "interval_minutes": 20 } }
```

Example: break.set response
```json
{ "jsonrpc": "2.0", "id": 33, "result": { "enabled": true, "interval_minutes": 20, "sound": true } }
```

#### `break.snooze`

Callers: os_user, pin_session
Family lock: no

- Parameters: none.
- Result: `snoozed`, `snoozes_left` and `until`. A snooze is 5 minutes. A reminder can be snoozed 3 times. The
  fourth snooze is a dismiss: `snoozed` is false and `until` is null (the 2.x rule).
- Errors: `bad_params` (reason `no_break_pending`) when no reminder waits.

Example: break.snooze request
```json
{ "jsonrpc": "2.0", "id": 34, "method": "break.snooze", "params": {} }
```

Example: break.snooze response
```json
{ "jsonrpc": "2.0", "id": 34, "result": { "snoozed": true, "snoozes_left": 2, "until": { "utc_ms": 1797150900000, "offset_min": 60 } } }
```

#### `break.dismiss`

Callers: os_user, pin_session
Family lock: no

- Parameters: none.
- Result: none. The break timer starts again and the snooze count goes back to 0.
- Errors: `bad_params` (reason `no_break_pending`).

Example: break.dismiss request
```json
{ "jsonrpc": "2.0", "id": 35, "method": "break.dismiss", "params": {} }
```

Example: break.dismiss response
```json
{ "jsonrpc": "2.0", "id": 35, "result": {} }
```

#### `winddown.set`

Callers: os_user, pin_session, linked_device
Family lock: yes

- Parameters, all optional: `enabled`, `start_minute`, `end_minute` (minutes after local midnight, in steps
  of 30; the window may wrap past midnight), `show_notification`, `show_visual_cue`, `visual_style` (`amber`,
  `purple` or `dim`), `visual_opacity` (0 to 1), `lock` (the bedtime lock switch, see `controls.get`).
- Result: the wind-down rule as `rules.get` shows it.

Example: winddown.set request
```json
{ "jsonrpc": "2.0", "id": 36, "method": "winddown.set", "params": { "enabled": true, "start_minute": 1260, "end_minute": 420 } }
```

Example: winddown.set response
```json
{ "jsonrpc": "2.0", "id": 36,
  "result": { "enabled": true, "start_minute": 1260, "end_minute": 420, "show_notification": true,
    "show_visual_cue": true, "visual_style": "amber", "visual_opacity": 0.3, "lock": true } }
```

#### `focus.start`

Callers: os_user, pin_session, linked_device
Family lock: no

- Parameters, both optional: `minutes` (1 to 240; the default is the focus setting) and `enforcement`.
- Result: `session`, the focus session that runs now, in the same wrapper and with the same fields as
  `focus.current` shows it (it is never null here).
- A session that already runs ends as incomplete, as in 2.x.

Example: focus.start request
```json
{ "jsonrpc": "2.0", "id": 37, "method": "focus.start", "params": { "minutes": 25, "enforcement": "warn" } }
```

Example: focus.start response
```json
{ "jsonrpc": "2.0", "id": 37,
  "result": { "session": { "id": "1:42", "start": { "utc_ms": 1797150600000, "offset_min": 60 }, "planned_minutes": 25, "enforcement": "warn",
    "remaining_seconds": 1500, "warnings": 0, "overrides": 0, "allowed_apps": [] } } }
```

#### `focus.set`

Callers: os_user, pin_session
Family lock: yes

- Parameters, all optional: `enforcement` (`warn` or `block`; `hide` is a word of the door that the screen
  never offers), `default_minutes` (1 to 240), `block_entertainment`, `allow_work_apps`, `sound_on_complete` and
  `os_focus_integration` (start a session when the system's own focus mode goes on, `sys.os_focus`). They are the six
  fields of `rules.get` `focus`.
- Result: the focus settings as `rules.get` shows them. A session that runs keeps its own length and level; the new
  values are for the next session. `rules.changed` follows.
- Errors: `bad_params` for a `default_minutes` outside 1 to 240 or an `enforcement` that is not a word of the door.
- Why it exists: the screen has these settings as switches in the Focus control ("More"). The door had no call for them
  (E.3 listed `focus.start` only), so the switches could not be saved.

Example: focus.set request
```json
{ "jsonrpc": "2.0", "id": 44, "method": "focus.set", "params": { "default_minutes": 45, "os_focus_integration": false } }
```

Example: focus.set response
```json
{ "jsonrpc": "2.0", "id": 44,
  "result": { "enforcement": "warn", "default_minutes": 45, "block_entertainment": true, "allow_work_apps": true,
    "sound_on_complete": true, "os_focus_integration": false } }
```

#### `focus.stop`

Callers: os_user, pin_session, linked_device
Family lock: no

- Parameters: none.
- Result: `session`, the finished session as `focus.list` shows it. It is `completed` false when ended by hand.
- Errors: `bad_params` (reason `no_focus_session`).

Example: focus.stop request
```json
{ "jsonrpc": "2.0", "id": 38, "method": "focus.stop", "params": {} }
```

Example: focus.stop response
```json
{ "jsonrpc": "2.0", "id": 38,
  "result": { "session": { "id": "1:42", "day": "2026-12-13", "start": { "utc_ms": 1797149400000, "offset_min": 60 }, "end": { "utc_ms": 1797150600000, "offset_min": 60 },
    "planned_minutes": 25, "enforcement": "warn", "completed": false, "warnings": 1, "overrides": 0 } } }
```

#### `focus.allow_app`

Callers: os_user, pin_session
Family lock: yes

- Parameters: `app`.
- Result: `allowed_apps`, the apps allowed for the rest of the session. This is "Continue anyway" of 2.x. It
  counts one override.
- Errors: `bad_params` (reason `no_focus_session`).

Example: focus.allow_app request
```json
{ "jsonrpc": "2.0", "id": 39, "method": "focus.allow_app", "params": { "app": "discord" } }
```

Example: focus.allow_app response
```json
{ "jsonrpc": "2.0", "id": 39, "result": { "allowed_apps": ["code", "discord"] } }
```

#### `focus.back_to_work`

Callers: os_user, pin_session
Family lock: no

- Parameters: `app` (the app that the warning was about).
- Result: `app`. This is "Back to work" of 2.x: it resets the cooldown of that app, so the app warns again at
  once if it is still in front. It does not count an override and it allows nothing.
- Errors: `bad_params` (reason `no_focus_session`).

Example: focus.back_to_work request
```json
{ "jsonrpc": "2.0", "id": 52, "method": "focus.back_to_work", "params": { "app": "discord" } }
```

Example: focus.back_to_work response
```json
{ "jsonrpc": "2.0", "id": 52, "result": { "app": "discord" } }
```

#### `category.set`

Callers: os_user, pin_session
Family lock: yes

- Parameters: `app`, `category` (`uncategorized`, `work` or `entertainment`).
- Result: the category entry. Its `source` is `manual`.

Example: category.set request
```json
{ "jsonrpc": "2.0", "id": 40, "method": "category.set", "params": { "app": "discord", "category": "entertainment" } }
```

Example: category.set response
```json
{ "jsonrpc": "2.0", "id": 40,
  "result": { "app": "discord", "name": "Discord", "category": "entertainment", "source": "manual" } }
```

#### `hearing.set`

Callers: os_user, pin_session, linked_device
Family lock: yes

- Parameters, all optional: `alerts_enabled`, `threshold_db`, `device_kind_override` (`auto`, `headphones`,
  `earphones`, `headsets` or `speakers`).
- `threshold_db` must be from 60 to 95 dB (`threshold_min_db` and `threshold_max_db` of `rules.get`); any other value, and a number
  that is not finite, gets `bad_params` with the reason `threshold_out_of_range`. A value that an older Pulse or the import of Pulse 2 stored
  outside the range is read as it is; only a new value is checked.
- Result: the hearing settings as `rules.get` shows them.

Example: hearing.set request
```json
{ "jsonrpc": "2.0", "id": 41, "method": "hearing.set", "params": { "threshold_db": 80.0 } }
```

Example: hearing.set response
```json
{ "jsonrpc": "2.0", "id": 41, "result": { "alerts_enabled": true, "threshold_db": 80.0, "device_kind_override": "auto", "threshold_min_db": 60.0, "threshold_max_db": 95.0 } }
```

#### `settings.set`

Callers: os_user, pin_session
Family lock: yes

- Parameters, all optional: any field of `settings.get` except `last_backup`, `last_safety_copy` and `ai_last_used`, which only the service writes.
  `window_state` is at most 200 bytes, else `bad_params`.
- Result: the settings after the change, as `settings.get` shows them.
- Setting `close_to_tray_hint_shown` from false to true raises the alert of kind `hint` (section E.5).
- `update_mode` and `retention_months` are settings of the PC, not of one user (scope M of `spec/data-format.md`
  section 3.5). In system mode a caller needs `admin` true to change either one (uid 0 or an elevated token,
  section C). Any other caller gets `not_allowed` with the reason `admin_needed`.
  In user mode the one user owns the PC's Pulse, so the user may change it.
- Errors: `bad_params` for a value out of range, for example a `retention_months` that is not 0, 3, 6, 12 or 24.

Example: settings.set request
```json
{ "jsonrpc": "2.0", "id": 42, "method": "settings.set", "params": { "theme": "light" } }
```

Example: settings.set response
```json
{ "jsonrpc": "2.0", "id": 42,
  "result": { "theme": "light", "launch_at_startup": true, "close_to_tray": true, "close_to_tray_hint_shown": false,
    "language": "", "update_mode": "download_and_ask", "website_tracking": false, "retention_months": 12,
    "first_run_completed": true, "window_state": "", "import_notice_closed": false,
    "last_backup": null, "last_safety_copy": { "utc_ms": 1797145200000, "offset_min": 60 }, "ai_last_used": null } }
```

#### `data.delete_range`

Callers: os_user, pin_session
Family lock: yes

- Parameters: `from`, `to` (days, both included) and `confirmed` (it must be true).
- Result: `rows_deleted` and `days_affected`. The service writes a delete record and recomputes the daily totals
  (spec/data-format.md).
- A face asks the person before it sets `confirmed` to true. A call without it gets `bad_params` (reason
  `not_confirmed`).

Example: data.delete_range request
```json
{ "jsonrpc": "2.0", "id": 43, "method": "data.delete_range", "params": { "from": "2026-12-01", "to": "2026-12-05", "confirmed": true } }
```

Example: data.delete_range response
```json
{ "jsonrpc": "2.0", "id": 43, "result": { "rows_deleted": 412, "days_affected": 5 } }
```

#### `data.delete_all`

Callers: os_user, pin_session
Family lock: yes

- Parameters: `confirmed` (it must be true).
- Result: as `data.delete_range`. It deletes all usage data of the user. Rules and settings stay.
- The app icons go too (`apps.icon`): they show which apps are installed. The icons of the user in the memory of the service
  and the folder `icons/u<user>` of the data folder are deleted. A failed file delete is logged and does not fail the call; the
  icons come back, one app at a time, when an app is in front again.

Example: data.delete_all request
```json
{ "jsonrpc": "2.0", "id": 44, "method": "data.delete_all", "params": { "confirmed": true } }
```

Example: data.delete_all response
```json
{ "jsonrpc": "2.0", "id": 44, "result": { "rows_deleted": 20318, "days_affected": 180 } }
```

#### `data.forget_today`

Callers: os_user, pin_session
Family lock: yes

- Parameters: `confirmed` (it must be true).
- Result: as `data.delete_range`, for today only. The open rows of today close and are deleted, and the live
  counters restart at 0.

Example: data.forget_today request
```json
{ "jsonrpc": "2.0", "id": 45, "method": "data.forget_today", "params": { "confirmed": true } }
```

Example: data.forget_today response
```json
{ "jsonrpc": "2.0", "id": 45, "result": { "rows_deleted": 57, "days_affected": 1 } }
```

#### `data.export`

Callers: os_user, pin_session
Family lock: yes

- Parameters: `folder`, an absolute path of a folder that exists.
- Result: `folder`, `files` (the names written, relative to the folder) and `written_at`. The files are the four
  CSV files of 2.x (data.md section 6). The exact layout is in `spec/data-format.md` section 13: the file names and
  columns are those of 2.x, the `Id` column holds the row id, and the times have no zone, as in 2.x.
- User mode: the service runs as the user, so it writes directly into the folder, as the user. System mode: the
  service writes as the caller, never as itself. This is how the service checks that the caller may write there
  (steps 1 and 2 are the system mode rule. **Built** 2026-12-27, an earlier step point 3, `crates/pulse-service/src/export_as.rs`;
  `backup.create` stays user mode only):
  1. Windows: the service impersonates the client of the pipe, then opens the folder and creates the files. The thread that
     writes acts with a copy of the token of the pipe client, taken when the connection was made, and goes back to the
     service afterwards. This needs a client that opened the system door at the level "impersonation": the door client
     (`pulse-door-client`) does so for the system door only, and it checks that the server is the SYSTEM service in
     session 0 before it sends its first byte (Windows lets a server act as a client only after the server has read a
     message). The door of a user (user mode) stays at the level "identification". A client at the level "identification"
     gets `not_allowed` (reason `cannot_act_as_caller`) and nothing is written.
  2. macOS and Linux: the service starts a short child process (its own program with the word `--export-as-caller`, an empty
     environment), which drops to the user id, the group id and the groups of the caller before it opens the folder, and
     cannot take root back. The service never changes its own identity. On Linux the child first joins the mount namespace
     of the process of the caller, so that it sees the folders as the caller does (the unit has `ProtectHome=yes`, which hides
     /home from the service). The child ends after 120 s at the most. A service that does not run as root writes for no
     user but its own.
  3. The folder must already exist. The service never makes it.
  4. Files are created new. If a file of that name exists, the call stops with `bad_params` (reason
     `file_exists`). Nothing is overwritten. The files are opened relative to the folder that was opened first,
     and links are not followed (macOS and Linux: `openat` on the open folder, `O_EXCL` and `O_NOFOLLOW`, mode 0600; Windows: the
     folder is held open with no right to rename or delete it, and each file is made by `CREATE_NEW` with
     `FILE_FLAG_OPEN_REPARSE_POINT`). A file name is one plain name (letters, digits, `.`, `-`, `_`). In system mode the
     folder is looked at only with the rights of the caller (steps 3 and 5 too): a folder that the caller cannot enter
     is `folder_missing`, as for any caller.
  5. A folder inside the program folder or the data folder of Pulse is refused (`not_allowed`, reason
     `pulse_folder`).
  6. If the caller may not write there, the call fails with `not_allowed` (reason `folder_not_writable`).
- In user mode steps 3 to 6 hold as they are; steps 1 and 2 have nothing to do, because the service is the caller.

Example: data.export request
```json
{ "jsonrpc": "2.0", "id": 46, "method": "data.export", "params": { "folder": "C:\\Users\\anna\\Documents\\PulseExport" } }
```

Example: data.export response
```json
{ "jsonrpc": "2.0", "id": 46,
  "result": { "folder": "C:\\Users\\anna\\Documents\\PulseExport",
    "files": ["ScreenTimePeriods.csv", "AppUsageSessions.csv", "SoundUsageSessions.csv", "FocusSessions.csv"],
    "written_at": { "utc_ms": 1797150600000, "offset_min": 60 } } }
```

#### `data.export_for_pulse_2`

Callers: os_user, pin_session
Family lock: yes

- This is `pulse export --for-pulse-2` (`spec/data-format.md` section 8). It writes the days that Pulse 3 tracked
  into the old Pulse 2 data file, so that Pulse 2.x shows them if the person goes back.
- Parameters, all optional: `to` (the 2.x data folder; the default is the folder of the latest import, and
  without a latest import it is required), `from` (a day; only days on or after it) and `dry_run` (true: count
  and write nothing).
- Result: `target` (the folder), `dry_run`, `written` (rows written; for a dry run, the rows that a real run would write now), `skipped_overlap` (rows skipped because the
  old file already has a row at that time), `not_written` (rows that have no 2.x form, section 8.4) and
  `undo_copy` (the name of the copy `digital_wellbeing.db.before-pulse3` that the call made, or null).
- The service writes as the caller, with the same rules as `data.export` (steps 1, 2 and 6; **built** 2026-12-27
  point 3). In system mode the service reads the rows of the person with its own rights, hands them over as plain data, and
  everything that touches the old folder (the checks of the target, the old data file, the undo copy, the new rows) runs as
  the caller: on a thread that acts as the caller (Windows) or in the short child process (macOS and Linux). The target
  folder is never looked at with the rights of the service. It never writes a file that Pulse 2.x has open.
- Errors: `bad_params` with the reason `pulse2_running` (Pulse 2.x runs), `no_target` (no `to` and no earlier
  import) or `file_missing` (no old data file at the target). `not_allowed` (reason `folder_not_writable`, and in system mode on
  Windows `cannot_act_as_caller`: the client opened the door at the level "identification", so the service cannot write as the caller).
- An `mcp` client gets `needs_confirm`, as for every change call. The face tells the person before the confirm that
  the old file is plain and not locked.

Example: data.export_for_pulse_2 request
```json
{ "jsonrpc": "2.0", "id": 47, "method": "data.export_for_pulse_2", "params": { "dry_run": true } }
```

Example: data.export_for_pulse_2 response
```json
{ "jsonrpc": "2.0", "id": 47,
  "result": { "target": "C:\\Users\\anna\\AppData\\Local\\Pulse", "dry_run": true, "written": 0,
    "skipped_overlap": 0, "not_written": 3, "undo_copy": null } }
```

#### `logs.export`

Callers: os_user, pin_session
Family lock: yes

- Parameters and result: the same as `data.export`, and the same rules for the folder (it must exist, files are
  created new, the service writes as the caller). The files are the log files of the last 7 days (`logs/` of the
  data folder, `spec/data-format.md` section 1.3). They hold no usage data (section G), so a person may send them
  with a crash note. Pulse sends nothing by itself.

Example: logs.export request
```json
{ "jsonrpc": "2.0", "id": 48, "method": "logs.export", "params": { "folder": "C:\\Users\\anna\\Documents\\PulseLogs" } }
```

Example: logs.export response
```json
{ "jsonrpc": "2.0", "id": 48,
  "result": { "folder": "C:\\Users\\anna\\Documents\\PulseLogs",
    "files": ["pulse-2026-12-12.log", "pulse-2026-12-13.log"],
    "written_at": { "utc_ms": 1797150600000, "offset_min": 60 } } }
```

#### `backup.create`

Callers: os_user, pin_session
Family lock: yes

- Parameters: `folder`, an absolute path of a folder that exists, and `zip` (optional, default true).
- Result: `path` (the new zip file, or the new backup folder, inside `folder`), `zip`, `files` (the names inside),
  `bytes`, `created_at` and `format` (the format number of the data file inside).
- The name is `pulse-backup-yyyy-MM-dd_HHmmss` (local time) with `.zip` for a zip. The zip holds `pulse3.db`, `pulse.key`
  and `manifest.json` (format number, Pulse version, time, name of the PC); the folder holds the same three files.
  The data file is a copy made with SQLite's online backup call, never a copy of the open file, and the key is the key of
  the data file. The tracking goes on while the copy is made.
- The rules for the folder are those of `data.export` (steps 3 to 6): it must exist, nothing is overwritten (`file_exists`),
  and a folder inside the program folder or the data folder of Pulse is refused (`pulse_folder`). The files are written on
  a thread of their own, so a slow or hanging folder does not stop the other calls; the answer comes when the files are
  written. In user mode only, as `data.export`.
- Errors: `bad_params` with the reason `folder_not_absolute`, `folder_missing` or `file_exists`. `not_allowed` (reasons
  `pulse_folder`, `folder_not_writable`).

Example: backup.create request
```json
{ "jsonrpc": "2.0", "id": 54, "method": "backup.create", "params": { "folder": "C:\\Users\\anna\\Documents\\PulseBackups" } }
```

Example: backup.create response
```json
{ "jsonrpc": "2.0", "id": 54,
  "result": { "path": "C:\\Users\\anna\\Documents\\PulseBackups\\pulse-backup-2026-12-13_093000.zip", "zip": true,
    "files": ["pulse3.db", "pulse.key", "manifest.json"], "bytes": 482304,
    "created_at": { "utc_ms": 1797150600000, "offset_min": 60 }, "format": 2 } }
```

#### `backup.restore`

Callers: os_user, pin_session
Family lock: yes

- Parameters: `path`, an absolute path of a backup zip file or of a backup folder. It may also be the backup zip that
  Pulse 2.x made (`pulse-backup-<date>.zip` with `digital_wellbeing.db`).
- Result: `restored_from`, `from_pulse_2`, `days` (how many days hold a total now), `kept_copy` (the name of the safety
  copy of the data from before, in `safety/` of the data folder) and `done_at`.
- The order is fixed, and a failed step stops the restore with the data unchanged: (1) the backup is checked and a new file
  is made from it in `restore-tmp/` of the data folder: the backup opens, its format number is known, the manifest fits, its
  own check passes. A backup with a higher format number is refused. (2) The current data is kept as one more safety copy
  (`safety/before-restore-<ms>.db`; the newest 3 stay; a delete of data removes them too). (3) The new file is put in place
  in one write transaction of the data file. (4) The answer says what was done, and `rules.changed`, `settings.changed` and
  `usage.changed` follow, so that an open face reads the new data. `restore-tmp/` is removed.
- A Pulse 2.x backup zip goes through the importer (data-format section 6): a new file is made from it, then (2) to (4)
  hold as above. The days that Pulse 3 tracked and that are not in the backup are not in the new data; the safety copy
  holds them.
- While steps (1) to (3) run, every call that needs the data returns `data_not_ready` (section D). The call that restores
  is answered after them. The key of the data file does not change: the data of the backup is written with the key that is
  in use.
- The data of the backup becomes the data of the person who restores. If the backup holds one person and the system user of
  that person is not this one, that person becomes this one (a backup of another PC restores here).
- Errors: `bad_params` with the reason `path_not_absolute`, `backup_missing` (the file is not there), `backup_not_a_backup`
  (a zip with no Pulse data file, no manifest, or no key file), `backup_damaged` (the zip does not read, the key does not
  fit, the check failed) or `backup_newer_format` (the backup has a higher format number than this Pulse knows).
- An `mcp` client gets `needs_confirm`, as for every change call. The sentence says that all data is replaced.

Example: backup.restore request
```json
{ "jsonrpc": "2.0", "id": 55, "method": "backup.restore", "params": { "path": "C:\\Users\\anna\\Documents\\PulseBackups\\pulse-backup-2026-12-13_093000.zip" } }
```

Example: backup.restore response
```json
{ "jsonrpc": "2.0", "id": 55,
  "result": { "restored_from": "C:\\Users\\anna\\Documents\\PulseBackups\\pulse-backup-2026-12-13_093000.zip",
    "from_pulse_2": false, "days": 180, "kept_copy": "before-restore-1797150660000.db",
    "done_at": { "utc_ms": 1797150660000, "offset_min": 60 } } }
```

#### `backup.inspect`

Callers: os_user, pin_session
Family lock: no

- Parameters: `path`, an absolute path of a backup zip file or of a backup folder (also the zip of Pulse 2.x). It is what
  2.x `ReadManifest` showed before a restore: the face shows the date of the backup and asks "restore it?".
- Result: `path`, `valid`, `reason`, `created_at`, `app_version`, `from_pulse_2` and `size_bytes`.
  - `valid` is true when the manifest of the backup can be read and its format number is not higher than this Pulse knows.
    It is not the full check of `backup.restore` (a damaged file is found there, with `backup_damaged`).
  - `reason` is null when valid, else `backup_missing` (no file or folder there), `backup_not_a_backup` (no manifest that can
    be read) or `backup_newer_format` (made by a newer Pulse).
  - `created_at` and `app_version` come from the manifest; both are null when none can be read. `from_pulse_2` is true for a
    backup made by Pulse 2.x. `size_bytes` is the size of the zip file, or of the files of the folder; 0 when it is not there.
- Nothing is changed and nothing but the manifest is read. The file work runs on a thread of its own, as for `backup.create`,
  so a path on a slow network drive does not stop the door. It takes a path, so it is not for a dashboard, a linked PC or a read
  key.
- Errors: `bad_params` with the reason `path_not_absolute`. A path that is not a backup is not an error: `valid` is false.

Example: backup.inspect request
```json
{ "jsonrpc": "2.0", "id": 56, "method": "backup.inspect", "params": { "path": "C:\\Users\\anna\\Documents\\PulseBackups\\pulse-backup-2026-12-13_093000.zip" } }
```

Example: backup.inspect response
```json
{ "jsonrpc": "2.0", "id": 56,
  "result": { "path": "C:\\Users\\anna\\Documents\\PulseBackups\\pulse-backup-2026-12-13_093000.zip", "valid": true, "reason": null,
    "created_at": { "utc_ms": 1797150600000, "offset_min": 60 }, "app_version": "3.0.0", "from_pulse_2": false, "size_bytes": 482304 } }
```

#### `data.delete_pulse_2`

Callers: os_user, pin_session
Family lock: yes

- This is "also delete my Pulse 2 data" (`spec/data-format.md` section 5.5). It deletes the old Pulse 2.x data
  folders of the caller (found as in data-format 6.1, never from a path in the message). Pulse 3 never does this
  by itself. A person starts it, after Pulse has asked once if the old data should go too.
- Parameters: `confirmed` (it must be true; a call without it gets `bad_params`, reason `not_confirmed`).
- Result: `folders_deleted` and `files_deleted`.
- An `mcp` client only gets `needs_confirm`. A person answers in a face. The AI never deletes the old data.
- Errors: `bad_params` with the reason `pulse2_running` when Pulse 2.x runs.

Example: data.delete_pulse_2 request
```json
{ "jsonrpc": "2.0", "id": 49, "method": "data.delete_pulse_2", "params": { "confirmed": true } }
```

Example: data.delete_pulse_2 response
```json
{ "jsonrpc": "2.0", "id": 49, "result": { "folders_deleted": 1, "files_deleted": 6 } }
```

#### `import.start`

Callers: os_user, pin_session
Family lock: yes

- Parameters: none. It looks for the old Pulse 2.x data folders of the caller (data-format 6.1) and imports each
  one that has not been imported yet. The first start of Pulse 3 does the same by itself. This call is for the
  button in the settings screen.
- Result: `sources_found` (folders that wait for an import) and `started` (false when there is nothing to import).
  The state is read with `import.state` and the event `import.progress`.
- While the import runs, every call that needs the data returns `data_not_ready` (section D).

Example: import.start request
```json
{ "jsonrpc": "2.0", "id": 53, "method": "import.start", "params": {} }
```

Example: import.start response
```json
{ "jsonrpc": "2.0", "id": 53, "result": { "sources_found": 1, "started": true } }
```

#### `import.light`

Callers: os_user
Family lock: no

- Parameters: `move_token` (optional text). The move from the light version to the full version (`spec/data-format.md` section 6.7). The
  service of the PC finds the data folder of the light version (`%LocalAppData%\Pulse3`) of the verified caller from the profile
  of the caller's account, never from the call, and refuses a folder or a file that is a link out of that profile. It reads a
  consistent copy of the light file, writes the rows of the caller into the file of this PC in one transaction (the device is
  taken over, or added as an earlier file of this PC; rows keep their counter), makes the day totals again from the rows and
  compares every field of `day_total`, `day_app` and `day_site` with the light file. One difference rolls the whole move back.
  The light folder is never changed. `move_token` is the one-time token that the elevated install of the move left where only SYSTEM and
  administrators can read it (`installer/windows/Pulse.wxs`). After a failed move the service removes its own install only when the call
  presents that token (and the service is under 20 minutes old, no family mode is on, and no move passed before); without it the call
  only reports. A token is used once, and a wrong token spends nothing.
- Result: `moved` (true when the data is in the file and every day total is the same), `rows` (usage rows written),
  `days_compared`, `reason` (null when moved; else `not_full_version`, `no_light_data`, `totals_differ` or `failed`) and `message`
  (one plain sentence in English for the log). A fault is an answer with `moved` false, not an error, so the light version can
  say in its own words what happened and stay light. A row that was still open in the light file is not carried. After a move the
  rules of the person are read again and `rules.changed` and `settings.changed` follow.
- In user mode (the light version) the answer is `moved` false with the reason `not_full_version`.

Example: import.light request
```json
{ "jsonrpc": "2.0", "id": 57, "method": "import.light", "params": {} }
```

Example: import.light response
```json
{ "jsonrpc": "2.0", "id": 57, "result": { "moved": true, "rows": 18420, "days_compared": 212, "reason": null, "message": "The data of the light version is in the file of this PC; every day total is the same." } }
```

#### `update.check`

Callers: os_user, pin_session
Family lock: no

- Parameters: none. It looks in the update feed now, in every update mode (the mode "only when I check" has no check in
  the background, and this is the check that the person asks for). It does not wait for the feed: the answer is the state
  at once (`checking`), and the end of the check comes as the event `update.changed`. When a newer version is found, the
  modes "download and ask" and "install automatically" download it (`downloading`, then `ready`); in the mode "only when I
  check" the state stays `available` until `update.install`. When a check runs already, the call changes nothing and answers
  the state.
- Result: the same fields as `update.status`.
- Errors: `not_available` with the reason `dev_build`, `store`, `no_source`, `system_updater` or `init_failed` when `update.status` says `unavailable`.
- The tray item "Check for Updates" is `sys.tray_action` with the word `check_updates`; the service runs this call.

Example: update.check request
```json
{ "jsonrpc": "2.0", "id": 54, "method": "update.check", "params": {} }
```

Example: update.check response
```json
{ "jsonrpc": "2.0", "id": 54,
  "result": { "state": "checking", "current_version": "3.0.0", "available_version": null,
    "last_checked": null, "reason": null, "message": null } }
```

#### `update.install`

Callers: os_user, pin_session
Family lock: no

- Parameters: none. It installs the newer version that `update.status` names: it downloads the package when that is not
  done yet, then hands over to the updater program (`Update.exe` of Velopack) and the service stops by itself
  (`service.stopping` with the reason `update`). The updater replaces the service, the helper, the shell and `pulse` together
  and starts the service again, so the tracking loses 10 s at most. The answer comes before the stop, with the state
  `installing` (or `downloading` when the package is not downloaded yet; the hand-over follows when it is).
- Result: the same fields as `update.status`.
- Errors: `bad_params` with the reason `no_update` when no newer version was found. `not_available` as `update.check`.
- An `mcp` client gets `needs_confirm`, as for every change call.

Example: update.install request
```json
{ "jsonrpc": "2.0", "id": 55, "method": "update.install", "params": {} }
```

Example: update.install response
```json
{ "jsonrpc": "2.0", "id": 55,
  "result": { "state": "installing", "current_version": "3.0.0", "available_version": "3.1.0",
    "last_checked": { "utc_ms": 1797150600000, "offset_min": 60 }, "reason": null, "message": null } }
```

#### `developer.set`

Callers: os_user, pin_session
Family lock: yes

- Parameters: `on` (a boolean), and optionally `bridge` (a boolean: switch the local web address of section E.9 on or off) and `port`
  (1024 to 65535: the port of the local web address; the default is 47821). Developer mode is off by default, and so is the
  local web address. Both are kept in the data folder (file `developer.json`), so they stay when the service restarts.
  The local web address listens only while `on` and `bridge` are both true, and only on `127.0.0.1`. When Pulse serves every user
  of the PC (system mode) it is `not_available`.
- With the mode on, a `tool` client may use every change call, except `developer.set`, `keys.*`, `pin.*` and `family.set`. In family mode developer
  mode needs the PIN (`developer.set` has `Family lock: yes`), and a `tool` is an `os_user`, so it gets `pin_required` for every
  call that has the lock. With the mode off, a
  `tool` client gets `not_allowed` (reason `client_kind`) for every change call. The mode also lets a read key work: a read
  key is refused while the mode is off.
- Only the faces of Pulse (`tray`, `screen`, `cli`) may make this call. An `mcp`, `dashboard` or `tool` client gets
  `not_allowed`, also with the mode on.
- Result: `on`, the mode now, and `address` (`127.0.0.1:<port>`) when the local web address listens now (left out otherwise).
- Errors: `bad_params` with the reasons `port_bad` (below 1024) and `port_busy` (the port is in use: the web address stays off).

Example: developer.set request
```json
{ "jsonrpc": "2.0", "id": 56, "method": "developer.set", "params": { "on": true } }
```

Example: developer.set response
```json
{ "jsonrpc": "2.0", "id": 56, "result": { "on": true } }
```

#### `keys.create`

Callers: os_user, pin_session
Family lock: yes

- Parameters: `label` (1 to 60 characters, no control characters: what the key is for).
- It makes a read-only key. The key opens the reads only: the local web address (section E.9) takes a read key
  and runs nothing that is not in the class read. The result holds the key in `key`. This is the only time that the key is
  shown. The service keeps only the SHA-256 of the key, in the file `developer.json`. The key starts with `pulse_rk_`. It
  is never written to a log.
- At most 10 keys exist at one time.
- Result: `id` (8 hex digits), `label`, `key`, `created_at`.
- Errors: `bad_params` with the reason `bad_label` (field `label`) or `too_many_keys`.
- Client kinds: as `developer.set`.

Example: keys.create request
```json
{ "jsonrpc": "2.0", "id": 57, "method": "keys.create", "params": { "label": "my script" } }
```

Example: keys.create response
```json
{ "jsonrpc": "2.0", "id": 57,
  "result": { "id": "a1b2c3d4", "label": "my script",
    "key": "pulse_rk_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
    "created_at": { "utc_ms": 1797150600000, "offset_min": 60 } } }
```

#### `keys.list`

Callers: os_user, pin_session
Family lock: yes

- Parameters: none.
- Result: `developer` (the mode now), `keys`, each with `id`, `label` and `created_at`, and `address` (the local web address that
  listens now, left out when none does). It never holds a key.
- Client kinds: as `developer.set`.

Example: keys.list request
```json
{ "jsonrpc": "2.0", "id": 58, "method": "keys.list", "params": {} }
```

Example: keys.list response
```json
{ "jsonrpc": "2.0", "id": 58,
  "result": { "developer": true,
    "keys": [ { "id": "a1b2c3d4", "label": "my script", "created_at": { "utc_ms": 1797150600000, "offset_min": 60 } } ] } }
```

#### `keys.revoke`

Callers: os_user, pin_session
Family lock: yes

- Parameters: `id` of a key.
- The key stops working at once.
- Result: `id`.
- Errors: `bad_params` with the reason `no_such_key`.
- Client kinds: as `developer.set`.

Example: keys.revoke request
```json
{ "jsonrpc": "2.0", "id": 59, "method": "keys.revoke", "params": { "id": "a1b2c3d4" } }
```

Example: keys.revoke response
```json
{ "jsonrpc": "2.0", "id": 59, "result": { "id": "a1b2c3d4" } }
```

#### `pin.open`

Callers: os_user
Family lock: no

- Parameters: `pin` (the PIN that the parent typed, as text).
- Family mode must be on, else `bad_params` with the reason `family_off`.
- A right PIN turns this connection into a PIN session (caller `pin_session`). The session is bound to the user of the connection
  and to this connection: another connection of the same user stays `os_user`, and the session ends when the connection ends.
  It also ends with `pin.close`, with `family.set` that switches family mode off, and the unlock time after `pin.open`
  (5, 10 or 30 minutes; 0 means no time end, "until I lock it"; a call, also a read, does not move the end; a lock or sign-out of the screen ends it; the clock is the monotonic clock of the service, so a change of the PC's
  clock moves nothing).
- A wrong PIN gets `bad_params` with the reason `pin_wrong`. Wrong tries are counted in a row and kept in the data file
  (`device.family.wrong`), so a restart does not clear them. From the 5th wrong try in a row each one starts a wait: 1 minute,
  then 2, 4, 8 and so on, at most 1 hour. While the wait runs, `pin.open` answers `busy` with `retry_after_ms` and does not
  look at the PIN, and such a call is not counted. A right PIN sets the count to 0. The same `retry_after_ms` is in the error of
  the wrong try that starts a wait, and `wait_seconds` of `status.get` shows the rest of the wait.
- The parent sees the wrong tries. The same count says how many wrong PINs were
  typed since the last right one, and `device.family.last_wrong_ms` keeps the moment of the last one. A right PIN carries both in
  its result (`wrong_tries`, `last_wrong_ms`) and then sets both to 0: the parent sees the count once, at the moment the right PIN
  is typed, and a second right PIN shows 0. Nothing shows the count before a right PIN, so the child's screen never carries it
  and `status.get` has no such field. A restart keeps both. The count and the wait are one number, so a wait that ends does not
  clear it.
- Each try is a full hash. One user may make 10 tries at once, and then one try each second, right or wrong. A call over that
  limit gets `busy` with `retry_after_ms` 1000, does not look at the PIN, and is not counted as a wrong try.
- Only the faces of Pulse (`screen`, `cli`, `tray`) may make this call. An `mcp`, `dashboard` or `tool` client gets
  `not_allowed`, also in developer mode. The PIN is never written to a log or to the data file: only its slow hash is kept
  (`family.set`).
- Result: `expires_after_seconds` (600), `wrong_tries` (the wrong PINs since the last right one, 0 when none) and `last_wrong_ms` (UTC
  milliseconds of the last one, 0 when none).
- Errors: `bad_params` (`family_off`, `pin_wrong`), `busy`, `not_allowed` (a connection that is a PIN session already).

Example: pin.open request
```json
{ "jsonrpc": "2.0", "id": 60, "method": "pin.open", "params": { "pin": "482916" } }
```

Example: pin.open response
```json
{ "jsonrpc": "2.0", "id": 60, "result": { "expires_after_seconds": 600, "wrong_tries": 0, "last_wrong_ms": 0 } }
```

#### `pin.close`

Callers: pin_session
Family lock: no

- Parameters: none. The connection is an `os_user` connection again. Nothing else changes.
- Result: `{}`.

Example: pin.close request
```json
{ "jsonrpc": "2.0", "id": 61, "method": "pin.close", "params": {} }
```

Example: pin.close response
```json
{ "jsonrpc": "2.0", "id": 61, "result": {} }
```

#### `family.set`

Callers: os_user, pin_session
Family lock: yes

- Parameters: `on` (a boolean), `pin` (optional; exactly 6 digits, else `bad_params` with the reason `bad_pin_length`; an easy PIN is `bad_params` with the reason
  `pin_too_easy`, see below), `user`
  (optional; the user name on macOS and Linux, or the whole system id such as `501:anna`, and the SID on Windows) and
  `unlock_minutes` (optional; the unlock time, see below).
- The PIN rule: a new PIN is exactly 6 digits (0 to 9). Fewer, more, or anything that
  is not a digit is `bad_pin_length`. An easy PIN is refused as `pin_too_easy`. A PIN is easy when it is: all one digit (000000,
  111111); a straight run up or down, where 9 and 0 are next to each other (123456, 654321, 567890); two digits three times
  (121212); three digits twice (123123); or three pairs that make a straight run (112233, 665544). The list is these five shapes
  and nothing more (no word list, no dates). The check runs for every call that sets a PIN, with or without `user`, before any
  other check of it, and the error never repeats the PIN. A PIN set before this rule stays valid for `pin.open`.
- `on` true with family mode off: switches family mode on. `pin` is needed (`bad_params`, reason `field_missing`). The first time
  needs no PIN session, because the lock has no effect while family mode is off. On a PC-wide install (system mode) only an
  administrator may switch it on and set the PIN: the administrator names the child in `user`, and the
  child must have used Pulse once. A caller who is no administrator gets `not_allowed` with the reason `admin_needed`, also when
  it names itself. `user` with `on` false is `bad_params` (`user_needs_on`); an unknown `user` is `bad_params` (`unknown_user`).
  An administrator may also set a new PIN for a child whose family mode is on. The call is refused with `not_allowed` and
  - the reason `light_install` in the light version (`run_mode` `user`): the service runs as the child, and the child can remove
    it, so family mode cannot hold;
  - the reason `child_is_admin` when the account of the caller is an administrator (an elevated token or a filtered
    administrator token on Windows; uid 0, or a member of the group `admin` on macOS or `sudo`, `wheel` or `admin` on Linux): an
    administrator can remove Pulse and change the lock. The screen says so and says how to fix it: make a standard account for
    the child.
- **Remove Pulse on the light version while family mode is on** (a speed bump only). `status.get` then shows
  `family.on` and `family.light` both true. The uninstall hook of the program (`pulse-app --veloapp-uninstall`, `crates/pulse-update`,
  `flow::run`) asks for the parent's PIN before its first page: it opens the service of the person, reads `status.get`, and when both
  are true it shows a PIN page and checks the PIN with `pin.open` (three tries; a wait after wrong tries, a closed page, or no time left
  counts as no PIN). Without the right PIN no choice page is shown and the answer is "keep my data" (`Choice::Keep`). It is a speed
  bump, not a lock: the hook cannot stop the removal (Update.exe removes the program in every case), the child who installed the light
  version stays able to remove the program, and nothing is asked when the service does not answer (it cannot say whether family mode is
  on). The notice C6 of the screen ("family mode cannot hold on the light version") says so. The full version needs an administrator to
  remove Pulse, so nothing is asked there.
- `on` true with family mode on: only a PIN session may call (the lock). With `pin` it changes the PIN; without, nothing changes.
- `unlock_minutes`: how long a PIN session lasts after `pin.open`. The parent chooses 5, 10 or 30 minutes, or 0
  for "until I lock it" (the session then ends with `pin.close`, with a lock or sign-out of the screen, with the connection, or with
  family mode off). The default is 10. Any other value is `bad_params` with the reason `bad_unlock`. It needs family mode on
  (`bad_params`, `family_off`) and, because the call has `Family lock: yes`, a PIN session. With `user` it is `bad_params`
  (`unlock_not_with_user`): an administrator who switches family mode on starts it at the default. A new PIN keeps the chosen
  time; switching family mode off resets it to 10. It is kept in `device.family.unlock_minutes`.
- `on` false: switches family mode off and removes the PIN. Only a PIN session may call. The rules stay. Every PIN session of the
  user ends.
- The PIN is kept only as a slow hash with a salt (Argon2id, 19 MiB, 2 passes, 1 lane, a new salt of 16 random bytes each time;
  `spec/data-format.md` 3.5, `device.family.pin`). The PIN is never written to a log, an event or the data file.
- A forgotten PIN: there is no door call for it. An administrator of that PC resets it with
  `pulse-service --family-reset <user>` while the service is stopped. `<user>` is the user name on macOS and Linux (or the whole
  system id, such as `501:anna`), and the account name or the SID on Windows. The word switches family mode off for that user and
  removes the PIN, as `family.set` with `on` false does; the rules stay and the goal stays. It writes one line to the log of the
  service (`family mode was reset for the user <user> by the administrator <id>`; never a PIN). It refuses, and changes nothing,
  when the service runs (it holds the data file), when the caller is not an administrator (an elevated token on Windows, root on
  macOS and Linux), when there is no data file, and for a user that the data file does not know. Exit code 0: done, or family mode
  was off for the user; 1: refused or failed; 2: no user named. A parent then sets a new PIN with `family.set`. The texts are
  `Family_Reset_*`, and `pulse-service --help` shows the word (`Service_Help`).
- Only the faces of Pulse (`screen`, `cli`, `tray`) may make this call; an `mcp`, `dashboard` or `tool` client gets
  `not_allowed`.
- Family mode never hides Pulse: no call hides the tray, the screen or an alert. The child can always read every rule
  (`rules.get`, `controls.get`) and their own data: every read call has `Family lock: no`.
- Result: the state of family mode for the caller, as `status.get` shows it in `family`.
- The example below is the call of an administrator for the child `annakid`.
- Errors: `bad_params` (`bad_pin_length`, `pin_too_easy`, `field_missing`, `user_needs_on`, `unknown_user`), `not_allowed` (`light_install`,
  `child_is_admin`, `admin_needed`), `pin_required`.

Example: family.set request
```json
{ "jsonrpc": "2.0", "id": 62, "method": "family.set", "params": { "on": true, "pin": "482916", "user": "annakid" } }
```

Example: family.set response
```json
{ "jsonrpc": "2.0", "id": 62,
  "result": { "on": true, "light": false, "child_is_admin": false, "pin_session": false, "unlock_minutes": 10, "wait_seconds": 0 } }
```

#### `family.users`

Callers: os_user, pin_session
Family lock: no

- Parameters: none. Only on a PC-wide install (system mode), and only for an administrator account: the accounts that an
  administrator may name in `family.set` `user`. It reads only, and changes nothing.
- Result: `users`, each with `user` (the whole system id, to give in `family.set` `user`; the screen never shows it), `name` (the
  account name for a person to read: the user name on macOS and Linux, the account name on Windows; if the system cannot tell it,
  the id stands in and the service logs a line) and `on` (family mode is on for that account now). It lists every account that has used Pulse once, except the caller's own and the account that runs the service. An
  administrator account may be in the list: `family.set` refuses it with `child_is_admin`.
- Errors: `not_allowed` (`light_install`, `admin_needed`).
- Only the faces of Pulse (`screen`, `cli`, `tray`) may make this call; an `mcp`, `dashboard` or `tool` client gets
  `not_allowed`.

Example: family.users request
```json
{ "jsonrpc": "2.0", "id": 63, "method": "family.users", "params": {} }
```

Example: family.users response
```json
{ "jsonrpc": "2.0", "id": 63, "result": { "users": [ { "user": "701:annakid", "name": "annakid", "on": false } ] } }
```

#### `insights.act`

Callers: os_user, pin_session
Family lock: yes

- Parameters: `id` (an insight of `spec/insights.md` section 4).
- It runs the one change call that the insight names (`action.call` of `insights.list`, with those `params`), for the
  week that `insights.list` shows with no `date`. It does nothing else: the call has the same caller rules and the same
  confirm rules as if the caller had made it. A call from an `mcp` client changes nothing and returns `needs_confirm`
  for that change call (section E.4); the person confirms the change, not the insight.
- Result: `id`, `call` (the change call that ran), `result` (the answer of that call) and `changed` (an addition: what the
  act changed). When the change worked, the insight is hidden for 7 days, as after `insights.dismiss`.
- `changed`: `control` (as in `insights.list`), `target` (the app key of a limit or a block; `null` for the other controls), `before` and
  `after` (the rule as `rules.get` shows it before and after: a limit as an entry of `limits`, `null` as `before` when the app had no limit;
  the wind-down; the break reminder; for a focus session `before` is `null` and `after` is the session that started) and `undoable`
  (true when `insights.undo` can put the old value back). The service keeps the last act (the change call that restores the old value) in
  the setting `device.insights.last_act` (`spec/data-format.md` 3.5): a new act replaces it, and the act of an `mcp` client that a person
  confirmed (section E.4) is not kept, because it runs as its change call.
- Errors: `bad_params` with the reason `unknown_insight` (not an id of the spec), `insight_not_found` (the insight
  does not hold for this week) or `no_action` (the insight has no action). The errors of the change call itself come as
  they are.

Example: insights.act request
```json
{ "jsonrpc": "2.0", "id": 161, "method": "insights.act", "params": { "id": "limit_passed" } }
```

Example: insights.act response
```json
{ "jsonrpc": "2.0", "id": 161,
  "result": { "id": "limit_passed", "call": "limit.put",
    "result": { "app": "beta", "name": "Beta", "enabled": true, "daily_minutes": 180, "schedule": null,
      "enforcement": "block", "remind_every_minutes": null, "used_seconds_today": 0, "updated": { "utc_ms": 1797231600000, "offset_min": 60 } },
    "changed": { "control": "block", "target": "beta",
      "before": { "app": "beta", "name": "Beta", "enabled": true, "daily_minutes": 180, "schedule": null,
        "enforcement": "warn", "remind_every_minutes": null, "used_seconds_today": 0, "updated": { "utc_ms": 1797145200000, "offset_min": 60 } },
      "after": { "app": "beta", "name": "Beta", "enabled": true, "daily_minutes": 180, "schedule": null,
        "enforcement": "block", "remind_every_minutes": null, "used_seconds_today": 0, "updated": { "utc_ms": 1797231600000, "offset_min": 60 } },
      "undoable": true } } }
```

#### `insights.undo`

Callers: os_user, pin_session
Family lock: yes

(an addition: a new call).

- Parameters: `id` (an insight of `spec/insights.md` section 4).
- It takes back the last `insights.act` of that insight: it runs the one change call that puts the old value back (`limit.put` with the
  old limit, or `limit.delete` when the app had none; `winddown.set` or `break.set` with the old values; `focus.stop` for a focus session),
  with the caller of this call. Only the last act counts, and only in the week of the act (Monday to Sunday of its local day): after that the
  answer is `bad_params` with the reason `too_late`. It works once: the record of the act is cleared. The insight is no longer hidden, so
  `insights.list` shows it again.
- Caller rules as for `insights.act`: the family lock, and from an `mcp` client `needs_confirm` with the summary of the take-back (section
  E.4). The restoring call has its own rules and errors, which come as they are.
- Result: `id`, `call` (the change call that ran) and `result` (its answer).
- Errors: `bad_params` with the reason `unknown_insight`, `nothing_to_undo` (no act of this insight is kept, or it was undone already) or
  `too_late` (the week of the act is over).

Example: insights.undo request
```json
{ "jsonrpc": "2.0", "id": 163, "method": "insights.undo", "params": { "id": "limit_passed" } }
```

Example: insights.undo response
```json
{ "jsonrpc": "2.0", "id": 163,
  "result": { "id": "limit_passed", "call": "limit.put",
    "result": { "app": "beta", "name": "Beta", "enabled": true, "daily_minutes": 180, "schedule": null,
      "enforcement": "warn", "remind_every_minutes": null, "used_seconds_today": 0, "updated": { "utc_ms": 1797231600000, "offset_min": 60 } } } }
```

#### `insights.restore`

Callers: os_user, pin_session
Family lock: no

(an addition: a new call).

- Parameters: `id` (an insight of `spec/insights.md` section 4).
- It shows a hidden insight again: the dismissal of `insights.dismiss` (or of `insights.act`) is removed from the setting
  `device.insights.dismissed`. It changes no rule.
- Result: `id` and `was_hidden` (true when the insight was hidden now; false when there was nothing to show again).
- Errors: `bad_params` with the reason `unknown_insight`.

Example: insights.restore request
```json
{ "jsonrpc": "2.0", "id": 164, "method": "insights.restore", "params": { "id": "goal_streak" } }
```

Example: insights.restore response
```json
{ "jsonrpc": "2.0", "id": 164, "result": { "id": "goal_streak", "was_hidden": true } }
```

#### `insights.dismiss`

Callers: os_user, pin_session
Family lock: no

- Parameters: `id` (an insight of `spec/insights.md` section 4).
- It hides the insight from `insights.list` for 7 days: dismissed on day D, hidden through day D + 6, shown again on day
  D + 7 if it still holds. The day is kept in the setting `device.insights.dismissed` (`spec/data-format.md` 3.5).
- Result: `id` and `back_on` (the first day on which the insight can show again).
- Errors: `bad_params` with the reason `unknown_insight`.

Example: insights.dismiss request
```json
{ "jsonrpc": "2.0", "id": 162, "method": "insights.dismiss", "params": { "id": "goal_streak" } }
```

Example: insights.dismiss response
```json
{ "jsonrpc": "2.0", "id": 162, "result": { "id": "goal_streak", "back_on": "2026-12-21" } }
```

#### `controls.set`

Callers: os_user, pin_session, linked_device
Family lock: yes

- Parameters: `control` (`time_limit`, `block`, `bedtime`, `focus_session` or `break`), and these optional ones:
  `enabled` (the switch), `number` (the number) and `target` (for `time_limit` and `block`: an app key). At least one of `enabled` and `number` is given.
- It makes the one change call that the control stands for, with the same checks and the same effects as a call of that
  name (the same `rules.changed` event, the same confirm flow for an `mcp` client). The result is the same as `controls.get`.
  - `time_limit` and `block`: `limit.put` for `target`. With a limit that exists, the parameters that the call does not
    name stay as they are: the schedule, the reminder time, and the level `hide` of a block. `number` is the minutes a
    day (0 to 1440). The `control` sets the level of the limit: `warn` for `time_limit`, `block` for `block`, except that a
    `block` keeps a level `hide`. With no limit yet, `number` is needed. `enabled` is true when it is not given.
  - `bedtime`: `winddown.set` with `enabled` and `start_minute` = `number` (a time in steps of 30 minutes after local
    midnight). The end, the notice and the cue stay as they are.
  - `break`: `break.set` with `enabled` and `interval_minutes` = `number` (15, 20, 30, 45 or 60).
  - `focus_session`: `enabled` true is `focus.start` with `minutes` = `number` (1 to 240; the default length when it is not
    given). `enabled` false is `focus.stop`. `enabled` is needed.
- Errors: `bad_params` with the reason `nothing_to_set` (neither `enabled` nor `number`), `needs_target` (`time_limit` or
  `block` with no `target`), `needs_number` (a new limit with no `number`), `unknown_category` (a key that starts with `category:`), `unknown_site` (a key that starts with `site:`), `needs_enabled` (`focus_session` with no `enabled`), `out_of_range` (a number that the call refuses),
  `unknown_word`; and the errors of the call that it makes (for example `no_cap_no_schedule`, `no_focus_session`).

Example: controls.set request
```json
{ "jsonrpc": "2.0", "id": 171, "method": "controls.set",
  "params": { "control": "time_limit", "target": "steam", "number": 90 } }
```

Example: controls.set response
```json
{ "jsonrpc": "2.0", "id": 171,
  "result": {
    "time_limits": [ { "control": "time_limit", "target_kind": "app", "target": "steam", "name": "Steam",
      "enabled": true, "minutes": 90, "used_seconds_today": 0, "reached": false, "more_time_available": false } ],
    "blocks": [ { "control": "block", "target_kind": "app", "target": "discord", "name": "Discord",
      "enabled": true, "minutes": 60, "used_seconds_today": 0, "reached": false, "more_time_available": false } ],
    "bedtime": { "enabled": true, "start_minute": 1320, "end_minute": 420, "lock": true },
    "focus_session": { "enabled": false, "minutes": 25 },
    "break": { "enabled": true, "minutes": 20 } } }
```

#### `limit.more_time`

Callers: os_user, pin_session
Family lock: yes

- Parameters: `app` (the key of a limit, as in `rules.get`: an app key).
- "More time": a limit that is reached is set aside for 5 minutes. It does
  nothing in that time. When the 5 minutes end, the limit acts at once again if it still holds, and the call can be made
  again, like a clock timer. Each limit can take up to 1 hour in all (12 steps of 5 minutes) for each local day; after that
  the only way is to raise the limit (`limit.put`). The time taken is kept in the setting `device.limits.more_time`
  (`spec/data-format.md` 3.5), so a restart does not give the hour again.
- Who may ask: `os_user` and `pin_session`. A `linked_device` may not, and in family mode the call needs the PIN
  session (family lock `yes`). An `mcp` client gets `needs_confirm` as for every change call.
- Result: `app` and `until` (the moment where the 5 minutes end).
- Errors: `bad_params` with the reason `no_limit` (no enabled limit for the key), `not_reached` (the limit does not hold
  now) or `more_time_used` (this limit has taken its hour of "more time" today).

Example: limit.more_time request
```json
{ "jsonrpc": "2.0", "id": 172, "method": "limit.more_time", "params": { "app": "discord" } }
```

Example: limit.more_time response
```json
{ "jsonrpc": "2.0", "id": 172, "result": { "app": "discord", "until": { "utc_ms": 1797145500000, "offset_min": 60 } } }
```

#### `data.doctor`

Callers: os_user, pin_session
Family lock: no

- This is `pulse doctor` (`spec/data-format.md` section 3.6). It runs `quick_check` on the data file and compares
  the daily totals of the caller's days with a sum over the usage rows. It changes nothing.
- Parameters: none.
- Result: `ok` (true when every check passed) and `checks`: one entry for each check with `name`, `ok` and
  `detail` (a short fault text, or null). A `detail` never holds an app name, a site or a time of use.
- Its class is `admin` (the tray and the command line may call it).
- In system mode only an admin may call it (`not_allowed`, reason `admin_needed`): it scans the whole data file. In every mode one
  run is allowed each minute; a call sooner gets `busy` with `retry_after_ms` (door item 3).

Example: data.doctor request
```json
{ "jsonrpc": "2.0", "id": 54, "method": "data.doctor", "params": {} }
```

Example: data.doctor response
```json
{ "jsonrpc": "2.0", "id": 54,
  "result": { "ok": true, "checks": [ { "name": "quick_check", "ok": true, "detail": null },
                                      { "name": "day_totals", "ok": true, "detail": null } ] } }
```

#### `dashboards.list`

Callers: os_user, pin_session
Family lock: no

- Parameters: none. A `dashboard` client may call it (it is a read call).
- Result: `dashboards` (each: `id`, `name`, `added`, `bytes`, `source` `file`, `ai`, `link` or `sync`; oldest first; `from` is written only for `link` (the host of the address) and `sync` (the label of the PC that sent it), and `waiting` (true) only for a `sync` dashboard that a person has not allowed on this PC) and `active_id`
  (the dashboard that takes the place of the main screen, or null when our main screen shows).

Example: dashboards.list request
```json
{ "jsonrpc": "2.0", "id": 170, "method": "dashboards.list", "params": {} }
```

Example: dashboards.list response
```json
{ "jsonrpc": "2.0", "id": 170,
  "result": { "dashboards": [
    { "id": "5d1c0e7a93b24f68", "name": "my-day", "added": { "utc_ms": 1797150600000, "offset_min": 60 }, "bytes": 1840, "source": "file" } ],
    "active_id": null } }
```

#### `dashboards.get`

Callers: os_user, pin_session
Family lock: no

- Parameters: `id`. The shell reads the file of the active dashboard with this call, so the file stays under the service
  (in system mode the data folder is not open to the person). A `dashboard` client may call it (it is a read call).
- Result: `id`, `name` and `html` (the whole file).
- Errors: `bad_params` with the reason `unknown_dashboard`.

Example: dashboards.get request
```json
{ "jsonrpc": "2.0", "id": 175, "method": "dashboards.get", "params": { "id": "5d1c0e7a93b24f68" } }
```

Example: dashboards.get response
```json
{ "jsonrpc": "2.0", "id": 175,
  "result": { "id": "5d1c0e7a93b24f68", "name": "my-day", "html": "<!doctype html><html><body><h1>Today</h1></body></html>" } }
```

#### `dashboards.add`

Callers: os_user, pin_session
Family lock: yes

- Parameters: `path` (the file that the file picker of the shell returned; the page never names a path), `html` (optional: the
  text of that file, which the shell read with the rights of the person; the service then opens nothing) and `name`
  (optional; the default is the file name without its ending). In system mode a call without `html` is `not_allowed` with the
  reason `path_not_in_system_mode`: the service runs as SYSTEM or root and must not open a path that a person names.
- The service reads the file (or takes `html`) and keeps a copy as `dashboards/u<user>/<id>.html` in the data folder, and the entry in
  `dashboards/u<user>/index.json` (`spec/data-format.md` 1.3). The file is one HTML file. It is never run by the service.
  A dashboard is only kept; `dashboards.activate` shows it.
- Result: the dashboard (`id`, `name`, `added`, `bytes`, `source` = `file`).
- Errors: `bad_params` with the reason `file_unreadable`, `too_big` (over 400000 bytes), `not_html` (no text, or no
  `<html` or `<!doctype` in the first 2000 bytes), `name_empty`, `name_too_long` (over 60 characters), `bad_name`
  (a control character) or `too_many` (20 are kept). A file whose JSON form is over 900000 bytes is `too_big`. `not_allowed` for an `mcp` client: it uses `dashboards.propose`.
- The same file added twice makes two dashboards.

Example: dashboards.add request
```json
{ "jsonrpc": "2.0", "id": 171, "method": "dashboards.add", "params": { "path": "/home/anna/Downloads/my-day.html" } }
```

Example: dashboards.add response
```json
{ "jsonrpc": "2.0", "id": 171,
  "result": { "id": "5d1c0e7a93b24f68", "name": "my-day", "added": { "utc_ms": 1797150600000, "offset_min": 60 },
    "bytes": 1840, "source": "file" } }
```

#### `dashboards.propose`

Callers: os_user, pin_session
Family lock: yes

- Parameters: `name` and `html` (the whole file as text; at most 400000 bytes). It is the call of an AI tool that made a
  dashboard. An `mcp` client gets `needs_confirm`, and the confirm text is "Add the dashboard NAME to Pulse." Only
  after a person answers yes does the file get kept. It is not shown at once: it needs `dashboards.activate`.
- Result and errors: as `dashboards.add`, with `source` = `ai`.

Example: dashboards.propose request
```json
{ "jsonrpc": "2.0", "id": 172, "method": "dashboards.propose",
  "params": { "name": "Calm evening", "html": "<!doctype html><html><body><h1>Today</h1></body></html>" } }
```

Example: dashboards.propose response
```json
{ "jsonrpc": "2.0", "id": 172,
  "result": { "id": "c4a8f2160b9d7e35", "name": "Calm evening", "added": { "utc_ms": 1797150600000, "offset_min": 60 },
    "bytes": 62, "source": "ai" } }
```

#### `dashboards.activate`

Callers: os_user, pin_session
Family lock: yes

- Parameters: `id` (a dashboard, or null). A dashboard takes the place of the main screen: the shell shows it in the
  locked box (section E.7, "The forwarder"). The id null brings our main screen back. Our main screen can always be
  opened from the tray, also when the active dashboard is broken, and the tray item "Open Pulse" always opens it.
- Result: the same as `dashboards.list`.
- Errors: `bad_params` with the reasons `unknown_dashboard` and `not_approved` (a dashboard of another PC that waits for `dashboards.approve`). `not_allowed` for an `mcp` client.

Example: dashboards.activate request
```json
{ "jsonrpc": "2.0", "id": 173, "method": "dashboards.activate", "params": { "id": "5d1c0e7a93b24f68" } }
```

Example: dashboards.activate response
```json
{ "jsonrpc": "2.0", "id": 173,
  "result": { "dashboards": [
    { "id": "5d1c0e7a93b24f68", "name": "my-day", "added": { "utc_ms": 1797150600000, "offset_min": 60 }, "bytes": 1840, "source": "file" },
    { "id": "c4a8f2160b9d7e35", "name": "Calm evening", "added": { "utc_ms": 1797150600000, "offset_min": 60 }, "bytes": 62, "source": "ai" } ],
    "active_id": "5d1c0e7a93b24f68" } }
```

#### `dashboards.remove`

Callers: os_user, pin_session
Family lock: yes

- Parameters: `id`. It deletes the file and the entry. If the dashboard was active, our main screen shows again.
- A dashboard that this PC made or added is removed from the linked PCs of the same person too (`spec/linking.md` 7.1). One that another PC sent is only forgotten here, and no PC is told.
- Result: `removed` (false when no dashboard had this id).
- `not_allowed` for an `mcp` client.

Example: dashboards.remove request
```json
{ "jsonrpc": "2.0", "id": 174, "method": "dashboards.remove", "params": { "id": "c4a8f2160b9d7e35" } }
```

Example: dashboards.remove response
```json
{ "jsonrpc": "2.0", "id": 174, "result": { "removed": true } }
```

#### `dashboards.add_link`

Callers: os_user, pin_session
Family lock: yes

- an earlier step ("link a dashboard"). A person pastes an address. **The shell downloads the file once**, over HTTPS with the one
  HTTPS client of the app (`ureq` with `rustls`, `pulse-http`), shows the person the host and the size, and asks. Only after
  a yes does the shell call this. The service never downloads anything and never opens an address. The file is never fetched
  again: a linked dashboard does not update itself (a new version is a new link and a new yes).
- Parameters: `name` (as `dashboards.add`), `html` (the whole file as text, at most 400000 bytes) and `from` (the host of the
  address that the person saw, 1 to 255 characters, no control character). The shell takes the name from the last part of the
  address when the person gives none.
- Result and errors: as `dashboards.add`, with `source` = `link` and `from` = the host. `bad_params` with the reason `bad_from`.
  `not_allowed` for an `mcp` client (it uses `dashboards.propose`).

Example: dashboards.add_link request
```json
{ "jsonrpc": "2.0", "id": 181, "method": "dashboards.add_link",
  "params": { "name": "Calm evening", "html": "<!doctype html><html><body><h1>Today</h1></body></html>", "from": "dashboards.example.org" } }
```

Example: dashboards.add_link response
```json
{ "jsonrpc": "2.0", "id": 181,
  "result": { "id": "e2b4a6c8d0f13579", "name": "Calm evening", "added": { "utc_ms": 1797150600000, "offset_min": 60 },
    "bytes": 62, "source": "link", "from": "dashboards.example.org" } }
```

#### `dashboards.approve`

Callers: os_user, pin_session
Family lock: yes

- A dashboard of another PC of the same person (`spec/linking.md` 7.1) arrives with `source` `sync`, `from` the label of that
  PC and `waiting` true. It is kept but it cannot run: `dashboards.activate` answers `bad_params` with the reason
  `not_approved`. A person says yes once on each PC; this call is that yes. To say no, remove it with `dashboards.remove`: that
  forgets it on this PC only and tells no other PC.
- Parameters: `id`. Result: the same as `dashboards.list`. Errors: `bad_params` with the reason `unknown_dashboard`. `not_allowed`
  for an `mcp` client.

Example: dashboards.approve request
```json
{ "jsonrpc": "2.0", "id": 182, "method": "dashboards.approve", "params": { "id": "a7c3e5f1b9d20486" } }
```

Example: dashboards.approve response
```json
{ "jsonrpc": "2.0", "id": 182,
  "result": { "dashboards": [
    { "id": "a7c3e5f1b9d20486", "name": "Week view", "added": { "utc_ms": 1797150600000, "offset_min": 60 }, "bytes": 1200, "source": "sync", "from": "PC 2" } ],
    "active_id": null } }
```

#### `link.start`

Callers: os_user, pin_session
Family lock: yes

- Client kinds: `screen` and `cli` only. An `mcp`, `dashboard` or `tool` client gets `not_allowed`, also with developer mode on:
  after a confirm the code would go back to the AI, and an AI that a web page tricked could pass it to a stranger.
- Parameters: `kind` (`self`, `child` or `parent`: what the other PC is to this one) and `ways` (optional: the ways to open the
  meeting on; the default is every way that is on). Only `self` works in this build. The `ways` that work are `folder` and `server`.
- Result: `code` (8 characters, `K7QX-2M9D`, from the letters and digits `ABCDEFGHJKMNPQRSTUVWXYZ23456789`), `expires_at` (a stamp: the code lives 10
  minutes) and `ways` (the ways where the meeting is open). The call answers at once. The PC that types the code starts the link
  (`link.accept`). Then this PC writes the other PC as a member; the screen sees it in `link.list`.
- The code works for one try (`spec/linking.md` 4.2). A first blob that does not open, whatever the reason, kills it: nothing is
  written and `link.start` must be called again. A new `link.start` replaces a code that still shows.
- The meeting opens on every way that is open and allowed by `ways`: the folder way (when the person set a folder) and the server way
  (while this PC is signed in to the sync account). `ways` of the result lists those where it opened.
- Errors: `no_way` (no way is open that can carry the meeting), `link_limit` (10 PCs), `busy` (this PC is typing a code), `not_available` (a family
  link: it waits for family mode).

Example: link.start request
```json
{ "jsonrpc": "2.0", "id": 60, "method": "link.start", "params": { "kind": "self" } }
```

Example: link.start response
```json
{ "jsonrpc": "2.0", "id": 60, "result": { "code": "KQTM-RXCF", "expires_at": { "utc_ms": 1797150900000, "offset_min": 60 }, "ways": ["folder"] } }
```

#### `link.accept`

Callers: os_user, pin_session
Family lock: yes

- Client kinds: `screen` and `cli` only, as `link.start`.
- Parameters: `code` (the 8 characters, with or without the dash, in any case), `kind` (what the other PC is to this one), and
  `way` and `address` (left out: every open way is used and no address is needed; a `way` other than `folder` or `server`, or an
  `address`, is `no_way`).
- Result: the new member, as one entry of `link.list`. The answer comes when the two PCs are linked or the link failed, in 30 seconds
  at most. This PC sends its first blob at once to every meeting that is not older than 10 minutes, on every open way (folder and server).
- Errors: `code_wrong` (the code is not 8 good letters, or the other PC could not open the first blob: the code is dead),
  `code_expired` (no PC shows a code that is still good), `no_way` (no way is open, or the other PC did not answer
  in 30 seconds), `link_limit`, `busy` (a pairing runs on this PC), `not_available` (a family link).
- A second try with a code that was used or failed finds no meeting, so it is `code_expired`: nothing is written on either PC.

Example: link.accept request
```json
{ "jsonrpc": "2.0", "id": 61, "method": "link.accept", "params": { "code": "KQTM-RXCF", "kind": "self" } }
```

Example: link.accept response
```json
{ "jsonrpc": "2.0", "id": 61,
  "result": { "member": "6f1c0e2a9b7d4c3e8a5f1d2c3b4a5968", "label": "PC 1", "os": "windows", "kind": "self",
    "state": "active", "last_seen": null, "ways": ["folder"], "waiting": 0 } }
```

#### `link.list`

Callers: os_user, pin_session
Family lock: no

- Parameters: none. A linked PC never asks for the member list of another PC. Not `needs_confirm`: it only reads. The
  child may always see who is linked to their PC. Client kinds: every kind that may read.
- Result: `members` (each: `member`, `label`, `os`, `kind`, `state`, `last_seen`, `ways`, `waiting`), `ways` (each
  way that this build has, `on` or not, and its `state`) and `own_member` (this PC's own member id, 32 hex digits, or
  null while linking was never switched on; the "This PC" choice of the main screen sends it in `pcs`).
  - `member`: 32 lower-case hex digits. It is the id that `link.remove` and the `pcs` input of the read calls take.
  - `kind`: `self`, `child` or `parent`, what the other PC is to this one. `state`: `active`, `removed` or `left`.
  - `last_seen`: a stamp, or null when nothing was heard from it. `ways`: the ways that carry for this member.
  - `waiting`: the changes and controls that this PC holds for the member and that it has not acked.
  - A way is `folder` or `home_network` (the word `server` exists for the meeting of `link.start` and `link.accept` only; `link.way_set`
    answers it with `not_available`: the server way follows the account). Its `state` is `ok`, `off` (the person switched it off) or `error` (it is on and
    cannot run now). The home network way is not wired to a network list yet (`spec/linking.md` 13.6): it is `off` and
    `link.way_set` refuses to switch it on with `not_available`.
- A PC that never linked has no members and both ways `off`; the call does not switch linking on.

Example: link.list request
```json
{ "jsonrpc": "2.0", "id": 62, "method": "link.list", "params": {} }
```

Example: link.list response
```json
{ "jsonrpc": "2.0", "id": 62,
  "result": { "members": [ { "member": "6f1c0e2a9b7d4c3e8a5f1d2c3b4a5968", "label": "PC 1", "os": "windows", "kind": "self",
    "state": "active", "last_seen": { "utc_ms": 1797150600000, "offset_min": 60 }, "ways": ["folder"], "waiting": 0 } ],
    "ways": [ { "way": "folder", "on": true, "state": "ok" }, { "way": "home_network", "on": false, "state": "off" } ],
    "own_member": "0a1b2c3d4e5f60718293a4b5c6d7e8f9" } }
```

#### `link.remove`

Callers: os_user, pin_session
Family lock: yes

- Parameters: `member` (another member, or this PC's own member id to leave the group). Client kinds: `screen` and `cli`
  only. An `mcp`, `dashboard` or `tool` client gets `not_allowed`, also with developer mode on: after a confirm the
  result of a link call could go back to an AI that a web page tricked.
- Result: `removed` (true). The member is marked removed for ever on this PC, nothing is sent to it, its waiting changes
  and controls are dropped, and the members that it introduced and no person confirmed go with it (`spec/linking.md`
  12). With this PC's own id every other member is removed the same way.
- Errors: `bad_params` with the reason `member_unknown` (no active member has this id).

Example: link.remove request
```json
{ "jsonrpc": "2.0", "id": 63, "method": "link.remove", "params": { "member": "6f1c0e2a9b7d4c3e8a5f1d2c3b4a5968" } }
```

Example: link.remove response
```json
{ "jsonrpc": "2.0", "id": 63, "result": { "removed": true } }
```

#### `link.way_set`

Callers: os_user, pin_session
Family lock: yes

- Parameters: `way`, `on`, and for the folder way `folder` (the path that the person picked; the way is `error` when
  the service cannot write there), and for the home network way `port` (optional). Same client kinds as `link.remove`.
  Switching a way on switches linking on for the person (the keys are made once, `spec/linking.md` 3.1).
- Result: the way as in `link.list`.
- Errors: `bad_params` with the reasons `folder_missing` (the folder way needs `folder`) and `folder_bad` (not an
  absolute path). `not_available` for the home network way, which this build cannot open (no private network list yet), and for the folder way in system mode (the helper carries it there; not built). `not_available` also for the `server` word (it runs while this PC is signed in to the account).

Example: link.way_set request
```json
{ "jsonrpc": "2.0", "id": 64, "method": "link.way_set", "params": { "way": "folder", "on": true, "folder": "/home/alex/Sync/Pulse" } }
```

Example: link.way_set response
```json
{ "jsonrpc": "2.0", "id": 64, "result": { "way": "folder", "on": true, "state": "ok" } }
```

#### `alias.list`

Callers: os_user, pin_session, read_key
Family lock: no

- Parameters: none. The same app has one key on each system (`discord`, `com.hnc.discord`, `discord.desktop`). A group is
  the keys of one app; `group` is the smallest key (`spec/linking.md` 10).
- Result: `groups` (answered: `state` `confirmed` or `refused`) and `proposals` (the open questions, `state`
  `proposed`). Each group has its `apps` with `app` (the key), `name`, and `os` and `pc` (the system and the label of the PC that used the key last).
  Pulse proposes; only a person confirms (`alias.answer`).

Example: alias.list request
```json
{ "jsonrpc": "2.0", "id": 65, "method": "alias.list", "params": {} }
```

Example: alias.list response
```json
{ "jsonrpc": "2.0", "id": 65,
  "result": { "groups": [],
    "proposals": [ { "group": "com.hnc.discord", "state": "proposed", "apps": [
      { "app": "com.hnc.discord", "name": "Discord", "os": "macos", "pc": "PC 1" }, { "app": "discord", "name": "Discord", "os": "windows", "pc": "PC 2" } ] } ] } }
```

#### `alias.answer`

Callers: os_user, pin_session
Family lock: yes

- Parameters: `apps` (two or more app keys) and `same` (true: they are one app; false: they are not). The group key is the
  smallest key. The answer is a config change and syncs to every PC of the person.
- Result: the group, with `state` `confirmed` (same) or `refused`.
- Errors: `bad_params` with the reasons `apps_too_few` and `app_unknown`.

Example: alias.answer request
```json
{ "jsonrpc": "2.0", "id": 66, "method": "alias.answer", "params": { "apps": ["discord", "com.hnc.discord"], "same": true } }
```

Example: alias.answer response
```json
{ "jsonrpc": "2.0", "id": 66,
  "result": { "group": "com.hnc.discord", "state": "confirmed", "apps": [
    { "app": "com.hnc.discord", "name": "Discord", "os": "macos", "pc": "PC 1" }, { "app": "discord", "name": "Discord", "os": "windows", "pc": "PC 2" } ] } }
```

#### `account.status`

Callers: os_user, pin_session
Family lock: no

-, `spec/sync-server.md` sections 2 to 4. Parameters: none. **It never calls the server**: it shows what the service
  holds. With no account no call ever leaves the PC.
- Result: `available` (this build has the address of a sync server; false in a build with none, and then the paid sync is
  not offered), `state` (`signed_out`, `signing_in`, `signed_in`), `sync` (how the carrier through the server is doing:
  `off`, `ok`, `connecting`, `down`, `plan_required`, `version_too_old`), `sign_in` (while `signing_in` and once the server gave
  the code: `user_code` as `ABCD-EFGH`, `page`, `expires`; else null), `plan` (when signed in: `state` as the server last said it,
  one of `none`, `trial`, `active`, `past_due`, `ended`, and `until`), `pcs` (the other PCs of the account, as of the last look; null
  before the first one) and `ended` (why the last sign-in or account ended: `refused`, `expired`, `unreachable`, `removed`,
  `signed_out_by_server`, `clone`; null otherwise).
- The service never gives out the token, in this answer or any other.

Example: account.status request
```json
{ "jsonrpc": "2.0", "id": 180, "method": "account.status", "params": {} }
```

Example: account.status response
```json
{ "jsonrpc": "2.0", "id": 180,
  "result": { "available": true, "state": "signed_in", "sync": "ok", "sign_in": null,
    "plan": { "state": "active", "until": { "utc_ms": 1800000000000, "offset_min": 60 } }, "pcs": 2, "ended": null } }
```

#### `account.sign_in`

Callers: os_user, pin_session
Family lock: yes

- Starts the sign-in of this PC (the device code flow of `spec/sync-server.md` section 3). The service asks the server for a code
  on a thread of its own and answers at once with `state` `signing_in`; the `sign_in` part (the 8 letters and the page) is there
  when the server has answered, so the caller asks `account.status` every 2 s. The person opens `page` in their browser (the
  screen opens it only if it is an address on the server of this build; `pulse account sign-in` prints it), signs in there and
  clicks "Add". The service polls the server every 5 s and keeps the token in the data file. Pulse never sees a password, a passkey
  or the email link.
- Parameters: `label` (optional, 1 to 40 characters, the name of this PC on the server; the default is the label that linking
  shows). Client kinds: `screen` and `cli` only. An `mcp`, `dashboard` or `tool` client gets `not_allowed`, also with developer mode on.
  With family mode on, a person who is not in a PIN session cannot sign in or out, so a child cannot cut the remote control of the parent.
- Result: as `account.status`.
- Errors: `bad_params` with the reasons `already_signed_in` and `label_bad`. `not_available` when this build has no server address.

Example: account.sign_in request
```json
{ "jsonrpc": "2.0", "id": 183, "method": "account.sign_in", "params": { "label": "PC 1" } }
```

Example: account.sign_in response
```json
{ "jsonrpc": "2.0", "id": 183,
  "result": { "available": true, "state": "signing_in", "sync": "off",
    "sign_in": { "user_code": "ABCD-EFGH", "page": "https://account.example/account/add-pc?code=ABCD-EFGH",
      "expires": { "utc_ms": 1797150600000, "offset_min": 60 } },
    "plan": null, "pcs": null, "ended": null } }
```

#### `account.sign_out`

Callers: os_user, pin_session
Family lock: yes

- Signs this PC out. The token is deleted here first; the server is told on a thread (best effort), so a PC that is offline is
  signed out all the same. The sync through the server stops. **All data stays on the PC**, and linking over the folder way goes
  on. A sign-in that runs is cancelled. Same client kinds as `account.sign_in`.
- Result: as `account.status` (`state` `signed_out`). It is the same when nobody was signed in.

Example: account.sign_out request
```json
{ "jsonrpc": "2.0", "id": 184, "method": "account.sign_out", "params": {} }
```

Example: account.sign_out response
```json
{ "jsonrpc": "2.0", "id": 184,
  "result": { "available": true, "state": "signed_out", "sync": "off", "sign_in": null, "plan": null, "pcs": null, "ended": null } }
```

### E.4 The confirm flow for AI changes

The overview says: an MCP change needs a confirm step by the person, never by the AI. The door makes this a rule
of the service, not a habit of the AI tool.

1. An `mcp` client calls any change call, for example `limit.put`. The service checks the parameters. If they are
   bad, it returns `bad_params`. If they are good, it changes nothing.
2. The service keeps the full request and returns the error `needs_confirm`. Its data has a `confirm_id`, a
   `summary` and `expires_at` (see the example in section D).
3. The service builds the `summary` itself from the checked parameters. The AI cannot write or change it. The
   summary is one plain sentence in the language of the user. It names what really changes: the app by the name
   that the service has for the key (and the key in brackets when they differ), each field of a settings call with
   its new value (a shorter history says that older data will be deleted), and the folder of an export. A `name` or
   any other free text of the request never enters the sentence, except a folder path, shown in quotes.
4. The service sends the event `confirm.requested` to every subscriber of the same user. A face that starts later
   calls `confirm.pending`.
5. A person answers in a face with `confirm.answer`: `yes` or `no`. Only the client kinds `tray` and `screen`
   (with `input` = `click`) and `cli` (with `input` = `typed`) may call it. The `cli` must read the answer from
   a terminal, and it refuses to read it from a pipe. An `mcp` client that calls `confirm.answer` gets
   `not_allowed`.
6. On `yes`, the service runs the saved call as the OS user of the request. The answer of `confirm.answer` holds
   the `result` that the call gives. If the call now fails, `confirm.answer` returns that error. On `no`, nothing
   changes and `result` is null.
7. The service sends `confirm.closed` with the outcome `approved`, `declined` or `expired`.
8. A request that nobody answers expires after `CONFIRM_EXPIRY_SECONDS` = 300 seconds (5 minutes). A request does
   not survive a restart of the service. At most 10 requests wait for one user. More get `busy`.
9. A confirm id works once. An old id gets `unknown_confirm`.
10. In family mode, `confirm.answer` has the family lock. A child cannot approve what an AI asked for.

Stage 1 specifies this and builds no MCP change tool. The service still returns `needs_confirm` for any change
call of an `mcp` client, so a later tool cannot skip it.

The honest limit is in section C: the client kind is a promise of the program.

#### `confirm.answer`

Callers: os_user, pin_session
Family lock: yes

- Parameters: `confirm_id`, `answer` (`yes` or `no`), `input` (`click` or `typed`).
- Result: `confirm_id`, `outcome` (`approved` or `declined`) and `result` (the result of the saved call, or null).
- Errors: `unknown_confirm`, `not_allowed` (wrong client kind, or `cli` with `input` that is not `typed`), and
  any error of the saved call.
- Allowed client kinds: `tray`, `screen`, `cli`.

Example: confirm.answer request
```json
{ "jsonrpc": "2.0", "id": 50, "method": "confirm.answer",
  "params": { "confirm_id": "c7d2f0aa51e84b3f9a6c", "answer": "yes", "input": "click" } }
```

Example: confirm.answer response
```json
{ "jsonrpc": "2.0", "id": 50,
  "result": { "confirm_id": "c7d2f0aa51e84b3f9a6c", "outcome": "approved",
    "result": { "app": "discord", "name": "Discord", "enabled": true, "daily_minutes": 60, "schedule": null,
      "enforcement": "warn", "remind_every_minutes": null, "used_seconds_today": 0, "updated": { "utc_ms": 1797150600000, "offset_min": 60 } } } }
```

#### `confirm.pending`

Callers: os_user, pin_session
Family lock: no

- Parameters: none.
- Result: `requests`, the confirm requests that wait for this user. Each has `confirm_id`, `call` (the name of the
  call that waits), `summary`, `requested_by` (the client kind), `requested_at` and `expires_at`.

Example: confirm.pending request
```json
{ "jsonrpc": "2.0", "id": 51, "method": "confirm.pending", "params": {} }
```

Example: confirm.pending response
```json
{ "jsonrpc": "2.0", "id": 51,
  "result": { "requests": [ { "confirm_id": "c7d2f0aa51e84b3f9a6c", "call": "limit.put",
    "summary": "Set a limit of 60 minutes a day for Discord, and warn when it is reached.",
    "requested_by": "mcp", "requested_at": { "utc_ms": 1797150600000, "offset_min": 60 }, "expires_at": { "utc_ms": 1797150900000, "offset_min": 60 } } ] } }
```

### E.5 Events

A face subscribes once, then receives events on the same connection. No face polls.

#### `events.subscribe`

Callers: os_user, pin_session, linked_device, read_key
Family lock: no

- Parameters: `topics`, a list of topic names. The list replaces any earlier list of this connection. An empty
  list stops all events.
- Result: `topics`, the topics now in force.
- A face subscribes first and then reads the current state with the read calls. This leaves no gap.
- A `dashboard` client may not subscribe to `link.changed`, `confirm.requested`, `confirm.closed`, `import.progress`,
  `service.stopping`, `helper.missing` or `helper.back`. A topic that the client may not have gets `not_allowed`.

Example: events.subscribe request
```json
{ "jsonrpc": "2.0", "id": 60, "method": "events.subscribe",
  "params": { "topics": ["usage.changed", "alert.raised", "alert.cleared", "confirm.requested"] } }
```

Example: events.subscribe response
```json
{ "jsonrpc": "2.0", "id": 60,
  "result": { "topics": ["usage.changed", "alert.raised", "alert.cleared", "confirm.requested"] } }
```

An event is a JSON-RPC notification: `method` is the topic name, `params` is the payload. It has no `id`.

Rules for events:

- **Order.** Events of one connection arrive in the order they happened.
- **Rate.** `usage.changed` is sent at most once every `USAGE_CHANGED_MIN_INTERVAL_MS` = 5000 ms, and only when a
  number changed. It carries today's totals, so a face never polls. Every other event is sent when it happens.
- **Local midnight.** The `day` of `usage.changed` changes at local midnight. The service sends one
  `usage.changed` at once for the new day (screen time 0), and the 5 second limit does not hold it back. The
  next one follows the normal rate.
- **After a change call.** On one connection, the answer of a change call comes first, and the event that the
  change causes (`rules.changed` or `settings.changed`) comes after it.
- **A slow subscriber.** Each subscriber has a buffer of `EVENT_BUFFER` = 256 events. When the buffer is full, the
  service drops the subscriber: it closes that connection and writes one log line (the client kind and the word
  "buffer full", nothing else). A subscriber that does not read can never block the service, the other
  subscribers or the tracking. A face that was dropped connects again and reads the state again.
- **Who gets what.** An event goes only to subscribers of the same user. `helper.missing`, `helper.back` and
  `import.progress` go to every subscriber of the user whose helper or import it is.

The alert kinds. There are 8 alerts of 2.x and one more for stage 2. The click target is a name. Each face maps
the name to its own screen. The 2.x target "Dashboard" is `today`.

| Kind | Raised when | Click target |
|------|-------------|--------------|
| `goal` | the day's screen time passes the goal and the reminder is due | `today` |
| `limit` | an app limit is reached | `limits` |
| `break` | a break is due and the user is not idle | `break_overlay` while it waits, else `show_only` |
| `winddown` | the wind-down window starts; it clears when the window ends | `settings` |
| `focus` | a distracting app opens in a focus session | `focus_overlay` while it is active, else `show_only` |
| `hearing` | harmful listening for 30 minutes | `sound` |
| `hint` | `close_to_tray_hint_shown` goes from false to true (first close to tray) | `show_only` |
| `update` | an update is ready or installed (stage 2) | `settings` |
| `weekly` | the weekly summary is ready (stage 2), with one suggestion | `week` |
| `linked_change` | a linked PC changed one of the few controls of this PC (stage 6); the alert names the PC and the change | `show_only` |
| `linked_late` | a remote focus session came too late and was not started (stage 6) | `show_only` |

The click targets are: `show_only`, `today`, `week`, `limits`, `break_overlay`, `focus_overlay`, `settings`,
`sound` and `focus` (the place of the focus session; the tray item "Focus").

An alert has a life. The service raises it (`alert.raised`, and the command `do.show_alert` to the helper only when
the alert has a toast: a cue with no notice has none). It clears when a person clicks it (`sys.alert_clicked`), when
its rule ends it, when a newer alert of the same kind replaces it, or when it expires after 10 minutes
(`alert.cleared` and the command `do.clear_alert`). Alerts of the kinds `winddown`, `break` and `focus` never expire
and a click does not clear them (the system removes the toast itself): they stay raised until their rule ends them
or a newer one replaces them. Otherwise the wind-down border or a waiting break overlay would go away too early, or
a click that opens the overlay would remove it. A face that shows a visual cue shows it while the alert is raised:
the break overlay while a `break` alert is raised, and the wind-down border only while a `winddown` alert is raised
AND `rules.winddown.show_visual_cue` is on (an alert with a notice and no cue draws no border).

**Buttons on an alert** (an addition). An alert may carry up to three buttons: `alert.raised`, `alerts.recent` and the command
`do.show_alert` have the list `buttons`. In the alert each button is an `id` and a `text_key`; in `do.show_alert` it is an `id` and
the `text` in the language of the person. A button is a short way to one door call, which the service runs when the helper reports the
press (`sys.alert_clicked` with `button`). The ids and the calls:

| Button id | On the alert | The text | The call that the service runs |
|-----------|--------------|----------|--------------------------------|
| `more_time` | `limit` (a limit that was reached) | "5 more minutes" (`Ctl_MoreTime`) | `limit.more_time` for the app of the alert |
| `back_to_work` | `focus` (a distracting app in a focus session) | "Back to Work" (`Shell_BackWork`) | `focus.back_to_work` for the app of the alert |
| `start_focus` | `weekly` (when the first insight of the week is a focus session) | "Start" (`Notify_StartButton`) | `focus.start` |
| `restart_now` | `update` (the update that waits for a yes: update mode "download and ask") | "Restart now" (`Settings_RestartNow`) | `update.install` |

The alert of the break has no button: the click on it opens the break screen, which is the start of the break. The service keeps what
a button acts on (the app) with the alert in memory, so a button works for the latest 100 alerts of this run of the service; the press of a
button of an alert that the service does not know any more (it restarted) runs nothing and answers `{}`. The call runs as the person of the
session, as a click on the tray menu does, with the rules of the call: the family lock (`pin_required` for a child, whose button then does
nothing and the alert stays; the helper never retries), `data_not_ready` while an import or a restore runs, and the errors of the call
itself. The alert clears as after a click (for the kinds that clear). Windows shows each button as a toast button
(`<action>` with the id in its argument, so a press works after a restart of the service too, but then no call runs: the alert is not
known). Linux uses the notification actions where the server has them (`actions` in its capabilities); elsewhere no button is shown and the
click on the alert opens the page, as before. An alert with no buttons, and a helper that does not know the field, behave as before: a new
field in `do.show_alert` is ignored by an older helper (section B, rule 4).

An alert id is random text that the service makes for each alert (not a counter, so it is unique after a
restart). Alerts live in memory only. The toast carries the alert id, the `kind` and the `click` target as its
argument. So a click on a toast after a restart of the service still works: `sys.alert_clicked` carries `kind`
and `click`, and the service does not need the alert in its list.

A click needs a face to open the target. If a face is open, the face in front opens it. If no face runs, the helper
starts the screen shell and gives it the click target (a name from the list above).

An overlay that is due needs a face too. When the helper shows a toast of the kind `break` or `focus`
(`do.show_alert` with the click target `break_overlay` or `focus_overlay`; the command already carries both, so
the door needs no new field), it starts the screen shell with that target as "due" (`pulse-shell --due <target>`).
If a shell already runs, the start does nothing more: that shell has the event `alert.raised` and shows the overlay
itself, only while its window is open and in front. If no shell runs (after a start at login only the helper runs),
the new shell opens its window on the overlay, as for a click. The wind-down cue never starts a shell: it is only a
coloured edge on a window that is open.

#### `usage.changed`

Payload: the same as the result of `usage.today`.

Example: usage.changed event
```json
{ "jsonrpc": "2.0", "method": "usage.changed",
  "params": { "day": "2026-12-13", "as_of": { "utc_ms": 1797150600000, "offset_min": 60 }, "screen_seconds": 5400,
    "goal": { "goal_minutes": 240, "percent": 37, "over": false, "over_seconds": 0 },
    "top_apps": [ { "app": "code", "name": "Visual Studio Code", "seconds": 2700, "category": "work", "percent": 60.0, "percent_of_max": 100.0 } ],
    "categories": { "work_seconds": 2700, "entertainment_seconds": 0, "other_seconds": 1800 },
    "breaks_taken": 0, "app_switches": 1, "average_focus_seconds": 2250.0, "longest_focus_seconds": 2700,
    "screen_sessions": 1, "longest_session_seconds": 5400, "last_break_ms": null,
    "front_app": { "app": "chrome", "name": "Google Chrome", "since": { "utc_ms": 1797148800000, "offset_min": 60 } } } }
```

#### `front_app.changed`

Payload: `session_id`, `app`, `name`, `fullscreen`, `at`. `app` and `name` are null when nothing trackable is in
front (the desktop, the lock screen). It is also sent when a safety check finds another app in front than the last
event said. The `offset_min` of `at` is the offset of the service's own zone for that moment, not the offset that the
helper wrote.

Example: front_app.changed event
```json
{ "jsonrpc": "2.0", "method": "front_app.changed",
  "params": { "session_id": "1", "app": "code", "name": "Visual Studio Code", "fullscreen": false, "at": { "utc_ms": 1797150600000, "offset_min": 60 } } }
```

#### `session.changed`

Payload: `session_id`, `state` (`active`, `idle`, `locked` or `asleep`), `at`.

Example: session.changed event
```json
{ "jsonrpc": "2.0", "method": "session.changed", "params": { "session_id": "1", "state": "idle", "at": { "utc_ms": 1797150600000, "offset_min": 60 } } }
```

#### `alert.raised`

Payload: `alert`, as `alerts.recent` shows an alert.

Example: alert.raised event
```json
{ "jsonrpc": "2.0", "method": "alert.raised",
  "params": { "alert": { "id": "9b27d4e86a105c3f", "kind": "limit", "title_key": "Notify_AppLimitTitle",
    "body_key": "Notify_AppLimitWarn", "args": { "app": "Discord" }, "click": "limits", "state": "raised",
    "raised_at": { "utc_ms": 1797150600000, "offset_min": 60 }, "cleared_at": null,
    "buttons": [ { "id": "more_time", "text_key": "Ctl_MoreTime" } ] } } }
```

#### `alert.cleared`

Payload: `id`, `reason` (`rule_ended`, `clicked`, `replaced` or `expired`), `at`.

Example: alert.cleared event
```json
{ "jsonrpc": "2.0", "method": "alert.cleared", "params": { "id": "9b27d4e86a105c3f", "reason": "clicked", "at": { "utc_ms": 1797150660000, "offset_min": 60 } } }
```

#### `rules.changed`

Payload: `rules` (the same as the result of `rules.get`) and `changed_by` (the caller kind).

Example: rules.changed event
```json
{ "jsonrpc": "2.0", "method": "rules.changed",
  "params": { "changed_by": "os_user", "rules": {
    "goal": { "minutes": 240, "notify": true, "remind_every_minutes": 0 },
    "limits": [],
    "break": { "enabled": true, "interval_minutes": 20, "sound": true },
    "winddown": { "enabled": false, "start_minute": 1260, "end_minute": 420, "show_notification": true,
      "show_visual_cue": true, "visual_style": "amber", "visual_opacity": 0.3, "lock": true },
    "focus": { "enforcement": "warn", "default_minutes": 25, "block_entertainment": true, "allow_work_apps": true,
      "sound_on_complete": true, "os_focus_integration": true },
    "hearing": { "alerts_enabled": true, "threshold_db": 75.0, "device_kind_override": "auto", "threshold_min_db": 60.0, "threshold_max_db": 95.0 } } } }
```

#### `settings.changed`

Payload: `settings` (the same as the result of `settings.get`) and `changed_by`.

Example: settings.changed event
```json
{ "jsonrpc": "2.0", "method": "settings.changed",
  "params": { "changed_by": "os_user", "settings": { "theme": "light", "launch_at_startup": true, "close_to_tray": true,
    "close_to_tray_hint_shown": false, "language": "", "update_mode": "download_and_ask", "website_tracking": false,
    "retention_months": 12, "first_run_completed": true, "window_state": "", "import_notice_closed": false,
    "last_backup": null, "last_safety_copy": { "utc_ms": 1797145200000, "offset_min": 60 }, "ai_last_used": null } } }
```

#### `capabilities.changed`

Payload: `items`, the full list as `capabilities.get` shows it for the user of the subscriber. It is sent when a
helper connects or leaves, or when a system part changes an item (for example the GNOME add-on was switched on).

Example: capabilities.changed event
```json
{ "jsonrpc": "2.0", "method": "capabilities.changed",
  "params": { "items": [ { "item": "sound_app", "state": "no", "reason": "No helper in this session.", "missing": null } ] } }
```

#### `helper.missing`

Payload: `session_id`, `since`. A helper is missing when its connection closed, or when three safety-check polls
in a row got no answer. A rule treats a missing helper as a rule state. For a limit that holds, it means "not
allowed". It never means "no data".

The P2 rule: when a session is active and no helper has been heard for 60 seconds (counted from
`helper.missing`), the service counts the time after that as use of every app that has a Block limit, so those limits keep
running out. It writes closed `app_use` rows with the flag `TRACKING_OFF` (data-format 3.3), at most every 30 seconds, and
`usage.timeline` shows the span in `tracking_off`. Screen time and the other apps are not counted. When a helper is heard
again, the writing stops.

Example: helper.missing event
```json
{ "jsonrpc": "2.0", "method": "helper.missing", "params": { "session_id": "1", "since": { "utc_ms": 1797150600000, "offset_min": 60 } } }
```

#### `helper.back`

Payload: `session_id`, `at`, `missing_ms` (the time since the last `helper.missing` of this session).

A helper is back at its next data call after `helper.missing`: `sys.safety_check`, `sys.front_app`, `sys.idle_notice`,
`sys.session`, `sys.os_focus` or `sys.sound`. The answer to a command is not data. The service starts the counting core again with
that call. While a helper is missing by polls the counting core is stopped: a helper that hangs
adds at most 20 s (one poll after its last answer, then three waits of 5 s).

Example: helper.back event
```json
{ "jsonrpc": "2.0", "method": "helper.back", "params": { "session_id": "1", "at": { "utc_ms": 1797150660000, "offset_min": 60 }, "missing_ms": 45000 } }
```

#### `confirm.requested`

Payload: `request`, as `confirm.pending` shows one request.

Example: confirm.requested event
```json
{ "jsonrpc": "2.0", "method": "confirm.requested",
  "params": { "request": { "confirm_id": "c7d2f0aa51e84b3f9a6c", "call": "limit.put",
    "summary": "Set a limit of 60 minutes a day for Discord, and warn when it is reached.",
    "requested_by": "mcp", "requested_at": { "utc_ms": 1797150600000, "offset_min": 60 }, "expires_at": { "utc_ms": 1797150900000, "offset_min": 60 } } } }
```

#### `confirm.closed`

Payload: `confirm_id`, `outcome` (`approved`, `declined` or `expired`).

Example: confirm.closed event
```json
{ "jsonrpc": "2.0", "method": "confirm.closed", "params": { "confirm_id": "c7d2f0aa51e84b3f9a6c", "outcome": "expired" } }
```

#### `import.progress`

Payload: `phase` (`reading`, `converting`, `checking`, `done` or `failed`), `done_rows`, `total_rows`. It is sent
while an import of old data runs, and at most once a second.

Example: import.progress event
```json
{ "jsonrpc": "2.0", "method": "import.progress", "params": { "phase": "converting", "done_rows": 120000, "total_rows": 480000 } }
```

#### `link.changed`

Payload: `members`, the count of active linked PCs. It is sent when a PC was linked to this one by `link.start` (the PC that
showed the code learns of it here); the screen then reads `link.list`. It carries no name or id.

Example: link.changed event
```json
{ "jsonrpc": "2.0", "method": "link.changed", "params": { "members": 1 } }
```

#### `update.changed`

Payload: the same fields as the result of `update.status` (`state`, `current_version`, `available_version`, `last_checked`,
`reason`, `message`). It is sent at every move of the updater, so that no face polls. A package that is ready is also
an alert of the kind `update`, once for each version (section E.5, the alert kinds).

Example: update.changed event
```json
{ "jsonrpc": "2.0", "method": "update.changed",
  "params": { "state": "downloading", "current_version": "3.0.0", "available_version": "3.1.0",
    "last_checked": { "utc_ms": 1797150600000, "offset_min": 60 }, "reason": null, "message": null } }
```

#### `service.stopping`

Payload: `reason` (`user_request`, `update`, `system_shutdown` or `error`), `in_ms`. After it, the connection
closes. A face may connect again after a pause.

Example: service.stopping event
```json
{ "jsonrpc": "2.0", "method": "service.stopping", "params": { "reason": "user_request", "in_ms": 500 } }
```

### E.6 Helper-only calls and the commands back

The helper is the small program in each signed-in desktop session. It sees the system. The service decides.

The start. How the helper starts, and which proof it gives, depends on the run mode and the system:

| System and mode | Who starts the helper | Proof in `helper.hello` |
|-----------------|-----------------------|-------------------------|
| Windows, user mode | The service, as its child, with a start token in the environment. | `start_token` |
| Windows, system mode | The service (a Windows service) starts a helper in each desktop session, with a start token. | `start_token` |
| macOS, user mode | The service (started by the login item) starts the helper as its child, with a start token. | `start_token` |
| macOS, system mode | launchd starts the helper as a LaunchAgent of the user. A LaunchDaemon cannot start a process in a desktop session. | `peer` |
| Linux, user mode | The service (started by XDG autostart) starts the helper as its child, with a start token. | `start_token` |
| Linux, system mode | A systemd user unit, or XDG autostart, starts the helper in the session. A system service cannot start a process in a Wayland session. | `peer` |

1. The helper is started as the table says. (`spec/system-part.md` section 2.10 has the same table. The plan table
   said "the user's login" starts the helper in user mode; this table replaces it. To confirm in.)
2. The helper connects to the door and calls `hello` with client kind `helper`.
3. The helper calls `helper.hello` with its proof and its session id. The service checks the proof (section C),
   the session, and that the OS user is the user of the session. The connection is now a `helper` connection.
4. The helper sends `sys.capabilities` at start, and again every time an item changes (for example when the GNOME
   add-on is switched on). The service answers `capabilities.get` from the latest list and sends
   `capabilities.changed` when it differs.
5. The helper then reports with `sys.*` calls, and obeys the commands `do.*`.

Rules:

- A call of the helper group from any other caller gets `not_allowed`. A helper may call only `hello`,
  `helper.hello` and `sys.*`.
- A second `helper.hello` on one connection gets `bad_params`. A new helper for a session replaces the old one:
  the service closes the old connection.
- **Two clocks.** Every `sys.*` call carries `mono_ms`, a required whole number: milliseconds on the monotonic
  clock of the system. The clock never jumps and it counts the time asleep. It is Windows `QueryInterruptTime` (the
  biased interrupt time), macOS `mach_continuous_time`, and Linux `CLOCK_BOOTTIME`. The helper reads `mono_ms` at
  the same moment as the stamp `at`. The core counts durations with `mono_ms` and stores the stamp. `mono_ms` is
  not a field of the stamp, so faces never see it, and the data file never stores it (data-format 4.2).
- **One clock-jump rule.** The service finds a clock change by comparing the wall clock with the monotonic clock,
  as `spec/data-format.md` section 4.5 says (more than 2 seconds apart). The helper never compares its stamp with
  the service clock, and no other rule exists. The helper only reports the session events `clock_change` and
  `zone_change` when the system says so.
- **Offset.** The service's own time zone gives the offset of each moment (`off_min`). The core ignores the
  `offset_min` of the stamps of the helper: macOS and Linux allow a time zone for one session only, and such a
  session would then close rows at every check.
- The helper reports changes as events (`sys.front_app`, `sys.app_icon`, `sys.idle_notice`, `sys.session`, `sys.alert_clicked`,
  `sys.error`). The service owns the one timer. When it needs a look at the system, it sends the
  command `do.poll`: `safety_check` every 5 s while the session is active, and `sound` every 10 s. Nothing is
  polled while the session is locked or asleep.
- **Idle comes as notices.** The service sends `do.watch_idle` with the thresholds in seconds (for example 300).
  The helper sends `sys.idle_notice` with `state` `idle` when the user has been idle for a threshold, and with
  `state` `active` when input returns. On systems that have an idle counter (every system except KDE), the helper
  checks the counter once a second only while the user is idle, to see the return fast. On KDE the return is the
  notice of the system. The service never polls idle.
- **One answer for each poll.** `do.poll` is answered by its data call, and by no `sys.command_result`:
  `safety_check` by `sys.safety_check` and `sound` by `sys.sound`. If the data call does not come in 5 seconds,
  the poll counts as missed. Three missed `safety_check` polls in a row make `helper.missing`.
- **Only the active session reports sound.** When two users are signed in, the service sends `do.poll` with `sound`
  only to the helper of the session that is in front (active). It ignores `sys.sound` from any other helper.
- `local_offset` (the offset of a UTC moment) is a query that the service answers itself from the zone rules of
  the PC. There is no helper call for it. The helper lists the item in its capability list as `yes`.
- A helper call has no data in its answer. The answer is `{}` unless said otherwise.

#### `helper.hello`

Callers: helper
Family lock: no

- Parameters: `proof` (`start_token` or `peer`), `start_token` (text; required when `proof` is `start_token`, and
  left out for `peer`), `session_id` (text; the number or name that the system gives the desktop session),
  `helper_version`, and optional `language` (the language tag of the session, for example `de-DE`: the display
  language of the user who owns the session, read by the helper as that user).
- `language` is an addition of. In system mode the service runs as SYSTEM or root, and it cannot read the
  setting "follow the system" of a user. It puts together the alert, tooltip and confirm texts of each user, so it
  takes the language of the user's session from the helper. A language that the user chose in `settings.set` wins over
  it. A helper that sends none (an older helper, or a system that tells no language) gets the language of the PC. The
  service keeps the tag for the session only, and never writes it to the data file. In user mode the service
  reads the language itself, and the field has no effect.
- Result: `user` (the Pulse user of the session) and `now` (the clock of the service).
- Errors: `not_allowed` (bad, used or old token; the peer check failed; or the wrong OS user), `bad_params`.

Example: helper.hello request
```json
{ "jsonrpc": "2.0", "id": 100, "method": "helper.hello",
  "params": { "proof": "start_token", "start_token": "0f3a9c51d27e4b86a1c05d9e7b2f4a63", "session_id": "1", "helper_version": "3.0.0", "language": "en-GB" } }
```

Example: helper.hello response
```json
{ "jsonrpc": "2.0", "id": 100, "result": { "user": "4f1c2b7e-9a3d-4e58-8c61-0d2f7a9b3e10", "now": { "utc_ms": 1797145200000, "offset_min": 60 } } }
```

For `peer` the request is `{ "proof": "peer", "session_id": "501", "helper_version": "3.0.0", "language": "de-DE" }`.

#### `sys.capabilities`

Callers: helper
Family lock: no

- Parameters: `items`, one entry for each capability item, as `capabilities.get` shows them, and `mono_ms`. The
  helper sends it at start and again when an item changes.

Example: sys.capabilities request
```json
{ "jsonrpc": "2.0", "id": 101, "method": "sys.capabilities",
  "params": { "mono_ms": 9100, "items": [ { "item": "front_app_events", "state": "limited", "reason": "The Pulse add-on is off.", "missing": "the Pulse add-on" },
                         { "item": "idle_counter", "state": "no", "reason": null, "missing": null },
                         { "item": "close_app", "state": "no", "reason": null, "missing": null } ] } }
```

Example: sys.capabilities response
```json
{ "jsonrpc": "2.0", "id": 101, "result": {} }
```

#### `sys.front_app`

Callers: helper
Family lock: no

- Parameters: `at`, `mono_ms`, and optional `front_app` (`app` the normalized key, `name` the display name read
  from the program file at that time, `path` the program path or null, and `fullscreen`). When `front_app` is left
  out, nothing trackable is in front (the desktop, the lock screen).

Example: sys.front_app request
```json
{ "jsonrpc": "2.0", "id": 102, "method": "sys.front_app",
  "params": { "at": { "utc_ms": 1797150600000, "offset_min": 60 }, "mono_ms": 9150230,
    "front_app": { "app": "code", "name": "Visual Studio Code", "path": "C:\\Program Files\\Microsoft VS Code\\Code.exe", "fullscreen": false } } }
```

Example: sys.front_app response
```json
{ "jsonrpc": "2.0", "id": 102, "result": {} }
```

#### `sys.app_icon`

Callers: helper
Family lock: no

- Parameters: `app` (the normalized key), `type` (`image/png` or `image/svg+xml`), `data` (the image bytes as base64 text, at most
  128 kB when decoded) and `mono_ms`.
- The helper sends it right after the `sys.front_app` of an app that it has not sent an icon for yet (once for each app and
  helper run; an app that gave no icon is asked again at its next two turns in front). Windows: the icon of the program file at
  `path` (48 by 48 pixels, as a PNG). Linux: the `Icon=` of the desktop file of the app, found in the icon theme folders
  (`hicolor` 48 pixels first, then larger sizes, the scalable SVG, `pixmaps`, the flatpak exports), sent as the file is. macOS:
  none in 3.0. No path goes with it.
- The service keeps the image for `apps.icon`. A picture that is not a PNG or an SVG, is empty, or is over 128 kB gets
  `bad_params`.

Example: sys.app_icon request
```json
{ "jsonrpc": "2.0", "id": 103, "method": "sys.app_icon",
  "params": { "app": "code", "type": "image/png", "data": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGOQn9v/HwAEdQJL48WM8wAAAABJRU5ErkJggg==", "mono_ms": 9150240 } }
```

Example: sys.app_icon response
```json
{ "jsonrpc": "2.0", "id": 103, "result": {} }
```

#### `sys.idle_notice`

Callers: helper
Family lock: no

- Parameters: `threshold_s`, `state` (`idle` or `active`), `at`, `mono_ms`.
- `idle`: the user has been idle for `threshold_s` seconds, one of the thresholds of the last `do.watch_idle`.
  The moment of the last input is `mono_ms` minus `threshold_s` times 1000. A threshold that has already passed
  when it is registered gets its notice at once, with the time at which it was passed.
- `active`: input is back. `threshold_s` is 0.

Example: sys.idle_notice request
```json
{ "jsonrpc": "2.0", "id": 103, "method": "sys.idle_notice",
  "params": { "threshold_s": 300, "state": "idle", "at": { "utc_ms": 1797150600000, "offset_min": 60 }, "mono_ms": 9150230 } }
```

Example: sys.idle_notice response
```json
{ "jsonrpc": "2.0", "id": 103, "result": {} }
```

#### `sys.session`

Callers: helper
Family lock: no

- Parameters: `event`, `at`, `mono_ms`, and optional `clock_delta_ms`.
- `event` is one of `lock`, `unlock`, `sleep`, `wake`, `sign_out`, `clock_change`, `zone_change`,
  `remote_connect` and `remote_disconnect`. They are the nine session events of `spec/system-part.md` section 2.4.
- `clock_delta_ms` (for `clock_change`: the new time minus the old time) is a help only, when the system tells it.
  The core finds the jump by itself (data-format 4.5).

Example: sys.session request
```json
{ "jsonrpc": "2.0", "id": 104, "method": "sys.session", "params": { "event": "lock", "at": { "utc_ms": 1797150600000, "offset_min": 60 }, "mono_ms": 9150230 } }
```

Example: sys.session response
```json
{ "jsonrpc": "2.0", "id": 104, "result": {} }
```

#### `sys.site`

Callers: helper
Family lock: no

- Parameters: `browser` (the app key of the browser in front), `host` (optional: the host name of the site in the front tab, or none), `at`,
  `mono_ms`. Windows only (website time as 2.x, `spec/system-part.md` 2.16). The helper sends it when the browser or the host changes, and
  with no `host` when no browser is in front any more. A host is a host name only (letters, digits, dots, hyphens, underscores; at most 253
  bytes), already cut to the registrable domain: never a path, a query or a title. A bad host is refused with `bad_value`.
- The service counts a site only while the browser of the last report is the front app and the setting `website_tracking` is on. Only the
  helper of the session that is in front counts. The call answers `{}`.

Example: sys.site request
```json
{ "jsonrpc": "2.0", "id": 111, "method": "sys.site", "params": { "browser": "msedge", "host": "github.com", "at": { "utc_ms": 1797150600000, "offset_min": 60 }, "mono_ms": 9150230 } }
```

Example: sys.site response
```json
{ "jsonrpc": "2.0", "id": 111, "result": {} }
```

#### `sys.os_focus`

Callers: helper
Family lock: no

- Parameters: `active` (the system's own focus mode is on), `at`, `mono_ms`. The helper sends it when the state
  changes, never at its start (a focus mode that is already on starts nothing). It is the 2.13 item `os_focus` of the
  system part contract. Windows: the `Focus` of Windows 11 (`FocusSessionManager`).
- `active` true: if the setting `os_focus_integration` is on (`rules.get` `focus`, `focus.set`) and no focus session
  runs, the service starts one with the length and the level of the focus settings, as `focus.start` does. If a
  session runs, nothing changes (a start would end it as not completed). `active` false does nothing: 2.x ignores
  the end of the system's focus mode. Only the helper of the session that is in front counts.
- The call answers `{}` in every case. It does not work while an import or a restore runs (the helper's calls that
  carry data wait, as for `sys.session`).

Example: sys.os_focus request
```json
{ "jsonrpc": "2.0", "id": 110, "method": "sys.os_focus", "params": { "active": false, "at": { "utc_ms": 1797150600000, "offset_min": 60 }, "mono_ms": 9150230 } }
```

Example: sys.os_focus response
```json
{ "jsonrpc": "2.0", "id": 110, "result": {} }
```

#### `sys.sound`

Callers: helper
Family lock: no

- Parameters: `level` (0 to 1), `playing` (something plays now), `device_name`, `device_kind` (`headphones`,
  `earphones`, `headsets`, `speakers` or `other`; `other` is the "unknown" kind of the system part contract),
  `playing_apps` (the apps that play sound now; an empty list when none, or when the system does not tell), `at`,
  `mono_ms`. It is the answer to `do.poll` with `sound`.

Example: sys.sound request
```json
{ "jsonrpc": "2.0", "id": 105, "method": "sys.sound",
  "params": { "level": 0.62, "playing": true, "device_name": "Headphones", "device_kind": "headphones", "playing_apps": ["spotify", "chrome"],
    "at": { "utc_ms": 1797150600000, "offset_min": 60 }, "mono_ms": 9150230 } }
```

Example: sys.sound response
```json
{ "jsonrpc": "2.0", "id": 105, "result": {} }
```

#### `sys.alert_clicked`

Callers: helper
Family lock: no

- Parameters: `alert_id`, `kind`, `click`, `at`, `mono_ms`, and `button` (optional: the id of the button that was pressed;
  left out for a click on the alert itself). `alert_id`, `kind` and `click` come from the argument
  of the toast, so a click works after a restart of the service. The service tells the faces (`alert.cleared`
  with the reason `clicked`) when it knows the alert. The face that is in front opens the target. If no face
  runs, the helper starts the screen shell and gives it `click`. A press of a button does not open the target: the service runs the
  call of the button (section E.5, "Buttons on an alert") and the answer is `{}` when it worked, or the error of that call (`pin_required`
  in family mode for a call with the family lock). An id that the alert does not have runs nothing.

Example: sys.alert_clicked request
```json
{ "jsonrpc": "2.0", "id": 106, "method": "sys.alert_clicked",
  "params": { "alert_id": "9b27d4e86a105c3f", "kind": "limit", "click": "limits", "at": { "utc_ms": 1797150600000, "offset_min": 60 }, "mono_ms": 9150230 } }
```

Example: sys.alert_clicked response
```json
{ "jsonrpc": "2.0", "id": 106, "result": {} }
```

#### `sys.safety_check`

Callers: helper
Family lock: no

- Parameters: `at`, `mono_ms`, and optional `idle_seconds` and `front_app` (`app`, `name`, `path`, `fullscreen`).
  `idle_seconds` is left out where the system has no idle counter (KDE). `front_app` is left out when nothing
  trackable is in front. It is the answer to `do.poll` with `safety_check`: the front app and, where there is a
  counter, the idle time together, so that a missed event is repaired within 5 seconds.

Example: sys.safety_check request
```json
{ "jsonrpc": "2.0", "id": 107, "method": "sys.safety_check",
  "params": { "idle_seconds": 3, "at": { "utc_ms": 1797150600000, "offset_min": 60 }, "mono_ms": 9150230,
    "front_app": { "app": "code", "name": "Visual Studio Code", "path": null, "fullscreen": false } } }
```

Example: sys.safety_check response
```json
{ "jsonrpc": "2.0", "id": 107, "result": {} }
```

#### `sys.command_result`

Callers: helper
Family lock: no

- Parameters: `command_id`, `outcome` (`done`, `failed` or `not_supported`), `mono_ms`, and optional `detail` (a
  short fault text, never an app name, a site or a time of use).
- Every command that the service sends, except `do.poll`, gets one `sys.command_result`. If none comes in 5
  seconds, the service treats the command as failed. A command with the outcome `not_supported` makes the service
  mark that capability `no` and send `capabilities.changed`.
- The `command_id` belongs to the door. The system part contract has no such number: a command of the trait
  returns at once, and its late result is an event that the helper turns into this call.

Example: sys.command_result request
```json
{ "jsonrpc": "2.0", "id": 108, "method": "sys.command_result", "params": { "command_id": 101, "outcome": "done", "mono_ms": 9150230 } }
```

Example: sys.command_result response
```json
{ "jsonrpc": "2.0", "id": 108, "result": {} }
```

#### `sys.error`

Callers: helper
Family lock: no

- Parameters: `item` (a capability item), `text`, `at`, `mono_ms`. The helper sends it when something that its
  capability list says `yes` fails (system part contract, rule 7). It never fails silently. `text` is a short fault
  text that never holds usage data. The service shows the item as failed in `status.get` (tracker health) and in
  the log (the item name only).

Example: sys.error request
```json
{ "jsonrpc": "2.0", "id": 109, "method": "sys.error",
  "params": { "item": "show_alert", "text": "The toast could not be shown.", "at": { "utc_ms": 1797150600000, "offset_min": 60 }, "mono_ms": 9150230 } }
```

Example: sys.error response
```json
{ "jsonrpc": "2.0", "id": 109, "result": {} }
```

#### `sys.tray_action`

Callers: helper
Family lock: no

- Parameters: `action`, `mono_ms`, and `confirm_id` (only for `confirm_yes` and `confirm_no`). One click on an
  item of the tray menu. `action` is one of `focus_start`, `focus_stop`, `break_snooze`, `break_dismiss`,
  `confirm_yes`, `confirm_no`, `check_updates` and `exit`. "Open Pulse" is not on the list: the helper starts the screen shell
  itself, as for a click on an alert (`sys.alert_clicked`). The same holds for the items that open a page: "Open Dashboard"
  (`today`), "Focus" (`focus`), "Reports" (`week`) and "Settings" (`settings`), the pages of the 2.x tray menu. Each starts the
  shell with `--open <click target>` (a shell that runs takes the target and shows that place), and calls nothing on the
  door. A longer list needs a new entry here first.
- The tray lives in the helper, and a helper may call only `hello`, `helper.hello` and the `sys.*` calls. So the
  helper does not call the change calls. It sends this call, and the service runs the call that the word maps to,
  with the user of the session as the caller and the same rights (door C):
  `focus_start` is `focus.start` with no parameters, `focus_stop` is `focus.stop`, `break_snooze` is
  `break.snooze`, `break_dismiss` is `break.dismiss`, `confirm_yes` and `confirm_no` are `confirm.answer` with
  `answer` `yes` or `no` and the `confirm_id`, `check_updates` is `update.check`, and `exit` is `service.stop`. The mapped call runs as client kind
  `tray` with `input` `click`. A confirm in the tray rests on the proof of the helper, not on a client kind that a
  program states.
- The service applies the family lock of the mapped call, as for an `os_user` caller (stage 5 builds the lock).
  While an import runs, a change action gets `data_not_ready`, as the mapped call would.
- Result: `{}` when the mapped call works. When it fails, the answer is the error of the mapped call, for example
  `bad_params` with the reason `no_break_pending`, or `unknown_confirm`. The helper never retries.
- Errors: `not_allowed` (the connection is not a helper, or the `tray` capability is `no`), `bad_params` (a word that
  the service does not know, or a confirm word with no `confirm_id`), and any error of the mapped call.

Example: sys.tray_action request
```json
{ "jsonrpc": "2.0", "id": 110, "method": "sys.tray_action",
  "params": { "action": "confirm_no", "confirm_id": "c7d2f0aa51e84b3f9a6c", "mono_ms": 9150230 } }
```

Example: sys.tray_action response
```json
{ "jsonrpc": "2.0", "id": 110, "result": {} }
```

#### The commands to the helper

The service sends a command as a notification on the connection of the helper. Each command has a `command_id`
(a number that counts up from 1 on that connection). The helper answers with `sys.command_result`, except for
`do.poll`. A command works only if the capability list says so. The service never sends `do.screen_action` where
`screen_lock` or `screen_grey` is `no`, and never sends `do.close_app` where `close_app` is `no`. If it is asked to,
it returns `not_available` with the capability.

The text of a command may hold an app name. It travels on the connection only. It is never logged (section G).

Commands: `do.watch_idle`, `do.os_focus_watch`, `do.site_watch` (`on`: the Windows helper reads the address bar of the front browser every 7 s; the service sends it on only while `website_tracking` is on and the session is not locked or asleep; other helpers do nothing), `do.show_alert`, `do.clear_alert`, `do.play_sound`, `do.minimize_app`, `do.close_app` (stage 5),
`do.tray_state` (`status` `recording`, `paused` or `attention`, a `tooltip`, and three optional fields for the menu,
below), `do.screen_action` (`lock`,
`grey_on`, `grey_off`) and `do.poll`.

The `tooltip` has up to three lines: the name, today's time, and a third line only while a focus session runs or a break waits. The optional `language` is the tag of the menu texts (the user's `ui.language`, else the session language); left out, the tray uses the language of the system.

`do.tray_state` also tells the tray which menu items apply, because the helper never subscribes to events. The
optional fields are `focus_running` (true while a focus session runs), `break_pending` (true while a break
reminder waits) and `confirms` (the confirm requests that wait for the user: each has a `confirm_id` and the
`summary` that the service wrote). A field that is left out means false, or an empty list. The service sends the
command again when the status, the tooltip or one of these fields changes, and at no other time. No side polls.
A click on a menu item comes back as `sys.tray_action`. Fields are additions only: a helper that does not read
them still draws the icon and the tooltip.

`do.os_focus_watch` (`on`, true or false) turns the helper's watch of the system's own focus mode on or off. Windows has
no event for that mode, so the helper reads it on a timer, and only while `on` is true. The service sends it when a
helper is ready and each time the setting `device.os.windows_focus_link` changes. A helper on a system with no such mode
does nothing.

Example: do.watch_idle event
```json
{ "jsonrpc": "2.0", "method": "do.watch_idle", "params": { "command_id": 100, "thresholds_s": [300] } }
```

Example: do.os_focus_watch event
```json
{ "jsonrpc": "2.0", "method": "do.os_focus_watch", "params": { "command_id": 101, "on": true } }
```

`do.site_watch` (`on`, true or false) turns the Windows helper's read of the address bar of the front browser on or off (website
time). The service sends it when a helper is ready, when the setting `website_tracking` changes, after a restore, and when the session
locks, sleeps, unlocks or wakes; `on` is true only while the setting is on and the session is not locked or asleep. A helper on another
system does nothing.

Example: do.site_watch event
```json
{ "jsonrpc": "2.0", "method": "do.site_watch", "params": { "command_id": 102, "on": false } }
```

Example: do.show_alert event
```json
{ "jsonrpc": "2.0", "method": "do.show_alert",
  "params": { "command_id": 101, "alert_id": "9b27d4e86a105c3f", "kind": "limit", "title": "App limit reached",
    "body": "Discord has hit its limit for today.", "click": "limits", "sound": true,
    "buttons": [ { "id": "more_time", "text": "5 more minutes" } ] } }
```

Example: do.clear_alert event
```json
{ "jsonrpc": "2.0", "method": "do.clear_alert", "params": { "command_id": 102, "alert_id": "9b27d4e86a105c3f" } }
```

`do.play_sound` plays one short system sound that is no alert. The only cue today is `focus_completed`: a
focus session ran to its end and `rules.focus.sound_on_complete` is on (2.x: `SystemSounds.Asterisk`). It uses the
capability item `show_alert` (system part 2.8). The service never sends it where `show_alert` is `no`. A cue that the
helper does not know gets the result `not_supported`.

Example: do.play_sound event
```json
{ "jsonrpc": "2.0", "method": "do.play_sound", "params": { "command_id": 108, "cue": "focus_completed" } }
```

Example: do.minimize_app event
```json
{ "jsonrpc": "2.0", "method": "do.minimize_app", "params": { "command_id": 103, "app": "discord" } }
```

Example: do.close_app event
```json
{ "jsonrpc": "2.0", "method": "do.close_app", "params": { "command_id": 104, "app": "discord", "force": false } }
```

Example: do.tray_state event
```json
{ "jsonrpc": "2.0", "method": "do.tray_state", "params": { "command_id": 105, "status": "recording", "tooltip": "Pulse\nToday 1h 30m\nFocus session active", "language": "en", "focus_running": true } }
```

Example: do.screen_action event
```json
{ "jsonrpc": "2.0", "method": "do.screen_action", "params": { "command_id": 106, "action": "lock" } }
```

Example: do.poll event
```json
{ "jsonrpc": "2.0", "method": "do.poll", "params": { "command_id": 107, "what": ["safety_check", "sound"] } }
```

### E.7 Reserved for later stages

`developer.set` and `keys.create`, `keys.list`, `keys.revoke` are built: they are in section E.3. The local web address that uses the keys is built too (section E.9).

These parts are named now so that nothing above changes when they arrive. They have no types and no examples yet.
The test does not check them. Their callers are fixed here. Each gets its full entry, with examples, in the card
of its stage.

| Call | Stage | Callers | What it does |
|------|-------|---------|--------------|
| `pin.open`, `pin.close`, `family.set`, `family.users` | 5 | | Built: the full entries are in section E.3. |
| `link.start`, `link.accept` | 6 | os_user, pin_session | Built (with the pairing of `spec/linking.md` 4.2): the full entries are in section E.3. An `mcp`, `dashboard` or `tool` client gets `not_allowed` for every `link.*` call except `link.list`. |
| `link.list`, `link.remove`, `link.way_set`; `alias.list`, `alias.answer` | 6 | os_user, pin_session (`alias.list` also read_key) | Built: the full entries are in section E.3. |
| `dashboards.list`, `dashboards.propose`, `dashboards.add`, `dashboards.activate`, `dashboards.remove` | 6 | | Built: the full entries are in section E.3. |
| `dashboards.add_link`, `dashboards.approve` | 6 | os_user, pin_session | Built: the full entries are in section E.3. |
| `account.status`, `account.sign_in`, `account.sign_out` | 7 | os_user, pin_session | Built: the full entries are in section E.3. The optional account for the paid sync. |

Two later parts are not calls but parts of the door:

**The forwarder.** The main screen and a dashboard are web pages. A web page cannot open a pipe or a socket. One
small Rust forwarder inside the screen shell passes their calls to the door. It has two allow-lists. The service
checks the client kind again, so there are two locks.

| Page | Client kind | Allowed calls | Allowed events | Network |
|------|-------------|---------------|----------------|---------|
| The main screen | `screen` | every call of the classes session, read, change, confirm and events (the code lists them in `forwarder_allows`) | all topics | not needed |
| A dashboard in the locked box | `dashboard` | an allow-list: `hello`, `status.get`, `capabilities.get`, `door.describe`, `events.subscribe`, `usage.*`, `apps.icon`, `focus.current`, `focus.list`, `rules.get`, `categories.get`, `alerts.recent`. Every other call is refused, also the other read calls (`account.status`, `link.list`, `dashboards.get`, `settings.get`,...), for the door and for the forwarder | all topics except `confirm.requested`, `confirm.closed`, `import.progress`, `service.stopping`, `helper.missing`, `helper.back`, `link.changed` | none at all |

- The forwarder drops any call that is not on the list. It does not send it to the door.
- The forwarder is the only way out of the locked box. The box has no network, so a dashboard can reach neither
  the internet nor a change call.
- The forwarder makes `hello` itself and sets the client kind. A page cannot choose its client kind.
- The forwarder never writes the content of a call into a log (section G).

**The HTTP bridge.** For "any tool" (F9). It is stage 6 and built; section E.9 holds the rules as built, and
where it differs it wins (a request with an `Origin` of the bridge's own address is fine; no list of other origins; no event stream).
It is off by default. When it is on:

- It listens on `127.0.0.1` only, on a port the person picks. It never listens on another address.
- Each request carries a read key in the header `Authorization: Bearer <key>`. A key belongs to one user. The
  caller is `read_key`. The bridge serves only the calls whose callers list `read_key`, and `events.subscribe`
  (the events arrive as a stream on a second request).
- The body is the same JSON-RPC as on the pipe. There is one request in each POST.
- The bridge checks the `Host` header. It must be `127.0.0.1:<port>` or `localhost:<port>`. This stops DNS
  rebinding.
- The bridge checks the `Origin` header. A request with an `Origin` that is not on the person's list is refused.
  The list is empty by default. A request with no `Origin` header is fine (a script).
- It sends no CORS headers unless an origin is on the list.
- The bridge is part of the service, not a second program. It opens no other port. (Plan point P12 says the
  service opens no network port. This is the one exception, and it is off by default. The maintainer decides this in
  stage 6.)
- Change calls over the bridge are not part of the first version.

**Developer mode**. It is off by default. When it is on, a `tool` client may use change calls
and may load the person's own pages. In family mode, switching it on needs the PIN. The change calls of a `tool`
run directly and need no confirm, because a script is not an AI. This is a proposal for stage 6. The setting is
not in `settings.set`, so that no call can switch it by chance.

### E.8 Website time (as 2.x, Windows only, opt-in)

Website time is as in Pulse 2.x: opt-in (the setting `website_tracking`, off by default), Windows only, read from the address bar of the front
browser by the Windows helper (`spec/system-part.md` 2.16). The door has:

- `usage.sites` (read): the top sites for a range of days, `{hostname, browser, seconds, percent}`; `enabled` is false while the setting is off.
- `sys.site` (helper, E.6): the helper says the host of the site in the front tab of a browser, or no host. Only the host name, never a path.
- `do.site_watch` (command, E.6): the service turns the read of the address bar on or off.
- The capability item `websites` (the 20th item of the door, answered by the service): `yes` on Windows with a helper, `limited` on Linux and macOS.

Not in 3.0: the browser extension, the call `site.report`, the client kind `browser`, limits or blocks on a site, the system site block, an MCP tool for sites.

### E.9 The local web address (built:  on 2026-12-15)

Developer mode makes read keys (`keys.create`). The local web address lets a script in any language use them. It is the one
exception to "the service opens no port". It is part of the service (`crates/pulse-service/src/bridge.rs`): one thread with its own
small `tokio` runtime and `axum`; the rest of the service has no async code.

- **Off by default.** It listens only while developer mode is on and the person switched the address on (`developer.set` with
  `bridge`). `developer.set` with `on` false, or with `bridge` false, closes it at once. It is never offered when Pulse serves every
  user of the PC.
- **The address:** `127.0.0.1` and one port (default 47821, `port` of `developer.set`), never `0.0.0.0` and never `::`. The code binds
  `127.0.0.1` and refuses any other address; the system test reads the listening sockets of the system and fails on any other.
- **One request is one POST to `/`** with the JSON-RPC body of the pipe, at most 64 KiB, and `Authorization: Bearer <key>`. The
  answer is the JSON-RPC answer of the door, with the status 200. The checks run in this order; each failure ends the request and
  nothing reaches the service:
  1. `Host` must be `127.0.0.1:<port>` or `localhost:<port>`; any other (a DNS rebinding) is 403.
  2. An `Origin` header, if there is one, must be `http://127.0.0.1:<port>` or `http://localhost:<port>`; any other is 403, so the
     web page of another site cannot read. A request with no `Origin` (a script) is fine. No CORS header is ever sent; the list
     of other origins that E.7 mentions stays empty.
  3. The path must be `/` (404) and the method POST (405, `Allow: POST`).
  4. The key must be good: a missing, wrong or revoked key, or developer mode off, is 401. The key file is read again for each
     request, so a revoked key stops at once.
  5. The body must be one JSON-RPC 2.0 request with an `id` (400).
  6. The call must be a read: the class `read`, or `door.describe`, `status.get`, `capabilities.get`; its callers must list
     `read_key`. Any other call is 405: every change, `developer.set` and `keys.*`, `hello` (the bridge says `hello` itself),
     `events.subscribe` (events over the bridge are not built), and any call that does not exist.
- The service runs the call as the caller kind `read_key` and the client kind `tool`. So a key can read and nothing else, and an AI
  client can never make or list a key or change developer mode: `mcp` is refused for `developer.set` and `keys.*` before any confirm.
- One key belongs to the person of the service (user mode). A key never says which PC or which `pcs`: `usage.*` take `pcs` as on the pipe.
- Nothing of a request goes into a log (section G): a refusal logs a fixed word and a call name that exists.
- Tests: `crates/pulse-service/tests/local_web.rs` (a wrong Host, a foreign Origin, no key, a wrong key, a revoked key, calls that
  are not reads, other methods and paths, the listening address, off and on again, a port in use, and a script in Python that reads
  today's total and fails to set a goal).

## F. Time and identity in messages

- **Times.** Every time is a stamp: `{ "utc_ms": <integer>, "offset_min": <integer> }`. `utc_ms` is UTC
  milliseconds since 1970-01-01. `offset_min` is the local offset from UTC in minutes at that moment, east is
  positive (UTC+1 is 60, UTC-5 is -300). The stamp keeps the local day correct on a day when the clock changes.
- **Days.** A day is a local date, `"yyyy-mm-dd"`, in the time zone of the PC at that day. "Today" starts at
  local midnight. A week runs from Monday to Sunday.
- **Lengths of time.** `*_seconds` fields are whole seconds. `*_ms` fields are milliseconds. `*_minutes` fields
  are whole minutes. A time of day in a rule is `*_minute`: minutes after local midnight (0 to 1439).
- **Percent.** A `percent` is a number from 0 to 100. `percent` in `goal` is a whole number, cut down.
- **Users.** A user is a Pulse id: a random UUID in lower case, for example
  `4f1c2b7e-9a3d-4e58-8c61-0d2f7a9b3e10`. The door never shows a SID or a uid. The service maps them (section C).
- **Apps.** An app is identified by its normalized key plus a display name. The key is the one 2.x uses
  (data.md section 7): take the program path, or the app name if there is no path; trim it; keep the part after
  the last `\` or `/`; cut at the last `.` (if it is not the first character); trim again; make it lower case.
  An empty key is dropped. The display name is read from the program file by the helper at the time of use.
- **Sites.** A site is a host name only, never an address.
- **Ids.** A row id (a focus session) is text of the form `<dev>:<seq>`, for example `"1:42"`. `dev` is the number
  of the device inside this file and `seq` is its counter (`spec/data-format.md` section 3.2). `dev` is local to the
  file, so the id is for this PC's file only; linked PCs use the device uuid as the global name. A command id is a
  number. An alert id and a `confirm_id` are random text that cannot be guessed.
- **Text keys.** An alert has `title_key` and `body_key`, the text keys of 2.x. `args` has the values.

## G. Privacy rule D7

No call and no event puts usage data into a log. Usage data is the name of an app, a site, a window title, a
time of use, or a number that comes from them.

- The service and the helper log only: the call name, the caller kind, the client kind, the error name, the time
  the call took, and the size of the message. Nothing from `params`, `result` or an event payload is logged.
- The fields `message` of an error, `last_error` of a tracker and `detail` of a command result are written so
  that they never hold usage data. They are short fault texts.
- A log line about a dropped subscriber holds the client kind and the words "buffer full". Nothing else.
- The forwarder and the HTTP bridge follow the same rule.
- an earlier step tests this: it sends every example with a marker app name through the service, and then searches all
  log files for the marker. The marker must not be found.

## H. The intent table

One row for each face need. Each row names the calls and events that serve it. No row is empty. Calls in
`code style` that are in section E.7 are reserved for a later stage. A need that has no call in stage 1 says so.

| Face need | Calls | Events | Notes |
|-----------|-------|--------|-------|
| **Tray** (today's time and alerts) | helper: `hello`, `helper.hello`, `sys.alert_clicked` (a press of an alert button runs the call of the button, section E.5), `sys.tray_action` (maps to `focus.start`, `focus.stop`, `break.snooze`, `break.dismiss`, `confirm.answer`, `update.check`, `service.stop`) | commands `do.tray_state`, `do.show_alert`, `do.clear_alert` | The tray lives in the helper, which may call only `hello`, `helper.hello` and `sys.*`. It draws the icon, the tooltip and the menu state from `do.tray_state` (no poll, no subscription), and sends each menu click as `sys.tray_action` (the service runs the mapped call as client kind `tray`). "Open Pulse" and the page items "Open Dashboard", "Focus", "Reports" and "Settings" are shell actions (the shell opens on the click target `today`, `focus`, `week` or `settings`). "Check for Updates" is `sys.tray_action` `check_updates`, which the service runs as `update.check`. |
| **Main screen** (today, a few insights, the few controls) | reads: `status.get`, `capabilities.get`, `usage.today`, `usage.range`, `usage.days`, `usage.week`, `usage.apps`, `apps.icon`, `usage.sound`, `usage.timeline`, `focus.current`, `focus.list`, `rules.get`, `settings.get`, `categories.get`, `alerts.recent`, `insights.list`, `controls.get`, `backup.inspect`; changes: `insights.act`, `insights.undo`, `insights.restore`, `insights.dismiss`, `controls.set`, `limit.more_time`, `goal.set`, `limit.put`, `limit.delete`, `break.set`, `break.snooze`, `break.dismiss`, `winddown.set`, `focus.start`, `focus.set`, `focus.stop`, `focus.allow_app`, `category.set`, `hearing.set`, `settings.set`, `data.export`, `data.export_for_pulse_2`, `logs.export`, `backup.create`, `backup.restore`, `data.delete_range`, `data.delete_all`, `data.forget_today`, `data.delete_pulse_2`, `import.start`, `import.state`, `focus.back_to_work`, `update.status`, `update.check`, `update.install`, `dashboards.list`, `dashboards.add`, `dashboards.add_link`, `dashboards.approve`, `dashboards.activate`, `dashboards.remove`, `account.status`, `account.sign_in`, `account.sign_out`; `confirm.pending`, `confirm.answer`, `events.subscribe` | `usage.changed`, `front_app.changed`, `session.changed`, `alert.raised`, `alert.cleared`, `rules.changed`, `settings.changed`, `capabilities.changed`, `helper.missing`, `helper.back`, `confirm.requested`, `confirm.closed`, `import.progress`, `update.changed` | Goes through the forwarder with the main screen list. The own dashboards are two cards at the end of the sheet "Language and theme"; the shell adds the commands `dashboard_prompt`, `dashboard_add` and `dashboard_apply` for them (a word or a file dialog, never a path from the page), and `dashboard_link_fetch`, `dashboard_link_add` and `dashboard_link_cancel` for "link a dashboard" (the page passes the address that the person typed; the shell downloads it once, with `pulse-http`, and the page never sees the file). The account of the paid sync is one more card at the end of the sheet "Linked PCs"; the shell adds the command `account_open_page`, which opens the `page` of `account.status` only if it is an address on the server of this build. The insights with one action each are `insights.list`, `insights.act` and `insights.dismiss` (stage 4 `spec/insights.md`). The five controls are `controls.get` and `controls.set`, and "5 more minutes" is `limit.more_time` (stage 4). Backup is `backup.create` and `backup.restore` (stage 2). Capability items that are `no` or `limited` show their reason, so the screen can say "limits cannot be locked on this PC". |
| **Weekly summary** (one alert with one suggestion) | `usage.week`, `usage.apps` (from `week_start` to `week_end`), `focus.list`, `alerts.recent` | `alert.raised` and `alert.cleared` with kind `weekly`; command `do.show_alert` | The alert kind `weekly` and its target `week` are in the door now. The service raises it in stage 2. The suggestion is the first insight of the week (`insights_for_week` of the service, `spec/insights.md` section 3). |
| **MCP read** | `hello` (client `mcp`), `status.get`, `capabilities.get`, `door.describe`, `usage.today`, `usage.range`, `usage.week`, `usage.apps`, `usage.sound`, `usage.timeline`, `focus.current`, `focus.list`, `rules.get`, `settings.get`, `categories.get`, `alerts.recent` | none (MCP over standard input and output has no stream) | Stage 1 builds the read tools. Every one is a read call. |
| **MCP change with confirm** | every change call (the answer is `needs_confirm`); `confirm.pending`; `confirm.answer` by a face | `confirm.requested`, `confirm.closed` | Section E.4. The AI never confirms. Stage 1 specifies it and builds no change tool. |
| **Command line `export --for-pulse-2`, `doctor`, `logs`** | `data.export_for_pulse_2`; `data.doctor`; `logs.export` | none | The first goes through the confirm step when an AI asks. `doctor` changes nothing. |
| **Command line `help`** | none: the text is in the program. `door.describe` gives the call list for `pulse help --json`. | none | `help`, `-h`, `--help`, `/?` and no arguments print usage. |
| **Command line `version`** | `hello` (the answer holds `service_version` and `door_version`) | none | `pulse <version>` prints the version of the program itself. With `--json` it also prints the service version. |
| **Command line `status`** | `hello`, `status.get` | none | `Recording` when the door answers with `state` `running`. `Not running` when no service answers. `Last saved` is `last_saved`. |
| **Command line `today`** | `usage.today` | none | Screen time, goal progress, the top 5 apps. `--json` prints the answer as it is. When no service answers, every data command prints that Pulse is not running and how to start it (`pulse start`), exits with code 2, and creates nothing. It never starts the service. |
| **Command line `week`** | `usage.week` | none | One line for each day, the total, the average, the comparison with last week. |
| **Command line `apps`** | `usage.apps` (default `top` 10, at most 100); with `--week`, `usage.week` first and then `usage.apps` from `week_start` to `week_end` | none | Today's top apps, or the week's. |
| **Command line `start`** | none for the start itself, because the door is not up yet. Then `hello` until it answers (15 s at most), then `status.get`. | none | User mode: the program starts the service. System mode: it asks the system service manager. Prints "Already running" if `hello` answers at once. |
| **Command line `stop`** | `service.stop` | `service.stopping` | Prints "Not running" if no service answers. In system mode only an admin may stop the service (`not_allowed` otherwise). |
| **Dashboard level 1: "Make my own dashboard"** | `door.describe` and the read calls, for the prompt that describes the data; `dashboards.propose` (stage 6) hands the finished file to Pulse | `confirm.requested`, `confirm.closed` | Pulse copies a ready prompt built from `door.describe` and the examples of this file. The dashboard that comes back runs in the locked box with the dashboard list of section E.7. With the AI linked through MCP, `dashboards.propose` goes through the confirm flow: "add this dashboard?". |
| **Dashboard level 2: link one** | `dashboards.add_link`; the shell downloads the file once, after the person saw the host and the size | none | The page runs in the locked box with no network. It uses only the dashboard allow-list, so it reads and cannot change. |
| **Dashboard level 3: the data directly, with a read-only key** | `keys.create` (stage 6); then over the HTTP bridge: `hello`, `status.get`, `door.describe`, every read call, `events.subscribe` | all topics that a `dashboard` may have | The caller is `read_key`. Every call whose callers list `read_key` is a read call. A script in any language can use it. |
| **Family mode (PIN session)** | `pin.open`, `pin.close`, `family.set` (stage 5); every read call; every change call with `pin_session` in its callers | `rules.changed`, `settings.changed`, `confirm.requested` | The child (`os_user`) always sees the rules with `rules.get`. A call with `Family lock: yes` returns `pin_required` for the child. The parent uses the same few controls as everyone. A lawyer checks family mode before it ships. |
| **A linked device** | `link.start`, `link.accept`, `link.list`, `link.remove` (stage 6); then every read call, and the remote controls: `goal.set`, `controls.set`, `limit.put`, `limit.delete`, `break.set`, `winddown.set`, `focus.start`, `focus.stop`, `hearing.set` | all topics a read caller may have | The caller is `linked_device`. It cannot delete data, change settings or categories, or answer a confirm. The controlled PC always shows the change (`rules.changed`, and an alert). A change for a PC that is off waits and applies at its next start (stage 6). Data sync between the PCs of one person (rows, settings, categories, deletes) is not remote control; it is the person's own data on their own PCs (`spec/linking.md` section 7). The limits in this row hold for remote controls and for family links. There is no remote read: every linked PC holds the data itself. |
| **Developer mode** | `developer.set` (stage 6); `door.describe`; every read call; for a `tool` client, the change calls | all topics a `tool` may have | Off by default. The HTTP bridge (E.9) serves reads with a read key, when the person also switched it on. A `tool` on the pipe or socket may use change calls only when the mode is on. |
| **The helper** (the system part, no person) | `hello`, `helper.hello`, `sys.capabilities`, `sys.front_app`, `sys.app_icon`, `sys.idle_notice`, `sys.session`, `sys.os_focus`, `sys.sound`, `sys.alert_clicked`, `sys.tray_action`, `sys.safety_check`, `sys.command_result`, `sys.error` | commands `do.watch_idle`, `do.os_focus_watch`, `do.show_alert`, `do.clear_alert`, `do.play_sound`, `do.minimize_app`, `do.close_app`, `do.tray_state`, `do.screen_action`, `do.poll`; `helper.missing`, `helper.back` | Section E.6. |
| **Data: export, delete, import, go back** | `data.export`, `data.export_for_pulse_2`, `logs.export`, `backup.create`, `backup.inspect`, `backup.restore`, `data.delete_range`, `data.delete_all`, `data.forget_today`, `data.delete_pulse_2`, `import.start`, `import.state`, `data.doctor` | `import.progress` (only for an import) | The overview says the person owns the data: export, backup or delete at any time. `data.delete_pulse_2` is the person's own choice to remove the old Pulse 2 data; Pulse 3 never does it by itself. `logs.export` gives the log files for a crash note. |
| **Updates** (the three modes, the tray item, "Restart now") | `update.status`, `update.check`, `update.install`, `sys.tray_action` (`check_updates`) | `update.changed`, `service.stopping` (reason `update`), `alert.raised` (kind `update`) |. The state is read once and followed by the event; no face polls. The update mode is the setting `update_mode` (`settings.set`). A build that is not an installed package answers `unavailable` with the reason `dev_build`. |

### What I added to the outline (face needs with no call)

These came out of the intent table. The outline did not list them.

| Need | Added |
|------|-------|
| `pulse stop` and the tray "Exit" had no call | `service.stop` |
| A tool or the "Make my own dashboard" prompt needs the list of calls | `door.describe` |
| A face that starts after an AI asked for a change must still show the confirm | `confirm.pending` |
| The service owns the one timer (P6), so it must be able to ask the helper for a look | the command `do.poll` (safety check and sound) and the command `do.watch_idle` (idle comes as notices) |
| `pulse export --for-pulse-2`, an import from the screen and its state, `pulse doctor`, the logs for a crash note, "also delete my Pulse 2 data", focus "Back to work" had no call | `data.export_for_pulse_2`, `import.start`, `import.state`, `data.doctor`, `logs.export`, `data.delete_pulse_2`, `focus.back_to_work` |
| The weekly summary alert has no kind among the 8 | the alert kind `weekly` and the click target `week` |
| The first-close hint had no way to reach the service | the alert kind `hint` is raised when `settings.set` sets `close_to_tray_hint_shown` to true |
| Family mode and a child need a clear error | the error `pin_required` and the `Family lock` line of each call |
| A call before `hello`, and a confirm id that is gone | the errors `hello_required` and `unknown_confirm` |
| Update, dashboards, account | reserved in E.7, built in their stages (insights: built) |
