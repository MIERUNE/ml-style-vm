Before starting work, review the relevant design decisions in `docs/decisions/`, open issues in `docs/issues/`, measurements in `docs/measurements/`, and relevant renderer records in ml2drender under `docs/measurements/integration/` and `docs/issues/`.

These records follow [Open Knowledge Format (OKF)](https://github.com/open-knowledge-format/open-knowledge-format) (currently v0.3; see [documentation checks](docs/development.md#documentation-checks)): include YAML frontmatter with `type` (`ADR`, `Issue`, or `Measurement`), `title`, and `status` (`draft`, `stable`, or `deprecated`). Keep `docs/index.md` as the OKF bundle root, do not fabricate historical timestamps (`generated`, `verified`, `stale_after`), and verify changes with `node --test scripts/docs.test.mjs` and `python3 scripts/check-okf.py`. Proactively track and adopt the latest OKF specification when it updates.

Keep these records current and organized as you work. Mark superseded decisions with `status: deprecated` and `superseded_by`, close resolved issues, and record how to reproduce new measurements.

In Markdown files under `docs/`, keep each paragraph on a single line instead of hard-wrapping it.

Keep style semantics, evaluation APIs and VM-only measurements here. Document renderer setup, sessions, cache policy and frame replays in ml2drender. Link across repositories when a host result informs a VM decision (ADR 0001).

Use a separate Git worktree for concurrent changes. Track the worktrees you create and clean up only your own temporary worktrees once the work is saved and the trees are clean. Preserve other contributors' changes and worktrees.

Use `./scripts/check.sh quick` during development and `./scripts/check.sh full` before a PR. For host-facing changes, run `./scripts/check.sh downstream PATH_TO_ML2DRENDER`. See [local checks](docs/development.md#local-checks) for prerequisites and Kani.
