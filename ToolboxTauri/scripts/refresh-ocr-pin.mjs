// Moves the Windows arm64 helpers and libraries in ocr-pin.json to the versions MSYS2 serves now:
//   npm run refresh:ocr-pin
// The helpers move with their libraries because MSYS2 packages only fit together as one snapshot.
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { zstdDecompressSync } from "node:zlib";
import { OCR_PIN_PATH, pinnedArchives, readOcrPin } from "./ocr-release.mjs";

/** The packages in a pacman repository database (a zstd-compressed tar of `desc` files), by name. */
export function readDatabase(bytes) {
  const text = execFileSync("tar", ["-xOf", "-"], { input: zstdDecompressSync(bytes), encoding: "utf8", maxBuffer: 256 * 1024 * 1024 });
  return new Map(text.split(/^(?=%FILENAME%$)/m).filter(Boolean).map((description) => {
    const fields = Object.fromEntries([...description.matchAll(/^%(\w+)%\n((?:.+\n)*)/gm)].map(([, key, lines]) => [key, lines.trimEnd().split("\n")]));
    const names = (key) => (fields[key] ?? []).map((value) => value.split(/[<>=]/)[0]);
    return [fields.NAME[0], {
      name: fields.NAME[0], version: fields.VERSION[0], file: fields.FILENAME[0], sha256: fields.SHA256SUM[0],
      depends: names("DEPENDS"), provides: names("PROVIDES"),
    }];
  }));
}

/** `entry` with its helpers, and every library they need, at the versions in `database`. */
export function refreshedEntry(entry, database) {
  const base = new URL(".", entry.packages[0].url);
  const pinned = new Set(pinnedArchives(entry).map(({ name }) => name));
  const find = (name) => {
    if (database.has(name)) return database.get(name);
    const providers = [...database.values()].filter(({ provides }) => provides.includes(name));
    const provider = providers.length > 1 ? providers.find((item) => pinned.has(item.name)) : providers[0];
    if (!provider) throw new Error(`MSYS2 has ${providers.length ? `several packages for ${name}: ${providers.map((item) => item.name).join(", ")}` : `no package for ${name}`}`);
    return provider;
  };
  const pin = ({ name, version, file, sha256 }) => ({ name, version, url: new URL(file, base).href, sha256 });
  const needed = new Map();
  const queue = entry.packages.map(({ name }) => name);
  while (queue.length) {
    const item = find(queue.pop());
    if (needed.has(item.name)) continue;
    needed.set(item.name, item);
    queue.push(...item.depends);
  }
  const helpers = new Set(entry.packages.map(({ name }) => name));
  return {
    ...entry,
    packages: entry.packages.map((helper) => ({ ...helper, ...pin(needed.get(helper.name)) })),
    libraries: [...needed.values()].filter(({ name }) => !helpers.has(name)).map(pin).sort((a, b) => (a.name < b.name ? -1 : 1)),
  };
}

/** One line per package that differs between two pins. */
export function pinChanges(before, after) {
  const [old, now] = [before, after].map((entry) => new Map(pinnedArchives(entry).map(({ name, version }) => [name, version])));
  return [...new Set([...old.keys(), ...now.keys()])].sort().filter((name) => old.get(name) !== now.get(name))
    .map((name) => `${name} ${old.get(name) ?? "(new)"} -> ${now.get(name) ?? "(no longer needed)"}`);
}

async function main() {
  const pin = JSON.parse(readFileSync(OCR_PIN_PATH, "utf8"));
  for (const [target, entry] of Object.entries(pin.windows)) {
    const url = new URL(`${entry.msystem.toLowerCase()}.db`, entry.packages[0].url);
    const response = await fetch(url);
    if (!response.ok) throw new Error(`Could not download ${url}: HTTP ${response.status}`);
    pin.windows[target] = refreshedEntry(entry, readDatabase(Buffer.from(await response.arrayBuffer())));
    console.log([`${target}:`, ...pinChanges(entry, pin.windows[target])].join("\n  "));
  }
  writeFileSync(OCR_PIN_PATH, `${JSON.stringify(pin, null, 2)}\n`);
  readOcrPin();
  console.log("If Tesseract or Poppler moved, update its version in scripts/third-party/native-components.json and run npm run notices.");
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) await main();
