"""Golden dump: v1's results as JSON cases for the Rust port.

The Rust core (``crates/moru-core``) is ported from this engine module by
module and has to reproduce what THIS engine produces, byte for byte. This
tool writes the reference cases to ``golden/`` at the repo root:

* ``placeholder.json`` — protect() results (protected text, tokens with
  literal, kind and code-point position, collapse report, placeholder-only
  flag, per-pattern counts) and restore() outcomes (restored text or the
  exact error message).
* ``batching.json`` — continuation_groups, dedup_entries, expand_aliases
  and pack_batches results.
* ``unicode_classes.json`` — the code points Python's ``re`` matches for
  the ``\\d``/``\\s``/``\\w`` classes and the IGNORECASE colour class.
* ``lang.json`` — lang JSON and ``.lang`` files parsed (entries or the
  exact error) and written back.
* ``scan.json`` — whole modpack scans (classification, pairing, extracted
  entries, the files the scan leaves on disk), the path rules behind them,
  and the Unicode case mappings and properties ``str`` methods use.
* ``validate.json`` — TranslationValidator, check_protected and
  strip_invented_formatting results.
* ``export.json`` — resource-pack/override generation (files written and
  zip contents) and its helpers.

Inputs come from four places:

1. Every call the relevant unit tests make. The tests run in-process with
   the public functions wrapped to record their arguments (for scans and
   exports, the directory tree they were handed), so a new test case
   becomes a golden case on the next dump without editing this file.
2. The fixture modpack (``engine/test/modpack``).
3. Edge cases where Python and Rust are known to disagree (Unicode digits,
   whitespace and case mapping, the Kelvin sign under IGNORECASE, ``$``
   before a trailing newline, ``json`` error messages).
4. Deterministic mutations of the lang edge cases.

Ordered mappings are written as ``[key, value]`` pairs because the files
are dumped with sorted keys. Output is deterministic; CI re-runs this tool
and fails when ``golden/`` changes.

Usage:
    cd engine && uv run python tools/golden_dump.py
"""

from __future__ import annotations

import asyncio
import base64
import contextlib
import hashlib
import io
import json
import logging
import os
import random
import re
import secrets
import shutil
import sys
import tempfile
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


def _case_key(item: Any) -> str:
    return json.dumps(
        item,
        ensure_ascii=False,
        sort_keys=True,
        default=lambda value: {"bytes": base64.b64encode(value).decode("ascii")},
    )


def _unique[T](items: list[T]) -> list[T]:
    seen: list[T] = []
    keys: set[str] = set()
    for item in items:
        key = _case_key(item)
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


# --- M2: lang files, scan, validation, export -------------------------------
#
# The scan, parser and export cases run on real directory trees. A tree is
# stored as a sorted list of entries ({"path", "dir"}, {"path", "text"},
# {"path", "base64"} or {"path", "zip": members}); zips the tests build are
# stored as their members so the golden file does not depend on the clock
# or the zlib build. Every case is replayed here on a fresh copy under a
# temporary root, exactly as the Rust check replays it.

M2_TESTS = (
    "tests/test_lang_parser.py",
    "tests/test_scanner_pack_roots.py",
    "tests/test_scanner_locale_boundaries.py",
    "tests/test_scanner_mod_blacklist.py",
    "tests/test_scanner_resource_overrides.py",
    "tests/test_output_generator.py",
    "tests/test_jar_data_loss.py",
    "tests/test_mcmeta_text.py",
    "tests/test_translator_module.py",
    "tests/test_source_side_validation.py",
    "tests/test_orchestrator.py",
    "tests/test_pipeline_e2e.py",
)

#: Recorded test trees larger than this are left out.
MAX_TREE_BYTES = 2_000_000

#: Absolute prefix for path-only cases; handlers match on absolute paths.
PATH_PREFIX = "/srv/modpack/"

_TEST_ROOT_RE = re.compile(r"^.*?/pytest-of-[^/]+/pytest-\d+/[^/]+/")


def _strip_test_root(path: str) -> str:
    """A pytest temp path with its run-specific root swapped for PATH_PREFIX."""
    return _TEST_ROOT_RE.sub(PATH_PREFIX, path)


def _blob(data: bytes) -> dict[str, str]:
    try:
        return {"text": data.decode("utf-8")}
    except UnicodeDecodeError:
        return {"base64": base64.b64encode(data).decode("ascii")}


def _blob_bytes(entry: dict[str, Any]) -> bytes:
    if "text" in entry:
        return entry["text"].encode("utf-8")
    return base64.b64decode(entry["base64"])


def _zip_members(data: bytes) -> list[dict[str, Any]] | None:
    """A zip's records (name, method, contents), or None if unreadable."""
    try:
        with zipfile.ZipFile(io.BytesIO(data)) as zf:
            members = [
                {"name": info.filename, "method": info.compress_type, **_blob(zf.read(info))}
                for info in zf.infolist()
            ]
    except Exception:  # noqa: BLE001 - any failure keeps the raw bytes
        return None
    if any(member["method"] not in (0, 8) for member in members):
        return None
    return members


def _snapshot(
    root: Path, *, raw_zips: bool = False, exclude: tuple[str, ...] = ()
) -> list[dict[str, Any]]:
    entries: list[dict[str, Any]] = []
    for dirpath, dirnames, filenames in os.walk(root):
        base = Path(dirpath)
        for name in dirnames:
            rel = (base / name).relative_to(root).as_posix()
            if not rel.startswith(exclude):
                entries.append({"path": rel, "dir": True})
        for name in filenames:
            path = base / name
            rel = path.relative_to(root).as_posix()
            if rel.startswith(exclude):
                continue
            data = path.read_bytes()
            members = (
                None
                if raw_zips or not name.lower().endswith((".zip", ".jar"))
                else _zip_members(data)
            )
            if members is not None:
                entries.append({"path": rel, "zip": members})
            else:
                entries.append({"path": rel, **_blob(data)})
    return sorted(entries, key=lambda entry: entry["path"])


def _tree_size(entries: list[dict[str, Any]]) -> int:
    return len(json.dumps(entries, ensure_ascii=False))


def _materialize(entries: list[dict[str, Any]], root: Path) -> None:
    root.mkdir(parents=True, exist_ok=True)
    for entry in entries:
        path = root / entry["path"]
        if entry.get("dir"):
            path.mkdir(parents=True, exist_ok=True)
            continue
        path.parent.mkdir(parents=True, exist_ok=True)
        if "zip" in entry:
            with zipfile.ZipFile(path, "w") as zf:
                for member in entry["zip"]:
                    info = zipfile.ZipInfo(member["name"], date_time=(1980, 1, 1, 0, 0, 0))
                    info.compress_type = member["method"]
                    zf.writestr(info, _blob_bytes(member))
        else:
            path.write_bytes(_blob_bytes(entry))


@contextlib.contextmanager
def _case_root() -> Any:
    """A temporary root whose name holds no locale-shaped chunk."""
    path = Path(tempfile.gettempdir()) / f"moru-golden-{secrets.token_hex(8)}"
    path.mkdir()
    try:
        yield path
    finally:
        shutil.rmtree(path, ignore_errors=True)


def _rel(path: Path | str, root: Path) -> str:
    try:
        return Path(path).relative_to(root).as_posix()
    except ValueError:
        return Path(path).as_posix()


