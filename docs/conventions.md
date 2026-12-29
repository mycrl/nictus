# Documentation Conventions

> This page defines a stable structure for the Nictus documentation library so an agent can locate implementation details through small indexes instead of loading the entire repository.

## Read This When

Read this page before adding, splitting, or reorganizing documentation. For a normal code investigation, start at the [top-level index](README.md).

## Indexing Rules

- Every directory contains a `README.md` that serves only as an index.
- Every index entry answers three questions: where the document is, what it solves, and which keywords identify it.
- Each topic has one primary document. Related pages link to it instead of duplicating large implementation descriptions.
- Directory levels define reading scope; filenames define the concrete topic. Avoid vague names such as `misc.md`.
- Source paths are relative to the repository root, for example `core/sender/src/session/mod.rs`.

## Implementation Page Template

Implementation pages use the following fixed structure:

1. `# Title`
2. A one-sentence summary.
3. `## Read This When`
4. `## Responsibilities`
5. `## Source Map`
6. `## Design`
7. `## Implementation`
8. `## Collaborators`
9. `## Invariants and Failure Handling`
10. `## Change Checklist`
11. `## Related Documents`

The `Change Checklist` contains only the smallest directly relevant compile, lint, or type checks. It does not imply that hardware, audio, camera, or runtime behavior was validated.

## Recommended Agent Read Order

1. Start at the [top-level index](README.md) and choose `architecture`, `core`, or `integration`.
2. Read that directory's `README.md` and use the descriptions and keywords to reduce the search space.
3. Read the most relevant implementation page.
4. Follow only the directly relevant links under `Related Documents`.
5. Treat the files listed under `Source Map` as the final source of truth before editing.

Common entry points:

| Task                                    | Recommended entry                                                                                          |
| --------------------------------------- | ---------------------------------------------------------------------------------------------------------- |
| Add Nictus to an app or Unreal project | [Integrating Nictus](integration/getting-started.md)                                                       |
| Understand the complete video path      | [End-to-end flows](architecture/flows.md)                                                                  |
| Change the native media session         | [Native MediaSession](core/sender/sdk/media-session.md)                                                    |
| Change monitor/window capture           | [Capture media session](core/sender/sdk/capture-session.md)                                                |
| Change GPU textures or conversion       | [Graphics index](core/sender/graphics/README.md)                                                           |
| Change an encoder backend               | [Encoder backends](core/sender/codec/encoder-backends.md)                                                  |
| Change browser presentation             | [Render index](core/receiver/render/README.md)                                                             |
| Change remote input                     | [Native input index](core/sender/input/README.md) or [Receiver input index](core/receiver/input/README.md) |
| Change signaling or the broker          | [Gateway overview](integration/gateway.md)                                                                 |

## Documentation Boundaries

- `architecture` explains cross-module behavior and sequencing.
- `core/sender` explains the native Rust/C++ sender.
- `core/receiver` explains the TypeScript browser receiver.
- `integration` explains how the reference applications compose the SDKs.
- [build.md](build.md) is the toolchain and build entry point inside this documentation library; implementation pages do not duplicate build-environment instructions.

## Update Rules

| Code change                                | Documentation to update                                  |
| ------------------------------------------ | -------------------------------------------------------- |
| Public SDK type or lifecycle               | The owning module page and `architecture/lifecycle.md`   |
| Video flow or texture ownership            | `architecture/flows.md`, graphics, codec, or rtc pages |
| WebRTC ABI, method tables, or C++ boundary | `core/sender/rtc/abi-peer.md` and `codec-bridge.md` |
| Browser presentation backend               | `core/receiver/render/*`                                 |
| Input wire protocol                        | Both sender and receiver input protocol pages            |
| Agent, Broker, or Console flow             | `integration/*`                                          |

## Related Documents

- [Top-level index](README.md)
- [System overview](architecture/system.md)
