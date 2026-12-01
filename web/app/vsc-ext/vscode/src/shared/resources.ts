import * as vscode from "vscode";
import path from "node:path";
import { text as translate } from "./host-l10n";

export async function resourceDirectory(
  document: vscode.TextDocument,
  text: string,
): Promise<string | undefined> {
  if (!["file", "untitled"].includes(document.uri.scheme))
    throw new Error(translate("localDocumentOnly"));
  if (
    document.uri.scheme === "file" ||
    (document.isUntitled && path.isAbsolute(document.uri.fsPath))
  )
    return path.dirname(document.uri.fsPath);
  const folders =
    vscode.workspace.workspaceFolders?.filter(
      (folder) => folder.uri.scheme === "file",
    ) ?? [];
  const targets = [
    ...text.matchAll(/!?\[[^\]]*\]\(\s*<?([^\s)>]+)/g),
    ...text.matchAll(/^\s{0,3}\[[^\]]+\]:\s*<?([^\s>]+)/gm),
    ...text.matchAll(/<(?:img|a)\b[^>]*(?:src|href)\s*=\s*["']([^"']+)/gi),
  ];
  const relative = targets.some(
    (match) => !/^(?:[a-z][a-z\d+.-]*:|\/|#)/i.test(match[1]),
  );
  if (!relative) return folders[0]?.uri.fsPath ?? process.cwd();
  if (folders.length === 1) return folders[0].uri.fsPath;
  if (folders.length > 1)
    return (
      await vscode.window.showWorkspaceFolderPick({
        placeHolder: translate("pickResourceWorkspace"),
      })
    )?.uri.fsPath;
  return (
    await vscode.window.showOpenDialog({
      canSelectFiles: false,
      canSelectFolders: true,
      canSelectMany: false,
      title: translate("pickResourceDirectory"),
    })
  )?.[0].fsPath;
}