class _M2Recorder:
    """Records the inputs the M2 tests hand to parsers, scans and checks."""

    def __init__(self) -> None:
        self.json_parses: list[bytes] = []
        self.json_dumps: list[tuple[bytes, dict[str, str]]] = []
        self.lang_parses: list[bytes] = []
        self.lang_dumps: list[tuple[bytes | None, dict[str, str]]] = []
        self.scans: list[dict[str, Any]] = []
        self.base_paths: list[str] = []
        self.locale_checks: list[tuple[str, str]] = []
        self.validations: list[dict[str, Any]] = []
        self.protected_checks: list[tuple[str, str | None]] = []
        self.strips: list[tuple[str, str]] = []
        self.generations: list[dict[str, Any]] = []
        self.widths: list[str] = []
        self.fits: list[str] = []
        self._undo: list[tuple[Any, str, Any]] = []

    def _patch(self, owner: Any, name: str, wrapper: Any) -> None:
        self._undo.append((owner, name, owner.__dict__[name]))
        setattr(owner, name, wrapper)

    def install(self) -> None:
        from moru_engine.dspy_modules import translator
        from moru_engine.output import generator, mcmeta_text
        from moru_engine.parsers import JSONParser, LangParser
        from moru_engine.scanner.modpack_scanner import ModpackScanner
        from moru_engine.validator import TranslationValidator

        json_parse, json_dump = JSONParser.parse, JSONParser.dump
        lang_parse, lang_dump = LangParser.parse, LangParser.dump
        scan = ModpackScanner.scan
        base_path = ModpackScanner._get_base_path
        has_locale = ModpackScanner.__dict__["_path_has_locale"].__func__
        validate = TranslationValidator.validate
        check, strip = translator.check_protected, translator.strip_invented_formatting
        generate = generator.OutputGenerator.generate
        width, fit = mcmeta_text.text_width, mcmeta_text.fit_description
        rec = self

        def read(path: Path) -> bytes | None:
            try:
                return Path(path).read_bytes()
            except OSError:
                return None

        async def json_parse_w(self_: Any) -> Any:
            data = read(self_.path)
            if data is not None:
                rec.json_parses.append(data)
            return await json_parse(self_)

        async def json_dump_w(self_: Any, data: Any) -> Any:
            original = read(self_.original_path or self_.path)
            if original is not None:
                rec.json_dumps.append((original, dict(data)))
            return await json_dump(self_, data)

        async def lang_parse_w(self_: Any) -> Any:
            data = read(self_.path)
            if data is not None:
                rec.lang_parses.append(data)
            return await lang_parse(self_)

        async def lang_dump_w(self_: Any, data: Any) -> Any:
            rec.lang_dumps.append((read(self_.original_path or self_.path), dict(data)))
            return await lang_dump(self_, data)

        async def scan_w(self_: Any, modpack_path: Path) -> Any:
            if Path(modpack_path).is_dir():
                tree = _snapshot(Path(modpack_path))
                if _tree_size(tree) <= MAX_TREE_BYTES:
                    rec.scans.append(
                        {
                            "tree": tree,
                            "source_locale": self_.source_locale,
                            "target_locale": self_.target_locale,
                            "mod_blacklist": sorted(self_.mod_blacklist),
                        }
                    )
            return await scan(self_, modpack_path)

        def base_path_w(self_: Any, file_path: str) -> str:
            rec.base_paths.append(_strip_test_root(file_path))
            return base_path(self_, file_path)

        def has_locale_w(cls: Any, path_lower: str, locale: str) -> bool:
            rec.locale_checks.append((_strip_test_root(path_lower), locale))
            return has_locale(cls, path_lower, locale)

        def validate_w(self_: Any, source: Any, translated: Any) -> Any:
            rec.validations.append(
                {
                    "source": dict(source),
                    "translated": dict(translated),
                    "glossary": _glossary_case(self_.glossary),
                }
            )
            return validate(self_, source, translated)

        def check_w(source: str, translated: str | None) -> Any:
            rec.protected_checks.append((source, translated))
            return check(source, translated)

        def strip_w(source: str, translated: str) -> Any:
            rec.strips.append((source, translated))
            return strip(source, translated)

        async def generate_w(self_: Any, files: Any) -> Any:
            rec._record_generation(self_.config, list(files))
            return await generate(self_, files)

        def width_w(text: str) -> int:
            rec.widths.append(text)
            return width(text)

        def fit_w(text: str, *args: Any, **kwargs: Any) -> str:
            if not args and not kwargs:
                rec.fits.append(text)
            return fit(text, *args, **kwargs)

        self._patch(JSONParser, "parse", json_parse_w)
        self._patch(JSONParser, "dump", json_dump_w)
        self._patch(LangParser, "parse", lang_parse_w)
        self._patch(LangParser, "dump", lang_dump_w)
        self._patch(ModpackScanner, "scan", scan_w)
        self._patch(ModpackScanner, "_get_base_path", base_path_w)
        self._patch(ModpackScanner, "_path_has_locale", classmethod(has_locale_w))
        self._patch(TranslationValidator, "validate", validate_w)
        self._patch(translator, "check_protected", check_w)
        self._patch(translator, "strip_invented_formatting", strip_w)
        self._patch(generator.OutputGenerator, "generate", generate_w)
        self._patch(mcmeta_text, "text_width", width_w)
        self._patch(mcmeta_text, "fit_description", fit_w)
        self._patch(generator, "fit_description", fit_w)

    def _record_generation(self, config: Any, files: list[Any]) -> None:
        paths = [config.modpack_root, config.output_dir, *(f.source_path for f in files)]
        root = Path(os.path.commonpath([str(Path(p).resolve()) for p in paths]))
        tmp = Path(tempfile.gettempdir()).resolve()
        if root == tmp or tmp not in root.parents:
            return
        # Only what generation reads or replaces: the modpack, the output
        # trees and the source files (tests keep unrelated databases nearby).
        keep = [
            _rel(Path(p).resolve(), root)
            for p in (config.modpack_root, config.output_dir, *(f.source_path for f in files))
        ]
        tree = [
            entry
            for entry in _snapshot(root)
            if any(k == "." or entry["path"] == k or entry["path"].startswith(k + "/") for k in keep)
        ]
        if _tree_size(tree) > MAX_TREE_BYTES:
            return
        self.generations.append(
            {
                "tree": tree,
                "config": {
                    "modpack_root": _rel(Path(config.modpack_root).resolve(), root),
                    "output_dir": _rel(Path(config.output_dir).resolve(), root),
                    "source_locale": config.source_locale,
                    "target_locale": config.target_locale,
                    "pack_format": config.pack_format,
                    "description": config.description,
                },
                "files": [
                    {
                        "source_path": _rel(Path(f.source_path).resolve(), root),
                        "fresh": _pairs(f.fresh),
                        "full": _pairs(f.full),
                        "namespace": f.namespace,
                    }
                    for f in files
                ],
            }
        )

    def uninstall(self) -> None:
        for owner, name, original in reversed(self._undo):
            setattr(owner, name, original)
        self._undo.clear()


def _glossary_case(glossary: Any) -> dict[str, Any] | None:
    if glossary is None:
        return None
    return {
        "term_rules": [
            {"term_ko": rule.term_ko, "aliases": list(rule.aliases)}
            for rule in glossary.term_rules
        ],
        "proper_noun_rules": [
            {
                "source_like": rule.source_like,
                "preferred_ko": rule.preferred_ko,
                "aliases": list(rule.aliases),
            }
            for rule in glossary.proper_noun_rules
        ],
    }


def _run_m2_tests(recorder: _M2Recorder) -> None:
    recorder.install()
    try:
        with contextlib.redirect_stdout(sys.stderr):
            code = pytest.main(
                [
                    "-q",
                    "--no-header",
                    "-p",
                    "no:cacheprovider",
                    *(str(ENGINE_DIR / path) for path in M2_TESTS),
                ]
            )
    finally:
        recorder.uninstall()
    if code != 0:
        raise SystemExit(f"M2 tests failed (exit {code}); golden not written")


def _sorted_unique(items: list[Any]) -> list[Any]:
    """Order-free recordings (concurrent tests) sorted for a stable file."""
    return sorted(
        _unique(items), key=_case_key
    )


