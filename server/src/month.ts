// TODO: the month boundary is the UTC calendar month until Aytu decides otherwise (plan section 36, point 2).
export function monthKey(now: number): string {
  return new Date(now).toISOString().slice(0, 7);
}

export function nextMonthSeconds(now: number): number {
  const d = new Date(now);
  return Math.floor(Date.UTC(d.getUTCFullYear(), d.getUTCMonth() + 1, 1) / 1000);
}
