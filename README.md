<div align="center">

<img src="docs/images/icon.png" width="128" alt="">

# moru

Translate Minecraft modpacks into any language.

[![Release](https://img.shields.io/github/v/release/kunho-park/moru-app?sort=semver)](https://github.com/kunho-park/moru-app/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/kunho-park/moru-app/total)](https://github.com/kunho-park/moru-app/releases)
[![License](https://img.shields.io/github/license/kunho-park/moru-app)](LICENSE)
[![Discord](https://img.shields.io/badge/Discord-moru-5865F2?logo=discord&logoColor=white)](https://discord.gg/UBkvjNgvYX)

**[Download](https://github.com/kunho-park/moru-app/releases/latest)** · [moru.gg](https://moru.gg) · [Discord](https://discord.gg/UBkvjNgvYX) · [한국어](README.ko.md)

</div>

<br>

![moru 1.4.0 after scanning a modpack](docs/images/scan.png)

moru finds the text in a modpack (mod language files, quest books, guide books, KubeJS item names), translates it with an
LLM and packs the result as a resource pack, plus an overrides archive when the pack needs one. Finished translations go up
on [moru.gg](https://moru.gg), where anyone can download them.

## Where things stand

- **1.4.0**, on the [Releases](https://github.com/kunho-park/moru-app/releases/latest) page, is the app you can install today.
  It translates English into Korean, Japanese and Chinese. Its source is under the
  [`v1.4.0`](https://github.com/kunho-park/moru-app/tree/v1.4.0) tag.
- **2.0.0-beta.1** ([pre-release](https://github.com/kunho-park/moru-app/releases)) is the first public build of main. It
  installs as *moru 2* beside 1.4.0, keeps its own settings and history, and updates itself to later betas.
- **main** is the next version, rewritten in Rust: any language into any language, driven from a chat ("translate this
  modpack"). Its scan reads mod jars in memory instead of unpacking them: on a 300-jar test pack (440 MiB), 1.4.0 takes 5.6 s
  and leaves 260 MB of unpacked files inside the modpack; main takes 0.05 s and writes nothing.

## Using 1.4.0

Windows gets an `.exe`, macOS an Apple Silicon `.dmg`. The macOS build isn't signed with an Apple developer ID, so macOS
blocks the first launch: open System Settings → Privacy & Security and choose Open Anyway. It also doesn't update itself;
grab new versions from Releases.

You need one model:

- an API key: OpenAI, Anthropic, Google Gemini, DeepSeek, xAI or OpenRouter
- a subscription you're already signed in to: Claude Code, Codex, Gemini CLI (Antigravity)
- a local server: Ollama, or anything OpenAI-compatible such as LM Studio or vLLM

You can also translate by hand without a model.

It picks up mod language files, FTB Quests, BetterQuesting, Heracles and Vault Hunters quests, Patchouli and Tinkers'
Construct books, KubeJS item names, Origins and Puffish Skills. Text a mod hard-codes in Java can't be changed through
language files at all, so moru lists it separately instead of pretending to translate it.

- Formatting codes such as `%s`, `§a` and `$(item)` are taken out before translation and put back exactly.
- A glossary and translation memory keep terms consistent, and community terms come down from moru.gg.
- When a modpack updates, lines whose English didn't change keep their translation; only changed and new lines are sent.
- Stop halfway and the finished part stays; resume later. Several modpacks can run from a queue.
- Review starts from failed and flagged lines; fix them by hand or translate them again.
- The output is a resource pack and an overrides archive (KubeJS, FTB Quests, config), the latter only when needed.
  A version with the original name next to each item name is one click away.
- Upload to moru.gg from the app, signed in with Discord or anonymously.

## Building main

Rust (the version is pinned in `rust-toolchain.toml`) for the core and the `moru` command, [bun](https://bun.sh) for the UI.

```sh
cargo test
cargo run -p moru-cli -- golden check                           # compare with 1.4.0's recorded behaviour
cargo run --release -p moru-cli -- scan path/to/modpack --timings
cargo run -p moru-cli -- translate path/to/modpack --target ko_kr --model anthropic/claude-sonnet-4-5
(cd app && bun install && bun x tauri dev)                       # native workbench (bun run dev starts only the web UI)
```

```
crates/moru-core/   scanning, parsers, placeholders, batching, validation, export, moru.lock
crates/moru-translate/  the translation lane: 1.4.0's prompts, retries, pause and resume
crates/moru-cli/    the moru command
app/                native Tauri workbench with a Svelte UI
design/             colour and type tokens shared with moru.gg
golden/             what 1.4.0 produced for hundreds of inputs; the Rust tests compare against it
contracts/          web-api.yaml, the API between the app and moru.gg
```

Every translation keeps a [`moru.lock`](docs/moru-lock.md): which line came from which original text, and whether a model,
translation memory or a person wrote it. It stays with the job and beside the exported archives, and goes to moru.gg as its own
file when you publish. Installable resource packs never contain it.

**Connect a model:** Open *Models* in the sidebar or *Connection method* during setup. **Continue with ChatGPT** uses [OpenAI's public sign-in for local apps](https://developers.openai.com/siwc/token-sharing-open-source/sign-in). Grant plan usage, then assign models from the connected account’s own catalog. [Manage usage](https://chatgpt.com/settings/usage); reaching a limit never switches to API-key billing. Claude connects with an Anthropic API key, like the other API providers. Chatting with a paid model asks once per model; revoke it under *Settings → Models → Allowed chat models*. Local models never ask. Discord sign-in is for moru.gg, not model access.

**Run CLI operations in the desktop:** Open *Toolbox* or enter `/toolbox` to search the 44 operations. Use native file pickers; view or save stdout and diagnostics separately. `auth login --no-browser` copies the official ChatGPT link for manual opening. Scripted jobs cannot silently resume on a paid provider or publish.

**Preview 0.1.3:** First run has four steps: connect a provider, sign in to moru.gg with Discord (optional), choose models, and pick an installed pack or the tutorial. Cancel a browser sign-in wait or close the account panel at any time. Use `/packs` or `Translate <pack name>` for CurseForge, Modrinth, Prism and MultiMC; set a moved launcher’s instances folder in *Launcher folders*. Existing Korean is preserved per key, including active resource-pack overrides. Missing entries, blanks, source copies and clearly untranslated English prose are eligible for translation.

The workspace shows your jobs, a conversation with actual preparation steps and worker replies, and a file-progress inspector. You can pause or stop during preparation, before the first model request. In *Review*, select rows to preview replacements, apply a glossary change or request model suggestions. Apply all or only the suggestions you want; undo restores the previous text.

With a chat model set, the conversation runs the workbench: it finds installed packs, attaches and checks one, looks for an existing translation on moru.gg, estimates the cost, starts, pauses or resumes the translation, reads failed rows and the glossary, proposes edits, replacements and retranslations in *Review*, runs AI review, adds glossary rules, opens windows with their values filled, exports, publishes and asks you to choose. Each step shows as a card in the conversation and uses the same commands as the buttons. Paid model use and publishing still ask in the app's own dialog, which only you answer; proposals wait in *Review* until you apply them. The model attaches only installed packs, never a path, and text from packs reaches it as data. Leaving the conversation or attaching another pack stops a message in progress. Without a chat model, `/` commands and a few fixed phrases such as `<pack> 번역해줘` do the same directly.

Manual export keeps the standard resource pack and overrides together whenever both are needed, along with `moru.lock`. Files and their folder are named the way the game's resource-pack list shows them: `<pack> 한글패치 <version>.zip` and `… 덮어쓰기.zip` for Korean, the language's own name for other targets (`<pack> 日本語 <version>.zip`). Check *Bilingual* to add the original-text variants or *Per-mod resource packs* to add an installable ZIP for each generated asset namespace. These choices do not change what a later, separately approved publication includes.

New installs default to publishing validated translations and contributing supported reports. Turn participation off in settings, or uncheck publication for one job before starting it. That job stays private after a pause or app restart: neither translations nor reports are sent automatically. Older jobs without recorded consent are private too. Tutorial and scripted jobs never publish; sending images to a paid model needs its own confirmation. Installed previews connect to `https://moru.gg`.

**Preview 0.1.4 — retry a completed job:** If 0.1.3 refused publication with `source files cannot be translated or installed`, keep the original instance folder and saved job, install the update, open the job in history and choose *Publish*. No new model calls are needed. Only verified, installable output is uploaded; the excluded file count stays on the local receipt. Partial patches carry a version-scoped flag instead of a pack-wide coverage percentage. Republishing does not replace the existing author’s description or changelog. A changed source still needs a new translation first.

**Preview 0.1.5 — translation speed and export:** Under *Settings → Models → Reasoning effort by model*, choose a supported level such as *Low* for Luna, and it saves right away. Roles sharing the same provider/model share that choice; the same name on another provider is independent. *Model default* leaves effort unspecified. A resumed translation keeps the choice it started with.

*Settings → General → Batch short lines* is enabled by default for new jobs. Up to 60 short independent strings from the same file can share one request. Long text and numbered continuations keep the standard packing policy; placeholder checks, missing-key handling and validation stay on. The completion summary distinguishes actual model calls from retained worker previews.

Manual export opens the new directory containing the files in the system file manager. The automatic export when a translation finishes does not. If the file manager fails to launch, the files are already saved; use the displayed path or *Open folder* to retry.

**Apply to instance:** The export window and the completion card put a finished translation straight into the instance it came from. The resource pack goes into `resourcepacks/` and last in `resourcePacks` in `options.txt`, above the mods' own text, and the game's language switches to the target unless you untick it; the overrides archive unpacks into the instance folder. The files are rebuilt from the instance as it is now, and applying stops if the pack's source changed since translating. Before anything is written, every file it would replace is copied into the job's app data, with a SHA-256 of each file before and after. *Undo* puts the originals back byte for byte and removes the files and folders it added; a file changed after applying (your own edit, a pack update) stays as it is, and `options.txt` only loses moru's entries. One job can be applied to an instance at a time. Nothing is written while the game runs there: the game keeps `logs/latest.log` open while it runs, so the app treats it as running when Windows refuses an exclusive open of that file, when an entry in `/proc/<pid>/fd` on Linux is that file (or a Java process works in the folder), or when `lsof` on macOS lists a process holding it. When it cannot tell (a played folder without a log), it asks whether the game is closed. Writes never leave the instance or pass through a link or junction. The overrides' world datapack goes where the game loads it: a global loader's folder (OpenLoader, Paxi, Global Packs) when the pack has one, else each world's `datapacks/` (worlds made later need it added by hand). While applied, scans, exports and publications that translate from the applied job's source language read the instance as it was before (replaced files from the backup, added files left out), so they give the same results as before applying; one from another source language reads the applied text as it is, and a file you changed after applying counts as the instance's own. An applied job can't be deleted until you undo it.

**Preview 0.1.6 — publishing without blockers, one name per job:** A completed job can be published even with failed or unfinished lines. Those lines stay in the source language and the publish panel and receipt show them as *Kept in source: N*. *Retranslate N failed lines* on the completion card retranslates only the failed lines, shows its progress, can be stopped, and saves the ones that pass validation; a paid model asks once with the line count and estimate. After fixing a published translation, *Publish changes* adds a new revision to the same moru.gg page.

Before the first batch, a name that labels many lines (`Better Blockz: …`) gets one rendering for the whole job (*Unify recurring names*), used by every batch, resumed run and retranslation. For a job translated earlier, *Review → Unify names* picks one rendering per name and applies it without a model call; undo works as usual. A glossary mismatch is kept as a warning and never blocks an edit.

Only Minecraft's own names for blocks, items, mobs, effects, enchantments and biomes reach the model as reference; its menu and option strings don't. Review changes rebuild the automatic export within seconds; a manual export stays as it was. Opening a job from 0.1.5 rebuilds its automatic export once, with the new names and no `moru.lock` inside the ZIPs.

Publishing sends the pack's name, version, Minecraft version and loader as the launcher records them (CurseForge, Modrinth, Prism/MultiMC), as 1.4.0 did. A folder with no pack name, such as a plain `.minecraft`, stays private.

A local model that publishes nothing starts translating without a question; otherwise one question shows the model, the lines to send, the estimate and where it will be published. A pack picked from the launcher list or named in chat is checked right away, and the list shows each pack's name, version and loader. While a translation runs, lanes are named after their mod or folder, the panel shows the remaining time and lines per minute, and *Review* opens once the run pauses, stops or finishes. Review issues appear in the app's language, with placeholders as the source writes them (`%1$s`).

**Preview 0.1.7 — tidy up and tune:** Delete jobs from a job's ⋯ menu, or choose *Select* above the sidebar list to delete several at once (a checkbox per group selects all of it). One question shows how many jobs by state, how many were published and their size; only the job's own data in the app goes — the modpack, exports you saved elsewhere, translation memory, glossaries and packs on moru.gg stay. A running job, or one another moru window is working on, can't be deleted.

*Settings → Translation* sets new jobs' defaults: concurrent requests (*Auto* keeps the adaptive behaviour), batch size and characters, repair passes, names first, translation memory, speech level, term style and short-line batching; untouched, a job runs exactly as before. Changed values show on the start row. While a translation runs, *Concurrent n / [− m +]* in the side panel changes the ceiling at once, and a resumed job keeps it. A new job also fetches moru.gg's settled glossary terms for its language pair (at most every 6 hours; your own glossary entries win, and a failed fetch never stops the job).

Like 1.4.0, a new job settles the pack's own names before the first batch: up to 3,000 candidates mined from the lines still to translate go to the term model (*Settings → Models → Terms*; empty uses the translation model) 50 at a time, and the accepted terms become version 1 of the job's term ledger and stay in your glossary as extracted terms. While translating, lanes ask the term agent when a name came back two ways, when an undecided name was read differently in two batches, or when a row ignored a decided term. It answers up to 20 questions per call, at most 30 calls per job; each answer raises the ledger version, and mismatched rows are fixed once before export. The *Terms* tab in the side panel shows the questions and answers, live and after the job; questions left unanswered show up as review warnings. Both steps can be turned off in *Settings → Translation*, and their calls are part of the start estimate.

**Preview 0.1.8 — chat that acts, updates that only translate what changed:** The chat model now runs the workbench (*Connect a model* above), *Apply to instance* installs a finished translation and undoes it (above), and a checked pack shows whether moru.gg already has it (below). When a pack updates, a new job first reuses the earlier version's translation for every line whose source didn't change, and sends only changed and new lines to the model; the start row reads *Reuse N earlier lines · Translate M changed*. The earlier translation comes from your finished job of another version, else the lock of moru.gg's latest pack for an older version, else, for packs translated with 1.4.0, the older instance's installed files. A reused line must pass the same checks as a new answer, and the names it uses bind the new lines. Turn it off under *Settings → Translation*. Text in loot tables and structures (book pages and titles, item names and lore, signs, lectern books, named mobs) now goes into the translation datapack (*Game text in main* below).

Once a pack is checked, the app asks moru.gg whether it is already translated into the target language. Only the pack's CurseForge id (or, without one, its launcher name), its version and the language are sent; no path, file, job or account. A translation made for the installed version takes the start row's place as *On moru.gg · v1.11.0 · Files: 2 · Downloads: 1,234*; one made for an older version reads *Earlier version's translation*. *Get* opens its page on moru.gg and *Translate anyway* brings the start row back. A site that is slow (5 s) or unreachable shows nothing. Turn it off under *Settings → Translation → Look for an existing translation on moru.gg*.

**Preview 0.1.9 — spending you set, fallbacks, updates, and sharing back:**

- **Budget:** For API models with known prices, the app reserves the maximum cost before each attempt and settles at actual usage, including billed failures. Choose *As estimated* or a dollar amount under *Settings → Translation → Budget cap*. A crash during a streaming call can leave its charge unrecorded; check the provider's bill for the actual total.
  - **Unknown does not mean free.** If translation or term work can call an API model without rates (including a fallback, e.g. `dashscope/qwen-plus`), a fixed dollar cap blocks start and resume before inference. With *As estimated*, the native question names the unpriced model and asks whether to proceed **without a total spending cap**. Any recorded cost or limit then covers only priced models.
  - With a reasoning level set, the estimate counts that level's thinking on each call of the model that has it, and still shows.
  - When the next call can't fit, the job pauses as *Budget reached* with spent / cap, the lines left and their estimate. *Resume* asks again with the new cap.
  - Local models do not incur API charges. ChatGPT plan usage is quota, not per-token billing; explicit [OpenRouter free variants](https://openrouter.ai/docs/guides/routing/model-variants/free) and its [free router](https://openrouter.ai/docs/guides/routing/routers/free-router) are distinct from APIs whose price is unknown.
  - Anthropic and DeepSeek routes send the first batch alone so the prompt cache is written once, then fan out.
- **Slow · Batch API:** Available for Anthropic and OpenAI API keys. The estimate uses the provider's batch rates, without assuming a prompt-cache discount. Each submission can take up to 24 hours.
  - Pausing stops new submissions without waiting for batches already with the provider. Those may still be billed; resume to collect their results.
  - If a submission loses its reply, the app looks for that submission before it sends the work again. If it still can't determine the outcome after 25 hours, it counts the reserved amount as spent.
  - Stop and delete request cancellation only for batches the app can identify as its own. The delete notice counts any batches that could not be cancelled.
- **Models:** Each role can have up to two fallbacks: local models fall back only to local ones, cloud only to cloud.
  - A fallback takes over when the primary is out of quota, rejects the key, no longer exists, or keeps refusing for 2 minutes. The run, the AI review card and *Retranslate* show *Fallback model · X*.
  - A paid fallback is used only when its question names it: the start question, the AI review question for review and merging, or the retranslate question. *Retranslate* uses the *Review* model's chain, else the job's own model and the fallbacks it started with.
  - *Presets* (*Cheap · Balanced · Quality · Local only*, or *Save current roles* under a name) fill every role from your connected providers. The model picker shows why a model can't take a role.
  - *Chat compaction* is *Automatic (50% of window)* or *Custom* in K tokens.
  - AI review checks up to 96 lines at a time in parallel parts of 24; the *Merge reviews* model joins their suggestions.
- **Updates:** Release builds check moru.gg at launch and every 6 hours, download a signed update in the background, and show *Update · Restart* in the title bar. They never restart while a translation, publication or apply is running (*Update · Translating* …). A beta is also offered later betas. Preview builds don't update themselves.
- **Glossary proposals:** After a job is published, the recurring names the term agent decided, and the terms you replaced in *Review*, go to moru.gg's shared glossary as candidates. Turn this off with *Propose key terms to the shared glossary* under participation. Term questions show moru.gg's contested candidates as evidence only.
- **Text in code:** The scan reads each mod's classes for display text built in Java, which no language file or resource pack can reach. The scan line shows *Text in code N · mods M*, and the completion card lists them per mod. With *Untranslatable reports* on and signed in, one short report per mod goes to moru.gg, whose mod page shows the count with its version.
- **Per-mod sharing:** Signed in, publishing a pack also shares each mod's own resource pack (*Also share each mod’s resource pack*).
  - Only mods identified on CurseForge are shared: from the launcher's records, else by the jar's CurseForge fingerprint looked up through moru.gg. Only the fingerprint number leaves your computer.
  - The publish question counts the mods. The pack receipt appears first and updates as mod sharing finishes. *No response* means the server may already have registered those packs; the app does not submit them again automatically.

`moru translate` reuses validated lines from the same language pair and glossary. `--no-tm` skips the memory.
To bring over 1.4.0's memory, run `moru tm import-v1` (or pass the path to `tm.sqlite3`). It reads the old file without changing it
and keeps existing entries in the new `memory.sqlite3`. The old file is under `%LOCALAPPDATA%\moru\moru` on Windows or
`~/Library/Application Support/moru` on macOS.

`moru review JOB list --filter failed` shows the lines that need work. `replace` and `edit` print a preview; `apply` saves the selected changes and `undo` reverts a batch. `moru review JOB export OUTPUT` writes installable archives, including a bilingual variant for short names. `moru publish JOB --name "Pack name"` uploads the reviewed files; failed or pending entries stay in the source language.

**Game text in main.** FTB Quests covers legacy per-object SNBT/NBT and external text, inline 1.20 chapters and 1.21.1 locale tables. FancyMenu v2/v3 layouts, Darkhax Tips, advancement display text, `tellraw`/titles/bossbars, and documented KubeJS display calls retain their original IDs, commands and actions. Loot tables and item modifiers (item names, lore and books from `set_name`, `set_lore`, the book functions, `set_components` and the old `set_nbt`) and structure templates (signs, books in lecterns and chests, item names, and entity names the game shows) are rewritten in place under both the 1.21 and the older folder names; every other byte stays. Dynamic script expressions stay in the source and appear in the scan’s manual-review list. For server text from a jar/zip, move the `moru-translation` folder from `overrides/moru-world-datapacks/` into the world’s `datapacks/` and enable it after the original. Structures already generated keep their text: translated buildings appear in newly generated chunks, and translated loot in chests opened afterwards.

**Separate, local-only operations:**
- `/world`: choose a closed Java save or extracted backup. Review sign faces, lectern pages, display entities and framed item names/lore; write only selected changes to a **new** complete save. Unknown/external chunks are reported and copied unchanged.
- `/pictures` (beta): choose an eligible static PNG. Set text boxes by hand without a model, or let a vision model read the text in one call; a paid model asks first. A local text box costs no additional call. Masked redraw is a separate step, one image edit per confirmation; it accepts up to 1024 px per side without scaling. Both modes keep the original dimensions and every pixel outside the approved regions. Save a separate ZIP and enable it above the original resource pack. No image or world is published to moru.gg. Use artwork you may modify and, for external models, may send to the selected provider.

## Bugs and pull requests

Open an [issue](https://github.com/kunho-park/moru-app/issues) or ask on [Discord](https://discord.gg/UBkvjNgvYX). The raw
error message and the modpack's name and version make a bug much quicker to find.

Before a pull request, run `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, and in `app/`
`bun run check` and `bun run test`.

## License

[MIT](LICENSE)
