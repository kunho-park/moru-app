# Vendored catalog data

Both files are copied byte for byte from [oh-my-pi](https://github.com/can1357/oh-my-pi) (MIT, see
`THIRD_PARTY_NOTICES` at the repository root), commit `6b96042` (2026-11-24):

| file | omp path | what it holds |
|---|---|---|
| `models.json` | `packages/catalog/src/models.json` | every bundled model: protocol, base URL, context window, max output, per-million-token prices (cache included), reasoning ladder, input kinds, resolved wire compat. Compact encoding, decoded by `src/catalog.rs` (port of `model-catalog-format.ts`). |
| `rules.json` | `packages/catalog/src/compat/rules.json` | compiled provider rules: default model, API-key env vars, keyless providers, login descriptions. |

They are compiled into the crate (`include_str!`), so builds never read outside the repository.

moru skips omp's `anthropic` login: `src/auth/rules.rs` drops it as it loads, because only Claude Code may use a Claude
plan (`src/claude_code`).

## Refreshing

```sh
OMP=path/to/oh-my-pi    # git clone https://github.com/can1357/oh-my-pi and check out the commit to follow
cp "$OMP/packages/catalog/src/models.json" crates/moru-llm/data/
cp "$OMP/packages/catalog/src/compat/rules.json" crates/moru-llm/data/
```

Update the commit above, then run `cargo test -p moru-llm`. The protocol fixtures in `tests/fixtures/` record what
omp's own stream code produced for each scenario; `tests/fixtures/record.ts` regenerates them from the same checkout
(it needs `bun install` and the `pi-natives` addon there) when omp's protocol code changes.
