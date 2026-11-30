#!/usr/bin/env node
// ort-sys may fall back from Windows symlinks to copies when placing runtime
// DLLs beside test binaries. Ensure every fallback destination has a parent.

import fs from "node:fs";
import path from "node:path";
import process from "node:process";

if (!process.argv[2]) {
  console.error("Usage: node prepare-ort-copy-fallback.mjs <target/profile/build>");
  process.exit(2);
}

const buildDirectory = path.resolve(process.argv[2]);
for (const destination of ["examples", "deps"]) {
  fs.mkdirSync(path.join(buildDirectory, destination), { recursive: true });
}
