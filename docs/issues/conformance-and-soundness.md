# Open conformance and soundness findings

Status — **all 7 items resolved on `origin/main` (`1e18d2a`)** (PRs #39, #40, #42, #43). Kept as a record of closed issues and intentional divergences.

## Resolved issues

1. ~~**Archive deserialization breaks 3-argument `index-of` on literal arrays of length >= 24**~~ — Fixed in PR #40 (`38462ac`), hardened with bytecode verification on restore in PR #39 (`f6320b3`, `10643b2`).
2. ~~**`Color::PartialEq` depends on the private `Extra` tag**~~ — Fixed in PR #43 (`3603f60`).
3. ~~**`optimize_with_options(simplify_cases: true)` omits `paint_literal_in_range` guard**~~ — Fixed in PR #40 (`38462ac`).
4. ~~**Enum output validation error (`maplibre-style-spec` `825d7121`)**~~ — Fixed in PR #42 (`43d747d`).
5. ~~**`light.ambient-color` and `light.ambient-intensity` runtime fallbacks (GL JS 6.23.0)**~~ — Fixed in PR #43 (`3603f60`).
6. ~~**`format` rejects empty-string `vertical-align: ""` at parse time**~~ — Fixed in PR #43 (`3603f60`).
7. ~~**`colorSpace` rejected on `colorArray` legacy functions**~~ — Fixed in PR #43 (`3603f60`).

## Intentional divergences (keep as-is)

- **`to-color` with `[r, g, b, a]` (`a < 1`)**: `ml-style-vm` premultiplies RGB (`src/expr/coercion.rs:114-127`). Upstream `coercion.ts:82-87` omits the `premultiplied = false` argument (upstream bug; `to-rgba` divides by `a` twice).
- **`match` labels matching `Object.prototype` keys (`"toString"`, `"constructor"`, etc.)**: `ml-style-vm` handles them without collision errors.
- **`projectionDefinition` coercion on `null`**: returns a normal `RuntimeError` instead of throwing a JS `TypeError`.
- **`semiliteral` nested array type inference**: uses structural `Type` equality (`src/parse/mod.rs:318-328`) instead of JS reference equality.
- **Documented constraints**: `split("")` on non-BMP characters (Unicode scalar values), explicit JS `{ id: undefined }` vs absent ID, and expression nesting/memory limits (`docs/compatibility.md`, `docs/usage.md`).
