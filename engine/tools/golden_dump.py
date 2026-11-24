"""Golden dump: v1's placeholder and batching behaviour as JSON cases.

moru-next ports the engine to Rust module by module (moru-next APP.md A3),
and the Rust tests compare against what THIS engine produces, byte for
byte. This tool writes those reference cases to ``golden/`` at the repo
root:

* ``placeholder.json`` — protect() results (protected text, tokens with
  literal, kind and code-point position, collapse report, placeholder-only
  flag, per-pattern counts) and restore() outcomes (restored text or the
  exact error message).
* ``batching.json`` — continuation_groups, dedup_entries, expand_aliases
  and pack_batches results.
* ``unicode_classes.json`` — the code points Python's ``re`` matches for
  the ``\\d``/``\\s``/``\\w`` classes and the IGNORECASE colour class, so
  the Rust port can prove its classes match exactly.

Inputs come from three places:

1. Every call the placeholder and batching unit tests make. The tests run
   in-process with the public functions wrapped to record their
   arguments, so a new test case becomes a golden case on the next dump
   without editing this file.
2. Every string of the fixture modpack (``engine/test/modpack``): the lang
   files — the jar's ``en_us.json`` read from the jar itself — and the
   Patchouli entry.
3. A short list of edge cases where Python's ``re`` and other regex
   engines are known to disagree (Unicode digits and whitespace, the
   Kelvin sign under IGNORECASE, ``$`` before a trailing newline).

Ordered mappings are written as ``[key, value]`` pairs because the files
are dumped with sorted keys. Output is deterministic; CI re-runs this tool
and fails when ``golden/`` changes.

Usage:
    cd engine && uv run python tools/golden_dump.py
"""

from __future__ import annotations

import contextlib
import hashlib
import json
import logging
import sys
import unicodedata
import zipfile
from importlib.metadata import version
from pathlib import Path
from typing import Any

import pytest

from moru_engine import batching, placeholder

ENGINE_DIR = Path(__file__).resolve().parent.parent
REPO_DIR = ENGINE_DIR.parent
GOLDEN_DIR = REPO_DIR / "golden"
FIXTURE_DIR = ENGINE_DIR / "test" / "modpack"
JAR_PATH = FIXTURE_DIR / "mods" / "testmod-1.0.0.jar"
JAR_LANG = "assets/testmod/lang/en_us.json"

PLACEHOLDER_TESTS = (
    "tests/test_placeholder_roundtrip.py",
    "tests/test_patchouli_placeholders.py",
)
BATCHING_TESTS = ("tests/test_batching.py", "tests/test_batching_dedup.py")

#: Inputs where Python's ``re`` semantics are easy to get wrong in a port.
EDGE_TEXTS = (
    "§Kx",  # KELVIN SIGN matches [k] under IGNORECASE
    "&\u212ax and &Kx",
    "%\u0661$s twice %\u0661$s",  # ARABIC-INDIC DIGIT ONE is \d
    "$(li\u0663)bullet",  # li\d? with a Unicode digit is a break
    "<a\x1chref=x>link</a>",  # U+001C is \s in Python, not in Unicode
    "<a\x85href=x>",
    "<a\u3000href=x>",
    "<tag\u00b2 a=b>",  # SUPERSCRIPT TWO is \w (No) in Python
    "<e\u0301x a=b>",  # a combining mark is NOT \w in Python
    "<x_y a=b>",
    "🍂 %s §a🍂§r {player}",  # astral characters before tokens
    "%s\n%s",
    "%%",
    "{{ARG}}",
    "${a}{b}",
    "${a{b}}",
    "<<b>>",
    "",
)

EDGE_RESTORES = (
    ("%s and %s", "{{ARG\u0662}} {{ARG\u0661}}"),  # \d in TOKEN_RE
    ("%s", "{{ARG}} {{X}}"),
    ("%s", "{{arg}}"),
    ("§6a §ab", "{{COLOR2}} {{COLOR1}}"),
)

EDGE_KEY_LISTS = (
    ["tip\u0663", "tip\u0664", "tip3"],  # Unicode ordinals sort by value
    ["a01", "a1", "a001"],  # equal ordinals tie-break on the key
    ["a99999999999999999999999", "a1", "a100000000000000000000"],
    ["line2\n", "line1"],  # Python's $ matches before a final newline
    ["a[1]", "a1", "a[2]", "a2", "a[x]"],
    ["2", "1", "x"],
)

#: (batch_size, max_batch_chars) variants run over every fixture list.
PACK_LIMITS = (
    (batching.DEFAULT_BATCH_SIZE, batching.DEFAULT_MAX_BATCH_CHARS),
    (2, batching.DEFAULT_MAX_BATCH_CHARS),
    (7, batching.DEFAULT_MAX_BATCH_CHARS),
    (batching.DEFAULT_BATCH_SIZE, 60),
    (5, 200),
)


