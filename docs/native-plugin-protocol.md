# Native integration plugin protocol

The `neruvik.elasticsearch` Marketplace integration illustrates the native plugin protocol. The IDE
renders views and owns project settings, credential storage and process lifetime. The worker
supplies view definitions and performs requests to the configured Elasticsearch server.

## Installation and trust

Each host instance supervises one registry entry with its own status, generation, and pending
calls. The host checks both the manifest and launcher on every launch. For bundled workers, the
IDE searches its executable directory. A macOS app bundle checks `Contents/Resources` first for
the manifest. Elasticsearch uses only the private installation directory prepared by Marketplace
from a verified catalog. Its launcher is `neruvik-elastic` or `neruvik-elastic.exe` on Windows.
Both files must resolve inside their trusted installation directories. Project settings, the
current directory and PATH do not supply launcher paths.

```json
{
  "id": "neruvik.elasticsearch",
  "name": "Elasticsearch",
  "version": "0.1.0",
  "protocol_version": 1,
  "capabilities": ["elasticsearch/execute","neruvik.ui.v1","neruvik.elastic-workspace.v2"],
  "executable": "neruvik-elastic"
}
```

Version identifies the installed worker release. Protocol version and capabilities must match the host and be confirmed by the worker before the host sends a request. Native workers run with the local user's permissions. Install them only in a directory you trust and control.

### Marketplace registration

The Marketplace can register third-party SDK plugin IDs from a subscribed,
signature-verified catalog. A native release binds its publisher and ID to the
source, version, OS, architecture, protocol, declarations and executable hash.
The `neruvik.` namespace stays reserved for IDE integrations. Third-party
releases support the current wire protocol, the `neruvik.ui.v1`,
`neruvik.ui.fields.v1` (only together with the former), `neruvik.run-targets.v1`
and `neruvik.debuggers.v1` declarations and custom method declarations prefixed by `publisher/` (for example,
`example/echo`). Each method name uses letters, digits, dots, underscores or
hyphens. The generic slot currently grants no IDE permissions and has no
registered dependency peers.

