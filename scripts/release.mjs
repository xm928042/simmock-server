#!/usr/bin/env node
/**
 * SimMock Server 统一版本控制、Cargo.lock 远端校验与 CHANGELOG 生成工具（零外部依赖，Node 22+）。
 *
 * 版本真源：
 * - backend/Cargo.toml (`[package].version`)
 * - backend/Cargo.lock (仅 `simmock-server` 包版本，同时强制校验 5 个 `simmock-*` 远端 git `source` 与 rev)
 * - frontend/package.json
 * - frontend/package-lock.json
 * - CHANGELOG.md
 *
 * 用法：
 *   node scripts/release.mjs --check [--tag vX.Y.Z]
 *   node scripts/release.mjs --extract-notes [--version X.Y.Z] [--out release-notes.md]
 *   node scripts/release.mjs <patch|minor|major|X.Y.Z> [--dry-run] [--push] [--no-tag] [--no-commit]
 */

import { execFileSync } from 'node:child_process'
import { existsSync, readFileSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

export const CORE_GIT_URL = 'https://github.com/xm928042/simmock-core.git'
export const DEFAULT_GHCR_IMAGE = 'ghcr.io/xm928042/simmock-server'

const SEMVER_RE = /^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$/

export function parseSemver(raw) {
  const clean = String(raw ?? '').trim().replace(/^v/, '')
  const m = SEMVER_RE.exec(clean)
  if (!m) {
    throw new Error(`非法 SemVer 版本号: "${raw}"`)
  }
  return {
    raw: clean,
    major: Number(m[1]),
    minor: Number(m[2]),
    patch: Number(m[3]),
    prerelease: m[4] ?? null,
  }
}

export function bumpVersion(current, target) {
  const cur = parseSemver(current)
  if (target === 'patch') return `${cur.major}.${cur.minor}.${cur.patch + 1}`
  if (target === 'minor') return `${cur.major}.${cur.minor + 1}.0`
  if (target === 'major') return `${cur.major + 1}.0.0`
  return parseSemver(target).raw
}

export function readBackendCargoVersion(content) {
  const pkgIdx = content.indexOf('[package]')
  if (pkgIdx < 0) return null
  const nextSec = content.indexOf('\n[', pkgIdx + '[package]'.length)
  const section = content.slice(pkgIdx, nextSec < 0 ? content.length : nextSec)
  const m = /^version\s*=\s*"([^"]+)"/m.exec(section)
  return m ? m[1] : null
}

export function updateBackendCargoVersion(content, nextVersion) {
  const pkgIdx = content.indexOf('[package]')
  if (pkgIdx < 0) throw new Error('backend/Cargo.toml 缺少 [package] 段')
  const nextSec = content.indexOf('\n[', pkgIdx + '[package]'.length)
  const endIdx = nextSec < 0 ? content.length : nextSec
  const section = content.slice(pkgIdx, endIdx)
  if (!/^version\s*=\s*"[^"]+"/m.test(section)) {
    throw new Error('backend/Cargo.toml [package] 段缺少 version 字段')
  }
  return (
    content.slice(0, pkgIdx) +
    section.replace(/^version\s*=\s*"[^"]+"/m, `version = "${nextVersion}"`) +
    content.slice(endIdx)
  )
}

export function readCargoLockServerVersion(content) {
  const blocks = content.split(/(?=^\[\[package\]\])/m)
  for (const block of blocks) {
    if (/^name\s*=\s*"simmock-server"\s*$/m.test(block)) {
      const m = /^version\s*=\s*"([^"]+)"/m.exec(block)
      return m ? m[1] : null
    }
  }
  return null
}

export function updateCargoLockServerVersion(content, nextVersion) {
  let updated = false
  const blocks = content.split(/(?=^\[\[package\]\])/m)
  const out = blocks.map((block) => {
    if (/^name\s*=\s*"simmock-server"\s*$/m.test(block)) {
      updated = true
      return block.replace(/^version\s*=\s*"[^"]+"/m, `version = "${nextVersion}"`)
    }
    return block
  })
  if (!updated) throw new Error('backend/Cargo.lock 中未找到 name = "simmock-server"')
  return out.join('')
}

