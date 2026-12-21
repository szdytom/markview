import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const packageRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const repoRoot = resolve(packageRoot, "..");
const skillRoot = join(packageRoot, "skills/markview-theme");

function requireFile(path) {
	if (!readFileSync(path, { flag: "r" }).length) throw new Error(`Empty source file: ${path}`);
	return path;
}

function sha256(path) {
	return createHash("sha256").update(readFileSync(path)).digest("hex");
}

function copy(source, destination) {
	mkdirSync(dirname(destination), { recursive: true });
	copyFileSync(source, destination);
}

const cargoToml = requireFile(join(repoRoot, "Cargo.toml"));
const workspacePackage = readFileSync(cargoToml, "utf8").match(/\[workspace\.package\]([\s\S]*?)(?:\n\[|$)/)?.[1] ?? "";
const markviewVersion = workspacePackage.match(/^version\s*=\s*"([^"]+)"/m)?.[1];
if (!markviewVersion) throw new Error("Could not read [workspace.package] version from Cargo.toml");

const styleSource = join(repoRoot, "crates/markview-layout/styles");
const styles = readdirSync(styleSource).filter((name) => name.endsWith(".mvss.toml")).sort();
if (styles.length === 0) throw new Error(`No bundled styles found in ${styleSource}`);

const generatedFiles = new Map();
function recordContent(destination, content) {
	mkdirSync(dirname(destination), { recursive: true });
	writeFileSync(destination, content);
	generatedFiles.set(relative(skillRoot, destination).replaceAll("\\", "/"), sha256(destination));
}
function record(destination, source) {
	mkdirSync(dirname(destination), { recursive: true });
	copyFileSync(source, destination);
	generatedFiles.set(relative(skillRoot, destination).replaceAll("\\", "/"), sha256(destination));
}

const builtinDestination = join(skillRoot, "assets/builtin");
rmSync(builtinDestination, { recursive: true, force: true });
mkdirSync(builtinDestination, { recursive: true });
for (const name of styles) {
	record(join(builtinDestination, name), requireFile(join(styleSource, name)));
}

const referencesDestination = join(skillRoot, "references");
mkdirSync(referencesDestination, { recursive: true });
record(join(referencesDestination, "mvss.md"), requireFile(join(repoRoot, "docs/users/stylesheets.md")));
record(join(referencesDestination, "mvss-v4-upgrade.md"), requireFile(join(repoRoot, "docs/users/mvss-v4-upgrade.md")));

const previewDestination = join(skillRoot, "assets/preview");
rmSync(previewDestination, { recursive: true, force: true });
mkdirSync(previewDestination, { recursive: true });
const previewSource = requireFile(join(repoRoot, "examples/themes.md"));
record(join(previewDestination, "themes.md"), previewSource);
// PDF export rejects the fixture's deliberately unavailable image, so the paper
// preview is derived from the same authoritative fixture without that line.
const paperPreview = readFileSync(previewSource, "utf8")
	.split("\n")
	.filter((line) => !line.includes("theme-preview-missing.png"))
	.join("\n");
recordContent(join(previewDestination, "paper.md"), paperPreview);

copy(requireFile(join(repoRoot, "LICENSE")), join(packageRoot, "LICENSE"));

let sourceCommit = null;
try {
	sourceCommit = execFileSync("git", ["-C", repoRoot, "rev-parse", "HEAD"], { encoding: "utf8" }).trim() || null;
} catch {
	// A source archive without git metadata still builds.
}

const manifest = {
	skill: "markview-theme",
	markviewVersion,
	sourceCommit,
	sources: {
		builtinStyles: "crates/markview-layout/styles/*.mvss.toml",
		mvssReference: "docs/users/stylesheets.md",
		mvssUpgradeGuide: "docs/users/mvss-v4-upgrade.md",
		preview: "examples/themes.md",
		paperPreview: "examples/themes.md without the unavailable-image line",
	},
	files: Object.fromEntries([...generatedFiles.entries()].sort(([a], [b]) => a.localeCompare(b))),
};
writeFileSync(join(skillRoot, "assets/manifest.json"), `${JSON.stringify(manifest, null, 2)}\n`);
console.error(`Built ${styles.length} bundled styles from Markview ${markviewVersion}`);
