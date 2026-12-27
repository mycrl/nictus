import {
    type AsyncFrameTextureProcessor,
    type CanvasOutputProvider,
    type FrameTextureProcessor,
    type MediaSessionOutput,
    VideoEnhancementUnavailableError,
    type VideoEnhancementState,
} from "../../../";
import { EventEmitter, type EventSubscription, type TypedEventTarget } from "../../../../events";
import type { InputGeometry } from "../../../../input/index";
import { Logger } from "../../../../logging";
import { ScreenWakeLockController } from "../../wake-lock";
import { WebGpuPipelines } from "./pipeline";
import { fitViewport } from "./viewport";

interface MediaStreamTrackProcessorInit {
    track: MediaStreamTrack;
    maxBufferSize?: number;
}

interface MediaStreamTrackProcessor {
    readonly readable: ReadableStream<VideoFrame>;
}

declare const MediaStreamTrackProcessor: {
    prototype: MediaStreamTrackProcessor;
    new (init: MediaStreamTrackProcessorInit): MediaStreamTrackProcessor;
};

const WEBGPU_INITIALIZATION_TIMEOUT_MS = 5_000;
const GPU_TEXTURE_USAGE_COPY_DST = 0x02;
const GPU_TEXTURE_USAGE_TEXTURE_BINDING = 0x04;
const GPU_TEXTURE_USAGE_RENDER_ATTACHMENT = 0x10;

interface WebGpuVideoRendererEvents {
    error: Error;
    enhancementstatechange: VideoEnhancementState;
}

/**
 * Owns GPU-resident WebGPU video presentation and optional frame processing.
 *
 * Inbound video is consumed through MediaStreamTrackProcessor. Each decoded
 * VideoFrame is copied directly into a reusable GPUTexture, avoiding a hidden
 * video element, 2D-canvas copy, or CPU readback in the steady-state media
 * path. The explicit GPU copy works around Chromium/Windows black output from
 * importExternalTexture(VideoFrame).
 */
export interface WebGpuVideoRenderer extends TypedEventTarget<WebGpuVideoRendererEvents> {}

export class WebGpuVideoRenderer extends EventEmitter<WebGpuVideoRenderer> {
    private readonly resizeObserver: ResizeObserver;
    private readonly pipelines: WebGpuPipelines;
    private readonly wakeLock = new ScreenWakeLockController();
    private readonly deviceErrorSubscription: EventSubscription;
    private readonly windowResizeSubscription: EventSubscription;
    private videoReader?: ReadableStreamDefaultReader<VideoFrame>;
    private videoTrack?: MediaStreamTrack;
    private videoTrackSubscription?: EventSubscription;
    private videoGeneration = 0;
    private sourceTexture?: GPUTexture;
    private sourceTextureWidth = 0;
    private sourceTextureHeight = 0;
    private sourceWidth = 0;
    private sourceHeight = 0;
    private gpuBusy = false;
    private enhancementEnabled = false;
    private enhancementReady = false;
    private noProcessorsWarningLogged = false;
    private enhancementInitialization?: Promise<void>;
    private enhancementWork?: Promise<void>;
    private enhancementGeneration = 0;
    private enhancementState: VideoEnhancementState = "disabled";
    private resizePending = false;
    private closed = false;
    private failed = false;

    private constructor(
        private readonly canvas: HTMLCanvasElement,
        private readonly device: GPUDevice,
        private readonly context: GPUCanvasContext,
        private readonly format: GPUTextureFormat,
        pipelines: WebGpuPipelines,
        private readonly processor?: FrameTextureProcessor,
        private readonly asyncProcessors: readonly AsyncFrameTextureProcessor[] = [],
    ) {
        super();
        this.pipelines = pipelines;

        // Apply canvas size changes only when rendering the next frame. Resizing
        // the backing texture clears it and would flash black on a static feed.
        this.resizeObserver = new ResizeObserver(() => {
            this.resizePending = true;
        });

        this.resizeObserver.observe(this.canvas);
        this.deviceErrorSubscription = new EventEmitter(this.device).on({
            uncapturederror: (event) => {
                this.reportError(event.error);
            },
        }).uncapturederror;

        this.windowResizeSubscription = new EventEmitter(window).on({
            resize: () => {
                this.resizePending = true;
            },
        }).resize;

        void this.device.lost.then((info) => {
            if (!this.closed) {
                this.reportError(new Error(`WebGPU device lost: ${info.message}`));
            }
        });

        this.syncCanvasSize();
    }