export function validateCoreLockSources(cargoToml, cargoLock) {
  const errors = []
  const expectedRevs = {}
  const re = new RegExp(`^(simmock-[a-z0-9-]+)\\s*=\\s*\\{[^}]*git\\s*=\\s*"${CORE_GIT_URL.replace(/\./g, '\\.')}"[^}]*rev\\s*=\\s*"([0-9a-f]{7,40})"`, 'gm')
  let m
  while ((m = re.exec(cargoToml)) !== null) {
    expectedRevs[m[1]] = m[2]
  }
  if (!expectedRevs['simmock-protocol']) {
    errors.push('backend/Cargo.toml 缺少 simmock-protocol 的远端 git rev 锁定')
    return errors
  }

  const found = {}
  for (const block of cargoLock.split(/(?=^\[\[package\]\])/m)) {
    const nm = /^name\s*=\s*"([^"]+)"/m.exec(block)
    if (!nm) continue
    const name = nm[1]
    if (!name.startsWith('simmock-') || name === 'simmock-server') continue
    const sm = /^source\s*=\s*"([^"]+)"/m.exec(block)
    const src = sm ? sm[1] : ''
    if (!src.startsWith(`git+${CORE_GIT_URL}`)) {
      errors.push(`backend/Cargo.lock 中 ${name} source 非远端 git: "${src}"`)
    }
    found[name] = src
  }

  for (const [name, rev] of Object.entries(expectedRevs)) {
    const src = found[name] ?? ''
    if (!src.includes(`rev=${rev}`)) {
      errors.push(`backend/Cargo.lock 中 ${name} source "${src}" 未锁定到 rev=${rev}`)
    }
  }
  return errors
}

export function updatePackageLockVersion(content, nextVersion) {
  const data = JSON.parse(content)
  data.version = nextVersion
  if (data.packages && typeof data.packages === 'object' && data.packages['']) {
    data.packages[''].version = nextVersion
  }
  return `${JSON.stringify(data, null, 2)}\n`
}

export function hasChangelogSection(changelog, version) {
  const escaped = version.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  return new RegExp(`^##\\s+\\[${escaped}\\]`, 'm').test(changelog)
}

export function extractChangelogSection(changelog, version) {
  const escaped = version.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  const re = new RegExp(`^##\\s+\\[${escaped}\\][^\\n]*\\n([\\s\\S]*?)(?=^##\\s+\\[|(?![\\s\\S]))`, 'm')
  const m = re.exec(changelog)
  return m ? m[1].trim() : ''
}

export function groupCommitsForChangelog(commits) {
  const groups = { feat: [], fix: [], perf: [], security: [], docs: [], other: [] }
  for (const raw of commits) {
    const line = raw.trim()
    if (!line || line.includes('[skip ci]') || /^chore\(release\):/i.test(line)) continue
    const m = /^(feat|fix|perf|sec|security|docs|refactor|chore|test|ci|build)(?:\(([^)]+)\))?(!)?:\s*(.+)$/i.exec(line)
    if (!m) {
      groups.other.push(line)
      continue
    }
    const kind = m[1].toLowerCase()
    const scope = m[2] ? `**${m[2]}**: ` : ''
    const breaking = m[3] ? '[BREAKING] ' : ''
    const entry = `${breaking}${scope}${m[4].trim()}`
    if (kind === 'feat') groups.feat.push(entry)
    else if (kind === 'fix') groups.fix.push(entry)
    else if (kind === 'perf') groups.perf.push(entry)
    else if (kind === 'sec' || kind === 'security') groups.security.push(entry)
    else if (kind === 'docs') groups.docs.push(entry)
    else groups.other.push(`${kind}${m[2] ? `(${m[2]})` : ''}: ${m[4].trim()}`)
  }

  const sections = []
  const push = (title, items) => {
    if (items.length > 0) {
      sections.push(`### ${title}\n\n${items.map((item) => `- ${item}`).join('\n')}`)
    }
  }
  push('新增功能 / Features', groups.feat)
  push('问题修复 / Bug Fixes', groups.fix)
  push('安全加固 / Security', groups.security)
  push('性能优化 / Performance', groups.perf)
  push('文档更新 / Documentation', groups.docs)
  push('其他维护 / Maintenance', groups.other)
  return sections.length > 0 ? sections.join('\n\n') : '### 其他维护 / Maintenance\n\n- 常规版本维护与依赖更新。'
}

