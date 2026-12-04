export function findOverlapRows(before: ImageData, after: ImageData, stride = 1): number | null {
  if (!before.width || before.width !== after.width) return null;
  const { width } = before;
  const min = Math.max(10, Math.round(14 / stride));
  const max = Math.min(before.height, after.height);
  const choices = [];
  const columnStep = Math.max(1, Math.floor(width / 28));
  for (let overlap = min; overlap <= max; overlap++) {
    const step = Math.max(1, Math.floor(overlap / 20));
    let sum = 0, contrast = 0, count = 0, textured = 0;
    for (let y = 0; y < overlap; y += step) {
      const left = ((before.height - overlap + y) * width) * 4;
      const right = y * width * 4;
      for (let x = columnStep; x < width - columnStep; x += columnStep) {
        const a = left + 4 * x;
        const b = right + 4 * x;
        // Give text and image boundaries more influence than a flat document background.
        const difference = Math.abs(before.data[a] - after.data[b]) +
          Math.abs(before.data[a + 1] - after.data[b + 1]) + Math.abs(before.data[a + 2] - after.data[b + 2]);
        const edge = Math.max(Math.abs(before.data[a] - before.data[a - 4 * columnStep]),
          Math.abs(after.data[b] - after.data[b - 4 * columnStep]));
        sum += difference;
        count++;
        if (edge > 16) { contrast += difference; textured++; }
      }
    }
    if (textured > 8) choices.push({ overlap, score: (0.3 * sum / count + 0.7 * contrast / textured) / 3 });
  }
  choices.sort((a, b) => a.score - b.score || b.overlap - a.overlap);
  const best = choices[0];
  if (!best || best.score > 20) return null;
  const competitor = choices.find(choice => Math.abs(choice.overlap - best.overlap) > Math.max(2, stride));
  if (competitor && competitor.score < best.score + 4 && competitor.score < best.score * 1.25 + 1) return null;
  return best.overlap;
}
