import jsQR from './vendor/jsQR.js';

function readAsDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result || ''));
    reader.onerror = () => reject(new Error('无法读取图片文件'));
    reader.readAsDataURL(file);
  });
}

function loadImage(src: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error('无法解析图片内容'));
    img.src = src;
  });
}

function decodeCanvas(source: CanvasImageSource, width: number, height: number): string {
  const scale = Math.min(1, 1920 / Math.max(width, height));
  const canvas = document.createElement('canvas');
  canvas.width = Math.max(1, Math.round(width * scale));
  canvas.height = Math.max(1, Math.round(height * scale));
  const context = canvas.getContext('2d');
  if (!context) {
    throw new Error('浏览器画布不可用');
  }
  context.drawImage(source, 0, 0, canvas.width, canvas.height);
  const pixels = context.getImageData(0, 0, canvas.width, canvas.height);
  const found = jsQR(pixels.data, canvas.width, canvas.height);
  if (!found || !found.data.trim()) {
    throw new Error('图片中未识别到有效的二维码');
  }
  return found.data.trim();
}

export async function scanQrFromFile(file: File): Promise<string> {
  if (typeof createImageBitmap === 'function') {
    try {
      const bitmap = await createImageBitmap(file);
      try {
        return decodeCanvas(bitmap, bitmap.width, bitmap.height);
      } finally {
        bitmap.close();
      }
    } catch {
      // Fallback to FileReader + data URL (compatible with strict img-src 'self' data: CSP)
    }
  }
  const dataUrl = await readAsDataUrl(file);
  const img = await loadImage(dataUrl);
  return decodeCanvas(img, img.naturalWidth || img.width, img.naturalHeight || img.height);
}
