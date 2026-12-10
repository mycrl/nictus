#nullable enable

using System;
using System.Collections.Concurrent;
using UnityEngine;

namespace Nictus.Gateway
{
    /// <summary>
    /// Receives outbound transport chunks on the native callback thread.
    /// </summary>
    public delegate GatewayStatus GatewayAgentTransportHandler(ReadOnlySpan<byte> data);

    /// <summary>
    /// Unity lifecycle owner for <see cref="GatewayAgent"/>.
    ///
    /// Native event callbacks are copied and queued. They are broadcast through
    /// <see cref="EventReceived"/> from Update on the Unity main thread.
    /// Transport callbacks remain on the native thread because they must feed
    /// the WebSocket writer without delaying gateway backpressure handling.
    /// </summary>
    public sealed class GatewayAgentDispatcher : MonoBehaviour, IGatewayAgentObserver
    {
        private readonly ConcurrentQueue<GatewayEvent> events = new();
        private GatewayAgentTransportHandler? transportHandler;
        private GatewayAgent? agent;
        private bool disposed;

        /// <summary>
        /// Creates a persistent dispatcher and its native agent handle.
        ///
        /// This method must be called on the Unity main thread. The returned
        /// dispatcher owns the native agent and releases it in OnDestroy.
        /// </summary>
        public static GatewayAgentDispatcher Create(
            string name,
            GatewayAgentTransportHandler transportHandler,
            GatewayOptions? options = null,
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

            GatewayAgentDispatcher dispatcher = gameObject.AddComponent<GatewayAgentDispatcher>();
            dispatcher.transportHandler = transportHandler ?? throw new ArgumentNullException(nameof(transportHandler));
            dispatcher.agent = GatewayAgent.Create(dispatcher, options);

            return dispatcher;
        }

        /// <summary>
        /// Exposes the owned native agent for request submission and Receive.
        /// </summary>
        public GatewayAgent Agent => agent ?? throw new ObjectDisposedException(nameof(GatewayAgentDispatcher));

        /// <summary>
        /// Invoked from native gateway threads.
        /// </summary>
        public GatewayStatus OnTransportSend(ReadOnlySpan<byte> data)
        {
            if (disposed || transportHandler == null)
            {
                return GatewayStatus.Closed;
            }

            return transportHandler(data);
        }

        /// <summary>
        /// Native callback entry point. Payloads are immutable managed copies.
        /// </summary>
        public void OnEvent(GatewayEvent value)
        {
            if (!disposed)
            {
                events.Enqueue(value);
            }
        }

        /// <summary>
        /// Broadcasts events on the Unity main thread.
        /// </summary>
        public event Action<GatewayEvent>? EventReceived;

        /// <summary>
        /// Starts the native worker after the caller has wired event listeners.
        /// </summary>
        public GatewayStatus StartAgent()
        {
            return Agent.Start();
        }

        /// <summary>
        /// Returns transport EOF to the owned native agent.
        /// </summary>
        public GatewayStatus TransportClosed()
        {
            return Agent.TransportClosed();
        }

        /// <summary>
        /// Resumes native outbound delivery after transport queue backpressure.
        /// </summary>
        public GatewayStatus ResumeTransport()
        {
            return Agent.ResumeTransport();
        }

        /// <summary>
        /// Closes the owned native agent. Safe to call more than once.
        /// </summary>
        public void Close()
        {
            DisposeAgent();
        }

        private void Update()
        {
            while (events.TryDequeue(out GatewayEvent? value))
            {
                if (value != null)
                {
                    EventReceived?.Invoke(value);
                }
            }
        }

        private void OnDestroy()
        {
            DisposeAgent();
        }

        private void DisposeAgent()
        {
            if (disposed)
            {
                return;
            }

            disposed = true;
            agent?.Dispose();
            agent = null;
            transportHandler = null;
            while (events.TryDequeue(out _))
            {
            }
            EventReceived = null;
        }
    }
}
