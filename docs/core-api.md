# feeder-core contracts

`feeder-core` is the workspace's engine crate, used by `feeder-cli`, `feeder-app` and `feeder-gardener`. It is not
published, but its error, transaction and panic behaviour is shared by the app, the CLI and the MCP
server, so those contracts live here instead of in source comments (the repository keeps code
comment-free).

## Errors

`feeder_core::Error` is the single error type for the crate.

| Variant | Meaning |
| --- | --- |
| `Error::Db(rusqlite::Error)` | SQLite failed. The source is preserved. |
| `Error::Io(std::io::Error)` | A filesystem, pipe or process operation failed. The source is preserved. |
| `Error::Invalid(String)` | The caller supplied something the store will not accept: a malformed body, a missing required value, a limit that was exceeded, a secret that was detected, or a state transition that is not allowed. |
| `Error::NotFound(String)` | A project, update, note, flag, change, chat or run id does not exist. |

`Display` is the message the CLI and the tools show; `source` returns the wrapped `Db`/`Io` error.
`Invalid` and `NotFound` are already user-facing sentences, so callers normally print them without
adding context. `Db` and `Io` messages are prefixed (`database error: …`) or wrapped by the caller
with the path or operation that failed.

`feeder-cli` converts the core error into its own `CliError` at the boundary (`From<feeder_core::Error>`)
so `?` keeps the cause chain available while the printed message stays the same. The MCP server and
the companion HTTP server keep their `Result<_, String>` protocol shape and stringify the error at
the last moment.

Validation that protects the person, not just the format, is enforced in the store rather than in
each caller:

- Update bodies are 1–3 Markdown blocks, at most 900 characters, and are scanned for secrets.
- Media is type-checked by extension and magic bytes, capped by size, opened with `O_NOFOLLOW`, and
  written with `create_new` and mode `0600`.
- Library note titles, bodies and tags have explicit character budgets; flags and suggestions have
  separate budgets and are also secret-scanned.
- A skill is walked with a bounded, symlink-checked traversal capped at 512 files and 16 MiB. Every
  file read through `read_skill_file` is canonicalized and must stay inside that skill's folder.
- An id that is expected to exist returns `NotFound`, never a silent success. `finish_gardener_run` is
  the exception: it is idempotent, so a run that is already finished or missing is left unchanged and
  the call succeeds.

## Transactions

Each `Store` owns one `rusqlite::Connection`; the type is not `Clone` or `Sync`. The connection is
used by exactly one thread:

- The app's watcher thread owns its store and publishes snapshots through a channel.
- The CLI and the MCP server each own their store for the life of the process.
- The app's UI thread never opens SQLite.

Write paths use `Transaction::new_unchecked(&conn, TransactionBehavior::Immediate)`. This is the
rusqlite escape hatch for taking a transaction through `&self`; it is safe here because every
statement in the scope goes through the same connection and no other transaction is started
underneath. A transaction is always committed explicitly; dropping it rolls back.

`Store::post_with` is the one place where follow-up writes must share the post's transaction. The
callback runs after the update row is inserted and before the commit, so a failed to-do, reply
read, helped note or flag rolls the whole post back. Callbacks must not start another transaction.

`Store::open` runs `migrate_core`, `notebook::migrate`, `knowledge::migrate` and `skills::migrate` when
`PRAGMA user_version` is below `SCHEMA_VERSION`; changing the shape of a core table must bump
`SCHEMA_VERSION`. Curator storage is created lazily by `feeder_gardener::migrate` and
`GardenerStore::new` on first use, in its own immediate transaction, and uses `pragma_table_info`
checks to add columns to existing tables. Every `GardenerStoreExt` method runs that migration before
it touches `gardener_runs`, `curator_chats` or `curator_flag_dismissals`, so callers that go through
the trait need no migration of their own. Opening a store also sets `PRAGMA foreign_keys = ON`,
a five-second busy timeout, and WAL when a core migration is needed.

Skill files are written to a staging folder inside the skills root and swapped into place with a
rename; the matching metadata and file manifest are then committed in one transaction. A failure
before the swap leaves the existing skill untouched, and a failed metadata commit removes the new
folder.

`PRAGMA data_version` is the cross-process change signal. It only changes when another connection
commits, so callers must not treat a failed read as "unchanged"; the watcher refreshes when the
value is unavailable.

## Panics, locks and unsafe

The crate has no intentional panic on a reachable data path. The few production `expect` calls are
invariant checks with messages:

- a `Mutex` that is only poisoned by a panicking writer is treated as fatal;
- the settings, Curator preferences and JSON serialization calls cannot fail for their own types;
- the media carousel index is bounded by `card_slide_index`, which clamps to the slide count;
- the map layout cache expects the value it has just built.

`unwrap` and `expect` are otherwise confined to tests. No lock is held across a provider turn. The
child slot is the one lock held across a subprocess wait: the Curator monitor keeps it while
`terminate_group` reaps the child, so a session cannot start a second provider until the first has
stopped. The process helpers in `process.rs` otherwise keep lock scopes to the state they protect.

`unsafe` is limited to process control, `openat` file walking, `localtime_r` and the Objective-C
bridges. Each function and its justification is listed in `AGENTS.md`; keep that register in sync
when a site changes. Unsafe blocks are wrapped in safe functions, and the only async-signal-safe
work between `fork` and `exec` is `setsid`.

## Crate boundaries

`feeder-gardener` owns the Curator runtime and its storage: provider sessions, ACP,
authentication, browser login, profile, preferences, stream parsing, and the `gardener_runs`,
`curator_chats`, `curator_chat_events` and `curator_flag_dismissals` tables.

`feeder-core` keeps the single SQLite connection. `GardenerStore::new(&store)` runs the
idempotent Curator migration and implements `CuratorRuns` for run budgets and chat grouping;
`GardenerStoreExt` is the run, chat and dismissal API implemented for `Store`. The Library's
proposal methods take `&impl CuratorRuns`. The shared connection is deliberate: curating or
proposing a run writes the Library/proposal and bumps that run's edit count in one transaction, so
a second connection would split that transaction.

A consumer that only needs the Feed and the Library links `feeder-core` without the provider
runtime or the Curator tables.

## Time and display

Timestamps are Unix milliseconds (`i64`). Calendar labels use `localtime_r`, so "Today" and
"Yesterday" follow the person's time zone and DST. Durations use `Duration` internally and only
become strings at the edge.

## Tests

Store and parser tests use temporary directories and remove them in `Drop`; the app tests set up
`State` directly, and the CLI command tests receive a `&Store` and a `&mut Write` so stdout does not
need to be captured globally. `FEEDER_HOME` is the supported way to run a real binary against
scratch data; never point a test at the real store.
