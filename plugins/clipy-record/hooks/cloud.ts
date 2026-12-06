import type { EngineInterface } from 'claude-code'

import { CLIPY, isoFromHttpDate, newestOf, type CloudRecording } from './recording'
import { storedKey } from './signin'

export type { CloudRecording }
export { cloudPrompt, isNewer, isReadable, isoFromHttpDate, newestOf, ON_SCREEN_IS_EVIDENCE } from './recording'

type $ = EngineInterface

const UTM = 'utm_source=claude-code&utm_medium=plugin&utm_campaign=record-button-cloud'
/** Where a cloud session sends the person to record: their library, with New recording. */
export const RECORD_URL = `${CLIPY}/videos?${UTM}`

/**
 * Where the band records. `local`: this computer, through the Clipy app, and
 * the take stays here. `cloud`: the session runs off the person's computer, so
 * they record on theirs and Claude reads the share link. null: no band.
 */
export type Mode = 'local' | 'cloud' | null

export async function modeOf($: $): Promise<Mode> {
  const { platform, isHosted } = await $.session.info()
  const remote = await $.env.get('CLAUDE_CODE_REMOTE').catch(() => undefined)
  if (isHosted || remote === 'true') return 'cloud'
  return platform === 'macos' || platform === 'windows' ? 'local' : null
}

export type KeySource = 'env' | 'signin' | null

/** CLIPY_API_KEY in the environment wins; else the key the band signed in for. */
export async function keyFor($: $): Promise<{ key: string; source: KeySource }> {
  const env = ((await $.env.get('CLIPY_API_KEY').catch(() => undefined)) ?? '').trim()
  const saved = await storedKey($)
  // The band shares its own key as CLIPY_API_KEY, which still counts as the sign-in's.
  if (env && env !== saved) return { key: env, source: 'env' }
  return saved ? { key: saved, source: 'signin' } : { key: '', source: null }
}

export async function apiKey($: $): Promise<string> {
  return (await keyFor($)).key
}

/** `serverTime`: the response's Date header as ISO, on the same clock that stamps createdAt. */
export type Newest = {
  recording: CloudRecording | null
  error: string | null
  serverTime?: string | null
  /** Clipy refused the key itself (401 or 403). */
  refused?: boolean
}

function isApiError(text: string): boolean {
  try {
    return typeof (JSON.parse(text) as { error?: unknown }).error === 'string'
  } catch {
    return false
  }
}

/** The newest recording in the person's Clipy library, read with their API key. */
export async function fetchNewest($: $, key: string): Promise<Newest> {
  try {
    const r = await $.http.fetch(`${CLIPY}/api/v1/recordings?limit=1`, {
      headers: { Authorization: `Bearer ${key}`, Accept: 'application/json', 'User-Agent': 'clipy-record-plugin' },
    })
    // Only Clipy's own refusal counts: a 401, or a 403 carrying the API's JSON error.
    // A 403 page from a proxy or WAF must not wipe a good key.
    if (r.status === 401 || (r.status === 403 && isApiError(r.text))) {
      return {
        recording: null,
        refused: true,
        error: 'Clipy refused the key. Check it can read recordings, or sign in again.',
      }
    }
    if (!r.ok) return { recording: null, error: `Clipy did not answer (${r.status}). Try again in a moment.` }
    return { recording: newestOf(r.text), error: null, serverTime: isoFromHttpDate(r.headers.date) }
  } catch (e) {
    const why = e instanceof Error ? e.message : String(e)
    return {
      recording: null,
      error: `This session can't reach clipy.online (${why}). Allow it in the environment's network access.`,
    }
  }
}
