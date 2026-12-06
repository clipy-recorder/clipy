import assert from 'node:assert/strict'
import { test } from 'node:test'
import { hostDisplay, nameFromInfo } from './display.ts'

test('lsappinfo -only name returns the value of LSDisplayName', () => {
  assert.equal(nameFromInfo('"LSDisplayName"="Terminal"\n'), 'Terminal')
  assert.equal(nameFromInfo('"LSDisplayName" = "Claude"'), 'Claude')
  assert.equal(nameFromInfo('"LSDisplayName"=""'), null)
  assert.equal(nameFromInfo('"iTerm2" ASN:0x0-0x16e16e0: (in front)'), 'iTerm2')
})

test('frontmost app fallback selects the display containing its window', async () => {
  const $ = {
    session: { info: async () => ({ platform: 'macos' }) },
    env: { get: async () => undefined },
  }
  const commands = []
  const run = async (argv) => {
    commands.push(argv)
    if (argv[1] === 'front') return { stdout: 'ASN:0x0-0x123\n' }
    if (argv[1] === 'info') return { stdout: '"LSDisplayName"="Terminal"\n' }
    throw new Error(`unexpected command: ${argv.join(' ')}`)
  }
  const sources = async () => ({ stdout: JSON.stringify({
    displays: [
      { id: 1, x: 0, y: 0, width: 1000, height: 800 },
      { id: 2, x: 1000, y: 0, width: 1000, height: 800 },
    ],
    windows: [{ app_name: 'Terminal', x: 1200, y: 100, width: 500, height: 400 }],
  }) })
  assert.equal(await hostDisplay($, run, sources), '2')
  assert.deepEqual(commands[1], ['lsappinfo', 'info', '-only', 'name', 'ASN:0x0-0x123'])
})
