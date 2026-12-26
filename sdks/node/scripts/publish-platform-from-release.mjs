#!/usr/bin/env node
/**
 * Refresh the npm packages from a GitHub release's CLI binaries.
 *
 * The release workflow publishes the platform packages with the Node addon it builds in CI.
 * When the Rust release is newer than the npm platform packages but the release has the CLI
 * binaries, this script republishes the existing platform packages with the release's CLI
 * binary, then packs a main package that depends on those versions. The Node addon stays at
 * the previous version; only the command's binary is refreshed.
 *
 * Usage:
 *   node scripts/publish-platform-from-release.mjs [--release 0.13.2] [--base-platform 0.13.1]
 *     [--base-main 0.13.3] [--main 0.13.4] [--publish] [--keep]
 *
 * --publish uses the ambient npm configuration, so set NPM_CONFIG_USERCONFIG to a file
 * holding the token before running. The script never reads or prints a token.
 * --keep leaves the temporary directory with the built tarballs in place.
 */
import { execFileSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const args = process.argv.slice(2);
const option = (name, fallback) => {
  const index = args.indexOf(`--${name}`);
  return index === -1 ? fallback : args[index + 1];
};
const release = option("release", "0.13.2");
const basePlatform = option("base-platform", "0.13.1");
const baseMain = option("base-main", "0.13.3");
const mainVersion = option("main", "0.13.4");
const publish = args.includes("--publish");
const keep = args.includes("--keep");

const npm = process.platform === "win32" ? "npm.cmd" : "npm";
const run = (command, commandArgs, options = {}) =>
  execFileSync(command, commandArgs, { stdio: "inherit", ...options });

const platforms = [
  {
    package: "acrylmicrovm-darwin-arm64",
    asset: "aarch64-apple-darwin",
    host: process.platform === "darwin" && process.arch === "arm64",
  },
  {
    package: "acrylmicrovm-linux-x64-gnu",
    asset: "x86_64-unknown-linux-gnu",
    host: process.platform === "linux" && process.arch === "x64",
  },
  {
    package: "acrylmicrovm-linux-arm64-gnu",
    asset: "aarch64-unknown-linux-gnu",
    host: process.platform === "linux" && process.arch === "arm64",
  },
];

if (publish && !process.env.NPM_CONFIG_USERCONFIG) {
  console.error(
    "Set NPM_CONFIG_USERCONFIG to a token file before using --publish.",
  );
  process.exit(1);
}

const work = mkdtempSync(join(tmpdir(), "acrylmicrovm-npm-"));
const output = join(work, "out");
mkdirSync(output, { recursive: true });
console.log(`work: ${work}`);

const firstTarball = (dir) => {
  const found = readdirSync(dir).find((name) => name.endsWith(".tgz"));
  if (!found) throw new Error(`no tarball in ${dir}`);
  return join(dir, found);
};

const platformTarballs = [];
for (const platform of platforms) {
  const dir = join(work, platform.package);
  mkdirSync(dir, { recursive: true });

  run(npm, [
    "pack",
    `${platform.package}@${basePlatform}`,
    "--pack-destination",
    dir,
    "--silent",
  ]);
  run("tar", ["-xzf", firstTarball(dir), "-C", dir, "--strip-components=1"]);

  run("gh", [
    "release",
    "download",
    `v${release}`,
    "-R",
    "acryldev/acrylmicrovm",
    "-p",
    `acrylmicrovm-cli-v${release}-${platform.asset}.tar.gz`,
    "-D",
    dir,
  ]);
  run("tar", [
    "-xzf",
    join(dir, `acrylmicrovm-cli-v${release}-${platform.asset}.tar.gz`),
    "-C",
    dir,
  ]);
  chmodSync(join(dir, "acrylmicrovm"), 0o755);

  const manifestPath = join(dir, "package.json");
  const manifest = JSON.parse(readFileSync(manifestPath, "utf8"));
  manifest.version = release;
  writeFileSync(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`);

  if (platform.host) {
    const version = execFileSync(join(dir, "acrylmicrovm"), ["--version"], {
      encoding: "utf8",
    }).trim();
    console.log(`host check ${platform.package}: ${version}`);
  }

  run(npm, ["pack", dir, "--pack-destination", output, "--silent"]);
  const platformTarball = join(output, `${platform.package}-${release}.tgz`);
  if (!existsSync(platformTarball))
    throw new Error(`missing ${platformTarball}`);
  platformTarballs.push(platformTarball);
  console.log(`packed ${platform.package}@${release}`);
}

const mainDir = join(work, "main");
mkdirSync(mainDir, { recursive: true });
run(npm, [
  "pack",
  `acrylmicrovm@${baseMain}`,
  "--pack-destination",
  mainDir,
  "--silent",
]);
run("tar", [
  "-xzf",
  firstTarball(mainDir),
  "-C",
  mainDir,
  "--strip-components=1",
]);

const mainManifestPath = join(mainDir, "package.json");
const mainManifest = JSON.parse(readFileSync(mainManifestPath, "utf8"));
mainManifest.version = mainVersion;
mainManifest.optionalDependencies = Object.fromEntries(
  platforms.map((platform) => [platform.package, release]),
);
// The published tarball is repacked from its own files; napi is not installed here and
// prepack would only regenerate the optional dependencies we just set.
if (mainManifest.scripts) delete mainManifest.scripts.prepack;
writeFileSync(mainManifestPath, `${JSON.stringify(mainManifest, null, 2)}\n`);
run(npm, ["pack", mainDir, "--pack-destination", output, "--silent"]);
const mainTarball = join(output, `acrylmicrovm-${mainVersion}.tgz`);
if (!existsSync(mainTarball)) throw new Error(`missing ${mainTarball}`);
console.log(`packed acrylmicrovm@${mainVersion}`);

console.log("tarballs:");
for (const tarball of [...platformTarballs, mainTarball])
  console.log(`  ${tarball}`);

if (publish) {
  for (const tarball of platformTarballs) {
    run(npm, ["publish", tarball, "--access", "public"]);
  }
  run(npm, ["publish", mainTarball, "--access", "public"]);
  console.log("published platform packages, then the main package");
}

if (!keep) {
  rmSync(work, { recursive: true, force: true });
  console.log("work dir removed");
} else {
  console.log(`kept ${work}`);
}
