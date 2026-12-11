#nullable enable

using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
using UnityEngine;

namespace Nictus.Core
{
    /// <summary>
    /// Unity D3D12 source adapter backed by the native shared texture ring.
    /// </summary>
    public sealed class D3D12SharedVideo : IDisposable
    {
        private const int D3D12Renderer = 18;
        private const int ErrorNotEnoughMemory = unchecked((int)0x8007000E);

        private IntPtr ring;
        private bool disposed;

        /// <summary>
        /// Creates a shared ring and binds all slots to one Core session.
        /// </summary>
        public D3D12SharedVideo(
            CoreSession session,
            uint width,
            uint height,
            uint slotCount = 4)
        {
            if (session == null)
            {
                throw new ArgumentNullException(nameof(session));
            }
            if (SystemInfo.graphicsDeviceType != GraphicsDeviceType.Direct3D12)
            {
                throw new NotSupportedException("Nictus Core shared video requires Unity D3D12.");
            }

            int result = UnityNative.GetRenderer();
            if (result != D3D12Renderer)
            {
                throw new NotSupportedException("Unity is not currently using the D3D12 renderer.");
            }

            Session = session;
            Marshal.ThrowExceptionForHR(UnityNative.RingCreate(width, height, slotCount, out ring));
            try
            {
                ulong fence = UnityNative.RingFenceHandle(ring);
                CoreStatus status = session.BindFence(fence);
                if (status != CoreStatus.Ok)
                {
                    throw new CoreException(status);
                }

                for (uint slot = 0; slot < slotCount; slot++)
                {
                    status = session.BindTexture(
                        slot,
                        UnityNative.RingTextureHandle(ring, slot),
                        87u,
                        width,
                        height);
                    if (status != CoreStatus.Ok)
                    {
                        throw new CoreException(status);
                    }
                }
            }
            catch
            {
                UnityNative.RingDestroy(ring);
                ring = IntPtr.Zero;
                Session = null;

                throw;
            }
        }

        /// <summary>
        /// Reads the adapter LUID used by Unity's D3D12 device.
        /// </summary>
        public static bool TryGetAdapterLuid(out uint low, out int high)
        {
            low = 0;
            high = 0;

            return UnityNative.GetAdapterLuid(out low, out high) >= 0;
        }

        /// <summary>
        /// Copies one Unity texture into the shared ring and submits it to Core.
        /// </summary>
        public CoreStatus Submit(
            Texture source,
            int sourceState = 0,
            ulong timestampNs = 0)
        {
            if (source == null)
            {
                throw new ArgumentNullException(nameof(source));
            }

            if (timestampNs == 0)
            {
                timestampNs = (ulong)(Stopwatch.GetTimestamp() * (1_000_000_000.0 / Stopwatch.Frequency));
            }

            return Submit(source.GetNativeTexturePtr(), sourceState, timestampNs);
        }

        /// <summary>
        /// Copies one native D3D12 resource into the shared ring and submits it.
        /// </summary>
        public CoreStatus Submit(
            IntPtr source,
            int sourceState,
            ulong timestampNs)
        {
            ThrowIfDisposed();
            if (source == IntPtr.Zero)
            {
                return CoreStatus.InvalidArgument;
            }

            int result = UnityNative.RingSubmit(
                ring,
                source,
                sourceState,
                timestampNs,
                out ulong slot,
                out ulong waitValue,
                out ulong releaseValue);
            if (result == ErrorNotEnoughMemory)
            {
                return CoreStatus.WouldBlock;
            }

            if (result < 0)
            {
                Marshal.ThrowExceptionForHR(result);
            }

            CoreStatus status = Session!.SubmitVideo(slot, waitValue, releaseValue, timestampNs);
            if (status != CoreStatus.Ok)
            {
                UnityNative.RingCancel(ring, slot);
            }

            return status;
        }

        /// <summary>
        /// Returns a released slot after processing TextureReleased.
        /// </summary>
        public void ReleaseSlot(ulong slotId)
        {
            if (!disposed)
            {
                UnityNative.RingRelease(ring, slotId);
            }
        }

        public void Dispose()
        {
            if (disposed)
            {
                return;
            }

            disposed = true;
            if (ring != IntPtr.Zero)
            {
                UnityNative.RingDestroy(ring);
                ring = IntPtr.Zero;
            }
            
            Session = null;
            GC.SuppressFinalize(this);
        }

        internal CoreSession? Session { get; private set; }

        private void ThrowIfDisposed()
        {
            if (disposed)
            {
                throw new ObjectDisposedException(nameof(D3D12SharedVideo));
            }
        }

        private static class UnityNative
        {
            private const string Library = "nictus-core-unity";

            [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
            internal static extern int nictus_core_unity_get_renderer();

            [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
            internal static extern int nictus_core_unity_get_adapter_luid(
                out uint low,
                out int high);

            [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
            internal static extern int nictus_core_unity_ring_create(
                uint width,
                uint height,
                uint slotCount,
                out IntPtr ring);

            [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
            internal static extern void nictus_core_unity_ring_destroy(IntPtr ring);

            [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
            internal static extern ulong nictus_core_unity_ring_fence_handle(IntPtr ring);

            [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
            internal static extern ulong nictus_core_unity_ring_texture_handle(
                IntPtr ring,
                ulong slotId);

            [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
            internal static extern int nictus_core_unity_ring_submit(
                IntPtr ring,
                IntPtr source,
                int sourceState,
                ulong timestampNs,
                out ulong slotId,
                out ulong waitValue,
                out ulong releaseValue);

            [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
            internal static extern void nictus_core_unity_ring_release(
                IntPtr ring,
                ulong slotId);

            [DllImport(Library, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
            internal static extern void nictus_core_unity_ring_cancel(
                IntPtr ring,
                ulong slotId);

            internal static int GetRenderer() => nictus_core_unity_get_renderer();

            internal static int GetAdapterLuid(out uint low, out int high)
                => nictus_core_unity_get_adapter_luid(out low, out high);

            internal static int RingCreate(
                uint width,
                uint height,
                uint slotCount,
                out IntPtr value)
                => nictus_core_unity_ring_create(width, height, slotCount, out value);

            internal static void RingDestroy(IntPtr value)
                => nictus_core_unity_ring_destroy(value);

            internal static ulong RingFenceHandle(IntPtr value)
                => nictus_core_unity_ring_fence_handle(value);

            internal static ulong RingTextureHandle(IntPtr value, ulong slotId)
                => nictus_core_unity_ring_texture_handle(value, slotId);

            internal static int RingSubmit(
                IntPtr value,
                IntPtr source,
                int sourceState,
                ulong timestampNs,
                out ulong slotId,
                out ulong waitValue,
                out ulong releaseValue)
                => nictus_core_unity_ring_submit(
                    value,
                    source,
                    sourceState,
                    timestampNs,
                    out slotId,
                    out waitValue,
                    out releaseValue);

            internal static void RingRelease(IntPtr value, ulong slotId)
                => nictus_core_unity_ring_release(value, slotId);

            internal static void RingCancel(IntPtr value, ulong slotId)
                => nictus_core_unity_ring_cancel(value, slotId);
        }
    }
}
