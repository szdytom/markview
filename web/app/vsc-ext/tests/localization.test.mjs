import assert from "node:assert/strict";
import { readFile, readdir } from "node:fs/promises";
import { test } from "node:test";
import { runInNewContext } from "node:vm";
import { build } from "esbuild";
import {
  displayLanguages,
  readExtensionJson,
  vscodeLocale,
} from "./localization-fixture.mjs";

const english = await readExtensionJson("l10n/messages.json");
const slots = (message) =>
  [...message.matchAll(/\{\d+\}/g)].map(([slot]) => slot).sort();

test("extension languages match the native reader's locale resources", async () => {
  const native = (
    await readdir(new URL("../../../../assets/locales/", import.meta.url))
  )
    .filter((name) => name.endsWith(".toml"))
    .map((name) => name.slice(0, -5));
  const nativeTags = {
    en: "en",
    "zh-cn": "zh-Hans",
    "zh-tw": "zh-Hant",
    ja: "ja",
  };
  assert.deepEqual(
    new Set(displayLanguages.map((language) => nativeTags[language])),
    new Set(native),
  );
});

for (const language of displayLanguages) {
  test(`manifest localization covers every key in ${language}`, async () => {
    const [manifest, fallback, translated] = await Promise.all(
      [
        "package.json",
        "package.nls.json",
        language === "en" ? "package.nls.json" : `package.nls.${language}.json`,
      ].map(readExtensionJson),
    );
    const keys = new Set(
      Array.from(
        JSON.stringify(manifest).matchAll(/"%([^%"]+)%"/g),
        (match) => match[1],
      ),
    );
    assert.deepEqual(new Set(Object.keys(fallback)), keys);
    assert.deepEqual(new Set(Object.keys(translated)), keys);
    for (const key of keys) {
      assert.ok(translated[key].length, key);
      assert.deepEqual(slots(translated[key]), slots(fallback[key]), key);
    }
    assert.equal(manifest.l10n, "./l10n");
  });
}

for (const language of displayLanguages.slice(1)) {
  test(`runtime translations cover every message and preserve arguments in ${language}`, async () => {
    const translated = await readExtensionJson(
      `l10n/bundle.l10n.${language}.json`,
    );
    assert.deepEqual(
      new Set(Object.keys(translated)),
      new Set(Object.values(english)),
    );
    for (const [key, source] of Object.entries(english)) {
      assert.ok(translated[source].length, key);
      assert.deepEqual(slots(translated[source]), slots(source), key);
    }
  });
}

const [host, webview] = await Promise.all(
  ["host-l10n", "l10n"].map((name) =>
    build({
      entryPoints: [`vscode/src/shared/${name}.ts`],
      bundle: true,
      platform: "node",
      format: "cjs",
      write: false,
      external: ["vscode"],
    }),
  ),
);

function evaluate(bundle, globals) {
  const module = { exports: {} };
  runInNewContext(bundle.outputFiles[0].text, {
    module,
    exports: module.exports,
    ...globals,
  });
  return module.exports;
}

for (const [language, scrollbar] of [
  ["en", "Preview scrollbar"],
  ["zh-cn", "预览滚动条"],
  ["zh-tw", "預覽捲軸"],
  ["ja", "プレビューのスクロールバー"],
  ["fr", "Preview scrollbar"],
]) {
  test(`host and webview agree on ${language}, including substitutions and progress`, () => {
    const vscode = vscodeLocale(language);
    const { text, progressText, webviewLanguage } = evaluate(host, {
      require: () => vscode,
    });
    const translate = evaluate(webview, {
      document: {
        documentElement: {
          dataset: { l10n: JSON.stringify(vscode.l10n.bundle ?? {}) },
        },
      },
    }).webviewText();
    assert.equal(text("previewScrollbar"), scrollbar);
    assert.equal(translate("previewScrollbar"), scrollbar);
    for (const key of Object.keys(english)) {
      assert.equal(
        translate(key, 'chapter {1} <&>".md', 2),
        text(key, 'chapter {1} <&>".md', 2),
        key,
      );
    }
    assert.equal(progressText({ phase: "Downloading" }), text("downloading"));
    assert.equal(progressText({ phase: "layout" }), text("exportLayout"));
    assert.equal(progressText({ phase: "render" }), text("exportRender"));
    assert.equal(
      progressText({ message: "Server message", phase: "Downloading" }),
      "Server message",
    );
    assert.equal(progressText({ phase: "future-phase" }), "future-phase");
    assert.ok(
      webviewLanguage().startsWith(
        `lang="${vscode.l10n.bundle ? language : "en"}"`,
      ),
    );
    assert.ok(!webviewLanguage().includes("<script>"));
  });
}

test("untranslated webviews fall back to English without altering format arguments", () => {
  const text = evaluate(webview, {
    document: { documentElement: { dataset: {} } },
  }).webviewText();
  assert.equal(text("previewTitle", "{0}.md"), "Preview · {0}.md");
  assert.equal(text("fontCount", 0, 0), "Font entries: 0 · Missing: 0");
});

test("extension source and manifest contain no hardcoded CJK interface text", async () => {
  const root = new URL("../vscode/src/", import.meta.url);
  const sources = (await readdir(root, { recursive: true }))
    .filter((name) => name.endsWith(".ts"))
    .map((name) => new URL(name, root));
  sources.push(new URL("../vscode/package.json", import.meta.url));
  for (const source of sources) {
    assert.doesNotMatch(
      await readFile(source, "utf8"),
      /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}]/u,
      source.pathname,
    );
  }
});
