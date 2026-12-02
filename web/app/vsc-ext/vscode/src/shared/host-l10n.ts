import * as vscode from "vscode";
import { messages, type Message, type MessageArg } from "./l10n";
import type { Progress } from "./types";

export function text(key: Message, ...args: MessageArg[]): string {
  return vscode.l10n.t(messages[key], ...args);
}

const progressPhases = new Map<string, Message>([
  ["layout", "exportLayout"],
  ["render", "exportRender"],
  ["Queued", "downloadQueued"],
  ["Downloading", "downloading"],
  ["Extracting", "downloadExtracting"],
  ["Done", "downloadDone"],
  ["Failed", "downloadPhaseFailed"],
  ["Cancelled", "downloadCancelled"],
]);

export function progressText(event: Progress): string | undefined {
  const phase = event.phase && progressPhases.get(event.phase);
  return event.message ?? (phase ? text(phase) : event.phase);
}

export function escapeHtml(value: string): string {
  return value
    .replaceAll("&", "&amp;")
    .replaceAll('"', "&quot;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;");
}

export function webviewLanguage(): string {
  const bundle = vscode.l10n.bundle;
  const language = bundle ? escapeHtml(vscode.env.language) : "en";
  return `lang="${language}" data-l10n="${escapeHtml(JSON.stringify(bundle ?? {}))}"`;
}
