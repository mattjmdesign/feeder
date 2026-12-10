# Changelog

What changed in each version of Feeder, newest first. Each section is copied from
`release-notes/<version>.md` by `scripts/changelog.sh`; edit those files, not this one.

## 0.5.32

- **Skills Activity tells real use apart from a connection.** "Last used" now counts searches, suggestions, and skill loads through Feeder. A tool that only reconnected shows **Never** and "Connected … · no skill lookups yet", so you can see which agents actually looked for a skill. Feeder also says plainly that it only sees calls through its MCP server.
- **Agents look for skills before unfamiliar work.** The MCP instructions now ask connected tools to search the shared hub with the task before improvising, then load a clearly matching skill. The tool descriptions explain the same path, so skills get used instead of sitting in the catalog.

## 0.5.31

- **Capture a link or guide into the Library.** Press **⌘⇧V** anywhere in Feeder, or choose **Capture** in the Library sidebar, paste a post or article, add its source URL and author, and save. Feeder writes a Library note tagged `captured` with the source at the top.
- **Capture from a Shortcut or terminal.** `feeder capture --url … --author … --text …` does the same thing; `pbpaste | feeder capture --url …` reads the text from stdin.
- **Track weekly updates and draft standups in Progress.** Open Progress with **⌘6** to write, edit, delete, or dictate notes with Hex, with a Cancel button during transcription and clearer status messages. Pick a week and choose **Draft Standup** to have Curator turn your notes into a draft ready for Slack.
- **Safer Planner and Skills actions.** Removing a task or calendar event now asks first and explains whether a relaying agent could restore it. Calendar events work from the keyboard, past days use a subtle background, and Skills **Clear Log** asks before clearing for good.
- **Reply drafts stay put.** Switching updates, projects, or tabs no longer wipes a reply you are writing. Long agent names, branch filters, and project paths truncate cleanly with full text on hover.
- **Steadier Feed, Library, and Curator.** A temporary refresh error keeps the Feed on screen with a toast instead of blanking the view. Library search stays fast while typing and checkboxes toggle the right item after code blocks. Curator explains when another chat is still running, reports sessions that stop mid-answer, and falls back to the default thinking level if a provider rejects one.
- **Cleaner everyday polish.** Toasts pause while the pointer hovers over them, Quick Jump, Settings, and Progress now show scroll bars, and Escape closes the topmost overlay in a consistent order.

## 0.5.30

- **Claude Desktop and Claude chat can read your skills.** When an agent there opened a Feeder skill, it saw only the skill's file list and none of its instructions. Skills now come through in full in every tool, so agents can actually follow them.

## 0.5.29

- **Settings is simpler again.** The Integrations page is gone and the agent tools page is called **Connected Tools** again. Feeder stays focused on your project feed, Library, Skills hub and Planner.
- **Settings fits small windows.** The Settings panel shrinks to fit narrow windows instead of being cut off.

## 0.5.28

- **Connected Tools is now Providers.** Settings → Providers is where agent tools connect over MCP. The command line tool and the same connection controls live there.
- **A new Integrations page.** It shows the work sources your agents relay into Feeder (Google Calendar, Slack, Asana, Linear and Gmail), the Feeder bot state and the local MCP server. These rows are read-only today: Feeder does not write back to those services, and the Slack bot is not connected yet.
- **Settings fits a small window.** The panel now shrinks to the window instead of clipping its right edge at 640 points.

## 0.5.27

- **Agents can find installed skills again.** When a skill is already installed in the calling tool, `list_skills` now returns it as a real `local: true` result with a `read_skill` path instead of an empty `skills` list. A task search that matches a local skill now shows the skill, its summary and its host.
- **Browse the whole local library.** Add `local: true` to `list_skills` to list the skills installed in that client, with a limit and a total count. `get_feed` also includes a local skill in its related skills, so an agent starting from a project feed sees it.
- **No more "there are no skills."** The response now says how many skills are installed in the calling tool and how to load one, while still keeping the normal catalog small.

## 0.5.26

- **Move any task, including ones relayed from your agents.** Click a task's circle to mark it done, or use its menu to move it to To Do, In Progress or Done. Before, tasks sent in by Claude or another tool couldn't change status in Feeder.
- **Drag tasks between columns.** Pick up a card and drop it on another column; the column you're over lights up.
- **Your progress sticks.** When an agent sends a task again as to do, a task you've started or finished keeps the status you gave it.

