#!/usr/bin/env node
"use strict";

const fs = require("node:fs");
const path = require("node:path");
const { spawn } = require("node:child_process");

const installer = path.join(__dirname, "install.js");
const { binaryLocations, packageName } = require(installer);

function runnable(candidate) {
  try {
    fs.accessSync(candidate, fs.constants.X_OK);
    return fs.statSync(candidate).isFile();
  } catch {
    return false;
  }
}

const findBinary = () => binaryLocations.find(runnable);

let child = null;
let stoppedBy = null;
let installing = false;

for (const signal of ["SIGTERM", "SIGHUP"]) {
  process.on(signal, () => {
    stoppedBy = signal;
    if (child) {
      child.kill(signal);
    } else {
      process.exit(1);
    }
  });
}
process.on("SIGINT", () => {
  if (installing) {
    stoppedBy = "SIGINT";
  }
  if (child && (installing || !process.stdin.isTTY)) {
    child.kill("SIGINT");
  }
});

function exitLike(code, signal) {
  if (signal) {
    process.removeAllListeners(signal);
    process.kill(process.pid, signal);
    return;
  }
  process.exit(code === null ? 1 : code);
}

function run(binaryPath) {
  child = spawn(binaryPath, process.argv.slice(2), { stdio: "inherit" });
  child.once("error", (error) => {
    console.error(`${packageName}: failed to start ${binaryPath}: ${error.message}`);
    process.exit(1);
  });
  child.once("exit", exitLike);
}

function installThenRun() {
  console.error(`${packageName}: binary not installed yet; installing it now`);
  installing = true;
  const installLogOnStderr = ["ignore", 2, 2];
  child = spawn(process.execPath, [installer], { stdio: installLogOnStderr });
  child.once("error", (error) => {
    console.error(`${packageName}: failed to run the installer: ${error.message}`);
    process.exit(1);
  });
  child.once("exit", (code, signal) => {
    child = null;
    installing = false;
    if (signal || stoppedBy) {
      exitLike(code, signal || stoppedBy);
      return;
    }
    if (code !== 0) {
      process.exit(code === null ? 1 : code);
    }
    const binaryPath = findBinary();
    if (!binaryPath) {
      console.error(`${packageName}: no binary at ${binaryLocations.join(" or ")}`);
      console.error(`${packageName}: run it again, or set LOKER_BINARY_URL to a local binary or archive`);
      process.exit(1);
    }
    run(binaryPath);
  });
}

const installed = findBinary();
if (installed) {
  run(installed);
} else {
  installThenRun();
}
