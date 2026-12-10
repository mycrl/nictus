#nullable enable

using System;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32.SafeHandles;

namespace Nictus.Gateway
{
    /// <summary>
    /// Result of a local gateway operation, callback, or asynchronous request.
    /// </summary>
    public enum GatewayStatus
    {
        /// <summary>The operation completed or the request was accepted.</summary>
        Ok = 0,

        /// <summary>A pointer, length, identifier, text, or JSON payload is invalid.</summary>
        InvalidArgument = 1,

        /// <summary>The handle is not in the lifecycle state required by the operation.</summary>
        InvalidState = 2,

        /// <summary>The handle or physical transport is closed.</summary>
        Closed = 3,

        /// <summary>The request or session stream was cancelled.</summary>
        Cancelled = 4,

        /// <summary>Reserved for API compatibility.</summary>
        Timeout = 5,

        /// <summary>The application cannot accept outbound data until it is resumed.</summary>
        WouldBlock = 6,

        /// <summary>The inbound transport queue is full; retry the same bytes.</summary>
        QueueFull = 7,

        /// <summary>The broker rejected the request or reported a remote failure.</summary>
        RemoteError = 8,

        /// <summary>The remote gateway violated the wire protocol.</summary>
        ProtocolError = 9,

        /// <summary>Gateway failed because of an internal runtime or invariant failure.</summary>
        InternalError = 10,

        /// <summary>The requested operation is not supported by this build.</summary>
        Unsupported = 11,
    }

    /// <summary>
    /// Kind of event delivered to <see cref="IGatewayAgentObserver"/>.
    /// </summary>
    public enum GatewayEventKind
    {
        /// <summary>Empty event kind. Not delivered to observers.</summary>
        None = 0,

        /// <summary>A request completed or a long-lived request became active.</summary>
        RequestCompleted = 1,

        /// <summary>A console opened a session with this agent.</summary>
        SessionOpened = 2,

        /// <summary>An SDP or ICE signaling payload arrived for an open session.</summary>
        SessionSignal = 3,

        /// <summary>An open session ended.</summary>
        SessionClosed = 4,

        /// <summary>A long-lived request such as session serving ended.</summary>
        StreamClosed = 5,
    }

    /// <summary>
    /// Append-only options used when creating an agent handle.
    /// </summary>
    [StructLayout(LayoutKind.Sequential)]
    public struct GatewayOptions
    {
        /// <summary>Size of this structure in bytes.</summary>
        public uint StructSize;

        /// <summary>
        /// Maximum queued observer events. Zero selects the library default.
        /// Transport output uses a separate delivery path.
        /// </summary>
        public uint EventCapacity;

        /// <summary>Reserved ABI field. Set to zero.</summary>
        public ulong Reserved0;

        /// <summary>Reserved ABI field. Set to zero.</summary>
        public ulong Reserved1;

        /// <summary>
        /// Creates options with the current managed layout and library defaults.
        /// </summary>
        public static GatewayOptions CreateDefault()
        {
            return new GatewayOptions
            {
                StructSize = (uint)Marshal.SizeOf<GatewayOptions>(),
                EventCapacity = 0,
                Reserved0 = 0,
                Reserved1 = 0,
            };
        }
    }

    /// <summary>
    /// Callbacks invoked by the native gateway.
    ///
    /// Callbacks are serialized but may run on internal native threads. Event
    /// payloads passed to <see cref="OnEvent"/> are already copied to managed
    /// memory. Transport spans are borrowed only for the callback.
    /// </summary>
    public interface IGatewayAgentObserver
    {
        /// <summary>
        /// Receives one event whose payload is already copied to managed memory.
        /// </summary>
        void OnEvent(GatewayEvent value);

        /// <summary>
        /// Enqueues one ordered outbound transport chunk.
        ///
        /// Copy the chunk into the application's WebSocket write queue and return
        /// <see cref="GatewayStatus.Ok"/>. Return
        /// <see cref="GatewayStatus.WouldBlock"/> or
        /// <see cref="GatewayStatus.QueueFull"/> when no capacity is available,
        /// then call <see cref="GatewayAgent.ResumeTransport"/> after capacity
        /// returns. Gateway retains this exact chunk and preserves order.
        ///
        /// Do not block or synchronously marshal to a UI thread here because
        /// blocking this callback stalls the gateway control plane.
        /// </summary>
        GatewayStatus OnTransportSend(ReadOnlySpan<byte> data);
    }

