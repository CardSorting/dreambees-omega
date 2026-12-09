#!/usr/bin/env node
/** [LAYER: UI] */
import fs from "node:fs";
import path from "node:path";

const args = process.argv.slice(2);
const jsonOutput = args.includes("--json");
const rootArg = args.find((arg) => !arg.startsWith("-")) ?? ".";
const root = path.resolve(rootArg);
const errors = [];

const requiredFiles = [
  "README.md",
  "AGENTS.md",
  "SOUL.md",
  "VALIDATION_REPORT.md",
  "CONTRIBUTING.md",
  "CODE_OF_CONDUCT.md",
  "SECURITY.md",
  "SUPPORT.md",
  "CHANGELOG.md",
  "ROADMAP.md",
  "LICENSE",
  "NOTICE",
  "PATENTS.md",
  "CITATION.cff",
  ".zenodo.json",
  "docs/README.md",
  "docs/DOCS_GUIDE.md",
  "docs/CODE_TO_DOC_MAP.md",
  "docs/CODEBASE_STANDARDS.md",
  "docs/MAINTAINER.md",
  "docs/GETTING_STARTED.md",
  "docs/GLOSSARY.md",
  "docs/OPERATIONS.md",
  "docs/SECURITY_BEST_PRACTICES.md",
  "docs/RELEASING.md",
  "docs/CI_INTEGRATION.md",
  "docs/CONSTITUTION.md",
  "docs/PROJECT_MAP.md",
  "docs/adr/README.md",
  "docs/adr/0000-adr-template.md",
  "docs/playbooks/README.md",
  "docs/wiki/README.md",
  "docs/knowledgebase/README.md",
  "docs/post-mortems/README.md",
  "docs/post-mortems/0000-postmortem-template.md",
  ...Array.from({ length: 6 }, (_, i) => `spec/${String(i).padStart(2, "0")}-${[
    "CANONICAL-MODEL",
    "SYNTAX-AND-HEADERS",
    "DEPENDENCY-AND-COMPOSITION-RULES",
    "METRICS-AND-FORENSICS",
    "ENFORCEMENT-AND-LENIENCY",
    "PORTABLE-SUBSTRATE-TRINITY",
  ][i]}.md`),
  ...[
    "01-TRIAD-AUDIT-PLANNING.md",
    "02-TACTICAL-REFACTORING-SOPS.md",
    "03-ADOPTING-IN-EXISTING-PROJECTS.md",
    "04-EXECUTION-ERGONOMICS-JOYRIDE.md",
    "05-PORTABLE-SPIDER-AND-BROCCOLIDB.md",
  ].map((name) => `workflows/${name}`),
];

function walk(dir, files = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (entry.isDirectory() && [".git", "target", "vendor", "node_modules", ".joy-state", "HEAV3NS-MICRO", "HEAV3NS-PRESS"].includes(entry.name)) continue;
    const absolute = path.join(dir, entry.name);
    if (entry.isDirectory()) walk(absolute, files);
    else if (entry.isFile() && entry.name.toLowerCase().endsWith(".md")) files.push(absolute);
  }
  return files;
}

function walkTaggedConfigFiles(dir, files = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (entry.isDirectory() && [".git", "target", "vendor", "node_modules", ".joy-state", ".dietcode", "HEAV3NS-MICRO", "HEAV3NS-PRESS"].includes(entry.name)) continue;
    const absolute = path.join(dir, entry.name);
    if (entry.isDirectory()) walkTaggedConfigFiles(absolute, files);
    else if (entry.isFile() && /\.(?:sh|ya?ml|toml)$/i.test(entry.name)) files.push(absolute);
  }
  return files;
}

function relative(absolute) {
  return path.relative(root, absolute).split(path.sep).join("/");
}

function expectedLayer(rel) {
  if (rel.startsWith("spec/")) return "DOMAIN";
  if (rel.startsWith("workflows/")) return "CORE";
  return "UI";
}

function expectedConfigLayer(rel) {
  if (rel === "Cargo.toml" || rel === ".cargo/config.toml" || rel.startsWith(".github/workflows/") || rel.startsWith("docker/") || rel.startsWith("cloudflare/")) return "INFRASTRUCTURE";
  if (rel.startsWith(".github/") || rel.startsWith("bin/") || rel.startsWith("frontend/")) return "UI";
  return undefined;
}