## 0.5.25

- **Pages sit in the middle of wide windows.** Feed, Library and Skills now center their content instead of hugging the left edge on large screens.
- **Sync Skills tells you what it will do first.** It moved off the sidebar to **Check for Changes** on Installed on This Mac. Feeder lists the new and updated skills it found in your tools, and nothing is copied until you choose **Sync Skills**. Syncing never changes or removes anything in your tool folders, and skills you edited in Feeder stay as you left them.
- **Clearer "Installed in" icons.** The shared `~/.agents/skills` folder shows a folder icon instead of a letter, and hovering an icon shows one tooltip that names the tool, which agents read it, and where it lives.

## 0.5.24

- **Skills Activity tells you what's actually happening.** Three numbers up top, one row per tool with its lookups and loads, the skills agents load most, and a recent list. Clients Feeder doesn't recognise stay out of the counts until you choose **Show Other Clients**.
- **Curator keeps working while you read.** Start a review, open another chat, and the running one keeps going with a busy mark in the sidebar. The composer says **Working in another chat…** until it finishes.
- **Planner tasks behave like cards.** Each task has its own menu: move it, open its link, or remove it. Relayed tasks can be removed too, and a removed task stays gone when the source sends it again. Narrow windows stack the board instead of squeezing three columns.
- **Skills can be on request only.** A skill with `disable-model-invocation: true` stays out of ordinary searches and listings, so agents only load it when you name it.
- **Copy Context is a real handoff.** It now includes the project brief and folder, absolute dates, and each update's branch, commit and diff.
- **Backups you can verify.** `feeder backup <folder>` writes a consistent database copy, media, skills and preferences with a checksum manifest. `feeder backup --verify` checks it, and `feeder restore` refuses to overwrite a non-empty folder.
- **Destructive skill actions move out of the way.** Disable and Delete now sit behind a More menu on a skill or package, so the page leads with Copy, Show in Finder and sharing.
- **Safer skill imports.** The MCP install action refuses the filesystem root, hidden files such as `.env` and `.aws` are never imported, escaping symlinks are rejected, and the tool list is lighter so agents spend less context before they start.
- **Bug fixes.** Disable no longer risks the only copy of a skill when Feeder fails to record it. Backups open the store read-only, keep executable script modes and reject malformed manifests. MCP writes stay inside the selected project. A re-relayed task no longer reopens work you completed or brings back one you removed. A failed Curator start can't leave a run stuck forever.

## 0.5.23

- **Add your own tasks.** A New task button and a `+` on each group let you add tasks by hand, next to the ones your agents relay.
- **A calendar that shows your week, nothing more.** Just your events on a week, with colours and a switch to hide weekends. The calendar fills the window, and the hours scroll inside it.
- **Right-click to remove an event.** Pick Remove from Feeder and it's gone. It stays gone when your agent relays the calendar again.
- **Cancelled meetings clear themselves.** An agent can send a whole date range, and events from that source that are no longer on the calendar are removed. Events from other sources and the ones you added stay put.
- **Bigger, more forgiving relays.** Agents can send up to 100 tasks or events in one call, include the video call link, and a colour Feeder can't read is skipped instead of failing the whole batch.
- **Tidier Skills page.** "Installed in" is now one row of tool icons. Hover for the path, click to open the folder.
- **Page titles line up** in the same place on every page.

## 0.5.22

- **Your tasks and calendar, in one local place.** Connect an agent that can see Asana, Linear or your work calendar, and have it relay open tasks and the week's events into Feeder over MCP. Nothing leaves this Mac, and no account is needed.
- **Re-running the relay is safe.** Each item is keyed by its source and the source's own id, so tomorrow's run updates the same row instead of adding duplicates. A batch is all-or-nothing, and relayed text is checked for secrets and control characters.
- **A Planner section with Tasks and Calendar.** The new left rail is shared by every screen and opens Tasks and Calendar inline. Tasks use a compact Linear-style list with priority, source, due date and an "Open in Asana/Linear" link when the source supplies one. The calendar shows a week or three days, overlapping events side by side, and a now line.
- **Read-only where the source owns the data.** Imported tasks show their upstream status and stay read-only in Feeder; only local tasks get a checkbox. Freshness is shown in the Planner, with an amber warning when the last relay is more than a day old.
- **Feed sidebar fix.** The settings button now sits above the Archived row instead of overlapping it.
- **Skills read correctly in more MCP clients.** `read_skill` and `read_skill_file` include the file text in structured results, accept both relative paths and `skill://` URIs, and report the normalised path.
- **Existing libraries upgrade safely.** The database moves to version 9 with a fixture test that opens a version 8 library and confirms saved updates and skills survive.