    /// <summary>
    /// Result of submitting one asynchronous gateway request.
    /// </summary>
    public readonly struct GatewayRequest
    {
        /// <summary>
        /// Creates a request result from a local status and native token.
        /// </summary>
        public GatewayRequest(GatewayStatus status, ulong requestId)
        {
            Status = status;
            RequestId = requestId;
        }

        /// <summary>Status returned by the local submission call.</summary>
        public GatewayStatus Status { get; }

        /// <summary>
        /// Non-zero token used to correlate asynchronous completion events.
        /// </summary>
        public ulong RequestId { get; }

        /// <summary>
        /// True when the request was accepted locally. Completion is asynchronous.
        /// </summary>
        public bool Accepted => Status == GatewayStatus.Ok && RequestId != 0;
    }

    /// <summary>
    /// Immutable managed copy of one native gateway event.
    /// </summary>
    public sealed class GatewayEvent
    {
        /// <summary>
        /// Creates a managed event copy.
        /// </summary>
        public GatewayEvent(
            GatewayEventKind kind,
            GatewayStatus status,
            ulong requestId,
            ulong sessionId,
            byte[] data,
            string? message)
        {
            Kind = kind;
            Status = status;
            RequestId = requestId;
            SessionId = sessionId;
            Data = data;
            Message = message;
        }

        /// <summary>Event discriminator.</summary>
        public GatewayEventKind Kind { get; }

        /// <summary>Result associated with the event.</summary>
        public GatewayStatus Status { get; }

        /// <summary>Request token that produced this event.</summary>
        public ulong RequestId { get; }

        /// <summary>Opaque native session token, or zero when not applicable.</summary>
        public ulong SessionId { get; }

        /// <summary>Copied raw event payload.</summary>
        public byte[] Data { get; }

        /// <summary>Optional UTF-8 diagnostic message.</summary>
        public string? Message { get; }

        /// <summary>
        /// Decodes the payload as UTF-8 JSON when a payload is present.
        /// </summary>
        public bool TryGetJson(out string json)
        {
            if (Data.Length == 0)
            {
                json = string.Empty;

                return false;
            }

            json = Encoding.UTF8.GetString(Data);

            return true;
        }
    }

    /// <summary>
    /// Creation failure for a native gateway agent.
    /// </summary>
    public sealed class GatewayException : Exception
    {
        /// <summary>Creates an exception carrying the native creation status.</summary>
        public GatewayException(GatewayStatus status)
            : base($"failed to create Nictus gateway agent: {status}")
        {
            Status = status;
        }

        /// <summary>Status reported by handle creation.</summary>
        public GatewayStatus Status { get; }
    }

    /// <summary>
    /// Blittable mirror of NictusGatewayEvent. All pointers are borrowed and
    /// copied immediately by the callback trampoline.
    /// </summary>
    [StructLayout(LayoutKind.Sequential)]
    internal struct NativeGatewayEvent
    {
        public GatewayEventKind Kind;
        public GatewayStatus Status;
        public ulong RequestId;
        public ulong SessionId;
        public IntPtr Data;
        public ulong DataSize;
        public IntPtr Message;
        public ulong Reserved0;
        public ulong Reserved1;
        public ulong Reserved2;
        public ulong Reserved3;
    }

    /// <summary>
    /// Blittable mirror of NictusGatewayObserver passed to native creation.
    /// </summary>
    [StructLayout(LayoutKind.Sequential)]
    internal struct NativeGatewayObserver
    {
        public uint StructSize;
        public IntPtr Context;
        public IntPtr OnEvent;
        public IntPtr OnTransportSend;
    }

    /// <summary>
    /// Managed callback state rooted for the full native handle lifetime.
    /// </summary>
    internal sealed class ObserverState
    {
        internal ObserverState(IGatewayAgentObserver observer)
        {
            Observer = observer;
        }

        internal IGatewayAgentObserver Observer { get; }

        /// <summary>
        /// First exception thrown by a callback. Exceptions cannot unwind across
        /// the C ABI, so the trampoline stores the failure and returns a status.
        /// </summary>
        internal Exception? Failure { get; set; }
    }

