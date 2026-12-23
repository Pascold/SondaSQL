// Checks the licenses of the npm packages in package-lock.json, as
// cargo-deny does for the Rust crates: a package without a license, or with
// one that is not listed here, fails. CI runs it with
// `node scripts/npm-licenses.mjs`; it needs nothing installed.

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const file = fileURLToPath(import.meta.url);

/** Dev dependencies of which something ends up in the app: the styles of
 *  Tailwind CSS and the module loader of Vite and Rolldown. */
const SHIPPED_DEV = ["tailwindcss", "tw-animate-css", "vite", "rolldown"];

/** Licenses that can be shipped in a binary licensed under MIT OR
 *  Apache-2.0. */
const SHIPPED = ["MIT", "MIT-0", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC", "0BSD", "CC0-1.0", "Unlicense", "Zlib"];

/** Also fine for tools that only build the app. */
const TOOLS = [...SHIPPED, "BlueOak-1.0.0", "MPL-2.0"];

/** Whether the app has something of the package at `key` of the lock file. */
export function isShipped(key, entry) {
  return !(entry.dev || entry.devOptional) || SHIPPED_DEV.includes(key.replace(/^node_modules\//, ""));
}

/** Whether an SPDX expression can be met with the `allowed` licenses. */
export function meets(expression, allowed) {
  const tokens = expression.match(/[()]|[^\s()]+/g) ?? [];
  let at = 0;
  const one = () => {
    if (tokens[at] !== "(") return allowed.includes(tokens[at++]);
    at++;
    const inner = any();
    if (tokens[at++] !== ")") throw new Error(`unbalanced license expression: ${expression}`);
    return inner;
  };
  const all = () => {
    let ok = one();
    while (tokens[at] === "AND") {
      at++;
      ok = one() && ok;
    }
    return ok;
  };
  const any = () => {
    let ok = all();
    while (tokens[at] === "OR") {
      at++;
      ok = all() || ok;
    }
    return ok;
  };
  const ok = any();
  // Anything left, such as `WITH`, is not understood and so not accepted.
  return ok && at === tokens.length;
}

function check() {
  const lock = JSON.parse(fs.readFileSync(path.join(path.dirname(file), "..", "package-lock.json"), "utf8"));
  const packages = Object.entries(lock.packages).filter(([key]) => key !== "");
  const refused = packages.filter(
    ([key, entry]) => !meets(entry.license ?? "", isShipped(key, entry) ? SHIPPED : TOOLS),
  );
  for (const [key, entry] of refused) {
    const use = isShipped(key, entry) ? "in the app" : "a build tool";
    console.error(`${key} ${entry.version} (${use}): license ${entry.license ?? "missing"} is not allowed`);
  }
  if (refused.length > 0) process.exit(1);
  console.log(`npm licenses ok: ${packages.length} packages`);
}

if (process.argv[1] && path.resolve(process.argv[1]) === file) check();
