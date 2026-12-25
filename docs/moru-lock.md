# moru.lock

A translation is more than the files it produces. To update it for a new modpack release, someone has
to know which lines were translated from which English text, and which were checked by a person.
`moru.lock` keeps exactly that, the way `Cargo.lock` or `bun.lock` keeps exactly which packages a
project uses.

moru keeps `moru.lock` with each translation job and writes it beside the packs it exports. A
published translation sends it to moru.gg as a file of its own, served at `/api/packs/{id}/lock`.
It never goes inside a resource pack or overrides archive of a modpack, where it would only add size,
and moru never writes it into the modpack folder.

When a translation is shared, each mod's own resource pack does have one inside, with the lines of
that mod only. Whoever has the mod in another version can tell from it which lines still fit. It
names neither the modpack nor the model.

## What it is for

- **Updating a pack.** When a modpack releases a new version, moru scans it and compares every line
  with the lock. Lines whose English didn't change keep their translation; changed lines are
  translated again, with the old translation offered as a hint; only new lines cost anything. The old
  modpack doesn't need to be on your disk any more.
- **Continuing someone else's pack.** A translation published from moru keeps its lock on moru.gg,
  so you can fetch it, point moru at the matching modpack and pick up where its author stopped.
- **Working together.** Two people translating the same pack can merge their locks. Lines a person
  reviewed or wrote by hand beat translation memory, which beats a model's first try. When both
  people worked from different releases of the same file, moru keeps the first lock's version and
  reports the file, so nothing is overwritten silently.

## What's inside

It is a JSON file. For each translated file it records a fingerprint of the original file, and for
each line the fingerprint of its English text, the translation, and where the translation came from:

```json
{
  "lockfileVersion": 1,
  "moru": "0.1.0",
  "source": "en_us",
  "target": "ko_kr",
  "modpack": {"curseforge":123456,"version":"1.2.0","name":"Example Pack"},
  "glossary": "7",
  "files": {
    "resourcepack/assets/create/lang/ko_kr.json": {
      "source": "3f2a9c1e5b7d0a84",
      "entries": {
        "block.create.cogwheel": ["9b1d4e7a2c3f6058","톱니바퀴","review"],
        "block.create.shaft": ["5e0c8a1f3b2d7946","축","model","anthropic/claude-sonnet-4-6"]
      }
    }
  }
}
```

- **Files** are named by where they end up in the export: `resourcepack/…` for files inside the
  resource pack, `overrides/…` for files copied over the modpack (configs, KubeJS, quests), always
  with the target language in the name.
- **Fingerprints** are 64-bit xxHash3 values in hex. The English text itself is never stored: the
  lock is public on moru.gg, and the original text belongs to the mod authors.
- **Where a line came from** is one of `model` (machine translation, with the model's maker and name),
  `tm` (reused from translation memory), `hand` (typed by a person) and `review` (checked by a
  reviewer).
- `modpack` and `glossary` are optional: the release the translation was made for and the version of
  the glossary it used.

The file is written the same way every time: files and lines in sorted order, each translated line
on a line of its own. The same translation always produces the same bytes, and a diff between two
versions shows exactly which lines changed.

A moru that finds a `lockfileVersion` it doesn't know refuses the file instead of guessing; update
moru to read it.

## Commands

```sh
moru lock show moru.lock                   # what a lock (or a folder holding one) contains
moru lock plan --lock moru.lock --entries scan.json   # how much a new scan can reuse
moru lock merge mine.lock theirs.lock -o moru.lock    # combine two people's work
```

`plan` takes the new scan as JSON, `{file: {key: English text}}`, and prints how many lines are
reused, changed, new and gone. `merge` exits with status 1 when it found conflicts, after writing
the merged lock with the first lock's side kept.