# --- lang files ----------------------------------------------------------------

JSON_EDGE_TEXTS = (
    '{"a": "x", "b": {"c": "y", "d": ["p", {"q": "r"}, 3, null]}, "n": 1.5}',
    '{"_comment": "x", "a._b": "y", "tab_all": "z", "m": {"_meta": {"x": "y"}}}',
    '{"a": "x",}',
    '{\n  "a": "x", // tail\n  // whole line\n  "b": "http://example.com"\n}',
    '{\n\t"a":\t"x\ty"\n}',
    '["a", "b"]',
    '"just a string"',
    "42",
    '{"a": 1, "a": "dup", "b": "x", "a": "last"}',
    '{"big": 123456789012345678901234567890, "neg": -0, "f": 1e400, "nan": NaN, "s": "v"}',
    '{"esc": "\\u00e9\\n\\"\\\\\\/\\b\\f\\r\\t", "pair": "\\ud83c\\udf42"}',
    '\ufeff{"bom": "x"}',
    '{"a": "x"} extra',
    '{"a": "x" "b": "y"}',
    "{'a': 'x'}",
    '{"a": "line\nbreak"}',
    "",
    "   \n  ",
    '{"a": [1, 2,], "b": {"c": "d",},}',
    '{"url": "a//b", "x": "y" /* block */}',
    '{"a":"x"}\r\n// trailing comment\r\n',
    '{"a": "x" // comment\r"b": "y"}',
    '{"a": "\\x41"}',
    '{"a": "\\u12"}',
    '{"a": "unterminated',
    '{"a": tru}',
    '{"a": -}',
    '{"a": 01}',
    '{"a": 1.}',
    '{"a": .5}',
    '{"a": 1e}',
    '{"": "empty key", " ": "space key"}',
    '{"a": {"b": {"c": {"d": "deep"}}}}',
    '{"🍂": "astral", "k": "🍂 %s §a{player}"}',
)

LANG_EDGE_TEXTS = (
    "key=value\nother = spaced value \n",
    "# comment\n\n  # indented comment\nkey=a=b=c\nnoequals\n=empty key\n",
    "#PARSE_ESCAPES\nmsg=Line\\nTwo \\u00e9 \\t tab\nquote=Say \\\"hi\\\"\nbad=\\q\nraw=a\"b\n",
    "#parse_escapes\nmsg=Line\\nTwo\n",
    "  #PARSE_ESCAPES  \nmsg=a\\u0041\n",
    "msg=Line\\nTwo\n#PARSE_ESCAPES",
    "_comment=note\ntooltip._x=hidden\nkeep.me=yes\n",
    "a=1\r\nb=2\rc=3\x0bd=4\x0ce=5\x1cf=6\u2028g=7\u0085h=8\n",
    "dup=first\ndup=second\n",
    "tab=\tvalue\t\nctrl=a\x01b\n",
    "#PARSE_ESCAPES\nctrl=a\tb\nsur=\\ud83c\\udf42\n",
    "\ufeffbom.key=value\n",
    "",
)

FUZZ_ALPHABET = '{}[]",:/\\\n\r\t 01-eE.+uN_#=ab\u00e9🍂'


def _fuzz(seeds: list[str], count: int, salt: int) -> list[str]:
    rng = random.Random(20261124 + salt)
    out: list[str] = []
    for _ in range(count):
        text = rng.choice(seeds)
        for _ in range(rng.randint(1, 3)):
            op = rng.randrange(3)
            at = rng.randint(0, len(text))
            if op == 0:
                text = text[:at] + rng.choice(FUZZ_ALPHABET) + text[at:]
            elif op == 1 and text:
                text = text[:at] + text[at + 1 :]
            else:
                end = min(len(text), at + rng.randint(1, 6))
                text = text[:at] + text[at:end] * 2 + text[end:]
        out.append(text)
    return out


INVALID_UTF8 = (
    b'{"a": "\xff\xfe broken", "b": "\xed\xa0\x80 surrogate", "c": "\xf0\x90\x80 cut"}',
    b"key=caf\xc3 \xe9\nok=fine\n",
)


def _has_surrogate(value: Any) -> bool:
    """Lone surrogates: valid in a Python str, impossible in a Rust one."""
    if isinstance(value, str):
        return any(0xD800 <= ord(c) <= 0xDFFF for c in value)
    if isinstance(value, dict):
        return any(_has_surrogate(k) or _has_surrogate(v) for k, v in value.items())
    if isinstance(value, (list, tuple)):
        return any(_has_surrogate(v) for v in value)
    return False


def _parse_case(parser_cls: Any, data: bytes, suffix: str) -> dict[str, Any] | None:
    from moru_engine.parsers import ParseError

    with _case_root() as root:
        path = root / f"en_us{suffix}"
        path.write_bytes(data)
        try:
            result = asyncio.run(parser_cls(path).parse())
        except ParseError as error:
            prefix = f"Failed to parse {path}: "
            message = str(error)
            return {
                "input": _blob(data),
                "result": None,
                "error": message[len(prefix) :] if message.startswith(prefix) else message,
            }
    if _has_surrogate(result):
        return None
    return {"input": _blob(data), "result": _pairs(result), "error": None}


def _dump_case(
    parser_cls: Any, original: bytes | None, data: dict[str, str], suffix: str
) -> dict[str, Any] | None:
    with _case_root() as root:
        source = root / f"en_us{suffix}"
        if original is not None:
            source.write_bytes(original)
        out = root / f"ko_kr{suffix}"
        try:
            asyncio.run(parser_cls(out, original_path=source).dump(data))
        except UnicodeEncodeError:
            return None
        output = out.read_bytes()
    return {
        "original": None if original is None else _blob(original),
        "data": _pairs(data),
        "output": _blob(output),
    }


def _kept(cases: list[dict[str, Any] | None], label: str) -> list[dict[str, Any]]:
    kept = [case for case in cases if case is not None]
    if len(kept) != len(cases):
        print(f"{label}: {len(cases) - len(kept)} lone-surrogate cases left out", file=sys.stderr)
    return kept


def _lang_golden(recorder: _M2Recorder, fixture_files: list[tuple[str, bytes]]) -> dict[str, Any]:
    from moru_engine.parsers import JSONParser, LangParser

    fixture_json = [data for name, data in fixture_files if name.endswith(".json")]
    json_seeds = [*JSON_EDGE_TEXTS, *(d.decode("utf-8") for d in fixture_json)]
    json_inputs = _unique(
        [
            *sorted(_unique(recorder.json_parses)),
            *fixture_json,
            *(text.encode("utf-8") for text in JSON_EDGE_TEXTS),
            INVALID_UTF8[0],
            *(text.encode("utf-8") for text in _fuzz(json_seeds, 400, 0)),
        ]
    )
    lang_inputs = _unique(
        [
            *sorted(_unique(recorder.lang_parses)),
            *(text.encode("utf-8") for text in LANG_EDGE_TEXTS),
            INVALID_UTF8[1],
            *(text.encode("utf-8") for text in _fuzz(list(LANG_EDGE_TEXTS), 300, 1)),
        ]
    )
    translated = {
        "a": "가",
        "b.c": "줄\n바꿈 \"따옴표\" \\ 역슬래시",
        "b.d[1].q": "🍂 %s",
        "missing": "없음",
        "_comment": "주석",
        "k": "탭\t제어\x01",
        "msg": "첫 줄\n둘째 줄\r끝",
        "key": "값",
    }
    json_dumps = [
        *_sorted_unique([[original, data] for original, data in recorder.json_dumps]),
        *[[text.encode("utf-8"), translated] for text in JSON_EDGE_TEXTS],
        *[[data, {k: f"번역:{v}" for k, v in json.loads(data).items()}] for data in fixture_json],
    ]
    lang_dumps = [
        *_sorted_unique([[original, data] for original, data in recorder.lang_dumps]),
        *[[text.encode("utf-8"), translated] for text in LANG_EDGE_TEXTS],
        [None, translated],
    ]
    return {
        "json_parse": _kept([_parse_case(JSONParser, data, ".json") for data in json_inputs], "json_parse"),
        "json_dump": _kept(
            [_dump_case(JSONParser, original, data, ".json") for original, data in _unique(json_dumps)],
            "json_dump",
        ),
        "lang_parse": _kept([_parse_case(LangParser, data, ".lang") for data in lang_inputs], "lang_parse"),
        "lang_dump": _kept(
            [_dump_case(LangParser, original, data, ".lang") for original, data in _unique(lang_dumps)],
            "lang_dump",
        ),
    }