## 0.5.21

- Fixed a startup error when opening an existing Feeder library after updating to 0.5.20. Feeder now upgrades the database so your saved updates and skills load again.

## 0.5.20

- **Choose which skills agents can use.** Shared Skills shows what Feeder makes available over MCP. Installed on This Mac keeps the full imported inventory. Claude's synced bundles and known built-in skill folders stay installed-only by default. Share a skill or stop sharing it from its detail page without moving the source files.
- **Browse related skills together.** Vercel and Design Engineering have their own collections. The installed inventory keeps each skill's original package.
- **Ask an agent to find the right skill.** Feeder ranks skills for the task and tells agents when a relevant skill is already available locally. Activity shows when a search returned skills and when a skill was loaded afterward.
- **Connect with `feeder mcp --skills-only`** when an agent only needs the skills catalog. It supports Skills over MCP and offers two fallback tools for searching the catalog and reading selected files. Existing Feeder connections still support the Feed and Library.

## 0.5.19

- **Manage your skills from the Skills tab.** Each skill now lists every place it's installed: Feeder, plus each agent folder that has a copy or a link, and which other tools read that folder.
- **Disable or delete a skill everywhere at once.** Disable and Delete sit on every skill and package, behind a review that says exactly what will change. Disable keeps the files so you can restore them. Delete removes the skill from Feeder and every tool folder for good, and Feeder won't import it again. Deleting a package keeps every skill from that repository out.
- **Skills → Removed** lists disabled skills with Restore and Delete, and deleted skills and packages with Allow Again.
- **Curator can suggest a cleanup.** Review with Curator looks over your skills and suggests which to disable, with a reason for each. Untick any you want to keep, then apply or dismiss it. Curator never changes anything on its own.
- **New `feeder skills` commands:** `where`, `disable`, `restore`, `delete` (with `--package`), `blocked` and `allow`. `disable` and `delete` show what would change until you add `--yes`.
- Claude Desktop is no longer mistaken for Claude Code when Feeder decides which skills a tool already has.

## 0.5.18

- **Skills show where they came from.** A skill gathered from a GitHub checkout now shows its repository, like `github.com/emilkowalski/skills`, so you can tell your own notes apart from upstream packages.
- **Updating skills is safer.** Feeder never replaces a skill whose local copy it can't read, and `skills update` says which one it kept and why.
- **Connected tools can be renamed.** Give each one a nickname in Settings → Connected Tools, or with `feeder setup <tool> --nickname "Work Claude"`, so you can tell your accounts apart at a glance.
- **Feeder's MCP connection can report its own health.** The new `connection_health` tool and `feeder://health` resource list the server version, the command-line link, which local agent tools are attached, and how many skills are in the hub.
- **The companion web page is stricter.** It refuses chunked request bodies and rejects malformed percent escapes instead of guessing what was meant.

## 0.5.17

- **A Skills tab.** See every skill your coding tools have installed in one place, grouped by the package it came from, like `emilkowalski/skills`. Open one to read it and its files.
- **Agents find the right skill faster.** When an agent describes its task, Feeder suggests the best-matching skills, and leaves out the ones that tool already has so it doesn't see them twice.
- **Skills → Activity** shows how your tools use skills: which tools connected, what they searched for, what came back, and which skills they loaded. Use **Clear Log** to start fresh.
- Home is now part of the Feed, so there's one less tab to switch between.
- The per-project Files view has been removed.

## 0.5.16

- Feed now frames the stream with vertical side dividers, a live activity summary at the top, full-row hover highlights, and always-visible Copy, Reply, and menu actions.
- Curator's model picker switches to a compact logo chip in narrow windows so the send button stays inside the composer.
- In-app update errors now tell you clearly when Feeder was replaced on disk while running, and local installs wait for Feeder to quit before replacing the app bundle.