    /**
     * Probes WebGPU, initializes the processor, and configures the canvas
     * supplied by the application.
     */
    public static async create(
        provideOutput: CanvasOutputProvider,
        processor?: FrameTextureProcessor,
        asyncProcessors: readonly AsyncFrameTextureProcessor[] = [],
    ): Promise<WebGpuVideoRenderer> {
        if (processor && asyncProcessors.length > 0) {
            Logger.error("video", "conflicting frame processor configuration", {
                synchronousProcessors: 1,
                asynchronousProcessors: asyncProcessors.length,
            });

            throw new TypeError(
                "a synchronous frame processor and asynchronous frame processors cannot be combined",
            );
        }

        if (!navigator.gpu) {
            Logger.error("video", "WebGPU is not available in this browser");

            throw new Error("WebGPU is not available in this browser");
        }

        if (typeof MediaStreamTrackProcessor === "undefined") {
            Logger.error("video", "MediaStreamTrackProcessor is not available in this browser");

            throw new Error("MediaStreamTrackProcessor is not available in this browser");
        }

        let device: GPUDevice;
        try {
            const adapter = await withTimeout(
                navigator.gpu.requestAdapter(),
                "WebGPU adapter initialization timed out",
            );

            if (!adapter) {
                throw new Error("no compatible GPU adapter");
            }

            device = await requestDeviceWithTimeout(adapter);

            Logger.info("video", "WebGPU adapter selected", {
                vendor: adapter.info?.vendor ?? "",
                architecture: adapter.info?.architecture ?? "",
                device: adapter.info?.device ?? "",
                description: adapter.info?.description ?? "",
                shaderF16: device.features.has("shader-f16"),
                maxTextureDimension2D: device.limits.maxTextureDimension2D,
            });
        } catch (error) {
            Logger.error("video", "WebGPU device initialization failed", { error });

            throw new Error("WebGPU device initialization failed", { cause: error });
        }

        let processorInitialized = false;
        try {
            if (processor) {
                await withTimeout(
                    Promise.resolve(processor.initialize(device)),
                    "WebGPU frame processor initialization timed out",
                );

                processorInitialized = true;
            }
        } catch (error) {
            Logger.error("video", "synchronous frame processor initialization failed", {
                error,
            });

            await disposeProcessor(processor);
            device.destroy();

            throw new Error("WebGPU frame processor initialization failed", { cause: error });
        }

        try {
            const element = await provideOutput();
            if (!(element instanceof HTMLCanvasElement)) {
                throw new TypeError("the canvas output provider must return a canvas");
            }

            const context = element.getContext("webgpu") as GPUCanvasContext | null;
            if (!context) {
                throw new Error("the supplied canvas does not provide a WebGPU context");
            }

            const format = navigator.gpu.getPreferredCanvasFormat();
            context.configure({
                device,
                format,
                alphaMode: "opaque",
            });

            const pipelines = await WebGpuPipelines.create(device, format);
            const renderer = new WebGpuVideoRenderer(
                element,
                device,
                context,
                format,
                pipelines,
                processor,
                asyncProcessors,
            );

            Logger.info("video", "WebGPU renderer ready", {
                canvasWidth: element.width,
                canvasHeight: element.height,
                format,
                synchronousProcessors: processor ? 1 : 0,
                asynchronousProcessors: asyncProcessors.length,
            });

            return renderer;
        } catch (error) {
            Logger.error("video", "WebGPU canvas initialization failed", { error });

            if (processorInitialized) {
                await disposeProcessor(processor);
            }

            device.destroy();

            throw error;
        }
    }

