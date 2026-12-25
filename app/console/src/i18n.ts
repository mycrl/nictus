import i18n from "i18next";
import { initReactI18next } from "react-i18next";

export const supportedLanguages = ["zh", "en", "ja"] as const;
export type SupportedLanguage = (typeof supportedLanguages)[number];

const en = {
    "app.title": "Nictus Stream Control",
    "language.label": "Language",
    "language.zh": "中文",
    "language.en": "English",
    "language.ja": "日本語",
    "agents.controlPlane": "NICTUS / CONTROL PLANE",
    "agents.liveGateway": "LIVE GATEWAY",
    "agents.systemNominal": "SYSTEM NOMINAL",
    "agents.agentDiscovery": "Agent discovery",
    "agents.title": "Available systems",
    "agents.description":
        "Select an online compute agent, configure the transport envelope, and establish a low-latency media session.",
    "agents.metric.agents": "Agents",
    "agents.metric.targets": "Targets",
    "agents.metric.sessions": "Sessions",
    "agents.metric.link": "Link",
    "agents.metric.poll": "Poll",
    "agents.metric.sync": "Sync",
    "agents.ready": "READY",
    "agents.pollValue": "5.0 SEC",
    "agents.error": "ERR",
    "agents.scanning": "Scanning agent registry...",
    "agents.registryEmpty": "Registry empty",
    "agents.noSystems": "No systems responding",
    "agents.noLiveAgents": "Start a Nictus agent and verify that its gateway stream is attached.",
    "agents.footerTransport": "Transport / WebRTC",
    "agents.footerSignal": "Signal / yamux duplex stream",
    "agents.footerBuild": "Build / NICTUS-EDGE",
    "agents.agentIndex": "Agent {{index}}",
    "agents.online": "Online",
    "agents.noPreview": "No preview",
    "agents.awaitingTelemetry": "Awaiting visual telemetry",
    "agents.previewLive": "Preview / Live",
    "agents.linkReady": "Link ready",
    "agents.codec": "Codec",
    "agents.resolution": "Resolution",
    "agents.frameRate": "Frame rate",
    "agents.bitrate": "Bitrate",
    "agents.negotiating": "Negotiating link...",
    "agents.connect": "Connect",
    "agents.launch": "Launch",
    "agents.streamDesktop": "Stream desktop",
    "agents.mode": "Mode",
    "agents.mode.wgc": "WGC window",
    "agents.mode.unrealBridge": "Unreal bridge",
    "agents.mode.desktop": "Desktop",
    "agents.active": "Running",
    "agents.desktop": "Desktop",
    "agents.noTargets": "No desktop or games configured on this agent.",
    "agents.session": "Session",
    "agents.occupied": "In use",
    "agents.establishSession": "Establish session",
    "stream.returnRegistry": "Return to registry",
    "stream.resolving": "Resolving session manifest...",
    "stream.unassigned": "UNASSIGNED",
    "stream.sessionLink": "Nictus session link",
    "stream.codec": "Codec",
    "stream.signal": "Signal",
    "stream.frame": "Frame",
    "stream.target": "Target",
    "stream.stable": "STABLE",
    "stream.settings": "Stream settings",
    "stream.statsDisplay": "Stats",
    "stream.statsMode.off": "Off",
    "stream.statsMode.compact": "Compact",
    "stream.statsMode.full": "Full",
    "stream.control": "Control",
    "stream.mouseMode": "Mouse",
    "stream.mouseMode.visible": "Visible",
    "stream.mouseMode.captured": "Captured",
    "stream.mouseMode.clickCapture": "Click stream",
    "stream.audio": "Audio",
    "stream.videoEnhancement": "Enhancement",
    "stream.enhancement.disabled": "Off",
    "stream.enhancement.initializing": "Preparing",
    "stream.enhancement.enabled": "On",
    "stream.enhancement.unavailable": "Unavailable",
    "stream.enhancement.error": "Error",
    "stream.language": "Language",
    "stream.fullscreen": "Fullscreen",
    "stream.on": "On",
    "stream.off": "Off",
    "stream.clickMedia": "Click the media surface to capture the pointer and enable audio.",
    "stream.escRelease": "ESC releases control",
    "stream.stats.latency": "Latency",
    "stream.stats.rtt": "RTT",
    "stream.stats.videoBitrate": "Video bitrate",
    "stream.stats.video": "Video",
    "stream.stats.jitter": "Jitter",
    "stream.stats.packetLoss": "Loss",
} as const;

type TranslationResource = Record<keyof typeof en, string>;

