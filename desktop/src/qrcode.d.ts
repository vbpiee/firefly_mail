declare module 'qrcode' {
  const QRCode: { toDataURL(text:string,options:{width:number}):Promise<string> };
  export default QRCode;
}
