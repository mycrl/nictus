# Building Nictus

> This guide covers cross-platform gateway builds, the Windows native
> toolchain, dependency preparation, and common failures.

The Nictus capture and streaming SDK targets Windows x64. The
WebAssembly gateway and browser console can be built from Bash on Linux,
macOS, or WSL. A complete Windows build produces:

- the Rust agent, broker, and video trainer;
- the console renderer and WebAssembly gateway;
- the shared native runtime libraries.

The first build is large because WebRTC, FFmpeg, and their dependencies are
prepared under `third_party/`.

## Build the gateway on Linux, macOS, or WSL

Gateway-only builds have no Windows native dependency and work from Bash:

```bash
node --version
yarn --version
rustup target add wasm32-unknown-unknown
yarn install --frozen-lockfile
yarn build:gateway
```

`wasm-pack` is installed with Cargo automatically when it is missing. The
equivalent direct command is:

```bash
node build.ts gateway
```

Full `setup` and `build` commands are intentionally rejected outside Windows
because they produce the native D3D11 capture SDK, agent, native libraries, and
Windows distribution layout. Use `yarn build:console` on any supported host when
only the browser application is needed.

## Requirements

### System

- Windows 10 or Windows 11, x64.
- At least 40 GB of free disk space. More is recommended for WebRTC build
  artifacts and Rust targets.
- 16 GB of RAM recommended for the WebRTC build.
- A stable network connection to GitHub, Chromium source mirrors, and the
  FFmpeg release host.
- Windows long-path support enabled.

### Required software

| Software                                            | Purpose                                                                |
| --------------------------------------------------- | ---------------------------------------------------------------------- |
| Git for Windows                                     | Sources and WebRTC `depot_tools`                                       |
| Visual Studio with **Desktop development with C++** | MSVC x64 compiler, Windows SDK, MSBuild, native headers, and libraries |
| Rust stable MSVC toolchain                          | Rust applications, native SDK, and WebAssembly gateway                 |
| `wasm32-unknown-unknown` Rust target                | Console gateway WebAssembly                                            |
| Node.js 22.18 or newer                              | Build orchestration and console tooling                                |
| Yarn 1.22                                           | Workspace installation and renderer builds                             |
| Python 3                                            | WebRTC tooling                                                         |
| LLVM with `libclang`                                | Rust `bindgen` generation for the librtc C ABI                         |
| Windows SDK                                         | Windows APIs and native libraries                                      |

The build script can clone `depot_tools` automatically. It can also install
`wasm-pack` if it is not already available.

### Runtime requirement for USB input