# --- scan ------------------------------------------------------------------------


def _zip_entry(path: str, members: list[tuple[str, str]], method: int = 8) -> dict[str, Any]:
    return {
        "path": path,
        "zip": [{"name": name, "method": method, "text": text} for name, text in members],
    }


def _text(path: str, text: str) -> dict[str, Any]:
    return {"path": path, "text": text}


def _kitchen_sink_tree() -> list[dict[str, Any]]:
    """One modpack exercising every scan pass, handler and pairing rule."""
    lang = '{"item.x.thing": "Thing", "item.x.other": "Other %s"}'
    legacy = "#PARSE_ESCAPES\nitem.leg.name=Legacy\\nItem\n"
    entries = [
        _text("config/mymod/en_us.json", lang),
        _text("config/mymod/ko_kr.json", '{"item.x.thing": "물건"}'),
        _text("config/mymod/settings.json", '{"a": "b"}'),
        _text("config/foo_en_us.json", lang),
        _text("config/foo_ko_kr.json", lang),
        _text("config/quests/tako_kraken.json", lang),
        _text("config/lang/en_us.lang", legacy),
        _text("config/the_vault/quest/main.json", '{"quests": [{"name": "Q"}]}'),
        _text("config/the_vault/quest/notes.txt", "x"),
        _text("config/ftbquests/quests/chapters/act_ii.snbt", "{ title: \"A\" }"),
        _text("config/ftbquests/quests/chapters/act_iv.snbt", "{ title: \"B\" }"),
        _text("config/ftbquests/quests/lang/en_us/chapters/c.json5", "{title: 'C'}"),
        _text("config/ftbquests/quests/lang/ko_kr/chapters/c.json5", "{title: 'ㄷ'}"),
        _text("config/ftbquests/quests/data.txt", "x"),
        _text("config/betterquesting/DefaultQuests.json", '{"q": "x"}'),
        _text("config/heracles/quests/q.json", '{"title": "T"}'),
        _text("config/.hidden/en_us.json", lang),
        _text("config/visible/.en_us.json", lang),
        _text("kubejs/assets/kjs/lang/en_us.json", lang),
        _text("kubejs/assets/kjs/lang/ko_kr.json", '{"item.x.thing": "물건"}'),
        _text("kubejs/assets/kjs/lang/ja_jp.json", lang),
        _text("kubejs/assets/kjs/lang/EN_US.json", lang),
        _text("kubejs/startup_scripts/items.js", 'event.create("x").displayName("X")'),
        _text("kubejs/server_scripts/a.ts", "x"),
        _text("kubejs/data/kjs/origins/powers/fly.json", '{"name": "Fly"}'),
        _text("kubejs/assets/kjs/textures/powers/icon.png", "png"),
        _text("patchouli_books/guide/en_us/entries/a.json", '{"name": "A", "pages": []}'),
        _text("patchouli_books/guide/ko_kr/entries/a.json", '{"name": "가"}'),
        _text("patchouli_books/guide/book.json", '{"name": "Guide"}'),
        _text("patchouli_books/guide/zh_cn/entries/a.json", '{"name": "A"}'),
        _text("resourcepacks/Loose/assets/rp/lang/en_us.json", lang),
        _text("resourcepacks/Loose/pack.mcmeta", '{"pack": {"pack_format": 15}}'),
        _zip_entry(
            "resourcepacks/Zipped.zip",
            [("assets/rpz/lang/en_us.json", lang), ("assets/rpz/lang/ko_kr.json", lang)],
        ),
        _zip_entry("openloader/resources/OL.zip", [("assets/olz/lang/en_us.lang", legacy)], 0),
        {"path": "paxi/resourcepacks/Broken.zip", "text": "not a zip"},
        _text("datapacks/dp/data/dpn/puffish_skills/categories/combat/category.json", '{"title": "C"}'),
        _text("datapacks/dp/data/dpn/puffish_skills/categories/combat/other.json", '{"title": "C"}'),
        _text("openloader/data/dp2/data/x/tconstruct/book/a.json", '{"text": "T"}'),
        _text("resources/betterquesting/lang/en_US.lang", legacy),
        _text("resources/betterquesting/lang/ko_KR.lang", legacy),
        _text("resources/mymod/lang/en_us.lang", legacy),
        _zip_entry(
            "mods/testmod-1.0.0-forge.jar",
            [
                ("META-INF/mods.toml", '[[mods]]\nmodId="testmod"\n'),
                ("assets/testmod/lang/en_us.json", lang),
                ("assets/testmod/lang/ko_kr.json", '{"item.x.thing": "물건"}'),
                ("assets/testmod/lang/en_us.json", '{"item.x.thing": "Second copy"}'),
                ("assets/testmod/patchouli_books/b/en_us/x.json", '{"name": "N"}'),
                ("data/testmod/recipes/r.json", "{}"),
                ("data/testmod/patchouli_books/b/en_us/y.json", '{"name": "Y"}'),
                ("data/testmod/lang/en_us.json", lang),
                ("assets/testmod/textures/t.png", "png"),
                ("assets/testmod/lang/", ""),
                ("lang/../escape/en_us.lang", legacy),
                ("readme.txt", "x"),
            ],
        ),
        _zip_entry(
            "mods/legacy_mod-1.12.2.jar",
            [
                ("mcmod.info", '[{"modid": "legacymod"}]'),
                ("assets/legacymod/lang/en_US.lang", legacy),
                ("assets/legacymod/lang/ko_KR.lang", "item.leg.name=레거시\n"),
            ],
        ),
        _zip_entry(
            "mods/\u01c6emal_stra\u00dfe-mc1.20.jar",
            [("fabric.mod.json", '{"id": "dzemal"}'), ("assets/dzemal/lang/en_us.json", lang)],
        ),
        _zip_entry("mods/bare.jar", [("assets/barens/lang/en_us.json", lang)]),
        _zip_entry(
            "mods/blocked-forge.jar",
            [
                ("quilt.mod.json", '{"quilt_loader": {"id": "Blocked_Mod"}}'),
                ("assets/blocked/lang/en_us.json", lang),
            ],
        ),
        {"path": "mods/corrupt.jar", "text": "PK not really"},
        _text("mods/notes.txt", "x"),
        _text("options.txt", 'resourcePacks:["vanilla","file/Zipped.zip","file/Loose"]\n'),
        {"path": "empty_dir", "dir": True},
    ]
    return sorted(entries, key=lambda entry: entry["path"])


