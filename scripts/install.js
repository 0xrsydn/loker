#!/usr/bin/env node
"use strict";

const crypto = require("node:crypto");
const { execFileSync } = require("node:child_process");
const fs = require("node:fs");
const http = require("node:http");
const https = require("node:https");
const os = require("node:os");
const path = require("node:path");
const { pipeline } = require("node:stream");
const zlib = require("node:zlib");
const { URL, fileURLToPath } = require("node:url");

const packageRoot = path.resolve(__dirname, "..");
const packageManifest = JSON.parse(fs.readFileSync(path.join(packageRoot, "package.json"), "utf8"));
const packageName = packageManifest.name;
const nativeBinary = "loker";
const githubRepository = "0xrsydn/loker";
const githubBase = (process.env.LOKER_GITHUB_URL || "https://github.com").replace(/\/+$/, "");
const maxRedirects = 5;
const attempts = 3;
const requestTimeoutMs = 60_000;
const maxTextBytes = 64 * 1024;
const maxUnpackedBytes = 256 * 1024 * 1024;
const unusable = ["EACCES", "EPERM", "EROFS", "ENOEXEC"];

const triples = {
  "linux/x64": "x86_64-unknown-linux-musl",
  "linux/arm64": "aarch64-unknown-linux-musl",
  "darwin/arm64": "aarch64-apple-darwin",
  "darwin/x64": "x86_64-apple-darwin",
};

function absoluteCacheRoot() {
  const xdgCacheHome = process.env.XDG_CACHE_HOME;
  if (xdgCacheHome && path.isAbsolute(xdgCacheHome)) {
    return xdgCacheHome;
  }
  const home = os.homedir();
  if (!home || !path.isAbsolute(home)) {
    return null;
  }
  return process.platform === "darwin" ? path.join(home, "Library", "Caches") : path.join(home, ".cache");
}

function currentArch() {
  if (resolvedArch === null) {
    resolvedArch = process.platform === "darwin" && process.arch === "x64" && runningUnderRosetta() ? "arm64" : process.arch;
  }
  return resolvedArch;
}

let resolvedArch = null;

function runningUnderRosetta() {
  try {
    const out = execFileSync("/usr/sbin/sysctl", ["-n", "sysctl.proc_translated"], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] });
    return out.trim() === "1";
  } catch {
    return false;
  }
}

function everyBinaryLocation() {
  const insidePackage = path.join(packageRoot, "bin", nativeBinary);
  const cacheRoot = absoluteCacheRoot();
  if (!cacheRoot) {
    return [insidePackage];
  }
  const perUser = path.join(cacheRoot, packageName, packageManifest.version, `${process.platform}-${currentArch()}`, nativeBinary);
  return [insidePackage, perUser];
}

const binaryLocations = everyBinaryLocation();

function currentTriple() {
  const key = `${process.platform}/${currentArch()}`;
  const triple = triples[key];
  if (!triple) {
    throw new Error(`unsupported platform ${key}; supported: ${Object.keys(triples).join(", ")}. Build from source with cargo instead`);
  }
  return triple;
}

function releaseAssetUrl(assetName) {
  return `${githubBase}/${githubRepository}/releases/download/v${packageManifest.version}/${assetName}`;
}

let partialFiles = [];

function removePartialFiles() {
  for (const file of partialFiles) {
    fs.rmSync(file, { force: true });
  }
  partialFiles = [];
}

