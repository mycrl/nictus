# Building Nictus

> This guide covers the Windows native toolchain, dependency preparation, and
> common failures.

Nictus desktop capture, the native receiver, and the distributed SDK target
Windows x64. A complete build produces:

- the Rust agent, broker, and native console;
- the native receiver renderer;
- the shared native runtime libraries.

The first build is large because WebRTC, FFmpeg, and their dependencies are
prepared under `third_party/`.

`setup` and `build` commands are rejected outside Windows because they produce
the native D3D11 sender, receiver, rendering SDK, agent, native libraries, and
Windows distribution layout.

## Requirements

### System

- Windows 10 or Windows 11, x64.
- At least 40 GB of free disk space. More is recommended for WebRTC build
  artifacts and Rust targets.
- 16 GB of RAM recommended for the WebRTC build.
- A stable network connection to GitHub, Chromium source mirrors, NuGet, and
  the FFmpeg release host.
- Windows long-path support enabled.

### Required software

| Software                                            | Purpose                                                                |
| --------------------------------------------------- | ---------------------------------------------------------------------- |
| Git for Windows                                     | Sources, WebRTC `depot_tools`, and FFmpeg preparation                  |
| Visual Studio with **Desktop development with C++** | MSVC x64 compiler, Windows SDK, MSBuild, native headers, and libraries |
| Rust stable MSVC toolchain                          | Rust applications and native SDK                                       |
| Node.js 22 or newer                                 | Build orchestration and console tooling                                |
| Yarn 1.22                                           | Build tool dependency installation                                     |
| Python 3                                            | WebRTC build tooling                                                   |
| Windows SDK                                         | Windows APIs and native libraries                                      |

The build script can clone `depot_tools` automatically.

### NVIDIA RTX Video support

NVIDIA publishes RTX Video SDK as a portable archive: no installer or system
registration is required. `node build.js setup` downloads and extracts the
official SDK 1.1 archive to `third_party/rtx-video-sdk`, and
`.cargo/config.toml` exposes that directory as `NV_RTX_VIDEO_SDK`.

The core build uses its headers, links the x64 `nvsdk_ngx_s.lib`, and enables
the native enhancement backend. Direct Cargo builds also pick up this path
after `node build.js setup`; an explicit `NV_RTX_VIDEO_SDK` environment variable
can point to another extracted SDK.

At runtime the feature DLL (`nvngx_vsr.dll`) must be discoverable by NGX. The
development build records the SDK's `bin\Windows\x64\rel` directory as its
default feature path. Set `NICTUS_RTX_VIDEO_RUNTIME_DIR` to override it, or
place the DLL next to the host executable when distributing an application.
`build.js build` also stages `nvngx_vsr.dll` into `dist/lib` together with the
SDK license. NVIDIA's SDK terms apply; SDK files remain under ignored
`third_party/` and are not committed to this repository.

### Runtime requirement for USB input

When console input is enabled, the
[usbip-win2](https://github.com/vadimgrn/usbip-win2) client and its signed UDE
driver are required. Enable input with the Agent command-line option:

```powershell
agent.exe --input true ...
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
  `build.js`.

### 2. Install Rust

```powershell
rustup default stable-msvc
```

### 3. Install Node.js and Yarn

Install Node.js 22 or newer, then:

```powershell
npm install --global yarn@1.22.22
agent --version
yarn --version
```

### 4. Install Python

Install Python 3 and make sure it resolves from the same environment used for
the build:

```powershell
python --version
```

### 5. Optional environment variables

The build script also recognizes:

```powershell
$env:CARGO_HOME = "D:\cargo-home"
```

These are optional when the tools are discoverable through their normal
installation paths.

## Clone the repository

```powershell
git clone https://github.com/mycrl/Nictus.git
cd Nictus
git config core.longpaths true
```

## Prepare dependencies

Run the setup phase once. It installs JavaScript dependencies and prepares
WebRTC, FFmpeg, and the portable NVIDIA RTX Video SDK:

```powershell
yarn setup
```

After JavaScript dependencies are installed, the equivalent native-only command
is:

```powershell
node build.js setup
```

This step is network-intensive and can take a long time. Subsequent builds
reuse prepared dependencies under `third_party/`.

## Build everything

```powershell
yarn build
```

Equivalent command:

```powershell
node build.js build
```

## Build output

The complete distribution is written to `dist/`:

```text
dist/
  agent/
    agent.exe
    <runtime DLLs>
  broker/
    broker.exe
    Dockerfile
  console/
    console.exe
    <runtime DLLs>
  lib/
  manifest.json
```

The Agent directory contains the single headless `agent.exe` and the runtime
DLLs it needs beside the executable. The build does not create an installer or
Windows service.

## Common build options

```powershell
# Release build, the default
node build.js build

# Debug Rust artifacts
node build.js build --debug

# Clean generated distribution and native IDE build output
node build.js build --clean
```

`build.js` copies `app/broker/Dockerfile` into `dist/broker`; it does not invoke
Docker. Build the image manually when needed:

```powershell
Set-Location dist/broker
docker build --file "$PWD/Dockerfile" --tag nictus-broker:latest ../..
```

The build context is the repository root so the Dockerfile can compile the Linux
Broker inside its `rust` builder stage.

`--clean` does not delete the prepared `third_party/` dependencies.

## Verification

Run scoped checks after changing the corresponding components:

```powershell
cargo clippy -p nictus-core -p nictus-agent -p nictus-broker -p nictus-gateway -p nictus-console `
  --all-targets -- -D warnings
cargo test -p nictus-core --doc
```

Runtime capture, audio, console, and USB/IP attachment checks require a real
interactive Windows session and are not performed by the build.

## Troubleshooting

### WebRTC or FFmpeg preparation failed

Check network access and rerun:

```powershell
node build.js setup
```

### `usbip.exe` was not found

Install usbip-win2, add its application directory to `PATH`, or configure:

```powershell
$env:USBIP_EXE = "C:\Program Files\USBip\usbip.exe"
```

### USB/IP attach fails

Confirm usbip-win2 and its UDE driver are installed, reboot after driver
installation, and run the agent with the privileges required by `usbip.exe`.
