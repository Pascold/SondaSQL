// Collects the licenses of everything SondaSQL is built from into
// ui/src/generated/: licenses.json, which the About dialog shows under
// "Third-party licenses", and THIRD-PARTY-LICENSES.txt, the same as a text
// file for the releases. Runs before every frontend build (`npm run build`);
// needs `cargo` and the installed `node_modules`.
//
// Rust: the crates the app links, from `cargo metadata`: normal
// dependencies of the `sondasql` package, for every platform. Of the proc
// macros only the crates themselves are listed, as the code they write is
// in the app; what they are built from is not, nor are build dependencies.
// npm: the packages of package-lock.json that are not dev dependencies, and
// the dev dependencies that leave code or styles in the app (see
// npm-licenses.mjs).
// Other parts: code in the app that is no package (otherParts).
//
// Each license text is kept once. A package without a license file gets the
// file of its repository, kept in scripts/licenses (UPSTREAM), or the text
// of Apache-2.0, which names no one. Any other fails the build: a text with
// a guessed copyright holder would be wrong.

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { isShipped } from "./npm-licenses.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const generated = path.join(root, "ui", "src", "generated");
const LICENSE_FILE = /^(licen[cs]e|copying|notice|copyright|unlicense)([-_.].*)?$/i;
const SOURCE_FILE = /\.(rs|[cm]?[jt]sx?|c|h|py|html)$/i;

/** Folders of a crate that are not built into the app. */
const NOT_BUILT = {
  // Only its `vendored` feature builds this copy of D-Bus.
  "libdbus-sys": ["vendor"],
};

/** License files of scripts/licenses for crates that ship none, copied from
 *  the repositories of the crates. objc2 and block2 began as crates of
 *  Steven Sheldon, whose notice their older versions carry. */
const UPSTREAM = {
  "alloc-stdlib": ["rust-alloc-no-stdlib.txt"],
  block2: ["objc2.txt", "objc2-sheldon.txt"],
  dlopen2: ["dlopen2.txt"],
  dlopen2_derive: ["dlopen2.txt"],
  keyed_priority_queue: ["keyed-priority-queue.txt"],
  objc2: ["objc2.txt", "objc2-sheldon.txt"],
  "objc2-encode": ["objc2.txt", "objc2-sheldon.txt"],
  "objc2-foundation": ["objc2.txt", "objc2-sheldon.txt"],
  selectors: ["MPL-2.0.txt"],
  "webview2-com": ["webview2-rs.txt"],
  "webview2-com-macros": ["webview2-rs.txt"],
  "webview2-com-sys": ["webview2-rs.txt"],
};

/** Crates built into the Rust standard library, by platform. */
const IN_STD =
  /^(addr2line|adler2?|cfg-if|dlmalloc|foldhash|gimli|hashbrown|libc|memchr|miniz_oxide|object|rustc-demangle|rustc-literal-escaper|unwinding|windows-link)-\d/;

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

/** A file of scripts/licenses, as an index of `texts`. */
function keptText(name) {
  return textId(fs.readFileSync(path.join(root, "scripts", "licenses", name), "utf8"));
}

/** The license files of the package in `dir` and its folders, for code
 *  taken from elsewhere, as indexes of `texts`. */
function licenseFiles(dir, named = [], skip = []) {
  const files = new Set(named.map((f) => path.resolve(dir, f)).filter((f) => fs.existsSync(f)));
  const read = (folder) => {
    for (const entry of fs.readdirSync(folder, { withFileTypes: true })) {
      const file = path.join(folder, entry.name);
      if (entry.isDirectory()) {
        if (entry.name !== "node_modules" && !skip.includes(entry.name)) read(file);
      } else if (LICENSE_FILE.test(entry.name) && !SOURCE_FILE.test(entry.name)) {
        files.add(file);
      }
    }
  };
  read(dir);
  return [...new Set([...files].sort().map((file) => textId(fs.readFileSync(file, "utf8"))))];
}

/** `entry` with the texts kept for it or the text of Apache-2.0, when the
 *  package ships none. */
function withTexts(entry) {
  if (entry.texts.length > 0) return entry;
  const kept = UPSTREAM[entry.name];
  if (kept) return { ...entry, texts: kept.map(keptText) };
  if (/\bApache-2\.0\b/.test(entry.license)) {
    const apache = textId(fs.readFileSync(path.join(root, "LICENSE-APACHE"), "utf8"));
    return { ...entry, texts: [apache], standard: true };
  }
  throw new Error(
    `${entry.name} ${entry.version} (${entry.license}) ships no license file: ` +
      "add the one of its repository to scripts/licenses and to UPSTREAM",
  );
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
      if (!pkg) continue;
      seen.add(dep.pkg);
      if (!procMacro(pkg)) queue.push(dep.pkg);
    }
  }
  return [...seen]
    .filter((id) => !members.has(id))
    .map((id) => packages.get(id))
    .map((p) =>
      withTexts({
        name: p.name,
        version: p.version,
        license: p.license ?? (p.license_file ? "see the license file" : ""),
        repository: p.repository ?? "",
        // MPL-2.0 asks to say where the source of this very version is.
        ...(/\bMPL-/.test(p.license ?? "") && {
          source: `https://static.crates.io/crates/${p.name}/${p.name}-${p.version}.crate`,
        }),
        texts: licenseFiles(
          path.dirname(p.manifest_path),
          p.license_file ? [p.license_file] : [],
          NOT_BUILT[p.name],
        ),
      }),
    );
}

