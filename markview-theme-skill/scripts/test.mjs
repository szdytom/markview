import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { inflateSync } from "node:zlib";

const packageRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const repoRoot = resolve(packageRoot, "..");
const skillRoot = join(packageRoot, "skills/markview-theme");
const tempRoot = mkdtempSync(join(tmpdir(), "markview-theme-skill-test-"));
const tempHome = join(tempRoot, "home");
mkdirSync(tempHome, { recursive: true });

function tryRun(command, args, options = {}) {
	const { env, ...rest } = options;
	return spawnSync(command, args, {
		encoding: "utf8",
		...rest,
		env: { ...process.env, HOME: tempHome, ...env },
	});
}

function run(command, args, options = {}) {
	const result = tryRun(command, args, options);
	if (result.error) throw result.error;
	if (result.status !== 0) {
		throw new Error(`${command} ${args.join(" ")} failed (${result.status})\n${result.stdout}\n${result.stderr}`);
	}
	return result.stdout;
}

function sha256(path) {
	return createHash("sha256").update(readFileSync(path)).digest("hex");
}

function decodePng(buffer) {
	const signature = "89504e470d0a1a0a";
	assert.equal(buffer.subarray(0, 8).toString("hex"), signature, "not a PNG");
	let offset = 8;
	let width = 0;
	let height = 0;
	let colorType = 0;
	let bitDepth = 0;
	const idat = [];
	while (offset < buffer.length) {
		const length = buffer.readUInt32BE(offset);
		const type = buffer.subarray(offset + 4, offset + 8).toString("ascii");
		const data = buffer.subarray(offset + 8, offset + 8 + length);
		if (type === "IHDR") {
			width = data.readUInt32BE(0);
			height = data.readUInt32BE(4);
			bitDepth = data[8];
			colorType = data[9];
			assert.equal(data[12], 0, "interlaced PNG is unsupported in test helper");
		} else if (type === "IDAT") {
			idat.push(data);
		} else if (type === "IEND") {
			break;
		}
		offset += 12 + length;
	}
	assert.equal(bitDepth, 8, "only 8-bit PNG is supported in test helper");
	const channels = colorType === 6 ? 4 : colorType === 2 ? 3 : 0;
	assert.ok(channels > 0, `unsupported PNG color type ${colorType}`);
	const raw = inflateSync(Buffer.concat(idat));
	const stride = width * channels;
	const out = Buffer.alloc(width * height * 4);
	let previous = Buffer.alloc(stride);
	let cursor = 0;
	for (let y = 0; y < height; y++) {
		const filter = raw[cursor++];
		const row = Buffer.from(raw.subarray(cursor, cursor + stride));
		cursor += stride;
		for (let i = 0; i < stride; i++) {
			const left = i >= channels ? row[i - channels] : 0;
			const up = previous[i];
			const upLeft = i >= channels ? previous[i - channels] : 0;
			if (filter === 1) row[i] = (row[i] + left) & 0xff;
			else if (filter === 2) row[i] = (row[i] + up) & 0xff;
			else if (filter === 3) row[i] = (row[i] + ((left + up) >> 1)) & 0xff;
			else if (filter === 4) {
				const p = left + up - upLeft;
				const pa = Math.abs(p - left);
				const pb = Math.abs(p - up);
				const pc = Math.abs(p - upLeft);
				const predictor = pa <= pb && pa <= pc ? left : pb <= pc ? up : upLeft;
				row[i] = (row[i] + predictor) & 0xff;
			} else assert.equal(filter, 0, `unsupported PNG filter ${filter}`);
		}
		for (let x = 0; x < width; x++) {
			const source = x * channels;
			const target = (y * width + x) * 4;
			out[target] = row[source];
			out[target + 1] = row[source + 1];
			out[target + 2] = row[source + 2];
			out[target + 3] = channels === 4 ? row[source + 3] : 255;
		}
		previous = row;
	}
	return { width, height, pixels: out };
}

function countExactColor(image, [r, g, b, a = 255]) {
	let count = 0;
	for (let i = 0; i < image.pixels.length; i += 4) {
		if (image.pixels[i] === r && image.pixels[i + 1] === g && image.pixels[i + 2] === b && image.pixels[i + 3] === a) count++;
	}
	return count;
}

let quickValidate = process.env.QUICK_VALIDATE;
if (!quickValidate) {
	const candidate = join(homedir(), ".agents/skills/skill-creator/scripts/quick_validate.py");
	if (existsSync(candidate)) quickValidate = candidate;
}

