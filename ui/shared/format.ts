export function size(value: number | string | bigint | null | undefined, precision = 1): string {
  if (value === null || value === undefined) return '—';
  let amount = Number(value);
  if (!Number.isFinite(amount)) return '—';
  const units = ['B', 'KB', 'MB', 'GB', 'TB', 'PB', 'EB'];
  let unit = 0;
  while (amount >= 1000 && unit < units.length - 1) {
    amount /= 1000;
    unit++;
  }
  return amount.toLocaleString('zh-CN', { maximumFractionDigits: unit ? precision : 0 }) + ' ' + units[unit];
}

export const number = (value: number, digits = 0) => Number.isFinite(value)
  ? value.toLocaleString('zh-CN', { maximumFractionDigits: digits }) : '—';
export const percent = (value: number) => Number.isFinite(value) ? number(value) + '%' : '—';
