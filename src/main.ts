import { createApp } from "vue";
import App from "./App.vue";
import CheatWindow from "./components/CheatWindow.vue";
import OcrOverlayWindow from "./components/OcrOverlayWindow.vue";
import OcrSnipWindow from "./components/OcrSnipWindow.vue";
import { api } from "./api";
import "./styles.css";

function formatUnknownError(err: unknown): string {
  if (err instanceof Error) {
    return err.stack ? `${err.name}: ${err.message} | ${err.stack}` : `${err.name}: ${err.message}`;
  }
  if (typeof err === "string") return err;
  try {
    return JSON.stringify(err);
  } catch {
    return String(err);
  }
}

const windowParam =
  typeof window !== "undefined"
    ? new URLSearchParams(window.location.search).get("window")
    : null;

const rootComponent =
  windowParam === "cheat"
    ? CheatWindow
    : windowParam === "ocr"
      ? OcrOverlayWindow
      : windowParam === "ocr-snip"
        ? OcrSnipWindow
        : App;

const app = createApp(rootComponent);

app.config.errorHandler = (err, _instance, info) => {
  api.logFrontendError("ERROR", `vue:${info || "unknown"}`, formatUnknownError(err));
};

window.addEventListener("error", (ev) => {
  const detail = ev.error
    ? formatUnknownError(ev.error)
    : `${ev.message} (${ev.filename}:${ev.lineno}:${ev.colno})`;
  api.logFrontendError("ERROR", "window.error", detail);
});

window.addEventListener("unhandledrejection", (ev) => {
  api.logFrontendError("ERROR", "unhandledrejection", formatUnknownError(ev.reason));
});

app.mount("#app");