## 0.5.15

- Library cards get their full-height two-tone artwork back: denser dot patterns, Rust keeps its checker, and each category keeps one consistent design.
- Card layouts stay compact, so the grid still shows plenty of notes at once.

## 0.5.14

- Library cards give titles more room and show the takeaway when a note has one. Breadcrumbs fit alongside the tabs in smaller windows.
- Open an update directly from its Needs You badge on Home. In Feed, Reply is easier to spot.
- Project actions for renaming and archiving moved to the bottom-left menu. Copy Context stays in the toolbar.
- Setup keeps its buttons visible while the tool list scrolls and confirms your first update when it arrives.
- Curator opens with a simpler chat screen. The proposal card shows the edit, and replies focus on evidence and open questions.

## 0.5.13

- Feeder preserves your custom agent guides and existing command line tools. Uninstall removes the unedited guides and command line links Feeder installed.
- The optional web companion requires a token when listening outside localhost.
- Feeder explains what connecting a tool changes and what Curator sends to the model provider. The README covers backup and restore.
- The welcome screen and empty states make it easier to connect a tool and post your first update.
- Agents can catch up on unread replies and open tasks, search the Library, and update project briefs and checklists through fewer Feeder tools.

## 0.5.12

- **A welcome screen for new installs.** Home walks you through connecting your coding tools, copying a prompt for your first update, and turning on Curator.
- **Helpful empty screens.** The Feed, Library, and Curator now say what to do next instead of sitting blank.
- **Feeder finds more of your tools.** It now looks where your terminal looks, plus common install folders, so Claude Code, OpenCode and others installed through npm, Homebrew, or their own installers show up. Use **Scan Again** in Settings or on Home after installing one.
- **Curator settings list the tools Feeder couldn't find**, so you can tell what's missing.
- The sidebar is a shade darker than the page, in both light and dark mode.
- Library card previews skip headings again, so they start with the note's first sentence.

## 0.5.11

- Fixed Feeder showing "Application Not Responding" in the Dock on macOS.
- Library notes ask before discarding unsaved edits, offer Undo after archiving a note, and sync sidebar search and new notes automatically.
- Curator keeps your scroll position cleanly across chats, preserves multi-turn retries, shows diff previews and categories on proposals, and prevents duplicate Apply, Dismiss, or Revert taps while saving.
- Feed and Quick Jump show image load errors with Show in Finder, let you reply from the Feed tab or jump to matched updates, hide Flag on queued or reviewed posts, and sort Before/After comparisons chronologically.
- Settings adds Command line tool setup under Connected Tools, retries tool disconnects accurately, and suppresses notification banners when you are already viewing that project.
- `feeder curator` adds `proposals`, `apply`, and `dismiss` subcommands, and agents can flag or write shared Library notes via MCP and the CLI.

## 0.5.10

- Library cards are wider and give titles two lines. Cards stay the same size across categories.
- Curator asks for a fresh proposal if the note changed before you approve it.
- Links to older project updates scroll to the right post.
- The web companion keeps your reply draft and shows an error if sending fails.

## 0.5.9

- **OpenCode can use Feeder tools in Curator.** Review flagged lessons, read Feed updates, and propose Library notes from the installed Mac app.
- **Update checks show a fresh result.** If Sparkle is already checking in the background, Feeder no longer repeats an earlier “up to date” message.
- **Removed the macOS menu bar companion.** Open Feeder from the Dock or Applications.

## 0.5.8

- **Propose & Approve cards in Curator chat.** Every Curator chat can now inspect your entire Library, open flagged lessons, and recent Feed updates, replies, and project briefs, and propose creating, updating, or archiving Library notes right inside chat. Each proposal renders as an inline card with the reason, a unified diff preview, and **Apply** / **Dismiss** buttons (switching to **Open** and **Revert** once applied).
- **Fixed OpenCode Curator tool loading.** OpenCode Curator sessions now declare Feeder's scoped Curator MCP server directly in the session config and disable inherited global MCP servers, preventing collisions with a user's global `feeder mcp` entry that previously left Curator with zero Library tools.
- **Notebook is now Library.** Renamed Notebook to **Library** across the top tab (`Home`, `Feed`, `Library`), breadcrumbs, search bar, Quick Jump (`⌘K`), Feed flag links, and Settings, while keeping `feeder library` / `feeder notebook` and `feeder://library/...` / `feeder://notebook/...` compatible.
- **One-click Curator actions and deeper lesson drafts.** Added **Check Recent Feed Updates** alongside **Review Flagged Lessons** on Curator's home screen, and updated the MCP instructions and `flag_knowledge` schema so coding agents keep Feed updates short (`Done / Why / Next`) while submitting full Markdown lesson drafts in `suggestion` whenever they learn a reusable fix or receive a correction.

