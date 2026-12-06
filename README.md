# botconf

Runtime-editable, typed settings for bots and other long-running programs.

A program describes its configuration once, as a typed struct. botconf builds
the effective configuration by layering, from the lowest to the highest
priority:

1. **the config file** (e.g. TOML),
2. **the environment** (e.g. `MYBOT_TELEGRAM__TOKEN`),
3. **stored overrides**: the keys declared as runtime settings, changed while
   the program runs and kept in a database.

Every change is deserialized and validated exactly like the file, then
atomically replaces the snapshot readers see, so it applies immediately.
Invalid changes are rejected with the reason. Each runtime setting declares
a *kind* (text, number, one of some choices, a list of users, a form, a
map, ...), so front ends can offer a fitting editor: a chat settings panel
with buttons, a command line, or a remote client.

## Layout

```
rust/      the Rust crates
  botconf/            the core: schema, layering, store, storage, commands, the
                      description of the whole config file
  botconf-derive/     #[derive(Describe)]: a config type's description from its
                      doc comments and serde attributes
  botconf-tui/        an offline setup screen for the config file and its env file
  botconf-panel/      the settings panel engine: screens, buttons, answers
  botconf-proto/      the generated botconf.v1 messages and stubs, for clients that
                      only call the service
  botconf-grpc/       the botconf.v1.Settings gRPC service (tonic)
  botconf-telegram/   a Telegram (teloxide) front end for the panel
proto/     the wire contract (botconf.v1.Settings), shared by Rust and Go
go/        the Go module: a client for remote settings, panel renderers, the
           config file's description (describe) and the setup screen (tui)
plans/     implementation plans (see plans/README.md)
```

## Status