    /**
     * Application-owned canvas configured for WebGPU presentation.
     */
    public get output(): MediaSessionOutput {
        return {
            element: this.canvas,
        };
    }

    /**
     * Returns the current lifecycle state of asynchronous video enhancement.
     */
    public get videoEnhancementState(): VideoEnhancementState {
        return this.enhancementState;
    }

    /**
     * Lazily initializes and enables or immediately bypasses video enhancement.
     *
     * Initialization is paid only on the first enable. Once ready, later
     * disable and enable operations only switch the renderer between original
     * and enhanced frames. Disabling while an asynchronous processor is
     * pending prevents its result from being presented; original frames resume
     * when that call settles because the source texture remains reserved
     * until then.
     */
    public async setVideoEnhancementEnabled(enabled: boolean): Promise<void> {
        if (this.closed) {
            throw new Error("the WebGPU video renderer is closed");
        }

        Logger.debug("video", "video enhancement requested", {
            enabled,
            currentState: this.enhancementState,
            ready: this.enhancementReady,
            processors: this.asyncProcessors.length,
        });

        if (!enabled) {
            this.enhancementEnabled = false;
            this.enhancementGeneration += 1;
            this.setVideoEnhancementState("disabled");

            return;
        }

        if (this.asyncProcessors.length === 0) {
            if (!this.noProcessorsWarningLogged) {
                this.noProcessorsWarningLogged = true;

                Logger.warn("video", "no video enhancement processors are configured");
            }

            this.setVideoEnhancementState("unavailable");

            throw new Error("video enhancement is not configured for this session");
        }

        if (this.enhancementEnabled && this.enhancementReady) {
            return;
        }

        this.enhancementEnabled = true;
        this.enhancementGeneration += 1;
        this.setVideoEnhancementState("initializing");

        if (!this.enhancementReady) {
            try {
                Logger.debug("video", "initializing asynchronous frame processors", {
                    processors: this.asyncProcessors.length,
                });

                this.enhancementInitialization ??= withTimeout(
                    Promise.resolve().then(async () => {
                        for (const processor of this.asyncProcessors) {
                            await processor.initialize(this.device);
                        }
                    }),
                    "WebGPU video enhancement initialization timed out",
                );

                await this.enhancementInitialization;
                this.enhancementReady = true;

                Logger.debug("video", "asynchronous frame processors initialized");
            } catch (error) {
                Logger.error("video", "video enhancement initialization failed", {
                    error,
                });

                this.enhancementInitialization = undefined;
                this.enhancementReady = false;

                await this.disposeAsyncProcessors();

                if (this.enhancementEnabled) {
                    this.enhancementEnabled = false;
                    this.setVideoEnhancementState(
                        error instanceof VideoEnhancementUnavailableError ? "unavailable" : "error",
                    );
                }

                throw new Error("WebGPU video enhancement initialization failed", {
                    cause: error,
                });
            }

            this.enhancementInitialization = undefined;
        }

        if (!this.closed && this.enhancementEnabled) {
            this.setVideoEnhancementState("enabled");
        }
    }

    /**
     * Starts consuming one video track.
     */
    public attachTrack(track: MediaStreamTrack): void {
        if (this.closed || track.kind !== "video" || this.videoTrack === track) {
            return;
        }

        this.wakeLock.setActive(false);
        this.videoTrackSubscription?.dispose();
        this.videoTrackSubscription = undefined;
        this.videoGeneration += 1;
        const generation = this.videoGeneration;
        const previousReader = this.videoReader;
        this.videoReader = undefined;
        this.videoTrack = track;

        this.videoTrackSubscription = new EventEmitter(track).on({
            ended: () => {
                Logger.debug("video", "video track ended", {
                    trackId: track.id,
                });

                this.wakeLock.setActive(false);
            },
        }).ended;

        Logger.debug("video", "video track attached", {
            trackId: track.id,
            label: track.label,
            muted: track.muted,
            readyState: track.readyState,
        });

        void previousReader?.cancel().catch(() => {});
        void this.consumeVideo(track, generation);
    }