## 0.5.7

- **Curator as its own top-level view.** Clicking the Curator orb now opens Curator on its own screen instead of inside Notebook. `Home`, `Feed`, and `Notebook` clear their active highlight while Curator is open, and Curator gets its own breadcrumb (`Curator`), chat search, `+ New Chat` action, and date-grouped chat history.
- **Predictable top-bar navigation.** Clicking **Home**, **Feed**, or **Notebook** now always takes you to that section's home screen (closing any open project, note, editor, or category filter), and clicking Notebook never lands in Curator.
- **Curator shortcuts and quick jump.** Added `⌘4` to open Curator, **Go to Curator** in Quick Jump (`⌘K`), `⌘F` to search chats inside Curator, `⌘\` to toggle Curator's sidebar, and `feeder://curator` deep links.

## 0.5.6

- **Faster launch and smoother scrolling.** Updated Rune UI for parallel macOS startup work and persistent icon mask caching across launches. Project update feeds now virtualize rows lazily like the main Feed, and layout callbacks skip unnecessary redraws when the window size hasn't changed.
- **Responsive image copy and cleaner orb transitions.** Copying non-PNG screenshots from the lightbox now runs off the UI thread so the window stays responsive. Opening a pulsing project from Home no longer clips its glow into a square during the transition.
- **Polish and reliability fixes.** Matched heading weight in the live Markdown editor to the app's type scale, fixed Title Case on Restart to Update, removed panic-prone unwraps in the Files view, added defensive guards for macOS notifications, and updated the About window privacy copy to cover Curator.

## 0.5.5

- **Curator for your Notebook.** Ask about anything in your Notebook or review flagged updates into durable notes with reviewable, revertible diffs. Pick your connected provider (Claude Code, Codex, OpenCode, or Antigravity), switch models or thinking levels mid-chat without losing the thread, and sign in directly from the app when a provider needs auth. Every model in the picker shows its service's logo on the left.
- **Notebook card grid with per-category duotones.** The Notebook index and category views now sit directly on the window background as a full-width responsive card grid (the white sheet appears when reading or editing a note). Each parent category generates its own unique monochromatic duotone dot pattern on the left of its cards so topics are scannable at a glance.
- **Simpler Notes & sidebar.** Removed per-row tags, kind chips, dividers, and the Helped button from the Notebook UI. Notes group cleanly under their parent category, and Curator chats group by date (Today, Yesterday, Previous 7 days) with a floating orb intro and a top-right orb toggle.
- **Cleaner Feed & consistent carousels.** Feed post headers now read `Project · icon · Agent · time` without branch pills or inline reply threads. Multi-image carousels lock to a consistent 16:10 frame with centered chevron controls, reliable slide loading, and click handling that doesn't accidentally open the lightbox.
- **OpenBot icon & Rune UI update.** Updates posted by OpenBot agents now show OpenBot's app icon instead of a generic initial, and the app is updated to the latest Rune UI.

## 0.5.1

- **Quieter callouts in the Notebook.** Notes, tips and warnings now sit in a plain outlined box with a small icon, instead of a thick coloured stripe down the side.

## 0.5.0

- **Multi-image & video carousels on updates.** Agents, the CLI (`feeder post -s ... -s ...`), and MCP (`post_update` with `screenshots`) can now attach up to 8 screenshots or clips to a single update. Update cards render an interactive carousel with arrows, a `1 / N` counter, and slide dots; Lightbox adds a bottom thumbnail filmstrip and compares slides within the same update first; Gallery displays every slide across updates; and `feeder serve` supports interactive carousels too.
- **Freeform Markdown notes in the Knowledge Library.** Creating a new note now opens directly onto a clean, borderless Notion/Obsidian-style Markdown canvas — just a large title, a single inline category picker, a slim formatting toolbar, live inline Markdown styling, smart list continuation, and a Write / Preview toggle. Existing structured pages migrate automatically into clean Markdown.
- **Rich Markdown reading with callouts & interactive checklists.** Notebook articles now render full GFM Markdown, syntax-highlighted code blocks, tables, Obsidian callouts (`> [!note]`, `[!tip]`, `[!warning]`, `[!important]`, `[!caution]`), and clickable task checkboxes that save straight back to SQLite.

