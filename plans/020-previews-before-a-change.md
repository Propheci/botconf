# Plan 020: The panel previews a change before storing it

> **Executor instructions**: as plan 015. Build limits: `nice -n 19`,
> `CARGO_BUILD_JOBS=2`, and `-p` only the crates touched until the gate. Never
> build on battery (`/sys/class/power_supply/AC/online` = 0 → stop).

## Status

- **Priority**: P1. wuphf 099 (topic names from templates) renames every
  mirror topic when a template changes. The owner wants to see the effect
  before saving.
- **Effort**: S
- **Risk**: LOW. Additive to `botconf-panel`. A panel without a preview hook
  behaves exactly as before.
- **Depends on**: `v0.18.0`
- **Category**: feature
- **Planned at**: `v0.18.0`, 2026-12-04

## Why this matters

The panel stores a value as soon as it is typed or picked. Its only
confirmation steps are on data pages (`DataActionKind::Confirm`) and in the
TUIs (quit, delete, regenerate). wuphf 099 makes some settings costly to
change:

- a topic-name template renames every matching mirror topic, one every 3 s;
- a mistake in one renames them all again to undo it.

The host knows what a change would do (for example "Family → [G] Family,
12 topics renamed"). The panel has no place to show that before it stores
the value.

## Design

1. **A host hook**, set with `Panel::preview(handler)`. The handler takes a
   `PreviewCall { key, value, actor }`, where:
   - `key` and `value` are those of the `Set` about to be stored. For a field
     of a form, that is the form's key and the whole form.
   - It returns `BoxFuture<'static, Option<String>>`: the text to show, or
     `None` to store the value without asking. Most keys return `None`.
2. **When it runs.** For every `Set` the panel is about to store on the
   stored settings: a typed answer, a pick, a cleared value, a saved draft.
   It runs only after the value passes `SettingsStore::check`, so:
   - the host previews only values the store would take;
   - a refused value still shows the store's error, with no preview first.

   Other cases are not previewed:
   - a draft that opens instead (it is not stored yet);
   - list `Extend` / `Remove`;
   - `Reset`, `Delete` and `Reload`.
3. **The preview screen** replaces the panel message. It shows:
   - the setting's title in bold, then the host's text;
   - **💾 Save**, which presses the new `Action::Confirm(Target, Value)`;
   - **✖️ Cancel**, which opens the setting's page unchanged.

   The reaction's notice is "👀 Not saved yet: check, then 💾 Save".
4. **`Action::Confirm(Target, Value)`**, encoded `C:<target>:<value>`.
   - It stores `value` at the target's key (`Set`) without calling the hook
     again, then shows the setting's page with "✅ Saved", like any edit.
   - The value is usually too long for a stateless token, so it rides in a
     stored handle, like a draft's 💾 Save.
5. **Hosts' CLIs** preview with the same text: `botconf::parse_value` reads
   a `set` command's value exactly as `command::execute` will. botconf's
   `cli` module does not change. A host decides how to ask, and whether a
   `--yes` skips the question.

**Breaking**: `Action` gains a variant. No proto or Go change: the preview
is an ordinary screen, and tokens are opaque to renderers.

6. **`SettingsStore::candidate(key, value)`** (added in `v0.19.1`, while
   wiring wuphf). It returns the `Snapshot` that `set` would publish,
   storing nothing, or `set`'s error. A preview needs it to compare the
   configuration before and after a change, for example to count the
   topics a template would rename. Without it, a host would re-implement
   key resolution: entry names such as `whatsapp:1@s.whatsapp.net` hold
   dots. `check` is now `candidate` with the snapshot dropped.

## Tests

- A typed answer to a previewed key shows the preview, the title and the
  two buttons, and stores nothing. 💾 Save stores the value and reports the
  change; ✖️ Cancel leaves the setting unchanged.
- A hook returning `None` stores the value at once, as before.
- A value the store refuses gives the store's error, and the hook is not
  called.
- A picked value (`PickRef`) and a saved draft are previewed with the key
  and value they would store: the form's key and the whole form for a draft.
- `Action::Confirm` round-trips through its encoding.

## Out of scope

- `botconf-tui` and `go/tui`: the offline setup TUIs edit the config file,
  not the stored overrides, so nothing renames when a value is saved there.
- Previews for list edits and `Reset`. Add them when a host needs them.
