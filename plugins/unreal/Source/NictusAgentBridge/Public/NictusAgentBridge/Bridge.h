#pragma once

#include "CoreMinimal.h"
#include "NictusCore/RawSession.h"
#include "NictusCore/Runtime.h"
#include "Templates/Function.h"

/** Connection settings supplied by the Agent that launched the game. */
struct FNictusAgentBridgeConfig
{
    /** Agent-owned Named Pipe name. The full \\.\pipe\ prefix is optional. */
    FString PipeName;

    /** One-time token used to authenticate the game to the Agent. */
    FString Token;

    /** Maximum time to wait for the pipe handshake before reporting failure. */
    uint32 ConnectTimeoutMs = 10000;
};

DECLARE_MULTICAST_DELEGATE_TwoParams(FNictusAgentBridgeSessionDelegate, const FString &, FNictusCoreRawSession *);

DECLARE_MULTICAST_DELEGATE_OneParam(FNictusAgentBridgeDisconnectedDelegate, const FString &);

/**
 * Prepares game-owned resources for one newly created Core session.
 *
 * Runs on the game thread before Core starts negotiation. Returning false
 * rejects session.open. The callback must release any partially acquired
 * game resources before returning false.
 */
using FNictusAgentSessionInitializer =
    TFunction<bool(const FString &SessionId, FNictusCoreRawSession &Session, FString &OutError)>;

/**
 * Game-thread owner for the local Agent control channel.
 *
 * The Agent creates the Named Pipe server before launching the game and passes
 * NICTUS_BRIDGE_PIPE and NICTUS_BRIDGE_TOKEN in the game environment. This
 * object connects as the pipe client, receives session configuration and
 * signaling from the Agent, and forwards Core signaling and state back.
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

    /** Reads the pipe name and token passed by the launching Agent. */
    static bool LoadEnvironmentConfig(FNictusAgentBridgeConfig &OutConfig, FString &OutError);

    /**
     * Starts the pipe worker and session dispatcher.
     *
     * Runtime must use the same graphics adapter as the engine and must remain
     * alive until Stop returns. The connection completes asynchronously; any
     * connection or authentication failure is reported through OnDisconnected.
     * Initializer runs on the game thread for every opened session.
     */
    bool Start(FNictusCoreRuntime &Runtime,
               const FNictusAgentBridgeConfig &Config,
               FNictusAgentSessionInitializer Initializer,
               FString &OutError);

    /** Starts the bridge from NICTUS_BRIDGE_PIPE and NICTUS_BRIDGE_TOKEN. */
    bool StartFromEnvironment(FNictusCoreRuntime &Runtime,
                              FNictusAgentSessionInitializer Initializer,
                              FString &OutError);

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