def _overrides_tree() -> list[dict[str, Any]]:
    """Enabled packs overriding mod strings, zipped and unpacked."""
    return sorted(
        [
            _zip_entry(
                "mods/archers-expansion-1.2.3-forge.jar",
                [
                    ("META-INF/mods.toml", '[[mods]]\nmodId="archers_expansion"\n'),
                    (
                        "assets/archers_expansion/lang/en_us.json",
                        '{\n  "item.a.book": "Bounty List",\n  "item.a.bow": "Plain Bow"\n}',
                    ),
                ],
            ),
            _zip_entry("resourcepacks/Low.zip", [("assets/archers_expansion/lang/en_us.json", '{"item.a.book": "Low"}')]),
            _text("resourcepacks/High/assets/archers_expansion/lang/en_us.json", '{"item.a.book": "High", "item.a.new": "New"}'),
            _text("configureddefaults/options.txt", 'resourcePacks:["file/Low.zip"]\n'),
            _text(".minecraft/options.txt", "ignored\n"),
            _text("options.txt", 'version:1\nresourcePacks:["vanilla","file/Low.zip","High","file/Gone.zip"]\n'),
        ],
        key=lambda entry: entry["path"],
    )


def _fixture_tree() -> list[dict[str, Any]]:
    return _snapshot(FIXTURE_DIR, raw_zips=True, exclude=(".mct_cache",))


def _scan_report(result: Any, root: Path) -> dict[str, Any]:
    from moru_engine.handlers.base import create_default_registry

    registry = create_default_registry()
    handler_names = {
        f.input_path: getattr(registry.get_handler(Path(f.input_path)), "name", None)
        for f in result.translation_files
    }
    language = {path for path, name in handler_names.items() if name == "language"}
    entries = []
    for path in sorted(language):
        handler = registry.get_handler(Path(path))
        extracted = asyncio.run(handler.extract(Path(path)))
        entries.append({"path": _rel(path, root), "entries": _pairs(extracted)})
    return {
        "totals": {
            "source_files": result.total_source_files,
            "target_files": result.total_target_files,
            "paired": result.total_paired,
        },
        "paired": [
            {"source": s, "target": t, "namespace": n, "mod_id": m}
            for s, t, n, m in sorted(
                {
                    (_rel(p.source_path, root), _rel(p.target_path, root), p.namespace, p.mod_id)
                    for p in result.paired_files
                }
            )
        ],
        "source_only": [
            {"source": s, "namespace": n, "mod_id": m}
            for s, n, m in sorted(
                {(_rel(p.source_path, root), p.namespace, p.mod_id) for p in result.source_only_files}
            )
        ],
        "target_only": sorted({_rel(p, root) for p in result.target_only_files}),
        "files": [
            {
                "path": p,
                "file_type": ft,
                "lang_type": lt,
                "category": c,
                "handler": h,
                "jar_name": j,
            }
            for p, ft, lt, c, h, j in sorted(
                {
                    (
                        _rel(f.input_path, root),
                        f.file_type,
                        f.lang_type,
                        f.category,
                        handler_names[f.input_path],
                        f.jar_name or "",
                    )
                    for f in result.translation_files
                }
            )
        ],
        "excluded_mods": sorted([m.mod_id, m.jar_name] for m in result.excluded_mods),
        "source_overrides": [[o.pack, o.keys] for o in result.source_overrides],
        "entries": entries,
        "tree_after": _snapshot(root, exclude=(".mct_cache/hardcoded",)),
    }


def _scan_case(
    name: str,
    tree: list[dict[str, Any]],
    source_locale: str = "en_us",
    target_locale: str = "ko_kr",
    mod_blacklist: list[str] | tuple[str, ...] = (),
) -> dict[str, Any]:
    from moru_engine.scanner import scan_modpack

    case: dict[str, Any] = {
        "name": name,
        "tree": tree,
        "source_locale": source_locale,
        "target_locale": target_locale,
        "mod_blacklist": list(mod_blacklist),
    }
    with _case_root() as tmp:
        root = tmp / "modpack"
        _materialize(tree, root)
        try:
            result = asyncio.run(
                scan_modpack(root, source_locale, target_locale, mod_blacklist=list(mod_blacklist))
            )
        except Exception:  # noqa: BLE001 - an uncaught v1 failure is the expected outcome
            case["result"] = None
            return case
        case["result"] = _scan_report(result, root)
    return case


def _case_maps() -> list[list[Any]]:
    rows = []
    for code in range(0x110000):
        if 0xD800 <= code <= 0xDFFF:
            continue
        c = chr(code)
        lower, upper, title = c.lower(), c.upper(), c.title()
        if lower != c or upper != c or title != c:
            rows.append([code, lower, upper, title])
    return rows


def _predicate_ranges(predicate: Any) -> list[list[int]]:
    ranges: list[list[int]] = []
    for code in range(0x110000):
        if 0xD800 <= code <= 0xDFFF or not predicate(chr(code)):
            continue
        if ranges and ranges[-1][1] == code - 1:
            ranges[-1][1] = code
        else:
            ranges.append([code, code])
    return ranges


def _is_cased(c: str) -> bool:
    return c.islower() or c.isupper() or unicodedata.category(c) == "Lt"


def _is_case_ignorable(c: str) -> bool:
    # Read off str.lower()'s final-sigma rule, which skips case-ignorables.
    if _is_cased(c):
        return ("A\u03a3" + c).lower()[1] == "\u03c2"
    return ("A" + c + "\u03a3").lower()[-1] == "\u03c2"


def _unicode_m2() -> dict[str, Any]:
    return {
        "case_maps": _case_maps(),
        "classes": {
            "alpha": _predicate_ranges(str.isalpha),
            "cased": _predicate_ranges(_is_cased),
            "case_ignorable": _predicate_ranges(_is_case_ignorable),
            "lowercase": _predicate_ranges(str.islower),
            "uppercase": _predicate_ranges(str.isupper),
            "titlecase": _predicate_ranges(lambda c: unicodedata.category(c) == "Lt"),
        },
    }


PATH_EDGES = (
    "config/ftbquests/quests/chapters/act_ii.snbt",
    "assets/mod/lang/en_us.json",
    "patchouli_books/almanac/ko_kr/entries/apple.json",
    "config/foo_en_us.json",
    "a\\b\\EN_US\\c.json",
    "x/en_us",
    "x/en_us\n",
    "x/en_us\nmore",
    "x/ab_cd.ef_gh/ij_kl",
    "x/1en_us/_en_us/-en_us.json",
    "x/İen_us/ünï/ko_kr",
    "en_us/ko_kr/ja_jp",
    "x/en_us/ko_kr.json",
    "kubejs/a.js",
    "x/KubeJS/a.JS",
    "x/Patchouli_Books/b/en_us/a.json",
    "x/patchouli_books/b/ko_kr/en_us/a.json",
    "x/patchouli_books/b/en_us\n/a.json",
    "x/powers/a.png",
    "x/ORIGINS/a",
    "x/puffish_skills/categories/definitions.json",
    "x/puffish_skills/categories/Definitions.json",
    "x/tconstruct/book/a.txt",
    "x/config/the_vault/quest/a.JSON",
    "x/DefaultQuests.json",
    "x/heracles/quests/a.json",
    "x/lang/whatever.lang",
    "x/en_us.lang\n",
    "x/EN_US.LANG",
    "x/en_us.json.bak",
    "x/.json",
    "x/a.",
    "x/ftbquests/a.json5",
    "x\\ftbquests\\a.snbt",
)

JAR_NAMES = (
    "Jade-1.20.1-forge-11.6.1.jar",
    "jade_1.20.1.jar",
    "archers-expansion-1.2.3-forge.jar",
    "sodium-fabric-0.5.jar",
    "create-mc1.20.1_v0.5.1.f.jar",
    "x-qu\u0130lt.jar",
    "x-QU\u0131LT.jar",
    "x_\u0663.jar",
    "x-V2.jar",
    "my_cool-mod.jar",
    "\u01c6emal_stra\u00dfe-1.0.jar",
    "\ufb01ne_\u03b1\u03a3-x.jar",
    "noext",
    ".hidden.jar",
    "-forge.jar",
    "a b-c d.jar",
)

