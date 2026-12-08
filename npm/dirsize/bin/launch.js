"use strict";
// Gemeinsamer Starter für `k-dirsize` und `k-dirsize-gui` (natives Binary aus dem Plattform-Paket).

const { spawnSync } = require("node:child_process");
const fs = require("node:fs");
const path = require("node:path");

const PLATFORM_PACKAGES = {
  "linux:x64": { pkg: "@k-lani/k-dirsize-linux-x64", dir: "linux-x64", ext: "" },
  "linux:arm64": { pkg: "@k-lani/k-dirsize-linux-arm64", dir: "linux-arm64", ext: "" },
  "darwin:arm64": { pkg: "@k-lani/k-dirsize-darwin-arm64", dir: "darwin-arm64", ext: "" },
  "darwin:x64": { pkg: "@k-lani/k-dirsize-darwin-x64", dir: "darwin-x64", ext: "" },
  "win32:x64": { pkg: "@k-lani/k-dirsize-win32-x64", dir: "win32-x64", ext: ".exe" },
};

function resolveBinary(name) {
  const override = name === "k-dirsize" ? process.env.K_DIRSIZE_BIN : process.env.K_DIRSIZE_GUI_BIN;
  if (override && fs.existsSync(override)) {
    return override;
  }

  const key = `${process.platform}:${process.arch}`;
  const base = PLATFORM_PACKAGES[key];
  const entry = base && { ...base, bin: name + base.ext };
  if (!entry) {
    throw new Error(
      `Plattform ${key} wird noch nicht über vorkompilierte npm-Pakete unterstützt.\n` +
        `Du kannst das Rust-Binary selbst bauen (cargo build --release) und K_DIRSIZE_BIN setzen.`
    );
  }

  try {
    return require.resolve(`${entry.pkg}/bin/${entry.bin}`);
  } catch {
    // Weiter zu lokalen Workspace-Fallbacks
  }

  const staged = path.resolve(__dirname, "..", "..", "platforms", entry.dir, "bin", entry.bin);
  if (fs.existsSync(staged)) {
    return staged;
  }

  const cargoRelease = path.resolve(__dirname, "..", "..", "..", "target", "release", entry.bin);
  if (fs.existsSync(cargoRelease)) {
    return cargoRelease;
  }

  throw new Error(
    `Natives Binary für ${key} nicht gefunden (erwartetes Paket: ${entry.pkg}).\n` +
      `Hinweis: Falls npm mit --omit=optional installiert wurde, optionalDependencies zulassen.`
  );
}

function run(name) {
try {
  const binPath = resolveBinary(name);
  const result = spawnSync(binPath, process.argv.slice(2), {
    stdio: "inherit",
    windowsHide: false,
  });

  if (result.error) {
    console.error(`[${name}] Start fehlgeschlagen (${binPath}): ${result.error.message}`);
    process.exit(1);
  }

  if (result.signal) {
    process.kill(process.pid, result.signal);
  } else {
    process.exit(result.status ?? 0);
  }
} catch (err) {
  console.error(`[${name}] ${err.message}`);
  process.exit(1);
}
}

module.exports = { run, resolveBinary };