**Install** verifies the artifact and checks the staged manifest before saving
the registration in the user profile, for all projects. The signed release
supplies the manifest data. The IDE stages the executable in a private slot
under its own Marketplace directory with a fixed launcher name. Project
configuration supplies neither an installation root nor a launcher.
**Allow and run** approves startup separately for that version. The IDE keeps
the consent with the SHA-256 of the package, starts the plugin with each project
from then on and verifies the package again every time; an update asks once more.
The host checks the worker identity at the handshake. After startup, **Open plugin panel** mounts the default view of a
third-party worker that declares `neruvik.ui.v1`. Its view ID is the plugin ID
and can contain up to 96 bytes. The Marketplace renders text fields, selectors,
buttons and [settings forms](#settings-form-fields), and forwards button events
and changes of fields with `refresh` with the mounted revision.
**Close plugin panel** releases that revision and leaves the worker running.
Named regions, integration output tabs and host actions require an integration
with corresponding renderers and action handlers in the IDE. Closing the project or choosing **Stop** stops the worker.

### Permissions and dependencies

The Rust SDK exports `Manifest`, `Permission`, and `Dependency`. A manifest can
add the following fields. Existing manifests that omit them are read as empty
lists.

```json
{
  "permissions": ["network"],
  "dependencies": [{"id": "neruvik.elasticsearch", "version": "^0.1"}]
}
```

Protocol 1 recognizes `network`, `workspace_read`, `workspace_write`, and
`connection_credentials`. The latter covers credentials selected by the IDE for
an approved connection. A trusted registration defines which permissions its
worker may declare. These fields describe approved access. Native processes
continue to run as the local OS user.

A dependency requires a trusted native installation with the declared ID and a
package version matching the SemVer requirement. Bundled workers can reference
registered workers in the same distribution directory. The host checks the
entire required graph before starting the requesting worker, including every
manifest's registration and launcher. It rejects duplicate declarations, missing
or incompatible dependencies and dependency cycles. Dependencies are validated
as installations. Their processes still start on demand through their own
hosts.

A signed native marketplace release can carry the same optional fields. Staging
copies them into its runtime manifest. The marketplace currently stages each
worker in an isolated installation slot, so a required peer in a separate
installation is unavailable to that worker.

The child environment is cleared. On Windows it receives the operating system locations `SystemRoot` and `WINDIR` when available. Worker stderr is drained and discarded. Diagnostics report fixed transport or installation errors. Stdin carries only the selected connection and its required secret. Anonymous requests omit the secret. The IDE resolves stored credentials against their saved origin and keeps local CA trust separate from the project JSON. The worker validates the endpoint and CA and disables redirects and automatic HTTP retries. See [local builds](builds.md) for installation and recovery.

## Transport

Use JSON-RPC 2.0 over stdin and stdout. Stdout carries protocol messages exclusively. Keep the streams open for the process lifetime. As in the [VSIX transport](extension-host-protocol.md), prepend a single `Content-Length` header and a blank line. The length counts UTF-8 bytes. Native workers run directly, without Node.js, and omit the VSIX project URI. The native host shares the framing convention and shutdown sequence with the VSIX host. It uses separate process code so it can bound the header and request queues, keep credentials out of stderr logs, and require a successful handshake before accepting work.

The following notification is 62 bytes. Each header line ends with CRLF, including the blank line before the body.

```text
Content-Length: 62

{"jsonrpc":"2.0","method":"$/cancelRequest","params":{"id":3}}
```

The header is limited to 128 bytes and the JSON body to 32 MiB. Elasticsearch HTTP responses retain the existing 2 MiB raw response limit. Requests retain NDJSON bulk encoding, including the terminating newline. Four calls can be in flight per worker. Excess requests return a busy error. Reply IDs let the host handle out-of-order results. Unknown IDs and replies to expired calls are discarded.

## Methods and errors

| Method | Parameters | Result |
| --- | --- | --- |
| `initialize` | `id`, `protocol_version`, `capabilities`, `locale` | Identity object with `id`, `protocol_version`, `capabilities` |
| `elasticsearch/execute` | `config` with `url`, `username`, `auth` (`none`, `basic`, `api_key`), `trusted_ca`, optional `secret`, `method`, `path`, `body` | `code` (HTTP status), `body` (text), `headers` (list of name/value pairs) |
| `$/cancelRequest` | `id` of the in-flight call | Notification |
| `shutdown` | Omitted | `null` |
| `exit` | Omitted | Notification |

A successful protocol result can carry any Elasticsearch HTTP status, including 4xx or 5xx.

```json
{"jsonrpc":"2.0","id":3,"result":{"code":403,"body":"{\"error\":\"forbidden\"}","headers":[["content-type","application/json"]]}}
```

| Error code | Meaning |
| --- | --- |
| `-32600` | Invalid call for the current state |
| `-32601` | Unknown method |
| `-32602` | Invalid parameters |
| `-32001` | Incompatible protocol or capabilities |
| `-32002` | Elasticsearch validation, transport or response error |
| `-32003` | Worker at capacity |
| `-32004` | Worker has not initialized or is shutting down |
| `-32005` | A potentially mutating request was dispatched without a confirmed result |

Malformed framing or undecodable messages terminate the session. A future capability may negotiate notifications such as `$/progress`, with `params.id` equal to the originating request ID and a `params.value` payload. Protocol 1 Elasticsearch workers do not emit progress or stream messages.

## Example session

Each JSON line below is one message body. Frame each body separately as shown under Transport. The host reserves IDs 1 and 2 for initialization and shutdown. Execution IDs start at 3.

The host sends the expected identity and locale. The worker confirms its identity before it receives any connection details.

```json
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"id":"neruvik.elasticsearch","protocol_version":1,"capabilities":["elasticsearch/execute","neruvik.ui.v1","neruvik.elastic-workspace.v2"],"locale":"en"}}
```

```json
{"jsonrpc":"2.0","id":1,"result":{"id":"neruvik.elasticsearch","protocol_version":1,"capabilities":["elasticsearch/execute","neruvik.ui.v1","neruvik.elastic-workspace.v2"]}}
```

The host requests cluster health anonymously. The empty `trusted_ca` selects the default trust configuration. Both `trusted_ca` and the optional `secret` belong directly in `params`, alongside `config`.

```json
{"jsonrpc":"2.0","id":3,"method":"elasticsearch/execute","params":{"config":{"url":"http://127.0.0.1:9200","username":"","auth":"none"},"trusted_ca":"","method":"GET","path":"/_cluster/health","body":""}}
```

The worker returns the HTTP body as text and pretty-prints this JSON response. If the call times out instead, the host sends the cancellation notification shown above for ID 3.

```json
{"jsonrpc":"2.0","id":3,"result":{"code":200,"body":"{\n  \"status\": \"green\"\n}","headers":[["content-type","application/json"]]}}
```

A malformed execution request, for example one missing `method` inside `params`, receives a JSON-RPC error with the same request ID.

```json
{"jsonrpc":"2.0","id":4,"method":"elasticsearch/execute","params":{}}
```

```json
{"jsonrpc":"2.0","id":4,"error":{"code":-32602,"message":"Invalid Elasticsearch request"}}
```

Finally the host requests shutdown, receives the acknowledgment and sends the exit notification. The worker exits without replying to the notification.

```json
{"jsonrpc":"2.0","id":2,"method":"shutdown"}
```

```json
{"jsonrpc":"2.0","id":2,"result":null}
```

```json
{"jsonrpc":"2.0","method":"exit"}
```

## Process lifetime

The host launches at most one Elasticsearch worker per IDE instance, on demand. Startup has a five-second handshake deadline. Each call builds its HTTP client from the selected origin, authentication and TLS settings. The HTTP client bounds execution to 30 seconds and the host bounds the request exchange to 40 seconds. On timeout, the host stops waiting, sends a cancellation notification and discards late results. The blocking HTTP call can continue until its network deadline. Cancellation cannot confirm a rollback on the server.

Stop, restart, disable, project close and exit invalidate outstanding calls. The supervisor gives the worker 500 ms to acknowledge `shutdown`, sends `exit`, then allows up to 500 ms for the process to exit before killing and reaping it. Closing during startup can terminate the child before a handshake completes. No generation can settle requests issued to another. Recovery from a failed process requires an explicit restart. If a potentially mutating request loses its reply, the error tells the user to check the cluster before retrying.

## Declarative UI v1

The Elasticsearch worker advertises `neruvik.ui.v1` in its manifest and
initialize response. The capability is required when pairing the worker with an
IDE that renders the new console. Match the binary and manifest with the IDE release.

| Method | Parameters | Result |
| --- | --- | --- |
| `ui.mount` | `view`, `locale` | Snapshot with `id`, positive `revision`, `sections`, and `outputs` |
| `ui.event` | `view`, `revision`, `action`, `fields` | Patch with `view`, `base_revision`, optional `replacement`, and optional `action` |
| `ui.unmount` | `view`, `revision` | `null` |

The renderer owns edits and egui widget state. Use stable IDs across worker
replacements and assign a new ID when the purpose or type of an input changes.
A replacement snapshot needs a higher revision within the same process. The host
checks IDs, sizes, and the base revision before accepting the replacement or
executing an intent. Edits stay local until an action captures them. Results
received from an old process generation are discarded. The SDK's `Views`
tracks active snapshots and their locales and only accepts events for declared
buttons on a mounted revision. A stale event returns `-32006`. The host
requests a fresh snapshot and waits for a new action. Unmount releases the
referenced snapshot, including when a panel is closed while a reply is pending.

The renderer supports titled sections, single-line inputs, multiline editors,
selects, buttons, and tabs for named text results. For Elasticsearch REST, sources
are `body`, `curl`, and `headers`. The plugin can add, rename, and reorder these
tabs in its own build. The host supplies the actual response data.

The REST form sends the typed intents `elasticsearch_request` and
`save_elasticsearch_query`. The IDE validates the query again and selects the
connection from the active workspace before executing. It handles credential
lookup and local storage. Neither the UI snapshot nor the click event includes
credentials, trusted CA paths, or project paths.

See the [SDK guide](plugins/rest-panel.md) for a runnable example and a reload
procedure.

The Elasticsearch worker also advertises `neruvik.elastic-workspace.v2`. Its
`elastic.navigation` view supplies the workspace tabs and returns
`open_elasticsearch_page` intents. Its `elastic.diagnostics` view supplies the
available checks and returns an `elasticsearch_diagnostic` intent with a
relative resource and the response type. The IDE requests that resource with
GET over the selected connection and renders the output. Settings remain
reachable if the worker fails to start.

The worker also mounts `elastic.overview`, `elastic.indices`, and `elastic.analysis`.
Their sections order named `region` controls and declare the available actions.
A region's `source` selects a native renderer that the IDE and worker agree on.
The renderer supplies charts, tables, dialogs, and JSON editors and retains
filter text, focus, selection, and drafts locally. A `tabs` control carries
ordered IDs and localized labels for renderer content. The worker can rename,
reorder, and remove supported regions, tabs, and action bindings.

Overview declares the heading, health, inventory, trends, shard views and raw
response as separate regions. The worker orders the shard and response tabs.
Indices declares the list toolbar, the detail tabs and the available index
operations. The `manage_index` intent selects the local operations dialog for
the current index. The editor keeps filters, selection and the selected detail
tab across a worker restart. It validates the current selection and still asks
for confirmation before closing or deleting an index.

Analysis declares the query display tabs, Profile action, result tabs and
Explain region. The IDE retains the draft and widget selection across mounts.
Explain uses the query clause from the last successful profile request and
the selected hit, including its routing when supplied.

Workspace events return an `elasticsearch_workspace` intent. Index intents
define the read requests, follow-up reads, and maintenance requests. Analysis
intents prepare the profile and explain requests. For overview sampling
`elasticsearch/overviewPlan` accepts null parameters and returns the health,
indices, shards, version, stats, and fallback stats paths. The IDE uses the
active connection for these requests and retains responsibility for destructive
action confirmation, credential lookup, and result rendering.

## Settings form fields

A control of the kind `field` belongs to a settings form. The types are in
`crates/plugin-api/src/ui/fields.rs`, the builders in
`neruvik_plugin_sdk::fields`. The IDE draws the same rows in the forms of
[run targets](#run-targets-v1) and in mounted panels.

```json
{"id":"container","kind":"field","label":"Container","description":"From the engine.","error":"","refresh":true,
 "input":{"type":"select","initial":"app","options":[{"value":"app","label":"shop-app-1"}],"state":"ready","editable":true}}
```

`label` is required and is always the accessible name. `description`, `error`
and `refresh` can be left out. An error replaces the description, and the field
gets a red outline.

| `input.type` | Other members | Value |
| --- | --- | --- |
| `text` | `initial`, `hint`, `rows` (1 to 24) | text |
| `select` | `initial`, `options` (at most 2048, `value` and optional `label`), `state`, `editable` | one of the options, or another text |
| `choice` | `initial`, `options` (2 to 6) | one of the options |
| `switch` | `initial` (boolean) | `true` or `false` |
| `path` | `initial`, `hint`, `pick` (`file` or `directory`) | a path: relative with `/` when it was picked inside the project, `.` for the project itself, absolute otherwise |
| `secret` | `hint` | never sent to the plugin |
| `target` | `initial` | the ID of a run target, empty for this computer |
| `button` | `text` | none; the control ID is the action |

A section with a field is a row. Its title is the visible label; without one it
is the label of its first field. A row can have four controls, two of them with
a value: the first is short and the second long, such as a user and a directory.

**Compatibility.** The wire format of the older controls is unchanged. A panel
needs the capability `neruvik.ui.fields.v1` besides `neruvik.ui.v1`. An IDE that
does not know it refuses the plugin before starting it, and an IDE that does
refuses a view with fields from a plugin that did not declare it with the
message for incompatible plugins. Run targets need no other capability: every
IDE that knows `neruvik.run-targets.v1` knows the fields.

**Changes.** A change of a field with `refresh` asks for the form again, with
all values: `changed` of `targets/form`, or `ui.event` whose `action` is the ID
of the field. A field that is typed in is sent after half a second without a
key, or when it loses the focus. A changed field without `refresh` is not sent
until something else is. The answer replaces the form. Values, focus and caret
of fields with the same ID stay, and the values of fields that are not shown now
come back with them. Changes are answered in order. One that is not answered
when another field changes is asked again with the newer values, and an action
is never repeated or given up because of a change.

**Dependent values.** `set` of a view, by field, gives fields a value:
`"set":{"directory":"/srv/app"}`. It is left out when empty. Name only fields of
the same view, and only values that they can have; a secret cannot be set.
Describe the form as if these values were there already. The IDE uses `set` only
in an answer to a change or an action. It drops all of it when the changed field
has another value by now, and a single value when the person has edited its field
since the question. A value set this way does not ask for the form again.

**Options.** `state` of a select is `ready`, `loading` or
`{"failed":"No answer."}`. `loading` is for a form of a run target that comes
with probes: the IDE shows it while it is asking, and says that the list is not
available when the answer never came, for example because the way to the target
is broken. In a panel every answer is final. The value that is chosen stays and
is shown while the options are loading, failed or do not have it; its last known
label is kept. Give a select whose list can fail `editable`, so that a name can
be typed. With it, use options whose label says the same as the value, because
the field has the value.

**Secrets and targets** are only for run targets; a panel with one is refused,
because it has nothing to use them for. A secret is kept in the credential store
of the system. The form only shows that it is set, and lets the person replace
or remove it. It is written when the person saves, away from the thread that
draws; when the store refuses, nothing is saved and the draft stays. The options
of a `target` come from Neruvik: this computer, and the targets of the project
except those that would lead back to this one.

## Run targets v1

A plugin with the capability `neruvik.run-targets.v1` provides kinds of run
targets: places other than this computer where programs of a project run. The
wire types are in `crates/plugin-api/src/targets.rs`. `neruvik_plugin_sdk::targets`
has the trait `Provider` and `serve`, and
[`run-target`](../crates/plugin-sdk/examples/run-target/main.rs) is a complete example.

A plugin never starts a program. It answers with commands and probes, and
Neruvik runs them, owns their output, their deadline and their end. Every call
is stateless, so the host starts a worker that died again and repeats the call
once. A plugin must answer without waiting: a call has ten seconds.

| Method | Parameters besides the target | Result |
| --- | --- | --- |
| `targets/kinds` | only `locale` and `os` | `kinds`: `id`, `name`, optional `short_name` (for a list, where more is said beside it), `description`, `badge` (one or two letters), optional `unavailable` (why it cannot be used on this computer) and `through_field` (the setting with the ID of the target to run through) |
| `targets/form` | optional `changed` (field) and `action` (button) | `view` (a [declarative view](#declarative-ui-v1)), `stores`, `summary` (`title`, `variant`, `step`), `paths`, `probes` |
| `targets/check` | optional `asked` | `status`: `probes`, `ok` with `detail`, or `failed` with `message` and an optional `offer` (`action`, `label`) |
| `targets/place` | `paths`, optional `asked` | `status`: `probes`, `known` with `root`, `os`, `home` and `at`, each optional, or `failed` with `message` |
| `targets/command` | `run`, `program`, `args`, `directory`, `variables`, `paths`, optional `preview` and `asked` | `status`: `probes`, `launch` with `command`, `display`, `stop` and optional `cleanup` and `exits`, or `failed` with `message` |

Each call about a target carries `kind`, `settings` (texts by field),
`secrets` (the names of secret fields that have a value), `place`, `results` and
`locale`. `place` is where the commands of the plugin will run: `root` (the
project's directory there), `os` and `home`, each absent when Neruvik does not
know it. For another target it also has `name`, that of the target, and `at`, where
it is as the end of a phrase, such as "on another computer". A message of a failed call with code `-32002` is shown to the person.

`os` of `targets/kinds` is the system of this computer (`linux`, `macos` or
`windows`), for kinds that only some systems have. It can be absent. `asked` of
`targets/check` is true when the person asked for the check, and absent when the
editor checks by itself, such as when it first shows a target: a plugin then
starts and changes nothing, and can say what it did not check.

`asked` of `targets/command` is true when the command is for a run, a check or a button of the
person, and absent when it only helps to show something. That includes commands that
are run: the lists of a target that goes through this one are read with them, so
`preview` can be absent too. Without `asked` a plugin starts nothing and contacts no address that
the files of the project name, because the project can come from someone else. A form is
asked for by a person when it has an `action`.

```json
{"kind":"container","settings":{"container":"app"},"secrets":[],"place":{"root":"/home/ada/shop","os":"linux","home":"/home/ada"},"results":[],"locale":"en","run":"5f0c21","program":"php","args":["bin/phpunit"],"directory":{"project":"."},"variables":{"APP_ENV":"test"},"paths":[{"project":".","target":"/app"}]}
```

```json
{"status":"launch","command":{"program":"docker","args":["exec","-w","/app","-e","APP_ENV","app","php","bin/phpunit"],"variables":{"APP_ENV":{"text":"test"}}},"display":["docker","exec","-w","/app","-e","APP_ENV","app","php","bin/phpunit"],"stop":[]}
```

`directory` is `{"project": "src"}` relative to the project, `{"absolute": "/srv"}`
in the target, or `"any"` when another target's command does not depend on it. A
`command` has `program`, `args`, an optional absolute `directory`,
`variables`, whose values are `{"text": "…"}` or `{"secret": "field"}`, and an
optional `input`: a text that the program reads from its standard input, which
ends after it. Without one the input is empty. With `utf16: true` a stream that
starts with the mark of UTF-16LE, or has a line end of it, is read as such, which
some programs of Windows write; other streams are UTF-8 as always. This is for the
output of probes and stop commands: the live output of a run is not converted. The
program is found on the PATH of its place. `display` is the program and
arguments that the editor shows. It leaves out only the wrapper that makes
stopping possible.

A **probe** is a command whose result the plugin needs: `id`, `command`,
`timeout_ms` and `effect`. A reply with probes is not final. Neruvik runs them,
those without an effect side by side, and calls again with the `results`: `id`
and an `outcome` with the `status` `exited` (`code`, `stdout`, `stderr`),
`not_found`, `timed_out` or `failed` (`message`). A form with probes is shown at
once. When a probe of a form cannot be run because of itself, such as one with a
secret through another target, its outcome is `failed` with the reason. A reply may have 16 probes, a call eight rounds, a stream 256 KiB. A probe
has 30 seconds, and five minutes with an effect. For each target that it goes through it gets 15 more than its `timeout_ms`, because reaching that one is not its affair. An editor session keeps the
results of probes without an effect by target, ID and command until the person
checks again. A probe with `effect` changes something, such as starting a
service. Once it has run, the results of the other probes are dropped, and the
plugin may ask for them again. It is refused when a form is only opened, in a
check that the person did not ask for, and for the command that the editor shows, where `targets/command` has
`preview: true` so that the plugin can answer with what a run would start; it runs once after a button or
an offer, and in a run, where the plugin asks for it only when the settings
allow it.

`stores` says which fields are not kept in the project: `computer` values stay
in Neruvik's settings folder, and a `secret` in the credential store of the
system. A `secret` input is always kept there and need not be listed, and no
other input of a settings form can be. When only the project's file has a value for a `computer`
field, someone else can have written it: Neruvik shows it to the person as a proposal and leaves it out of
`settings` until it is accepted. No check, command or place is asked for before that. A plugin never gets a secret, only its name in `secrets`. It refers to
it as `{"secret": "field"}`, and Neruvik puts it into the environment of the
process on this computer. An older text control of a secret field is drawn as a
password field, and its initial value is ignored.

A target that runs **through** another one is not told which plugin that is. Its
command becomes the `program`, `args`, `directory` and `variables` of a
`targets/command` call to the other plugin, until the command is one for this
computer. Probes and `stop` commands go the same way, each with a `run` of its
own. The other plugin is asked a second time, with `preview`, with the `display` and
the directory of the first, so that what is shown has no wrapper of either. A command that needs a secret
cannot go through another target, and neither can one with `input`. At most eight targets can follow each other.

`targets/place` asks a target what it is for the one that runs through it, and the
answer becomes the `place` of that one. `root` is where `targets/command` of the same
target would start a program for the directory `{"project": "."}`: use the same code
for both. Leave it out when nothing maps the project. Neruvik does not guess it from the
pairs of paths, because the project's file, and with it a pair that a plugin
once found, can come from another computer; which pairs count is for the plugin to
decide. With `asked` the answer is for a run, or for something else that the
person asked for: probes may have an `effect`, such as starting the place. Without it
nothing is started, and the answer can be the best guess. The default of the SDK knows nothing, so
that a target which needs the directory says so. A plugin that has a list of things in its
place, such as a context, should empty it with `set` when the setting of
`through_field` changes.

The `paths` of a form are pairs of a directory of the project and the same directory in
the target. Neruvik translates paths with them, such as those in the output of a run, for
every kind of target alike. When a program has started in a target, Neruvik asks for its form once
more, without `changed` and `action`, and for its `place`: the pairs that the plugin finds then
and those that the person wrote count. A pair that a plugin found before and that was saved counts
only when nobody can look. So a plugin lists every pair that it
follows by itself, also one that comes only from its settings. No probe with an `effect` runs for this, and a
failure does not touch the run.

A target on the way that does not answer is the one at fault, not the one
behind it. Its refusal, or an entry of its `exits` that says that the client failed
(`stderr` or `client`), ends the check and the run with its name, and the form of the target behind it is
shown as described so far, without its probes. When something would have to be started first
and nobody asked for it, the target behind it is only not checked.

To stop a program, Neruvik runs the `stop` commands, those of the target
farthest from this computer first, each with eight seconds and four more for every target that it
goes through, and then ends the
local process tree. When the program of a farther target was ended and the local client
then ends by itself within two seconds, there is nothing left for the closer targets. All of them are known before the program starts, so a run
can be stopped without its plugin. `cleanup` has commands for when one of them
fails, for example because the program was just starting: they run after the
local client has ended, when it can start nothing more, and only those of the target whose
stop command failed. They succeed when nothing
of the program is left. When a stop command of a target without `cleanup` fails,
or a cleanup command, the output says that the program may still be running. Mark the process with `run`, end it with its
children, and ask it to end before you kill it.

`exits` explains exit codes that can come from the target and not from the
program: `[{"code": 127, "message": "…"}]`. The message is shown after the output
when the command ends with that code. An optional `stderr` is for a client that shares
the code with the programs that it runs: the entry counts only when the end of the
standard error (4 KiB) has that text. Then the client failed and not the program: the
message is the result of the run, and the agent is not asked to repair the project.
`client: true` says the same about a code that no program can end with, such as
the -1 of `wsl.exe`, whatever the standard error has.
The first entry that fits is used. For a target through another one, the
messages of the farthest target come first.

The project's file is not trusted. Refuse a value that starts with `-` where an
option could be read, and use `--` where the program supports it. Prefer the
name of a variable on a command line and its value in the environment of the
client, because others can read arguments. Only a plugin that needs a shell
quotes, in one function with tests.

The editor shows the saved value of a field. The initial value of its control
is used while there is none. It becomes the value of a target that was just
added, and of a field that is new after a change or an action. A reply replaces
what the person chose only with [`set`](#settings-form-fields).

When the way to a target is broken, for example because the target it runs
through was deleted, `targets/form` is called with an empty `place`, and its
probes are not run: answer with the settings, so that the person can repair them.

Every section of the form is a row, as described for
[fields](#settings-form-fields). The older `text`, `select` and `button`
controls are drawn as fields with the title of their section, and always ask for
the form when they change; `region`, `tabs` and `outputs` are refused. The kind
`showcase` of the example has every field.

Bundled run target plugins are listed in `TARGETS` in `src/native_plugins.rs`,
the only place in the IDE that names them. A person can turn them off for all
projects in the settings. A Marketplace release can declare the capability too.

### Docker

`neruvik-docker` (`crates/docker`, ID `neruvik.docker`, kind `docker`) answers
with `docker` commands only, so contexts, TLS and logins work as in a terminal. A
value that starts with `-` is refused, and every command has `--context` when one
is chosen.

- A **running container** gets `docker exec`. Docker cannot end such a program, so
  it has the variable `NERUVIK_RUN_<run>`. The stop command runs a script in the
  container as the same user. It finds the processes with that variable in `/proc`,
  their children and the sessions that they lead, sends TERM, and KILL after three
  seconds. It uses `sh`, `sleep` and `/proc`, and writes no file. A container without
  `sh` is refused before anything starts. What escapes is a process that cleared its
  environment, has its own session and lost its parent, or one that the user of the
  run may not signal.
- A **new container** gets `docker run --init` with the name `neruvik-<run>` and,
  unless it is turned off, `--rm`. It is ended with `docker stop`. A busy engine can
  make the container after its client is gone, and `docker stop` succeeds for one
  that has not started. So a stop first runs `docker top`, which fails then, and the
  cleanup waits and removes the container, then waits longer and removes it again,
  about ten seconds in all. A container that the engine makes still later stays,
  never started. The project is
  mounted with `--mount`, which fails when there is no such directory, where `-v`
  would make an empty one. Through another target it is the directory there. With an engine on
  another computer than the `docker` command, which its context tells, nothing is mounted.
  The entry point of the image stays in effect. For a target through this one, a container is made only
  for a run or a check that the person asked for, because its image could have to be downloaded.
- Values of variables stay in the environment of the client. The exceptions are
  variables that the client itself reads, such as `DOCKER_HOST`, `HOME`, `PATH` and
  those of proxies: they are arguments.
- `.` of the project is the directory of the target. Directories below it follow the
  pairs of paths, and without one the directory of the target.

### Docker Compose

`neruvik-docker-compose` (the second program of `crates/docker`, ID
`neruvik.docker-compose`, kind `compose`) answers with `docker compose` commands,
and with `docker` only to inspect containers, to stop a program in a running one
and to stop or remove a new one by its name. Context, variables, marking, stopping and the checks of the directory
and the user are those of the Docker plugin.

- Every command has `--context`, then `compose` with `-f` for each file and `-p`
  for the project name, and runs in the project's directory in its place. Relative
  files are resolved by Compose against that directory. There is no
  `--project-directory`, so the files, `.env` and the project name are the ones
  that `docker compose` finds in a terminal. Where the place has no known directory,
  only absolute files work.
- Files that `include`, `extends` or `-f` take from Git or a registry are read only by a
  run, a check that the person asked for and the button that starts the service. Every other command has
  `COMPOSE_EXPERIMENTAL_GIT_REMOTE=false` and `COMPOSE_EXPERIMENTAL_OCI_REMOTE=false` in its
  environment, which count more than an `.env` file. The form then says why it has no
  services, and finds no pairs of paths; the command of the editor is shown unchecked.
- Services are those of `config --services` with every profile.
- A **running service** gets `exec -T --index <n>`, with the lowest number of a
  running container, which `ps` and `docker inspect` tell. Containers of
  `compose run` do not count. Stop and cleanup use `docker exec` with the full ID of
  that container, so they work also when a Compose file is being edited.
- A service that is not running is started by a run with `up -d --no-recreate
  --wait`, when the target allows it, and by the offer of a failed check. An effect
  probe is never used by a check, a form that was only opened or the command of the
  editor. A version of Compose without `--wait` gets `up -d`.
- A **new container** gets `run --rm -T --name neruvik-<run>`. Compose starts the
  dependencies, which stay running. With `--no-recreate`, where `run --help` lists
  it, one that exists is left as it is; an older Compose may recreate one whose
  configuration changed. Ports of the service are not published. Stop and cleanup are those of a
  new container of the Docker plugin. Compose does not tell its own failures from
  those of the program: both end with code 1.
- Variables of the run that `config --variables` lists are read by the Compose
  files from the environment of the client, so they are arguments
  (`-e NAME=value`) and do not change how the files are read. A version of Compose
  without that command gets every variable by name.
- The pairs of paths come from the mounts of the running container, and from the
  volumes in `config` when there is none or for a new container.

### SSH

`neruvik-ssh` (`crates/ssh`, ID `neruvik.ssh`, kind `ssh`) answers with commands
of OpenSSH: `ssh`, and `ssh-keygen` to look into `known_hosts` and at a key that a
host refused. The person's own settings apply. Options on the command line come
first, so that no connection asks, accepts a host key by itself, forwards ports,
uses a shared connection (`ControlMaster`) or leaves one open.

- **Values.** A host, a port or a user that starts with `-` or has characters for a
  shell is refused, and `--` is before the host. An empty port or user is left out.
  `ssh -V` and `ssh -G` tell the version and what the settings make of the host,
  without a connection.
- **Hosts to choose from** come from `Host` lines without a pattern in
  `~/.ssh/config` and its `Include` files. The plugin reads only the names there, and
  an address for the list. What a chosen host stands for is the answer of `ssh -G`.
- **Remote command.** `ssh` joins arguments into one text for the login shell.
  `crates/ssh/src/quote.rs` is the only place that quotes, for POSIX shells, zsh and
  fish. The login shell only starts `env NERUVIK_RUN_<run>=1 sh -c <script>`. This
  `sh` stays as the parent of the program, so that a signal gives the exit code
  128 + n; `ssh` alone would end with 255, as for a lost connection.
- **Variables** go over the connection as `input`: quoted `export` lines, up to a
  line that names the run. The `sh` reads exactly these, and the program then finds
  its input at the end, as in every run. `SendEnv` is not used, because servers
  rarely accept it. The program with its arguments and the directory can be read
  in the lists of processes on both computers, and values of variables cannot. The exception
  are names that are not identifiers and those that a shell keeps for itself, such
  as `PATH`, `UID` and `IFS`: they are arguments of `env` until it has started the
  program.
- **Password.** The plugin's own program is `SSH_ASKPASS`, with
  `SSH_ASKPASS_REQUIRE=force`, for every command, also without a password: the
  `ssh` for a `ProxyJump` would otherwise ask on a terminal. It gives the password
  only to a question for the user and the host of the target, refuses everything
  else, and is asked at most once for each of the two methods with a password. The
  password is in the environment of the local `ssh` only. When the settings would
  send it to the host (`SendEnv *`), the target is refused.
- **Host key.** `StrictHostKeyChecking=yes` for everything. The fingerprint is read
  from `LogLevel=DEBUG1`. For an unknown key the failed check offers to trust it; the
  ID of the action carries the fingerprint that was shown. Then `ssh` runs once with
  `StrictHostKeyChecking=ask` and without a login, the helper repeats the
  fingerprint, and `ssh` itself compares it and writes `known_hosts`. A changed or
  revoked key has no offer, nor has an unknown key of a host on the way.
- **Stopping** uses a connection of its own and the script of the Docker plugin
  (`crates/posix-target`), which needs `/proc`: other hosts than Linux are refused.
- **Lost connection.** The server is asked every ten seconds and given up after
  three times without an answer. `exits` explains the code 255 only with a message
  of `ssh` for this host, because programs use the code too.

### WSL

`neruvik-wsl` (`crates/wsl`, ID `neruvik.wsl`, kind `wsl`) answers with commands
of `wsl.exe`. The kind is unavailable on other systems than Windows. Every
command has `WSL_UTF8=1`, which newer versions of `wsl.exe` follow, and
`utf16: true` for those that write UTF-16LE.

- **Distributions** come from `--list --quiet`, the running ones from `--list
  --running --quiet`, and the default one from the `*` of `--list --verbose`: its
  other texts are translated. None of these starts a distribution. Those of
  Docker Desktop are not offered, but can be set by hand. Names are compared
  without their case.
- **Starting.** A form and a check of the editor never start a stopped
  distribution. A check that the person asked for and a run do, with a probe with
  `effect`.
- **Errors** are told apart by the codes `WSL_E_DISTRO_NOT_FOUND` and
  `WSL_E_USER_NOT_FOUND` of `wsl.exe` and by the exit code of the script that
  looks for the directory and `/proc`.
- **Command.** `wsl.exe --distribution NAME [--user USER] --exec env
  NERUVIK_RUN_<run>=1 sh -c <script>`. The script is fixed; the directory, the
  variables, the program and its arguments are its `input`, quoted by
  `crates/posix-target/src/quote.rs`, so that neither the command line of Windows
  nor `WSLENV` matters and values are in no list of processes of Windows. The
  editor shows a short form, `sh -lc "cd … && …"`.
- **Login shell.** The user's shell from `getent` runs as an interactive login
  shell (`-l -i`), or as a login shell (`-l`) when the first does not get to the
  command, and writes its environment to a temporary file of the user. Its own
  output is dropped and its input is empty. The script then takes that
  environment and starts the program.
- **Directory.** A directory of the project on a drive is translated with
  `wslpath` when the run starts, so another automount root works. One in
  `\\wsl.localhost\NAME` or `\\wsl$\NAME` is the path inside, only for that
  distribution; other network paths are refused. A pair of paths that the person
  wrote counts first; the pairs that the plugin proposes are only shown, because
  the project can come from another computer. A target through this one gets the same
  directory; only a run or a check that the person asked for starts a distribution for it.
- **Stopping** uses another `wsl.exe` with the script of `crates/posix-target`,
  as the same user.

`crates/wsl/src/distributions.rs` and `paths.rs` know nothing of run targets and
are meant for other work in a distribution too.

## Debuggers v1

A plugin with the capability `neruvik.debuggers.v1` says which files it debugs
and how. The wire types are in `crates/plugin-api/src/debuggers.rs`, and
`neruvik_plugin_sdk::debuggers` has the trait `Provider` and `serve`.

As with [run targets](#run-targets-v1) a plugin never starts a program, and every
call is stateless and has ten seconds. It answers with the command of an adapter
that speaks the [Debug Adapter Protocol](https://microsoft.github.io/debug-adapter-protocol/).
Neruvik runs it, talks to it, and ends it. The panel, the breakpoints and the
variables are the same for all languages.

| Method | Parameters | Result |
| --- | --- | --- |
| `debuggers/list` | `locale`, `os` | `debuggers`: `id`, `name`, `files` (the endings of the files, in small letters and without a dot) or `projects`, and optional `hits`, `counted`, `exceptions`, `variable`, `evaluate`, `listens` and `setup` |
| `debuggers/start` | `debugger` (the ID), `file` and `root` (absolute paths of the open file and the project), `os`, optional `listen` with `key`, `scratch`, optional `adapter`, `results`, `locale` | `status`: `probes`, `launch` with `adapter`, `arguments` and optional `dialect`, or `failed` with `message` |
| `debuggers/setup` | `debugger` (the ID), optional `root`, `os`, `target`, `asked`, `port`, `key` and `adapter`, `results`, `locale` | `status`: `probes`, or `report` with `checks` and optional `missing`, `change` and `steps` |

`projects` has names of files, such as `Cargo.toml`, for a debugger that starts a
whole project: one that has such a file at its top. It is asked when no debugger is
for the open file. `file` is then only a hint, and is empty when none is open.

`hits` has the ways besides `>= 3` in which the adapter reads the `hitCondition`
of a breakpoint: `exactly` for `== 3` and `every` for `% 3`. When a breakpoint has a
condition too, only the hits at which it is true may count.

An adapter that would stop for either of the two has `counted`, a pattern for one
condition in the language. `${condition}` stands for that of the person, `${test}`
for what has to be true of the number of hits (`== 3`, `>= 3` or `% 3 == 0`), and
`${place}` for a text in double quotes that only this breakpoint has.

`exceptions` lets a person choose where the program stops: at all exceptions, at
those that nobody catches, or at those of a class. Its `example` is the name of a
class, such as `ValueError`. Neruvik turns on the filters `all`, `raised` and
`uncaught` of the adapter for it, and names classes in `filterOptions`. With a label
in `errors` the person can also turn on its filter `errors`, such as for warnings.

`variable` is one as the language writes it, such as `$total`, for examples.
`evaluate` is what the field for an expression says while it is empty.

`listens` is for programs that somebody else starts, such as those of a web server:

| Field | Meaning |
| --- | --- |
| `projects` | Names of files at the top of the projects that can have such programs, besides those where a file of the debugger is open |
| `port` | Where the debugger waits. `debug_port` of the project replaces it. In the texts `${port}` stands for it, and `${key}` for the key of the project. |
| `waiting`, `about` | What the panel says while nobody has connected |
| `settings` | Lines with a `name` and a `value` that a program needs to connect, which the person can copy |
| `note` | Where these lines belong |

`${port}` in these texts stands for the port. `debuggers/start` then has the port in
`listen`. The adapter sends `process` with the `name` of each program that connects,
and `continued` when a stopped one has gone.

`adapter` is a command, as in run targets, and without secrets. It starts in the
project unless it has a `directory`. It speaks by its standard input and output.
With `${port}` in an argument it listens on that port of `127.0.0.1` instead, and
Neruvik picks a free one. `arguments` are those of the request `launch`, or of
`attach` when they have `"request": "attach"`.

`dialect` says where an adapter is not like most of them, since the protocol leaves
some things open:

| Field | Meaning |
| --- | --- |
| `count` | How it reads `hitCondition`: `signed`, the default, for `>= 3`. `from` for only `3`, when it stops at the third hit and after it. `passed` for only a number when it passes so many hits, so that Neruvik sends `2` for the third. |
| `commands` | It takes what is evaluated in the context `repl` for a command of its own. Expressions of the person then have the context `watch`. |
| `starts_at_once` | It starts the program as soon as it gets `launch`, and not after `configurationDone`. Neruvik then sends `launch` last. |

**An adapter of its own.** The program of a plugin can be the adapter too: `launch`
names it with an argument, and Neruvik starts it a second time, where it speaks the
Debug Adapter Protocol by its standard input and output.
`neruvik_plugin_sdk::debuggers::adapter` reads and writes the messages. When its input
ends, it ends the program and itself. It has half a second for that. Neruvik knows
some things that the protocol does not have:

- `supportsPauseRequest: false` in the capabilities: the button to pause is off.
- `supportsPathsRequest: true`: when it listens, it gets the request `paths` once, after
  `attach`, with `targets`: for each run target of the project its pairs `project` and
  `target`, as in [run targets](#run-targets-v1). It can come late, since other plugins
  are asked for them.
- The event `sharing` with `windows`: the names of the projects whose sessions wait at the
  same port. With more than one the panel names them.
- The event `stranger` with `path`: a program has connected that is of no open project,
  and goes on without a debugger. The panel says so above what it shows.
- `code` of a variable: its value as the language writes it, for the field where a
  person changes it. An empty text says that there is no short way to write it.
- `"body": {"whole": true}` of a refused `launch`: the `message` is for the person as
  it is.
- `locale` of `initialize` is the language of the editor.

`scratch` is an empty directory for what the adapter builds. Neruvik removes it
after the session, so nothing is left in the project. `adapter` is the command that
`debug_adapters` of the project has for the debugger, or `debug_adapter` for all of them, for a plugin that lets a person replace its own.

**Probes** work as in run targets: `id`, `command`, `timeout_ms` and `effect`.
Neruvik runs them side by side and calls again with the `results`, up to eight
times. Starting a debugger is always asked for by the person, so a probe with
`effect` can build the program. It has an hour, the others have 30 seconds.
The output of a command is cut at 256 KiB. With `tail` its end is kept, and not its
beginning.

```json
{"debugger":"delve","file":"/home/ada/shop/main.go","root":"/home/ada/shop","os":"linux","scratch":"/tmp/neruvik-debug-x1","results":[{"id":"dlv","outcome":{"status":"exited","code":0,"stdout":"Delve Debugger","stderr":""}}],"locale":"en"}
```

```json
{"status":"launch","adapter":{"program":"dlv","args":["dap","--listen=127.0.0.1:${port}"]},"arguments":{"request":"launch","mode":"debug","program":"/home/ada/shop","output":"/tmp/neruvik-debug-x1/program"}}
```

The plugins are asked for their list when a person opens the debugger, and not
before. For a file the adapter of the project's `debuggers` setting comes first,
then the first plugin that has its ending, and then the first one for the project. Bundled
plugins are listed in `DEBUGGERS` in `src/native_plugins.rs`.

### The page in the settings

A debugger with `setup` has a page in the settings of the project. `name` is what is
checked, such as `Xdebug`. With `targets: true` a person can check it in a run target
too. `fields` are settings that Neruvik keeps in the project and uses itself, each with a
`kind` and optional `hint` and `example`: `port`, `key` and `address` for a debugger that
listens, and `adapter` for the command of another adapter.

`debuggers/setup` says whether all is there. Its probes run where the person looks: on
this computer, or in `target`, which has the `name`, the `plugin`, the `kind` and the
`settings` of a run target without its secrets. `root` and `os` are those of that place.
None of the probes may have an `effect`. Without `asked` the page was only opened: then
no probe may run a program that the project brings, such as an interpreter in `.venv`. A
report without `checks` says that the person has to ask.

| Field of the report | Meaning |
| --- | --- |
| `checks` | What was looked at: `name`, `value`, `level` (`right`, `limited` for what works with a limit, or `wrong`) and a `note` that says what it should be |
| `missing` | What is not there at all, in two words. Without it Neruvik counts what is wrong. |
| `change` | A file that sets it right: `title` (a question), `about`, `file`, its whole `text`, `notices` with `title` and `text`, and the commands `write` and `restart` |
| `steps` | What the person has to do: `title`, `about`, `steps` and `note`. A step has a `text`, and lines to copy in `code` or one line for the terminal of this computer in `command`. |

Neruvik shows the whole `change` and runs `write` only after a yes, and then `restart`
when the person wants that too. Both run where the probes ran. Without `write` the person
can only copy the text. After a change it asks again.

### Go

`neruvik-debug-go` (`crates/debug-go`, ID `neruvik.debug-go`) starts Delve. It asks
for `dlv version`, and when that is not in the path, for `go env GOBIN GOPATH` and
`dlv` in the directories there. It debugs the package of the file, or its tests
for a `_test.go` file.

### PHP

`neruvik-debug-php` (`crates/debug-php`, ID `neruvik.debug-php`) asks PHP for the
version of Xdebug, and loads Xdebug when it is only installed. Xdebug speaks DBGp, so
the program of the plugin is the adapter as well: with the argument `adapter` it starts
PHP or listens, and translates. `src/adapter/places.rs` finds the files of a program
in a container by the paths of the run targets, or by the end of its path.
`src/setup.rs` has its page in the settings. It asks PHP itself for everything, as a
container does not have to have much else.

### Python

`neruvik-debug-python` (`crates/debug-python`, ID `neruvik.debug-python`) starts
debugpy. It asks the interpreters of `.venv` and `venv` in the project, `python3`
and `python` whether they have it. The first one that is there runs the program.
debugpy can be in another one, so it does not have to be in every environment.

### Rust

`neruvik-debug-rust` (`crates/debug-rust`, ID `neruvik.debug-rust`) starts projects
with a `Cargo.toml`. It looks for `lldb-dap`, `lldb-vscode` and `gdb` from version 14
on, runs `cargo build`, and debugs the program whose main file is open, or else the
last one of the build.

## Rust SDK

Use `neruvik_plugin_sdk::runtime::serve` to implement the initialize, cancel,
shutdown, and exit lifecycle. A plugin implements `Plugin::request` for its
own methods and may reply from a background thread. Only write protocol replies
to stdout. Use `Panel` for declarative UI snapshots. Route the public `ui`
methods to `Views::mount_request`, `Views::event_request`, and
`Views::unmount_request` to validate requests and write their protocol replies.
The [Counter example](../crates/plugin-sdk/examples/counter.rs) shows a
third-party panel changing its view after an action and retaining a draft
across replacements, and [settings.rs](../crates/plugin-sdk/examples/settings.rs)
a panel with a settings form. See the [English](../site/plugins/index.html)
and [Polish](../site/pl/plugins/index.html) guides for examples and the Cargo template.

## Optional integrations

The HTTP Client distribution contains `neruvik-http-client` and the separate
script worker. The HTTP transport uses `http/open` for the status and headers,
`http/read` for bounded body chunks, and `http/close` to cancel and release a
response. Ordinary body reads coalesce incoming packets. SSE reads return bytes
as they arrive. A slow stream has its own task and the worker continues to
accept other requests. The same worker provides the WebSocket handshake and
frame I/O through `http/websocket/*`. The IDE keeps history, the cookie jar,
OAuth callbacks, the keyring, and the script trust decision.

SQLite, PostgreSQL, and MySQL have separately registered executables
`neruvik-sqlite`, `neruvik-postgres`, and `neruvik-mysql`. One process for each
active engine owns its connections. `database/connect` creates a source
session. `database/query` and `database/more` read a single result incrementally.
`database/stop` closes the result and `database/cancel` interrupts its named
operation. `database/close` releases the connection. SQL statements and
transactions use the same connection until it is closed or retired. If a
worker loses a reply, the host surfaces the outcome as unknown and does not
resend SQL. Saved sources and keyring lookups are in the IDE. A signed native
catalog can install each engine by its own ID and manifest capability
`neruvik.database.v1`.

`neruvik-framework` handles `framework/discover` for Symfony and Vercube and
provides their task definitions. The IDE honors the switches of the settings and
continues to launch chosen tasks through its existing task runner.

`neruvik-watch` watches the files of the open project. It is part of the editor:
the settings show its state and can restart it, but it cannot be turned off.
`watch/start` takes the number of the watch, the project root and what to skip:
directory names such as `.git` and `.neruvik`, and the files, directories and
patterns the user excluded. It replaces the watch before it. `watch/next` takes that number and
stays open until something changes, so the protocol needs no notifications from
the worker. The reply lists paths relative to the root with what is there now
(`file`, `directory` or `gone`), and pairs of old and new paths where the system
tells both. `rescan` says that some changes are not listed, `limited` that the
system refused to watch every directory, and `ended` that another watch took
over. The worker waits for 100 ms without changes before it replies, and for one
second at most. It reads names and types of entries and never the contents of
files. The IDE compares open tabs with the disk itself. After a crash it starts
the worker again up to three times per project and reads everything once more.

`neruvik-debugger` runs the adapters that the plugins of [debuggers](#debuggers-v1) name,
and the programs in them. It is part of the editor too, and starts with the first
session. The worker speaks the Debug Adapter Protocol, and keeps the call stack, the
variables, the watched expressions and the output. The editor asks the plugins of
languages, keeps the breakpoints, and draws.

| Method | Parameters | Result |
| --- | --- | --- |
| `debugger/start` | `session` (a number of the editor), `root`, `adapter` (`command`, all `variables`, `directory`), `launch`, `dialect`, optional `counted`, `listens`, `program`, `breakpoints`, `exceptions`, `watches`, `locale` | `adapter`, the process that it started |
| `debugger/next` | the number of the session | An update with what has changed, once something has |
| `debugger/act` | `session`, `number`, `action` | nothing |
| `debugger/end` | the number of the session | nothing, once the adapter is gone |

- There is one session, and a new one ends the one before. An update with `ended`
  says so to whoever still waits for it.
- The editor clears the values itself when a person steps or chooses a frame. It counts
  its actions, and an update has the number of the last one. So it can skip what was on its
  way, and the worker sends the whole state after such an action.
- An adapter is in a process group of its own on Unix. At the end it gets half a second
  without an input, then its group is ended.
- When the worker crashes, an adapter notices that its input is closed. The editor ends
  the group of one that does not, says what happened, and keeps the output and
  the breakpoints. The next start gets a new worker. It does not start by itself, as the
  program is gone.