def _pairs(mapping: Any) -> list[list[Any]]:
    return [[key, value] for key, value in mapping.items()]


class _Recorder:
    """Records the arguments of every call the unit tests make."""

    def __init__(self) -> None:
        self.texts: list[str] = []
        self.restores: list[tuple[str, str]] = []
        self.key_lists: list[list[str]] = []
        self.dedups: list[dict[str, str]] = []
        self.expands: list[tuple[dict[str, Any], dict[str, str]]] = []
        self.packs: list[tuple[dict[str, str], int, int]] = []
        self._undo: list[tuple[Any, str, Any]] = []

    def _patch(self, owner: Any, name: str, wrapper: Any) -> None:
        self._undo.append((owner, name, getattr(owner, name)))
        setattr(owner, name, wrapper)

    def install(self) -> None:
        protect = placeholder.PlaceholderProtector.protect
        restore = placeholder.ProtectedText.restore
        groups = batching.continuation_groups
        dedup = batching.dedup_entries
        expand = batching.expand_aliases
        pack = batching.pack_batches

        def protect_wrapper(self_: Any, text: str) -> Any:
            self.texts.append(text)
            return protect(self_, text)

        def restore_wrapper(self_: Any, translated: str) -> Any:
            self.restores.append((self_.original, translated))
            return restore(self_, translated)

        def groups_wrapper(keys: Any) -> Any:
            keys = list(keys)
            self.key_lists.append(keys)
            return groups(keys)

        def dedup_wrapper(entries: Any) -> Any:
            self.dedups.append(dict(entries))
            return dedup(entries)

        def expand_wrapper(results: Any, aliases: Any) -> Any:
            self.expands.append((json.loads(json.dumps(results)), dict(aliases)))
            return expand(results, aliases)

        def pack_wrapper(
            entries: Any,
            *,
            batch_size: int = batching.DEFAULT_BATCH_SIZE,
            max_batch_chars: int = batching.DEFAULT_MAX_BATCH_CHARS,
        ) -> Any:
            self.packs.append((dict(entries), batch_size, max_batch_chars))
            return pack(entries, batch_size=batch_size, max_batch_chars=max_batch_chars)

        self._patch(placeholder.PlaceholderProtector, "protect", protect_wrapper)
        self._patch(placeholder.ProtectedText, "restore", restore_wrapper)
        self._patch(batching, "continuation_groups", groups_wrapper)
        self._patch(batching, "dedup_entries", dedup_wrapper)
        self._patch(batching, "expand_aliases", expand_wrapper)
        self._patch(batching, "pack_batches", pack_wrapper)

    def uninstall(self) -> None:
        for owner, name, original in reversed(self._undo):
            setattr(owner, name, original)
        self._undo.clear()


def _run_unit_tests(recorder: _Recorder) -> None:
    recorder.install()
    try:
        with contextlib.redirect_stdout(sys.stderr):
            code = pytest.main(
                [
                    "-q",
                    "--no-header",
                    "-p",
                    "no:cacheprovider",
                    *(str(ENGINE_DIR / path) for path in PLACEHOLDER_TESTS),
                    *(str(ENGINE_DIR / path) for path in BATCHING_TESTS),
                ]
            )
    finally:
        recorder.uninstall()
    if code != 0:
        raise SystemExit(f"unit tests failed (exit {code}); golden not written")


def _fixture_lang_files() -> list[tuple[str, dict[str, str]]]:
    """Every fixture lang file as (label, ordered entries)."""
    files: list[tuple[str, dict[str, str]]] = []
    for path in sorted(FIXTURE_DIR.glob("kubejs/assets/*/lang/*.json")):
        label = path.relative_to(ENGINE_DIR).as_posix()
        files.append((label, json.loads(path.read_text(encoding="utf-8"))))
    with zipfile.ZipFile(JAR_PATH) as jar:
        entries = json.loads(jar.read(JAR_LANG).decode("utf-8"))
    files.append(
        (f"{JAR_PATH.relative_to(ENGINE_DIR).as_posix()}!/{JAR_LANG}", entries)
    )
    return files


def _json_strings(node: Any) -> list[str]:
    if isinstance(node, str):
        return [node]
    if isinstance(node, dict):
        return [s for value in node.values() for s in _json_strings(value)]
    if isinstance(node, list):
        return [s for value in node for s in _json_strings(value)]
    return []


