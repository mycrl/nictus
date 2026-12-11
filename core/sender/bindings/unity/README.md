# Nictus Core for Unity

`com.nictus.core` is the Windows x64 sender SDK package for Unity.

Requirements:

- Unity 2022.3 or newer.
- Direct3D 12 for shared texture submission.
- A gateway package or application-owned signaling transport.

The package is independent from `com.nictus.gateway`. An agent application
normally owns both packages:

```text
Gateway SessionOpened
  -> Core Session.Create

Core Signal event
  -> Gateway SendSignal

Gateway SessionSignal event
  -> Core ReceiveSignal

Gateway SessionClosed
  -> Core Close
```

Gateway and Core own separate signaling JSON contracts. The application maps
Gateway description fields (`type`) to the Core SessionDescription field
(`kind`) and maps the corresponding Signal variant names. The Unity package
does not reference the gateway package or its generated protocol types.

## Session configuration

`CoreSession.Create` accepts UTF-8 JSON in this shape:

```json
{
  "session": {
    "id": "session-id",
    "settings": {
      "codec": "h264",
      "resolution": {
        "width": 1920,
        "height": 1080
      },
      "fps": 60,
      "bitrateKbps": 12000
    },
    "iceServers": []
  },
  "audioEnabled": true
}
```

## Shared D3D12 video

Create a `CoreRuntime` on Unity's adapter so shared engine resources and Core
encoding use the same GPU:

```csharp
CoreRuntime.Initialize();

CoreOptions options = CoreOptions.CreateDefault();
if (D3D12SharedVideo.TryGetAdapterLuid(out uint low, out int high))
{
    options.UseAdapter(low, high);
}

CoreRuntime runtime = CoreRuntime.Create(options);
CoreSessionDispatcher dispatcher =
    CoreSessionDispatcher.Create("Nictus Core", runtime, configJson);
dispatcher.InitializeSharedD3D12(1920, 1080);
```

Submit an engine render texture after its rendering has been queued:

```csharp
dispatcher.SubmitTexture(camera.targetTexture, sourceState: 0);
```

The native adapter copies the texture into a shared ring. A source copy is
dropped when no ring slot is free. `TextureReleased` is handled by the
dispatcher before application event listeners run.

The caller must submit on the render or submission thread where Unity's D3D12
frame fence is valid. Do not read back the texture on the CPU.

## Audio

Engine audio is pushed as interleaved stereo float32 at 48 kHz. The dispatcher
accepts arbitrary callback sizes and reblocks them to 480 frames:

```csharp
void OnAudioFilterRead(float[] data, int channels)
{
    if (channels == 2)
    {
        dispatcher.PushAudio(data);
    }
}
```

## Input

`InputReceived` delivers copied keyboard and mouse events on Unity's main
thread. The package does not inject input into a specific Unity input backend.
Map the scan code or virtual key into the project's Input System, legacy Input
API, or gameplay action layer.

## Native files

`nictus-core.dll` owns WebRTC and FFmpeg media. `nictus-core-unity.dll` is the
small D3D12 shared-ring adapter. FFmpeg runtime DLLs are loaded from the same
plugin directory.
