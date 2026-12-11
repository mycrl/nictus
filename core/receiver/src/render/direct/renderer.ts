import type { MediaSessionOutput, VideoOutputProvider, FrameTextureProcessor } from "../provider";
import type { InputGeometry } from "../../input/index";
import { WebGpuPipelines } from "./pipeline";
import { fitViewport } from "./viewport";
import { ScreenWakeLockController } from "./wake-lock";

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

/**
 * Signals that the current environment cannot initialize the WebGPU backend.
 *
 * The output controller uses this error to select the native video fallback
 * without treating ordinary application configuration errors as capability
 * failures.
 */
export class WebGpuUnavailableError extends Error {
    public constructor(message: string, cause?: unknown) {
        super(message, { cause });
        this.name = "WebGpuUnavailableError";
    }
}

/**
 * Owns zero-copy WebGPU presentation, optional frame processing, and audio.
 *
 * Inbound video is consumed through MediaStreamTrackProcessor. Each decoded
 * VideoFrame is copied directly into a reusable GPUTexture, avoiding a hidden
 * video element, 2D-canvas copy, or CPU readback in the steady-state media
 * path. The explicit GPU copy works around Chromium/Windows black output from
 * importExternalTexture(VideoFrame).
 */
export class WebGpuVideoRenderer extends EventTarget {
    private readonly audio: HTMLAudioElement;
    private readonly audioStream = new MediaStream();
    private readonly resizeObserver: ResizeObserver;
    private readonly pipelines: WebGpuPipelines;
    private readonly wakeLock = new ScreenWakeLockController();
    private attachedStream?: MediaStream;
    private videoReader?: ReadableStreamDefaultReader<VideoFrame>;
    private videoTrack?: MediaStreamTrack;
    private videoGeneration = 0;
    private sourceTexture?: GPUTexture;
    private sourceTextureWidth = 0;
    private sourceTextureHeight = 0;
    private sourceWidth = 0;
    private sourceHeight = 0;
    private gpuBusy = false;
    private resizePending = false;
    private audioEnabled = false;
    private closed = false;
    private failed = false;

