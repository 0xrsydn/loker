#!/usr/bin/env node
"use strict";

const crypto = require("node:crypto");
const fs = require("node:fs");
const http = require("node:http");
const https = require("node:https");
const os = require("node:os");
const path = require("node:path");
const { pipeline } = require("node:stream");
const { URL, fileURLToPath } = require("node:url");

const packageRoot = path.resolve(__dirname, "..");
const packageManifest = JSON.parse(fs.readFileSync(path.join(packageRoot, "package.json"), "utf8"));
const packageName = packageManifest.name;
const nativeBinary = "loker";
const githubRepository = "0xrsydn/loker";
const maxRedirects = 5;
const requestTimeoutMs = 60_000;
const unwritable = ["EACCES", "EPERM", "EROFS"];

const targets = {
  "linux/x64": "linux-x64",
  "linux/arm64": "linux-arm64",
  "darwin/arm64": "darwin-arm64",
  "darwin/x64": "darwin-x64",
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

function everyBinaryLocation() {
  const insidePackage = path.join(packageRoot, "bin", nativeBinary);
  const cacheRoot = absoluteCacheRoot();
  if (!cacheRoot) {
    return [insidePackage];
  }
  const perUser = path.join(cacheRoot, packageName, packageManifest.version, `${process.platform}-${process.arch}`, nativeBinary);
  return [insidePackage, perUser];
}

const binaryLocations = everyBinaryLocation();

function currentAsset() {
  const key = `${process.platform}/${process.arch}`;
  const label = targets[key];
  if (!label) {
    throw new Error(`unsupported platform ${key}; supported: ${Object.values(targets).join(", ")}. Build from source with cargo instead`);
  }
  return `${nativeBinary}-${label}`;
}

function releaseAssetUrl(assetName) {
  return `https://github.com/${githubRepository}/releases/download/v${packageManifest.version}/${assetName}`;
}

function firstWritableLocation() {
  for (const candidate of binaryLocations) {
    const directory = path.dirname(candidate);
    try {
      fs.mkdirSync(directory, { recursive: true });
      fs.accessSync(directory, fs.constants.W_OK);
      return candidate;
    } catch (error) {
      if (!unwritable.includes(error.code)) {
        throw error;
      }
    }
  }
  throw new Error(`no writable location for the binary: ${binaryLocations.join(", ")}`);
}

let partialDownload = null;

function removePartialDownload() {
  if (partialDownload && fs.existsSync(partialDownload)) {
    fs.unlinkSync(partialDownload);
  }
  partialDownload = null;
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
        request(new URL(response.headers.location, parsedUrl).toString(), onResponse, redirects + 1).then(resolve, reject);
        return;
      }
      if (status !== 200) {
        response.resume();
        reject(new Error(`download failed with HTTP ${status} for ${url}`));
        return;
      }
      onResponse(response).then(resolve, reject);
    });
    req.setTimeout(requestTimeoutMs, () => {
      req.destroy(new Error(`timed out after ${requestTimeoutMs / 1000}s downloading ${url}`));
    });
    req.once("error", reject);
  });
}

function download(url, destination) {
  return request(
    url,
    (response) =>
      new Promise((resolve, reject) => {
        pipeline(response, fs.createWriteStream(destination, { mode: 0o755 }), (error) => (error ? reject(error) : resolve()));
      }),
  );
}

function downloadText(url) {
  return request(
    url,
    (response) =>
      new Promise((resolve, reject) => {
        const chunks = [];
        response.on("data", (chunk) => chunks.push(chunk));
        response.once("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
        response.once("error", reject);
      }),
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

async function installVerified(binaryPath, label, expectedSha256, writeTo) {
  partialDownload = `${binaryPath}.${process.pid}.tmp`;
  try {
    await writeTo(partialDownload);
    if (expectedSha256) {
      verifyChecksum(partialDownload, expectedSha256, label);
    }
    fs.chmodSync(partialDownload, 0o755);
    fs.renameSync(partialDownload, binaryPath);
  } finally {
    removePartialDownload();
  }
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

  const asset = currentAsset();
  const binaryPath = firstWritableLocation();

  if (override) {
    const localPath = localPathFromOverride(override);
    if (localPath) {
      if (!fs.statSync(localPath).isFile()) {
        throw new Error(`local binary is not a file: ${localPath}`);
      }
      await installVerified(binaryPath, localPath, overrideSha256, async (to) => fs.copyFileSync(localPath, to));
      console.log(`${packageName}: installed the local binary ${localPath}`);
      return;
    }
    console.log(`${packageName}: downloading the binary from LOKER_BINARY_URL (${override})`);
    await installVerified(binaryPath, override, overrideSha256, (to) => download(override, to));
  } else {
    const source = releaseAssetUrl(asset);
    console.log(`${packageName}: downloading ${asset} from ${source}`);
    await installVerified(binaryPath, source, await releaseChecksum(asset), (to) => download(source, to));
  }
  console.log(`${packageName}: installed the binary at ${binaryPath}`);
}

module.exports = { binaryLocations };

if (require.main === module) {
  for (const [signal, number] of [["SIGTERM", 15], ["SIGHUP", 1], ["SIGINT", 2]]) {
    process.on(signal, () => {
      removePartialDownload();
      process.exit(128 + number);
    });
  }
  main().catch((error) => {
    console.error(`${packageName}: ${error.message}`);
    process.exit(1);
  });
}
