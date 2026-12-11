#nullable enable

using System;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32.SafeHandles;

namespace Nictus.Core
{
    /// <summary>
    /// Result of a local Nictus Core operation or asynchronous event.
    /// </summary>
    public enum CoreStatus
    {
        Ok = 0,
        InvalidArgument = 1,
        InvalidState = 2,
        Closed = 3,
        Cancelled = 4,
        Timeout = 5,
        WouldBlock = 6,
        QueueFull = 7,
        RemoteError = 8,
        ProtocolError = 9,
        InternalError = 10,
        Unsupported = 11,
    }

    /// <summary>
    /// Kind of event delivered by a native media session.
    /// </summary>
    public enum CoreEventKind
    {
        None = 0,
        Ready = 1,
        Signal = 2,
        State = 3,
        Input = 4,
        TextureReleased = 5,
        Error = 6,
        Closed = 7,
    }

    /// <summary>
    /// Input event discriminator.
    /// </summary>
    public enum CoreInputKind
    {
        None = 0,
        Keyboard = 1,
        MouseMoveRelative = 2,
        MouseMoveAbsolute = 3,
        MouseButton = 4,
        MouseWheel = 5,
        MouseHorizontalWheel = 6,
    }

    /// <summary>
    /// How a keyboard event identifies its key.
    /// </summary>
    public enum CoreKeyKind
    {
        None = 0,
        Virtual = 1,
        Scan = 2,
    }

    /// <summary>
    /// Append-only runtime and session command options.
    /// </summary>
    [StructLayout(LayoutKind.Sequential)]
    public struct CoreOptions
    {
        public uint StructSize;
        public uint CommandCapacity;
        public uint Flags;
        public uint Reserved0;
        public uint AdapterLuidLow;
        public int AdapterLuidHigh;
        public ulong Reserved1;
        public ulong Reserved2;

        /// <summary>
        /// Creates default options.
        /// </summary>
        public static CoreOptions CreateDefault()
        {
            return new CoreOptions
            {
                StructSize = (uint)Marshal.SizeOf<CoreOptions>(),
            };
        }

        /// <summary>
        /// Selects an explicit adapter LUID.
        /// </summary>
        public void UseAdapter(uint low, int high)
        {
            Flags |= NativeMethods.OptionUseAdapterLuid;
            AdapterLuidLow = low;
            AdapterLuidHigh = high;
        }
    }

    /// <summary>
    /// Managed copy of one native session event.
    /// </summary>
    public sealed class CoreEvent
    {
        public CoreEvent(
            CoreEventKind kind,
            CoreStatus status,
            ulong slotId,
            byte[] data,
            string? message,
            CoreInputEvent input)
        {
            Kind = kind;
            Status = status;
            SlotId = slotId;
            Data = data;
            Message = message;
            Input = input;
        }

        public CoreEventKind Kind { get; }

        public CoreStatus Status { get; }

        public ulong SlotId { get; }

        public byte[] Data { get; }

        public string? Message { get; }

        public CoreInputEvent Input { get; }

        /// <summary>
        /// Copies the payload as UTF-8 text.
        /// </summary>
        public string GetText()
        {
            return Data.Length == 0 ? string.Empty : Encoding.UTF8.GetString(Data);
        }
    }

    /// <summary>
    /// Blittable typed input payload.
    /// </summary>
    [StructLayout(LayoutKind.Sequential)]
    public struct CoreInputEvent
    {
        public int Kind;
        public int KeyKind;
        public ushort KeyCode;
        public byte Extended;
        public int KeyboardState;
        public int MouseButton;
        public int MouseState;
        public int Dx;
        public int Dy;
        public ushort X;
        public ushort Y;
        public int Wheel;
        public long TimestampMs;
    }

    /// <summary>
    /// Receives copied native events. Implementations may run on native threads.
    /// </summary>
    public interface ICoreObserver
    {
        void OnEvent(CoreEvent value);
    }

    /// <summary>
    /// Creation failure for one native Core handle.
    /// </summary>
    public sealed class CoreException : Exception
    {
        public CoreException(CoreStatus status)
            : base($"Nictus Core operation failed: {status}")
        {
            Status = status;
        }

