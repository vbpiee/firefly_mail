interface QRCodeResult {
  data: string;
}

declare function jsQR(
  data: Uint8ClampedArray,
  width: number,
  height: number,
  options?: { inversionAttempts?: 'dontInvert' | 'onlyInvert' | 'attemptBoth' | 'invertFirst' }
): QRCodeResult | null;

export default jsQR;