def _fixture_texts(lang_files: list[tuple[str, dict[str, str]]]) -> list[str]:
    texts = [text for _, entries in lang_files for text in entries.values()]
    for path in sorted(FIXTURE_DIR.glob("patchouli_books/**/*.json")):
        texts.extend(_json_strings(json.loads(path.read_text(encoding="utf-8"))))
    return texts


def _unique[T](items: list[T]) -> list[T]:
    seen: list[T] = []
    keys: set[str] = set()
    for item in items:
        key = json.dumps(item, ensure_ascii=False, sort_keys=True)
        if key not in keys:
            keys.add(key)
            seen.append(item)
    return seen


# --- placeholder -----------------------------------------------------------


def _protect_case(text: str) -> dict[str, Any]:
    protector = placeholder.PlaceholderProtector()
    result = protector.protect(text)
    collapsed = result.collapsed_positional_arg()
    return {
        "text": text,
        "protected": result.protected,
        "placeholders": [
            {
                "original": p.original,
                "token": p.token,
                "kind": p.pattern_name,
                "position": p.position,
            }
            for p in result.placeholders
        ],
        "collapsed_positional_arg": list(collapsed) if collapsed else None,
        "is_only_placeholders": protector.is_only_placeholders(result),
        "count_placeholders": protector.count_placeholders(text),
    }


def _restore_case(text: str, translated: str) -> dict[str, Any]:
    protected = placeholder.PlaceholderProtector().protect(text)
    try:
        return {
            "text": text,
            "translated": translated,
            "result": protected.restore(translated),
            "error": None,
        }
    except placeholder.PlaceholderError as error:
        return {
            "text": text,
            "translated": translated,
            "result": None,
            "error": str(error),
        }


def _derived_translations(text: str) -> list[str]:
    """Simulated model outputs: kept, dropped, doubled, renumbered tokens."""
    protected = placeholder.PlaceholderProtector().protect(text)
    variants = [protected.protected]
    if protected.placeholders:
        token = protected.placeholders[-1].token
        variants.append(protected.protected.replace(token, "", 1))
        variants.append(protected.protected + token)
    collapsed = protected.collapsed_positional_arg()
    if collapsed is not None:
        token, _, occurrences = collapsed
        renumbered = protected.protected
        for index in range(occurrences, 0, -1):
            renumbered = renumbered.replace(token, f"{{{{ARG{index}}}}}", 1)
        variants.append(renumbered)
    return variants


def _placeholder_golden(
    recorder: _Recorder, fixture_texts: list[str]
) -> dict[str, Any]:
    texts = _unique([*recorder.texts, *fixture_texts, *EDGE_TEXTS])
    restores = _unique(
        [
            *[list(pair) for pair in recorder.restores],
            *[[text, t] for text in texts for t in _derived_translations(text)],
            *[list(pair) for pair in EDGE_RESTORES],
        ]
    )
    return {
        "protect": [_protect_case(text) for text in texts],
        "restore": [_restore_case(text, translated) for text, translated in restores],
    }


# --- batching --------------------------------------------------------------


def _synthetic_lists() -> list[dict[str, str]]:
    tip = "item.testmod.copper_wand.tooltip"
    run = {f"{tip}{i}": f"Line {i} of the wand's lore 🍂" for i in range(12, 0, -1)}
    quests = {f"quest.{i}.title": f"Objective {i % 3}" for i in range(65)}
    mixed = {
        "gui.a": "Health",
        f"{tip}2": "Regularly fires arrows at nearby",
        "gui.b": "Health",
        f"{tip}3": "enemies (Requires Arrows).",
        "gui.c": "Regularly fires arrows at nearby",
        "desc[1]": "second",
        "desc[0]": "first",
        "gui.d": "x" * 70,
    }
    edges = {key: f"v{index} 🍂🍂" for index, key in enumerate(sum(EDGE_KEY_LISTS, []))}
    return [run, quests, mixed, edges]


def _dedup_case(entries: dict[str, str]) -> dict[str, Any]:
    unique, aliases = batching.dedup_entries(entries)
    return {
        "entries": _pairs(entries),
        "unique": _pairs(unique),
        "aliases": _pairs(aliases),
    }


def _expand_case(results: dict[str, Any], aliases: dict[str, str]) -> dict[str, Any]:
    return {
        "results": _pairs(results),
        "aliases": _pairs(aliases),
        "expanded": _pairs(batching.expand_aliases(results, aliases)),
    }


