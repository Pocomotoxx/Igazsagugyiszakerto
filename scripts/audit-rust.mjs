#!/usr/bin/env node
// Rust-függőségek ellenőrzése `cargo audit`-tal, a ténylegesen megépülő (Windows) függőségi gráfra szűrve.
//
// A `cargo audit` a teljes Cargo.lock-ot vizsgálja, ebben a Linux/macOS-only csomagok is benne vannak
// (pl. a Tauri GTK-kötései), amelyek a Windowsos telepítőbe sosem kerülnek be. Ez a szkript:
//   1. lekéri a célplatform függőségi gráfját (`cargo metadata --filter-platform`),
//   2. lefuttatja a `cargo audit --json`-t,
//   3. a találatokat három csoportba rendezi: a telepítőbe kerül / csak fordítási eszköz / nem érinti a célplatformot.
// Hibakóddal tér vissza, ha a telepítőbe kerülő csomagra *sebezhetőség* vonatkozik.
//
// Használat:  node scripts/audit-rust.mjs [--target x86_64-pc-windows-msvc] [--db <advisory-db mappa>] [--json]
import { spawnSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "src-tauri");
const args = process.argv.slice(2);
const opt = (name, fallback) => {
  const index = args.indexOf(name);
  return index >= 0 && args[index + 1] ? args[index + 1] : fallback;
};
const target = opt("--target", "x86_64-pc-windows-msvc");
const dbPath = opt("--db", "");
const asJson = args.includes("--json");

function run(command, commandArgs, allowFail = false) {
  const result = spawnSync(command, commandArgs, { cwd: root, encoding: "utf8", maxBuffer: 256 * 1024 * 1024 });
  if (result.error) throw new Error(`${command}: ${result.error.message}`);
  if (result.status !== 0 && !allowFail) throw new Error(`${command} ${commandArgs.join(" ")}\n${result.stderr}`);
  return result;
}

/**
 * A csomagok (név@verzió) halmaza, amelyek a gyökércsomagból a megadott élfajtákon át elérhetők.
 * `stopAtProcMacro`: a proc-makró csomagok függőségei a fordítóban (a gazdagépen) futnak, nem kerülnek
 * a megépülő programba, ezért a telepítő-halmaznál nem járjuk be őket.
 */
export function reachable(metadata, kinds, stopAtProcMacro = false) {
  const nodes = new Map(metadata.resolve.nodes.map((node) => [node.id, node]));
  const byId = new Map(metadata.packages.map((pkg) => [pkg.id, pkg]));
  const isProcMacro = (id) => byId.get(id)?.targets.some((t) => t.kind.includes("proc-macro")) ?? false;
  const seen = new Set();
  const stack = [metadata.resolve.root];
  while (stack.length) {
    const id = stack.pop();
    if (!id || seen.has(id)) continue;
    seen.add(id);
    if (stopAtProcMacro && isProcMacro(id)) continue;
    for (const dep of nodes.get(id)?.deps ?? []) {
      const usable = dep.dep_kinds.some((kind) => kinds.includes(kind.kind ?? "normal"));
      if (usable) stack.push(dep.pkg);
    }
  }
  return new Set([...seen].map((id) => `${byId.get(id).name}@${byId.get(id).version}`));
}

/** Besorolás: "telepítő" | "fordítás" | "nem érinti". */
export function classify(key, shipped, buildGraph) {
  if (shipped.has(key)) return "telepítő";
  if (buildGraph.has(key)) return "fordítás";
  return "nem érinti";
}

export function collect(report) {
  const items = [];
  for (const entry of report.vulnerabilities?.list ?? []) {
    items.push({ kind: "sebezhetőség", advisory: entry.advisory, pkg: entry.package, patched: entry.versions?.patched ?? [] });
  }
  for (const [kind, list] of Object.entries(report.warnings ?? {})) {
    for (const entry of list) {
      items.push({ kind, advisory: entry.advisory ?? {}, pkg: entry.package, patched: entry.versions?.patched ?? [] });
    }
  }
  return items;
}

function main() {
  const metadata = JSON.parse(
    run("cargo", ["metadata", "--format-version", "1", "--locked", "--filter-platform", target]).stdout,
  );
  const shipped = reachable(metadata, ["normal"], true);
  const buildGraph = reachable(metadata, ["normal", "build"]);

  const auditArgs = ["audit", "--json", "--file", "Cargo.lock"];
  if (dbPath) auditArgs.push("--db", dbPath, "--no-fetch");
  const audit = run("cargo", auditArgs, true);
  let report;
  try {
    report = JSON.parse(audit.stdout);
  } catch {
    throw new Error(`A cargo audit kimenete nem értelmezhető:\n${audit.stdout}\n${audit.stderr}`);
  }

  const items = collect(report).map((item) => ({
    ...item,
    scope: classify(`${item.pkg.name}@${item.pkg.version}`, shipped, buildGraph),
  }));
  const groups = { telepítő: [], fordítás: [], "nem érinti": [] };
  for (const item of items) groups[item.scope].push(item);

  if (asJson) {
    console.log(JSON.stringify({ target, shipped: shipped.size, buildGraph: buildGraph.size, groups }, null, 2));
  } else {
    console.log(`Célplatform: ${target} · a telepítőbe kerülő csomagok: ${shipped.size}, a fordítási gráf: ${buildGraph.size}`);
    console.log(`Összes találat a Cargo.lock-ban: ${items.length}\n`);
    for (const [scope, list] of Object.entries(groups)) {
      console.log(`== ${scope} (${list.length})`);
      for (const item of list) {
        const fix = item.patched.length ? ` | javított: ${item.patched.join(", ")}` : "";
        console.log(`  [${item.kind}] ${item.pkg.name} ${item.pkg.version}: ${item.advisory.id} ${item.advisory.title ?? ""}${fix}`);
      }
      console.log("");
    }
  }
  const blocking = groups["telepítő"].filter((item) => item.kind === "sebezhetőség");
  if (blocking.length) {
    console.error(`HIBA: ${blocking.length} sebezhetőség érinti a telepítőbe kerülő csomagokat.`);
    process.exit(1);
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) main();