    private constructor(
        private readonly canvas: HTMLCanvasElement,
        private readonly device: GPUDevice,
        private readonly context: GPUCanvasContext,
        private readonly format: GPUTextureFormat,
        pipelines: WebGpuPipelines,
        private readonly processor?: FrameTextureProcessor,
    ) {
        super();
        this.pipelines = pipelines;
        this.audio = this.createAudioElement();

        // Apply canvas size changes only when rendering the next frame. Resizing
        // the backing texture clears it and would flash black on a static feed.
        this.resizeObserver = new ResizeObserver(() => {
            this.resizePending = true;
        });

        this.resizeObserver.observe(this.canvas);
        this.device.addEventListener("uncapturederror", this.handleUncapturedError);
        window.addEventListener("resize", this.handleWindowResize);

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
        provideOutput: VideoOutputProvider,
        processor?: FrameTextureProcessor,
    ): Promise<WebGpuVideoRenderer> {
        if (!navigator.gpu) {
            throw new WebGpuUnavailableError("WebGPU is not available in this browser");
        }

        if (typeof MediaStreamTrackProcessor === "undefined") {
            throw new WebGpuUnavailableError(
                "MediaStreamTrackProcessor is not available in this browser",
            );
        }

        let adapter: GPUAdapter | null;
        let device: GPUDevice;

        try {
            adapter = await withTimeout(
                navigator.gpu.requestAdapter(),
                "WebGPU adapter initialization timed out",
            );

            if (!adapter) {
                throw new Error("no compatible GPU adapter");
            }

            device = await requestDeviceWithTimeout(adapter);
        } catch (error) {
            throw new WebGpuUnavailableError("WebGPU device initialization failed", error);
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
            await disposeProcessor(processor);
            device.destroy();

            throw new WebGpuUnavailableError("WebGPU frame processor initialization failed", error);
        }

        try {
            const element = await provideOutput("webgpu");
            if (!(element instanceof HTMLCanvasElement)) {
                throw new TypeError("the WebGPU output provider must return a canvas");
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

            return new WebGpuVideoRenderer(element, device, context, format, pipelines, processor);
        } catch (error) {
            if (processorInitialized) {
                await disposeProcessor(processor);
            }

            device.destroy();

            throw error;
        }
    }

    /**
     * Selected backend and application-owned DOM element.
     */
    public get output(): MediaSessionOutput {
        return {
            kind: "webgpu",
            element: this.canvas,
        };
    }

    /**
     * Returns whether audible playback has been requested.
     */
    public get isAudioEnabled(): boolean {
        return this.audioEnabled;
    }

    /**
     * Binds inbound tracks and listens for tracks added after negotiation.
     */
    public attachStream(stream: MediaStream): void {
        if (this.closed || this.attachedStream === stream) {
            return;
        }

        this.detachStream();

        this.attachedStream = stream;

        stream.addEventListener("addtrack", this.handleTrackAdded);
        stream.addEventListener("removetrack", this.handleTrackRemoved);

        for (const track of stream.getTracks()) {
            this.attachTrackInternal(track);
        }
    }

    /**
     * Adds one video or audio track without relying on MediaStream events.
     */
    public attachTrack(track: MediaStreamTrack): void {
        if (!this.closed) {
            this.attachTrackInternal(track);
        }
    }

    /**
     * Enables or disables hidden audio playback.
     */
    public async setAudioEnabled(enabled: boolean): Promise<void> {
        if (this.closed) {
            throw new Error("the video renderer is closed");
        }

        if (!enabled) {
            this.updateAudioEnabled(false);
            this.audio.muted = true;
            this.audio.pause();

            return;
        }

        this.updateAudioEnabled(true);
        this.audio.muted = false;
        if (this.audioStream.getAudioTracks().length === 0) {
            return;
        }

        try {
            await this.audio.play();
        } catch (error) {
            this.updateAudioEnabled(false);
            this.audio.muted = true;
            this.audio.pause();

            throw error;
        }
    }

    /**
     * Returns visible video geometry used to scale relative pointer input.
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
     * Stops media consumption and releases WebGPU, audio, and DOM observers.
     */
    public async close(): Promise<void> {
        if (this.closed) {
            return;
        }

        this.closed = true;
        this.videoGeneration += 1;
        const reader = this.videoReader;
        this.videoReader = undefined;
        this.detachStream();
        await this.wakeLock.close();
        this.resizeObserver.disconnect();
        window.removeEventListener("resize", this.handleWindowResize);
        this.device.removeEventListener("uncapturederror", this.handleUncapturedError);
        this.audio.pause();
        this.audio.srcObject = null;
        this.audio.remove();
        for (const track of this.audioStream.getTracks()) {
            this.audioStream.removeTrack(track);
        }

        await reader?.cancel().catch(() => {});
        await disposeProcessor(this.processor);
        this.sourceTexture?.destroy();
        this.context.unconfigure();
        this.device.destroy();
    }

    private attachTrackInternal(track: MediaStreamTrack): void {
        if (track.kind === "video") {
            this.setVideoTrack(track);
        } else if (track.kind === "audio") {
            this.setAudioTrack(track);
        }
    }

    private detachTrack(track: MediaStreamTrack): void {
        if (track === this.videoTrack) {
            this.wakeLock.setActive(false);
            this.videoGeneration += 1;
            const reader = this.videoReader;
            this.videoReader = undefined;
            this.videoTrack = undefined;
            track.removeEventListener("ended", this.handleVideoTrackEnded);
            void reader?.cancel().catch(() => {});
        } else {
            this.audioStream.removeTrack(track);
        }
    }

    private setVideoTrack(track: MediaStreamTrack): void {
        if (this.closed || track.kind !== "video" || this.videoTrack === track) {
            return;
        }

        this.wakeLock.setActive(false);
        this.videoTrack?.removeEventListener("ended", this.handleVideoTrackEnded);
        this.videoGeneration += 1;
        const generation = this.videoGeneration;
        const previousReader = this.videoReader;
        this.videoReader = undefined;
        this.videoTrack = track;
        track.addEventListener("ended", this.handleVideoTrackEnded);
        void previousReader?.cancel().catch(() => {});
        void this.consumeVideo(track, generation);
    }

    private setAudioTrack(track: MediaStreamTrack): void {
        for (const current of this.audioStream.getTracks()) {
            if (current !== track) {
                this.audioStream.removeTrack(current);
            }
        }

        if (!this.audioStream.getTracks().includes(track)) {
            this.audioStream.addTrack(track);
        }

        this.startAudioPlayback();
    }

    private detachStream(): void {
        const stream = this.attachedStream;
        if (!stream) {
            return;
        }

        for (const track of stream.getTracks()) {
            this.detachTrack(track);
        }

        stream.removeEventListener("addtrack", this.handleTrackAdded);
        stream.removeEventListener("removetrack", this.handleTrackRemoved);
        this.attachedStream = undefined;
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
        const source = this.ensureSourceTexture(sourceWidth, sourceHeight);
        this.device.queue.copyExternalImageToTexture({ source: frame }, { texture: source }, [
            sourceWidth,
            sourceHeight,
        ]);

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
        void this.device.queue.onSubmittedWorkDone().then(
            () => {
                this.gpuBusy = false;
            },
            () => {
                this.gpuBusy = false;
            },
        );
    }

    private ensureSourceTexture(width: number, height: number): GPUTexture {
        if (
            this.sourceTexture &&
            this.sourceTextureWidth === width &&
            this.sourceTextureHeight === height
        ) {
            return this.sourceTexture;
        }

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

        this.canvas.width = width;
        this.canvas.height = height;
        this.context.configure({
            device: this.device,
            format: this.format,
            alphaMode: "opaque",
        });
    }

    private createAudioElement(): HTMLAudioElement {
        const audio = document.createElement("audio");
        audio.autoplay = true;
        audio.muted = true;
        audio.setAttribute("aria-hidden", "true");
        audio.style.position = "fixed";
        audio.style.width = "1px";
        audio.style.height = "1px";
        audio.style.opacity = "0";
        audio.style.pointerEvents = "none";
        audio.srcObject = this.audioStream;
        document.body.append(audio);

        return audio;
    }

    private startAudioPlayback(): void {
        if (this.closed || this.audioStream.getAudioTracks().length === 0) {
            return;
        }

        this.audio.muted = !this.audioEnabled;
        void this.audio.play().catch(() => {
            this.updateAudioEnabled(false);
            this.audio.muted = true;
        });
    }

    private updateAudioEnabled(enabled: boolean): void {
        if (this.audioEnabled === enabled) {
            return;
        }

        this.audioEnabled = enabled;
        this.dispatchEvent(new CustomEvent<boolean>("audiostatechange", { detail: enabled }));
    }

    private reportError(error: unknown): void {
        if (this.closed || this.failed) {
            return;
        }

        this.failed = true;
        this.wakeLock.setActive(false);
        const reason = error instanceof Error ? error : new Error(String(error));
        this.dispatchEvent(new CustomEvent<Error>("error", { detail: reason }));
        void this.videoReader?.cancel().catch(() => {});
        this.videoReader = undefined;
    }

    private readonly handleTrackAdded = (event: Event): void => {
        this.attachTrackInternal((event as MediaStreamTrackEvent).track);
    };

    private readonly handleTrackRemoved = (event: Event): void => {
        this.detachTrack((event as MediaStreamTrackEvent).track);
    };

    private readonly handleVideoTrackEnded = (): void => {
        this.wakeLock.setActive(false);
    };

    private readonly handleWindowResize = (): void => {
        this.resizePending = true;
    };

    private readonly handleUncapturedError = (event: Event): void => {
        const error = (event as GPUUncapturedErrorEvent).error;
        this.reportError(error);
    };
}

async function disposeProcessor(processor?: FrameTextureProcessor): Promise<void> {
    try {
        await processor?.dispose?.();
    } catch {
        // Session shutdown must release the WebGPU device even when external
        // cleanup fails.
    }
}

async function requestDeviceWithTimeout(adapter: GPUAdapter): Promise<GPUDevice> {
    let timedOut = false;
    const request = adapter.requestDevice().then((device) => {
        if (timedOut) {
            device.destroy();

            throw new Error("WebGPU device initialization completed after timeout");
        }

        return device;
    });

    try {
        return await withTimeout(request, "WebGPU device initialization timed out", () => {
            timedOut = true;
        });
    } catch (error) {
        timedOut = true;

        throw error;
    }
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