MOD_ID_TEXTS = ("Entity Culling", "Modern-Fix", "archers_expansion", " \u0130stanbul ", "  ", "Ünïcode_Mod", "ΑΣ")


def _scan_golden(recorder: _M2Recorder) -> tuple[dict[str, Any], list[Any]]:
    from moru_engine.handlers.base import create_default_registry
    from moru_engine.scanner.modpack_scanner import ModpackScanner, normalize_mod_id

    cases = [
        _scan_case("fixture modpack", _fixture_tree()),
        _scan_case("kitchen sink", _kitchen_sink_tree()),
        _scan_case("kitchen sink, blacklist", _kitchen_sink_tree(), mod_blacklist=["blocked mod", "Dzemal", "barens", "  "]),
        _scan_case("kitchen sink, ja_jp target", _kitchen_sink_tree(), "EN_US", "ja_jp"),
        _scan_case("resource-pack overrides", _overrides_tree()),
        _scan_case("empty modpack", [], "en_us", "ko_kr"),
    ]
    for index, recorded in enumerate(_sorted_unique(recorder.scans)):
        cases.append(
            _scan_case(
                f"recorded scan {index}",
                recorded["tree"],
                recorded["source_locale"],
                recorded["target_locale"],
                recorded["mod_blacklist"],
            )
        )

    tree_paths = sorted(
        {entry["path"] for case in cases for entry in case["tree"]}
        | {
            entry["path"]
            for case in cases
            if case["result"]
            for entry in case["result"]["tree_after"]
        }
    )
    paths = _unique([*tree_paths, *PATH_EDGES])
    registry = create_default_registry()
    scanner = ModpackScanner()
    locales = ("en_us", "ko_kr", "ja_jp", "ct_ii", "ab_cd")
    jar_names = _unique(
        [
            *JAR_NAMES,
            *(
                Path(entry["path"]).name
                for case in cases
                for entry in case["tree"]
                if entry["path"].endswith(".jar")
            ),
        ]
    )
    body = {
        "scans": cases,
        "classify": [
            {"path": PATH_PREFIX + path, "handler": getattr(registry.get_handler(Path(PATH_PREFIX + path)), "name", None)}
            for path in paths
        ],
        "base_path": [
            {"path": path, "base": scanner._get_base_path(path)}
            for path in _unique([*sorted(_unique(recorder.base_paths)), *paths])
        ],
        "path_has_locale": [
            {"path": path, "locale": locale, "result": ModpackScanner._path_has_locale(path, locale)}
            for path, locale in _unique(
                [
                    *sorted(_unique([list(c) for c in recorder.locale_checks])),
                    *([path.lower(), locale] for path in paths for locale in locales),
                ]
            )
        ],
        "mod_names": [
            {
                "jar": jar,
                "clean": scanner._clean_mod_name(jar),
                "category": f"Mod: {Path(jar).stem.split('-')[0].replace('_', ' ').title()}",
            }
            for jar in jar_names
        ],
        "normalize_mod_id": [
            {"text": text, "id": normalize_mod_id(text)}
            for text in _unique([*MOD_ID_TEXTS, *jar_names])
        ],
        **_unicode_m2(),
    }
    return body, cases


# --- validation ------------------------------------------------------------------

VALIDATE_EDGES = (
    ({"a": "Hello %s"}, {"a": "안녕 %s"}),
    ({"a": "Added %1$s to %2$s"}, {"a": "%2$s에 %1$s"}),
    ({"a": "%s and %d"}, {"a": "%s 그리고"}),
    ({"a": "§aGreen§r text &bBlue"}, {"a": "§a초록 글자 &b파랑"}),
    ({"a": "§KKelvin"}, {"a": "§k켈빈"}),
    ({"a": "x"}, {"a": "아주아주아주긴번역"}),
    ({"a": "Very long source text"}, {"a": "짧"}),
    ({"a": "abcd"}, {"a": "가나다라마바사아자차카타파하가나"}),
    ({"a": "abcdefghijklmnopqrst"}, {"a": "가나다라"}),
    ({"a": "abcdefgh"}, {"a": "가나다라마바사아자차카타파하가나다라마바사아자차카타"}),
    ({"a": "Same"}, {"a": "Same"}),
    ({"a": "OK"}, {"a": "OK"}),
    ({"a": "12345"}, {"a": "12345"}),
    ({"a": "Text"}, {"a": "   "}),
    ({"a": "Text"}, {"a": ""}),
    ({"a": "Text", "b": "More"}, {"a": "글", "c": "추가"}),
    ({"a": "Value {{ARG}}"}, {"a": "값 {{ARG}} {{COLOR1}}"}),
    ({"a": "<b>Bold</b>\\n${name}"}, {"a": "<b>굵게</b> ${name}"}),
    ({"a": "$(l)Link$() $(br)"}, {"a": "$(l)링크$()"}),
    ({"a": "{player} joined"}, {"a": "{player}님 입장"}),
    ({"a": "\u0663%\u0661$s"}, {"a": "%1$s"}),
    ({"a": ""}, {"a": "값"}),
)

GLOSSARY_EDGE = {
    "term_rules": [
        {"term_ko": "네더", "aliases": ["Nether", "the nether"]},
        {"term_ko": "레드스톤", "aliases": ["Redstone"]},
        {"term_ko": "빈", "aliases": [""]},
    ],
    "proper_noun_rules": [
        {"source_like": "Ender", "preferred_ko": "엔더", "aliases": ["End", "The End"]},
        {"source_like": "İstanbul", "preferred_ko": "이스탄불", "aliases": []},
    ],
}

GLOSSARY_SOURCES = (
    {"a": "Enter the Nether", "b": "Netherite", "c": "nether_portal", "d": "Redstone dust", "e": "The End city", "f": "Endermen", "g": "İSTANBUL", "h": "x"},
    {"a": "네더 Nether"},
)


def _build_glossary(case: dict[str, Any] | None) -> Any:
    from moru_engine.models.glossary import Glossary, ProperNounRule, TermRule

    if case is None:
        return None
    glossary = Glossary.model_construct(
        term_rules=[TermRule.model_construct(term_ko=r["term_ko"], aliases=list(r["aliases"])) for r in case["term_rules"]],
        proper_noun_rules=[
            ProperNounRule.model_construct(
                source_like=r["source_like"], preferred_ko=r["preferred_ko"], aliases=list(r["aliases"])
            )
            for r in case["proper_noun_rules"]
        ],
    )
    return glossary


def _validate_case(source: dict[str, str], translated: dict[str, str], glossary: dict[str, Any] | None) -> dict[str, Any]:
    from moru_engine.validator import TranslationValidator

    result = TranslationValidator(_build_glossary(glossary)).validate(source, translated)
    return {
        "source": _pairs(source),
        "translated": _pairs(translated),
        "glossary": glossary,
        "result": {
            "is_valid": result.is_valid,
            "errors_count": result.errors_count,
            "warnings_count": result.warnings_count,
            "issues": [
                {
                    "issue_type": issue.issue_type.value,
                    "severity": issue.severity.value,
                    "key": issue.key,
                    "message": issue.message,
                    "source_value": issue.source_value,
                    "translated_value": issue.translated_value,
                    "suggestion": issue.suggestion,
                }
                for issue in result.issues
            ],
        },
    }


