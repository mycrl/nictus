# USB/IP HID Injection

> Nictus exposes a synthetic USB HID device over a loopback USB/IP server, attaches it with `usbip.exe`, and sends keyboard, relative mouse, and absolute mouse reports through separate report IDs.

## Read This When

Read this page before changing HID descriptors, key mapping, mouse report layout, USB/IP setup, wheel behavior, or cleanup.

## Responsibilities

- Locate `usbip.exe`.
- Start a loopback simulated USB/IP server.
- Attach and later detach one synthetic HID device.
- Maintain keyboard and mouse state across partial reports.
- Convert scan codes, buttons, movement, and wheel deltas into HID reports.

## Source Map

| Item                           | Path                                           |
| ------------------------------ | ---------------------------------------------- |
| USB/IP service and HID handler | `core/sender/src/input/service.rs`             |
| Input messages                 | `core/sender/src/input/mod.rs`                 |
| Windows scan-code conversion   | `core/sender/src/input/service.rs::key_to_hid` |

## Design

### Synthetic Device

The service builds one USB device with:

```text
bus id      0-0-0
vendor id   0x4E43
product id  0x0001
USB version 2.0
```

It exposes a HID interface and one interrupt IN endpoint. The report descriptor contains three collections:

| Report ID | Collection     | Report length |
| --------- | -------------- | ------------- |
| 1         | Keyboard       | 9 bytes       |
| 2         | Relative mouse | 8 bytes       |
| 3         | Absolute mouse | 8 bytes       |

Buttons remain in the relative mouse collection even while pointer movement uses the absolute report. This prevents one physical button state from being split across independently enumerated mouse devices.

### Process Boundary

The USB/IP server listens on IPv4 loopback port 3240 in `nictus-usbip`. Device attachment is performed by invoking:

```text
usbip attach -r 127.0.0.1 -b 0-0-0
```

The executable is resolved from:

1. `USBIP_EXE`.
2. Standard USBip Program Files directories.
3. `usbip.exe` on `PATH`.

The service parses the attached port from command output so it can detach the correct device.

## Implementation

### Keyboard State

The HID handler stores:

- Modifier bitmap.
- Six keyboard usage slots.

Virtual keys are mapped to extended scan codes with `MapVirtualKeyW`. Scan codes are then translated through a static table to HID usages. Modifier scan codes update the modifier bitmap.

A key-down is ignored if the usage is already present. If a new non-modifier key cannot fit into six slots, the event is rejected as unsupported.

### Mouse State

The handler stores five button bits, the latest absolute position, and vertical/horizontal wheel remainders.

- Relative movement is split into `i16`-sized reports.
- Absolute input is scaled from `0..=65535` to `0..=32767`.
- Wheel input is accumulated in units of 120.
- Vertical wheel delta is negated at the Windows boundary.
- Horizontal wheel delta keeps its sign.
- Multi-step motion and wheel deltas are split into multiple reports.

### Report Queue

Injected reports enter a native HID queue limited to 64 reports. If full, the oldest queued report is discarded before appending the new report.

### Release and Detach

`UsbIp::drop` performs:

1. Clear modifiers, keys, and buttons.
2. Queue an empty keyboard report and an empty relative mouse report.
3. Pause briefly for the reports to drain.
4. Run `usbip detach -p <port>` when a port was discovered.
5. Stop and join the USB/IP server thread.

## Collaborators

| Collaborator          | Interaction                                  |
| --------------------- | -------------------------------------------- |
| Input worker          | Serially calls the HID service on one thread |
| Browser receiver      | Produces matching keyboard/mouse messages    |
| Windows Raw Input     | Sees a real synthetic USB keyboard and mouse |
| `CaptureMediaSession` | Owns the input worker and triggers teardown  |

## Invariants and Failure Handling

- Keyboard and mouse state is cumulative across partial events.
- All held keys and buttons are released before detach.
- Report IDs and descriptor layout are ABI for the attached device.
- Full report queues drop the oldest report.
- Input cannot be represented by the descriptor returns `UnsupportedEvent`.
- USB/IP or `usbip.exe` failures are typed input errors.
- Shutdown detaches before the USB/IP server thread is joined.

## Change Checklist

```powershell
cargo build -p nictus-agent
cargo clippy -p nictus-core -p nictus-agent --all-targets -- -D warnings
```

USB/IP installation, device attachment, Raw Input behavior, and game pointer capture require user validation on Windows.

## Related Documents

- [Protocol and worker](CoreSenderInputProtocolAndWorker.md)
- [Browser mouse and keyboard capture](CoreReceiverInput.md)
