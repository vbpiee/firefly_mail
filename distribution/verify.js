import jsQR from 'jsqr';
import QRCode from 'qrcode';

const encode = new TextEncoder();
const prefix = 'FFCARD://';
const alphabet = '0123456789ABCDEFGHJKMNPQRSTVWXYZ';
const first = '春夏秋冬晨暮晴霜星月云雪风雨山海';
const second = '灯舟竹石茶泉松桥帆羽叶花林钟铃谷';

const byId = id => document.getElementById(id);
const hex = bytes => Array.from(bytes, b => b.toString(16).padStart(2, '0')).join('');
async function digest(label, ...inputs) {
  const tag = encode.encode(label);
  const bytes = new Uint8Array(tag.length + inputs.reduce((sum, input) => sum + input.length, 0));
  bytes.set(tag);
  let offset = tag.length;
  for (const input of inputs) {
    bytes.set(input, offset);
    offset += input.length;
  }
  return new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));
}
function decode(value) {
  if (!/^[A-Za-z0-9_-]+$/.test(value)) throw new Error('Base64url 格式错误');
  return Uint8Array.from(atob(value.replace(/-/g, '+').replace(/_/g, '/')), c => c.charCodeAt(0));
}
function confirmation(hash) {
  let result = '';
  for (let i = 0; i < 100; i += 5) {
    let part = 0;
    for (let bit = i; bit < i + 5; bit++) part = (part << 1) | ((hash[bit >> 3] >> (7 - (bit & 7))) & 1);
    result += alphabet[part];
  }
  return 'VRF-' + result.match(/.{4}/g).join('-');
}
let operation = 0;
async function verify(text) {
  const current = ++operation;
  byId('result').hidden = true;
  byId('error').textContent = '';
  try {
    text = text.trim();
    if (!text.startsWith(prefix) || text.length > 2048) throw new Error('请输入完整的 FFCARD 名片');
    const card = JSON.parse(new TextDecoder('utf-8', {fatal:true}).decode(decode(text.slice(prefix.length))));
    const keys = ['ed25519_pk','nickname','v','x25519_pk'];
    if (Object.keys(card).sort().join(',') !== keys.join(',') || card.v !== 31 || typeof card.nickname !== 'string') throw new Error('不支持的名片格式');
    const ed = decode(card.ed25519_pk), x = decode(card.x25519_pk);
    if (ed.length !== 32 || x.length !== 32) throw new Error('公钥长度错误');
    const fp = await digest('FF_PK_V3', ed, x);
    const short = hex(fp.slice(0,4)).toUpperCase();
    const code = confirmation(await digest('FF_VERIFY31\0', fp));
    const qr = await QRCode.toDataURL(text, {width: 256, margin: 3});
    if (current !== operation) return;
    byId('name').textContent = card.nickname;
    byId('fingerprint').textContent = hex(fp);
    byId('short').textContent = 'FH-' + short.slice(0,4) + '-' + short.slice(4);
    byId('words').textContent = Array.from(fp.slice(4,8), b => first[b >> 4] + second[b & 15]).join(' · ');
    byId('code').textContent = code;
    byId('qr').src = qr;
    byId('result').hidden = false;
  } catch(e) {
    if (current === operation) byId('error').textContent = String(e.message || e);
  }
}
byId('form').addEventListener('submit', event => {
  event.preventDefault();
  verify(byId('card').value);
});
byId('photo').addEventListener('change', async event => {
  const file = event.target.files[0];
  if (!file) return;
  const current = ++operation;
  byId('result').hidden = true;
  byId('error').textContent = '';
  try {
    const photo = await createImageBitmap(file);
    const scale = Math.min(1, 1920 / Math.max(photo.width, photo.height));
    const canvas = document.createElement('canvas');
    canvas.width = Math.max(1, Math.round(photo.width * scale));
    canvas.height = Math.max(1, Math.round(photo.height * scale));
    const context = canvas.getContext('2d');
    context.drawImage(photo, 0, 0, canvas.width, canvas.height);
    photo.close();
    const pixels = context.getImageData(0, 0, canvas.width, canvas.height);
    const found = jsQR(pixels.data, canvas.width, canvas.height);
    if (current !== operation) return;
    if (!found) throw new Error('图片中未找到可读的二维码');
    byId('card').value = found.data;
    await verify(found.data);
  } catch(e) {
    if (current === operation) byId('error').textContent = String(e.message || e);
  } finally {
    event.target.value = '';
  }
});
