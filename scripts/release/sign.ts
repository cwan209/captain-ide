// Offline Ed25519 signing for release tarballs (TECH_DESIGN §7.8). The private key never enters
// the repository or CI: it lives on the machine Luke signs on, readable only by him.
//
//   node scripts/release/sign.ts keygen [--key <path>]     # once; prints the public key for install.sh
//   node scripts/release/sign.ts sign <file> [--key <path>] # writes <file>.sig
//   node scripts/release/sign.ts verify <file> --pub <base64>
//
// Signature format: base64 of the raw 64-byte Ed25519 signature over the file's bytes. Public key:
// base64 of its SPKI DER, the form install.sh embeds and hands to Node's crypto.verify.
import { createPrivateKey, createPublicKey, generateKeyPairSync, sign, verify } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { dirname } from 'node:path';
import { parseArgs } from 'node:util';

const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: {
    key: { type: 'string', default: `${homedir()}/.captain-release/signing-key.pem` },
    pub: { type: 'string' },
  },
});
const [cmd, file] = positionals;
const out = (s: string) => process.stdout.write(`${s}\n`);

function publicKeyBase64(pem: string): string {
  return createPublicKey(createPrivateKey(pem))
    .export({ type: 'spki', format: 'der' })
    .toString('base64');
}

switch (cmd) {
  case 'keygen': {
    if (existsSync(values.key))
      throw new Error(`${values.key} exists; refusing to overwrite a key`);
    const { privateKey } = generateKeyPairSync('ed25519');
    mkdirSync(dirname(values.key), { recursive: true, mode: 0o700 });
    const pem = privateKey.export({ type: 'pkcs8', format: 'pem' }).toString();
    writeFileSync(values.key, pem, { mode: 0o600, flag: 'wx' });
    out(`private key: ${values.key} (keep it off GitHub and CI; back it up offline)`);
    out(`public key for scripts/install.sh: ${publicKeyBase64(pem)}`);
    break;
  }
  case 'sign': {
    if (file === undefined) throw new Error('sign <file>');
    const key = createPrivateKey(readFileSync(values.key, 'utf8'));
    const sig = sign(null, readFileSync(file), key).toString('base64');
    writeFileSync(`${file}.sig`, `${sig}\n`);
    out(`${file}.sig`);
    break;
  }
  case 'verify': {
    if (file === undefined || values.pub === undefined)
      throw new Error('verify <file> --pub <b64>');
    const pub = createPublicKey({
      key: Buffer.from(values.pub, 'base64'),
      format: 'der',
      type: 'spki',
    });
    const ok = verify(
      null,
      readFileSync(file),
      pub,
      Buffer.from(readFileSync(`${file}.sig`, 'utf8').trim(), 'base64'),
    );
    out(ok ? 'signature OK' : 'signature BAD');
    process.exitCode = ok ? 0 : 1;
    break;
  }
  case undefined:
  default:
    out('usage: sign.ts keygen | sign <file> | verify <file> --pub <base64>');
    process.exitCode = 2;
}
