Before starting work, review the relevant design decisions in `docs/decisions/`, open issues in `docs/issues/`, measurements in `docs/measurements/`, and renderer records in the ml2drender repository under `docs/render/integration/` and `docs/render/measurements/`.

These records follow [Open Knowledge Format (OKF)](docs/decisions/0005-open-knowledge-format.md) (currently v0.3): include YAML frontmatter with `type` (`ADR`, `Issue`, or `Measurement`), `title`, and `status` (`draft`, `stable`, or `deprecated`). Proactively track and adopt the latest OKF specification when it updates.

Keep these records current and organized as you work. Mark superseded decisions with `status: deprecated` and `superseded_by`, close resolved issues, and record how to reproduce new measurements.

In Markdown files under `docs/`, keep each paragraph on a single line instead of hard-wrapping it.
