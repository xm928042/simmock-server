import assert from 'node:assert/strict'
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import path from 'node:path'
import test from 'node:test'

import {
  CORE_GIT_URL,
  bumpVersion,
  checkConsistency,
  extractChangelogSection,
  groupCommitsForChangelog,
  prependChangelogSection,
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
})

test('checkConsistency verifies all 4 manifests, lock source, tag, and CHANGELOG', () => {
  const dir = mkdtempSync(path.join(tmpdir(), 'simmock-server-rel-'))
  try {
    mkdirSync(path.join(dir, 'backend'), { recursive: true })
    mkdirSync(path.join(dir, 'frontend'), { recursive: true })
    writeFileSync(path.join(dir, 'backend/Cargo.toml'), SAMPLE_TOML)
    writeFileSync(path.join(dir, 'backend/Cargo.lock'), SAMPLE_LOCK)
    writeFileSync(path.join(dir, 'frontend/package.json'), JSON.stringify({ version: '1.0.0' }))
    writeFileSync(path.join(dir, 'frontend/package-lock.json'), JSON.stringify({ version: '1.0.0' }))
    writeFileSync(path.join(dir, 'CHANGELOG.md'), '# Changelog\n\n## [1.0.0] - 2026-12-30\n\nInit.\n')

    assert.equal(checkConsistency(dir, 'v1.0.0').ok, true)
    assert.equal(checkConsistency(dir, 'v1.0.1').ok, false)

    const grouped = groupCommitsForChangelog(['feat(ai): add tool approval', 'chore(release): release v1.0.0'])
    const updated = prependChangelogSection('# Changelog\n\n## [1.0.0] - 2026-12-30\n\nInit.\n', '1.1.0', '2026-12-31', grouped)
    assert.ok(extractChangelogSection(updated, '1.1.0').includes('add tool approval'))
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})