function pause(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function retryable(error) {
  return error.transient === true || ["ECONNRESET", "ETIMEDOUT", "ECONNREFUSED", "EAI_AGAIN", "ENOTFOUND"].includes(error.code);
}

function request(url, onResponse, redirects = 0) {
  if (redirects > maxRedirects) {
    return Promise.reject(new Error(`too many redirects while downloading ${url}`));
  }
  let parsedUrl;
  try {
    parsedUrl = new URL(url);
  } catch (error) {
    return Promise.reject(new Error(`invalid download URL: ${error.message}`));
  }
  if (!["http:", "https:"].includes(parsedUrl.protocol)) {
    return Promise.reject(new Error(`unsupported download protocol: ${parsedUrl.protocol}`));
  }
  const client = parsedUrl.protocol === "https:" ? https : http;
  return new Promise((resolve, reject) => {
    const headers = { Accept: "application/octet-stream", "User-Agent": `${packageName}-npm/${packageManifest.version}` };
    const req = client.get(parsedUrl, { headers }, (response) => {
      const status = response.statusCode || 0;
      if (status >= 300 && status < 400 && response.headers.location) {
        response.resume();
        let next;
        try {
          next = new URL(response.headers.location, parsedUrl);
        } catch (error) {
          reject(new Error(`invalid redirect from ${url}: ${error.message}`));
          return;
        }
        if (parsedUrl.protocol === "https:" && next.protocol !== "https:") {
          reject(new Error(`refusing a redirect from https to ${next.protocol} while downloading ${url}`));
          return;
        }
        request(next.toString(), onResponse, redirects + 1).then(resolve, reject);
        return;
      }
      if (status !== 200) {
        response.resume();
        const error = new Error(`download failed with HTTP ${status} for ${url}`);
        error.transient = status === 429 || status >= 500;
        reject(error);
        return;
      }
      onResponse(response).then(resolve, reject);
    });
    req.setTimeout(requestTimeoutMs, () => {
      req.destroy(Object.assign(new Error(`timed out after ${requestTimeoutMs / 1000}s downloading ${url}`), { transient: true }));
    });
    req.once("error", reject);
  });
}

async function withRetries(task) {
  for (let attempt = 1; ; attempt += 1) {
    try {
      return await task();
    } catch (error) {
      if (attempt >= attempts || !retryable(error)) {
        throw error;
      }
      await pause(500 * 2 ** (attempt - 1));
    }
  }
}

function download(url, destination) {
  return withRetries(() =>
    request(
      url,
      (response) =>
        new Promise((resolve, reject) => {
          pipeline(response, fs.createWriteStream(destination, { mode: 0o600 }), (error) => (error ? reject(error) : resolve()));
        }),
    ),
  );
}

function downloadText(url) {
  return withRetries(() =>
    request(
      url,
      (response) =>
        new Promise((resolve, reject) => {
          const chunks = [];
          let size = 0;
          response.on("data", (chunk) => {
            size += chunk.length;
            if (size > maxTextBytes) {
              response.destroy(new Error(`${url} is larger than ${maxTextBytes} bytes`));
              return;
            }
            chunks.push(chunk);
          });
          response.once("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
          response.once("error", reject);
        }),
    ),
  );
}

async function releaseChecksum(assetName) {
  const sums = await downloadText(releaseAssetUrl("SHA256SUMS"));
  for (const line of sums.split(/\r?\n/)) {
    const [hash, name] = line.trim().split(/\s+\*?/);
    if (name === assetName && /^[0-9a-f]{64}$/i.test(hash)) {
      return hash.toLowerCase();
    }
  }
  throw new Error(`SHA256SUMS for v${packageManifest.version} has no entry for ${assetName}`);
}

function verifyChecksum(filePath, expected, label) {
  const actual = crypto.createHash("sha256").update(fs.readFileSync(filePath)).digest("hex");
  if (actual !== expected.toLowerCase()) {
    throw new Error(`checksum mismatch for ${label}: expected ${expected}, got ${actual}`);
  }
}

function isGzip(buffer) {
  return buffer.length > 2 && buffer[0] === 0x1f && buffer[1] === 0x8b;
}

function tarString(block, start, length) {
  const field = block.subarray(start, start + length);
  const end = field.indexOf(0);
  return field.subarray(0, end === -1 ? field.length : end).toString("utf8");
}

function tarOctal(header, start, length, what) {
  const text = tarString(header, start, length).trim();
  if (!/^[0-7]*$/.test(text)) {
    throw new Error(`the archive is malformed (${what})`);
  }
  return text === "" ? 0 : parseInt(text, 8);
}

function checkTarHeader(header) {
  const stored = tarOctal(header, 148, 8, "checksum");
  let sum = 0;
  for (let i = 0; i < 512; i += 1) {
    sum += i >= 148 && i < 156 ? 32 : header[i];
  }
  if (sum !== stored) {
    throw new Error("the archive is malformed (header checksum)");
  }
  if (header.subarray(257, 262).toString("latin1") !== "ustar") {
    throw new Error("the archive is not in ustar format");
  }
}

function binaryFromTar(tar, matches, description) {
  let offset = 0;
  while (offset + 512 <= tar.length) {
    const header = tar.subarray(offset, offset + 512);
    if (header.every((byte) => byte === 0)) {
      break;
    }
    checkTarHeader(header);
    const prefix = tarString(header, 345, 155);
    const name = (prefix ? `${prefix}/` : "") + tarString(header, 0, 100);
    const size = tarOctal(header, 124, 12, "size");
    const type = String.fromCharCode(header[156] || 48);
    const body = offset + 512;
    if (body + size > tar.length) {
      throw new Error("the archive is truncated");
    }
    if (type === "L" || type === "K") {
      throw new Error("the archive uses GNU long names, which are not supported");
    }
    if ((type === "x" || type === "g") && /(^|\n)\d+ (path|size)=/.test(tar.subarray(body, body + size).toString("utf8"))) {
      throw new Error("the archive uses pax path or size overrides, which are not supported");
    }
    if (type === "0" && matches(name)) {
      return tar.subarray(body, body + size);
    }
    offset = body + Math.ceil(size / 512) * 512;
  }
  throw new Error(`the archive has no ${description}`);
}

function extractBinary(downloaded, stem) {
  const raw = fs.readFileSync(downloaded);
  if (!isGzip(raw)) {
    return raw;
  }
  const tar = zlib.gunzipSync(raw, { maxOutputLength: maxUnpackedBytes });
  if (stem) {
    return binaryFromTar(tar, (name) => name.replace(/^\.\//, "") === `${stem}/${nativeBinary}`, `${stem}/${nativeBinary}`);
  }
  return binaryFromTar(tar, (name) => path.posix.basename(name) === nativeBinary, nativeBinary);
}

function smokeTest(file) {
  try {
    execFileSync(file, ["--version"], { stdio: "ignore", timeout: 15_000 });
  } catch (error) {
    const reason = unusable.includes(error.code) ? " (is that directory mounted noexec?)" : "";
    const failure = new Error(`the installed binary does not run${reason}: ${error.message.split("\n")[0]}`);
    failure.code = unusable.includes(error.code) ? error.code : undefined;
    throw failure;
  }
}

async function installAt(binaryPath, label, expectedSha256, stem, fetchTo) {
  fs.mkdirSync(path.dirname(binaryPath), { recursive: true });
  fs.accessSync(path.dirname(binaryPath), fs.constants.W_OK);
  const downloaded = `${binaryPath}.${process.pid}.download`;
  const staged = `${binaryPath}.${process.pid}.tmp`;
  partialFiles = [downloaded, staged];
  try {
    await fetchTo(downloaded);
    if (expectedSha256) {
      verifyChecksum(downloaded, expectedSha256, label);
    }
    fs.writeFileSync(staged, extractBinary(downloaded, stem), { mode: 0o755 });
    fs.chmodSync(staged, 0o755);
    smokeTest(staged);
    fs.renameSync(staged, binaryPath);
  } finally {
    removePartialFiles();
  }
}

async function installAnywhere(label, expectedSha256, stem, fetchTo) {
  let lastError = null;
  for (const candidate of binaryLocations) {
    try {
      await installAt(candidate, label, expectedSha256, stem, fetchTo);
      return candidate;
    } catch (error) {
      if (!unusable.includes(error.code)) {
        throw error;
      }
      lastError = error;
    }
  }
  throw new Error(`no usable location for the binary (${binaryLocations.join(", ")}): ${lastError.message}`);
}

function localPathFromOverride(value) {
  if (value.startsWith("file:")) {
    return fileURLToPath(new URL(value));
  }
  if (!/^[a-z][a-z\d+.-]*:\/\//i.test(value)) {
    const candidate = path.resolve(value);
    if (fs.existsSync(candidate)) {
      return candidate;
    }
  }
  return null;
}

async function main() {
  const override = process.env.LOKER_BINARY_URL;
  const overrideSha256 = process.env.LOKER_BINARY_SHA256;

  if (!override && fs.existsSync(path.join(packageRoot, "Cargo.toml"))) {
    console.log(`${packageName}: source checkout; not downloading a binary (set LOKER_BINARY_URL to install one)`);
    return;
  }
  if (overrideSha256 && !/^[0-9a-f]{64}$/i.test(overrideSha256)) {
    throw new Error("LOKER_BINARY_SHA256 must be 64 hexadecimal characters");
  }

  if (override) {
    const localPath = localPathFromOverride(override);
    if (localPath) {
      if (!fs.statSync(localPath).isFile()) {
        throw new Error(`local binary is not a file: ${localPath}`);
      }
      const installedAt = await installAnywhere(localPath, overrideSha256, "", async (to) => fs.copyFileSync(localPath, to));
      console.log(`${packageName}: installed the local binary ${localPath} at ${installedAt}`);
      return;
    }
    console.log(`${packageName}: downloading from LOKER_BINARY_URL (${override})`);
    const installedAt = await installAnywhere(override, overrideSha256, "", (to) => download(override, to));
    console.log(`${packageName}: installed the binary at ${installedAt}`);
    return;
  }

  const triple = currentTriple();
  const stem = `${nativeBinary}-${triple}`;
  const asset = `${stem}.tar.gz`;
  const source = releaseAssetUrl(asset);
  console.log(`${packageName}: downloading ${asset} from ${source}`);
  const expected = await releaseChecksum(asset);
  const installedAt = await installAnywhere(source, expected, stem, (to) => download(source, to));
  console.log(`${packageName}: installed the binary at ${installedAt}`);
}

module.exports = { binaryLocations, packageName };

if (require.main === module) {
  for (const [signal, number] of [["SIGTERM", 15], ["SIGHUP", 1], ["SIGINT", 2]]) {
    process.on(signal, () => {
      removePartialFiles();
      process.exit(128 + number);
    });
  }
  main().catch((error) => {
    removePartialFiles();
    console.error(`${packageName}: ${error.message}`);
    process.exit(1);
  });
}