    /**
     * Stops consuming the current video track when it leaves the stream.
     */
    public detachTrack(track: MediaStreamTrack): void {
        if (track !== this.videoTrack) {
            return;
        }

        this.wakeLock.setActive(false);
        this.videoGeneration += 1;
        const reader = this.videoReader;
        this.videoReader = undefined;
        this.videoTrack = undefined;
        this.videoTrackSubscription?.dispose();
        this.videoTrackSubscription = undefined;
        void reader?.cancel().catch(() => {});

        Logger.info("video", "video track detached", {
            trackId: track.id,
        });
    }

    /**
     * Returns visible video geometry used to normalize absolute pointer input
     * and scale relative movement.
     */
    public inputGeometry(element: HTMLElement): InputGeometry {
        const bounds = this.canvas.getBoundingClientRect();
        if (
            this.sourceWidth <= 0 ||
            this.sourceHeight <= 0 ||
            bounds.width <= 0 ||
            bounds.height <= 0
        ) {
            return {
                area: element.getBoundingClientRect(),
                scaleX: 1,
                scaleY: 1,
            };
        }

        const scale = Math.min(bounds.width / this.sourceWidth, bounds.height / this.sourceHeight);
        const width = this.sourceWidth * scale;
        const height = this.sourceHeight * scale;
        const area = new DOMRect(
            bounds.left + (bounds.width - width) / 2,
            bounds.top + (bounds.height - height) / 2,
            width,
            height,
        );

        return {
            area,
            scaleX: area.width > 0 ? this.sourceWidth / area.width : 1,
            scaleY: area.height > 0 ? this.sourceHeight / area.height : 1,
        };
    }

    /**
     * Stops video consumption and releases WebGPU and DOM observers.
     */
    public async close(): Promise<void> {
        if (this.closed) {
            return;
        }

        Logger.debug("video", "closing WebGPU video renderer", {
            width: this.sourceWidth,
            height: this.sourceHeight,
        });

        this.closed = true;
        this.videoGeneration += 1;
        this.enhancementEnabled = false;
        this.enhancementGeneration += 1;
        const reader = this.videoReader;
        this.videoReader = undefined;
        this.videoTrackSubscription?.dispose();
        this.videoTrackSubscription = undefined;
        this.videoTrack = undefined;
        this.wakeLock.setActive(false);
        await this.wakeLock.close();
        this.resizeObserver.disconnect();
        this.deviceErrorSubscription.dispose();
        this.windowResizeSubscription.dispose();

        await reader?.cancel().catch(() => {});
        await this.enhancementInitialization?.catch(() => {});
        await this.enhancementWork?.catch(() => {});
        await disposeProcessor(this.processor);
        await this.disposeAsyncProcessors();
        this.sourceTexture?.destroy();
        this.context.unconfigure();
        this.device.destroy();
    }

    private async consumeVideo(track: MediaStreamTrack, generation: number): Promise<void> {
        let reader: ReadableStreamDefaultReader<VideoFrame> | undefined;

        try {
            const processor = new MediaStreamTrackProcessor({
                track,
                maxBufferSize: 1,
            });

            reader = processor.readable.getReader();
            this.videoReader = reader;

            while (!this.closed && generation === this.videoGeneration) {
                const { done, value } = await reader.read();
                if (done || !value) {
                    break;
                }

                try {
                    this.draw(value);
                } finally {
                    value.close();
                }
            }
        } catch (error) {
            if (!this.closed && generation === this.videoGeneration) {
                this.reportError(error);
            }
        } finally {
            if (this.videoReader === reader) {
                this.videoReader = undefined;
            }
        }
    }

