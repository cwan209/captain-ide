// The release signature in OpenSSH's SSHSIG format (PROTOCOL.sshsig), so install.sh can check a
// tarball with the `ssh-keygen -Y verify` every Mac and Linux box ships, instead of downloading a
// Node only to verify. Same offline Ed25519 key as the raw `.sig` (TECH_DESIGN §7.8): only the
// envelope differs, and install.sh derives the SSH public key from the SPKI key it pins.
import { createHash, createPublicKey, sign, type KeyObject } from 'node:crypto';

/** ssh-keygen's -n and -I; both sides must agree, and a signature for another namespace fails. */
export const SSHSIG_NAMESPACE = 'captain-release';
export const SSHSIG_IDENTITY = 'captain-release';

const ED25519_SPKI_PREFIX = Buffer.from('302a300506032b6570032100', 'hex');

function sshString(b: Buffer | string): Buffer {
  const body = typeof b === 'string' ? Buffer.from(b, 'utf8') : b;
  const len = Buffer.alloc(4);
  len.writeUInt32BE(body.length);
  return Buffer.concat([len, body]);
}

/** The `ssh-ed25519` wire blob of a public key given as SPKI DER base64 (install.sh's PUBKEY). */
export function sshPublicKeyBlob(spkiBase64: string): Buffer {
  const der = Buffer.from(spkiBase64, 'base64');
  if (der.length !== 44 || !der.subarray(0, 12).equals(ED25519_SPKI_PREFIX))
    throw new Error('not an Ed25519 SPKI public key');
  return Buffer.concat([sshString('ssh-ed25519'), sshString(der.subarray(12))]);
}

/** `ssh-ed25519 AAAA…`, the form an allowed_signers line takes. */
export function sshPublicKey(spkiBase64: string): string {
  return `ssh-ed25519 ${sshPublicKeyBlob(spkiBase64).toString('base64')}`;
}

/** An armored SSH signature over `data`, as `ssh-keygen -Y sign -n captain-release` writes it. */
export function sshsig(privateKey: KeyObject, data: Buffer): string {
  const spki = createPublicKey(privateKey)
    .export({ type: 'spki', format: 'der' })
    .toString('base64');
  const hashAlg = 'sha512';
  const signed = Buffer.concat([
    Buffer.from('SSHSIG'),
    sshString(SSHSIG_NAMESPACE),
    sshString(''),
    sshString(hashAlg),
    sshString(createHash(hashAlg).update(data).digest()),
  ]);
  const raw = sign(null, signed, privateKey);
  const version = Buffer.alloc(4);
  version.writeUInt32BE(1);
  const blob = Buffer.concat([
    Buffer.from('SSHSIG'),
    version,
    sshString(sshPublicKeyBlob(spki)),
    sshString(SSHSIG_NAMESPACE),
    sshString(''),
    sshString(hashAlg),
    sshString(Buffer.concat([sshString('ssh-ed25519'), sshString(raw)])),
  ]);
  const b64 = blob.toString('base64').match(/.{1,70}/g) ?? [];
  return `-----BEGIN SSH SIGNATURE-----\n${b64.join('\n')}\n-----END SSH SIGNATURE-----\n`;
}
