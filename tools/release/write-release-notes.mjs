import fs from "node:fs";
import path from "node:path";

const root = process.cwd();
const outputPath = process.argv[2];
if (!outputPath) {
  throw new Error("Usage: node tools/release/write-release-notes.mjs <output-path>");
}

const packageJson = JSON.parse(fs.readFileSync(path.join(root, "package.json"), "utf8"));
const version = packageJson.version;
const schemaSource = fs.readFileSync(
  path.join(root, "src-tauri", "src", "library", "schema", "v7.rs"),
  "utf8",
);
const schemaVersion = schemaSource.match(/V7_SCHEMA_VERSION:\s*i64\s*=\s*(\d+)\s*;/)?.[1];
if (!schemaVersion) {
  throw new Error("Could not read V7_SCHEMA_VERSION from src-tauri/src/library/schema/v7.rs");
}
const changelog = fs.readFileSync(path.join(root, "CHANGELOG.md"), "utf8");
const escapedVersion = version.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const sectionPattern = new RegExp(
  `^## ${escapedVersion} - [^\\r\\n]+\\r?\\n([\\s\\S]*?)(?=^## |$(?![\\s\\S]))`,
  "m",
);
const section = changelog.match(sectionPattern)?.[1]?.trim();
if (!section) {
  throw new Error(`CHANGELOG.md has no dated section for ${version}`);
}

const signature = process.env.LILITH_RELEASE_SIGNATURE?.trim();
if (!signature) {
  throw new Error("LILITH_RELEASE_SIGNATURE must describe the signing status");
}

const notes = `# Lilith Artworks ${version}

${signature}

Repository schema: v${schemaVersion}, one database per artwork under \`artworks/<id>/artwork.sqlite3\`. A repository written by 0.3 or earlier is upgraded explicitly from the start screen or the headless \`upgrade-repository\` command, never when it is opened; the upgrade is one-way with no downgrade path, and a repository above v${schemaVersion} is refused on open. Application settings migrate through their own append-only path.

${section}

Automated build evidence includes SHA-256 checksums, a CycloneDX SBOM, the Windows target license closure, and GitHub artifact attestations. Publish this draft only after the manual release checklist is complete.
`;

fs.writeFileSync(outputPath, notes, "utf8");
console.log(`Release notes generated for ${version}: ${outputPath}`);