When console input is enabled, the
[usbip-win2](https://github.com/vadimgrn/usbip-win2) client and its signed UDE
driver are required. Set `"input": true` on a monitor source in `agent.json`
before starting the Agent:

```powershell
agent.exe --config D:\Nictus\agent.json
```

Nictus starts a loopback USB/IP server and connects it with `usbip.exe`.
`USBIP_EXE` can override the executable path. The default discovery paths are:

```text
C:\Program Files\USBip\usbip.exe
C:\Program Files (x86)\USBip\usbip.exe
```

Disable input when usbip-win2 is unavailable.

## Install the toolchain

The following commands are examples. Install paths may differ, but the required
executables must be available through `PATH`, Visual Studio, or the supported
environment variables.

### 1. Install Visual Studio C++ tools

In Visual Studio Installer, install:

- **Desktop development with C++**
- MSVC x64 build tools
- Windows 10/11 SDK
- C++ CMake tools may remain installed, but CMake is not used by
  `build.ts`.

### 2. Install Rust

```powershell
rustup default stable-msvc
rustup target add wasm32-unknown-unknown
```

### 3. Install Node.js and Yarn

Install Node.js 22.18 or newer, then:

```powershell
npm install --global yarn@1.22.22
node --version
yarn --version
```

### 4. Install Python and LLVM

Install Python 3 and LLVM. Rust `bindgen` uses LLVM's `libclang` when generating
the librtc bindings. Make sure `python` resolves and either add LLVM's `bin`
directory to `PATH` or set `LIBCLANG_PATH`:

```powershell
python --version
$env:LIBCLANG_PATH = "C:\Program Files\LLVM\bin"
```

### 5. Optional environment variables

Set `CARGO` only when Cargo is not resolved from `PATH`:

```powershell
$env:CARGO = "D:\cargo-home\bin\cargo.exe"
```

## Clone the repository

```powershell
git clone https://github.com/mycrl/Nictus.git
cd Nictus
git config core.longpaths true
```

## Prepare dependencies

Run the setup phase once. It installs JavaScript dependencies and prepares
WebRTC and FFmpeg:

```powershell
yarn setup
```

Equivalent command:

```powershell
node build.ts setup
```

This step is network-intensive and can take a long time. Subsequent builds
reuse prepared dependencies under `third_party/`.

## Build everything

```powershell
yarn build
```

Equivalent command:

```powershell
node build.ts build
```

## Build output

The complete distribution is written to `dist/`:

```text
dist/
  agent/
    agent.exe
    <runtime DLLs>
  broker/
  console/
  lib/
  trainer/
    nictus-trainer.exe
    nictus-validate.exe
    models/
    checkpoints/
    <runtime DLLs>
  plugins/
    unreal/
      NictusCore/
        Source/
        ThirdParty/Nictus/
      NictusAgentBridge/
        Source/
        ThirdParty/AgentBridge/
  manifest.json
```

The Agent directory contains the standalone `agent.exe`, `agent.json`, and the
runtime DLLs it loads directly from its directory. The Agent reads
`./agent.json` from its working directory by default; `--config` selects another
path.
Distribution staging copies the template from
[`app/agent/agent.json`](../app/agent/agent.json) and preserves an existing
`dist/agent/agent.json` on later builds. The Agent has no Windows service,
installer, or child worker executable.

The Trainer directory contains the standalone `nictus-trainer.exe` and
`nictus-validate.exe` binaries plus the FFmpeg runtime DLLs they load. The
applications can train or visually validate a model from a supplied input video
without relying on the rest of the SDK distribution. Normal distribution
staging replaces only build-owned files and preserves `trainer/models` and
`trainer/checkpoints`.

The Unreal directory contains two independently installable Plugins.
`NictusCore` contains the Core C ABI, import library, `nictus-core.dll`, and
required FFmpeg runtime DLLs. `NictusAgentBridge` depends on it and contains the
Rust bridge C ABI, import library, and `nictus_agent_bridge.dll`. The build
stages both packages directly; it does not invoke Unreal Editor or compile an
Unreal project.

Copy the installable directories into the target Unreal project's `Plugins`
directory and rebuild that project with Unreal Build Tool. The repository build
never modifies an Unreal project or invokes Unreal packaging.

## Common build options

```powershell
# Release build, the default
node build.ts build

# Debug Rust artifacts
node build.ts build --debug

# Reuse installed JavaScript dependencies
node build.ts build --skip-install

# Reuse an existing console build
node build.ts build --skip-console

# Skip native/Rust host rebuilds
node build.ts build --skip-native --skip-rust

# Clean generated distribution and native IDE build output
node build.ts build --clean
```

`--clean` removes generated native build output and refreshes generated
distribution directories. It preserves the prepared `third_party/`
dependencies and trainer user data under `dist/trainer/models` and
`dist/trainer/checkpoints`.

## Verification

Run scoped checks after changing the corresponding components:

```powershell
yarn check:build
cargo clippy -p nictus-core -p nictus-agent -p nictus-broker -p nictus-gateway `
  --all-targets -- -D warnings
cargo test -p nictus-core --doc

yarn workspace @nictus/core typecheck
yarn build:console
```

Runtime capture, audio, console, and USB/IP attachment checks require a real
interactive Windows session and are not performed by the build.

## Troubleshooting

### `libclang` was not found

Add LLVM's `bin` directory to `PATH` or set `LIBCLANG_PATH` explicitly.

### WebRTC or FFmpeg preparation failed

Check network access and rerun:

```powershell
node build.ts setup
```

### `usbip.exe` was not found

Install usbip-win2, add its application directory to `PATH`, or configure:

```powershell
$env:USBIP_EXE = "C:\Program Files\USBip\usbip.exe"
```

### USB/IP attach fails

Confirm usbip-win2 and its UDE driver are installed, reboot after driver
installation, and run the agent with the privileges required by `usbip.exe`.

### Staging fails because `dist/agent/agent.exe` is in use

Close any running Agent copied from `dist/agent`, then rerun the build.
