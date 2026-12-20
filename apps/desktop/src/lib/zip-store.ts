/** Empaqueta texto en un ZIP sin compresión, con CRC32 y nombres UTF-8. */
export function serializeStoredZip(files: [string, string | Uint8Array][]): Uint8Array {
  const encoder = new TextEncoder();
  const crc32 = (bytes: Uint8Array) => {
    let crc = 0xffffffff;
    for (const byte of bytes) { crc ^= byte; for (let bit = 0; bit < 8; bit += 1) crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0); }
    return (crc ^ 0xffffffff) >>> 0;
  };
  const chunks: Uint8Array[] = []; const central: Uint8Array[] = []; let offset = 0;
  const put16 = (view: DataView, at: number, value: number) => view.setUint16(at, value, true);
  const put32 = (view: DataView, at: number, value: number) => view.setUint32(at, value, true);
  for (const [name, content] of files) {
    const filename = encoder.encode(name); const data = typeof content === 'string' ? encoder.encode(content) : content; const crc = crc32(data);
    const local = new Uint8Array(30 + filename.length); const lv = new DataView(local.buffer);
    put32(lv, 0, 0x04034b50); put16(lv, 4, 20); put16(lv, 6, 0x0800); put32(lv, 14, crc); put32(lv, 18, data.length); put32(lv, 22, data.length); put16(lv, 26, filename.length); local.set(filename, 30);
    chunks.push(local, data);
    const dir = new Uint8Array(46 + filename.length); const dv = new DataView(dir.buffer);
    put32(dv, 0, 0x02014b50); put16(dv, 4, 20); put16(dv, 6, 20); put16(dv, 8, 0x0800); put32(dv, 16, crc); put32(dv, 20, data.length); put32(dv, 24, data.length); put16(dv, 28, filename.length); put32(dv, 42, offset); dir.set(filename, 46); central.push(dir);
    offset += local.length + data.length;
  }
  const centralSize = central.reduce((sum, item) => sum + item.length, 0);
  const end = new Uint8Array(22); const ev = new DataView(end.buffer); put32(ev, 0, 0x06054b50); put16(ev, 8, files.length); put16(ev, 10, files.length); put32(ev, 12, centralSize); put32(ev, 16, offset);
  const result = new Uint8Array(offset + centralSize + end.length); let cursor = 0;
  for (const part of [...chunks, ...central, end]) { result.set(part, cursor); cursor += part.length; }
  return result;
}