## 0.4.2

- **Cleaner Needs you handling.** Open decision or blocker cards now include a one-click Dismiss button with Undo, answered cards show a quiet Answered pill instead of staying amber, and bare `Decision:` lines no longer cause false alarms. You can also clear flags with `feeder dismiss` or the new `dismiss_attention` MCP tool.
- **Scoped search & accurate Unread filter.** Pressing ⌘F inside a project filters that project's updates inline instead of switching tabs, and the Feed's Unread filter only shows updates newer than when you last opened each project.
- **Copy replies & safer drafts.** Human replies have a one-click Copy button, and reply, edit, or brief drafts are preserved if saving fails.
- **Deeper links & Notebook MCP resources.** Clicking notifications opens the exact update card (`feeder://project/<slug>/update/<id>`), `feeder://settings` opens Settings, and MCP clients can read `feeder://notebook` and `feeder://notebook/{id}` directly.
- **Menu bar & performance polish.** The menu bar companion now shares the exact Needs you rules with the app and polls SQLite off the main thread; the MCP server reuses its database connection; and the app skips reloading the Notebook on feed-only updates.
- **Local security hardening.** Secret scanning now protects updates, replies, and project briefs; data directories and config backups use restricted permissions; media imports reject symlinks and check file headers; and `feeder serve` enforces Host, Origin, size, and CSP guards.

## 0.4.1

- **A cleaner project page.** The header holds To-Do, Copy Context, Rename and Archive. Show in Finder and Pin are on the project's orb menu on Home, and Copy Context does what Copy Prompt did.
- **A simpler Notebook heading.** The page count and the line under the heading are gone.
- **Matching corners.** The Notebook's main pane now curves in line with the window's corner.
- **Buttons and menu items in Title Case**, such as Copy Context and Mark All Read.

## 0.4.0

- **A new icon.** Marbles fill the tile, like the orbs on Home.
- **A quieter menu bar item.** It shows a small marble icon, with a dot only when a project is waiting on your reply. Its menu lists each project once: waiting on you, working now, then recent.
- **Connect your tools from the start.** On first run, Connect Your Tools opens Settings right at Agents.
- **Feeder is open source.** The code, website and releases now live at github.com/mattjmdesign/feeder.
- **Notifications come from Feeder.** They show Feeder's name and icon, and clicking one opens the project. macOS asks once whether to allow them.
- **Disconnect a tool.** Settings → Agents has a Disconnect button for each tool, and Settings → Uninstall takes Feeder out of every tool at once.
- **Smoother and smaller.** Scrolling glides more naturally, text stays sharp while it moves, and the download is about a quarter smaller.
- **About Feeder** links to the website, the source code and what Feeder does with your data.

## 0.3.0

- **A shorter list of tools.** Settings → Agents now covers Claude Code, Claude Desktop, Codex, Cursor, Antigravity, T3 Code and OpenCode, each with its own logo. Gemini CLI and Windsurf are gone.
- **OpenCode's app counts.** Feeder now finds OpenCode when only its Mac app is installed.
- **Updates arrive sooner.** Feeder checks for a new version every hour instead of once a day.

## 0.2.0

- **Connect only the tools you use.** Settings → Agents lists the coding tools on your Mac, shows which ones already reach Feeder, and connects each with one button. Another tool can use the MCP config you copy from there.
- **Feeder updates itself.** When a new version is out, an icon appears in the corner. Read what changed, then restart to update.
- **One typeface.** Feeder uses the macOS system font everywhere, with fewer sizes and lighter headings.
- **A cleaner notebook.** The hashtag row is gone, list rows line up with the heading, and pages open with a plain Back link.
- **Steady toolbar.** The Home, Feed and Notebook tabs stay in the same place when you switch views.
