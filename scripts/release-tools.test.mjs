import assert from 'node:assert/strict'
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import path from 'node:path'
import test from 'node:test'

import {
  CORE_GIT_URL,
  bumpVersion,
  checkConsistency,
  findPreviousReleaseTag,
  groupCommitsForReleaseNotes,
  nextCalverVersion,
  parseSemver,
  updateBackendCargoVersion,
  updateCargoLockServerVersion,
  validateCoreLockSources,
} from './release.mjs'

const SAMPLE_TOML = `[package]\nname = "simmock-server"\nversion = "1.0.0"\n\n[dependencies]\nsimmock-protocol = { git = "${CORE_GIT_URL}", rev = "deadbeef" }\n`
const SAMPLE_LOCK = `[[package]]\nname = "simmock-protocol"\nversion = "0.1.0"\nsource = "git+${CORE_GIT_URL}?rev=deadbeef#deadbeef"\n\n[[package]]\nname = "simmock-server"\nversion = "1.0.0"\n`

test('version updates keep simmock-* git source intact and reject missing source', () => {
  assert.equal(bumpVersion('1.0.0', 'minor'), '1.1.0')
  const nextToml = updateBackendCargoVersion(SAMPLE_TOML, '1.1.0')
  const nextLock = updateCargoLockServerVersion(SAMPLE_LOCK, '1.1.0')
  assert.ok(nextToml.includes('version = "1.1.0"'))
  assert.ok(nextLock.includes(`source = "git+${CORE_GIT_URL}?rev=deadbeef#deadbeef"`))
  assert.deepEqual(validateCoreLockSources(nextToml, nextLock), [])

  const brokenLock = `[[package]]\nname = "simmock-protocol"\nversion = "0.1.0"\n\n[[package]]\nname = "simmock-server"\nversion = "1.0.0"\n`
  assert.ok(validateCoreLockSources(SAMPLE_TOML, brokenLock).length > 0)
  assert.equal(findPreviousReleaseTag(['v1.1.0', 'v1.0.0'], 'v1.1.0'), 'v1.0.0')
})

test('nextCalverVersion handles YYYY.M.N rollout, rollback guard, and forbids leading zeros', () => {
  const jan2 = new Date(2027, 0, 2)
  const feb1 = new Date(2027, 1, 1)
  const nextJan = new Date(2028, 0, 1)

  assert.equal(nextCalverVersion('1.0.0', jan2), '2027.1.1')
  assert.equal(bumpVersion('1.0.0', 'calver', jan2), '2027.1.1')
  assert.equal(bumpVersion('2027.1.1', 'next', jan2), '2027.1.2')
  assert.equal(nextCalverVersion('2027.1.9', feb1), '2027.2.1')
  assert.equal(nextCalverVersion('2027.12.3', nextJan), '2028.1.1')
  assert.equal(nextCalverVersion('2027.3.4', jan2), '2027.3.5')
  assert.throws(() => parseSemver('2027.01.02'))
})

test('checkConsistency passes without CHANGELOG.md and notes grouping drops release noise', () => {
  const dir = mkdtempSync(path.join(tmpdir(), 'simmock-server-rel-'))
  try {
    mkdirSync(path.join(dir, 'backend'), { recursive: true })
    mkdirSync(path.join(dir, 'frontend'), { recursive: true })
    writeFileSync(path.join(dir, 'backend/Cargo.toml'), SAMPLE_TOML)
    writeFileSync(path.join(dir, 'backend/Cargo.lock'), SAMPLE_LOCK)
    writeFileSync(path.join(dir, 'frontend/package.json'), JSON.stringify({ version: '1.0.0' }))
    writeFileSync(path.join(dir, 'frontend/package-lock.json'), JSON.stringify({ version: '1.0.0' }))

    assert.equal(checkConsistency(dir, 'v1.0.0').ok, true)
    assert.equal(checkConsistency(dir, 'v1.0.1').ok, false)

    const grouped = groupCommitsForReleaseNotes(['feat(ai): add tool approval', 'chore(release): release v1.0.0'])
    assert.ok(grouped.includes('add tool approval'))
    assert.equal(grouped.includes('chore(release)'), false)
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})