const zh: TranslationResource = {
    "app.title": "Nictus 串流控制台",
    "language.label": "语言",
    "language.zh": "中文",
    "language.en": "English",
    "language.ja": "日本語",
    "agents.controlPlane": "NICTUS / 控制平面",
    "agents.liveGateway": "实时网关",
    "agents.systemNominal": "系统正常",
    "agents.agentDiscovery": "代理发现",
    "agents.title": "可用系统",
    "agents.description": "选择在线计算代理，配置传输参数并建立低延迟媒体会话。",
    "agents.metric.agents": "代理",
    "agents.metric.targets": "串流目标",
    "agents.metric.sessions": "会话",
    "agents.metric.link": "链路",
    "agents.metric.poll": "轮询",
    "agents.metric.sync": "同步",
    "agents.ready": "就绪",
    "agents.pollValue": "5.0 秒",
    "agents.error": "错误",
    "agents.scanning": "正在扫描代理注册表...",
    "agents.registryEmpty": "注册表为空",
    "agents.noSystems": "没有系统响应",
    "agents.noLiveAgents": "启动 Nictus 代理，并确认网关流已附加。",
    "agents.footerTransport": "传输 / WebRTC",
    "agents.footerSignal": "信令 / yamux 双向流",
    "agents.footerBuild": "构建 / NICTUS-EDGE",
    "agents.agentIndex": "代理 {{index}}",
    "agents.online": "在线",
    "agents.noPreview": "无预览",
    "agents.awaitingTelemetry": "等待视觉遥测",
    "agents.previewLive": "预览 / 实时",
    "agents.linkReady": "链路就绪",
    "agents.codec": "编码",
    "agents.resolution": "分辨率",
    "agents.frameRate": "帧率",
    "agents.bitrate": "码率",
    "agents.negotiating": "正在协商链路...",
    "agents.connect": "连接",
    "agents.launch": "启动",
    "agents.streamDesktop": "串流桌面",
    "agents.mode": "模式",
    "agents.mode.wgc": "WGC 窗口",
    "agents.mode.unrealBridge": "Unreal 桥接",
    "agents.mode.desktop": "桌面",
    "agents.active": "运行中",
    "agents.desktop": "桌面",
    "agents.noTargets": "此代理尚未配置桌面或游戏。",
    "agents.session": "会话",
    "agents.occupied": "占用中",
    "agents.establishSession": "建立会话",
    "stream.returnRegistry": "返回代理列表",
    "stream.resolving": "正在解析会话清单...",
    "stream.unassigned": "未分配",
    "stream.sessionLink": "Nictus 会话链路",
    "stream.codec": "编码",
    "stream.signal": "信令",
    "stream.frame": "画面",
    "stream.target": "目标",
    "stream.stable": "稳定",
    "stream.settings": "串流设置",
    "stream.statsDisplay": "状态",
    "stream.statsMode.off": "关闭",
    "stream.statsMode.compact": "简洁",
    "stream.statsMode.full": "完整",
    "stream.control": "控制",
    "stream.mouseMode": "鼠标",
    "stream.mouseMode.visible": "可见",
    "stream.mouseMode.captured": "已锁定",
    "stream.mouseMode.clickCapture": "点击画面捕获",
    "stream.audio": "音频",
    "stream.videoEnhancement": "画质增强",
    "stream.enhancement.disabled": "关闭",
    "stream.enhancement.initializing": "准备中",
    "stream.enhancement.enabled": "开启",
    "stream.enhancement.unavailable": "不可用",
    "stream.enhancement.error": "错误",
    "stream.language": "语言",
    "stream.fullscreen": "全屏",
    "stream.on": "开",
    "stream.off": "关",
    "stream.clickMedia": "点击媒体画面以捕获指针并启用音频。",
    "stream.escRelease": "ESC 释放控制",
    "stream.stats.latency": "延迟",
    "stream.stats.rtt": "往返延迟",
    "stream.stats.videoBitrate": "视频码率",
    "stream.stats.video": "帧率",
    "stream.stats.jitter": "抖动",
    "stream.stats.packetLoss": "丢包",
};

