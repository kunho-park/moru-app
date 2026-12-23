<div align="center">

<img src="docs/images/icon.png" width="128" alt="">

# moru

Translate Minecraft modpacks and maps into any language.

[![Release](https://img.shields.io/github/v/release/kunho-park/moru-app?sort=semver)](https://github.com/kunho-park/moru-app/releases)
[![Downloads](https://img.shields.io/github/downloads/kunho-park/moru-app/total)](https://github.com/kunho-park/moru-app/releases)
[![License](https://img.shields.io/github/license/kunho-park/moru-app)](LICENSE)
[![Discord](https://img.shields.io/badge/Discord-moru-5865F2?logo=discord&logoColor=white)](https://discord.gg/UBkvjNgvYX)

**[Download](https://moru.gg/ko/download-app)** · [moru.gg](https://moru.gg) · [Discord](https://discord.gg/UBkvjNgvYX) · [한국어](README.ko.md)

</div>

<br>

![moru 2 after checking a modpack](docs/images/scan.png)

moru finds the text in a Minecraft modpack (mod language files, quest books, guide books, scripts, loot and structures),
translates it from any language into any other with the model you pick, and packs the result as a resource pack, plus an
overrides archive when the pack needs one. Ask in the chat ("translate this pack") or use the buttons. Finished translations
can go up on [moru.gg](https://moru.gg), where anyone can download them. A Java Edition map goes the same way and comes out as
a translated copy of the world.

## Install

- **Windows:** `moru_<version>_x64-setup.exe`. The installer isn't code-signed yet, so SmartScreen may stop it: choose
  *More info → Run anyway*.
- **macOS:** `moru_<version>_aarch64.dmg` for Apple Silicon, `moru_<version>_x64.dmg` for Intel. It isn't signed with an
  Apple developer ID, so macOS blocks the first launch: open System Settings → Privacy & Security and choose *Open Anyway*.
- **Linux:** build it from source (below).

Get them from the [download page](https://moru.gg/ko/download-app) or [Releases](https://github.com/kunho-park/moru-app/releases).
The app installs as *moru 2* and keeps itself current: it checks moru.gg at launch and every 6 hours, downloads a signed update
in the background and shows *Update · Restart* in the title bar. It never restarts while a translation, publication or apply
is running (*Update · Translating* …).

You need one model:

- an API key: OpenAI, Anthropic, Google Gemini, DeepSeek, xAI, Mistral, Groq, OpenRouter, Qwen, Kimi, GLM, MiniMax and more
- a ChatGPT plan, the free one included: *Continue with ChatGPT* or *Sign in with Codex*
- a Claude plan, through the [Claude Code](https://code.claude.com/docs/en/setup) on your computer
- a local runner: Ollama, LM Studio, vLLM, llama.cpp or LiteLLM
- any OpenAI-compatible server: *Custom server*, with its address and a key if it needs one

### Coming from moru 1.x

moru 1.x, the Electron app, is retired. Its last update, 1.6.0, adds a card that points to moru 2 and otherwise works as
before. moru 2 is a separate app and installs beside it:

- Jobs, settings and API keys stay with 1.x. Connect your provider again in moru 2.
- Translation memory comes over with *Toolbox → Import memory from moru v1*: pick 1.x's `tm.sqlite3`, under
  `%LOCALAPPDATA%\moru\moru` on Windows or `~/Library/Application Support/moru` on macOS. The old file isn't changed, and
  entries already in moru 2's memory stay.
- A pack you patched with 1.x keeps its translation: text already installed in the target language counts as translated,
  and when the pack updates, unchanged lines reuse the older instance's installed translation.
- 1.x's source is at the [`v1.4.0`](https://github.com/kunho-park/moru-app/tree/v1.4.0) tag.

## What it does

### First run and the workspace

First run has four steps: connect a provider, sign in to moru.gg with Discord (optional), choose models, and pick an
installed pack or the bundled example. Packs come from CurseForge, Modrinth, Prism and MultiMC; set a moved launcher's
instances folder in *Launcher folders*, or choose a folder by hand. Discord sign-in is for moru.gg, not for model access.

The workspace shows your jobs, a conversation with the actual preparation steps and worker replies, and a file-progress
panel. A pack picked from the launcher list or named in chat is checked right away. While a translation runs, lanes are named
after their mod or folder, and the panel shows the remaining time and lines per minute. You can pause or stop at any point,
including during preparation before the first model request; the finished part stays and *Resume* carries on.

Delete jobs from a job's ⋯ menu, or choose *Select* above the sidebar list to delete several at once. Only the job's own data
in the app goes; the modpack, exports you saved elsewhere, translation memory, glossaries and packs on moru.gg stay.

### Chat

With a chat model set, the conversation runs the workbench: it finds installed packs, attaches and checks one, looks for an
existing translation on moru.gg, estimates the cost, starts, pauses or resumes the translation, reads failed rows and the
glossary, proposes edits, replacements and retranslations in *Review*, runs AI review, adds glossary rules, opens windows with
their values filled, exports, publishes and asks you to choose. Each step shows as a card and uses the same commands as the
buttons. Paid model use and publishing still ask in the app's own dialog, which only you answer; proposals wait in *Review*
until you apply them. The model attaches only installed packs, never a path, and text from packs reaches it as data. Without
a chat model, `/` commands and a few fixed phrases such as `<pack> 번역해줘` do the same directly.

### Translating

- The scan reads mod jars in memory instead of unpacking them: on a 300-jar test pack (440 MiB), 1.4.0 took 5.6 s and left
  260 MB of unpacked files inside the modpack; moru 2 takes 0.05 s and writes nothing.
- Text already in the target language is kept per key, including active resource-pack overrides. Missing entries, blanks,
  source copies and clearly untranslated prose are translated.
- Formatting codes such as `%s`, `§a` and `$(item)` are taken out before translation and put back exactly.
- Before the first batch, the job settles the pack's own names: up to 3,000 candidates go to the term model 50 at a time, and
  the accepted terms become the job's term ledger. A name that labels many lines (`Better Blockz: …`) gets one rendering for
  the whole job. While translating, lanes ask the term agent when a name came back two ways or a row ignored a decided term;
  mismatched rows are fixed once before export. The *Terms* tab shows the questions and answers.
- Only Minecraft's own names for blocks, items, mobs, effects, enchantments and biomes reach the model as reference.
- A new job fetches moru.gg's settled glossary terms for its language pair; your own glossary entries win.
- When a pack updates, a new job reuses the earlier version's translation for every line whose source didn't change and
  sends only changed and new lines (*Reuse N earlier lines · Translate M changed*). The earlier translation comes from your
  finished job of another version, else moru.gg's latest pack for an older version, else the older instance's installed files.
- Once a pack is checked, the app asks moru.gg whether it is already translated into the target language. Only the pack's
  CurseForge id (or its launcher name), its version and the language are sent. A match replaces the start row with
  *On moru.gg · v1.11.0 · Files: 2 · Downloads: 1,234*; *Translate anyway* brings the start row back.
- A job can leave out mods or kinds of text (*translate it without Create*), and lines a mod or a resource pack already
  translates are never sent. A job remembers what it leaves out; put something back and only that is translated.
- *Settings → Translation* sets new jobs' defaults: concurrent requests, batch size, repair passes, names first, translation
  memory, speech level, term style and short-line batching (up to 60 short strings from one file per request). While a
  translation runs, *Concurrent n / [− m +]* changes the ceiling at once.
- *Settings → Models → Reasoning effort by model* sets a supported level per model; a resumed job keeps the level it started with.

### Models and spending

- **Connect:** *Continue with ChatGPT* uses [OpenAI's sign-in for local apps](https://developers.openai.com/siwc/token-sharing-open-source/sign-in).
  If OpenAI does not offer it to your account or workspace, *Sign in with Codex* connects the same plan, in the browser or with a code.
  Plan usage is quota, and reaching a limit never switches to API-key billing ([manage usage](https://chatgpt.com/settings/usage)).
  *Claude Code* runs the program installed on your computer, on the account it is signed in to; moru never sees that sign-in.
  A Claude plan pays within its limits, and moru waits for them to reset instead of spending beyond them. A Console or enterprise
  sign-in is billed per use: moru shows *Billed per use* with the organization's name. It translates and reviews but can't chat.
  Everything else, Claude's API included, connects with an API key. Chatting with a paid model asks once per model; revoke it
  under *Settings → Models → Allowed chat models*. Local models never ask.
- **Roles and presets:** chat, translation, terms, review, merging reviews and summaries each take a model.
  *Presets* (*Cheap · Balanced · Quality · Local only*, or *Save current roles*) fill every role from your connected
  providers, and the picker shows why a model can't take a role. Until you choose, the model moru suggests is
  preselected. *Chat compaction* is *Automatic (50% of window)* or *Custom*.
- **Fallbacks:** each role can have up to two, local only to local and cloud only to cloud. A fallback takes over when the
  primary is out of quota, rejects the key, no longer exists, or keeps refusing for 2 minutes. A paid fallback is used only
  when the question you answered names it.
- **Budget:** for API models with known prices, the app reserves the maximum cost before each attempt and settles at actual
  usage, billed failures included. Choose *As estimated* or a dollar amount under *Settings → Translation → Budget cap*. When
  the next call can't fit, the job pauses as *Budget reached*; *Resume* asks again with a new cap. A crash during a streaming
  call can leave its charge unrecorded, so the provider's bill is the real total.
  - **Unknown does not mean free.** If translation or term work can call an API model without rates (fallbacks included),
    a fixed cap blocks the start; *As estimated* names the model and asks whether to go on **without a total spending cap**.
  - Local models have no API charges. OpenRouter's [free variants](https://openrouter.ai/docs/guides/routing/model-variants/free)
    and [free router](https://openrouter.ai/docs/guides/routing/routers/free-router) count as free.
  - Anthropic and DeepSeek routes send the first batch alone so the prompt cache is written once, then fan out.
- **Limits:** a rate limit only slows a job down. A used-up plan window or daily quota pauses it, and it goes on by itself
  once the limit lifts, also after the app was closed, inside the budget and the parts you approved. Turn that off in the
  settings or for one job. *Out of credit* is different: API credit is separate from a subscription and needs a top-up.
- **Slow · Batch API:** with Anthropic or OpenAI API keys, the work can go through the provider's batch API at batch rates.
  A submission can take up to 24 hours. Pausing stops new submissions; batches already sent may still be billed, and *Resume*
  collects them. A submission whose reply was lost is looked up before anything is sent again.

### Review

*Review* starts from failed and flagged lines. A translation its file can't take, such as a guidebook page that lost a link,
counts as failed. Select rows to preview a replacement, apply a glossary change or ask the model for suggestions; apply all
or only the ones you want, and undo restores the previous text. AI review goes through every flagged line on one approval,
and the *Merge reviews* model joins its suggestions. They are kept in the job as they arrive: stop it or close the app, and
the next review sends only the lines that are left. *Retranslate N failed lines* on the completion card retranslates only
those lines and keeps the ones that pass validation. *Review → Unify names* picks one rendering per recurring name without a
model call. Issues appear in the app's language, with placeholders as the source writes them (`%1$s`).

### Export, apply and publish

- **Export:** the resource pack and, when needed, the overrides archive, named the way the game's resource-pack list shows
  them: `<pack> 한글패치 <version>.zip` and `… 덮어쓰기.zip` for Korean, the language's own name for other targets
  (`<pack> 日本語 <version>.zip`). *Bilingual* adds original-text variants and *Per-mod resource packs* an installable ZIP for
  each asset namespace. A finished job is saved automatically and rebuilt within seconds after review changes; a manual
  export opens its folder. A line or file that can't go in keeps its source text and is listed with the reason, and the rest
  is exported, applied and published without it.
- **Apply to instance:** the export window and the completion card put a finished translation straight into the instance it
  came from: the resource pack into `resourcepacks/`, enabled last in `options.txt`, the game's language switched to the
  target unless you untick it, and the overrides unpacked into the instance. Every file it would replace is copied into the
  job's app data first, with a SHA-256 before and after. *Undo* puts the originals back byte for byte and removes what it
  added; a file changed after applying stays as it is. Nothing is written while the game runs there (the app checks whether
  `logs/latest.log` is held open, and asks when it can't tell), and writes never leave the instance or pass through a link.
  The world datapack goes to a global loader's folder (OpenLoader, Paxi, Global Packs) when the pack has one, else into each
  world's `datapacks/`. While applied, scans, exports and publications read the instance as it was before.
- **Publish:** new installs publish validated translations and send supported reports; turn participation off in settings or
  uncheck publication for one job before starting it; that job sends nothing automatically, even after a pause or restart. Publishing sends the pack's name,
  version, Minecraft version and loader as the launcher records them; a folder with no pack name stays private until you
  rename the job. Lines that failed stay in the source language and show as *Kept in source: N*; only verified, installable
  files go up. After fixing a published translation, *Publish changes* adds a revision to the same moru.gg page. The tutorial
  and scripted jobs never publish.
- **Per-mod sharing:** signed in, publishing a pack also shares each mod's own resource pack, for mods identified on
  CurseForge from the launcher's records or the jar's fingerprint (looked up through moru.gg; only the number leaves your
  computer). The pack's receipt appears first and updates as mod sharing finishes.
- **Glossary proposals:** after a job is published, the recurring names the term agent decided and the terms you replaced in
  *Review* go to moru.gg's shared glossary as candidates. Turn it off with *Propose key terms to the shared glossary*.

### Text in a modpack

Mod language files, FTB Quests (legacy SNBT/NBT, 1.20 chapters, 1.21.1 locale tables), BetterQuesting, Heracles and Vault
Hunters quests, Patchouli and Tinkers' Construct books, GuideME guides (AE2 and its addons) and Oracle Index books (Oritech),
KubeJS display text, Origins, Puffish Skills, FancyMenu layouts, Darkhax Tips, advancements, `tellraw`/titles/bossbars, and
the text in loot tables and structure templates (item names and lore, books, signs, lecterns, named mobs) under both the 1.21
and the older folder names. IDs, commands and actions stay as they are; script text assembled at run time is listed for
manual review. Guide pages go into the guide's own language folder, tags and links untouched; a page the mod already ships
in your language stays as it is. Server text from a jar or zip goes into a translation datapack in
`overrides/moru-world-datapacks/`. Structures already generated keep their text.

Text a mod builds in Java can't be changed by any language file or resource pack. The scan reads each mod's classes for it
and shows *Text in code N · mods M*; with *Untranslatable reports* on and signed in, one short report per mod goes to
moru.gg, whose mod page shows the count.

### Text in a map

`/map` takes a world folder or the zip it is shared as. The text goes through the same glossary, checks and review as a
modpack's:

- signs, written books with their authors and book-and-quills, item names and lore wherever an item can be (chests, nested
  shulker boxes and bundles, item frames, mobs, villager trades, players' inventories), names of mobs and containers, text
  displays
- what commands show or name (`tellraw`, `title`, `bossbar`, `scoreboard`, `team`, `say`, `give`, `summon`, `setblock`, `data`,
  `dialog` …) in command blocks, command block minecarts and functions
- the map's data packs, its name, scoreboard and the names on the sidebar, boss bars and command storage
- its `resources.zip`: the language files, the text after the End, the credits, splashes and the description. A font of the map's
  own that lacks the letters of the translation gets the game's plain ones behind its own

A sentence in several colours is one line in review, with a mark where each piece begins (`Find the <2>Golden Key`). A
translation too long for its sign or page goes back to the model to be shortened. A name that commands look for, as in
`@e[name="Guide"]`, is translated in the commands too; when one of them can't follow, it stays in the source language and is
listed with the reason. So is the text of data packs the world has turned off. A line the map types out letter by letter is one
line in review, and the translation is typed out in as many steps, with the map's own pauses and sounds. Selectors, scores,
coordinates and IDs never change.

*Save as a world folder* or *Save as a ZIP* writes a **new** copy named after the map, in which every chunk without translated
text is byte for byte the original. The map itself is only read. It has to be closed in Minecraft and last saved by 1.2 or later;
Bedrock worlds can't be read.

A map's translation can go up on [moru.gg](https://moru.gg) too: the translated lines alone, never the map or its original text.
Whoever opens the same map gets it as a copy at once; for another version of the map, moru says how many lines fit and
translates only the rest.

### Pictures

- `/pictures` (beta): choose a static PNG, set text boxes by hand or let a vision model read them in one call, and save the
  result as a separate ZIP to enable above the original resource pack. Masked redraw is a separate, confirmed step. Both keep
  the original size and every pixel outside the chosen regions. Nothing is published to moru.gg.

### Toolbox and command line

*Toolbox* (or `/toolbox`) runs the `moru` command's operations from the app, with native file pickers and separate stdout
and diagnostics. On the command line:

- `moru translate path/to/modpack --target ko_kr --model …` translates; validated lines of the same language pair and
  glossary are reused (`--no-tm` skips the memory). A map's folder or zip works in its place, and the copy goes into `--out`,
  as a zip when that ends in `.zip`. A second model then reads the whole translation and corrects it: name one with
  `--review-model`, or read only the lines a check doubts (`--review flagged`) or none (`--review off`). A stopped job goes on
  with `moru translate --resume JOB`.
- `moru tm import-v1 [tm.sqlite3]` brings in 1.x's translation memory.
- `moru review JOB list --filter failed` shows the lines that need work; `replace` and `edit` preview, `apply` saves and
  `undo` reverts a batch; `moru review JOB --all` has a model read a finished translation from start to end;
  `moru review JOB export OUTPUT` writes installable archives.
- `moru publish JOB --name "Pack name"` uploads the reviewed files.

Every translation keeps a [`moru.lock`](docs/moru-lock.md): which line came from which original text, and whether a model,
translation memory or a person wrote it. It stays with the job and beside the exported archives, and goes to moru.gg as its
own file when you publish. Installable resource packs never contain it.

## Building

Rust (the version is pinned in `rust-toolchain.toml`) for the core and the `moru` command, [bun](https://bun.sh) for the UI.

```sh
cargo test
cargo run -p moru-cli -- golden check                           # compare with 1.4.0's recorded behaviour
cargo run --release -p moru-cli -- scan path/to/modpack --timings
cargo run -p moru-cli -- translate path/to/modpack --target ko_kr --model anthropic/claude-sonnet-4-5
cargo run -p moru-cli -- translate path/to/map.zip --target ko_kr --model claude-code/haiku   # the Claude Code installed here
(cd app && bun install && bun x tauri dev)                       # native workbench (bun run dev starts only the web UI)
```

```
crates/moru-core/   scanning, parsers, maps, placeholders, batching, validation, export, moru.lock
crates/moru-translate/  the translation lane: prompts, retries, pause and resume
crates/moru-cli/    the moru command
crates/moru-wasm/   shared map translations applied in the browser, on moru.gg
app/                native Tauri workbench with a Svelte UI
design/             colour and type tokens shared with moru.gg
golden/             what 1.4.0 produced for hundreds of inputs; the Rust tests compare against it
contracts/          web-api.yaml, the API between the app and moru.gg
```

## Bugs and pull requests

Open an [issue](https://github.com/kunho-park/moru-app/issues) or ask on [Discord](https://discord.gg/UBkvjNgvYX). The raw
error message and the modpack's name and version make a bug much quicker to find.

Before a pull request, run `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, and in `app/`
`bun run check` and `bun run test`.

## License

[MIT](LICENSE)
