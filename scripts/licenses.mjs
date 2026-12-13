// Collects the licenses of the Rust crates and npm packages SondaSQL is
// built from into ui/src/generated/licenses.json, which the About dialog
// shows under "Third-party licenses". Runs before every frontend build
// (`npm run build`); needs `cargo` and the installed `node_modules`.
//
// Rust: the crates the app links, from `cargo metadata`: normal
// dependencies of the `sondasql` package, for every platform, without
// build dependencies and proc macros (they do not end up in the app).
// npm: the packages of package-lock.json that are not dev dependencies.
// Each license file is kept once; most crates of one author share it. A
// package without a license file gets the standard text of its license
// (Apache-2.0, or MIT with its authors), marked as such.

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const out = path.join(root, "ui", "src", "generated", "licenses.json");
const LICENSE_FILE = /^(licen[cs]e|copying|notice|copyright|unlicense)([-_.].*)?$/i;

const texts = [];
const textIndex = new Map();

/** The index of `text` in `texts`, adding it the first time. */
function textId(text) {
  const clean = text.replace(/\r\n/g, "\n").trim();
  let id = textIndex.get(clean);
  if (id === undefined) {
    id = texts.length;
    texts.push(clean);
    textIndex.set(clean, id);
  }
  return id;
}

/** The license files of the package in `dir`, as indexes of `texts`. */
function licenseFiles(dir, named = []) {
  const files = new Set(named.map((f) => path.resolve(dir, f)));
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (entry.isFile() && LICENSE_FILE.test(entry.name)) files.add(path.join(dir, entry.name));
  }
  return [...files]
    .filter((file) => fs.existsSync(file))
    .sort()
    .map((file) => textId(fs.readFileSync(file, "utf8")));
}

/** The standard text for a package that ships none: Apache-2.0 when its
 *  license allows it (that text names no one), else MIT with its authors. */
function standardText(license, authors) {
  if (/\bApache-2\.0\b/.test(license)) {
    return textId(fs.readFileSync(path.join(root, "LICENSE-APACHE"), "utf8"));
  }
  if (/\bMIT\b/.test(license)) {
    const mit = fs.readFileSync(path.join(root, "LICENSE-MIT"), "utf8");
    const holders = authors.length > 0 ? authors.join(", ") : "the authors";
    return textId(mit.replace(/^Copyright .*$/m, `Copyright (c) ${holders}`));
  }
  return null;
}

/** `texts` of a package, or its standard text when it ships none. */
function withTexts(entry, authors) {
  if (entry.texts.length > 0) return entry;
  const standard = standardText(entry.license, authors);
  return standard === null ? entry : { ...entry, texts: [standard], standard: true };
}

function rustCrates() {
  const json = execFileSync("cargo", ["metadata", "--format-version", "1", "--locked"], {
    cwd: root,
    encoding: "utf8",
    maxBuffer: 256 * 1024 * 1024,
  });
  const meta = JSON.parse(json);
  const packages = new Map(meta.packages.map((p) => [p.id, p]));
  const nodes = new Map(meta.resolve.nodes.map((n) => [n.id, n]));
  const members = new Set(meta.workspace_members);
  const app = meta.packages.find((p) => p.name === "sondasql" && members.has(p.id));
  if (!app) throw new Error("no sondasql package in cargo metadata");
  const procMacro = (p) => p.targets.some((t) => t.kind.includes("proc-macro"));

  const seen = new Set([app.id]);
  const queue = [app.id];
  while (queue.length > 0) {
    const node = nodes.get(queue.shift());
    for (const dep of node?.deps ?? []) {
      const normal = dep.dep_kinds.some((k) => k.kind === null);
      if (!normal || seen.has(dep.pkg)) continue;
      const pkg = packages.get(dep.pkg);
      if (!pkg || procMacro(pkg)) continue;
      seen.add(dep.pkg);
      queue.push(dep.pkg);
    }
  }
  return [...seen]
    .filter((id) => !members.has(id))
    .map((id) => packages.get(id))
    .map((p) =>
      withTexts(
        {
          name: p.name,
          version: p.version,
          license: p.license ?? (p.license_file ? "see the license file" : ""),
          repository: p.repository ?? "",
          texts: licenseFiles(path.dirname(p.manifest_path), p.license_file ? [p.license_file] : []),
        },
        (p.authors ?? []).map((a) => a.replace(/\s*<[^>]*>/, "")),
      ),
    );
}

function npmPackages() {
  const lock = JSON.parse(fs.readFileSync(path.join(root, "package-lock.json"), "utf8"));
  return Object.entries(lock.packages)
    .filter(([key, entry]) => key.startsWith("node_modules/") && !entry.dev)
    .map(([key, entry]) => {
      const dir = path.join(root, key);
      const manifest = path.join(dir, "package.json");
      // An optional package for another platform is not installed.
      if (!fs.existsSync(manifest)) return null;
      const pkg = JSON.parse(fs.readFileSync(manifest, "utf8"));
      const license = typeof pkg.license === "string" ? pkg.license : (pkg.license?.type ?? entry.license ?? "");
      const repository = typeof pkg.repository === "string" ? pkg.repository : (pkg.repository?.url ?? "");
      const author = typeof pkg.author === "string" ? pkg.author : (pkg.author?.name ?? "");
      return withTexts(
        {
          name: pkg.name ?? key.slice(key.lastIndexOf("node_modules/") + 13),
          version: pkg.version ?? entry.version ?? "",
          license,
          repository: repository.replace(/^git\+/, "").replace(/\.git$/, ""),
          texts: licenseFiles(dir),
        },
        author ? [author.replace(/\s*[<(].*$/, "")] : [],
      );
    })
    .filter((p) => p !== null);
}

const byName = (a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version);
const rust = rustCrates().sort(byName);
const npm = npmPackages().sort(byName);
fs.mkdirSync(path.dirname(out), { recursive: true });
fs.writeFileSync(out, JSON.stringify({ rust, npm, texts }));
const kib = Math.round(fs.statSync(out).size / 1024);
console.log(`licenses: ${rust.length} crates, ${npm.length} npm packages, ${texts.length} texts, ${kib} KiB`);
