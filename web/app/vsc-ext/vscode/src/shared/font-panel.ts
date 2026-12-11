import * as vscode from "vscode";
import { randomBytes } from "node:crypto";
import { escapeHtml, progressText, text, webviewLanguage } from "./host-l10n";
import type { Message } from "./l10n";
import type { Services } from "./service";
import type { Family, FontStatus, Template } from "./types";

export interface FontPanelState {
  destination: string;
  template: Template;
  rows: FontStatus[];
  busy: boolean;
}

export class FontPanel implements vscode.Disposable {
  readonly panel: vscode.WebviewPanel;
  disposed = false;
  private destination = "ui";
  private template: Template = { id: "default", name: text("readingFonts") };
  private rows: FontStatus[] = [];
  private document?: vscode.Uri;
  private selected?: Template;
  private generation = 0;
  private download?: AbortController;
  private subscriptions: vscode.Disposable[] = [];

  constructor(private services: Services) {
    const media = vscode.Uri.joinPath(services.context.extensionUri, "media");
    this.panel = vscode.window.createWebviewPanel(
      "markview.fonts",
      text("fontManagerTitle"),
      vscode.ViewColumn.Active,
      {
        enableScripts: true,
        retainContextWhenHidden: true,
        localResourceRoots: [media],
      },
    );
    const nonce = randomBytes(16).toString("hex");
    const uri = (file: string) =>
      this.panel.webview.asWebviewUri(vscode.Uri.joinPath(media, file));
    const label = (key: Message) => escapeHtml(text(key));
    this.panel.webview.html = `<!doctype html><html ${webviewLanguage()}><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src ${this.panel.webview.cspSource}; style-src ${this.panel.webview.cspSource}; script-src 'nonce-${nonce}';"><link rel="stylesheet" href="${uri("fonts.css")}"></head><body>
<header><img src="${uri("brand.svg")}" alt="" width="32" height="32"><div><h1>${label("fontManager")}</h1><p>${label("fontManagerDescription")}</p></div></header>
<nav aria-label="${label("fontPurpose")}"><button data-action="ui" aria-pressed="true">${label("readingFonts")}</button><button data-action="pdf" aria-pressed="false">${label("exportTemplateFonts")}</button></nav>
<section class="tools"><h2 id="template">${label("readingFonts")}</h2><button data-action="template" hidden>${label("chooseTemplate")}</button><button data-action="download-all">${label("downloadAllMissing")}</button><button data-action="refresh">${label("refresh")}</button><button data-action="directory">${label("addFontDirectory")}</button></section>
<div class="notice"><p id="status" role="status">${label("checkingFonts")}</p><progress id="progress" hidden></progress><button data-action="cancel" hidden>${label("cancelDownload")}</button></div>
<main id="fonts" aria-label="${label("fontList")}"></main><script nonce="${nonce}" src="${uri("fonts.js")}"></script></body></html>`;
    this.subscriptions.push(
      this.panel.webview.onDidReceiveMessage((message) => {
        void this.handle(message).catch((error) =>
          this.notify(text("fontActionFailed", String(error)), false),
        );
      }),
      services.changed.event(() => {
        void this.refresh().catch((error) => this.notify(String(error), false));
      }),
      vscode.workspace.onDidChangeConfiguration((event) => {
        if (event.affectsConfiguration("markview"))
          void this.refresh().catch((error) =>
            this.notify(String(error), false),
          );
      }),
      this.panel.onDidDispose(() => {
        this.disposed = true;
        this.generation++;
        this.download?.abort();
        this.subscriptions.forEach((subscription) => subscription.dispose());
      }),
    );
  }
  async show(
    template?: Template,
    destination = "pdf",
    document = this.document,
  ) {
    this.panel.reveal();
    if (this.download) return;
    this.destination = destination;
    this.document = document;
    this.selected = template;
    await this.refresh();
  }
  private notify(message: string, busy: boolean, fraction?: number) {
    if (!this.disposed)
      void this.panel.webview.postMessage({
        type: "progress",
        message,
        busy,
        fraction,
      });
  }
  private async refresh() {
    if (this.disposed) return;
    const generation = ++this.generation;
    const template =
      this.selected ??
      (await this.services.template(this.destination, this.document));
    if (this.disposed || generation !== this.generation) return;
    this.template = template;
    const catalog = await this.services.catalog(
      this.template,
      this.destination,
    );
    await this.services.fonts.refresh(this.services.directories());
    if (this.disposed || generation !== this.generation) return;
    this.rows = this.services.fonts.statuses(catalog);
    await this.panel.webview.postMessage({
      type: "state",
      destination: this.destination,
      template: this.template,
      rows: this.rows,
      busy: !!this.download,
    });
  }
  private async handle(message: {
    action?: string;
    id?: string;
    family?: string;
    families?: Record<string, string>;
  }) {
    if (message.action === "cancel") {
      this.download?.abort();
      return;
    }
    if (this.download || this.disposed) return;
    switch (message.action) {
      case "ready":
      case "refresh":
        await this.refresh();
        break;
      case "ui":
      case "pdf":
        await this.show(undefined, message.action);
        break;
      case "template": {
        const template = await this.services.pickTemplate();
        if (template) await this.show(template, "pdf");
        break;
      }
      case "directory": {
        const folders = await vscode.window.showOpenDialog({
          canSelectFolders: true,
          canSelectFiles: false,
          canSelectMany: false,
          title: text("chooseFontDirectory"),
        });
        if (!folders?.[0]) return;
        const directories = [
          ...new Set([...this.services.directories(), folders[0].fsPath]),
        ];
        await vscode.workspace
          .getConfiguration("markview")
          .update(
            "fontDirectories",
            directories,
            vscode.ConfigurationTarget.Global,
          );
        break;
      }
      case "download-all": {
        const missing = this.rows.filter((row) => !row.match);
        const selected = missing.map(
          (row) =>
            row.families.find(
              (family) =>
                family.sources > 0 &&
                family.id === message.families?.[row.definition.id],
            ) ?? row.families.find((family) => family.sources > 0),
        );
        const families = [
          ...new Map(
            selected
              .filter((family): family is Family => !!family)
              .map((family) => [family.id, family]),
          ).values(),
        ];
        await this.downloadFamilies(
          families,
          selected.filter((family) => !family).length,
        );
        break;
      }
      case "download": {
        const row = this.rows.find(
          (row) => row.definition.id === message.id && !row.match,
        );
        const family = row?.families.find(
          (family) => family.id === message.family && family.sources > 0,
        );
        if (!family) return;
        await this.downloadFamilies([family]);
        break;
      }
    }
  }
  private async downloadFamilies(families: Family[], unavailable = 0) {
    if (!families.length) {
      this.notify(
        unavailable
          ? text("unavailableFontsAddDirectory", unavailable)
          : text("nothingToDownload"),
        false,
      );
      return;
    }
    const controller = (this.download = new AbortController());
    const failed: string[] = [];
    let completed = 0;
    this.notify(text("preparingDownload", families.length), true, 0);
    try {
      await this.services.withTemplate(this.template, async (template) => {
        for (const [index, family] of families.entries()) {
          if (controller.signal.aborted) break;
          const label = `${index + 1}/${families.length} ${family.lookfor[0]}`;
          try {
            await this.services.downloadFamily(
              template,
              this.destination,
              family.id,
              controller.signal,
              (event) =>
                this.notify(
                  text(
                    "fontDetail",
                    label,
                    progressText(event) ?? text("downloading"),
                  ),
                  true,
                  (index + (event.fraction ?? 0)) / families.length,
                ),
            );
            completed++;
          } catch (error) {
            if (controller.signal.aborted) break;
            failed.push(`${family.lookfor[0]}: ${String(error)}`);
          }
        }
      });
    } finally {
      this.download = undefined;
      await this.refresh();
    }
    const summary = [
      controller.signal.aborted
        ? text("downloadCancelled")
        : text("downloadComplete", completed),
    ];
    const separator = text("downloadSummarySeparator");
    if (failed.length)
      summary.push(text("downloadFailed", failed.join(separator)));
    if (unavailable) summary.push(text("unavailableFonts", unavailable));
    this.notify(summary.join(separator), false);
  }
  dispose() {
    this.panel.dispose();
  }
}