function stripCodeMarkdown(markdown) {
  return markdown
    .replace(/(^|\n)(`{3,}|~{3,})[^\n]*\n[\s\S]*?\n\2[ \t]*(?=\n|$)/g, "\n")
    .replace(/`[^`\n]+`/g, "");
}

function headings(markdown) {
  return [...stripCodeMarkdown(markdown).matchAll(/^#{2,3}\s+(.+?)\s*#*\s*$/gm)].map((match) =>
    match[1].replace(/^\d+(?:\.\d+)*[.)]?\s+/, "").trim().toLowerCase(),
  );
}

function requireHeadings(rel, markdown, required) {
  const found = headings(markdown);
  for (const heading of required) {
    if (!found.includes(heading.toLowerCase())) errors.push(`${rel} is missing required section: ## ${heading}`);
  }
}

function parseLinkTarget(raw) {
  const trimmed = raw.trim();
  const wrapped = trimmed.match(/^<([^>]+)>/);
  return (wrapped ? wrapped[1] : trimmed.split(/\s+/, 1)[0]).replace(/\\([()])/g, "$1");
}

function checkLinks(file, markdown) {
  const rel = relative(file);
  const pattern = /!?\[[^\]]*\]\(([^)\n]+)\)/g;
  for (const match of stripCodeMarkdown(markdown).matchAll(pattern)) {
    const target = parseLinkTarget(match[1]);
    if (!target || target.startsWith("#") || /^(https?:|mailto:|tel:|data:)/i.test(target)) continue;
    if (/^file:/i.test(target) || path.isAbsolute(target)) {
      errors.push(`${rel} has a machine-specific or absolute link: ${target}`);
      continue;
    }
    const pathname = target.split(/[?#]/, 1)[0];
    if (!pathname) continue;
    let decoded;
    try {
      decoded = decodeURIComponent(pathname);
    } catch {
      errors.push(`${rel} has an invalid escaped link: ${target}`);
      continue;
    }
    const resolved = path.resolve(path.dirname(file), decoded);
    if (!fs.existsSync(resolved)) errors.push(`${rel} links to missing path: ${target}`);
  }
}

let taxonomyIndexesChecked = 0;
function checkIndexedDirectory(directory, indexName, excluded = new Set()) {
  const indexPath = path.join(root, directory, indexName);
  if (!fs.existsSync(indexPath)) return;
  taxonomyIndexesChecked += 1;
  const index = fs.readFileSync(indexPath, "utf8");
  for (const name of fs.readdirSync(path.join(root, directory)).filter((entry) => entry.endsWith(".md"))) {
    if (name === indexName || excluded.has(name)) continue;
    if (!index.includes(name)) errors.push(`${directory}/${indexName} does not index ${name}`);
  }
}

for (const rel of requiredFiles) {
  if (!fs.existsSync(path.join(root, rel))) errors.push(`required document is missing: ${rel}`);
}

const markdownFiles = walk(root).sort();
for (const file of markdownFiles) {
  const rel = relative(file);
  const markdown = fs.readFileSync(file, "utf8");
  const layer = expectedLayer(rel);
  const withoutFrontmatter = markdown
    .slice(0, 10_000)
    .replace(/^---\r?\n[\s\S]*?\r?\n---\r?\n/, "");
  const header = withoutFrontmatter.match(
    /^\s*<!--\s*\[LAYER:\s*(DOMAIN|CORE|INFRASTRUCTURE|PLUMBING|UI)\s*\]\s*-->/,
  );
  if (!header) errors.push(`${rel} must start with <!-- [LAYER: ${layer}] -->`);
  else if (header[1] !== layer) errors.push(`${rel} is tagged ${header[1]}, expected ${layer}`);
  checkLinks(file, markdown);
}

const taggedConfigFiles = walkTaggedConfigFiles(root).sort();
for (const file of taggedConfigFiles) {
  const rel = relative(file);
  const expected = expectedConfigLayer(rel);
  if (!expected) {
    errors.push(`${rel} has no configured layer mapping`);
    continue;
  }
  const source = fs.readFileSync(file, "utf8").slice(0, 10_000);
  const header = source.match(/^(?:#![^\n]*\n)?#\s*\[LAYER:\s*(DOMAIN|CORE|INFRASTRUCTURE|PLUMBING|UI)\s*\]/);
  if (!header) errors.push(`${rel} must start with # [LAYER: ${expected}]${rel.endsWith(".sh") ? " after its shebang" : ""}`);
  else if (header[1] !== expected) errors.push(`${rel} is tagged ${header[1]}, expected ${expected}`);
}

const adrDir = path.join(root, "docs/adr");
if (fs.existsSync(adrDir)) {
  for (const file of fs.readdirSync(adrDir).filter((name) => /^ADR-\d+.*\.md$/i.test(name))) {
    const rel = `docs/adr/${file}`;
    const body = fs.readFileSync(path.join(root, rel), "utf8");
    requireHeadings(rel, body, ["Status", "Context", "Decision", "Consequences", "Verification"]);
  }
}

const playbooksDir = path.join(root, "docs/playbooks");
if (fs.existsSync(playbooksDir)) {
  for (const file of fs.readdirSync(playbooksDir).filter((name) => /^PB-\d+.*\.md$/i.test(name))) {
    const rel = `docs/playbooks/${file}`;
    const body = fs.readFileSync(path.join(root, rel), "utf8");
    requireHeadings(rel, body, ["Triage at a glance", "Remediation steps", "Verification"]);
  }
}

const postMortemsDir = path.join(root, "docs/post-mortems");
if (fs.existsSync(postMortemsDir)) {
  for (const file of fs.readdirSync(postMortemsDir).filter((name) => /^PM-\d+.*\.md$/i.test(name))) {
    const rel = `docs/post-mortems/${file}`;
    const body = fs.readFileSync(path.join(root, rel), "utf8");
    requireHeadings(rel, body, ["Summary", "Root cause", "Action items", "Lessons learned", "Verification"]);
  }
}

checkIndexedDirectory("docs/adr", "README.md", new Set(["0000-adr-template.md"]));
checkIndexedDirectory("docs", "README.md");
checkIndexedDirectory("docs/strategy", "README.md");
checkIndexedDirectory("docs/reports", "README.md");
checkIndexedDirectory("docs/playbooks", "README.md");
checkIndexedDirectory("docs/wiki", "README.md");
checkIndexedDirectory("docs/knowledgebase", "README.md");
checkIndexedDirectory("docs/post-mortems", "README.md", new Set(["0000-postmortem-template.md"]));
checkIndexedDirectory("docs/roadmap", "README.md");
checkIndexedDirectory("docs/changelog", "README.md");
checkIndexedDirectory("docs/commissions", "README.md");

const packageJson = JSON.parse(fs.readFileSync(path.join(root, "package.json"), "utf8"));
if (!packageJson.scripts?.verify?.includes("npm run docs:check")) errors.push("package.json verify script must include npm run docs:check");
if (packageJson.license !== "Apache-2.0") errors.push("package.json license must be Apache-2.0");

const licensePath = path.join(root, "LICENSE");
if (fs.existsSync(licensePath)) {
  const licenseText = fs.readFileSync(licensePath, "utf8");
  if (!licenseText.includes("Apache License") || !licenseText.includes("Version 2.0")) {
    errors.push("LICENSE must contain Apache License, Version 2.0");
  }
}

const noticePath = path.join(root, "NOTICE");
if (fs.existsSync(noticePath)) {
  const noticeText = fs.readFileSync(noticePath, "utf8");
  if (!noticeText.includes("Apache License, Version 2.0") || !noticeText.includes("HEAV3NS")) {
    errors.push("NOTICE must retain HEAV3NS attribution and Apache License, Version 2.0 reference");
  }
}

const cargoTomlPath = path.join(root, "Cargo.toml");
if (fs.existsSync(cargoTomlPath)) {
  const cargoToml = fs.readFileSync(cargoTomlPath, "utf8");
  if (!/license\s*=\s*"Apache-2\.0"/.test(cargoToml)) {
    errors.push('Cargo.toml must declare license = "Apache-2.0"');
  }
}

const frontendPkgPath = path.join(root, "frontend/package.json");
if (fs.existsSync(frontendPkgPath)) {
  const frontendPkg = JSON.parse(fs.readFileSync(frontendPkgPath, "utf8"));
  if (frontendPkg.license !== "Apache-2.0") {
    errors.push("frontend/package.json license must be Apache-2.0");
  }
}
const ci = fs.existsSync(path.join(root, ".github/workflows/ci.yml"))
  ? fs.readFileSync(path.join(root, ".github/workflows/ci.yml"), "utf8")
  : "";
if (!ci.includes("npm run verify")) errors.push(".github/workflows/ci.yml must run npm run verify");

const result = {
  passed: errors.length === 0,
  markdownFilesScanned: markdownFiles.length,
  taggedConfigFilesScanned: taggedConfigFiles.length,
  requiredDocumentsChecked: requiredFiles.length,
  taxonomyIndexesChecked,
  errors,
};

if (jsonOutput) {
  console.log(JSON.stringify(result, null, 2));
} else if (result.passed) {
  console.log(`docs:check OK — ${result.requiredDocumentsChecked} required documents, ${result.markdownFilesScanned} Markdown files, ${result.taggedConfigFilesScanned} tagged config/script files, links, taxonomies, and CI wiring verified`);
} else {
  console.error("GALXAI documentation check failed:");
  for (const error of errors) console.error(`- ${error}`);
}

process.exit(result.passed ? 0 : 1);