        public CoreStatus Status { get; }
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct NativeCoreInputEvent
    {
        public int Kind;
        public int KeyKind;
        public ushort KeyCode;
        public byte Extended;
        public int KeyboardState;
        public int MouseButton;
        public int MouseState;
        public int Dx;
        public int Dy;
        public ushort X;
        public ushort Y;
        public int Wheel;
        public long TimestampMs;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct NativeCoreEvent
    {
        public CoreEventKind Kind;
        public CoreStatus Status;
        public ulong SlotId;
        public IntPtr Data;
        public ulong DataSize;
        public IntPtr Message;
        public NativeCoreInputEvent Input;
        public ulong Reserved0;
        public ulong Reserved1;
        public ulong Reserved2;
        public ulong Reserved3;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct NativeCoreObserver
    {
        public uint StructSize;
        public IntPtr Context;
        public IntPtr OnEvent;
    }

    internal sealed class ObserverState
    {
        public ObserverState(ICoreObserver observer)
        {
            Observer = observer;
        }

        public ICoreObserver Observer { get; }

        public Exception? Failure { get; set; }
    }

    internal sealed class RuntimeSafeHandle : SafeHandleZeroOrMinusOneIsInvalid
    {
        public RuntimeSafeHandle(IntPtr value)
            : base(true)
        {
            SetHandle(value);
        }

        protected override bool ReleaseHandle()
        {
            NativeMethods.RuntimeDestroy(handle);

            return true;
        }
    }

    internal sealed class SessionSafeHandle : SafeHandleZeroOrMinusOneIsInvalid
    {
        private readonly GCHandle context;

        public SessionSafeHandle(IntPtr value, GCHandle callbackContext)
            : base(true)
        {
            context = callbackContext;
            SetHandle(value);
        }

        protected override bool ReleaseHandle()
        {
            NativeMethods.SessionDestroy(handle);
            context.Free();

            return true;
        }
    }

    /// <summary>
    /// Owning handle for the process-level media runtime.
    /// </summary>
    public sealed class CoreRuntime : IDisposable
    {
        private readonly RuntimeSafeHandle handle;
        private bool disposed;

        private CoreRuntime(RuntimeSafeHandle value)
        {
            handle = value;
        }

        public static uint AbiVersion => NativeMethods.GetAbiVersion();

        public static uint JsonApiVersion => NativeMethods.GetJsonApiVersion();

        /// <summary>
        /// Initializes process-wide native state.
        /// </summary>
        public static CoreStatus Initialize()
        {
            return NativeMethods.Initialize();
        }

        /// <summary>
        /// Releases process-wide state after all runtimes and sessions are gone.
        /// </summary>
        public static void Shutdown()
        {
            NativeMethods.nictus_core_shutdown();
        }

        /// <summary>
        /// Creates one process-level runtime.
        /// </summary>
        public static CoreRuntime Create(CoreOptions? options = null)
        {
            CoreOptions value = options ?? CoreOptions.CreateDefault();
            CoreStatus status = NativeMethods.RuntimeCreate(ref value, out IntPtr pointer);
            if (status != CoreStatus.Ok)
            {
                throw new CoreException(status);
            }

            return new CoreRuntime(new RuntimeSafeHandle(pointer));
        }

        /// <summary>
        /// Releases process-wide native state after all handles are disposed.
        /// </summary>
        public void Dispose()
        {
            if (disposed)
            {
                return;
            }

            handle.Dispose();
            disposed = true;
            GC.SuppressFinalize(this);
        }

        internal RuntimeSafeHandle Handle
        {
            get
            {
                ThrowIfDisposed();

                return handle;
            }
        }

        private void ThrowIfDisposed()
        {
            if (disposed)
            {
                throw new ObjectDisposedException(nameof(CoreRuntime));
            }
        }
    }

    /// <summary>
    /// Owning handle for one asynchronous WebRTC media session.
    /// </summary>
    public sealed unsafe class CoreSession : IDisposable
    {
        [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
        private delegate void EventCallback(IntPtr context, IntPtr value);

        private static readonly EventCallback EventHandler = OnEvent;

        private readonly SessionSafeHandle handle;
        private bool disposed;

        private CoreSession(SessionSafeHandle value)
        {
            handle = value;
        }

        /// <summary>
        /// Creates one session and installs a native observer.
        /// </summary>
        public static CoreSession Create(
            CoreRuntime runtime,
            string configJson,
            ICoreObserver observer,
            CoreOptions? options = null)
        {
            if (runtime == null)
            {
                throw new ArgumentNullException(nameof(runtime));
            }
            if (observer == null)
            {
                throw new ArgumentNullException(nameof(observer));
            }

            byte[] config = Encoding.UTF8.GetBytes(configJson);
            ObserverState state = new ObserverState(observer);
            GCHandle context = GCHandle.Alloc(state, GCHandleType.Normal);
            CoreOptions value = options ?? CoreOptions.CreateDefault();
            NativeCoreObserver native = new NativeCoreObserver
            {
                StructSize = (uint)Marshal.SizeOf<NativeCoreObserver>(),
                Context = GCHandle.ToIntPtr(context),
                OnEvent = Marshal.GetFunctionPointerForDelegate(EventHandler),
            };

            fixed (byte* configPointer = config)
            {
                CoreStatus status = NativeMethods.SessionCreate(
                    runtime.Handle,
                    configPointer,
                    checked((ulong)config.Length),
                    ref value,
                    ref native,
                    out IntPtr session);

                if (status != CoreStatus.Ok)
                {
                    context.Free();

                    throw new CoreException(status);
                }

                return new CoreSession(new SessionSafeHandle(session, context));
            }
        }

        public CoreStatus Start()
        {
            ThrowIfDisposed();

            return NativeMethods.SessionStart(handle);
        }

        public CoreStatus ReceiveSignal(string signalJson)
        {
            ThrowIfDisposed();
            byte[] bytes = Encoding.UTF8.GetBytes(signalJson);

            fixed (byte* pointer = bytes)
            {
                return NativeMethods.SessionReceiveSignal(
                    handle,
                    pointer,
                    checked((ulong)bytes.Length));
            }
        }

        public CoreStatus BindTexture(
            ulong slotId,
            ulong sharedHandle,
            uint format,
            uint width,
            uint height,
            uint arrayIndex = 0)
        {
            ThrowIfDisposed();

            return NativeMethods.SessionBindTexture(
                handle,
                slotId,
                sharedHandle,
                format,
                width,
                height,
                arrayIndex);
        }

        public CoreStatus BindFence(ulong sharedHandle)
        {
            ThrowIfDisposed();

            return NativeMethods.SessionBindFence(handle, sharedHandle);
        }

        public CoreStatus SubmitVideo(
            ulong slotId,
            ulong waitFenceValue,
            ulong releaseFenceValue,
            ulong timestampNs)
        {
            ThrowIfDisposed();

            return NativeMethods.SessionSubmitVideo(
                handle,
                slotId,
                waitFenceValue,
                releaseFenceValue,
                timestampNs);
        }

        public CoreStatus SubmitAudio(ReadOnlySpan<float> samples, long timestampMs)
        {
            ThrowIfDisposed();

            fixed (float* pointer = samples)
            {
                return NativeMethods.SessionSubmitAudio(
                    handle,
                    pointer,
                    checked((ulong)samples.Length),
                    timestampMs);
            }
        }

        public void Close()
        {
            if (!disposed)
            {
                NativeMethods.SessionClose(handle);
            }
        }

        public void Dispose()
        {
            if (disposed)
            {
                return;
            }

            disposed = true;
            handle.Dispose();
            GC.SuppressFinalize(this);
        }

        private static void OnEvent(IntPtr context, IntPtr value)
        {
            try
            {
                ObserverState state = (ObserverState)GCHandle.FromIntPtr(context).Target!;
                NativeCoreEvent native = Marshal.PtrToStructure<NativeCoreEvent>(value);
                byte[] data;

                if (native.Data == IntPtr.Zero || native.DataSize == 0)
                {
                    data = Array.Empty<byte>();
                }
                else
                {
                    data = new byte[checked((int)native.DataSize)];
                    Marshal.Copy(native.Data, data, 0, data.Length);
                }

                state.Observer.OnEvent(new CoreEvent(
                    native.Kind,
                    native.Status,
                    native.SlotId,
                    data,
                    ReadUtf8(native.Message),
                    new CoreInputEvent
                    {
                        Kind = native.Input.Kind,
                        KeyKind = native.Input.KeyKind,
                        KeyCode = native.Input.KeyCode,
                        Extended = native.Input.Extended,
                        KeyboardState = native.Input.KeyboardState,
                        MouseButton = native.Input.MouseButton,
                        MouseState = native.Input.MouseState,
                        Dx = native.Input.Dx,
                        Dy = native.Input.Dy,
                        X = native.Input.X,
                        Y = native.Input.Y,
                        Wheel = native.Input.Wheel,
                        TimestampMs = native.Input.TimestampMs,
                    }));
            }
            catch (Exception error)
            {
                ObserverState state = (ObserverState)GCHandle.FromIntPtr(context).Target!;
                state.Failure = error;
            }
        }

        private static string? ReadUtf8(IntPtr pointer)
        {
            if (pointer == IntPtr.Zero)
            {
                return null;
            }

            int length = 0;
            while (Marshal.ReadByte(pointer, length) != 0)
            {
                length++;
            }
            
            if (length == 0)
            {
                return string.Empty;
            }

            byte[] bytes = new byte[length];
            Marshal.Copy(pointer, bytes, 0, length);

            return Encoding.UTF8.GetString(bytes);
        }

        private void ThrowIfDisposed()
        {
            if (disposed)
            {
                throw new ObjectDisposedException(nameof(CoreSession));
            }
        }

        internal SessionSafeHandle Handle
        {
            get
            {
                ThrowIfDisposed();

                return handle;
            }
        }
    }

    internal static unsafe class NativeMethods
    {
        internal const uint OptionUseAdapterLuid = 1;
        private const string Library = "nictus-core";

        [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
        internal static extern uint nictus_core_get_abi_version();

        [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
        internal static extern uint nictus_core_get_json_api_version();

        [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
        internal static extern CoreStatus nictus_core_initialize();

        [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
        internal static extern void nictus_core_shutdown();

        [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
        internal static extern CoreStatus nictus_core_runtime_create(
            ref CoreOptions options,
            out IntPtr runtime);

        [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
        internal static extern void nictus_core_runtime_destroy(IntPtr runtime);

        [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
        internal static extern CoreStatus nictus_core_session_create(
            RuntimeSafeHandle runtime,
            byte* configJson,
            ulong configJsonSize,
            ref CoreOptions options,
            ref NativeCoreObserver observer,
            out IntPtr session);

        [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
        internal static extern CoreStatus nictus_core_session_start(SessionSafeHandle session);

        [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
        internal static extern CoreStatus nictus_core_session_receive_signal(
            SessionSafeHandle session,
            byte* signalJson,
            ulong signalJsonSize);

        [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
        internal static extern CoreStatus nictus_core_session_bind_texture(
            SessionSafeHandle session,
            ulong slotId,
            ulong sharedHandle,
            uint format,
            uint width,
            uint height,
            uint arrayIndex);

        [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
        internal static extern CoreStatus nictus_core_session_bind_fence(
            SessionSafeHandle session,
            ulong sharedHandle);

        [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
        internal static extern CoreStatus nictus_core_session_submit_video(
            SessionSafeHandle session,
            ulong slotId,
            ulong waitFenceValue,
            ulong releaseFenceValue,
            ulong timestampNs);

        [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
        internal static extern CoreStatus nictus_core_session_submit_audio_f32(
            SessionSafeHandle session,
            float* samples,
            ulong sampleCount,
            long timestampMs);

        [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
        internal static extern void nictus_core_session_close(SessionSafeHandle session);

        [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
        internal static extern void nictus_core_session_destroy(IntPtr session);

        internal static uint GetAbiVersion() => nictus_core_get_abi_version();

        internal static uint GetJsonApiVersion() => nictus_core_get_json_api_version();

        internal static CoreStatus Initialize() => nictus_core_initialize();

        internal static CoreStatus RuntimeCreate(ref CoreOptions options, out IntPtr runtime)
            => nictus_core_runtime_create(ref options, out runtime);

        internal static void RuntimeDestroy(IntPtr runtime) => nictus_core_runtime_destroy(runtime);

        internal static CoreStatus SessionCreate(
            RuntimeSafeHandle runtime,
            byte* configJson,
            ulong configJsonSize,
            ref CoreOptions options,
            ref NativeCoreObserver observer,
            out IntPtr session)
            => nictus_core_session_create(
                runtime,
                configJson,
                configJsonSize,
                ref options,
                ref observer,
                out session);

        internal static CoreStatus SessionStart(SessionSafeHandle session)
            => nictus_core_session_start(session);

        internal static CoreStatus SessionReceiveSignal(
            SessionSafeHandle session,
            byte* signalJson,
            ulong signalJsonSize)
            => nictus_core_session_receive_signal(session, signalJson, signalJsonSize);

        internal static CoreStatus SessionBindTexture(
            SessionSafeHandle session,
            ulong slotId,
            ulong sharedHandle,
            uint format,
            uint width,
            uint height,
            uint arrayIndex)
            => nictus_core_session_bind_texture(
                session,
                slotId,
                sharedHandle,
                format,
                width,
                height,
                arrayIndex);

        internal static CoreStatus SessionBindFence(SessionSafeHandle session, ulong sharedHandle)
            => nictus_core_session_bind_fence(session, sharedHandle);

        internal static CoreStatus SessionSubmitVideo(
            SessionSafeHandle session,
            ulong slotId,
            ulong waitFenceValue,
            ulong releaseFenceValue,
            ulong timestampNs)
            => nictus_core_session_submit_video(
                session,
                slotId,
                waitFenceValue,
                releaseFenceValue,
                timestampNs);

        internal static CoreStatus SessionSubmitAudio(
            SessionSafeHandle session,
            float* samples,
            ulong sampleCount,
            long timestampMs)
            => nictus_core_session_submit_audio_f32(session, samples, sampleCount, timestampMs);

        internal static void SessionClose(SessionSafeHandle session)
            => nictus_core_session_close(session);

        internal static void SessionDestroy(IntPtr session)
            => nictus_core_session_destroy(session);
    }
}