    private draw(frame: VideoFrame): void {
        if (this.gpuBusy) {
            return;
        }

        const sourceWidth = frame.displayWidth;
        const sourceHeight = frame.displayHeight;
        if (sourceWidth <= 0 || sourceHeight <= 0) {
            return;
        }

        this.sourceWidth = sourceWidth;
        this.sourceHeight = sourceHeight;
        if (this.resizePending) {
            this.syncCanvasSize();
            this.resizePending = false;
        }

        const source = this.ensureSourceTexture(sourceWidth, sourceHeight);
        this.device.queue.copyExternalImageToTexture({ source: frame }, { texture: source }, [
            sourceWidth,
            sourceHeight,
        ]);

        if (this.asyncProcessors.length > 0 && this.enhancementEnabled && this.enhancementReady) {
            this.processFrameChain(source);

            return;
        }

        const viewport = fitViewport(
            this.canvas.width,
            this.canvas.height,
            sourceWidth,
            sourceHeight,
        );

        const encoder = this.device.createCommandEncoder({
            label: "nictus-presentation",
        });

        const target = this.context.getCurrentTexture().createView();
        if (this.processor) {
            const processed = this.processor.process(source, encoder);
            if (!processed) {
                throw new Error("the WebGPU frame processor returned no texture");
            }

            this.pipelines.encodeTexture(encoder, target, processed, viewport);
        } else {
            this.pipelines.encodeTexture(encoder, target, source, viewport);
        }

        this.device.queue.submit([encoder.finish()]);
        this.wakeLock.setActive(true);
        this.gpuBusy = true;
        void this.device.queue
            .onSubmittedWorkDone()
            .finally(() => {
                this.gpuBusy = false;
            })
            .catch(() => {});
    }

    private processFrameChain(source: GPUTexture): void {
        const videoGeneration = this.videoGeneration;
        const enhancementGeneration = this.enhancementGeneration;
        this.gpuBusy = true;

        const work = this.runFrameChain(source, videoGeneration, enhancementGeneration);
        this.enhancementWork = work;
        void work
            .finally(() => {
                this.gpuBusy = false;

                if (this.enhancementWork === work) {
                    this.enhancementWork = undefined;
                }
            })
            .catch(() => {});
    }

    private async runFrameChain(
        source: GPUTexture,
        videoGeneration: number,
        enhancementGeneration: number,
    ): Promise<void> {
        let processed = source;
        try {
            for (const processor of this.asyncProcessors) {
                const output = await processor.process(processed);
                if (!output) {
                    throw new Error("an asynchronous frame processor returned no texture");
                }

                processed = output;
                if (
                    this.closed ||
                    this.failed ||
                    videoGeneration !== this.videoGeneration ||
                    enhancementGeneration !== this.enhancementGeneration ||
                    !this.enhancementEnabled
                ) {
                    await this.device.queue.onSubmittedWorkDone();

                    return;
                }
            }
        } catch (error) {
            Logger.error("video", "video enhancement frame processing failed", {
                error,
            });

            await this.device.queue.onSubmittedWorkDone().catch(() => {});
            await this.failEnhancement();

            return;
        }

        try {
            if (this.resizePending) {
                this.syncCanvasSize();
                this.resizePending = false;
            }

            const viewport = fitViewport(
                this.canvas.width,
                this.canvas.height,
                this.sourceWidth,
                this.sourceHeight,
            );

            const encoder = this.device.createCommandEncoder({
                label: "nictus-enhanced-frame",
            });

            const target = this.context.getCurrentTexture().createView();
            this.pipelines.encodeTexture(encoder, target, processed, viewport);
            this.device.queue.submit([encoder.finish()]);
            this.wakeLock.setActive(true);

            await this.device.queue.onSubmittedWorkDone();
        } catch (error) {
            this.reportError(error);
        }
    }

    private async failEnhancement(): Promise<void> {
        if (this.closed) {
            return;
        }

        Logger.warn("video", "video enhancement disabled after failure");

        this.enhancementEnabled = false;
        this.enhancementReady = false;
        this.enhancementGeneration += 1;
        this.setVideoEnhancementState("error");
        await this.disposeAsyncProcessors();
    }

    private async disposeAsyncProcessors(): Promise<void> {
        for (let index = this.asyncProcessors.length - 1; index >= 0; index -= 1) {
            await disposeProcessor(this.asyncProcessors[index]);
        }
    }

    private setVideoEnhancementState(state: VideoEnhancementState): void {
        if (this.enhancementState === state) {
            return;
        }

        const previous = this.enhancementState;
        this.enhancementState = state;
        this.emit("enhancementstatechange", state);

        Logger.info("video", "video enhancement state changed", {
            previous,
            state,
        });
    }

