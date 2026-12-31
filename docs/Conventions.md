# Documentation Conventions

> This page defines a stable structure for the Nictus documentation library so an agent can locate implementation details through small indexes instead of loading the entire repository.

## Read This When

Read this page before adding, splitting, or reorganizing documentation. For a normal code investigation, start at the [top-level index](README.md).

## Naming and Indexing Rules

- Store every documentation page directly under `docs`; do not create nested
  documentation directories.
- Encode the logical path in a PascalCase filename prefix. For example,
  `core/sender/codec/encoder-backends.md` becomes
  `CoreSenderCodecEncoderBackends.md`.
- Do not repeat the final path segment twice. For example,
  `core/receiver/input/input.md` becomes `CoreReceiverInput.md`.
- Use `README.md` only for the top-level documentation index. Every scoped
  index uses the PascalCase scope prefix followed by `Index`, such as
  `CoreSenderCodecIndex.md`.
- Every index entry answers three questions: where the document is, what it solves, and which keywords identify it.
- Each topic has one primary document. Related pages link to it instead of duplicating large implementation descriptions.
- Filename prefixes define reading scope; the remaining PascalCase words define
  the concrete topic. Avoid vague names such as `Misc.md`.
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

1. Start at the [top-level index](README.md) and choose an `Architecture`,
   `Core`, or `Integration` prefix.
2. Read the matching `*Index.md` page and use the descriptions and keywords to
   reduce the search space.
3. Read the most relevant implementation page.
4. Follow only the directly relevant links under `Related Documents`.
5. Treat the files listed under `Source Map` as the final source of truth before editing.

Common entry points:

| Task                                    | Recommended entry                                                                                          |
| --------------------------------------- | ---------------------------------------------------------------------------------------------------------- |
| Add Nictus to an app or Unreal project | [Integrating Nictus](IntegrationGettingStarted.md)                                                       |
| Understand the complete video path      | [End-to-end flows](ArchitectureFlows.md)                                                                  |
| Change the native media session         | [Native MediaSession](CoreSenderSdkMediaSession.md)                                                    |
| Change monitor/window capture           | [Capture media session](CoreSenderSdkCaptureSession.md)                                                |
| Change GPU textures or conversion       | [Graphics index](CoreSenderGraphicsIndex.md)                                                           |
| Change an encoder backend               | [Encoder backends](CoreSenderCodecEncoderBackends.md)                                                  |
| Change browser presentation             | [Render index](CoreReceiverRenderIndex.md)                                                             |
| Change remote input                     | [Native input index](CoreSenderInputIndex.md) or [Receiver input index](CoreReceiverInputIndex.md) |
| Change signaling or the broker          | [Gateway overview](IntegrationGateway.md)                                                                 |

## Documentation Boundaries

- `Architecture*` explains cross-module behavior and sequencing.
- `CoreSender*` explains the native Rust/C++ sender.
- `CoreReceiver*` explains the TypeScript browser receiver.
- `Integration*` explains how the reference applications compose the SDKs.
- [Build.md](Build.md) is the toolchain and build entry point inside this documentation library; implementation pages do not duplicate build-environment instructions.

## Update Rules

| Code change                                | Documentation to update                                  |
| ------------------------------------------ | -------------------------------------------------------- |
| Public SDK type or lifecycle               | The owning module page and `ArchitectureLifecycle.md`   |
| Video flow or texture ownership            | `ArchitectureFlows.md`, graphics, codec, or rtc pages |
| WebRTC ABI, method tables, or C++ boundary | `CoreSenderRtcAbiPeer.md` and `CoreSenderRtcCodecBridge.md` |
| Browser presentation backend               | `CoreReceiverRender*`                                    |
| Input wire protocol                        | Both sender and receiver input protocol pages            |
| Agent, Broker, or Console flow             | `IntegrationApps*` and `IntegrationIndex.md`             |

## Related Documents

- [Top-level index](README.md)
- [System overview](ArchitectureSystem.md)
