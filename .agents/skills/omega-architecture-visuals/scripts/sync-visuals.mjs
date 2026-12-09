#!/usr/bin/env node
/** [LAYER: UI] */
import fs from "node:fs";
import path from "node:path";

const args = process.argv.slice(2);
let destDir = "";
const mappings = [];

for (let i = 0; i < args.length; i++) {
  if (args[i] === "--dest" && i + 1 < args.length) {
    destDir = args[++i];
  } else if (args[i] === "--map" && i + 1 < args.length) {
    const pair = args[++i];
    const eq = pair.indexOf("=");
    if (eq > 0) {
      mappings.push({ name: pair.slice(0, eq), src: pair.slice(eq + 1) });
    }
  }
}

if (!destDir || mappings.length === 0) {
  console.error(
    "Usage: node sync-visuals.mjs --dest <dir> --map <logical_name>=<source_path> [...]",
  );
  process.exit(1);
}

const resolvedDest = path.resolve(destDir);
fs.mkdirSync(resolvedDest, { recursive: true });

function detectExtension(filePath) {
  const fd = fs.openSync(filePath, "r");
  const header = Buffer.alloc(12);
  fs.readSync(fd, header, 0, 12, 0);
  fs.closeSync(fd);
  if (header[0] === 0x89 && header[1] === 0x50 && header[2] === 0x4e && header[3] === 0x47) {
    return ".png";
  }
  if (header[0] === 0xff && header[1] === 0xd8 && header[2] === 0xff) {
    return ".jpg";
  }
  if (header.subarray(0, 4).toString("ascii") === "RIFF" && header.subarray(8, 12).toString("ascii") === "WEBP") {
    return ".webp";
  }
  return path.extname(filePath) || ".png";
}

const synced = [];
for (const { name, src } of mappings) {
  const absSrc = path.resolve(src);
  if (!fs.existsSync(absSrc)) {
    console.error(`Source visual not found: ${absSrc}`);
    process.exit(1);
  }
  const ext = detectExtension(absSrc);
  const outName = `${name}${ext}`;
  const outPath = path.join(resolvedDest, outName);
  fs.copyFileSync(absSrc, outPath);
  const stat = fs.statSync(outPath);
  synced.push({ name: outName, bytes: stat.size });
}

console.log(JSON.stringify({ dest: resolvedDest, synced }, null, 2));
