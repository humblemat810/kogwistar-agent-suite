# Rust Parity

Kogwistar Agent Suite now has an explicit dual-language implementation path.
Python remains the safe default and full compatibility surface. The Rust path
is opt-in, fail-closed, and delegates core runtime work to the
`kogwistar-runtime` crate from Kogwistar core v0.8.2. Upstream agent `main`
now has a pure Rust run path and its PyO3 bridge builds against core v0.8.2.
It also has a separate observability seam for run, model, control, and tool
lifecycle events; governed audit receipts remain the authority chain.

## Goals and boundaries

- Keep the existing Python API stable.
- Let callers choose Python, Rust, or shadow comparison explicitly.
- Never silently fall back between implementations.
- Keep workflow authority, ACL authority, budgets, provenance, and persistence
  owned by Kogwistar core.

## Implementation selection

The default is always Python:

```text
KOGWISTAR_AGENT_IMPL_MODE=python
```

Select the native Rust path only when the packaged extension is available:

```text
KOGWISTAR_AGENT_IMPL_MODE=rust
```

`shadow` is currently rejected as unsupported rather than silently treated as
Python or Rust.

Per-seam environment overrides are:

| Seam | Variable |
| --- | --- |
| capability catalog | `KOGWISTAR_AGENT_IMPL_CATALOG` |
| tools | `KOGWISTAR_AGENT_IMPL_TOOLS` |
| runtime | `KOGWISTAR_AGENT_IMPL_RUNTIME` |
| adapters | `KOGWISTAR_AGENT_IMPL_ADAPTERS` |
| hooks | `KOGWISTAR_AGENT_IMPL_HOOKS` |

Accepted values are `python`, `rust`, and `shadow`. Invalid values fail before
a profile is built. The Python builder also accepts explicit values:

```python
from kogwistar_agent_suite import developer_profile

pack = developer_profile(
    ".",
    implementation="rust",
)
```

Missing `kogwistar_agent_suite._rust` raises
`SuiteImplementationUnavailable`; it does not fall back to Python.

## Current native surface

The active Python-facing PyO3 bridge exposes:

| Operation | Rust-side behavior |
| --- | --- |
| capability search | descriptor filtering and BM25/semantic fallback |
| workspace listing/reading/searching | bounded path-safe file operations |
| Git status | read-only bounded command |
| core runtime run | native step execution through core `RuntimeNativeStepRequest` |
| core runtime resume | recorded transition reduction through core runtime |

The Rust crate additionally contains direct-native implementations for:

| Operation | Rust-side behavior |
| --- | --- |
| Slack contact directory | bounded cursor reads, ACL rechecks, and host contact factories |
| Slack notifications | bounded history reads, cursors, and host event factories |
| Workbench contacts | reversible, ACL-filtered Slack registration contract |
| whispered-coding patch | bounded, root-safe file replacement |

The Rust runtime port uses Kogwistar core's `execute_native_step` and
`reduce_recorded_transition`. It does not duplicate workflow semantics or own
persistence. It validates and executes the core-owned durable contracts.

Slack, Workbench, and patch-tool parity is available as a direct Rust API and
is covered by a shared `tests/golden/rust-parity.json` contract fixture. These
new seams are not yet wired through the PyO3 bridge or the Python
implementation-selection API.

The suite CLI exposes `search`, `profile`, and `read` in both language paths.
The Rust `profile` output is a stable JSON contract for the suite composition;
workflow execution itself remains core-owned.

Run the recoverable end-to-end mode smoke with:

```text
python scripts/smoke_runtime_modes.py --mode all
```

Host-owned contact-observation and notification-event factories remain
application-supplied in both languages. The suite only interprets bounded Slack
API responses and delegates identity, persistence, delivery, and approval
authority to the host.

## Build and verification

The package uses Maturin. A native ABI3 wheel targets Python 3.12+:

```text
python -m maturin build --locked --out dist
```

Run the Rust and Python gates from the repository root:

```text
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
python -m ruff check src tests
python -m pytest -q --basetemp .pytest-tmp-suite
```

## Current boundary

The current Rust surface is a native parity foundation, not a claim that every
Python composition surface has been ported. Full whispered-coding orchestration
belongs to `kogwistar-agent`; the suite provides tools consumed by that agent.
Upstream agent now has a pure Rust run path, but it is not yet wired to the
suite's Rust tool/plugin/skill/hook implementations. MCP invocation and
host-owned runtime composition remain core-owned. Core workflow, profile,
policy, persistence, and runtime semantics remain owned by Kogwistar core; any
core-side gaps must be addressed separately.
