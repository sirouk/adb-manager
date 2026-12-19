#!/usr/bin/env node
// Verifies a Tauri/minisign release signature against the committed public key.
// Usage: node scripts/verify-release.mjs <file> [file.sig]
//        node scripts/verify-release.mjs --check-key
// No dependencies: uses Node's built-in Ed25519 (crypto).

import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const pubFile = path.join(root, 'signing', 'adb-manager.pub');

const pubEncoded = fs.readFileSync(pubFile, 'utf8').trim();
const pubText = Buffer.from(pubEncoded, 'base64').toString('utf8').trim().split('\n');
if (pubText.length < 2 || !pubText[1]) {
  console.error('signing/adb-manager.pub is malformed');
  process.exit(2);
}
const pubRaw = Buffer.from(pubText[1], 'base64');
const alg = pubRaw.subarray(0, 2).toString('latin1');
const keyId = pubRaw.subarray(2, 10);
const edPub = pubRaw.subarray(10);
const keyObj = crypto.createPublicKey({
  key: Buffer.concat([Buffer.from('302a300506032b6570032100', 'hex'), edPub]),
  format: 'der',
  type: 'spki',
});

function fingerprint() {
  return crypto.createHash('sha256').update(edPub).digest('hex').match(/.{1,4}/g).join(':');
}

const args = process.argv.slice(2);
if (args[0] === '--check-key' || args.length === 0) {
  console.log(`Release signing key ID: ${keyId.toString('hex')}`);
  console.log(`Ed25519 public key:      ${edPub.toString('base64')}`);
  console.log(`Public key comment:      ${pubText[0]}`);
  console.log(`SHA-256 fingerprint:     ${fingerprint()}`);
  console.log(`Signature algorithm:     ${alg}`);
  if (args.length === 0) {
    console.log('Usage: node scripts/verify-release.mjs <file> [file.sig]');
    process.exit(0);
  }
}

const file = args[0] === '--check-key' ? args[1] : args[0];
const sigFile = args[1] && args[0] === '--check-key' ? args[2] : args[1] || `${file}.sig`;
if (!file) {
  console.log('Usage: node scripts/verify-release.mjs <file> [file.sig]');
  process.exit(0);
}

let sigEncoded;
try {
  sigEncoded = fs.readFileSync(sigFile, 'utf8').trim();
} catch (e) {
  console.error(`Cannot read signature ${sigFile}: ${e.message}`);
  process.exit(1);
}
const lines = Buffer.from(sigEncoded, 'base64').toString('utf8').trim().split('\n');
if (lines.length < 2 || !lines[1]) {
  console.error('Signature file is malformed');
  process.exit(1);
}
const sigRaw = Buffer.from(lines[1], 'base64');
if (sigRaw.length !== 74) {
  console.error('Signature has an unexpected length');
  process.exit(1);
}
const sigAlg = sigRaw.subarray(0, 2).toString('latin1');
const sigKeyId = sigRaw.subarray(2, 10);
const sig = sigRaw.subarray(10);

function fail(msg) {
  console.error(`FAILED: ${msg}`);
  process.exit(1);
}

if (!sigKeyId.equals(keyId)) fail('signature was made with a different key ID');
if (sigAlg !== 'ED' && sigAlg !== 'Ed') fail(`unsupported signature algorithm ${sigAlg}`);

const data = fs.readFileSync(file);
const message = sigAlg === 'ED' ? crypto.createHash('blake2b512').update(data).digest() : data;
const primaryOk = crypto.verify(null, message, keyObj, sig);
if (!primaryOk) fail('file contents do not match the signature');

// Verify the trusted comment signature when present (minisign global signature).
const tcIndex = lines.findIndex((l) => l.startsWith('trusted comment: '));
let trustedLine = null;
if (tcIndex >= 0 && lines[tcIndex + 1]) {
  const tc = lines[tcIndex].slice('trusted comment: '.length);
  const globalSig = Buffer.from(lines[tcIndex + 1], 'base64');
  const commentOk =
    globalSig.length === 64 &&
    crypto.verify(null, Buffer.concat([sig, Buffer.from(tc, 'utf8')]), keyObj, globalSig);
  if (!commentOk) fail('trusted comment signature is invalid');
  trustedLine = tc;
}

console.log(`OK: ${file}`);
if (trustedLine) console.log(`    ${trustedLine.replace(/\t/g, '  ')}`);
console.log(`    key ${keyId.toString('hex')} · fingerprint ${fingerprint()}`);