function npmPackages() {
  const lock = JSON.parse(fs.readFileSync(path.join(root, "package-lock.json"), "utf8"));
  return Object.entries(lock.packages)
    .filter(([key, entry]) => key.startsWith("node_modules/") && isShipped(key, entry))
    .map(([key, entry]) => {
      const dir = path.join(root, key);
      const manifest = path.join(dir, "package.json");
      // An optional package for another platform is not installed.
      if (!fs.existsSync(manifest)) return null;
      const pkg = JSON.parse(fs.readFileSync(manifest, "utf8"));
      const license = typeof pkg.license === "string" ? pkg.license : (pkg.license?.type ?? entry.license ?? "");
      const repository = typeof pkg.repository === "string" ? pkg.repository : (pkg.repository?.url ?? "");
      return withTexts({
        name: pkg.name ?? key.slice(key.lastIndexOf("node_modules/") + 13),
        version: pkg.version ?? entry.version ?? "",
        license,
        repository: repository.replace(/^git\+/, "").replace(/\.git$/, ""),
        texts: licenseFiles(dir),
      });
    })
    .filter((p) => p !== null);
}

/** The plain text of a piece of HTML. */
function plain(html) {
  return html
    .replace(/<[^>]+>/g, "")
    .replace(/&#(\d+);/g, (_, code) => String.fromCodePoint(Number(code)))
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&quot;/g, '"')
    .replace(/&amp;/g, "&");
}

/** The Rust standard library, with the notices its toolchain ships. */
function standardLibrary() {
  const rustc = (...args) => execFileSync("rustc", args, { cwd: root, encoding: "utf8" }).trim();
  const docs = path.join(rustc("--print", "sysroot"), "share", "doc", "rust");
  const html = fs.readFileSync(path.join(docs, "COPYRIGHT-library.html"), "utf8");
  const [own, crates] = html.split("Out-of-tree dependencies</h2>");
  if (!crates) throw new Error("COPYRIGHT-library.html of the Rust toolchain has a new layout");
  const notices = plain(own.slice(own.indexOf("Longer version</h2>") + 19))
    .replace(/[ \t]+/g, " ")
    .replace(/\s*\n\s*/g, "\n");
  const ids = [textId(notices)];
  for (const name of ["Apache-2.0", "MIT", "LLVM-exception", "BSD-2-Clause", "Unicode-3.0"]) {
    ids.push(textId(fs.readFileSync(path.join(docs, "licenses", `${name}.txt`), "utf8")));
  }
  for (const crate of crates.split(/<h3>\S+ /).slice(1)) {
    if (!IN_STD.test(crate)) continue;
    for (const [, text] of crate.matchAll(/<pre>([\s\S]*?)<\/pre>/g)) ids.push(textId(plain(text)));
  }
  return {
    name: "Rust standard library",
    version: rustc("--version").split(" ")[1],
    license: "MIT OR Apache-2.0",
    repository: "https://github.com/rust-lang/rust",
    texts: [...new Set(ids)],
  };
}

/** Code in the app that is neither a crate nor an npm package. SQLite is
 *  in ATTRIBUTIONS.md: it is in the public domain and has no license. */
function otherParts(crates) {
  const sys = crates.find((c) => c.name === "webview2-com-sys");
  if (!sys) throw new Error("webview2-com-sys is gone: is the WebView2 loader still linked?");
  return [
    standardLibrary(),
    {
      name: "Microsoft Edge WebView2 loader",
      version: `in webview2-com-sys ${sys.version}`,
      license: "BSD-3-Clause",
      repository: "https://www.nuget.org/packages/Microsoft.Web.WebView2",
      texts: [keptText("webview2-sdk.txt")],
    },
  ];
}

/** Everything as one text file: the packages, then the texts they name. */
function textFile(sections) {
  const line = "=".repeat(78);
  const read = (name) => fs.readFileSync(path.join(root, name), "utf8").trim();
  const parts = [
    "SondaSQL and the third-party software in it\n\n" +
      "SondaSQL is licensed under MIT OR Apache-2.0, at your option. This file has\n" +
      "the notices of the assets and libraries built into it, for every platform.",
    read("LICENSE-MIT"),
    read("ATTRIBUTIONS.md"),
  ];
  for (const [title, packages] of sections) {
    const list = packages.map((p) =>
      [
        `${p.name} ${p.version}`,
        `  License: ${p.license}`,
        p.repository && `  ${p.repository}`,
        p.source && `  Source code of this version: ${p.source}`,
        `  Texts: ${p.texts.map((n) => `[${n + 1}]`).join(" ")}`,
      ]
        .filter(Boolean)
        .join("\n"),
    );
    parts.push(`${title}\n\n${list.join("\n")}`);
  }
  texts.forEach((text, n) => parts.push(`[${n + 1}]\n\n${text}`));
  return `${parts.join(`\n\n${line}\n\n`)}\n`;
}

const byName = (a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version);
const crates = rustCrates();
const rust = [...otherParts(crates), ...crates.sort(byName)];
const npm = npmPackages().sort(byName);
fs.mkdirSync(generated, { recursive: true });
const json = JSON.stringify({ rust, npm, texts });
fs.writeFileSync(path.join(generated, "licenses.json"), json);
fs.writeFileSync(
  path.join(generated, "THIRD-PARTY-LICENSES.txt"),
  textFile([
    ["Rust crates", rust],
    ["npm packages", npm],
  ]),
);
const kib = Math.round(json.length / 1024);
console.log(`licenses: ${rust.length} crates, ${npm.length} npm packages, ${texts.length} texts, ${kib} KiB`);
