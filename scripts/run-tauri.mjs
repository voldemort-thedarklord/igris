import { execFileSync, spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const scriptDir = dirname(fileURLToPath(import.meta.url));
const repoRoot = dirname(scriptDir);
const env = { ...process.env };

const args = process.argv.slice(2);
const targetIdx = args.findIndex((a) => a === "--target" || a === "-t");
const targetTriple =
  (targetIdx !== -1 ? args[targetIdx + 1] : undefined) ||
  args.find((a) => a.startsWith("--target="))?.slice("--target=".length) ||
  "";
const crossNonLinux = /windows|darwin|apple/i.test(targetTriple);

if (process.platform === "linux") {
  const root = join(homedir(), ".local", "devsys", "root");
  const libdir = join(root, "usr", "lib", "x86_64-linux-gnu");
  const pkgDir = join(libdir, "pkgconfig");
  const sharePkgDir = join(root, "usr", "share", "pkgconfig");
  const incDir = join(root, "usr", "include");

  if (!existsSync(join(pkgDir, "webkit2gtk-4.1.pc")) || !existsSync(join(libdir, "libclang.so"))) {
    execFileSync("bash", [join(scriptDir, "linux-dev-env.sh")], { stdio: "inherit" });
  }

  if (!crossNonLinux) {
    const prependPath = (current, ...dirs) => {
      const prefix = dirs.filter(Boolean).join(":");
      return current ? `${prefix}:${current}` : prefix;
    };

    env.PKG_CONFIG_PATH = prependPath(env.PKG_CONFIG_PATH, pkgDir, sharePkgDir);
    env.LIBRARY_PATH = prependPath(env.LIBRARY_PATH, libdir);
    env.CPATH = prependPath(env.CPATH, incDir);
  }
  env.LIBCLANG_PATH = env.LIBCLANG_PATH || libdir;
  env.CMAKE_POLICY_VERSION_MINIMUM = env.CMAKE_POLICY_VERSION_MINIMUM || "3.5";
}

const binName = process.platform === "win32" ? "tauri.cmd" : "tauri";
const tauriBin = join(repoRoot, "node_modules", ".bin", binName);

const child = spawn(tauriBin, args, {
  stdio: "inherit",
  env,
  shell: process.platform === "win32",
});

for (const sig of ["SIGINT", "SIGTERM"]) {
  process.on(sig, () => {
    if (!child.killed) {
      child.kill(sig);
    }
  });
}

child.on("exit", (code, signal) => {
  if (signal) {
    process.kill(process.pid, signal);
    return;
  }
  process.exit(code ?? 0);
});
