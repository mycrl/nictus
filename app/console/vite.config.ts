import { defineConfig } from "vite";

import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

// https://vite.dev/config/
export default defineConfig({
    plugins: [react(), tailwindcss()],
    build: {
        assetsInlineLimit: (filePath) => (filePath.endsWith(".wgsl") ? false : undefined),
    },
    server: {
        proxy: {
            "/api": {
                target: "http://127.0.0.1:8080",
                ws: true,
            },
        },
    },
});
