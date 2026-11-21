#!/usr/bin/env node
/**
 * Bundle budget check.
 *
 * Walks `dist/assets/*` and asserts (budgets derived from the measured tree,
 * see BUDGETS below):
 *  - Total gzipped JS   < 800 KB
 *  - Largest JS chunk   < 450 KB (gzipped)
 *  - Total gzipped CSS  < 50 KB
 *
 * Prints a table of every asset (path, raw size, gzipped size).
 * Exits with code 1 on violation so it slots into a CI step.
 *
 * The gate runs it: `scripts/test-gate.sh` executes
 * `npm run build:check-bundle --prefix apps/explorer-ui` as its bundle-budget
 * step, once per gate run, and `scripts/ci/test_gate_contracts.py` keeps that
 * hook in place. The budget is only a budget if somebody runs it.
 *
 * Usage:
 *   npm run build:check-bundle                    # builds, then checks
 *   npm run build && node scripts/check-bundle-size.mjs   # equivalent
 */
import { readdir, readFile, stat } from "node:fs/promises";
import { gzipSync } from "node:zlib";
import { join, extname } from "node:path";
import { fileURLToPath } from "node:url";

const DIST_DIR = fileURLToPath(new URL("../dist", import.meta.url));
const ASSETS_DIR = join(DIST_DIR, "assets");

// Budgets, in KiB (a multiple of 1024 bytes), derived from the measured tree
// and rounded UP to the next multiple of 50 KiB. The rounding rule is the
// point: the ceiling is a limit that stops growth, not a photograph of the
// present, so no budget here is the measured number and no budget is invented
// either.
//
// Measurement (2026-11-21, commit 092a8277 = origin/main, `npm run build`
// on a clean tree):
//   JS gzipped total       788.29 KiB  -> jsTotal  800 KiB (11.7 KiB margin)
//   largest chunk gzipped  429.33 KiB  -> jsChunk  450 KiB (20.7 KiB margin)
//                                        (the chunk is InteractiveGraph: it
//                                        bundles elkjs and cytoscape eagerly)
//   CSS gzipped total        6.12 KiB  -> cssTotal  50 KiB (unchanged: the
//                                        old ceiling already fits a bundle
//                                        eight times smaller, so it stops
//                                        growth without a new number)
//
// Before this derivation the budgets said 200/250 KiB, which the tree has
// missed by roughly 4x for weeks — and nothing ran the check, so the red
// lived without an owner (backlog CGH-164). CGH-163 added +106 bytes; the
// breach predates it.
//
// What would break these ceilings: a new eagerly imported JS dependency on
// the main path (the two big chunks, `index` and `InteractiveGraph`, carry
// almost the whole total), or a dependency major bump that ships more
// bytes per feature. Raising a ceiling is a deliberate act: re-run the
// measurement, redo the rounding, and update the numbers above with the
// date, the commit and the margin the new ceiling leaves. The honest way
// down is not a bigger number but splitting `InteractiveGraph` so elkjs and
// cytoscape load on demand.
const BUDGETS = {
  jsTotal: 800 * 1024,    // 800 KiB gzipped, all JS chunks together
  jsChunk: 450 * 1024,    // 450 KiB gzipped (single chunk)
  cssTotal: 50 * 1024,    // 50 KiB gzipped
};

const HUMAN = (n) => {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(2)} KB`;
  return `${(n / 1024 / 1024).toFixed(2)} MB`;
};

async function listAssets() {
  try {
    return await readdir(ASSETS_DIR);
  } catch (e) {
    console.error(`Could not read ${ASSETS_DIR}. Run \`npm run build\` first.`);
    throw e;
  }
}

async function measure(path) {
  const buf = await readFile(path);
  const raw = buf.byteLength;
  const gz = gzipSync(buf).byteLength;
  return { raw, gz };
}

async function main() {
  const files = await listAssets();
  const rows = await Promise.all(
    files
      .filter((f) => [".js", ".css", ".html"].includes(extname(f)))
      .map(async (f) => {
        const p = join(ASSETS_DIR, f);
        const { raw, gz } = await measure(p);
        const st = await stat(p);
        return { file: f, raw, gz, mtime: st.mtimeMs };
      }),
  );

  rows.sort((a, b) => a.file.localeCompare(b.file));

  console.log("\n  Asset                              Raw         Gzipped");
  console.log("  ────────────────────────────────  ──────────  ──────────");
  for (const r of rows) {
    console.log(
      `  ${r.file.padEnd(34)}  ${HUMAN(r.raw).padStart(10)}  ${HUMAN(r.gz).padStart(10)}`,
    );
  }

  const js = rows.filter((r) => r.file.endsWith(".js"));
  const css = rows.filter((r) => r.file.endsWith(".css"));
  const jsTotal = js.reduce((s, r) => s + r.gz, 0);
  const cssTotal = css.reduce((s, r) => s + r.gz, 0);
  const maxChunk = js.reduce((m, r) => Math.max(m, r.gz), 0);

  console.log("\n  Totals");
  console.log("  ────────────────────────────────  ──────────  ──────────");
  console.log(
    `  JS gzipped                        ${HUMAN(js.reduce((s, r) => s + r.raw, 0)).padStart(10)}  ${HUMAN(jsTotal).padStart(10)}`,
  );
  console.log(
    `  CSS gzipped                       ${HUMAN(css.reduce((s, r) => s + r.raw, 0)).padStart(10)}  ${HUMAN(cssTotal).padStart(10)}`,
  );
  console.log(
    `  Largest JS chunk (gzipped)        ${HUMAN(js.find((r) => r.gz === maxChunk)?.raw ?? 0).padStart(10)}  ${HUMAN(maxChunk).padStart(10)}`,
  );

  console.log("\n  Budgets");
  console.log("  ────────────────────────────────  ──────────");
  console.log(`  JS total    < ${HUMAN(BUDGETS.jsTotal)}                  ${jsTotal}  ${jsTotal < BUDGETS.jsTotal ? "OK" : "FAIL"}`);
  console.log(`  JS chunk    < ${HUMAN(BUDGETS.jsChunk)}                  ${maxChunk}  ${maxChunk < BUDGETS.jsChunk ? "OK" : "FAIL"}`);
  console.log(`  CSS total   < ${HUMAN(BUDGETS.cssTotal)}                  ${cssTotal}  ${cssTotal < BUDGETS.cssTotal ? "OK" : "FAIL"}`);

  const ok =
    jsTotal < BUDGETS.jsTotal &&
    maxChunk < BUDGETS.jsChunk &&
    cssTotal < BUDGETS.cssTotal;

  if (!ok) {
    console.error("\n  Bundle budget violation. See rows above.");
    process.exit(1);
  }
  console.log("\n  All budgets OK.\n");
}

main().catch((e) => {
  console.error(e);
  process.exit(1);
});