const ja: TranslationResource = {
    "app.title": "Nictus ストリーム制御",
    "language.label": "言語",
    "language.zh": "中文",
    "language.en": "English",
    "language.ja": "日本語",
    "agents.controlPlane": "NICTUS / コントロールプレーン",
    "agents.liveGateway": "ライブゲートウェイ",
    "agents.systemNominal": "システム正常",
    "agents.agentDiscovery": "エージェント検出",
    "agents.title": "利用可能なシステム",
    "agents.description":
        "オンライン計算エージェントを選択し、転送設定を構成して低遅延メディアセッションを確立します。",
    "agents.metric.agents": "エージェント",
    "agents.metric.targets": "配信先",
    "agents.metric.sessions": "セッション",
    "agents.metric.link": "リンク",
    "agents.metric.poll": "ポーリング",
    "agents.metric.sync": "同期",
    "agents.ready": "準備完了",
    "agents.pollValue": "5.0 秒",
    "agents.error": "エラー",
    "agents.scanning": "エージェントレジストリを走査中...",
    "agents.registryEmpty": "レジストリは空です",
    "agents.noSystems": "応答するシステムがありません",
    "agents.noLiveAgents":
        "Nictus エージェントを起動し、ゲートウェイストリームが接続されていることを確認してください。",
    "agents.footerTransport": "転送 / WebRTC",
    "agents.footerSignal": "シグナル / yamux 双方向ストリーム",
    "agents.footerBuild": "ビルド / NICTUS-EDGE",
    "agents.agentIndex": "エージェント {{index}}",
    "agents.online": "オンライン",
    "agents.noPreview": "プレビューなし",
    "agents.awaitingTelemetry": "映像テレメトリを待機中",
    "agents.previewLive": "プレビュー / ライブ",
    "agents.linkReady": "リンク準備完了",
    "agents.codec": "コーデック",
    "agents.resolution": "解像度",
    "agents.frameRate": "フレームレート",
    "agents.bitrate": "ビットレート",
    "agents.negotiating": "リンクをネゴシエート中...",
    "agents.connect": "接続",
    "agents.launch": "起動",
    "agents.streamDesktop": "デスクトップを配信",
    "agents.mode": "モード",
    "agents.mode.wgc": "WGC ウィンドウ",
    "agents.mode.unrealBridge": "Unreal ブリッジ",
    "agents.mode.desktop": "デスクトップ",
    "agents.active": "実行中",
    "agents.desktop": "デスクトップ",
    "agents.noTargets": "このエージェントにはデスクトップもゲームも設定されていません。",
    "agents.session": "セッション",
    "agents.occupied": "使用中",
    "agents.establishSession": "セッションを確立",
    "stream.returnRegistry": "レジストリへ戻る",
    "stream.resolving": "セッションマニフェストを解決中...",
    "stream.unassigned": "未割り当て",
    "stream.sessionLink": "Nictus セッションリンク",
    "stream.codec": "コーデック",
    "stream.signal": "シグナル",
    "stream.frame": "フレーム",
    "stream.target": "ターゲット",
    "stream.stable": "安定",
    "stream.settings": "ストリーム設定",
    "stream.statsDisplay": "状態",
    "stream.statsMode.off": "オフ",
    "stream.statsMode.compact": "簡易",
    "stream.statsMode.full": "詳細",
    "stream.control": "操作",
    "stream.mouseMode": "マウス",
    "stream.mouseMode.visible": "表示",
    "stream.mouseMode.captured": "ロック中",
    "stream.mouseMode.clickCapture": "画面をクリック",
    "stream.audio": "音声",
    "stream.videoEnhancement": "画質強化",
    "stream.enhancement.disabled": "オフ",
    "stream.enhancement.initializing": "準備中",
    "stream.enhancement.enabled": "オン",
    "stream.enhancement.unavailable": "利用不可",
    "stream.enhancement.error": "エラー",
    "stream.language": "言語",
    "stream.fullscreen": "全画面",
    "stream.on": "オン",
    "stream.off": "オフ",
    "stream.clickMedia": "メディア画面をクリックしてポインターをキャプチャし、音声を有効にします。",
    "stream.escRelease": "ESC で制御を解除",
    "stream.stats.latency": "遅延",
    "stream.stats.rtt": "往復遅延",
    "stream.stats.videoBitrate": "映像ビットレート",
    "stream.stats.video": "フレームレート",
    "stream.stats.jitter": "ジッター",
    "stream.stats.packetLoss": "ロス",
};

declare module "i18next" {
    interface CustomTypeOptions {
        defaultNS: "translation";
        resources: {
            translation: typeof en;
        };
    }
}

const language = detectLanguage();

void i18n
    .use(initReactI18next)
    .init({
        resources: {
            en: { translation: en },
            zh: { translation: zh },
            ja: { translation: ja },
        },
        lng: language,
        fallbackLng: "en",
        interpolation: {
            escapeValue: false,
        },
    })
    .then(() => syncDocumentLanguage(language));

i18n.on("languageChanged", (value) => {
    const language = normalizeLanguage(value);
    localStorage.setItem("nictus.language", language);
    syncDocumentLanguage(language);
});

export async function setLanguage(language: SupportedLanguage): Promise<void> {
    await i18n.changeLanguage(language);
}

function detectLanguage(): SupportedLanguage {
    const stored = localStorage.getItem("nictus.language");
    if (stored) {
        return normalizeLanguage(stored);
    }

    return normalizeLanguage(navigator.language);
}

function normalizeLanguage(language: string): SupportedLanguage {
    const languageCode = language.toLowerCase().split("-")[0];

    return supportedLanguages.includes(languageCode as SupportedLanguage)
        ? (languageCode as SupportedLanguage)
        : "en";
}

function syncDocumentLanguage(language: SupportedLanguage): void {
    document.documentElement.lang = language === "zh" ? "zh-CN" : language;
    document.title = i18n.t("app.title");
}

export default i18n;
