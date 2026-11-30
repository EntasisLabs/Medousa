import { invoke } from "@tauri-apps/api/core";
import type { ChannelId, ProductConfigSummary } from "$lib/types/messaging";
import {
  integrationBaseUrl,
  integrationSecretConfigured,
  patchIntegrationBaseUrl,
  resolveSecretTarget,
  upsertIntegrationSecret,
} from "$lib/integrationsClient";
import { isTauriMobilePlatform } from "$lib/platform";
import { loadWorkshopRegistry } from "$lib/workshops";
import {
  secretWorkshopScope,
  type SecretWorkshopScope,
} from "$lib/utils/secretWorkshopScope";

async function activeSecretScope(): Promise<SecretWorkshopScope> {
  return secretWorkshopScope(
    await loadWorkshopRegistry(),
    isTauriMobilePlatform(),
  );
}

export async function loadProductConfigSummary(): Promise<ProductConfigSummary> {
  return invoke<ProductConfigSummary>("messaging_load_product_config_summary");
}

export async function ensureWhatsAppAdapter(daemonUrl: string): Promise<void> {
  await invoke("messaging_ensure_whatsapp_adapter", { daemonUrl });
}

export async function saveTelegramConfig(config: {
  allowedUserIds: number[];
  heartbeatNudgesEnabled: boolean;
  heartbeatChatIds: number[];
}): Promise<void> {
  await invoke("messaging_save_channel_config", {
    request: { channel: "telegram", ...config },
  });
}

export async function saveDiscordConfig(config: {
  commandPrefix: string;
  heartbeatNudgesEnabled: boolean;
  heartbeatChannelIds: number[];
}): Promise<void> {
  await invoke("messaging_save_channel_config", {
    request: { channel: "discord", ...config },
  });
}

export async function saveSlackConfig(config: {
  allowedUserIds: string[];
  heartbeatNudgesEnabled: boolean;
  heartbeatChannelIds: string[];
}): Promise<void> {
  await invoke("messaging_save_channel_config", {
    request: { channel: "slack", ...config },
  });
}

export async function saveWhatsAppConfig(config: {
  deliverBind: string;
  deliverUrl?: string | null;
  sessionDbPath?: string | null;
  allowedUserIds: string[];
  heartbeatNudgesEnabled: boolean;
  heartbeatChatJids: string[];
}): Promise<void> {
  await invoke("messaging_save_channel_config", {
    request: { channel: "whatsapp", ...config },
  });
}

export async function messagingSecretStatus(secretId: string): Promise<boolean> {
  const target = resolveSecretTarget(secretId);
  const scope = await activeSecretScope();
  if (scope === "embedded") {
    return invoke<boolean>("messaging_secret_status", { secretId });
  }
  if (target) {
    try {
      return "slot" in target
        ? await integrationSecretConfigured(target.kind, target.slot)
        : Boolean(await integrationBaseUrl(target.kind));
    } catch (error) {
      if (scope === "remote") throw error;
      // Co-located desktop onboarding may run before the daemon socket exists.
    }
  }
  return invoke<boolean>("messaging_secret_status", { secretId });
}

/** Settings must not hold its editable defaults hostage to a credential lookup. */
export async function boundedMessagingSecretStatus(secretId: string): Promise<boolean | null> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([
      messagingSecretStatus(secretId).catch(() => null),
      new Promise<null>((resolve) => { timer = setTimeout(() => resolve(null), 3000); }),
    ]);
  } finally {
    clearTimeout(timer);
  }
}

export async function messagingSaveSecret(
  secretId: string,
  value: string | null,
): Promise<void> {
  const target = resolveSecretTarget(secretId);
  const scope = await activeSecretScope();
  if (scope === "embedded") {
    await invoke("messaging_save_secret", {
      secretId,
      value: value?.trim() ? value.trim() : null,
    });
    return;
  }
  if (target) {
    try {
      if ("baseUrl" in target) {
        await patchIntegrationBaseUrl(target.kind, value);
        return;
      }
      await upsertIntegrationSecret(target.kind, target.slot, value);
      return;
    } catch (error) {
      if (scope === "remote") throw error;
      // Co-located desktop onboarding may run before the daemon socket exists.
    }
  }
  if (scope === "remote") {
    throw new Error(
      "This remote workshop setting has no daemon-owned secret mapping.",
    );
  }
  await invoke("messaging_save_secret", {
    secretId,
    value: value?.trim() ? value.trim() : null,
  });
}

export async function messagingClearSecret(secretId: string): Promise<void> {
  await messagingSaveSecret(secretId, null);
}

export async function messagingReadSecret(secretId: string): Promise<string | null> {
  const scope = await activeSecretScope();
  if (scope === "embedded") {
    return invoke<string | null>("messaging_read_secret", { secretId });
  }
  const target = resolveSecretTarget(secretId);
  if (target && "baseUrl" in target) {
    try {
      return await integrationBaseUrl(target.kind);
    } catch (error) {
      if (scope === "remote") throw error;
    }
  }
  // Secret values are never returned over daemon HTTP. Unknown remote-only
  // client aliases must not read Embedded Personal's native secret store.
  if (scope === "remote") return null;
  return invoke<string | null>("messaging_read_secret", { secretId });
}

export function parseNumberCsv(raw: string): number[] {
  return raw
    .split(",")
    .map((token) => token.trim())
    .filter(Boolean)
    .map((token) => Number(token))
    .filter((value) => Number.isFinite(value));
}

export function parseStringCsv(raw: string): string[] {
  return raw
    .split(",")
    .map((token) => token.trim())
    .filter(Boolean);
}

export function formatNumberCsv(values: number[]): string {
  return values.join(", ");
}

export function formatStringCsv(values: string[]): string {
  return values.join(", ");
}

export type { ChannelId };