    private ensureSourceTexture(width: number, height: number): GPUTexture {
        if (
            this.sourceTexture &&
            this.sourceTextureWidth === width &&
            this.sourceTextureHeight === height
        ) {
            return this.sourceTexture;
        }

        const previousWidth = this.sourceTextureWidth;
        const previousHeight = this.sourceTextureHeight;
        this.sourceTexture?.destroy();
        this.sourceTexture = this.device.createTexture({
            label: "nictus-video-frame",
            size: [width, height],
            format: "rgba8unorm",
            usage:
                GPU_TEXTURE_USAGE_COPY_DST |
                GPU_TEXTURE_USAGE_RENDER_ATTACHMENT |
                GPU_TEXTURE_USAGE_TEXTURE_BINDING,
        });

        this.sourceTextureWidth = width;
        this.sourceTextureHeight = height;

        Logger.info("video", "decoded video texture size changed", {
            width,
            height,
            previousWidth,
            previousHeight,
        });

        return this.sourceTexture;
    }

    private syncCanvasSize(): void {
        if (this.closed) {
            return;
        }

        const maxDimension = this.device.limits.maxTextureDimension2D;
        const clientWidth = Math.max(1, this.canvas.clientWidth);
        const clientHeight = Math.max(1, this.canvas.clientHeight);
        const scale = Math.min(
            window.devicePixelRatio || 1,
            maxDimension / clientWidth,
            maxDimension / clientHeight,
        );

        const width = Math.max(1, Math.round(clientWidth * scale));
        const height = Math.max(1, Math.round(clientHeight * scale));
        if (this.canvas.width === width && this.canvas.height === height) {
            return;
        }

        const previousWidth = this.canvas.width;
        const previousHeight = this.canvas.height;
        this.canvas.width = width;
        this.canvas.height = height;
        this.context.configure({
            device: this.device,
            format: this.format,
            alphaMode: "opaque",
        });

        Logger.debug("video", "canvas backing size changed", {
            width,
            height,
            previousWidth,
            previousHeight,
        });
    }

    private reportError(error: unknown): void {
        if (this.closed || this.failed) {
            return;
        }

        const failure = error instanceof Error ? error : new Error(String(error));

        this.failed = true;
        this.wakeLock.setActive(false);
        this.emit("error", failure);
        void this.videoReader?.cancel().catch(() => {});
        this.videoReader = undefined;

        Logger.error("video", "fatal WebGPU renderer failure", {
            error: failure,
        });
    }
}

async function disposeProcessor(
    processor?: FrameTextureProcessor | AsyncFrameTextureProcessor,
): Promise<void> {
    try {
        await processor?.dispose?.();
    } catch {
        // Session shutdown must release the WebGPU device even when external
        // cleanup fails.
    }
}

async function requestDeviceWithTimeout(adapter: GPUAdapter): Promise<GPUDevice> {
    let timedOut = false;
    const requiredFeatures: GPUFeatureName[] = [];
    if (adapter.features.has("shader-f16")) {
        requiredFeatures.push("shader-f16");
    }

    const request = adapter.requestDevice({ requiredFeatures }).then((device) => {
        if (timedOut) {
            device.destroy();

            throw new Error("WebGPU device initialization completed after timeout");
        }

        return device;
    });

    return withTimeout(request, "WebGPU device initialization timed out", () => {
        timedOut = true;
    });
}

async function withTimeout<T>(
    promise: Promise<T>,
    message: string,
    onTimeout?: () => void,
): Promise<T> {
    let timer: ReturnType<typeof window.setTimeout> | undefined;
    const timeout = new Promise<never>((_, reject) => {
        timer = window.setTimeout(() => {
            onTimeout?.();
            reject(new Error(message));
        }, WEBGPU_INITIALIZATION_TIMEOUT_MS);
    });

    try {
        return await Promise.race([promise, timeout]);
    } finally {
        if (timer !== undefined) {
            window.clearTimeout(timer);
        }
    }
}