try {
	run(process.execPath, ["scripts/build.mjs"], { cwd: packageRoot });

	// Generated skill resources must be byte-for-byte snapshots of the repository sources.
	const manifest = JSON.parse(readFileSync(join(skillRoot, "assets/manifest.json"), "utf8"));
	const cargo = readFileSync(join(repoRoot, "Cargo.toml"), "utf8");
	const workspacePackage = cargo.match(/\[workspace\.package\]([\s\S]*?)(?:\n\[|$)/)?.[1] ?? "";
	assert.equal(manifest.markviewVersion, workspacePackage.match(/^version\s*=\s*"([^"]+)"/m)?.[1]);
	const styleNames = readdirSync(join(repoRoot, "crates/markview-layout/styles")).filter((name) => name.endsWith(".mvss.toml")).sort();
	assert.deepEqual(
		readdirSync(join(skillRoot, "assets/builtin")).sort(),
		styleNames,
		"bundled built-in style list differs from authoritative sources",
	);
	for (const name of styleNames) {
		assert.equal(
			sha256(join(skillRoot, "assets/builtin", name)),
			sha256(join(repoRoot, "crates/markview-layout/styles", name)),
			`bundled ${name} differs from authoritative source`,
		);
	}
	const snapshots = [
		["references/mvss.md", "docs/users/stylesheets.md"],
		["references/mvss-v4-upgrade.md", "docs/users/mvss-v4-upgrade.md"],
		["assets/preview/themes.md", "examples/themes.md"],
	];
	for (const [bundled, authoritative] of snapshots) {
		assert.equal(
			sha256(join(skillRoot, bundled)),
			sha256(join(repoRoot, authoritative)),
			`bundled ${bundled} differs from ${authoritative}`,
		);
	}
	const expectedPaperPreview = readFileSync(join(repoRoot, "examples/themes.md"), "utf8")
		.split("\n")
		.filter((line) => !line.includes("theme-preview-missing.png"))
		.join("\n");
	assert.equal(readFileSync(join(skillRoot, "assets/preview/paper.md"), "utf8"), expectedPaperPreview);
	for (const [relativePath, digest] of Object.entries(manifest.files)) {
		assert.equal(sha256(join(skillRoot, relativePath)), digest, `manifest hash mismatch for ${relativePath}`);
	}
	assert.ok(manifest.files["assets/builtin/celadon.mvss.toml"]);
	assert.ok(manifest.files["assets/builtin/print.mvss.toml"]);
	assert.ok(manifest.files["assets/preview/themes.md"]);
	assert.ok(manifest.files["assets/preview/paper.md"]);
	assert.ok(manifest.files["references/mvss.md"]);

	const skillText = readFileSync(join(skillRoot, "SKILL.md"), "utf8");
	const frontmatter = skillText.match(/^---\n([\s\S]*?)\n---\n/)?.[1];
	assert.ok(frontmatter, "SKILL.md frontmatter missing");
	assert.match(frontmatter, /^name: markview-theme$/m);
	assert.match(frontmatter, /^description: .+$/m);
	for (const resource of ["assets/builtin/", "assets/preview/themes.md", "assets/preview/paper.md", "references/mvss.md", "references/mvss-v4-upgrade.md"]) {
		assert.ok(skillText.includes(resource), `SKILL.md does not route to ${resource}`);
	}
	if (quickValidate) {
		const validation = spawnSync("python3", [quickValidate, skillRoot], { encoding: "utf8" });
		assert.equal(validation.status, 0, `quick_validate.py failed:\n${validation.stdout}\n${validation.stderr}`);
	} else {
		console.log("SKIP quick_validate.py (not found; set QUICK_VALIDATE to override)");
	}

	// npm pack and extract outside the repository.
	const packDir = join(tempRoot, "pack");
	mkdirSync(packDir, { recursive: true });
	const packRaw = run("npm", ["pack", "--json", "--pack-destination", packDir], { cwd: packageRoot });
	const packOutput = JSON.parse(packRaw.slice(packRaw.indexOf("[")));
	const tarball = join(packDir, packOutput[0].filename);
	assert.ok(existsSync(tarball), "npm pack did not create a tarball");
	const entries = run("tar", ["-tzf", tarball]).trim().split("\n").sort();
	assert.ok(entries.includes("package/skills/markview-theme/SKILL.md"));
	assert.ok(entries.includes("package/skills/markview-theme/references/mvss.md"));
	assert.ok(entries.includes("package/skills/markview-theme/assets/preview/themes.md"));
	assert.ok(entries.includes("package/skills/markview-theme/assets/builtin/celadon.mvss.toml"));
	assert.ok(entries.includes("package/skills/markview-theme/assets/manifest.json"));
	assert.ok(!entries.some((entry) => entry.startsWith("package/scripts/") || entry.startsWith("package/tests/")));
	const extractDir = join(tempRoot, "extract");
	mkdirSync(extractDir, { recursive: true });
	run("tar", ["-xzf", tarball, "-C", extractDir]);
	const extractedRoot = join(extractDir, "package");
	const extractedSkill = join(extractedRoot, "skills/markview-theme");
	assert.equal(sha256(join(extractedRoot, "LICENSE")), sha256(join(repoRoot, "LICENSE")));
	for (const [file, digest] of Object.entries(manifest.files)) {
		assert.equal(sha256(join(extractedSkill, file)), digest, file);
	}
	assert.equal(sha256(join(extractedSkill, "SKILL.md")), sha256(join(skillRoot, "SKILL.md")));
	if (quickValidate) {
		const validation = spawnSync("python3", [quickValidate, extractedSkill], { encoding: "utf8" });
		assert.equal(validation.status, 0, `quick_validate.py on extracted package failed:\n${validation.stdout}\n${validation.stderr}`);
	}

	// A real npm install of the tarball has the complete skill and no runtime dependencies.
	const installPrefix = join(tempRoot, "npm-install");
	run("npm", ["install", "--ignore-scripts", "--no-audit", "--no-fund", "--prefix", installPrefix, tarball]);
	const installedSkill = join(installPrefix, "node_modules/@markview/theme-skill/skills/markview-theme");
	assert.ok(existsSync(join(installedSkill, "SKILL.md")));
	assert.ok(existsSync(join(installedSkill, "assets/builtin/celadon.mvss.toml")));
	assert.deepEqual(JSON.parse(readFileSync(join(installedSkill, "assets/manifest.json"), "utf8")).files, manifest.files);

	// Optional Pi package discovery check, isolated from the real user configuration.
	const pi = tryRun("pi", ["--version"]);
	if (pi.status === 0) {
		const piAgentDir = join(tempRoot, "pi-agent");
		mkdirSync(piAgentDir, { recursive: true });
		const piEnv = { PI_CODING_AGENT_DIR: piAgentDir, PI_OFFLINE: "1", HOME: tempHome };
		run("pi", ["install", extractedRoot], { env: piEnv });
		const settings = JSON.parse(readFileSync(join(piAgentDir, "settings.json"), "utf8"));
		assert.ok(settings.packages?.some((entry) => {
			const source = typeof entry === "string" ? entry : entry.source;
			return resolve(piAgentDir, source) === extractedRoot;
		}));
		const listed = run("pi", ["list"], { env: piEnv });
		assert.ok(listed.includes(extractedRoot));
	} else {
		console.log("SKIP Pi package discovery check (pi not found)");
	}

	// Check both previews from the extracted package.
	const markviewBin = process.env.MARKVIEW_BIN ?? "markview";
	const markviewVersion = tryRun(markviewBin, ["--version"]);
	if (!process.env.MARKVIEW_BIN && markviewVersion.error?.code === "ENOENT") {
		console.log(`SKIP Markview CLI checks (${markviewBin} unavailable)`);
	} else {
		assert.equal(markviewVersion.status, 0, markviewVersion.stderr || String(markviewVersion.error));
		const cliEnv = {
			XDG_CONFIG_HOME: join(tempRoot, "config"),
			XDG_CACHE_HOME: join(tempRoot, "cache"),
			HOME: tempHome,
		};
		mkdirSync(cliEnv.XDG_CONFIG_HOME, { recursive: true });
		mkdirSync(cliEnv.XDG_CACHE_HOME, { recursive: true });
		const fonts = ["--ignore-system-fonts", "--fonts", join(repoRoot, "crates/markview-layout/tests/fonts")];
		const preview = join(extractedSkill, "assets/preview/themes.md");
		const paperPreview = join(extractedSkill, "assets/preview/paper.md");
		const overlay = join(packageRoot, "tests/fixtures/celadon-link-overlay.mvss.toml");
		const paper = join(packageRoot, "tests/fixtures/warm-paper.mvss.toml");
		run(markviewBin, ["ss", "validate", overlay], { env: cliEnv });
		run(markviewBin, ["ss", "validate", paper], { env: cliEnv });

		// Overlay scenario: install into isolated config, then render Celadon and overlay+Celadon.
		run(markviewBin, ["ss", "install", overlay], { env: cliEnv });
		const basePng = join(tempRoot, "celadon.png");
		const overlayPng = join(tempRoot, "celadon-links.png");
		run(markviewBin, ["render", preview, "--style", "celadon", "--output", basePng, "--width", "900", "--height", "1200", "--offline", ...fonts], { env: cliEnv });
		run(markviewBin, ["render", preview, "--style", "celadon-link-overlay", "--style", "celadon", "--output", overlayPng, "--width", "900", "--height", "1200", "--offline", ...fonts], { env: cliEnv });
		const baseImage = decodePng(readFileSync(basePng));
		const overlayImage = decodePng(readFileSync(overlayPng));
		assert.equal(baseImage.width, overlayImage.width);
		assert.equal(baseImage.height, overlayImage.height);
		let changed = 0;
		for (let i = 0; i < baseImage.pixels.length; i += 4) {
			if (
				baseImage.pixels[i] !== overlayImage.pixels[i] ||
				baseImage.pixels[i + 1] !== overlayImage.pixels[i + 1] ||
				baseImage.pixels[i + 2] !== overlayImage.pixels[i + 2] ||
				baseImage.pixels[i + 3] !== overlayImage.pixels[i + 3]
			) changed++;
		}
		const total = baseImage.width * baseImage.height;
		assert.ok(changed > 0, "overlay render is identical to Celadon");
		assert.ok(changed / total < 0.05, `overlay changed too much of the page (${(changed / total * 100).toFixed(2)}%)`);
		assert.ok(countExactColor(overlayImage, [0x8a, 0x3f, 0x52]) > 0, "new link color was not rendered");
		assert.ok(countExactColor(overlayImage, [0xf1, 0xf6, 0xf0]) > 0, "Celadon body background was not preserved");
		assert.ok(countExactColor(baseImage, [0x27, 0x6a, 0x50]) > 0, "Celadon base accent color missing from base render");

		// Paper scenario: export a multi-page PDF and verify furniture/page count.
		const pdf = join(tempRoot, "warm-paper.pdf");
		run(markviewBin, ["pdf", paperPreview, "--style-file", paper, "--output", pdf, "--offline", ...fonts], { env: cliEnv });
		const pdfBytes = readFileSync(pdf);
		assert.equal(pdfBytes.subarray(0, 4).toString("ascii"), "%PDF");
		assert.ok(pdfBytes.length > 1000);
		if (tryRun("pdfinfo", [pdf]).status === 0) {
			const info = run("pdfinfo", [pdf]);
			const pages = Number(info.match(/^Pages:\s+(\d+)/m)?.[1]);
			assert.ok(pages >= 2, `expected a multi-page paper export, got ${pages} page(s)`);
		}
		if (tryRun("pdftotext", ["-v"]).status === 0) {
			const text = run("pdftotext", [pdf, "-"]);
			assert.ok(text.includes("A reader's field notes"), "running title missing from PDF text");
			assert.match(text, /\b1\s*\/\s*\d+/, "page number furniture missing from PDF text");
		}
		if (tryRun("pdftoppm", ["-v"]).status === 0) {
			const pagePrefix = join(tempRoot, "paper-page");
			run("pdftoppm", ["-f", "1", "-l", "1", "-png", "-r", "72", pdf, pagePrefix]);
			const rendered = readdirSync(tempRoot).filter((name) => name.startsWith("paper-page") && name.endsWith(".png"));
			assert.ok(rendered.length > 0, "pdftoppm did not rasterize the paper PDF");
			const pageImage = decodePng(readFileSync(join(tempRoot, rendered[0])));
			assert.ok(pageImage.width > 0 && pageImage.height > 0);
			assert.ok(countExactColor(pageImage, [0xfb, 0xf7, 0xef]) > 0, "paper background color was not rendered");
		}
	}

	console.log(`PASS markview-theme-skill tests (${relative(repoRoot, tempRoot)} temp workspace)`);
} finally {
	if (!process.env.KEEP_TEST_TEMP) rmSync(tempRoot, { recursive: true, force: true });
	else console.log(`Kept temp workspace: ${tempRoot}`);
}
