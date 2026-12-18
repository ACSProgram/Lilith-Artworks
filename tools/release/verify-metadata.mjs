import fs from "node:fs";
import path from "node:path";

const root = process.cwd();
const packageJson = JSON.parse(fs.readFileSync(path.join(root, "package.json"), "utf8"));
const packageLock = JSON.parse(fs.readFileSync(path.join(root, "package-lock.json"), "utf8"));
const cargoToml = fs.readFileSync(path.join(root, "src-tauri", "Cargo.toml"), "utf8");
const cargoLock = fs.readFileSync(path.join(root, "src-tauri", "Cargo.lock"), "utf8");
const tauriConfig = JSON.parse(fs.readFileSync(path.join(root, "src-tauri", "tauri.conf.json"), "utf8"));
const npmConfig = fs.readFileSync(path.join(root, ".npmrc"), "utf8");

const cargoVersion = cargoToml.match(/^version\s*=\s*"([^"]+)"/m)?.[1];
const cargoName = cargoToml.match(/^name\s*=\s*"([^"]+)"/m)?.[1];
const appLockVersion = cargoLock
  .split("[[package]]")
  .map((block) => ({
    name: block.match(/^name\s*=\s*"([^"]+)"/m)?.[1],
    version: block.match(/^version\s*=\s*"([^"]+)"/m)?.[1],
  }))
  .find((entry) => entry.name === cargoName)?.version;
const versions = new Map([
  ["package.json", packageJson.version],
  ["package-lock.json", packageLock.version],
  ["package-lock root package", packageLock.packages?.[""]?.version],
  ["Cargo.toml", cargoVersion],
  ["Cargo.lock", appLockVersion],
  ["tauri.conf.json", tauriConfig.version],
]);
const expected = packageJson.version;
const mismatches = [...versions].filter(([, version]) => version !== expected);
if (mismatches.length > 0) {
  throw new Error(`Release version mismatch: ${mismatches.map(([file, version]) => `${file}=${version}`).join(", ")}; expected ${expected}`);
}
if (tauriConfig.identifier !== "com.lilith.artworks") {
  throw new Error(`Unexpected Tauri identifier: ${tauriConfig.identifier}`);
}

if (!/^registry=https:\/\/registry\.npmjs\.org\/$/m.test(npmConfig)) {
  throw new Error(".npmrc must use the official npm registry");
}
if (!/^replace-registry-host=always$/m.test(npmConfig)) {
  throw new Error(".npmrc must replace lockfile registry hosts during installs");
}
const nonOfficialPackages = Object.entries(packageLock.packages ?? {})
  .filter(([, metadata]) => metadata?.resolved?.startsWith("https://"))
  .filter(([, metadata]) => new URL(metadata.resolved).hostname !== "registry.npmjs.org")
  .map(([name, metadata]) => `${name || "<root>"}=${metadata.resolved}`);
if (nonOfficialPackages.length > 0) {
  throw new Error(`Package lock uses non-official registries: ${nonOfficialPackages.join(", ")}`);
}

const schema = fs.readFileSync(path.join(root, "src-tauri", "src", "library", "schema", "v7.rs"), "utf8");
// `SCHEMA_VERSION` stays at v6 for the legacy `initialize` path and the headless
// version report; the repository format a release writes is `V7_SCHEMA_VERSION`.
const schemaVersion = schema.match(/V7_SCHEMA_VERSION:\s*i64\s*=\s*(\d+)\s*;/)?.[1];
// Explicit version → repository schema registry. Cutting a version must add its
// entry in the same commit; an unregistered version is refused. 0.2.x stays on
// v4, alpha1 and alpha2 also keep v4, alpha3 landed the v4 → v5 migration, and
// alpha5 lands the v5 → v6 migration (pin-board strokes and the backup check
// metadata columns), so 0.3 now has two migrations. 0.4 moves to v7 (one
// database per artwork); every cut 0.4 version stays on v7.
const schemaByVersion = new Map([
  ["0.2.0", "4"],
  ["0.3.0-alpha.1", "4"],
  ["0.3.0-alpha.2", "4"],
  ["0.3.0-alpha.3", "5"],
  ["0.3.0-alpha.4", "5"],
  ["0.3.0-alpha.5", "6"],
  ["0.3.0-alpha.6", "6"],
  ["0.3.0-beta.1", "6"],
  ["0.3.0-beta.2", "6"],
  ["0.3.0-rc.1", "6"],
  ["0.3.0", "6"],
  ["0.4.0-alpha.1", "7"],
  ["0.4.0-alpha.2", "7"],
  ["0.4.0-alpha.3", "7"],
  ["0.4.0-alpha.4", "7"],
  ["0.4.0-beta.1", "7"],
]);
const expectedSchema = schemaByVersion.get(expected);
if (!expectedSchema) {
  throw new Error(`No repository schema registered for version ${expected}; add it to verify-metadata.mjs`);
}
if (schemaVersion !== expectedSchema) {
  throw new Error(`Release ${expected} must use repository schema v${expectedSchema} (found: ${schemaVersion ?? "unknown"})`);
}

const changelog = fs.readFileSync(path.join(root, "CHANGELOG.md"), "utf8");
const escapedVersion = expected.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
if (!new RegExp(`^## ${escapedVersion} - \\d{4}-\\d{2}-\\d{2}$`, "m").test(changelog)) {
  throw new Error(`CHANGELOG.md has no dated section for ${expected}`);
}

const tag = process.env.GITHUB_REF_TYPE === "tag" ? process.env.GITHUB_REF_NAME : "";
if (tag && tag !== `v${expected}`) {
  throw new Error(`Tag ${tag} does not match version v${expected}`);
}

console.log(`Release metadata verified: v${expected}, com.lilith.artworks, schema v${schemaVersion}`);