export function prependChangelogSection(changelog, version, date, body) {
  if (hasChangelogSection(changelog, version)) return changelog
  const section = `## [${version}] - ${date}\n\n${body.trim()}\n`
  const firstIdx = changelog.search(/^##\s+\[/m)
  if (firstIdx >= 0) {
    return `${changelog.slice(0, firstIdx)}${section}\n${changelog.slice(firstIdx)}`
  }
  return `${changelog.trimEnd()}\n\n${section}`
}

export function checkConsistency(rootDir, expectedTag = null) {
  const cargoTomlPath = path.join(rootDir, 'backend/Cargo.toml')
  const cargoLockPath = path.join(rootDir, 'backend/Cargo.lock')
  const pkgJsonPath = path.join(rootDir, 'frontend/package.json')
  const pkgLockPath = path.join(rootDir, 'frontend/package-lock.json')
  const changelogPath = path.join(rootDir, 'CHANGELOG.md')

  const cargoToml = readFileSync(cargoTomlPath, 'utf8')
  const cargoLock = readFileSync(cargoLockPath, 'utf8')
  const versions = {
    'backend/Cargo.toml': readBackendCargoVersion(cargoToml) ?? '',
    'backend/Cargo.lock': readCargoLockServerVersion(cargoLock) ?? '',
    'frontend/package.json': String(JSON.parse(readFileSync(pkgJsonPath, 'utf8')).version ?? ''),
    'frontend/package-lock.json': String(JSON.parse(readFileSync(pkgLockPath, 'utf8')).version ?? ''),
  }

  const baseVersion = versions['backend/Cargo.toml']
  const errors = []
  try {
    parseSemver(baseVersion)
  } catch (err) {
    errors.push(err.message)
  }

  for (const [file, ver] of Object.entries(versions)) {
    if (ver !== baseVersion) {
      errors.push(`${file} 版本为 "${ver}"，与 backend/Cargo.toml ("${baseVersion}") 不一致`)
    }
  }

  errors.push(...validateCoreLockSources(cargoToml, cargoLock))

  if (expectedTag) {
    const cleanTag = expectedTag.trim().replace(/^v/, '')
    if (cleanTag !== baseVersion) {
      errors.push(`发布标签 "${expectedTag}" 与清单版本 "${baseVersion}" 不一致`)
    }
  }

  if (!existsSync(changelogPath)) {
    errors.push('缺少 CHANGELOG.md')
  } else if (!hasChangelogSection(readFileSync(changelogPath, 'utf8'), baseVersion)) {
    errors.push(`CHANGELOG.md 缺少 [${baseVersion}] 章节`)
  }

  return { ok: errors.length === 0, version: baseVersion, versions, errors }
}

function collectCommitsSinceLastTag(rootDir) {
  let lastTag = ''
  try {
    lastTag = execFileSync('git', ['describe', '--tags', '--abbrev=0', '--match', 'v*'], {
      cwd: rootDir,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'ignore'],
    }).trim()
  } catch {
    lastTag = ''
  }
  const range = lastTag ? `${lastTag}..HEAD` : 'HEAD'
  try {
    return execFileSync('git', ['log', range, '--pretty=format:%s', '--no-merges'], {
      cwd: rootDir,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'ignore'],
    })
      .split('\n')
      .filter(Boolean)
  } catch {
    return []
  }
}

function parseArgs(argv) {
  const opts = {
    check: false,
    extractNotes: false,
    dryRun: false,
    push: false,
    noTag: false,
    noCommit: false,
    tag: null,
    version: null,
    date: null,
    out: null,
    target: null,
  }
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i]
    if (arg === '--check') opts.check = true
    else if (arg === '--extract-notes') opts.extractNotes = true
    else if (arg === '--dry-run') opts.dryRun = true
    else if (arg === '--push') opts.push = true
    else if (arg === '--no-tag') opts.noTag = true
    else if (arg === '--no-commit') opts.noCommit = true
    else if (arg === '--tag') opts.tag = argv[++i] ?? ''
    else if (arg === '--version') opts.version = argv[++i] ?? ''
    else if (arg === '--date') opts.date = argv[++i] ?? ''
    else if (arg === '--out') opts.out = argv[++i] ?? ''
    else if (!arg.startsWith('-') && !opts.target) opts.target = arg
    else throw new Error(`未知参数: ${arg}`)
  }
  return opts
}

