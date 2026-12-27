/** Rectángulo entero que cubre todos los píxeles seleccionados. */
export function captureRectangle(x1: number, y1: number, x2: number, y2: number, width: number, height: number) {
  const left = Math.max(0, Math.min(width, Math.floor(Math.min(x1, x2))));
  const top = Math.max(0, Math.min(height, Math.floor(Math.min(y1, y2))));
  const right = Math.max(0, Math.min(width, Math.ceil(Math.max(x1, x2))));
  const bottom = Math.max(0, Math.min(height, Math.ceil(Math.max(y1, y2))));
  return { x: left, y: top, width: right - left, height: bottom - top };
}