def _validate_golden(recorder: _M2Recorder, lang_files: list[tuple[str, dict[str, str]]]) -> dict[str, Any]:
    from moru_engine.dspy_modules.translator import check_protected, strip_invented_formatting

    validations = [
        *_sorted_unique([[v["source"], v["translated"], v["glossary"]] for v in recorder.validations]),
        *([s, t, None] for s, t in VALIDATE_EDGES),
        *([s, {k: f"번역 {v}" for k, v in s.items()}, GLOSSARY_EDGE] for s in GLOSSARY_SOURCES),
    ]
    protector = placeholder.PlaceholderProtector()
    checks: list[list[Any]] = [list(c) for c in recorder.protected_checks]
    strips: list[list[str]] = [list(s) for s in recorder.strips]
    for _, entries in lang_files:
        validations.append([entries, entries, None])
        validations.append([entries, {k: f"번역:{v}" for k, v in entries.items()}, None])
        restored = {}
        for key, text in entries.items():
            protected = protector.protect(text)
            for variant in _derived_translations(text):
                checks.append([protected.protected, variant])
                strips.append([protected.protected, variant])
                strips.append([protected.protected, variant + "{{RESET}}{{COLOR1}}{{RESET}}"])
            restored[key] = protected.restore(protected.protected)
        validations.append([entries, restored, None])
    checks.extend([[s, None] for s in ("x", "{{ARG}}")])
    checks.extend([["x {{ARG}}", "  "], ["{{COLOR1}}{{ARG}}{{ARG}}", "{{ARG}}{{COLOR2}}{{ARG3}}"], ["{{RESET}}", "{{RESET}}{{RESET}}"]])
    strips.extend(
        [
            ["{{COLOR1}}x", "{{COLOR1}}가{{COLOR1}}나{{COLOR1}}"],
            ["{{COLOR}}x{{RESET}}", "{{RESET}}{{COLOR}}가{{RESET}}{{COLOR2}}{{VAR}}"],
            ["plain", "값 {{ARG9}} {{RESET12}}"],
        ]
    )
    return {
        "validate": [_validate_case(s, t, g) for s, t, g in _unique(validations)],
        "check_protected": [
            {"source": s, "translated": t, "errors": check_protected(s, t)}
            for s, t in _unique([*_sorted_unique(checks[: len(recorder.protected_checks)]), *checks[len(recorder.protected_checks) :]])
        ],
        "strip_invented_formatting": [
            {"source": s, "translated": t, "result": strip_invented_formatting(s, t)}
            for s, t in _unique([*_sorted_unique(strips[: len(recorder.strips)]), *strips[len(recorder.strips) :]])
        ],
        "alpha": _predicate_ranges(str.isalpha),
    }


# --- export ----------------------------------------------------------------------

MC_VERSIONS = (
    "1.8.9", "1.9", "1.12.2", "1.16.1", "1.16.2", "1.19.3", "1.20.1", "1.20.4", "1.21",
    "1.21.9", "1.21.11", "26.1", "26.2", "27.1", "Minecraft 1.11.2 Forge", "v1.20.1",
    "1.5.2", "not-a-version", "", "  1.20.1\n", "12345", "1.2.3.4.5", "Forge 1.12.2-14.23",
    "x1.20y", "21.1.20", "1.\u0663", "\u0661.20.1", "1.21.99999999999999999999999",
)

DESCRIPTIONS = (
    "§a모루§7로 번역됨 — §amoru.gg",
    "v4.1.2 / §a모루§7로 번역됨 — §amoru.gg",
    "v2.0.19-ko-rev3-extra-long-version-prefix / §a모루§7로 번역됨 — §amoru.gg §8[병기]",
    "가" * 60 + " moru.gg",
    "§",
    "",
    "a\nb\nc",
    "word " * 40,
)


def _unsupported_export(config: Any, files: list[Any]) -> bool:
    """Whether v1 would write a file through something the port lacks."""
    from moru_engine.handlers.base import create_default_registry
    from moru_engine.output.generator import Route, route_for
    from moru_engine.parsers import BaseParser, JSONParser, LangParser
    from moru_engine.utils.locale_helper import replace_locale_in_path

    registry = create_default_registry()
    for file in files:
        route = route_for(file.source_path)
        if route not in (Route.RESOURCE_PACK, Route.OVERRIDE) or not file.fresh:
            continue
        handler = registry.get_handler(file.source_path)
        if handler is not None and handler.name != "language":
            return True
        if route is Route.OVERRIDE:
            try:
                rel = file.source_path.resolve().relative_to(config.modpack_root.resolve()).as_posix()
            except ValueError:
                rel = file.source_path.name
            rel = replace_locale_in_path(rel, config.source_locale, config.target_locale)
            parser = BaseParser.get_parser_by_extension(Path(rel).suffix)
            if parser not in (None, JSONParser, LangParser):
                return True
    return False


def _export_case(case: dict[str, Any]) -> dict[str, Any]:
    from moru_engine.output.generator import (
        FileOutput,
        OutputConfig,
        OutputGenerator,
        create_zip_from_directory,
    )

    out = dict(case)
    with _case_root() as root:
        _materialize(case["tree"], root)
        cfg = case["config"]
        config = OutputConfig(
            modpack_root=root / cfg["modpack_root"],
            output_dir=root / cfg["output_dir"],
            source_locale=cfg["source_locale"],
            target_locale=cfg["target_locale"],
            pack_format=cfg["pack_format"],
            description=cfg["description"],
            bilingual_names=False,
        )
        files = [
            FileOutput(
                source_path=root / f["source_path"],
                fresh=dict(f["fresh"]),
                full=dict(f["full"]),
                namespace=f["namespace"],
            )
            for f in case["files"]
        ]
        if _unsupported_export(config, files):
            # The refusal is decided from paths alone; the files are not needed.
            out["tree"] = []
            out["result"] = None
            return out
        result = asyncio.run(OutputGenerator(config).generate(files))
        zips: dict[str, Any] = {}
        for name, tree in (("resourcepack", result.resourcepack_dir), ("overrides", result.overrides_dir)):
            if tree.is_dir() and any(p.is_file() for p in tree.rglob("*")):
                archive = root / f"{name}.zip.out"
                create_zip_from_directory(tree, archive)
                zips[name] = _zip_members(archive.read_bytes())
                archive.unlink()
        output_dir = root / cfg["output_dir"]
        out["result"] = {
            "resourcepack_files": [_rel(p, root) for p in result.resourcepack_files],
            "override_files": [_rel(p, root) for p in result.override_files],
            "pack_mcmeta": None if result.pack_mcmeta is None else _rel(result.pack_mcmeta, root),
            "pack_icon": None if result.pack_icon is None else _rel(result.pack_icon, root),
            "skipped_existing": result.skipped_existing,
            "jar_data_losses": [
                [_rel(loss.source_path, root), loss.mod, loss.entry_count] for loss in result.jar_data_losses
            ],
            "errors": [message.replace(str(root), "<root>") for message in result.errors],
            "output": _snapshot(output_dir) if output_dir.is_dir() else [],
            "zips": zips,
        }
    return out


def _export_config(**overrides: Any) -> dict[str, Any]:
    return {
        "modpack_root": "modpack",
        "output_dir": "out",
        "source_locale": "en_us",
        "target_locale": "ko_kr",
        "pack_format": 15,
        "description": "§a모루§7로 번역됨 — §amoru.gg",
        **overrides,
    }


