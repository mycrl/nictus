# Nictus Agent Guide

## Start with the documentation index

Read [docs/README.md](docs/README.md) before investigating architecture,
lifecycle, protocols, or module behavior. The documentation is intentionally
layered so agents can locate only the relevant implementation instead of
loading every page.

Use this sequence:

1. Read `docs/README.md` and choose an `Architecture`, `Core`, or `Integration`
   filename prefix.
2. Read the matching `docs/*Index.md` page, using the descriptions and keywords
   to narrow the search.
3. Read only the matching implementation pages.
4. Use `Source Map` in the page to locate the authoritative code.
5. Follow only directly relevant `Related Documents` links.

Common entry points:

| Task                              | Start here                     |
| --------------------------------- | ------------------------------ |
| End-to-end behavior               | `docs/ArchitectureFlows.md`   |
| Native SDK and sessions           | `docs/CoreSenderIndex.md`   |
| Browser SDK and sessions          | `docs/CoreReceiverIndex.md` |
| Gateway or reference applications | `docs/IntegrationIndex.md`   |
| Build and toolchain               | `docs/Build.md`                |
| Documentation format              | `docs/Conventions.md`          |

Implementation pages use a fixed structure: `Read This When`,
`Responsibilities`, `Source Map`, `Design`, `Implementation`, `Collaborators`,
`Invariants and Failure Handling`, `Change Checklist`, and
`Related Documents`.

When documentation and code disagree, inspect the source files listed under
`Source Map`; the code is authoritative. Update the matching documentation when
a code change invalidates it.

## Hard limits

- Never use vision capabilities, screenshots, image/video inspection, or
  computer-use screen capture.
- If visual confirmation is needed, ask the user to inspect it and report the
  relevant result as text.
- Prefer logs, command output, DOM data, typed APIs, and structured metrics.
- Do not run destructive Git commands. Check `git status` and `git diff` before
  editing and preserve unrelated worktree changes.
- Do not probe by starting services, browsers, or capture devices unless the
  user explicitly asks for runtime validation.

## Code style

Leave one blank line after a control-flow block unless it ends an independent
scope and nothing follows it. Separate adjacent control flows.

```cpp
if (a == 0) {
    a = 1;
}

for (auto& a : b) {
}
```

### C++

- Follow Microsoft C++ style and the repository `.clang-format`.
- Use C++20, RAII, and explicit ownership.
- Validate ABI versions, method tables, contexts, and callbacks at FFI
  boundaries.

### Rust

- Preserve `#![warn(missing_docs)]` and document unsafe behavior.
- Prefer documentation tests embedded in API doc comments.
- Do not add standalone `#[test]` functions unless the user explicitly asks for
  conventional unit tests or the behavior cannot reasonably be expressed as a
  doc test.
- Use `parking_lot` for `Mutex` and `RwLock` unless a guard must be held across
  `.await`; use Tokio synchronization only in that case.

### Organization

- Treat `struct` plus `impl` as a class boundary.
- Avoid naked single-use helper functions. Use them for genuinely reusable
  behavior, pure conversions, or required callbacks.
- Keep `main` thin: configuration, initialization, service startup, and
  shutdown.
- Respect service boundaries. Callers use public service methods instead of
  reaching into state or duplicating protocol and lifecycle logic.
- Keep related state and behavior together and expose only methods external
  code needs.

## Verification

Run scoped checks relevant to changed files:

```powershell
cargo build -p nictus-agent
cargo clippy -p nictus-core -p nictus-agent -p nictus-broker -p nictus-gateway `
  --all-targets -- -D warnings
cargo test -p nictus-core --doc
yarn workspace @nictus/core typecheck
yarn build:console
```

Format changed C++ with repository `clang-format` and changed Rust with scoped
`cargo fmt`. If `core/sender/cxx/rtc.h` changes, also rebuild the
native librtc bridge and `gateway/dist` when its public bridge changes.

Report runtime validation that remains for the user; do not perform browser,
device, audio, video, service, or USB/IP runtime checks proactively.