    /// <summary>
    /// Releases the native agent before freeing its callback GCHandle.
    /// </summary>
    internal sealed class AgentSafeHandle : SafeHandleZeroOrMinusOneIsInvalid
    {
        private readonly GCHandle context;

        internal AgentSafeHandle(IntPtr handle, GCHandle context)
            : base(true)
        {
            this.context = context;
            SetHandle(handle);
        }

        protected override bool ReleaseHandle()
        {
            NativeMethods.AgentDestroy(handle);
            context.Free();

            return true;
        }
    }

    /// <summary>
    /// Owning managed handle for the native gateway agent.
    ///
    /// The observer must remain alive until this instance is disposed. The
    /// wrapper roots the observer and callback trampolines through a
    /// <see cref="SafeHandle"/> for the full native handle lifetime.
    /// </summary>
    public sealed unsafe class GatewayAgent : IDisposable
    {
        /// <summary>Native event callback signature.</summary>
        [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
        private delegate void EventCallback(IntPtr context, IntPtr value);

        /// <summary>Native outbound transport callback signature.</summary>
        [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
        private delegate GatewayStatus TransportCallback(IntPtr context, IntPtr data, ulong size);

        /// <summary>Static delegates rooted for the process lifetime.</summary>
        private static readonly EventCallback EventHandler = OnEvent;

        /// <summary>Static transport trampoline rooted for the process lifetime.</summary>
        private static readonly TransportCallback TransportHandler = OnTransportSend;

        private readonly AgentSafeHandle handle;
        private bool disposed;

        private GatewayAgent(AgentSafeHandle handle)
        {
            this.handle = handle;
        }

        /// <summary>Binary ABI version implemented by the loaded native library.</summary>
        public static uint AbiVersion => NativeMethods.GetAbiVersion();

        /// <summary>JSON schema version implemented by the loaded native library.</summary>
        public static uint JsonApiVersion => NativeMethods.GetJsonApiVersion();

        /// <summary>
        /// Creates an agent and installs an application observer.
        ///
        /// The native worker is not started until <see cref="Start"/> succeeds.
        /// This method throws <see cref="GatewayException"/> when creation fails.
        /// </summary>
        public static GatewayAgent Create(
            IGatewayAgentObserver observer,
            GatewayOptions? options = null)
        {
            if (observer == null)
            {
                throw new ArgumentNullException(nameof(observer));
            }

            ObserverState state = new ObserverState(observer);
            GCHandle context = GCHandle.Alloc(state, GCHandleType.Normal);
            GatewayOptions value = options ?? GatewayOptions.CreateDefault();
            NativeGatewayObserver nativeObserver = new NativeGatewayObserver
            {
                StructSize = (uint)Marshal.SizeOf<NativeGatewayObserver>(),
                Context = GCHandle.ToIntPtr(context),
                OnEvent = Marshal.GetFunctionPointerForDelegate(EventHandler),
                OnTransportSend = Marshal.GetFunctionPointerForDelegate(TransportHandler),
            };
            GatewayStatus status = NativeMethods.AgentCreate(
                ref value,
                ref nativeObserver,
                out IntPtr pointer);

            if (status != GatewayStatus.Ok)
            {
                context.Free();

                throw new GatewayException(status);
            }

            return new GatewayAgent(new AgentSafeHandle(pointer, context));
        }

        /// <summary>
        /// Starts the native worker and yamux runtime.
        /// </summary>
        public GatewayStatus Start()
        {
            ThrowIfDisposed();

            return NativeMethods.AgentStart(handle);
        }

        /// <summary>
        /// Copies one inbound transport chunk into gateway.
        ///
        /// Calls must be serialized and preserve network receive order. On
        /// <see cref="GatewayStatus.QueueFull"/>, retry the same bytes before
        /// consuming another transport frame.
        /// </summary>
        public GatewayStatus Receive(ReadOnlySpan<byte> data)
        {
            ThrowIfDisposed();

            if (data.IsEmpty)
            {
                return NativeMethods.AgentReceive(handle, null, 0);
            }

            fixed (byte* pointer = data)
            {
                return NativeMethods.AgentReceive(
                    handle,
                    pointer,
                    checked((ulong)data.Length));
            }
        }

        /// <summary>
        /// Reports EOF on the application-owned transport.
        /// </summary>
        public GatewayStatus TransportClosed()
        {
            ThrowIfDisposed();

            return NativeMethods.AgentTransportClosed(handle);
        }

        /// <summary>
        /// Closes the agent and waits for active callbacks to finish.
        ///
        /// This method is idempotent. Do not call it from the same agent's
        /// callback because close waits for callback completion.
        /// </summary>
        public void Close()
        {
            if (disposed)
            {
                return;
            }

            NativeMethods.AgentClose(handle);
        }

        /// <summary>
        /// Resumes outbound delivery after the observer returned
        /// <see cref="GatewayStatus.WouldBlock"/> or
        /// <see cref="GatewayStatus.QueueFull"/>.
        /// </summary>
        public GatewayStatus ResumeTransport()
        {
            ThrowIfDisposed();

            return NativeMethods.AgentResumeTransport(handle);
        }

        /// <summary>
        /// Requests asynchronous cancellation of a request or session stream.
        /// </summary>
        public GatewayStatus CancelRequest(ulong requestId)
        {
            ThrowIfDisposed();

            return NativeMethods.AgentCancelRequest(handle, requestId);
        }

        /// <summary>
        /// Submits agent registration.
        ///
        /// capabilitiesJson must contain a UTF-8 VideoCapabilities document.
        /// Completion contains JSON {"agentId":"..."}.
        /// </summary>
        public GatewayRequest Register(string name, string capabilitiesJson)
        {
            ThrowIfDisposed();
            byte[] nameBytes = Encoding.UTF8.GetBytes(name);
            byte[] capabilitiesBytes = Encoding.UTF8.GetBytes(capabilitiesJson);

            fixed (byte* namePointer = nameBytes)
            fixed (byte* capabilitiesPointer = capabilitiesBytes)
            {
                GatewayStatus status = NativeMethods.AgentRegister(
                    handle,
                    namePointer,
                    checked((ulong)nameBytes.Length),
                    capabilitiesPointer,
                    checked((ulong)capabilitiesBytes.Length),
                    out ulong requestId);

                return new GatewayRequest(status, requestId);
            }
        }

        /// <summary>
        /// Submits one heartbeat for the registered agent.
        /// </summary>
        public GatewayRequest SendHeartbeat()
        {
            ThrowIfDisposed();
            GatewayStatus status = NativeMethods.AgentSendHeartbeat(handle, out ulong requestId);

            return new GatewayRequest(status, requestId);
        }

        /// <summary>
        /// Submits one raw JPEG browser preview.
        /// </summary>
        public GatewayRequest UploadSnapshot(ReadOnlySpan<byte> jpeg)
        {
            ThrowIfDisposed();

            if (jpeg.IsEmpty)
            {
                GatewayStatus emptyStatus = NativeMethods.AgentUploadSnapshot(
                    handle,
                    null,
                    0,
                    out ulong emptyRequestId);

                return new GatewayRequest(emptyStatus, emptyRequestId);
            }

            fixed (byte* pointer = jpeg)
            {
                GatewayStatus status = NativeMethods.AgentUploadSnapshot(
                    handle,
                    pointer,
                    checked((ulong)jpeg.Length),
                    out ulong requestId);

                return new GatewayRequest(status, requestId);
            }
        }

        /// <summary>
        /// Starts serving console-opened WebRTC signaling sessions.
        ///
        /// RequestCompleted with JSON null means serving is active. Session
        /// events follow until StreamClosed is delivered.
        /// </summary>
        public GatewayRequest ServeSessions()
        {
            ThrowIfDisposed();
            GatewayStatus status = NativeMethods.AgentServeSessions(handle, out ulong requestId);

            return new GatewayRequest(status, requestId);
        }

        /// <summary>
        /// Enqueues one UTF-8 JSON Signal for an open session.
        ///
        /// Success means the signal was accepted locally for ordered delivery.
        /// </summary>
        public GatewayStatus SendSignal(ulong sessionId, string signalJson)
        {
            ThrowIfDisposed();
            byte[] bytes = Encoding.UTF8.GetBytes(signalJson);

            fixed (byte* pointer = bytes)
            {
                return NativeMethods.AgentSessionSend(
                    handle,
                    sessionId,
                    pointer,
                    checked((ulong)bytes.Length));
            }
        }

        /// <summary>
        /// Requests closure of one session. Completion arrives asynchronously.
        /// </summary>
        public GatewayStatus CloseSession(ulong sessionId)
        {
            ThrowIfDisposed();

            return NativeMethods.AgentSessionClose(handle, sessionId);
        }

        /// <summary>
        /// Closes and releases the native handle and callback context.
        /// </summary>
        public void Dispose()
        {
            if (disposed)
            {
                return;
            }

            NativeMethods.AgentClose(handle);
            handle.Dispose();
            disposed = true;
            GC.SuppressFinalize(this);
        }

        /// <summary>
        /// Copies a native event into managed memory and dispatches it.
        /// Exceptions are captured rather than allowed to cross the C ABI.
        /// </summary>
        private static void OnEvent(IntPtr context, IntPtr value)
        {
            try
            {
                ObserverState state = GetState(context);
                NativeGatewayEvent native = Marshal.PtrToStructure<NativeGatewayEvent>(value);
                state.Observer.OnEvent(Read(native));
            }
            catch (Exception error)
            {
                ObserverState state = GetState(context);
                state.Failure = error;
            }
        }

        /// <summary>
        /// Wraps borrowed native transport bytes in a callback-scoped span.
        /// </summary>
        private static GatewayStatus OnTransportSend(IntPtr context, IntPtr data, ulong size)
        {
            try
            {
                ObserverState state = GetState(context);
                if (data == IntPtr.Zero || size == 0)
                {
                    return state.Observer.OnTransportSend(ReadOnlySpan<byte>.Empty);
                }

                ReadOnlySpan<byte> bytes = new ReadOnlySpan<byte>(
                    data.ToPointer(),
                    checked((int)size));

                return state.Observer.OnTransportSend(bytes);
            }
            catch (Exception error)
            {
                ObserverState state = GetState(context);
                state.Failure = error;

                return GatewayStatus.InternalError;
            }
        }

        /// <summary>
        /// Resolves the managed callback state from the native context pointer.
        /// </summary>
        private static ObserverState GetState(IntPtr context)
        {
            return (ObserverState)GCHandle.FromIntPtr(context).Target!;
        }

        /// <summary>
        /// Copies one native event and payload into immutable managed data.
        /// </summary>
        private static GatewayEvent Read(NativeGatewayEvent native)
        {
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

            return new GatewayEvent(
                native.Kind,
                native.Status,
                native.RequestId,
                native.SessionId,
                data,
                ReadUtf8(native.Message));
        }

        /// <summary>
        /// Copies a nullable native UTF-8 diagnostic string.
        /// </summary>
        private static string? ReadUtf8(IntPtr pointer)
        {
            if (pointer == IntPtr.Zero)
            {
                return null;
            }

            int size = 0;
            while (Marshal.ReadByte(pointer, size) != 0)
            {
                size++;
            }

            if (size == 0)
            {
                return string.Empty;
            }

            byte[] bytes = new byte[size];
            Marshal.Copy(pointer, bytes, 0, size);

            return Encoding.UTF8.GetString(bytes);
        }

        /// <summary>
        /// Prevents managed calls from reaching a released native SafeHandle.
        /// </summary>
        private void ThrowIfDisposed()
        {
            if (disposed)
            {
                throw new ObjectDisposedException(nameof(GatewayAgent));
            }
        }
    }

    /// <summary>
    /// Exact C ABI declarations. All functions use cdecl and the stable
    /// nictus_gateway entry-point names.
    /// </summary>
    internal static unsafe class NativeMethods
    {
        private const string Library = "nictus_gateway";

        [DllImport(
            Library,
            EntryPoint = "nictus_gateway_get_abi_version",
            CallingConvention = CallingConvention.Cdecl,
            ExactSpelling = true)]
        internal static extern uint GetAbiVersion();

        [DllImport(
            Library,
            EntryPoint = "nictus_gateway_get_json_api_version",
            CallingConvention = CallingConvention.Cdecl,
            ExactSpelling = true)]
        internal static extern uint GetJsonApiVersion();

        [DllImport(
            Library,
            EntryPoint = "nictus_gateway_agent_create",
            CallingConvention = CallingConvention.Cdecl,
            ExactSpelling = true)]
        internal static extern GatewayStatus AgentCreate(
            ref GatewayOptions options,
            ref NativeGatewayObserver observer,
            out IntPtr agent);

        [DllImport(
            Library,
            EntryPoint = "nictus_gateway_agent_destroy",
            CallingConvention = CallingConvention.Cdecl,
            ExactSpelling = true)]
        internal static extern void AgentDestroy(IntPtr agent);

        [DllImport(
            Library,
            EntryPoint = "nictus_gateway_agent_start",
            CallingConvention = CallingConvention.Cdecl,
            ExactSpelling = true)]
        internal static extern GatewayStatus AgentStart(AgentSafeHandle agent);

        [DllImport(
            Library,
            EntryPoint = "nictus_gateway_agent_receive",
            CallingConvention = CallingConvention.Cdecl,
            ExactSpelling = true)]
        internal static extern GatewayStatus AgentReceive(
            AgentSafeHandle agent,
            byte* data,
            ulong dataSize);

        [DllImport(
            Library,
            EntryPoint = "nictus_gateway_agent_transport_closed",
            CallingConvention = CallingConvention.Cdecl,
            ExactSpelling = true)]
        internal static extern GatewayStatus AgentTransportClosed(AgentSafeHandle agent);

        [DllImport(
            Library,
            EntryPoint = "nictus_gateway_agent_close",
            CallingConvention = CallingConvention.Cdecl,
            ExactSpelling = true)]
        internal static extern void AgentClose(AgentSafeHandle agent);

        [DllImport(
            Library,
            EntryPoint = "nictus_gateway_agent_resume_transport",
            CallingConvention = CallingConvention.Cdecl,
            ExactSpelling = true)]
        internal static extern GatewayStatus AgentResumeTransport(AgentSafeHandle agent);

        [DllImport(
            Library,
            EntryPoint = "nictus_gateway_agent_cancel_request",
            CallingConvention = CallingConvention.Cdecl,
            ExactSpelling = true)]
        internal static extern GatewayStatus AgentCancelRequest(
            AgentSafeHandle agent,
            ulong requestId);

        [DllImport(
            Library,
            EntryPoint = "nictus_gateway_agent_register",
            CallingConvention = CallingConvention.Cdecl,
            ExactSpelling = true)]
        internal static extern GatewayStatus AgentRegister(
            AgentSafeHandle agent,
            byte* name,
            ulong nameSize,
            byte* capabilitiesJson,
            ulong capabilitiesJsonSize,
            out ulong requestId);

        [DllImport(
            Library,
            EntryPoint = "nictus_gateway_agent_send_heartbeat",
            CallingConvention = CallingConvention.Cdecl,
            ExactSpelling = true)]
        internal static extern GatewayStatus AgentSendHeartbeat(
            AgentSafeHandle agent,
            out ulong requestId);

        [DllImport(
            Library,
            EntryPoint = "nictus_gateway_agent_upload_snapshot",
            CallingConvention = CallingConvention.Cdecl,
            ExactSpelling = true)]
        internal static extern GatewayStatus AgentUploadSnapshot(
            AgentSafeHandle agent,
            byte* jpeg,
            ulong jpegSize,
            out ulong requestId);

        [DllImport(
            Library,
            EntryPoint = "nictus_gateway_agent_serve_sessions",
            CallingConvention = CallingConvention.Cdecl,
            ExactSpelling = true)]
        internal static extern GatewayStatus AgentServeSessions(
            AgentSafeHandle agent,
            out ulong requestId);

        [DllImport(
            Library,
            EntryPoint = "nictus_gateway_agent_session_send",
            CallingConvention = CallingConvention.Cdecl,
            ExactSpelling = true)]
        internal static extern GatewayStatus AgentSessionSend(
            AgentSafeHandle agent,
            ulong sessionId,
            byte* signalJson,
            ulong signalJsonSize);

        [DllImport(
            Library,
            EntryPoint = "nictus_gateway_agent_session_close",
            CallingConvention = CallingConvention.Cdecl,
            ExactSpelling = true)]
        internal static extern GatewayStatus AgentSessionClose(
            AgentSafeHandle agent,
            ulong sessionId);
    }
}
