<p align="center"><img src="site/public/assets/icon.png" width="96" height="96" alt=""></p>

<h1 align="center">Feeder</h1>

<p align="center">A Mac app where your coding agents leave short updates on what they did, why, and what's next.</p>

<p align="center"><a href="https://github.com/mattjmdesign/feeder/releases/latest/download/Feeder.dmg"><strong>Download for Mac</strong></a> · Apple silicon (M1 or later) · macOS 13 or later · Free and open source</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="site/public/assets/home-dark.png">
  <img src="site/public/assets/home-light.png" alt="Feeder's Home: one orb per project">
</picture>

Each project gets an orb on the Home screen and its own feed of updates. Agents post through a
local MCP server or the `feeder` command. It's built in Rust on [Rune](https://github.com/anomalyco/rune),
so it opens instantly and stays small. Your Feed and Library are stored on your Mac.

## Install

1. Download [Feeder.dmg](https://github.com/mattjmdesign/feeder/releases/latest/download/Feeder.dmg),
   open it and drag Feeder into Applications.
2. Open Feeder.
3. Go to **Settings → Connected Tools**, press **Connect** next to each tool you use, then restart those tools. You can also choose **Install Command Line Tool** there so `feeder` is on your `PATH`.

Supported tools: Claude Code, Claude Desktop, Codex, Cursor, Antigravity, T3 Code and OpenCode.
For any other tool, **Copy Config** gives you a snippet to paste into its MCP settings.
Connect adds Feeder to the tool's settings and installs Feeder's agent guides. Connected tools
can read and change your Feed, Library and Skills hub. Feeder keeps the first copy of settings files it
edits directly as a `.feeder-backup` file beside the original.

Feeder checks for new versions and offers to install them. [CHANGELOG.md](CHANGELOG.md) lists
what changed in each one.

## Use it

In any project, ask your agent to *"post a Feeder update"*. Each update has three short parts:

- **Done**: what changed.
- **Why**: the reason for the change.
- **Next**: what to do next. If an agent starts this part with `Decision needed:` or `Blocked:`,
  the project shows **Needs you** until you reply or press **Dismiss** (with Undo).

An update can include up to 8 screenshots or short clips as an interactive carousel.

In the app:

- **Feed** (⌘1) shows updates from every project in one list. ⌘F searches the current view (Feed,
  an open project, or Library).
- **Planner** (⌘2) holds **Tasks** and **Calendar**: tasks from your connected tools and this
  week's schedule.
- **Library** (⌘3) holds freeform Markdown notes and engineering lessons across projects, with
  callouts, code blocks, tables, and interactive checklists. Agents search it before they start debugging.
- **Skills** (⌘4) shows the skills your agent tools share, so you can sync and manage them in one place.
- **Curator** (⌘5) answers questions from your notes and reviews flags.
- **Progress** (⌘6) keeps weekly notes and standup drafts.
- **⌘K** jumps to any project, update or library note.

### Capture a link or guide

Press **⌘⇧V** from anywhere in Feeder, or choose **Capture** in the Library sidebar, to paste a link, a post or a guide. Add the source URL and author, save it, and Feeder writes a Library note tagged `captured` with the source at the top. Refine it later, or ask Curator to turn related captures into a skill.

From a terminal or a Shortcut:

```sh
feeder capture --url "https://x.com/…" --author "@name" --text "The guide…"
pbpaste | feeder capture --url "https://x.com/…"
```

### Curator

The **Feed** records what happened. The **Library** keeps what you'll want to know next time.
If an update or its replies explain a reusable fix or decision, choose **Flag for Library**.
Working agents can search and read the Library (`search_library`, `read_library`), record helpful notes
via `helped_notes` on `post_update`, and report gaps (`flag_knowledge`). They can include a verified
fix as a `suggestion` for Curator to review. You can edit notes directly in the Library.

When an agent starts or resumes work, it can pass task keywords to `get_feed` to get up to three
matching current notes alongside the project's updates. This includes notes from that project
and the shared Library. Save personal design and writing preferences as **Taste** notes in the
shared Library. Project notes keep their project scope regardless of category.

Open **Curator** (⌘5, or click its orb in the top-right corner) to ask a question from saved notes or review those flags:

- **Ask** searches the Library and reads relevant Feed updates and open flags without editing anything.
- **Review Open Flags** reads flags and relevant Feed replies. It uses that evidence to propose new
  or updated notes, citing the updates they came from. Press **Apply** to save a proposal to the
  Library or **Dismiss** to skip it. Curator checks for an existing note first and leaves gaps open
  when the evidence is unclear. Every applied edit can be reverted.

Open Curator from a project's **Update Notes** button to limit the session to that project.
You can ask follow-up questions in the same session or press **Stop** to end it.

Curator can use an installed [Claude Code](https://claude.com/claude-code),
[Codex](https://developers.openai.com/codex), [OpenCode](https://opencode.ai/) or
[Antigravity CLI](https://antigravity.google/docs/cli/acp/). Each provider has a separate Curator
profile. Sign in once with `feeder curator connect --with claude`, `--with codex`, `--with opencode`,
or `--with antigravity`. The provider CLI manages its credentials and the account or model
configured there determines usage.

From Terminal, use `feeder curator run --ask "How do we sign releases?"` for a read-only
answer or `feeder curator run --project "My Project" --with codex` to review a project, then
`feeder curator proposals`, `feeder curator apply <id>`, or `feeder curator dismiss <id>`.
Use `feeder flag --update 42` to flag a Feed thread and its replies for review.

You can also post from Terminal:

```sh
feeder post "Done: added sign-in.

Why: people couldn't save their work.

Next: add password reset."
feeder feed            # the latest updates for this folder's project
feeder dismiss         # clear an open Needs you flag on this project
```

`feeder --help` lists every command.

### Skills

Feeder keeps one shared Skills hub and serves it over the same MCP connection. A skill is a
folder with a `SKILL.md` and optional supporting files, the format Claude Code, Codex, OpenCode
and other agents already use.

Gather the skills already installed on this Mac:

```sh
feeder skills install          # scan every detected agent folder
feeder skills install --from ~/.claude/skills/rust-best-practices
feeder skills list
```

Each skill remembers the folder it came from. Point `--from` at the checkout your tool installs
from and updates flow from there. `feeder skills check` shows which have upstream changes, and
`feeder skills update` refreshes them. A skill you edited locally is kept and reported instead of
overwritten (`--force` replaces it). `feeder skills remove <name> --yes` removes one, and
`feeder skills create` adds a hand-written one.

The Skills tab opens on **Shared Skills**, the catalog Feeder can serve over MCP.
**Installed on This Mac** shows the imported inventory and the original packages. Claude's
synced bundles and known host system and plugin folders start as installed-only. Open a skill
and choose **Share with Agents** or **Stop Sharing** to change its MCP availability without
moving local copies. Shared Skills groups Vercel and Design Engineering into collections,
while each skill keeps its source. Package provenance comes from the `skills` CLI lock file or
the checkout's GitHub remote.

Connected agents use the hub through `feeder mcp` without downloading anything into their own
tool. `list_skills` with `query` returns the best matches for a task, with `package` it lists one
package, and with neither it gives an overview of packages. `get_feed` with `task` suggests up to
three skills alongside Library notes. `read_skill` loads a skill, `read_skill_file` reads its
supporting files, `skills_status` checks upstreams, and `manage_skills` installs, updates, removes
or creates. If the connected tool already loads a matching skill from its own folder, Feeder
returns it as a `local: true` result with a `read_skill` path instead of reporting no match.
Add `local: true` to `list_skills` to browse every skill installed in the calling tool. Agents are
asked to search before unfamiliar work. Skills → Activity records each search, suggestion, load
and file open, and keeps connections separate so "last used" means a real skill request. The
server also implements the official
[Skills over MCP](https://modelcontextprotocol.io/extensions/skills/overview) extension
(`skills/list`, `skills/get`, `resources/read`, `resources/directory/read`) for clients that
support it.

For a client that only needs the skill library, configure a local stdio MCP server with the
same Feeder executable and arguments `mcp --skills-only`. It offers two tools alongside the
Skills extension. `skills_search` returns a collection glossary without arguments. Pass a task in `query` to
get ranked matches and their `skill://` URIs, and optionally pass `package` to narrow the search.
`skills_read` reads up to eight selected text files in one call. It returns instructions
and references on demand. Use standard MCP `resources/read` for binary files. Existing
`feeder mcp` connections still support the Feed and Library tools. To try the compact mode,
add it in a separate client profile or use it in a profile that only needs Skills.

Skills → Activity in the app shows how agents use the hub: which tools connected, what they
searched for, what came back, and which skills they loaded. Clients Feeder doesn't recognise are
left out of the counts until you choose **Show Other Clients**. The log stays on this Mac.

#### Pruning skills

A skill's page lists every place it's installed: Feeder, plus each agent folder that has a copy or
a link, and which other tools read that folder. Disable and Delete sit behind the More menu on
every skill and package, each behind a review that says exactly what changes:

- **Disable** turns it off everywhere but keeps the files. Copies move to Feeder's saved copies
  and links are removed. Restore puts everything back where it was.
- **Delete** removes it from Feeder and every agent folder for good, and drops its entry from the
  `skills` CLI lock file. Links into folders outside the agent folders, such as your own checkout,
  are removed but the folder they point to is kept. Deleting a package also keeps every skill from
  that repository out of later imports, so a package you don't want never comes back.

Skills → Removed lists disabled skills (Restore, Delete) and deleted skills and packages
(Allow Again). Imports skip anything there, so reinstalling with another tool doesn't bring it back.

```sh
feeder skills where vercel-deploy
feeder skills disable vercel-deploy            # shows what would change
feeder skills disable vercel-deploy --yes
feeder skills restore vercel-deploy
feeder skills delete --package anthropics/skills --yes
feeder skills blocked
feeder skills allow anthropics/skills --package
```

Review with Curator on the Skills tab asks Curator to look over your skills. It can list them with
where they're installed and how often agents load them, then suggest which to disable with a
reason for each. The suggestion waits on the Skills tab: untick any you want to keep, then disable
the rest or dismiss it. Curator never disables anything itself.

## Privacy

Your projects, updates and screenshots are saved in `~/Library/Application Support/feeder` on your
Mac. Feeder has no account and collects no telemetry. It checks for new versions about once an
hour. When you start Curator, the messages you send and the sources it reads go to the model
provider used by the selected CLI, under that account's terms.

### Optional web companion

`feeder serve` listens on localhost by default. For remote access, keep it on localhost
behind an HTTPS proxy and set a strong `--token`. A non-loopback bind requires a token.
Use HTTPS for the browser connection so the token and your project data stay encrypted in transit.

## Backup and restore

`feeder backup` writes one portable folder with a consistent copy of the SQLite database, your
attachments, the skills hub and its disabled skills, plus `settings.json` and Curator preferences.
It also writes a `feeder-backup.json` manifest with a SHA-256 checksum, size and permissions for every file.
The database is opened read-only, so taking a backup never changes your store.

```sh
feeder backup ~/Backups/feeder-2026-12-07
feeder backup --verify ~/Backups/feeder-2026-12-07
```

`--verify` checks the manifest, refuses a backup made by a newer Feeder, opens the archived
database read-only for `PRAGMA integrity_check`, and checks every checksum and size. Restore checks
the same things before writing, builds the folder beside the destination and renames it into place:

```sh
feeder restore ~/Backups/feeder-2026-12-07 --dest ~/Desktop/feeder-restore
```

`restore` refuses a destination that already has anything in it, so it never overwrites the live
store, and it restores each file and folder with the permissions it had when the backup was made.
Quit Feeder and every connected agent or web companion before you swap the restored folder
into place, then open Feeder and check your Feed and Library before discarding the old folder.
The database copy is consistent even while Feeder is running, but quitting first gives an exact
copy of media and skill files too.

Backups can contain Curator profile data and tool sign-ins. Keep the archive private.

You can still copy `~/Library/Application Support/feeder` by hand as a fallback, but move it while
Feeder and connected agents are stopped so the database and attachments stay together.

## Uninstall

1. In Feeder, open **Settings → Storage** and choose **Remove Feeder from All Tools**.
2. Quit Feeder and move it to the Trash.
3. To delete your updates too, delete `~/Library/Application Support/feeder`.

Uninstall removes links and unedited guides recorded by Feeder. On older installs you may also
have a CLI link or agent guide that you can remove manually after checking its location.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) to build and run Feeder from source. [AGENTS.md](AGENTS.md)
has the project's conventions and the checks to run before a pull request. [docs/core-api.md](docs/core-api.md)
covers the store's error, transaction and panic contracts.

## License

MIT. See [LICENSE](LICENSE). Claude, Codex, Cursor, Antigravity, T3 Code and OpenCode are trademarks
of their owners; Feeder isn't affiliated with them.
