#!/usr/bin/env node
/**
 * Zero-Dependency Staging-, Pack- & End-to-End-Verifikations-Skript für @k-lani/k-dirsize.
 *
 * 1. Kopiert `target/release/k-dirsize` ins passende Plattform-Paket `npm/platforms/<os>-<arch>/bin/`.
 * 2. Packt Plattform-Paket + Meta-Paket via `npm pack` nach `npm/.dist/`.
 * 3. Installiert beide Tarballs offline in eine isolierte Sandbox (`--ignore-scripts`!) und führt
 *    `node_modules/.bin/k-dirsize verify` über den echten npm-CLI-Wrapper aus.
 */

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, "..", "..");
const npmRoot = path.join(repoRoot, "npm");
const distDir = path.join(npmRoot, ".dist");

const platformKey = `${process.platform}-${process.arch}`;
const exeName = process.platform === "win32" ? "k-dirsize.exe" : "k-dirsize";
const srcBin = path.join(repoRoot, "target", "release", exeName);
const platformPkgDir = path.join(npmRoot, "platforms", platformKey);
const metaPkgDir = path.join(npmRoot, "dirsize");

if (!fs.existsSync(srcBin)) {
  console.error(`Fehler: Release-Binary nicht gefunden: ${srcBin}`);
  console.error("Bitte zuerst `CARGO_BUILD_JOBS=4 cargo build --release` ausführen.");
  process.exit(1);
}
if (!fs.existsSync(platformPkgDir)) {
  console.error(`Fehler: Kein Plattform-Paketverzeichnis für ${platformKey}: ${platformPkgDir}`);
  process.exit(1);
}

// 1. Binary ins Plattform-Paket kopieren
const destBinDir = path.join(platformPkgDir, "bin");
fs.mkdirSync(destBinDir, { recursive: true });
const destBin = path.join(destBinDir, exeName);
fs.copyFileSync(srcBin, destBin);
// Optional: Desktop-GUI daneben legen – `k-dirsize -g` findet sie als Geschwister-Binary.
const guiName = process.platform === "win32" ? "k-dirsize-gui.exe" : "k-dirsize-gui";
const srcGui = path.join(repoRoot, "target", "release", guiName);
if (fs.existsSync(srcGui)) {
  fs.copyFileSync(srcGui, path.join(destBinDir, guiName));
  if (process.platform !== "win32") fs.chmodSync(path.join(destBinDir, guiName), 0o755);
}
if (process.platform !== "win32") {
  fs.chmodSync(destBin, 0o755);
  fs.chmodSync(path.join(metaPkgDir, "bin", "k-dirsize.js"), 0o755);
  fs.chmodSync(path.join(metaPkgDir, "bin", "k-dirsize-gui.js"), 0o755);
}

// 2. Tarballs mit `npm pack` bauen
fs.mkdirSync(distDir, { recursive: true });
for (const f of fs.readdirSync(distDir)) {
  if (f.endsWith(".tgz")) fs.unlinkSync(path.join(distDir, f));
}

function npmPack(cwd) {
  const out = execFileSync("npm", ["pack", "--pack-destination", distDir], {
    cwd,
    encoding: "utf8",
  }).trim();
  const filename = out.split(/\r?\n/).pop().trim();
  return path.join(distDir, filename);
}

const platTgz = npmPack(platformPkgDir);
const metaTgz = npmPack(metaPkgDir);

const platKb = (fs.statSync(platTgz).size / 1024).toFixed(1);
const metaKb = (fs.statSync(metaTgz).size / 1024).toFixed(1);
console.log(`Gepackt:`);
console.log(`  - ${path.basename(platTgz)} (${platKb} KiB)`);
console.log(`  - ${path.basename(metaTgz)} (${metaKb} KiB)`);

// 3. Echte Offline-Installation in isolierte Sandbox + End-to-End-Ausführung
if (process.argv.includes("--verify")) {
  const sandbox = fs.mkdtempSync(path.join(os.tmpdir(), "dirsize-npm-e2e-"));
  try {
    fs.writeFileSync(
      path.join(sandbox, "package.json"),
      JSON.stringify({ name: "dirsize-e2e-check", private: true }, null, 2)
    );
    console.log(`\nInstalliere beide Tarballs offline in Sandbox (${sandbox}) mit --ignore-scripts ...`);
    execFileSync(
      "npm",
      [
        "install",
        "--offline",
        "--no-audit",
        "--no-fund",
        "--ignore-scripts",
        platTgz,
        metaTgz,
      ],
      { cwd: sandbox, stdio: "inherit" }
    );

    const installedCount = fs
      .readdirSync(path.join(sandbox, "node_modules", "@k-lani"))
      .filter((n) => !n.startsWith(".")).length;
    const topLevelDirs = fs
      .readdirSync(path.join(sandbox, "node_modules"))
      .filter((n) => !n.startsWith("."));
    console.log(
      `\nnode_modules Check: Top-Level=${JSON.stringify(topLevelDirs)}, @k-lani Pakete=${installedCount} (0 externe JS-Deps!)`
    );

    const cliBin = path.join(
      sandbox,
      "node_modules",
      ".bin",
      process.platform === "win32" ? "k-dirsize.cmd" : "k-dirsize"
    );
    console.log(`\nStarte End-to-End KPI-Verifikation über npm-Shim (${cliBin} verify) ...\n`);
    execFileSync(cliBin, ["verify"], { cwd: sandbox, stdio: "inherit" });

    // GUI: npm-Shim `k-dirsize-gui` muss existieren; wenn das GUI-Binary mitgebaut wurde,
    // muss `resolveBinary("k-dirsize-gui")` auf das native GUI-Binary im Plattform-Paket zeigen.
    const guiShim = path.join(
      sandbox,
      "node_modules",
      ".bin",
      process.platform === "win32" ? "k-dirsize-gui.cmd" : "k-dirsize-gui"
    );
    if (!fs.existsSync(guiShim)) throw new Error(`GUI-Shim fehlt: ${guiShim}`);
    if (fs.existsSync(srcGui)) {
      const launcher = path.join(sandbox, "node_modules", "@k-lani", "k-dirsize", "bin", "launch.js");
      const guiResolved = execFileSync(
        process.execPath,
        ["-e", `process.stdout.write(require(${JSON.stringify(launcher)}).resolveBinary("k-dirsize-gui"))`],
        { cwd: sandbox, encoding: "utf8", env: { ...process.env, K_DIRSIZE_GUI_BIN: "" } }
      );
      if (!guiResolved.includes(path.join("node_modules", "@k-lani")) || !fs.existsSync(guiResolved)) {
        throw new Error(`GUI-Binary nicht aus dem Plattform-Paket aufgelöst: ${guiResolved}`);
      }
      console.log(`[PASS] GUI über npm installierbar: k-dirsize-gui -> ${guiResolved}`);
    } else {
      console.log(`[PASS] GUI-Shim vorhanden (k-dirsize-gui nicht im CLI-only-Build enthalten).`);
    }
    if (process.argv.includes("--keep")) console.log(`Sandbox bleibt erhalten: ${sandbox}`);
  } finally {
    if (!process.argv.includes("--keep")) fs.rmSync(sandbox, { recursive: true, force: true });
  }
}
