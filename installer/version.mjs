import { readFileSync, writeFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

export function nextVersion(version) {
  if (!/^(0|[1-9]\d*)\.(10|\d)\.(10|\d)$/.test(version)) {
    throw new Error("版本格式应为 主版本.次版本.补丁号，后两项的范围均为 0 到 10");
  }
  let [major, minor, patch] = version.split(".").map(Number);
  if (++patch > 10) {
    patch = 0;
    if (++minor > 10) {
      minor = 0;
      major++;
    }
  }
  return [major, minor, patch].join(".");
}

function run(action) {
  if (!["--check", "--next"].includes(action)) throw new Error("请使用 --check 或 --next");
  const root = new URL("../", import.meta.url);
  const current = JSON.parse(readFileSync(new URL("package.json", root), "utf8")).version;
  const next = nextVersion(current);
  // 只修改项目自身的版本号，保留 BOM、换行格式和第三方依赖版本。
  const targets = [
    ["package.json", /^  "version": "([^"]+)"/m],
    ["package-lock.json", /^  "version": "([^"]+)"/m],
    ["package-lock.json", /"packages":\s*\{\s*"":\s*\{\s*"name": "island",\s*"version": "([^"]+)"/],
    ["src-tauri/tauri.conf.json", /^  "version": "([^"]+)"/m],
    ["src-tauri/Cargo.toml", /^\[package\]\s+name = "island"\s+version = "([^"]+)"/m],
    ["src-tauri/Cargo.lock", /^name = "island"\s+version = "([^"]+)"/m],
    ["installer/installer.iss", /^#define MyAppVersion "([^"]+)"/m],
    ["README.md", /· \x60v(\d+\.\d+\.\d+)\x60/],
  ];
  const changes = new Map();
  for (const [file, pattern] of targets) {
    const text = changes.get(file) ?? readFileSync(new URL(file, root), "utf8");
    const match = text.match(pattern);
    if (match?.[1] !== current) throw new Error(file + " 的版本与 package.json 不一致，未写入任何文件");
    changes.set(file, text.replace(pattern, match[0].replace(current, next)));
  }
  if (action === "--next") {
    for (const [file, text] of changes) writeFileSync(new URL(file, root), text);
    console.log(current + " → " + next);
  } else {
    console.log("版本一致 " + current);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) run(process.argv[2]);
