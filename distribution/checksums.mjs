import {createHash, createPrivateKey, createPublicKey, sign, verify} from 'node:crypto';
import {createReadStream} from 'node:fs';
import {readFile, writeFile} from 'node:fs/promises';
import {join} from 'node:path';

const [directory, keyFile, ...names] = process.argv.slice(2);
if (!directory || !keyFile || !names.length || names.some(n => !/^[\w.-]+$/.test(n))) {
  throw new Error('Usage: node distribution/checksums.mjs DIRECTORY ED25519_PRIVATE_KEY FILE...');
}
const key = createPrivateKey(await readFile(keyFile));
if (key.asymmetricKeyType !== 'ed25519') throw new Error('Expected an Ed25519 key');
const publicKey = createPublicKey(key);
const lines = [];
for (const name of names.sort()) {
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(join(directory, name))) hash.update(chunk);
  lines.push(hash.digest('hex') + '  ' + name);
}
const manifest = Buffer.from(lines.join('\n') + '\n');
const signature = sign(null, manifest, key);
if (!verify(null, manifest, publicKey, signature)) throw new Error('Signature self-check failed');
await writeFile(join(directory, 'SHA256SUMS.txt'), manifest);
await writeFile(join(directory, 'SHA256SUMS.sig'), signature);
await writeFile(join(directory, 'publisher.pem'), publicKey.export({type:'spki',format:'pem'}));
console.log(createHash('sha256').update(publicKey.export({type:'spki',format:'der'})).digest('hex'));