The Rust crates live in `rust/`. They moved here from
[assistant_bot_rs](https://github.com/akshettrj/assistant_bot_rs) with their
history ([plan 001](plans/001-extract-crates.md)); their earlier life inside
that bot's `src/settings/` stays in its repository. The panel engine
(`botconf-panel`) landed in plan 004 and the gRPC service (`botconf-grpc`) in
plan 005, the Go client (`go/settings`) in plan 006, and the Go panel
renderers (`go/render/telegram`, `go/render/discord`) in plan 007. Plan 010 made
`reload()` re-read the config file, and plan 011 added drafts to the panel.
Plan 015 described the whole config file from its type (`botconf-derive`,
`go/describe`), with generated examples and offline setup screens
(`botconf-tui`, `go/tui`).
[`plans/README.md`](plans/README.md) has the order and the status of each.

Develop inside the Nix dev shell (`nix develop`, or `direnv allow`), which
provides the toolchain, a nightly rustfmt (`rustfmt.toml` uses unstable
options), taplo, protoc (`botconf-grpc` compiles `proto/`), and Go with the
protoc plugins for the Go module.
`nix flake check` runs clippy, the tests and the format checks, as CI does.

## Using it

Until the API settles, botconf is used as a git dependency pinned to a tag,
not from crates.io or a Go proxy release:

```toml
# Cargo.toml
# The core. Features: `sea-orm` (keep the overrides in a SQL table with
# SeaORM), `cli` (a clap subcommand to view and change the settings),
# `derive` (`#[derive(Describe)]`, see "Describing the config file") and
# `export` (back up and restore the settings, see "Backups").
botconf = { git = "https://github.com/propheci/botconf", tag = "v0.20.0", features = ["cli", "derive", "sea-orm"] }
# An offline setup screen (ratatui) over the config file's description.
botconf-tui = { git = "https://github.com/propheci/botconf", tag = "v0.20.0" }
# The settings panel engine, for writing a front end. Feature: `sea-orm`
# (keep the handles of long buttons in a SQL table).
botconf-panel = { git = "https://github.com/propheci/botconf", tag = "v0.20.0" }
# A Telegram settings panel (teloxide) over a botconf store, drawn by the
# engine. Feature: `sea-orm` (as above).
botconf-telegram = { git = "https://github.com/propheci/botconf", tag = "v0.20.0", features = ["sea-orm"] }
# The gRPC service (tonic 0.12) serving a store and its panel to remote
# clients. Building it needs `protoc` on the PATH.
botconf-grpc = { git = "https://github.com/propheci/botconf", tag = "v0.20.0" }
# Only the messages and the client and server stubs (prost, tonic 0.12), for a
# client that calls a settings service without the engine or the panel. Building
# it needs `protoc` on the PATH.
botconf-proto = { git = "https://github.com/propheci/botconf", tag = "v0.20.0" }
```

Minimum Rust: 1.95 for `botconf`, `botconf-derive`, `botconf-tui`,
`botconf-panel`, `botconf-proto` and `botconf-grpc`, 1.96 for
`botconf-telegram` (its teloxide pulls in takecell 0.1.2, which declares
1.96). The dependency requirements are floors, and botconf turns on only the
features it uses, so a host keeps its own lock file;
for example, enable serde_json's `preserve_order` in the host if you want JSON
objects to keep their written order.

```sh
# Go: the settings client (see "Go" below)
go get github.com/propheci/botconf/go@go/v0.16.0
```

### Reloading

`SettingsStore::load` takes the base (the layers below the stored overrides)
as a `BaseSource`:

```rust
// Re-read on every reload: edits to the config file apply on `reload()`.
let store = SettingsStore::load(schema, move || AppConfig::figment(&path), storage).await?;

// A fixed base: figment read the file when it was merged, so `reload()`
// re-reads only the stored overrides.
let store = SettingsStore::load(schema, figment, storage).await?;
```

`reload()` rebuilds the base from a closure source, then re-reads the stored
overrides. A file that became invalid, or a source that fails, is refused
with the reason, and the current settings stay. Sections registered at
runtime keep their own base. Keys the host reads only at startup (a bot token,
a database URL, a listen address) change in the snapshot on reload but still
need a restart to take effect; document them in the host.

### Reference kinds

Settings that name things outside the configuration (users, chats,
accounts) use `Kind::Ref { domain, many }`. The **domain** says what the ids
refer to, so that each front end knows how to pick them and how to name
them; botconf itself never interprets the ids, and stores whatever JSON the
host's config type reads.

- `botconf-telegram` knows two domains, `botconf_telegram::domains::USER`
  (`telegram.user`) and `CHAT` (`telegram.chat`). Their ids are numbers,
  picked with Telegram's user and chat pickers or typed (`@username` for
  users, through `Names::resolve`).
- Ids of any other domain (for example a host's `wuphf.chat`) are typed: the
  panel asks the host's `Names::resolve(domain, text)` first, then reads the
  text as JSON or as a string (`"42"`, quoted, stays a string). The panel
  names them through `Names::name(bot, domain, id)` and shows the id when
  there is no name.

```rust
RuntimeSetting::new("admins", "Who's in charge")
    .kind(Kind::reference(botconf_telegram::domains::USER, true))
```

Who made a change is recorded as a string (`StoredOverride.by`), since not
every platform's user ids are numbers. The SeaORM table's `updated_by`
column is `text`. Tables made before `v0.2.0` declare it `bigint`: on SQLite
they keep loading (botconf casts the column to text), and a migration to
`text` is still worth doing; on Postgres they need one
(`ALTER TABLE settings ALTER COLUMN updated_by TYPE text USING updated_by::text`).

### Declaring settings

Descriptors (`Kind`, `Form`, `Field`, `Choices`, `FixedChoice`,
`RuntimeSetting`) hold `Shared` data: a `'static` reference for settings
declared in the code, or an `Arc` for settings described at runtime (see
below). Compiled-in settings stay `const`, through `const fn` constructors:

```rust
const LEVELS: &[FixedChoice] = &[FixedChoice::new("info", "info"), FixedChoice::new("debug", "debug")];
const FIELDS: &[Field] = &[
    Field::new("brightness", "Brightness", Kind::number(1, 100, "%", &[25, 50, 100], true)),
    Field::new("white", "White", Kind::one_of(Choices::fixed(LEVELS), true, true)).group("look"),
];
// A nested reference to a descriptor is not promoted to `'static` (descriptors
// have drop glue), so a form or a kind used by a map gets its own `const`.
const PRESET_FORM: &Form = &Form::new(FIELDS, r#"{"brightness": 100}"#);
const PRESET: &Kind = &Kind::form(PRESET_FORM);

const SETTINGS: &[RuntimeSetting] = &[
    RuntimeSetting::new("level", "How much to log")
        .titled("Logging")
        .kind(Kind::one_of(Choices::fixed(LEVELS), true, false)),
    RuntimeSetting::per_entry("presets", "Named looks", PRESET),
];
```

Settings described at runtime are built with `RuntimeSetting::owned` or by
setting the fields (`Kind::Ref { domain: id.into(), many }`, ...); the
builders (`titled`, `kind`, ...) are meant for `const` declarations.

A form whose value is only valid once several fields are set declares them
with `required()`, and a field that only applies to one kind of value with
`when(key, value)`. The panel then offers a new entry (or a change that
leaves the value incomplete) as a draft, asking for the missing fields before
it saves; the store still decides what is valid.

```rust
const KINDS: &[FixedChoice] = &[FixedChoice::new("a", "A"), FixedChoice::new("b", "B")];
const ROUTE_FIELDS: &[Field] = &[
    Field::new("kind", "Kind", Kind::one_of(Choices::fixed(KINDS), false, false)).required(),
    // Shown, and asked for, only while `kind` is "a"; dropped when it changes.
    Field::new("x", "X", Kind::text(true)).required().when("kind", "a"),
    Field::new("y", "Y", Kind::text(true)).required().when("kind", "b"),
];
```

`SettingsStore::check(key, value)` validates a change exactly as `set` would,
without storing or publishing anything.

### Sections registered at runtime

A host whose settings are partly declared by someone else while it runs (a
bridge whose connectors each bring their own settings, say) lists the key
prefixes where that happens in `Schema::dynamic_namespaces`, e.g.
`connectors`, and registers each part as a `DynamicSection` when it
arrives:

```rust
store.register_section(DynamicSection {
    id: "connector:telegram-1".into(),
    path: "connectors.telegram-1".into(),
    title: "Telegram".into(),
    description: "The Telegram connector".into(),
    settings: vec![RuntimeSetting::owned("rendering.max_length", "Longest message", Kind::number(1, 4096, "", &[], false))],
    validator: Arc::new(json_schema_validator), // any `Validator`
    base: connector_values,                      // the connector's own config
    base_source: "connector telegram-1".into(),
}).await?;
```

- **Validation.** The section is checked by its `Validator`
  (`fn validate(&self, &Value) -> Result<Value, String>`, closures included)
  instead of a Rust type: for example a JSON Schema the section's owner sent.
  botconf ships no JSON Schema implementation; plug one in.
- **Base values.** The section's values below the overrides come with it
  (`base`, shown as `base_source`), not from the host's config file, and its
  keys never reach the host's configuration type.
- **Waiting overrides.** A stored override below a dynamic namespace whose
  section is not registered (the connector is offline at startup, or was
  removed) waits for it instead of being ignored: `Snapshot::parked()`, and
  listed as "Waiting for their section". When the section registers, the
  waiting overrides apply one at a time; an invalid one is ignored with the
  reason, as at load. `unset` clears waiting overrides too.
- **Positions.** The catalog only grows. Registering a section again with
  unchanged settings keeps their positions; changed or removed settings
  leave tombstones, so a front end holding an old position finds nothing
  rather than another setting.
- `remove_section(id)` drops the section; its stored overrides wait for it to
  come back.
- `dynamic_sections()` lists them, e.g. for a settings panel.

### Writing a front end

`botconf-panel` computes the settings panel once, as platform-neutral
screens: a home screen, one per section (registered ones included), and one
per setting with an editor fitting its kind. A front end only draws them and
reports what the user did:

1. Build a `Panel` over the store, and register what the front end knows
   about reference domains with `Panel::domain` (how ids are typed, counted
   and asked for, and whether it has a picker for them).
2. For each user, build a `Viewer`: who is acting (recorded as the author of
   changes), the front end's `Limits` (the longest button token, the longest
   message, how many rows and buttons per row fit), its `Names` for
   references, and whether its pickers work in this conversation.
3. Draw `Panel::render`'s `Screen`: its `Text` is a list of styled spans
   (plain, bold, italic, code, code block) for the front end to turn into
   its own markup; its rows are buttons, each with a label and a token.
4. Send a pressed button's token back to `Panel::press` unread, and act on the
   `Reaction`: redraw the panel with `screen`, post `post` as a new message,
   show `notice`, delete the panel when `closed`, or put the `Ask` to the
   user.
5. Keep the `Ask`'s `Question` until the user answers, then pass the answer to
   `Panel::answer` as an `Input` (typed text, ids picked with a picker, or a
   cancel). The engine keeps no conversation state; `Question::encode` gives a
   compact form for front ends that keep it as text. Show `Ask::back` (‹ Back
   to the page the question was asked from) wherever the question can carry
   a button. Pressing it, or any other button of the panel that asked, means
   the user moved on: forget the question, so their next message is not taken
   for an answer.
6. On `PanelError::Stale`, show the notice and redraw the panel with the
   screen it carries; on `PanelError::Rejected`, show the reason and keep the
   panel.

`Panel::command_text` handles the text form of the command (`list`, `get`,
`set`, ...). Screens longer than `Limits::max_rows` are cut into parts with
◀ / ▶ buttons. `botconf-telegram` is the reference front end.

Drafts (see "Declaring settings") need nothing from a front end: a draft's
buttons are ordinary tokens (long ones become handles), and a question asked
on a draft carries it inside its `Question`, which stays opaque.

Section actions let a page do something besides changing settings: a host
lists, per section id, what it can do now with `Panel::section_actions`
(each a `SectionAction { id, title }`, shown as a button after the section's
settings), and runs a press with `Panel::on_action`, an async handler given
the section, the action and the viewer's actor. Its text becomes the press's
notice (`❌ <text>` for an error) and the section is redrawn; a press on an
action the section no longer offers is stale. A front end needs nothing new.

Previews show what a change would do before it is stored. Register an
async handler with `Panel::preview`. It is given a `PreviewCall { key,
value, actor }` for each value the panel is about to set on the stored
settings: typed, picked, cleared, or a saved draft. For a field of a form,
the key and value are the form's. The handler is asked only when the store
would take the value. It returns the text to show, or `None` to store the
value at once. The panel then shows the setting's title and that text, with
💾 Save, which stores the value without asking again, and ✖️ Cancel. To
work out what would change, a handler can call
`SettingsStore::candidate(key, value)`. It returns the settings exactly as
`set` would make them current, and stores nothing. A host CLI can show the
same preview by reading a `set` value with `botconf::parse_value`. A front
end needs nothing new.

Data pages are screens the host defines from its own data (a database, a
health report), next to the settings. Register a `DataSource` with
`Panel::data(entry_title, source)`: the home screen gains an `entry_title ›`
button opening the root route `""`. The host names its pages by routes,
opaque strings such as `conv/7/messages?p=2` (long ones become handles, like
any button). `DataSource::page` returns a `DataPage`: a title and body, items
(a button each, opening its route), actions, `Paging { prev, next }` (‹ Prev
/ Next ›) and where ‹ Back leads. An action's `DataActionKind` says what a
press does:

- `Go(route)` opens a page; `Run` runs at once;
- `Confirm { prompt }` asks ✅ Yes / ✖️ No first, and runs only on Yes;
- `Ask { prompt, input }` asks for text or a whole number, through the usual
  `Ask` / `Panel::answer` path (the question stays opaque);
- `Choose { prompt, options }` offers a button per option.

`DataSource::act` runs it and returns `ActOutcome::Show { route, notice }`
or `ActOutcome::Message(text)` (shown with ‹ Back); an error is a `❌` notice
over the page. A press reads the page again first, so an action the page no
longer offers (or a choice it no longer has) does not run.

`Viewer::context` says where the panel was opened (`Context { chat, thread
}`, for Telegram the chat or topic of the command). `Panel::open`, which the
command uses, asks `DataSource::open` for the page about that chat and opens
there instead of the home screen. Over gRPC, a `RenderRequest` without a
page opens the panel the same way, and `RenderRequest.context` /
`ActRequest.context` carry it (Go: `settings.Opened()`, `View.Context`).

The host can add its own subcommands to the panel command. When the first
word is none of the panel's own (`list`, `set`, `help`, …),
`DataSource::command(viewer, args)` gets everything after the command and
answers `CommandAnswer::Open(route)` (the panel is posted open on that page),
`CommandAnswer::Message(text)`, or `None` to leave it to the panel, which
replies with its usage. `/settings update` could open an `update` page, for
example. A front end can also map a command of its own to these args, like
`/update` to `update`. Neither the protocol nor the Go side changes: the
args already travel as they are.

### Tokens

A button's token is the stateless encoding of its action (e.g. `o:h`,
`t:0:1`) when that fits the front end's `Limits::token_bytes`, and otherwise a
handle: `~` and 10 characters, kept in a `TokenStore` with the action it
stands for. Actions name the exact values they act on (a picked choice from
a computed list, a list item to remove), never a position in a list that may
have changed, so a press can't act on the wrong value; if the value is gone,
the press is `Stale` and the panel redraws.

The same action always gets the same handle, so redrawing a screen renews it
rather than adding one. Handles expire after 30 days without being drawn
(`Panel::token_ttl`), and expired ones are purged at most hourly while new
ones are stored (or with `Panel::purge_tokens`). An expired or unknown
handle redraws the home screen with "This panel is out of date".

`Panel::new` keeps handles in memory, so they stop working when the program
restarts. A host whose ids are long (most buttons then need handles) should
keep them in its database: with the `sea-orm` feature, create the table in a
migration with `create_tokens_table(DEFAULT_TOKENS_TABLE)` (`key`, `action`,
`expires_at` in milliseconds) and pass `SeaOrmTokenStore` to
`Panel::token_store`, or implement `TokenStore` over the host's own storage.

### Describing the config file

Each option is described once, on the config type: its doc comment is its
description, and serde's own attributes say its key, default and shape.
`#[derive(Describe)]` (the `derive` feature) reads them, plus
`#[botconf(…)]` for what serde does not say (a title, `runtime`, `secret`,
`env = token`, bounds, an example; the table is in the `describe` module's
docs). From the [`Description`](rust/botconf/src/describe.rs) botconf derives:

- the runtime settings (`runtime_settings()`), for `Schema::settings`;
- the example file (`example()`): every option's description as comments,
  the examples set, the rest commented out. Check it in and test that it
  equals the generated one, so it never drifts;
- the file an offline setup writes (`render(values)`), read like the
  example; keys the description does not know are kept, commented out.

A value (or a list of values) may name its **domain**,
`#[botconf(domain = "wuphf.chat")]`: a runtime option with one is a
reference (`Kind::Ref`) for the panel, and the setup screens suggest its
values by name.

```rust
#[derive(botconf::Describe, serde::Deserialize, serde::Serialize)]
struct Config {
    /// Where the API listens.
    #[botconf(example = "127.0.0.1:8080")]
    listen: String,
    /// The variable holding the token clients present.
    #[botconf(env = token, hint = "MYBOT_TOKEN")]
    token_env: Option<String>,
    /// Longer replies are sent as a file; 0 means no limit.
    #[serde(default)]
    #[botconf(runtime, max = 100_000)]
    max_reply_length: u32,
}

let description = botconf::Description::of::<Config>("My bot", "My bot's settings.");
assert_eq!(std::fs::read_to_string("config.example.toml")?, description.example());
```

Go reads the same from struct tags (`toml`, `doc`, `title`, `default`,
`example`, `hint`, `required`, `env`, `secret`, `domain`, `botconf` for a runtime
setting's title, `jsonschema` for choices and bounds), in `go/describe`:
`describe.Of(title, description, Config{})`, with `Example`, `Render` and
`RuntimeSettings`.

### Offline setup

`botconf-tui` (Rust, ratatui) and `go/tui` (Go, bubbletea) open a setup
screen over a description, the config file and the env file its options
name, without the program running: every option with its description,
default and kind; tables, lists and maps opened as screens; values checked as
they are typed. An option naming an environment variable sets that
variable's value in the env file (masked when secret; `g` generates a token),
keeping the env file's other lines. A save is checked by the host's own
loader first, then written atomically (a new env file readable by its owner
only).

Variables a program reads by fixed names, which no option holds (an app id,
an account's password), are listed on the description, and the setup screen
gives them an Environment screen of their own, their values set in the env
file the same way:

```rust
let description = Description::of::<Config>("My bot", "")
    .with_env([Variable::new("MYBOT_APP_ID", "From the developer console.").required()]);
```

Go: `description.WithEnv(describe.Variable{Name: "MYBOT_APP_ID", Required: true})`.

The host may add two things:

- **Suggestions**: values of a domain are suggested as they are typed, by
  the host's `suggest(query)` (the domain, the text so far, the values being
  edited); Enter picks the highlighted match, and a typed value is still
  taken. A list of domain values opens as a screen of its items, read by
  their labels, added and edited by the same search. With no matches the
  host says why ("no chats known yet: link the connector first").
- **Actions**, listed on the root screen: host code (a login, a fetch) run
  on its own thread over the saved files (unsaved changes are saved first,
  checked as a save). It talks to the screen through a `Session`: lines,
  progress, a QR code to scan (drawn with half blocks; when the terminal is
  too small for it, the screen says how big it must be), questions (`ask`;
  `ask_secret`, masked). Esc or Ctrl-C asks it to stop (`cancelled()`, and an
  open question answers `None`); its notice or failure is shown like a
  save's.

```rust
let setup = botconf_tui::Setup::new(
    description,
    "config.local.toml",
    ".env.local",
    Box::new(|candidate| load(candidate.config, candidate.env).map(drop)),
)
.suggest(|query| Ok(known_chats(&query.domain, &query.text, query.limit)))
.action("Link account", "Log in by QR code.", |session, candidate| {
    session.qr(&start_login(candidate)?);
    let code = session.ask("The code the app shows:").ok_or("Stopped.")?;
    finish_login(&code)
});
botconf_tui::run(setup)?;
```

Go: `tui.Run(tui.Setup{Description, ConfigPath, EnvPath, Validate, Suggest,
Actions})`, the same screen.

`cargo run -p botconf-tui --example setup -- /tmp/sample.toml /tmp/sample.env`
(Go: `go run ./tui/example /tmp/sample.toml /tmp/sample.env` in `go/`)
tries it on a sample program, with a pretend login.

### Backups

`botconf::export` (the `export` feature) backs up a host's settings as one
TOML file and restores them. The backup is the effective configuration (the
file and the environment with every stored override applied), written like
the config file, then a reserved `[backup]` table with the overrides under
the schema's dynamic namespaces (which the host's file must not hold):

```rust
let store = SettingsStore::load(schema, base, storage).await?;
// Without secrets: the variables its options name are named, not their
// values, and secret options are left out.
let backup = botconf::export::export(&description, &store.current(), None)?;
// With them: `[backup.env_file]` holds the values of the named variables.
let backup = botconf::export::export(&description, &store.current(), Some(&lookup))?;
```

Offline (with nothing using the storage), `import(description, backup,
target, validate)` checks the restored config file with the host's own
loader before writing anything, keeps `.bak` copies of the config file and
the env file, writes them (the env file's other lines kept; a backup without
secrets keeps the current file's secret options), removes the stored
overrides (the file holds them now) and stores the backup's dynamic ones.
Online, `import_online(store, backup, by, dry_run)` sets every runtime
setting and dynamic override whose value differs, as `Set` would, and lists
what differs but needs the offline import.

### Serving settings over gRPC

`botconf-grpc` serves a store and its panel as the `botconf.v1.Settings`
service ([`rust/botconf-proto/proto/botconf/v1/settings.proto`](rust/botconf-proto/proto/botconf/v1/settings.proto)),
so programs in other languages, other processes, or a host's own connectors
can read the settings, change them, watch them and show the panel:

| RPC | What it does |
|---|---|
| `Describe` | The runtime settings and their kinds, with every list of choices resolved now; the sections, those registered at runtime marked `dynamic` |
| `List`, `Get` | Values, as JSON text, with where each comes from |
| `Set`, `Unset`, `Add`, `Remove` | Change a key, like the text commands; values are read like typed input (JSON if it parses, text otherwise) |
| `Reload` | Re-read the config file, the environment and the stored overrides |
| `Render` | A page of the panel, as a `Screen` |
| `Act` | Press a button (its token), answer a question, or run a text command; the response is the engine's reaction, and a refused or stale press comes back in it (`rejected`, `stale`) rather than as an error |
| `Watch` | The values under some key prefixes, then every change to them; `catalog_changed` means sections were registered or removed, so `Describe` again |
| `Export` | A backup of the settings (see "Backups"), never with secrets; needs `SettingsService::description` |
| `Import` | Restore what of a backup can change at runtime (`dry_run`: only check); the response lists what was set, what needs an offline import, and what was refused |

A host mounts it next to its other tonic services:

```rust
let panel = Arc::new(
    botconf_panel::Panel::new(Arc::clone(&store))
        .token_store(MyPersistentTokenStore::new(db)) // see "Tokens"
        .domain(MY_DOMAIN),
);
let settings = botconf_grpc::SettingsService::new(panel, MyAuthorizer::new(…))
    .names(MyNames::new(…)) // names and suggestions for references
    .on_change(|change| { /* refresh what depends on the settings */ })
    .into_server();
Server::builder().add_service(settings) /* … */;
```

**Authorization is the host's.** Every request carries the actor the client
claims (`Actor { domain, id }`, e.g. the Telegram user who pressed a button),
and every RPC first asks the host's `Authorizer` with the request's metadata,
that actor and the `Operation` it wants: `Describe`, `Read { key }`,
`Change { key }`, `Reload`, `Panel` (rendering and acting, which can change any
setting) or `Watch { prefixes }`. The authorizer returns the `Principal` to
record as the author of changes, or the status to refuse with; a refused
request touches nothing. There is no default authorizer: refuse what you
don't recognise. (`AllowAll`, behind the `testing` feature, is for tests.)

The server keeps nothing per client: a question travels to the client in
`Ask.question` and comes back with the answer, and long buttons' handles are
in the panel's `TokenStore`. Give the panel a persistent store, so that
buttons keep working across restarts and for every client.

**tonic versions.** A service is added to the host's tonic server, so the
host must use the same tonic major version as `botconf-grpc` (tonic 0.12,
prost 0.13). Upgrading tonic happens here first, then in the hosts.

### Go

The Go module (`github.com/propheci/botconf/go`) holds the generated
bindings (`settingspb`) and a typed client (`settings`) for a
`botconf.v1.Settings` server, e.g. a connector reading its own settings
from wuphf's core:

```go
client, err := settings.Dial("127.0.0.1:50051",
	settings.WithBearer(os.Getenv("CORE_TOKEN")),     // the host decides who may do what
	settings.WithActor("telegram.user", "123456789"), // default actor for calls
)
if err != nil { /* … */ }
defer client.Close()

// The values under a prefix now, then each change; after a broken stream
// the client reconnects and starts again with an Initial event. Decoding
// into the same struct lays each change over what it holds.
var mine struct {
	Rendering struct {
		EditMode string `json:"edit_mode"`
	} `json:"rendering"`
}
const prefix = "connector_settings.telegram-main"
for event := range client.Watch(ctx, nil, prefix) {
	if event.Initial {
		mine = defaults // the whole state follows
	}
	if err := settings.Decode(event.Values, prefix, &mine); err != nil { /* … */ }
}
```

The server's statuses come back as typed errors: `errors.Is(err,
settings.ErrNotFound)` (`ErrPermissionDenied`, `ErrUnavailable`), and
`errors.As(err, &invalid)` with `*settings.InvalidValueError` for a refused
value, whose `Reason` is the server's explanation. `Render`, `Press`,
`Answer` and `Command` drive the panel, and `Questions` keeps a renderer's
pending question per conversation and user.

Regenerate the bindings with `scripts/gen-go.sh` (protoc-gen-go 1.36.11 and
protoc-gen-go-grpc 1.6.2, as CI checks). `go test -tags integration
./settings/...` runs the client against the Rust server (`botconf-grpc`'s
`toy_server` example; needs cargo and protoc).

### Go renderers

The renderers draw the panel a server sends and send presses, answers and
commands back; they decide nothing about settings, and a token goes back
exactly as received. Each package depends only on the client and its
platform library, so a Telegram program does not pull in discordgo.

`go/render/telegram` (gotd):

- **Bot sessions**: `NewBotPanel(client, api)`. `Open` posts the panel as a
  message with an inline keyboard (callback data `cfg:` plus the token;
  `WithPrefix` changes it). Route the bot's callback queries to
  `HandleCallback`, which answers every press exactly once, its messages to
  `HandleMessage` (a pending question's answer, `/cancel` to give up), and
  picker service messages to `HandleService`. `Command` runs the text form
  (`set x 1`). `WithPickers` offers Telegram's user and chat pickers in
  private chats for `telegram.user` and `telegram.chat` questions.
- **User accounts**: a user account cannot attach buttons to its messages,
  so `NewInlinePanel(client, userAPI, helperBot, helperBotUser, ownUserID)`
  goes through a **helper bot** in inline mode. The account asks the bot for
  inline results with a random single-use token (two minutes); the bot
  answers only the account's own query, with the screen and its keyboard;
  the account sends the result, so the message carries the bot's buttons.
  Presses reach the bot (`HandleInlineCallback`), which edits the message on
  the data center that holds it. Route the bot's inline queries to
  `HandleInlineQuery` and the account's own outgoing messages to
  `HandleMessage` (answers to questions, in the chat the panel was last
  opened in). Without a helper bot, or when the trip through it fails or
  takes over five seconds, the panel is sent as text with numbered options;
  replying with a number presses one.

  To set up the helper bot: create a bot with @BotFather, turn on inline
  mode (`/setinline`), and run it as a second gotd client in the same
  program (`*telegram.Client` satisfies `HelperBot`).

`go/render/discord` (discordgo): `NewPanel(client, session)`. `Open` posts
the panel with buttons; route interactions to `HandleInteraction`. A press
updates the message (one slower than two seconds is acknowledged first and
the message edited afterwards); a question opens a modal with the current
value filled in, or Discord's user or channel select menu for
`discord.user` and `discord.channel` questions; notices and refusals are
shown to the presser only. It needs no gateway intents beyond receiving
interactions.

`go/settings/settingstest` serves a scripted settings server in memory, for
testing code built on the client.

### Versions and tags

The Rust crates and the Go module are released together, from the same
commit:

- Rust: `v0.x.y`
- Go: `go/v0.x.y`

The Go module lives in the `go/` subdirectory, so Go needs the `go/` tag
prefix to find its versions. The Go module path is
`github.com/propheci/botconf/go`.

## License

MIT, see [LICENSE](LICENSE).
