import { ref } from "vue";
import { api } from "./api";
import type { LaunchRuntimePreflight } from "./types";

export type RuntimePromptAction = "registered" | "launch_anyway" | "cancel";

export interface RuntimePromptRequest {
  gameId: number;
  preflight: LaunchRuntimePreflight;
  resolve: (action: RuntimePromptAction) => void;
}

/**
 * 全局运行库缺失提示弹窗状态（模式与 confirm.ts 保持一致）。
 * 同一时间只保留一个未决请求：新请求到来时先取消旧请求。
 */
export const runtimePromptState = ref<RuntimePromptRequest | null>(null);

export function resolveRuntimePrompt(action: RuntimePromptAction) {
  const pending = runtimePromptState.value;
  if (!pending) return;
  runtimePromptState.value = null;
  pending.resolve(action);
}

/**
 * 启动游戏前先做运行库体检：
 * - 体检接口出错时直接降级启动，绝不阻断原有功能；
 * - 体检通过直接启动；
 * - 缺失运行库时弹出全局 RuntimePromptDialog 等待用户决策。
 */
export async function launchGameWithRuntimeCheck(gameId: number): Promise<boolean> {
  let pf: LaunchRuntimePreflight;
  try {
    pf = await api.runtimePreflightGame(gameId);
  } catch {
    await api.launchGame(gameId);
    return true;
  }

  if (pf.ok) {
    await api.launchGame(gameId);
    return true;
  }

  // 已有未决弹窗时，先取消旧请求再挂起新的
  if (runtimePromptState.value) resolveRuntimePrompt("cancel");

  const action = await new Promise<RuntimePromptAction>((resolve) => {
    runtimePromptState.value = { gameId, preflight: pf, resolve };
  });

  if (action === "cancel") return false;
  await api.launchGame(gameId);
  return true;
}