def _scan_exports(scan_cases: list[dict[str, Any]]) -> list[dict[str, Any]]:
    """Translate every language pair a golden scan found, then export."""
    cases = []
    for scan in scan_cases:
        result = scan["result"]
        if not result or not result["entries"]:
            continue
        entries = {e["path"]: dict(e["entries"]) for e in result["entries"]}
        files = []
        pairs = [*result["paired"], *({**p, "target": None} for p in result["source_only"])]
        for pair in sorted(pairs, key=lambda p: p["source"]):
            source = entries.get(pair["source"])
            if source is None:
                continue
            existing = entries.get(pair["target"], {}) if pair["target"] else {}
            fresh = {k: f"번역:{v}" for k, v in source.items() if k not in existing}
            full = {**{k: v for k, v in existing.items() if k in source}, **fresh}
            files.append(
                {"source_path": f"modpack/{pair['source']}", "fresh": _pairs(fresh), "full": _pairs(full), "namespace": pair["namespace"]}
            )
        tree = [{**e, "path": f"modpack/{e['path']}"} for e in result["tree_after"]]
        configs = [_export_config()]
        if not scan["name"].startswith("recorded"):
            configs += [
                _export_config(pack_format=3, target_locale="ja_jp"),
                _export_config(pack_format=75, description=DESCRIPTIONS[2]),
            ]
        for config in configs:
            cases.append({"name": f"{scan['name']} export", "tree": tree, "config": config, "files": files})
    return cases


def _export_golden(recorder: _M2Recorder, scan_cases: list[dict[str, Any]]) -> dict[str, Any]:
    from moru_engine.output import generator, mcmeta_text
    from moru_engine.utils.locale_helper import replace_locale_in_path

    recorded = [
        {"name": f"recorded generate {index}", **case}
        for index, case in enumerate(_sorted_unique(recorder.generations))
    ]
    legacy_tree = [
        _text("modpack/.mct_cache/extracted/leg.jar/assets/leg/lang/en_US.lang", "#PARSE_ESCAPES\na=A\n"),
        _text("modpack/resources/bq/lang/en_us.lang", "b=B\n"),
        _text("modpack/config/mod/en_us.lang", "#PARSE_ESCAPES\nc=C\n"),
        _text("modpack/config/mod/notes.txt", "x"),
        _text("modpack/kubejs/assets/k/lang/en_US.json", '{"k": "K", "n": {"m": "M"}}'),
        _text("modpack/elsewhere/strings.json", '{"s": "S"}'),
        _text("out/resourcepack/stale.txt", "old"),
    ]
    legacy_files = [
        {"source_path": "modpack/.mct_cache/extracted/leg.jar/assets/leg/lang/en_US.lang", "fresh": [["a", "가\n나"]], "full": [["a", "가\n나"]], "namespace": "leg"},
        {"source_path": "modpack/resources/bq/lang/en_us.lang", "fresh": [["b", "비"]], "full": [["b", "비"]], "namespace": "bq"},
        {"source_path": "modpack/config/mod/en_us.lang", "fresh": [["c", "씨\t탭"]], "full": [["c", "씨\t탭"], ["d", "디"]], "namespace": ""},
        {"source_path": "modpack/kubejs/assets/k/lang/en_US.json", "fresh": [["n.m", "엠"]], "full": [["k", "케이"], ["n.m", "엠"]], "namespace": ""},
        {"source_path": "modpack/elsewhere/strings.json", "fresh": [["s", "에스"]], "full": [["s", "에스"]], "namespace": "custom"},
        {"source_path": "modpack/elsewhere/missing", "fresh": [["z", "제트"]], "full": [["z", "제트"]], "namespace": ""},
        {"source_path": "modpack/.mct_cache/extracted/leg.jar/data/leg/x.json", "fresh": [["q", "큐"]], "full": [["q", "큐"]], "namespace": ""},
        {"source_path": "modpack/.mct_cache/extracted/leg.jar/config/x.json", "fresh": [["q", "큐"]], "full": [["q", "큐"]], "namespace": ""},
    ]
    crafted = [
        {"name": f"legacy lang, format {fmt}", "tree": legacy_tree, "config": _export_config(pack_format=fmt), "files": legacy_files}
        for fmt in (1, 3, 15, 65)
    ]
    crafted.append(
        {
            "name": "patchouli book is not ported",
            "tree": [_text("modpack/patchouli_books/b/en_us/e.json", '{"name": "Book"}')],
            "config": _export_config(),
            "files": [{"source_path": "modpack/patchouli_books/b/en_us/e.json", "fresh": [["name", "책"]], "full": [["name", "책"]], "namespace": ""}],
        }
    )
    cases = [_export_case(case) for case in [*crafted, *_scan_exports(scan_cases), *recorded]]

    paths = _unique(
        [
            *(f["source_path"] for case in cases for f in case["files"]),
            *(PATH_PREFIX + p for p in PATH_EDGES),
            "mp/.mct_cache/extracted/m.jar/data/m/x.json",
            "mp/.MCT_CACHE/x/config/a.json",
            "mp/Extracted/M.jar/Assets/m/patchouli_books/a.json",
            "mp/scripts/a.zs",
        ]
    )
    widths = _unique([*sorted(_unique(recorder.widths)), *DESCRIPTIONS, "—–…·", "§§a", "\u200c한漢ｱ"])
    fits = _unique([*sorted(_unique(recorder.fits)), *DESCRIPTIONS])
    locale_paths = _unique(
        [
            *(f["source_path"] for case in cases for f in case["files"]),
            "assets/foo/lang/en_US.lang",
            "assets/foo/lang/EN_US.lang",
            "assets/foo/lang/En_Us.lang",
            "a/xen_us/en_usx/en_us_en_us/en-us/en_us",
            "a/\u0130en_us/en_u\u017f/en_us\u212a",
            "a\\en_us\\b",
        ]
    )
    return {
        "generate": cases,
        "pack_format": [
            {"mc_version": v, "pack_format": generator.pack_format_for_minecraft_version(v)}
            for v in (*MC_VERSIONS, None)
        ],
        "route": [
            {"path": p, "route": generator.route_for(p).value, "jar": generator.jar_name_for(p)} for p in paths
        ],
        "replace_locale": [
            {
                "path": p,
                "source": src,
                "target": tgt,
                "preserve_case": preserve,
                "result": replace_locale_in_path(p, src, tgt, preserve_case=preserve),
            }
            for p in locale_paths
            for src, tgt in (("en_us", "ko_kr"), ("EN_US", "ja_JP"), ("ko_kr", "en_us"), ("", "ko_kr"))
            for preserve in (True, False)
        ],
        "text_width": [{"text": t, "width": mcmeta_text.text_width(t)} for t in widths],
        "fit_description": [
            {
                "text": t,
                "lines": mcmeta_text.visual_lines(t),
                "result": mcmeta_text.fit_description(t),
            }
            for t in fits
        ],
    }


def _fixture_lang_bytes() -> list[tuple[str, bytes]]:
    files = [
        (path.relative_to(ENGINE_DIR).as_posix(), path.read_bytes())
        for path in sorted(FIXTURE_DIR.glob("kubejs/assets/*/lang/*.json"))
    ]
    with zipfile.ZipFile(JAR_PATH) as jar:
        files.append((f"{JAR_PATH.relative_to(ENGINE_DIR).as_posix()}!/{JAR_LANG}", jar.read(JAR_LANG)))
    return files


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
    m2 = _M2Recorder()
    _run_m2_tests(m2)
    lang_files = _fixture_lang_files()
    # Failing restore() cases and unreadable files are expected golden
    # outcomes, not errors worth logging.
    logging.getLogger(placeholder.__name__).setLevel(logging.CRITICAL)
    logging.getLogger("moru_engine").setLevel(logging.CRITICAL)
    GOLDEN_DIR.mkdir(exist_ok=True)
    _write(
        "placeholder.json", _placeholder_golden(recorder, _fixture_texts(lang_files))
    )
    _write("batching.json", _batching_golden(recorder, lang_files))
    _write("unicode_classes.json", _unicode_golden())
    _write("lang.json", _lang_golden(m2, _fixture_lang_bytes()))
    scan_body, scan_cases = _scan_golden(m2)
    _write("scan.json", scan_body)
    _write("validate.json", _validate_golden(m2, lang_files))
    _write("export.json", _export_golden(m2, scan_cases))


if __name__ == "__main__":
    main()