function main() {
  const scriptDir = path.dirname(fileURLToPath(import.meta.url))
  const rootDir = path.resolve(scriptDir, '..')
  const opts = parseArgs(process.argv.slice(2))

  if (opts.check) {
    const res = checkConsistency(rootDir, opts.tag)
    if (!res.ok) {
      console.error('版本或 Cargo.lock 一致性校验失败：')
      for (const e of res.errors) console.error(`  - ${e}`)
      process.exit(1)
    }
    console.log(`OK: simmock-server 所有清单、simmock-core 锁定与 CHANGELOG 均已对齐至 ${res.version}`)
    return
  }

  if (opts.extractNotes) {
    const version = parseSemver(opts.version || readBackendCargoVersion(readFileSync(path.join(rootDir, 'backend/Cargo.toml'), 'utf8'))).raw
    const changelog = existsSync(path.join(rootDir, 'CHANGELOG.md')) ? readFileSync(path.join(rootDir, 'CHANGELOG.md'), 'utf8') : ''
    const section = extractChangelogSection(changelog, version)
    const content = [
      `# SimMock Server v${version}`,
      '',
      section || `发布版本 \`v${version}\`。`,
      '',
      '## Docker 镜像与部署包 / Docker & Bundle',
      '',
      '```bash',
      `docker pull ${DEFAULT_GHCR_IMAGE}:v${version}`,
      '```',
      '',
      '- Linux 部署包：`simmock-server-linux-x64.tar.gz`（含二进制、`static/`、用户手册、AI 指南、`migrations/` 与 `simmock_schema.sql`）',
      '- 完整性校验：`SHA256SUMS.txt`',
      '',
    ].join('\n')
    if (opts.out) writeFileSync(opts.out, content, 'utf8')
    else process.stdout.write(content)
    return
  }

  if (!opts.target) {
    console.error('请提供 --check、--extract-notes 或目标版本（patch | minor | major | X.Y.Z）')
    process.exit(1)
  }

  if (!opts.dryRun) {
    const dirty = execFileSync('git', ['status', '--porcelain'], { cwd: rootDir, encoding: 'utf8' }).trim()
    if (dirty) {
      console.error('工作区存在未提交改动，请先提交或使用 --dry-run 预览：\n' + dirty)
      process.exit(1)
    }
  }

  const cargoTomlPath = path.join(rootDir, 'backend/Cargo.toml')
  const cargoLockPath = path.join(rootDir, 'backend/Cargo.lock')
  const pkgJsonPath = path.join(rootDir, 'frontend/package.json')
  const pkgLockPath = path.join(rootDir, 'frontend/package-lock.json')
  const changelogPath = path.join(rootDir, 'CHANGELOG.md')

  const curVersion = readBackendCargoVersion(readFileSync(cargoTomlPath, 'utf8'))
  const nextVersion = bumpVersion(curVersion, opts.target)
  const date = opts.date || new Date().toISOString().slice(0, 10)
  const commits = collectCommitsSinceLastTag(rootDir)
  const body = groupCommitsForChangelog(commits)

  if (opts.dryRun) {
    console.log(`[dry-run] 当前版本: ${curVersion} -> 目标版本: ${nextVersion} (${date})`)
    console.log(`[dry-run] 将生成 CHANGELOG.md 章节 (${commits.length} 条提交):\n`)
    console.log(`## [${nextVersion}] - ${date}\n\n${body}`)
    return
  }

  writeFileSync(cargoTomlPath, updateBackendCargoVersion(readFileSync(cargoTomlPath, 'utf8'), nextVersion), 'utf8')
  writeFileSync(cargoLockPath, updateCargoLockServerVersion(readFileSync(cargoLockPath, 'utf8'), nextVersion), 'utf8')
  const pkgJson = JSON.parse(readFileSync(pkgJsonPath, 'utf8'))
  pkgJson.version = nextVersion
  writeFileSync(pkgJsonPath, `${JSON.stringify(pkgJson, null, 2)}\n`, 'utf8')
  writeFileSync(pkgLockPath, updatePackageLockVersion(readFileSync(pkgLockPath, 'utf8'), nextVersion), 'utf8')
  const curChangelog = existsSync(changelogPath) ? readFileSync(changelogPath, 'utf8') : '# Changelog\n'
  writeFileSync(changelogPath, prependChangelogSection(curChangelog, nextVersion, date, body), 'utf8')

  const check = checkConsistency(rootDir, `v${nextVersion}`)
  if (!check.ok) {
    console.error('写入后校验失败：')
    for (const e of check.errors) console.error(`  - ${e}`)
    process.exit(1)
  }

  const tag = `v${nextVersion}`
  if (!opts.noCommit) {
    execFileSync(
      'git',
      ['add', 'backend/Cargo.toml', 'backend/Cargo.lock', 'frontend/package.json', 'frontend/package-lock.json', 'CHANGELOG.md'],
      { cwd: rootDir, stdio: 'inherit' },
    )
    execFileSync('git', ['commit', '-m', `chore(release): release ${tag}`], { cwd: rootDir, stdio: 'inherit' })
    if (!opts.noTag) {
      execFileSync('git', ['tag', '-a', tag, '-m', `Release SimMock Server ${tag}`], { cwd: rootDir, stdio: 'inherit' })
    }
    if (opts.push) {
      execFileSync('git', ['push', 'origin', 'HEAD'], { cwd: rootDir, stdio: 'inherit' })
      if (!opts.noTag) {
        execFileSync('git', ['push', 'origin', tag], { cwd: rootDir, stdio: 'inherit' })
      }
    }
  }
  console.log(`OK: 已完成 ${tag} 版本同步${opts.noCommit ? '（未提交）' : ''}`)
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main()
}