def _pack_cases(packs: list[tuple[dict[str, str], int, int]]) -> list[dict[str, Any]]:
    """One case per entry list; each run is one (limits -> batches) pair.

    Batches are written as key lists: pack_batches copies every value from
    ``entries`` unchanged, so the keys say everything.
    """
    cases: dict[str, dict[str, Any]] = {}
    for entries, batch_size, max_chars in _unique([list(p) for p in packs]):
        key = json.dumps(_pairs(entries), ensure_ascii=False)
        case = cases.setdefault(key, {"entries": _pairs(entries), "runs": []})
        batches = batching.pack_batches(
            entries, batch_size=batch_size, max_batch_chars=max_chars
        )
        case["runs"].append(
            {
                "batch_size": batch_size,
                "max_batch_chars": max_chars,
                "batches": [list(batch) for batch in batches],
            }
        )
    return list(cases.values())


def _batching_golden(
    recorder: _Recorder, lang_files: list[tuple[str, dict[str, str]]]
) -> dict[str, Any]:
    protector = placeholder.PlaceholderProtector()
    lists: list[dict[str, str]] = []
    for _, entries in lang_files:
        lists.append(entries)
        # The pipeline dispatches PROTECTED text, so dedup keys on it.
        lists.append({k: protector.protect(v).protected for k, v in entries.items()})
    lists.extend(_synthetic_lists())

    key_lists = _unique(
        [*recorder.key_lists, *[list(e) for e in lists], *map(list, EDGE_KEY_LISTS)]
    )
    dedups = _unique([*recorder.dedups, *lists])

    expands: list[tuple[dict[str, Any], dict[str, str]]] = list(recorder.expands)
    for entries in lists:
        unique, aliases = batching.dedup_entries(entries)
        results = {key: f"번역:{text}" for key, text in unique.items()}
        expands.append((results, aliases))
        # A failed representative: its aliases must stay absent.
        if aliases:
            missing = next(iter(aliases.values()))
            expands.append(
                ({k: v for k, v in results.items() if k != missing}, aliases)
            )

    packs: list[tuple[dict[str, str], int, int]] = list(recorder.packs)
    for entries in lists:
        unique, _ = batching.dedup_entries(entries)
        for batch_size, max_chars in PACK_LIMITS:
            packs.append((entries, batch_size, max_chars))
            packs.append((unique, batch_size, max_chars))

    return {
        "continuation_groups": [
            {"keys": keys, "groups": batching.continuation_groups(keys)}
            for keys in key_lists
        ],
        "dedup": [_dedup_case(entries) for entries in dedups],
        "expand_aliases": [
            _expand_case(results, aliases)
            for results, aliases in _unique([list(e) for e in expands])
        ],
        "pack": _pack_cases(packs),
    }


# --- unicode classes -------------------------------------------------------


def _ranges(pattern: str, flags: int = 0) -> list[list[int]]:
    import re

    compiled = re.compile(pattern, flags)
    ranges: list[list[int]] = []
    start: int | None = None
    for code in range(0x110000 + 1):
        hit = (
            code <= 0x10FFFF
            and not 0xD800 <= code <= 0xDFFF
            and compiled.fullmatch(chr(code)) is not None
        )
        if hit and start is None:
            start = code
        elif not hit and start is not None:
            ranges.append([start, code - 1])
            start = None
    return ranges


def _unicode_golden() -> dict[str, Any]:
    import re

    return {
        "classes": {
            "digit": _ranges(r"\d"),
            "space": _ranges(r"\s"),
            "word": _ranges(r"\w"),
            "mc_color_ignorecase": _ranges(r"[0-9a-fk-or]", re.IGNORECASE),
        }
    }


# --- output ----------------------------------------------------------------


def _header() -> dict[str, str]:
    script = Path(__file__).resolve()
    return {
        "engine_version": version("moru-engine"),
        "generator": script.relative_to(REPO_DIR).as_posix(),
        "generator_sha256": hashlib.sha256(script.read_bytes()).hexdigest(),
        "unicode_version": unicodedata.unidata_version,
    }


def _write(name: str, body: dict[str, Any]) -> None:
    path = GOLDEN_DIR / name
    payload = {"header": _header(), **body}
    text = json.dumps(payload, ensure_ascii=False, indent=2, sort_keys=True) + "\n"
    path.write_text(text, encoding="utf-8", newline="\n")
    print(f"wrote {path.relative_to(REPO_DIR).as_posix()}")


def main() -> None:
    recorder = _Recorder()
    _run_unit_tests(recorder)
    lang_files = _fixture_lang_files()
    # Failing restore() cases are expected golden outcomes, not errors.
    logging.getLogger(placeholder.__name__).setLevel(logging.CRITICAL)
    GOLDEN_DIR.mkdir(exist_ok=True)
    _write(
        "placeholder.json", _placeholder_golden(recorder, _fixture_texts(lang_files))
    )
    _write("batching.json", _batching_golden(recorder, lang_files))
    _write("unicode_classes.json", _unicode_golden())


if __name__ == "__main__":
    main()
