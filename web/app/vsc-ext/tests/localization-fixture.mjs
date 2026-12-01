import { readFile } from "node:fs/promises";

export async function readExtensionJson(path) {
  return JSON.parse(
    await readFile(new URL(`../vscode/${path}`, import.meta.url)),
  );
}

export const displayLanguages = ["en", "zh-cn", "zh-tw", "ja"];

const bundles = Object.fromEntries(
  await Promise.all(
    displayLanguages
      .slice(1)
      .map(async (language) => [
        language,
        await readExtensionJson(`l10n/bundle.l10n.${language}.json`),
      ]),
  ),
);

export function vscodeLocale(language = "en") {
  const bundle = bundles[language];
  return {
    env: { language },
    l10n: {
      bundle,
      t(source, ...args) {
        return (bundle?.[source] ?? source).replace(
          /\{(\d+)\}/g,
          (placeholder, index) => String(args[index] ?? placeholder),
        );
      },
    },
  };
}
