type Run = { exitCode: number; stdout: string; stderr: string }

/** "0.19.2" -> [0, 19, 2]; anything unreadable sorts lowest. */
function versionOf(text: string): number[] {
  const m = /(\d+)\.(\d+)\.(\d+)/.exec(text)
  return m ? [Number(m[1]), Number(m[2]), Number(m[3])] : [0, 0, 0]
}

export function isOlder(version: string, than: string): boolean {
  const a = versionOf(version)
  const b = versionOf(than)
  for (let i = 0; i < 3; i++) {
    const x = a[i] ?? 0
    const y = b[i] ?? 0
    if (x !== y) return x < y
  }
  return false
}

/**
 * Splits the configured command into arguments. Single or double quotes keep a
 * path with spaces together; backslashes stay literal, as in Windows paths.
 */
export function splitCommand(command: string): string[] {
  const args: string[] = []
  let current = ''
  let quote: '"' | "'" | null = null
  let started = false
  for (const ch of command) {
    if (quote) {
      if (ch === quote) quote = null
      else current += ch
    } else if (ch === '"' || ch === "'") {
      quote = ch
      started = true
    } else if (/\s/.test(ch)) {
      if (started) args.push(current)
      current = ''
      started = false
    } else {
      current += ch
      started = true
    }
  }
  if (started) args.push(current)
  return args
}

/**
 * The CLI's JSON object and its error text. A failed take still prints JSON
 * (exit 1 with a Partial AREC path), so the JSON is read whatever the exit code.
 */
export function parse(run: Run): { json: Record<string, unknown> | null; error: string } {
  const text = run.stdout.trim()
  const start = text.indexOf('{')
  let json: Record<string, unknown> | null = null
  if (start !== -1) {
    try {
      json = JSON.parse(text.slice(start)) as Record<string, unknown>
    } catch {
      json = null
    }
  }
  if (run.exitCode === 0 && json) return { json, error: '' }
  const said = typeof json?.error === 'string' ? json.error : typeof json?.message === 'string' ? json.message : ''
  const lines = (json ? run.stderr : `${run.stderr}\n${run.stdout}`).split('\n').map(l => l.trim()).filter(Boolean)
  const line = said || (lines.find(l => /^error:/i.test(l)) ?? lines.at(-1) ?? 'clipy failed')
  return { json, error: line.replace(/^error:\s*/i, '') }
}

/** The share id in an uploaded take's stop output (`id`, else the end of `shareUrl`). */
export function uploadedId(json: Record<string, unknown> | null): string {
  if (typeof json?.id === 'string' && json.id) return json.id
  const url = typeof json?.shareUrl === 'string' ? json.shareUrl : ''
  return /\/video\/([A-Za-z0-9_-]+)/.exec(url)?.[1] ?? ''
}

export function clock(seconds: number): string {
  const m = Math.floor(seconds / 60)
  const s = seconds % 60
  return `${m}:${String(s).padStart(2, '0')}`
}
