# Security

## Reporting a vulnerability

[Report suspected vulnerabilities privately on GitHub](https://github.com/MIERUNE/ml-style-vm/security/advisories/new). Include the affected version or commit, target, enabled features, affected API and observed impact. A minimal example using synthetic data is helpful. Omit private styles, credentials, production URLs and user data.

## Handling external data

The VM evaluates MapLibre style expressions in the caller's process. It does not isolate tenants, enforce authorization or impose an overall CPU or memory quota.

- **Before parsing**, limit request bytes and decompressed bytes at the source. Set timeouts and concurrency limits in the host. The [style input limits](docs/usage.md#limit-style-input) can also reject oversized JSON before compilation. Existing APIs do not enable these optional limits automatically.
- **Before evaluating**, limit feature counts, property sizes and geometry complexity. The [expression limits](docs/usage.md#expression-evaluation-limits) apply to particular operations. For hard time and memory limits, run untrusted jobs in a worker that the host can terminate and constrain.
- **For native services**, consider the `randomized-hash` feature on platforms where Rust provides randomized hash keys. Default internal tables use a fixed seed for reproducibility. Keep input limits in either configuration.
- **For access control**, restrict data at its source. A style filter controls presentation. Lenient compilation can drop an invalid filter, and evaluation can fall back to a default value.
- **For archived programs**, only load bytes produced and stored by a trusted party. Bound archive bytes before decoding. The checksum detects accidental corruption and does not authenticate the producer. Keep untrusted uploads separate from trusted cache entries.
- **For resources**, the host controls network and file access. Restrict schemes, destinations and redirects before fetching style resources. Attribution strings can contain HTML. Render them as text or sanitize them before inserting markup.

For the CLI, apply [input limits](docs/style-tools.md#limit-cli-input) and restrict output paths when processing submissions on behalf of other users.
