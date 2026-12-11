#nullable enable

using System;
using System.Collections.Concurrent;
using UnityEngine;

namespace Nictus.Core
{
    /// <summary>
    /// Unity main-thread owner and event dispatcher for one Core session.
    ///
    /// Native events are copied before entering a concurrent queue and are
    /// broadcast from Update. The dispatcher owns the CoreSession handle.
    /// </summary>
    public sealed class CoreSessionDispatcher : MonoBehaviour, ICoreObserver
    {
        private const int AudioChannels = 2;
        private const int AudioFramesPerBlock = 480;
        private const int AudioSamplesPerBlock = AudioFramesPerBlock * AudioChannels;

        private readonly ConcurrentQueue<CoreEvent> events = new();
        private readonly object audioLock = new();
        private float[] audioBuffer = Array.Empty<float>();
        private int audioCount;
        private long audioTimestampMs;
        private bool disposed;

        /// <summary>
        /// Creates a persistent dispatcher and asynchronous session.
        /// </summary>
        public static CoreSessionDispatcher Create(
            string name,
            CoreRuntime runtime,
            string configJson,
            bool dontDestroyOnLoad = true)
        {
            if (string.IsNullOrWhiteSpace(name))
            {
                throw new ArgumentException("A dispatcher name is required.", nameof(name));
            }

            GameObject gameObject = new GameObject(name);
            if (dontDestroyOnLoad)
            {
                DontDestroyOnLoad(gameObject);
            }

            CoreSessionDispatcher dispatcher = gameObject.AddComponent<CoreSessionDispatcher>();
            dispatcher.Session = CoreSession.Create(runtime, configJson, dispatcher);
            dispatcher.audioTimestampMs = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();

            return dispatcher;
        }

        /// <summary>
        /// Owned native media session.
        /// </summary>
        public CoreSession Session { get; private set; } = null!;

        /// <summary>
        /// Optional Unity D3D12 texture source adapter.
        /// </summary>
        public D3D12SharedVideo? SharedVideo { get; private set; }

        /// <summary>
        /// Copies native events into the main-thread queue.
        /// </summary>
        public void OnEvent(CoreEvent value)
        {
            if (!disposed)
            {
                events.Enqueue(value);
            }
        }

        /// <summary>
        /// Broadcasts every event on the Unity main thread.
        /// </summary>
        public event Action<CoreEvent>? EventReceived;

        /// <summary>
        /// Broadcasts remote keyboard and mouse events on the Unity main thread.
        /// </summary>
        public event Action<CoreInputEvent>? InputReceived;

        /// <summary>
        /// Creates the Unity D3D12 shared texture adapter.
        /// </summary>
        public D3D12SharedVideo InitializeSharedD3D12(
            uint width,
            uint height,
            uint slotCount = 4)
        {
            if (SharedVideo != null)
            {
                throw new InvalidOperationException("Shared D3D12 video is already initialized.");
            }

            SharedVideo = new D3D12SharedVideo(Session, width, height, slotCount);

            return SharedVideo;
        }

        /// <summary>
        /// Starts local offer generation.
        /// </summary>
        public CoreStatus StartSession()
        {
            return Session.Start();
        }

        /// <summary>
        /// Forwards one UTF-8 JSON Signal to the session.
        /// </summary>
        public CoreStatus ReceiveSignal(string signalJson)
        {
            return Session.ReceiveSignal(signalJson);
        }

        /// <summary>
        /// Copies and submits one Unity D3D12 texture.
        /// </summary>
        public CoreStatus SubmitTexture(
            Texture source,
            int sourceState = 0,
            ulong timestampNs = 0)
        {
            D3D12SharedVideo video = SharedVideo ??
                throw new InvalidOperationException("Shared D3D12 video is not initialized.");

            return video.Submit(source, sourceState, timestampNs);
        }

        /// <summary>
        /// Buffers engine audio and submits fixed 10 ms Core blocks.
        ///
        /// This method may be called from Unity's audio thread.
        /// </summary>
        public void PushAudio(ReadOnlySpan<float> interleavedStereo48k)
        {
            lock (audioLock)
            {
                EnsureAudioCapacity(interleavedStereo48k.Length);
                interleavedStereo48k.CopyTo(audioBuffer.AsSpan(audioCount));
                audioCount += interleavedStereo48k.Length;

                while (audioCount >= AudioSamplesPerBlock)
                {
                    CoreStatus status = Session.SubmitAudio(
                        audioBuffer.AsSpan(0, AudioSamplesPerBlock),
                        audioTimestampMs);
                    audioTimestampMs += 10;

                    audioCount -= AudioSamplesPerBlock;
                    if (audioCount > 0)
                    {
                        audioBuffer.AsSpan(AudioSamplesPerBlock, audioCount)
                            .CopyTo(audioBuffer.AsSpan());
                    }

                    if (status != CoreStatus.Ok)
                    {
                        break;
                    }
                }
            }
        }

        /// <summary>
        /// Closes and releases the owned native session.
        /// </summary>
        public void Close()
        {
            DisposeSession();
        }

        private void Update()
        {
            while (events.TryDequeue(out CoreEvent? value))
            {
                if (value == null)
                {
                    continue;
                }
                if (value.Kind == CoreEventKind.TextureReleased)
                {
                    SharedVideo?.ReleaseSlot(value.SlotId);
                }
                if (value.Kind == CoreEventKind.Input)
                {
                    InputReceived?.Invoke(value.Input);
                }

                EventReceived?.Invoke(value);
            }
        }

        private void OnDestroy()
        {
            DisposeSession();
        }

        private void EnsureAudioCapacity(int additional)
        {
            int required = audioCount + additional;
            if (required <= audioBuffer.Length)
            {
                return;
            }

            int capacity = Math.Max(AudioSamplesPerBlock * 2, audioBuffer.Length * 2);
            while (capacity < required)
            {
                capacity *= 2;
            }

            Array.Resize(ref audioBuffer, capacity);
        }

        private void DisposeSession()
        {
            if (disposed)
            {
                return;
            }

            disposed = true;
            SharedVideo?.Dispose();
            SharedVideo = null;
            Session.Dispose();
            while (events.TryDequeue(out _))
            {
            }
            EventReceived = null;
            InputReceived = null;
        }
    }
}
