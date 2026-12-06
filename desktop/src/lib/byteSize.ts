/** Sizes in the recorder, with one decimal above bytes. */
export function formatRecordingBytes(bytes: number | null): string {
  if (bytes === null || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB"];
  let unit = 0;
  let value = bytes;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit++;
  }
  if (unit > 0 && value.toFixed(1) === "1024.0" && unit < units.length - 1) {
    value /= 1024;
    unit++;
  }
  return `${value.toFixed(unit === 0 ? 0 : 1)} ${units[unit]}`;
}

/** Image sizes in the clipboard picker. */
export function formatClipboardImageBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const kb = bytes / 1024;
  if (Math.round(kb) < 1024) return `${Math.round(kb)} KB`;
  const mb = kb / 1024;
  if (Number(mb.toFixed(1)) < 1024) return `${mb.toFixed(1)} MB`;
  return `${(mb / 1024).toFixed(1)} GB`;
}

/** Decimal sizes used by the Local recordings panel. */
export function localRecordingSize(bytes: number): { unit: "KB" | "MB" | "GB"; size: string | number } {
  if (bytes >= 1e9 || Math.round(bytes / 1e6) >= 1000) {
    return { unit: "GB", size: (bytes / 1e9).toFixed(1) };
  }
  if (bytes >= 1e6 || Math.round(bytes / 1e3) >= 1000) {
    return { unit: "MB", size: Math.round(bytes / 1e6) };
  }
  return { unit: "KB", size: Math.max(1, Math.round(bytes / 1e3)) };
}

export function formatLocalRecordingBytes(bytes: number): string {
  const { size, unit } = localRecordingSize(bytes);
  return `${size} ${unit}`;
}
