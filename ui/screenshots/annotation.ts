export interface Point { x: number; y: number }
export interface Rect extends Point { w: number; h: number }
export interface Mark {
  type: string;
  start: Point;
  end: Point;
  points: Point[];
  width: number;
  color: string;
  text?: string;
  number?: number;
}

const scratch = document.createElement('canvas');
const redact = scratch.getContext('2d');
export function box(mark: Mark): Rect {
  return {
    x: Math.round(Math.min(mark.start.x, mark.end.x)),
    y: Math.round(Math.min(mark.start.y, mark.end.y)),
    w: Math.round(Math.abs(mark.start.x - mark.end.x)),
    h: Math.round(Math.abs(mark.start.y - mark.end.y))
  };
}

function points(context: CanvasRenderingContext2D, coordinates: Point[]): void {
  context.beginPath();
  context.moveTo(coordinates[0].x, coordinates[0].y);
  for (const p of coordinates.slice(1)) context.lineTo(p.x, p.y);
  context.stroke();
}

export function dim(context: CanvasRenderingContext2D, rect: Rect, color: string): void {
  context.fillStyle = color;
  context.fillRect(0, 0, context.canvas.width, rect.y);
  context.fillRect(0, rect.y + rect.h, context.canvas.width, context.canvas.height - rect.y - rect.h);
  context.fillRect(0, rect.y, rect.x, rect.h);
  context.fillRect(rect.x + rect.w, rect.y, context.canvas.width - rect.x - rect.w, rect.h);
}

export function paint(context: CanvasRenderingContext2D, mark: Mark): void {
  if (mark.type === 'crop') return;
  const { start, end, width, color, type } = mark;
  const rect = box(mark);
  context.save();
  context.lineCap = context.lineJoin = 'round';
  context.strokeStyle = context.fillStyle = color;
  context.lineWidth = width;
  if (type === 'rect') context.strokeRect(rect.x, rect.y, rect.w, rect.h);
  if (type === 'ellipse' && rect.w && rect.h) {
    context.beginPath();
    context.ellipse(rect.x + rect.w / 2, rect.y + rect.h / 2, rect.w / 2, rect.h / 2, 0, 0, 2 * Math.PI);
    context.stroke();
  }
  if (type === 'pen') points(context, mark.points);
  if (type === 'arrow') {
    const direction = Math.atan2(end.y - start.y, end.x - start.x);
    const length = 11 + width * 2.5;
    const head = angle => ({ x: end.x - Math.cos(angle) * length, y: end.y - Math.sin(angle) * length });
    points(context, [start, end]);
    points(context, [head(direction - Math.PI / 6), end, head(direction + Math.PI / 6)]);
  }
  if (type === 'text') {
    const fontSize = 16 + 3 * width;
    context.font = '600 ' + fontSize + 'px -apple-system, sans-serif';
    mark.text.split('\n').forEach((line, index) => context.fillText(line, start.x, start.y + fontSize * (index + 1)));
  }
  if (type === 'step') {
    const radius = 11 + width;
    context.beginPath();
    context.arc(start.x, start.y, radius, 0, 2 * Math.PI);
    context.fill();
    context.fillStyle = '#ffffff';
    context.font = '700 ' + Math.round(radius * 1.15) + 'px -apple-system, sans-serif';
    context.textAlign = 'center';
    context.textBaseline = 'middle';
    context.fillText(String(mark.number), start.x, start.y);
  }
  if (type === 'spotlight' && rect.w && rect.h) {
    dim(context, rect, '#08121db8');
    context.strokeRect(rect.x, rect.y, rect.w, rect.h);
  }
  if (type === 'pixel' && rect.w && rect.h) {
    const block = 5 + width * 2;
    scratch.width = Math.max(1, Math.ceil(rect.w / block));
    scratch.height = Math.max(1, Math.ceil(rect.h / block));
    redact.drawImage(context.canvas, rect.x, rect.y, rect.w, rect.h, 0, 0, scratch.width, scratch.height);
    context.imageSmoothingEnabled = false;
    context.drawImage(scratch, rect.x, rect.y, rect.w, rect.h);
  }
  context.restore();
}
