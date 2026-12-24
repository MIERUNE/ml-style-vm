---
type: ADR
title: Adopt Open Knowledge Format (OKF) v0.3 for repository knowledge records
status: stable
tags: [docs, okf, agents]
generated:
  by: "agent:antigravity"
  at: "2026-12-23T14:38:00+09:00"
sources:
  - id: okf-spec
    resource: https://github.com/open-knowledge-format/open-knowledge-format
    title: Open Knowledge Format (OKF) v0.3 specification
---

# ADR 0005. Adopt Open Knowledge Format (OKF) v0.3 for repository knowledge records

Accepted on 2026-12-23

## Decision

Use **Open Knowledge Format (OKF)** YAML frontmatter on knowledge records under `docs/adr/`, `docs/issues/`, `docs/measurements/`, [renderer integration](../render/integration/README.md), and `docs/render/measurements/`, currently targeting **v0.3**.[^okf-spec]

Proactively track the latest OKF specification. When upstream releases a new OKF version, adopt its new conventions, migrate existing records, bump the pinned revision in `scripts/check-okf.py`, and update `scripts/docs.test.mjs` accordingly. Update this ADR for compatible revisions, or supersede it with a newer ADR for breaking changes.

Keep `README.md` as the directory landing page for GitHub rendering and subdirectory indexes, and provide `docs/index.md` as the OKF bundle-root metadata file (`okf_version: "0.3"`, `license: BSD-3-Clause`). Per OKF v0.3, Markdown files without a `type` field (`README.md`, `AGENTS.md`, `docs/issues/README.md`, `docs/measurements/README.md`, `docs/render/integration/README.md`, and guides under `docs/`) are skipped by conformant consumers as non-concept files. Measurement subdirectories whose `README.md` holds the record itself (for example, `docs/measurements/cold-bind/README.md`) are concept files and carry `type: Measurement`.

This repository requires `type`, `title` and `status` on every record. OKF itself requires only `type`.

| Field | OKF requirement | Convention in `ml-style-vm` |
| --- | --- | --- |
| `type` | Required | `ADR`, `Issue`, or `Measurement` |
| `title` | Recommended | Matches the document's `#` heading |
| `status` | Recommended | `draft` (Proposed ADR or open issue), `stable` (Accepted ADR or recorded measurement), `deprecated` (superseded/closed record) |
| `tags` | Optional | Short lowercase topic keywords |
| `superseded_by` | Optional | Relative path to the replacement concept when `status: deprecated` |
| `sources` | Optional | Provenance entries (`id`, `resource`, optional `title`/`author`/`last_modified`) |
| `generated` | Optional | Creation/edit metadata (`by`, `at` in ISO 8601) |
| `verified` | Optional | Independent verification events (`by`, `at` in ISO 8601) |
| `stale_after` | Optional | ISO 8601 review deadline when freshness matters |

Do not fabricate `generated`, `verified`, or `stale_after` timestamps for historical records written before adoption; add them when records are created or meaningfully updated.

## Context

`AGENTS.md` directs contributors and agents to review `docs/adr/`, `docs/issues/`, and `docs/measurements/` before starting work and to keep them current. Previously, those records carried status and provenance only in free prose (for example, `Accepted on 2026-12-15` or `Proposed on 2026-12-22`), which required ad hoc text parsing to distinguish active decisions from proposals or superseded notes.

OKF v0.3 standardizes YAML 1.2 frontmatter with only `type` strictly required, plus opt-in fields for lifecycle (`status`, `superseded_by`), provenance (`sources`, `generated`), trust (`verified`), and freshness (`stale_after`).

## Consequences

- Agents and tools can identify concept type and lifecycle status directly from frontmatter while keeping all records plain Markdown in Git.
- `scripts/check-okf.py` runs the official `open-knowledge-format/open-knowledge-format` validator (`skills/okf-generate/scripts/validate.py`, pinned by commit SHA) against `docs/` in CI (`.github/workflows/ci.yml`), failing on any conformance error or any warning other than `W120` (non-concept Markdown files).
- `scripts/docs.test.mjs` skips leading YAML frontmatter when parsing headings and links, and validates OKF frontmatter in the five record directories above. The issue, VM measurement and renderer integration indexes link directly to each record in their directories. The indexes themselves are plain Markdown.
- Guides under `docs/*.md` remain plain Markdown until there is a clear need to classify them as OKF concepts.
- The repository proactively stays aligned with the latest OKF release rather than freezing on v0.3.
- Extension keys are permitted and unknown fields are never rejected, matching OKF v0.3's forgiving-consumer rule.

[^okf-spec]: https://github.com/open-knowledge-format/open-knowledge-format
