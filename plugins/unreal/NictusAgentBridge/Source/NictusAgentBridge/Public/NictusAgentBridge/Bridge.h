#pragma once

#include "CoreMinimal.h"
#include "NictusCore/RawSession.h"
#include "NictusCore/Runtime.h"
#include "Templates/Function.h"

DECLARE_MULTICAST_DELEGATE_TwoParams(FNictusAgentBridgeSessionDelegate, const FString &, FNictusCoreRawSession *);

DECLARE_MULTICAST_DELEGATE_OneParam(FNictusAgentBridgeDisconnectedDelegate, const FString &);

/**
 * Prepares game-owned resources for one newly created Core session.
 *
 * Runs on the game thread after Core creates the session and before the bridge
 * accepts the Agent's start request. Returning false rejects the session. The
 * callback must release any partially acquired game resources before returning
 * false.
 */
using FNictusAgentSessionInitializer = TFunction<bool(const FString &SessionId,
                                                      const FNictusCoreRawSessionConfig &Config,
                                                      FNictusCoreRawSession &Session,
                                                      FString &OutError)>;

/**
 * Game-thread owner for the local Agent control channel.
 *
 * The Rust nictus-agent-bridge library owns the Named Pipe client, framing,
 * startup handshake, and worker thread. This class only drains Game-thread
 * events and adapts them to game-owned NictusCore sessions.
 *
 * Media frames, audio samples, and D3D12 textures never cross this channel.
 * `FNictusCoreRawSession` remains inside the game process and exchanges WebRTC
 * media directly with the browser.
 */
class NICTUSAGENTBRIDGE_API FNictusAgentBridge final
{
  public:
    FNictusAgentBridge();
    ~FNictusAgentBridge();

    FNictusAgentBridge(const FNictusAgentBridge &) = delete;
    FNictusAgentBridge &operator=(const FNictusAgentBridge &) = delete;

    /**
     * Starts the pipe worker and session dispatcher.
     *
     * Runtime must use the same graphics adapter as the engine and must remain
     * alive until Stop returns. Connection completes asynchronously; failures
     * are reported through OnDisconnected.
     * Initializer runs on the game thread for every opened session.
     */
    bool Start(FNictusCoreRuntime &Runtime, FNictusAgentSessionInitializer Initializer, FString &OutError);

    /** Stops the workers, closes owned sessions, and releases all bridge state. */
    void Stop();

    /** Returns whether a pipe handshake has completed. */
    bool IsConnected() const;

    /** Finds one live owned session. Call from the game thread. */
    FNictusCoreRawSession *FindSession(const FString &SessionId) const;

    /**
     * Fires on the game thread immediately before an owned session is closed.
     * Initializer must have completed successfully before this callback runs.
     */
    FNictusAgentBridgeSessionDelegate OnSessionClosed;

    /** Fires on the game thread after the Agent connection ends. */
    FNictusAgentBridgeDisconnectedDelegate OnDisconnected;

  private:
    struct FImpl;

    TUniquePtr<FImpl> Impl;
};
