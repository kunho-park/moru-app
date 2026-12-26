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

![A modpack being translated: how far it is, and lines as they are corrected](docs/images/work-en.webp)

Pick a modpack, press *Start translation*, play it in your language. moru finds the text in the pack (mod language files,
quest books, guide books, scripts, loot and structures), settles how its names are written, translates it, has a second model
read all of it against the original, and puts the result into the game. It can also go up on [moru.gg](https://moru.gg), where
anyone can download it. Java Edition maps go the same way and come out as a translated copy of the world.

From any language into any other. The app itself speaks English, Korean, Japanese and Chinese.

## How it goes

1. **Pick.** The modpacks you have in CurseForge, Modrinth, Prism and MultiMC are there when the app opens. A folder, a modpack
   ZIP or a map can be dropped anywhere on the window.
2. **Check.** If moru.gg already has this version in your language, take that one: free, in seconds. If an older version of the
   pack was translated, only its new and changed lines are left to do.
3. **Start.** One screen says how many lines, how long and how much: a sum the job never goes beyond, a part of your plan's
   limit, or nothing with a local model. *Balanced* has every line reviewed, *Quick* only the doubtful ones, and *Best quality*
   gives all of it to the strongest model.
4. **Close the window, if you like.** The job goes on behind the tray icon. When a limit is used up or the connection drops it
   waits and carries on by itself, also after a restart.
5. **Done.** The resource pack is in `resourcepacks/` and switched on, and the game's language is set. *Remove from game* puts
   every file back the way it was.

| | |
|---|---|
| ![Lines, time and price before the start](docs/images/start-en.webp) | ![A finished modpack with a few of its lines](docs/images/done-en.webp) |
| ![Modpacks from every launcher](docs/images/pick-en.webp) | ![One line in review, with the reason it was picked](docs/images/review-en.webp) |

## Install

- **Windows:** `moru_<version>_x64-setup.exe`. The installer isn't code-signed yet, so SmartScreen may stop it: choose
  *More info → Run anyway*.
- **macOS:** `moru_<version>_aarch64.dmg` for Apple Silicon, `moru_<version>_x64.dmg` for Intel. It isn't signed with an
  Apple developer ID, so macOS blocks the first launch: open System Settings → Privacy & Security and choose *Open Anyway*.
- **Linux:** build it from source (below).

Get them from the [download page](https://moru.gg/ko/download-app) or [Releases](https://github.com/kunho-park/moru-app/releases).
The app installs as *moru 2* and keeps itself current: signed updates are downloaded in the background and installed when you
restart it, never in the middle of a translation.

You need one AI. moru looks for what your computer already has and asks which to use:

- **a ChatGPT plan**, the free one included, through OpenAI's own sign-in
- **an API key:** OpenAI, Anthropic, Google Gemini, DeepSeek, xAI, Mistral, Groq, OpenRouter, Qwen, Kimi, GLM, MiniMax and more
- **a model on your computer:** Ollama, LM Studio, vLLM, llama.cpp or LiteLLM, or any OpenAI-compatible server

A moru.gg account isn't needed for any of it. Signing in with Discord puts your name on what you share.

### Coming from moru 1.x

moru 1.x, the Electron app, is retired; 1.6.0 was its last update. moru 2 is a separate app and installs beside it.

- Jobs, settings and API keys stay with 1.x. Connect your AI again in moru 2.
- Translation memory comes over with *Settings → Toolbox → Import memory from moru v1*: pick 1.x's `tm.sqlite3`, under
  `%LOCALAPPDATA%\moru\moru` on Windows or `~/Library/Application Support/moru` on macOS. The old file isn't changed.
- A pack you patched with 1.x keeps its translation: what is installed in your language counts as translated.
- 1.x's source is at the [`v1.4.0`](https://github.com/kunho-park/moru-app/tree/v1.4.0) tag.

## What makes the translation good

- **It knows what it translates.** Before the first line, moru reads the pack: its theme, who speaks in it and how. Lines are
  sent with the ones a player reads around them, a quest with its chapter, a tooltip with its item, a sign with its other three
  lines.
- **One name, one spelling.** Names are settled first and hold in every file: the item, the quest that asks for it, the book
  that explains it. Minecraft's own names and the ones mods already ship come first, then moru.gg's shared glossary; your own
  glossary beats them all.
- **Everything is read twice.** Reviewers read whole scenes against the original and correct meaning, names and tone. What they
  find is fixed in the job without asking you, and each correction can be seen and undone.
- **Codes stay whole.** `%s`, `§a`, `$(item)` and the like are taken out before translation and put back exactly. A translation
  its file can't take is never put into the game: that line keeps its original text and is listed.
- **What exists is kept.** Text a mod or a resource pack already has in your language isn't translated again. When a pack
  updates, unchanged lines keep their translation, also if someone else published it on moru.gg.

*Review lines* opens the ones worth a look, one at a time or as a table: edit, keep, translate again, change a term everywhere.
*Apply edited lines* brings what you changed into the game and onto moru.gg.

## What it costs

- The price on the start screen is a ceiling. moru reserves the most a call can cost before it sends it and settles at what was
  used, failed calls included. If the next one wouldn't fit, the job pauses and asks.
- A plan's limit is never turned into a bill. When it is used up, moru waits for it to open again, or goes on with another AI if
  you say so.
- An unknown price is called unknown, not free: a model without a price can't be started under a ceiling it couldn't keep.
- *Slow mode* sends the work through Anthropic's or OpenAI's batch API at about half the price. It can take up to a day.
- If the app is killed in the middle of a call, that call can be missing from the record. Your provider's bill is the last word.

## Sharing

With *Share on moru.gg* on, a finished translation goes up by itself: the resource pack, what belongs into the pack's folders, and
a [`moru.lock`](docs/moru-lock.md) that says which line came from which original. The pack's name, version, Minecraft version and
loader go along as the launcher records them. Each mod's own translation is shared too, for packs that use the mod elsewhere. A
folder without a pack name stays private until you name it, and a job you switched it off for sends nothing.

Of a map only the translated lines and the pictures with new lettering go up, never the map and never its original text.
Whoever has the same map gets a translated copy at once, in the app or on the map's page; with another version, moru says how
many lines fit and translates the rest.

## Text in a modpack

Mod language files, FTB Quests (legacy SNBT/NBT, 1.20 chapters, 1.21.1 locale tables), BetterQuesting, Heracles and Vault
Hunters quests, Patchouli and Tinkers' Construct books, GuideME guides (AE2 and its addons) and Oracle Index books (Oritech),
KubeJS display text, Origins, Puffish Skills, FancyMenu layouts, Darkhax Tips, advancements, `tellraw`/titles/bossbars, and
the text in loot tables and structure templates (item names and lore, books, signs, lecterns, named mobs) under both the 1.21
and the older folder names.

IDs, commands and actions stay as they are; script text put together at run time is listed for you to look at. Server text from a
jar or ZIP goes into a translation datapack, into a global loader's folder (OpenLoader, Paxi, Global Packs) when the pack has one,
else into each world's `datapacks/`. Structures that already stand in a world keep their text. Text a mod builds in its own code
can't be changed by any resource pack; moru finds it and says which mods have it.

The scan reads jars in memory and writes nothing into the modpack. Everything a finished translation replaces in the instance is
copied first, and nothing is written while the game runs.

## Text in a map

- signs, written books with their authors and book-and-quills, item names and lore wherever an item can be (chests, nested
  shulker boxes and bundles, item frames, mobs, villager trades, players' inventories), names of mobs and containers, text
  displays
- what commands show or name (`tellraw`, `title`, `bossbar`, `scoreboard`, `team`, `say`, `give`, `summon`, `setblock`, `data`,
  `dialog` …) in command blocks, command block minecarts and functions
- the map's data packs, its name, scoreboard and the names on the sidebar, boss bars and command storage
- its `resources.zip`: the language files, the text after the End, the credits, splashes and the description. A font of the map's
  own that lacks the letters of the translation gets the game's plain ones behind its own

moru follows which command block calls which function, so a dialogue is translated as one, in the order it is heard, and review
shows where in the map a line belongs. A sentence in several colours is one line, with a mark where each piece begins
(`Find the <2>Golden Key`). A line the map types out letter by letter is one line too, and the translation is typed out with the
map's own pauses and sounds. A translation too long for its sign or page is shortened by the model, and whoever edits a line in
review sees the sign, book page or chat line as the game will show it, with what would be cut off.

A name that commands look for, as in `@e[name="Guide"]`, is changed in the commands as well; when one of them can't follow, it
stays in the original language and is listed with the reason. Selectors, scores, coordinates and IDs never change.

For a map that keeps its text in language files, *Resource pack only* is enough: it goes over the untouched map, on a server too.

The copy is named after the map, and every chunk without translated text is byte for byte the original. The map itself is only
read. It has to be closed in Minecraft and last saved by 1.2 or later; Bedrock worlds can't be read.

## Pictures

Words painted into pictures are translated too: what hangs on a map's walls, a modpack's menu buttons, the drawings in guide
books. A model that sees reads them, they are translated and proofread with the other lines, and the new words are set where the
old ones were taken out, in a similar font, colour and slant. Logos, numbers and every other pixel stay. The fonts for a language
are fetched when they are first needed.

For a map they are in the copy, for a modpack in the resource pack and the files for its folders. Pictures of a modpack are mostly
somebody else's work, so they never go to moru.gg. The start screen can leave pictures out.

## Command line

- `moru translate path/to/modpack --target ko_kr --model …` translates a modpack, a map folder or a map ZIP. For a map the copy
  goes into `--out`, as a ZIP when that ends in `.zip`. A second model reads the whole translation and corrects it: name one with
  `--review-model`, or read only the lines a check doubts (`--review flagged`) or none (`--review off`). A stopped job goes on
  with `moru translate --resume JOB`.
- `moru review JOB list --filter failed` shows the lines that need work; `replace` and `edit` preview, `apply` saves and
  `undo` reverts a batch; `moru review JOB --all` has a model read a finished translation from start to end;
  `moru review JOB export OUTPUT` writes installable archives.
- `moru publish JOB --name "Pack name"` uploads the reviewed files.
- `moru tm import-v1 [tm.sqlite3]` brings in 1.x's translation memory.

*Settings → Toolbox* has the same in the app.

## Building

Rust (the version is pinned in `rust-toolchain.toml`) for the core and the `moru` command, [bun](https://bun.sh) for the UI.

```sh
cargo test
cargo run -p moru-cli -- golden check                           # compare with 1.4.0's recorded behaviour
cargo run --release -p moru-cli -- scan path/to/modpack --timings
cargo run -p moru-cli -- translate path/to/modpack --target ko_kr --model anthropic/claude-sonnet-4-5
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

## Special thanks

They shared their ideas while moru was being made and helped lay the foundations.

- [TheOnlyMann](https://github.com/TheOnlyMann), for map translation
- [StrawberrySushi_](https://github.com/Strawberry-Sushi), for modpack translation

## License

[MIT](LICENSE)
