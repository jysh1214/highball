# Command protocol

Everything goes through one door. A command is a JSON object with a `cmd`
field; the reply is

```
{"ok": true,  "result": ...}
{"ok": false, "error": {"code": "hole_occupied", "message": "..."}}
```

`code` is stable and meant for programs; `message` is for people. A rejected
command changes nothing.

```sh
curl -s localhost:7878/api/command -d '{"cmd": "help"}'
curl -s localhost:7878/api/command -d '{"cmd": "place", "kind": "74HC04", "at": "F20"}'
curl -s localhost:7878/api/command -d '{"cmd": "read", "target": "U1.1Y"}'
```

The same commands are what the [Python API](python.md) sends, in-process or
over HTTP, and what the browser sends over its WebSocket.

## Commands

| | Commands |
|---|---|
| Look | `state` `read` `netlist` `diagnostics` `library` `layout` `pcb` `help` |
| Edit | `place` `update` `remove` `connect` `undo` `redo` `define_chip` |
| Project | `new` `load` `save` |
| Stimulus | `drive` `clock` `press` `release` `set_switch` |
| Time | `step` `settle` `reset` |
| Waveforms | `watch` `unwatch` `trace` |
| Server only | `run` `pause` `save_file` |

`help` describes each one with its arguments. An unknown argument is an
error, not something that is ignored.

**Targets** (`read`, `drive`, `clock`, `watch`, `connect`) name a net by
anything on it: a hole (`"A5"`, `"T+3"`), a rail (`"T+"`, `"B-"`) or a pin,
by number or name (`"U1.3"`, `"U1.1Y"`, `"LED1.anode"`).

**Times** are strings with a unit (`"20ns"`, `"1.5us"`, `"3ms"`); a bare
number means nanoseconds.

**Dry runs.** `place`, `update` and `connect` accept `"dry_run": true`: the
command is checked exactly as usual and reports where the pins would land,
but nothing changes.

## Editing

```json
{"cmd": "place", "kind": "resistor", "a": "A5", "b": "A9", "ohms": 330}
{"cmd": "place", "kind": "74HC00", "at": "F10"}
{"cmd": "connect", "a": "U1.VCC", "b": "T+"}
{"cmd": "update", "id": "U1", "at": "F12"}
{"cmd": "remove", "id": "R1"}
```

`place` takes a part kind and that kind's fields
([the list](project-files.md#parts)); a chip name works as the kind. `connect`
joins two nets with a wire and chooses free holes on their strips itself,
which is usually what a script wants; `place` with kind `wire` puts a wire
in two exact holes. Every edit is an undo step.

## Server

`highball serve` exposes the protocol in two ways:

- `POST /api/command`, with the command as the body. The HTTP status is 200
  whether or not the command succeeded; look at `ok`.
- `GET /api/ws`, a WebSocket. Each text message is a command, answered by
  its reply. A `"tag"` in a command is echoed in its reply, to pair them up
  when several are in flight.

The WebSocket also pushes. On connecting, and then whenever anything changes
(whoever changed it), every client receives the complete state:

```
{"event": "state", "state": { ...the result of the "state" command... }}
```

and, while the clock runs with nothing else changing, the time a few times a
second:

```
{"event": "time", "time_ps": 1288000000000, "time": "1.288s"}
```

### Server-only commands

| Command | Does |
|---|---|
| `run` | Let time advance on its own. `speed` is simulated seconds per real second |
| `pause` | Stop the clock; time then moves only on `step` and `settle` |
| `save_file` | Write the project back to the file the server was started with |

The server's `state` also carries `running`, `speed` and `file`.

### Who may connect

By default the server listens on 127.0.0.1 only. Browsers let any web page
send requests to localhost, so the API refuses a request whose `Origin` is
not the server itself, and one whose `Host` is not one of the server's own
addresses. Clients that are not browsers send no `Origin` and are let in.
With `--host 0.0.0.0` anyone who can reach the machine can edit the board.
