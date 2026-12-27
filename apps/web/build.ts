#!/usr/bin/env bun
/**
 * Builds the web app: `mothr-pocket` on GPUI's web platform as WebAssembly, in two files that
 * `mothr-remote` embeds (its build script looks in `crates/mothr-remote/assets/web`):
 *
 *   mothr.wasm.gz   the app
 *   mothr.js.gz     wasm-bindgen's glue and boot.ts, bundled
 *
 * Usage: bun apps/web/build.ts [--dev] [--out <dir>]
 *   --dev   the `web-dev` profile: links in about a minute, larger and slower
 *   --out   elsewhere; a server started with MOTHR_WEB_DIR=<dir> serves it without being rebuilt
 *
 * Needs the `wasm32-unknown-unknown` target and the `wasm-bindgen` CLI of exactly the version in
 * Cargo.lock (`WASM_BINDGEN` names one, else the PATH's). `wasm-opt` (binaryen) makes the release
 * build smaller when it is there.
 */
import { mkdirSync, readFileSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { gzipSync } from "node:zlib";

const root = resolve(dirname(import.meta.path), "../..");
const args = process.argv.slice(2);
const dev = args.includes("--dev");
const out = resolve(args.includes("--out") ? args[args.indexOf("--out") + 1]! : join(root, "crates/mothr-remote/assets/web"));
const target = resolve(root, process.env.CARGO_TARGET_DIR ?? "target");

function run(...cmd: string[]) {
  console.log(`$ ${cmd.join(" ")}`);
  const p = Bun.spawnSync(cmd, { cwd: root, stdout: "inherit", stderr: "inherit" });
  if (p.exitCode !== 0) throw new Error(`${cmd[0]} failed (${p.exitCode})`);
}

function version(cmd: string): string | undefined {
  try {
    const p = Bun.spawnSync([cmd, "--version"], { stdout: "pipe", stderr: "ignore" });
    return p.exitCode === 0 ? p.stdout.toString().trim() : undefined;
  } catch {
    return undefined;
  }
}

const bindgen = process.env.WASM_BINDGEN ?? "wasm-bindgen";
const wanted = /name = "wasm-bindgen"\nversion = "([^"]+)"/.exec(readFileSync(join(root, "Cargo.lock"), "utf8"))?.[1];
const have = version(bindgen)?.split(" ")[1];
// The glue and the module are a pair.
if (have !== wanted) {
  throw new Error(`wasm-bindgen ${wanted} is needed (found ${have ?? "none"}):\n  cargo install wasm-bindgen-cli --locked --version ${wanted}`);
}

const profile = dev ? "web-dev" : "web";
run("cargo", "build", "--profile", profile, "--target", "wasm32-unknown-unknown", "-p", "mothr-web");

const work = join(target, "web-bundle");
rmSync(work, { recursive: true, force: true });
mkdirSync(work, { recursive: true });
run(
  bindgen,
  join(target, "wasm32-unknown-unknown", profile, "mothr_web.wasm"),
  ...["--target", "web", "--no-typescript", "--out-dir", work, "--out-name", "glue"],
  ...(dev ? [] : ["--remove-name-section", "--remove-producers-section"]),
);
const wasm = join(work, "glue_bg.wasm");
if (!dev && version("wasm-opt")) {
  // The features rustc and wasm-bindgen use, and no more: with `--all-features` binaryen writes
  // encodings browsers refuse.
  const features = ["bulk-memory", "nontrapping-float-to-int", "sign-ext", "mutable-globals", "reference-types", "multivalue", "simd"];
  run("wasm-opt", "-Os", ...features.map((f) => `--enable-${f}`), "-o", `${wasm}.small`, wasm);
  renameSync(`${wasm}.small`, wasm);
}

const js = await Bun.build({
  entrypoints: [join(import.meta.dir, "boot.ts")],
  target: "browser",
  format: "iife",
  minify: !dev,
  define: { "import.meta.url": "location.href" },
  plugins: [
    {
      name: "glue",
      setup(b) {
        b.onResolve({ filter: /^@mothr\/glue$/ }, () => ({ path: join(work, "glue.js") }));
      },
    },
  ],
});
if (!js.success) throw new AggregateError(js.logs, "couldn't bundle the glue");

// Browsers take gzip on plain http, but not brotli.
mkdirSync(out, { recursive: true });
const write = (name: string, bytes: Uint8Array) => {
  const file = join(out, `${name}.gz`);
  writeFileSync(file, gzipSync(bytes, { level: 9 }));
  console.log(`${file}: ${(statSync(file).size / 1048576).toFixed(2)} MB (${(bytes.length / 1048576).toFixed(2)} MB unpacked)`);
};
write("mothr.wasm", readFileSync(wasm));
write("mothr.js", new Uint8Array(await js.outputs[0]!.arrayBuffer()));
